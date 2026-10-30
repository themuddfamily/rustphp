//! The plugin API for PHP (roadmap "Plugin API for PHP"): declarative PHP
//! inspections (structural-search patterns) and completion contributors from
//! plugin manifests, and the PHP syntax/semantic context handed to WASM
//! plugins that declare the `php_semantic` capability.

#[path = "php_plugin_queries.rs"]
mod queries;

use super::*;
use rustphp_plugins::runtime::PhpContext;
use rustphp_plugins::PhpCompletionDecl;
use rustphp_semantic::php::query::{resolve_at, type_at, Resolved};
use rustphp_semantic::php::structural;

fn severity(name: &str) -> rustphp_core::Severity {
    match name {
        "error" => rustphp_core::Severity::Error,
        "weak_warning" => rustphp_core::Severity::WeakWarning,
        "info" => rustphp_core::Severity::Info,
        _ => rustphp_core::Severity::Warning,
    }
}

/// Diagnostics and quick-fixes of the plugins' PHP inspections in `text`.
pub(super) fn plugin_php_findings(
    inspections: &[(String, rustphp_plugins::PhpInspectionDecl)],
    text: &str,
) -> (
    Vec<rustphp_core::Diagnostic>,
    Vec<(TextRange, Vec<rustphp_analysis::inspections::QuickFix>)>,
) {
    let mut diagnostics = Vec::new();
    let mut fixes = Vec::new();
    for (plugin, inspection) in inspections {
        let Ok(pattern) = structural::compile(&inspection.pattern) else {
            continue;
        };
        for m in structural::search(&pattern, text) {
            let mut message = inspection.message.clone();
            for (name, value) in &m.bindings {
                message = message.replace(&format!("${name}$"), value);
            }
            diagnostics.push(rustphp_core::Diagnostic::new(
                m.range,
                severity(&inspection.severity),
                format!("{plugin}:{}", inspection.id),
                message,
            ));
            if let Some(replacement) = &inspection.replacement {
                fixes.push((
                    m.range,
                    vec![rustphp_analysis::inspections::QuickFix {
                        title: format!("Replace with {}", structural::expand(replacement, &m)),
                        edits: vec![(m.range, structural::expand(replacement, &m))],
                    }],
                ));
            }
        }
    }
    (diagnostics, fixes)
}

impl IdeApp {
    /// Runs the enabled plugins' PHP inspections on the PHP editor `i` and
    /// merges their findings into the plugin diagnostics and quick-fixes.
    pub(super) fn php_plugin_inspections(&mut self, i: usize) {
        let contributions = crate::plugin_host::contributions();
        if contributions.php_inspections.is_empty() {
            return;
        }
        let ids: Vec<String> = contributions
            .php_inspections
            .iter()
            .map(|(plugin, inspection)| format!("{plugin}:{}", inspection.id))
            .collect();
        let ours = |code: &str| ids.iter().any(|id| id == code);
        let key = (
            self.tabs[i].state.doc.identity(),
            self.tabs[i].state.doc.version(),
            crate::plugin_host::generation(),
        );
        if self.php_plugin_inspected == Some(key) {
            return;
        }
        self.php_plugin_inspected = Some(key);
        let state = &mut self.tabs[i].state;
        let version = state.doc.version();
        let (mut diagnostics, fixes) =
            plugin_php_findings(&contributions.php_inspections, &state.doc.text());
        if let Some((v, previous)) = &state.plugin_diagnostics {
            if *v == version {
                diagnostics.extend(previous.iter().filter(|d| !ours(d.code.as_str())).cloned());
            }
        }
        state.plugin_diagnostics = Some((version, diagnostics));
        let mut all_fixes = fixes;
        if let Some((v, previous)) = &state.external_fixes {
            if *v == version {
                all_fixes.extend(previous.iter().cloned());
            }
        }
        state.external_fixes = Some((version, all_fixes));
    }

    /// The plugins' completion items for a PHP completion `context`
    /// (`member`/`static` with the receiver classes, or `expression`).
    pub(super) fn plugin_php_completions(
        &mut self,
        context: &str,
        receiver: &[String],
    ) -> Vec<CompletionItem> {
        let contributions = crate::plugin_host::contributions();
        if contributions.php_completions.is_empty() {
            return Vec::new();
        }
        let db = self.php_db();
        let applies = |decl: &PhpCompletionDecl| {
            decl.context == context
                && decl.class.as_deref().is_none_or(|class| {
                    let class = class.trim_start_matches('\\');
                    receiver
                        .iter()
                        .any(|r| r.eq_ignore_ascii_case(class) || db.is_subclass(r, class))
                })
        };
        contributions
            .php_completions
            .iter()
            .filter(|(_, decl)| applies(decl))
            .flat_map(|(plugin, decl)| {
                decl.items.iter().map(move |item| CompletionItem {
                    label: item.label.as_str().into(),
                    kind: CompletionKind::Method,
                    detail: if item.detail.is_empty() {
                        plugin.clone()
                    } else {
                        item.detail.clone()
                    },
                    insert: if item.insert.is_empty() {
                        item.label.clone()
                    } else {
                        item.insert.clone()
                    },
                    caret_offset: None,
                    priority: 9,
                })
            })
            .collect()
    }

    /// The PHP context of the active editor for a `php_semantic` plugin.
    pub(super) fn php_plugin_context(&mut self) -> Option<PhpContext> {
        let i = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Php)?;
        let path = self.tabs[i]
            .state
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.php"));
        let text = self.tabs[i].state.doc.text();
        let offset = self.tabs[i].state.primary().head();
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        Some(php_context(&db, &path, &text, offset))
    }
}

/// The PHP context of `offset` in `text` (the file `path` in `db`).
pub(super) fn php_context(
    db: &rustphp_semantic::php::PhpDb,
    path: &Path,
    text: &str,
    offset: TextSize,
) -> PhpContext {
    use rustphp_syntax::php::PhpNodeKind as N;
    let root = rustphp_syntax::php::parse(text).syntax_node();
    let names = rustphp_semantic::php::names::NameContext::at(&root, offset);
    let mut context = PhpContext {
        namespace: names.namespace.clone(),
        query_api_version: rustphp_plugins::runtime::PHP_QUERY_API_VERSION,
        ..Default::default()
    };
    if let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, offset) {
        context.token = token.kind().token().map(|k| k.php_name().to_string());
        let mut path_kinds: Vec<String> = token
            .parent_ancestors()
            .filter_map(|n| n.kind().node().map(|k| k.name().to_string()))
            .collect();
        path_kinds.reverse();
        context.node_path = path_kinds;
        let name_of = |n: &rustphp_syntax::php::PhpSyntaxNode| {
            n.children()
                .find(|c| c.kind().node() == Some(N::Identifier))
                .and_then(|i| i.first_token())
                .map(|t| t.text().to_string())
        };
        context.class = token
            .parent()
            .and_then(|node| rustphp_semantic::php::query::enclosing_class(db, path, &node))
            .filter(|class| class.anonymous_id().is_none())
            .map(|class| class.fqn.clone());
        context.function = token
            .parent_ancestors()
            .find(|a| matches!(a.kind().node(), Some(N::MethodDecl | N::FunctionDecl)))
            .and_then(|f| name_of(&f));
    }
    if let Some(r) = resolve_at(db, path, offset) {
        let (kind, symbol) = match &r {
            Resolved::Class { fqn, .. } => (
                "class",
                (!db.class(fqn)
                    .is_some_and(|class| class.anonymous_id().is_some()))
                .then(|| fqn.clone()),
            ),
            Resolved::Function { fqn, .. } => ("function", Some(fqn.clone())),
            Resolved::Constant { fqn, .. } => ("constant", Some(fqn.clone())),
            Resolved::Member(m) => (
                match m.kind {
                    rustphp_semantic::php::MemberKind::Method => "method",
                    rustphp_semantic::php::MemberKind::Property => "property",
                    _ => "class_constant",
                },
                m.class
                    .anonymous_id()
                    .is_none()
                    .then(|| format!("{}::{}", m.class.fqn, m.name)),
            ),
            Resolved::Variable { name, .. } => ("variable", Some(format!("${name}"))),
        };
        context.symbol_kind = Some(kind.into());
        context.symbol = symbol;
    }
    context.type_at = type_at(db, path, offset)
        .filter(|t| t.is_known())
        .map(|t| t.to_string());
    context.declarations = queries::exported_declarations(db, path, text).unwrap_or_default();
    context
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example plugin shipped in `examples/plugins/php-framework-example`.
    fn example_plugin() -> rustphp_plugins::ValidatedPlugin {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/plugins/php-framework-example");
        rustphp_plugins::validate_plugin_dir(&dir).expect("valid example plugin")
    }

    #[test]
    fn example_plugin_inspections_and_completions() {
        let plugin = example_plugin();
        let c = &plugin.contributions;
        assert_eq!(c.php_inspections.len(), 2);
        assert_eq!(c.php_completions.len(), 1);
        let code = "<?php\n$rows = $table->find('all');\nif ($a == null) {}\n";
        let (diagnostics, fixes) = plugin_php_findings(&c.php_inspections, code);
        let messages: Vec<&str> = diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            vec![
                "find('all') is deprecated: use $table->all()",
                "Use strict comparison: $a === null"
            ]
        );
        assert_eq!(&code[diagnostics[0].range], "$table->find('all')");
        assert_eq!(fixes[0].1[0].edits[0].1, "$table->all()");
        assert_eq!(
            diagnostics[0].code.as_str(),
            "com.example.php-framework:deprecated-find-all"
        );
    }

    #[test]
    fn php_context_for_plugins() {
        let source = rustphp_semantic::php::MemorySource::new();
        source.insert(
            "/p/User.php",
            "<?php namespace App;\nclass User { public function save(): bool {} }\n",
        );
        let db = rustphp_semantic::php::PhpDb::new(std::sync::Arc::new(source));
        let code = "<?php\nnamespace App\\Http;\nuse App\\User;\nclass Controller {\n    public function store(User $u) {\n        $u->save();\n    }\n}\n";
        db.set_overlay("/p/c.php", code);
        let at = TextSize::new(code.find("save").unwrap() as u32 + 1);
        let context = php_context(&db, Path::new("/p/c.php"), code, at);
        assert_eq!(context.namespace, "App\\Http");
        assert_eq!(context.class.as_deref(), Some("App\\Http\\Controller"));
        assert_eq!(context.function.as_deref(), Some("store"));
        assert_eq!(context.symbol_kind.as_deref(), Some("method"));
        assert_eq!(context.symbol.as_deref(), Some("App\\User::save"));
        assert_eq!(context.token.as_deref(), Some("T_STRING"));
        assert!(
            context
                .node_path
                .starts_with(&["SourceFile".to_string(), "ClassDecl".to_string()]),
            "{:?}",
            context.node_path
        );
        assert!(context.node_path.contains(&"MethodCall".to_string()));
        assert_eq!(context.declarations.len(), 2);
        let json = serde_json::to_value(&context).unwrap();
        assert_eq!(json["symbol"], "App\\User::save");
    }
    #[test]
    fn anonymous_plugin_context_preserves_outer_arguments_without_exporting_fake_fqns() {
        let db =
            rustphp_semantic::php::PhpDb::new(Arc::new(rustphp_semantic::php::MemorySource::new()));
        let path = Path::new("/project/anonymous.php");
        let code = "<?php namespace App; class Outer { public function seed(): int { return 1; } public function make() { return new class($this->seed()) { public function run(): int { return 2; } public function check() { return $this->run(); } }; } }";
        db.set_overlay(path, code);
        let outer = php_context(
            &db,
            path,
            code,
            TextSize::new((code.find("$this->seed").unwrap() + 8) as u32),
        );
        assert_eq!(outer.class.as_deref(), Some("App\\Outer"));
        assert_eq!(outer.symbol.as_deref(), Some("App\\Outer::seed"));
        let inner = php_context(
            &db,
            path,
            code,
            TextSize::new((code.find("$this->run").unwrap() + 8) as u32),
        );
        assert_eq!(inner.class, None);
        assert_eq!(inner.symbol_kind.as_deref(), Some("method"));
        assert_eq!(inner.symbol, None);
        assert!(inner
            .declarations
            .iter()
            .all(|item| item.fqn.starts_with("App\\Outer")));
        assert!(!inner
            .declarations
            .iter()
            .any(|item| item.fqn.ends_with("::run") || item.fqn.ends_with("::check")));
        let encoded = serde_json::to_string(&inner).unwrap();
        assert!(!encoded.contains("anonymous:"), "{encoded}");
    }
}
