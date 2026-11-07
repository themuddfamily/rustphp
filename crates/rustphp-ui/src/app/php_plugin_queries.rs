//! Read-only, bounded PHP query host for captured WASM document invocations.
use super::*;
use rustphp_plugins::runtime::*;
use rustphp_semantic::php::{MemorySource, PhpDb, PhpExtension, PhpSource};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Runtime-FQN declaration exports contain named declarations only. Anonymous
/// members remain queryable by physical symbol locations, never synthetic names.
pub(super) fn exported_declarations(
    db: &PhpDb,
    path: &Path,
    text: &str,
) -> Option<Vec<PhpDeclaration>> {
    let model = db.file_model(path)?;
    let mut named = std::collections::HashMap::new();
    for class in &model.classes {
        let kind = match class.kind {
            rustphp_semantic::php::model::ClassKind::Class => "class",
            rustphp_semantic::php::model::ClassKind::Interface => "interface",
            rustphp_semantic::php::model::ClassKind::Trait => "trait",
            rustphp_semantic::php::model::ClassKind::Enum => "enum",
        };
        named.insert(class.location.range, (kind, class.fqn.clone()));
        for method in &class.methods {
            named.insert(
                method.location.range,
                ("method", format!("{}::{}", class.fqn, method.name)),
            );
        }
    }
    for function in &model.functions {
        named.insert(function.location.range, ("function", function.fqn.clone()));
    }
    Some(
        rustphp_semantic::php::usages::declarations(text)
            .into_iter()
            .filter_map(|declaration| {
                let (kind, fqn) = named.get(&declaration.range)?;
                Some(PhpDeclaration {
                    kind: (*kind).into(),
                    fqn: fqn.clone(),
                    start: usize::from(declaration.declaration.start()),
                    end: usize::from(declaration.declaration.end()),
                })
            })
            .collect(),
    )
}

const MAX_DOCUMENT: usize = 128 * 1024;
const MAX_SOURCE: usize = 512 * 1024;
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_READS: usize = 64;

pub(in crate::app) struct Snapshot {
    path: PathBuf,
    text: Arc<str>,
    source: Arc<dyn PhpSource>,
    extensions: Vec<Arc<dyn PhpExtension>>,
    model_helpers: Option<rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy>,
}

impl IdeApp {
    pub(in crate::app) fn php_plugin_query_snapshot(&mut self) -> Option<Snapshot> {
        let tab = self.active.and_then(|i| self.tabs.get(i))?;
        if tab.state.language != Language::Php || usize::from(tab.state.doc.len()) > MAX_DOCUMENT {
            return None;
        }
        let path = tab
            .state
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.php"));
        let text = Arc::from(tab.state.doc.text());
        let db = self.php_db();
        let source = db.source().clone();
        let model_helpers = db.model_helper_policy();
        let extensions = self.php_framework_extensions();
        Some(Snapshot {
            path,
            text,
            source,
            extensions,
            model_helpers,
        })
    }
}

struct Budget {
    cancel: rustphp_core::CancellationToken,
    deadline: Instant,
    reads: AtomicUsize,
    bytes: AtomicUsize,
    exhausted: AtomicBool,
}
impl Budget {
    fn check(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            return Err("PHP plugin query cancelled".into());
        }
        if self.exhausted.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            return Err("PHP plugin semantic query budget exhausted".into());
        }
        Ok(())
    }
}

/// Never hand the shared mutable editor database to a plugin worker. Only a
/// private overlay is writable, and reads through its index source are capped.
struct BoundedSource {
    inner: Arc<dyn PhpSource>,
    local: MemorySource,
    budget: Arc<Budget>,
}
impl BoundedSource {
    fn files(&self, local: Vec<PathBuf>, remote: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
        if self.budget.check().is_err() {
            return Vec::new();
        }
        local.into_iter().chain(remote()).take(16).collect()
    }
}
impl PhpSource for BoundedSource {
    fn language_level(&self) -> Option<(u8, u8)> {
        self.inner.language_level()
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.files(self.local.class_files(fqn), || self.inner.class_files(fqn))
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.files(self.local.function_files(fqn), || {
            self.inner.function_files(fqn)
        })
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.files(self.local.constant_files(fqn), || {
            self.inner.constant_files(fqn)
        })
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        if self.budget.check().is_err() {
            return None;
        }
        if let Some(text) = self.local.read(path) {
            return Some(text);
        }
        if self.budget.reads.fetch_add(1, Ordering::AcqRel) >= MAX_READS {
            self.budget.exhausted.store(true, Ordering::Release);
            return None;
        }
        let text = if self.inner.reads_disk() {
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .ok()?
                .take(MAX_SOURCE as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() > MAX_SOURCE {
                self.budget.exhausted.store(true, Ordering::Release);
                return None;
            }
            Arc::<str>::from(String::from_utf8(bytes).ok()?)
        } else {
            self.inner.read(path)?
        };
        if text.len() > MAX_SOURCE
            || self.budget.bytes.fetch_add(text.len(), Ordering::AcqRel) + text.len()
                > MAX_SOURCE_BYTES
        {
            self.budget.exhausted.store(true, Ordering::Release);
            return None;
        }
        Some(text)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        if self.budget.check().is_ok() {
            self.inner.meta_files().into_iter().take(16).collect()
        } else {
            Vec::new()
        }
    }
    fn direct_subtypes(&self, fqn: &str) -> Vec<String> {
        if self.budget.check().is_ok() {
            self.inner
                .direct_subtypes(fqn)
                .into_iter()
                .take(128)
                .collect()
        } else {
            Vec::new()
        }
    }
}

pub(in crate::app) struct Host {
    db: PhpDb,
    path: PathBuf,
    text: Arc<str>,
    budget: Arc<Budget>,
}
impl Snapshot {
    pub(in crate::app) fn into_host(self, cancel: rustphp_core::CancellationToken) -> Host {
        let budget = Arc::new(Budget {
            cancel,
            deadline: Instant::now() + Duration::from_secs(2),
            reads: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
            exhausted: AtomicBool::new(false),
        });
        let local = MemorySource::new();
        local.insert(self.path.clone(), &self.text);
        let db = PhpDb::new(Arc::new(BoundedSource {
            inner: self.source,
            local,
            budget: budget.clone(),
        }));
        db.set_model_helper_policy(self.model_helpers);
        for extension in self.extensions {
            db.add_extension(extension);
        }
        db.set_overlay(self.path.clone(), &self.text);
        Host {
            db,
            path: self.path,
            text: self.text,
            budget,
        }
    }
}

fn span(range: TextRange) -> PhpSpan {
    PhpSpan {
        start: usize::from(range.start()),
        end: usize::from(range.end()),
    }
}
fn bounded<T>(mut items: Vec<T>, limit: usize) -> (Vec<T>, bool) {
    let truncated = items.len() > limit;
    items.truncate(limit);
    (items, truncated)
}

impl Host {
    fn offset(&self, offset: usize) -> Result<TextSize, String> {
        if offset > self.text.len() || !self.text.is_char_boundary(offset) {
            return Err(
                "PHP query offset must be a UTF-8 boundary in the captured document".into(),
            );
        }
        Ok(TextSize::new(offset as u32))
    }
    pub(in crate::app) fn query_batch(
        &self,
        queries: &[PhpQuery],
    ) -> Result<Vec<PhpQueryResult>, String> {
        let mut results = Vec::new();
        for query in queries {
            self.budget.check()?;
            let value = self.query(&query.query);
            self.budget.check()?;
            results.push(match value {
                Ok(value) => PhpQueryResult {
                    id: query.id,
                    value: Some(value),
                    error: None,
                },
                Err(error) => PhpQueryResult {
                    id: query.id,
                    value: None,
                    error: Some(error),
                },
            });
        }
        Ok(results)
    }
    fn query(&self, query: &PhpQueryKind) -> Result<PhpQueryValue, String> {
        use rustphp_semantic::php::{query::*, MemberKind, PhpType};
        let root = self
            .db
            .parse(&self.path)
            .ok_or("Captured PHP document is unavailable")?
            .syntax_node();
        let member_items = |ty: Option<PhpType>, limit| {
            let members = ty.map(|ty| members_of(&self.db, &ty)).unwrap_or_default();
            let (members, truncated) = bounded(members, limit);
            let items = members
                .into_iter()
                .map(|m| PhpMember {
                    kind: match m.kind {
                        MemberKind::Method => "method",
                        MemberKind::Property => "property",
                        MemberKind::Constant => "class_constant",
                        MemberKind::EnumCase => "enum_case",
                    }
                    .into(),
                    name: m.name,
                    class: if m.class.anonymous_id().is_some() {
                        String::new()
                    } else {
                        m.class.fqn.clone()
                    },
                    ty: m.ty.to_string(),
                    is_static: m.is_static,
                    visibility: format!("{:?}", m.visibility).to_ascii_lowercase(),
                })
                .collect();
            PhpQueryValue::Members { items, truncated }
        };
        Ok(match query {
            PhpQueryKind::SyntaxAt { offset } => {
                let at = self.offset(*offset)?;
                let mut items = Vec::new();
                let mut truncated = false;
                if let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, at) {
                    items = token
                        .parent_ancestors()
                        .take(MAX_PHP_QUERY_ITEMS)
                        .map(|node| PhpSyntaxElement {
                            kind: node
                                .kind()
                                .node()
                                .map(|kind| kind.name())
                                .unwrap_or("Unknown")
                                .into(),
                            range: span(node.text_range()),
                        })
                        .collect();
                    truncated = items.len() >= MAX_PHP_QUERY_ITEMS;
                    items.truncate(MAX_PHP_QUERY_ITEMS - 1);
                    items.reverse();
                    items.push(PhpSyntaxElement {
                        kind: token
                            .kind()
                            .token()
                            .map(|kind| kind.php_name())
                            .unwrap_or("Unknown")
                            .into(),
                        range: span(token.text_range()),
                    });
                }
                PhpQueryValue::Syntax { items, truncated }
            }
            PhpQueryKind::SyntaxNodes { start, end, limit } => {
                self.offset(*start)?;
                self.offset(*end)?;
                let mut items = Vec::new();
                for node in root.descendants() {
                    self.budget.check()?;
                    let range = span(node.text_range());
                    if range.start >= *start && range.end <= *end {
                        items.push(PhpSyntaxElement {
                            kind: node
                                .kind()
                                .node()
                                .map(|kind| kind.name())
                                .unwrap_or("Unknown")
                                .into(),
                            range,
                        });
                        if items.len() > *limit {
                            break;
                        }
                    }
                }
                let (items, truncated) = bounded(items, *limit);
                PhpQueryValue::Syntax { items, truncated }
            }
            PhpQueryKind::TypeAt { offset } => PhpQueryValue::Type {
                ty: type_at(&self.db, &self.path, self.offset(*offset)?)
                    .filter(|ty| ty.is_known())
                    .map(|ty| ty.to_string()),
            },
            PhpQueryKind::SymbolAt { offset } => {
                let symbol =
                    resolve_at(&self.db, &self.path, self.offset(*offset)?).and_then(|symbol| {
                        let location = symbol.location().map(|location| PhpLocation {
                            path: location.path.display().to_string(),
                            range: span(location.range),
                        });
                        let (kind, name) = match symbol {
                            Resolved::Class { fqn, .. } => {
                                if self
                                    .db
                                    .class(&fqn)
                                    .is_some_and(|class| class.anonymous_id().is_some())
                                {
                                    return None;
                                }
                                ("class", fqn)
                            }
                            Resolved::Function { fqn, .. } => ("function", fqn),
                            Resolved::Constant { fqn, .. } => ("constant", fqn),
                            Resolved::Variable { name, .. } => ("variable", format!("${name}")),
                            Resolved::Member(member) => (
                                match member.kind {
                                    MemberKind::Method => "method",
                                    MemberKind::Property => "property",
                                    MemberKind::Constant => "class_constant",
                                    MemberKind::EnumCase => "enum_case",
                                },
                                if member.class.anonymous_id().is_some() {
                                    member.name.clone()
                                } else {
                                    format!("{}::{}", member.class.fqn, member.name)
                                },
                            ),
                        };
                        Some(PhpSymbol {
                            kind: kind.into(),
                            name,
                            location,
                        })
                    });
                PhpQueryValue::Symbol { symbol }
            }
            PhpQueryKind::VariablesAt { offset, limit } => {
                let (variables, truncated) = bounded(
                    variables_at(&self.db, &self.path, self.offset(*offset)?),
                    *limit,
                );
                PhpQueryValue::Variables {
                    items: variables
                        .into_iter()
                        .map(|(name, ty)| PhpVariable {
                            name,
                            ty: ty.to_string(),
                        })
                        .collect(),
                    truncated,
                }
            }
            PhpQueryKind::MembersAt { offset, limit } => {
                member_items(type_at(&self.db, &self.path, self.offset(*offset)?), *limit)
            }
            PhpQueryKind::Members { class, limit } => {
                member_items(Some(PhpType::named(class)), *limit)
            }
            PhpQueryKind::Declarations { limit } => {
                let declarations = exported_declarations(&self.db, &self.path, &self.text)
                    .ok_or("Captured PHP declarations are unavailable")?;
                let (items, truncated) = bounded(declarations, *limit);
                PhpQueryValue::Declarations { items, truncated }
            }
            PhpQueryKind::References { offset, limit } => {
                use rustphp_refactor::php::{occurrences, PhpWorkspace};
                let files = [self.path.clone()];
                let workspace = PhpWorkspace {
                    db: &self.db,
                    files: &files,
                    roots: &[],
                };
                let occurrences =
                    occurrences::symbol_at(&workspace, &self.path, self.offset(*offset)?, false)
                        .map(|symbol| {
                            occurrences::occurrences(
                                &workspace,
                                &symbol,
                                occurrences::Search::default(),
                            )
                        })
                        .unwrap_or_default();
                let (occurrences, truncated) = bounded(occurrences, *limit);
                PhpQueryValue::References {
                    items: occurrences
                        .into_iter()
                        .map(|item| PhpReference {
                            kind: match item.kind {
                                occurrences::OccurrenceKind::Declaration => "declaration",
                                occurrences::OccurrenceKind::Reference => "reference",
                                occurrences::OccurrenceKind::Import => "import",
                                occurrences::OccurrenceKind::NamedArgument => "named_argument",
                                occurrences::OccurrenceKind::Doc => "doc",
                                occurrences::OccurrenceKind::String => "string",
                                occurrences::OccurrenceKind::Text => "text",
                            }
                            .into(),
                            range: span(item.range),
                        })
                        .collect(),
                    truncated,
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "../../../rustphp-plugins/tests/fixtures/php_query_guest.rs"]
mod query_guest;

#[cfg(test)]
mod tests {
    use super::*;

    fn host(code: &str) -> Host {
        let source = MemorySource::new();
        source.insert(
            "/project/User.php",
            "<?php namespace App; class User { public function save(): int { return 1; } }",
        );
        Snapshot {
            path: PathBuf::from("/project/main.php"),
            text: Arc::from(code),
            source: Arc::new(source),
            extensions: Vec::new(),
            model_helpers: None,
        }
        .into_host(rustphp_core::CancellationToken::new())
    }
    #[test]
    fn arbitrary_document_queries_resolve_cst_types_members_and_scoped_references() {
        let code = "<?php namespace Demo; use App\\User; function go() { $user = new User; $count = 42; echo $count; $user->save(); } function other() { $count = 'other'; echo $count; }";
        let host = host(code);
        let at = code.find("echo $count").unwrap() + 6;
        let queries = [
            PhpQuery {
                id: 1,
                query: PhpQueryKind::TypeAt { offset: at },
            },
            PhpQuery {
                id: 2,
                query: PhpQueryKind::SyntaxAt { offset: at },
            },
            PhpQuery {
                id: 3,
                query: PhpQueryKind::Members {
                    class: "App\\User".into(),
                    limit: 10,
                },
            },
            PhpQuery {
                id: 4,
                query: PhpQueryKind::References {
                    offset: at,
                    limit: 10,
                },
            },
            PhpQuery {
                id: 5,
                query: PhpQueryKind::Declarations { limit: 10 },
            },
        ];
        let results = host.query_batch(&queries).unwrap();
        assert!(
            matches!(&results[0].value, Some(PhpQueryValue::Type { ty:Some(ty) }) if ty == "42")
        );
        assert!(
            matches!(&results[1].value, Some(PhpQueryValue::Syntax { items, .. }) if items.iter().any(|item| item.kind == "T_VARIABLE"))
        );
        assert!(
            matches!(&results[2].value, Some(PhpQueryValue::Members { items, .. }) if items.iter().any(|item| item.name == "save" && item.ty == "int"))
        );
        let Some(PhpQueryValue::References { items, .. }) = &results[3].value else {
            panic!("references result")
        };
        assert!(!items.is_empty());
        assert!(items
            .iter()
            .all(|reference| reference.range.start < code.find("function other").unwrap()));
        assert!(
            matches!(&results[4].value, Some(PhpQueryValue::Declarations { items, .. }) if items.iter().any(|item| item.fqn == "Demo\\go"))
        );
    }
    #[test]
    fn real_wasm_guest_calls_native_host_for_a_non_caret_expression() {
        let code = "<?php $count = 42; echo $count;";
        let host = host(code);
        let offset = code.rfind("$count").unwrap() + 1;
        let batch = serde_json::json!({"api_version":1,"php_queries":[{"id":1,"query":{"kind":"type_at","offset":offset}}]});
        let wasm = query_guest::guest_expecting_type(
            &batch,
            &serde_json::json!({"api_version":1,"status":"native literal 42"}),
            &serde_json::json!({"api_version":1,"status":"wrong type"}),
            "42",
        );
        let directory = tempfile::tempdir().unwrap();
        let manifest = RuntimeManifest {
            api_version: 1,
            module: "plugin.wasm".into(),
            capabilities: std::collections::BTreeSet::from([Capability::PhpSemantic]),
        };
        std::fs::write(
            directory.path().join("plugin.json"),
            serde_json::json!({"runtime":manifest}).to_string(),
        )
        .unwrap();
        std::fs::write(directory.path().join("plugin.wasm"), wasm).unwrap();
        let grant = rustphp_plugins::runtime::digest(directory.path(), &manifest).unwrap();
        let request = Request {
            api_version: 1,
            event: "document".into(),
            action: None,
            document: None,
            php: Some(PhpContext::default()),
        };
        let result = invoke_with_php_queries(
            directory.path(),
            &manifest,
            &grant,
            request,
            &Default::default(),
            |queries| host.query_batch(queries),
            || Ok(()),
        )
        .unwrap();
        assert_eq!(result.status, "native literal 42");
    }
    #[test]
    fn bad_utf8_offsets_truncated_ranges_and_cancellation_never_write_source() {
        let code = "<?php $é = 1; echo $é;";
        let host = host(code);
        let inside = code.find('é').unwrap() + 1;
        let result = host
            .query_batch(&[
                PhpQuery {
                    id: 1,
                    query: PhpQueryKind::TypeAt { offset: inside },
                },
                PhpQuery {
                    id: 2,
                    query: PhpQueryKind::SyntaxNodes {
                        start: 0,
                        end: code.len(),
                        limit: 1,
                    },
                },
            ])
            .unwrap();
        assert!(result[0].error.as_deref().unwrap().contains("UTF-8"));
        assert!(matches!(
            result[1].value,
            Some(PhpQueryValue::Syntax {
                truncated: true,
                ..
            })
        ));
        host.budget.cancel.cancel();
        assert!(host
            .query_batch(&[PhpQuery {
                id: 3,
                query: PhpQueryKind::Declarations { limit: 1 }
            }])
            .is_err());
        assert_eq!(host.db.text(&host.path).unwrap().as_ref(), code);
    }
    #[test]
    fn anonymous_query_members_keep_physical_symbols_and_omit_runtime_class_exports() {
        let code = "<?php namespace App; class Outer { public function make() { return new class { public function run(): int { return 7; } }; } } $object = (new Outer)->make(); $object->run();";
        let host = host(code);
        let object = code.rfind("$object->").unwrap() + 2;
        let member = code.rfind("->run").unwrap() + 3;
        let results = host
            .query_batch(&[
                PhpQuery {
                    id: 1,
                    query: PhpQueryKind::MembersAt {
                        offset: object,
                        limit: 20,
                    },
                },
                PhpQuery {
                    id: 2,
                    query: PhpQueryKind::SymbolAt { offset: member },
                },
                PhpQuery {
                    id: 3,
                    query: PhpQueryKind::Declarations { limit: 20 },
                },
            ])
            .unwrap();
        let Some(PhpQueryValue::Members { items, .. }) = &results[0].value else {
            panic!("{:?}", results[0]);
        };
        let run = items.iter().find(|item| item.name == "run").unwrap();
        assert!(run.class.is_empty());
        assert_eq!(run.ty, "int");
        let Some(PhpQueryValue::Symbol {
            symbol: Some(symbol),
        }) = &results[1].value
        else {
            panic!("{:?}", results[1]);
        };
        assert_eq!(symbol.name, "run");
        let location = symbol.location.as_ref().unwrap();
        assert_eq!(location.path, "/project/main.php");
        assert_eq!(
            location.range.start,
            code.find("function run").unwrap() + "function ".len()
        );
        let Some(PhpQueryValue::Declarations { items, .. }) = &results[2].value else {
            panic!("{:?}", results[2]);
        };
        assert_eq!(
            items
                .iter()
                .map(|item| item.fqn.as_str())
                .collect::<Vec<_>>(),
            ["App\\Outer", "App\\Outer::make"]
        );
        let encoded = serde_json::to_string(&results).unwrap();
        assert!(!encoded.contains("anonymous:"), "{encoded}");
    }
}
