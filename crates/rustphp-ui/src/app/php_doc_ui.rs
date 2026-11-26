//! PHPDoc in the editor (roadmap "PHPDoc generation", "PHPDoc editing",
//! "Bundled PHP documentation"): the semantic `/**` stub, Generate › PHPDoc
//! Comment / PHPDoc Blocks, navigation from names in doc comments, package
//! documentation URLs for External Documentation, and Code Vision usage
//! counts for PHP declarations.

use super::*;
use crate::editor::code_vision_view::PhpImplementorLens;
use rustphp_index::php::{PhpIndex, PhpIndexFilter, PhpOrigin, PhpSymbolKind, TypeGraph};
use rustphp_semantic::php::db::MemberKind;
use rustphp_semantic::php::phpdoc_gen::{self, DocOptions};
use rustphp_semantic::php::query::{resolve_at, Resolved};
use rustphp_templates::file::{Origin, TemplateSet};

/// Apply a changed Function Doc Comment template only to new function/method
/// blocks. Existing comments still use the semantic updater and keep their text.
fn function_doc_from_template(
    source: &str,
    caret: TextSize,
    range: TextRange,
    semantic_doc: &str,
    set: &TemplateSet,
) -> Option<String> {
    if !range.is_empty() {
        return None;
    }
    let (template, _) = set.includes.iter().find(|(template, origin)| {
        template.name == "PHP Function Doc Comment"
            && template.enabled
            && *origin != Origin::Builtin
    })?;
    let root = rustphp_syntax::php::parse(source).syntax_node();
    let token = rustphp_syntax::php::query::significant_token_at(&root, caret)?;
    let is_function = token.parent_ancestors().any(|node| {
        matches!(
            node.kind().node(),
            Some(
                rustphp_syntax::php::PhpNodeKind::FunctionDecl
                    | rustphp_syntax::php::PhpNodeKind::MethodDecl
            )
        )
    });
    if !is_function {
        return None;
    }
    let tags: Vec<&str> = semantic_doc
        .lines()
        .map(|line| line.trim().trim_start_matches('*').trim())
        .filter(|line| line.starts_with('@'))
        .collect();
    let vars = [
        (
            "PARAM_DOC".to_string(),
            tags.iter()
                .filter(|tag| tag.starts_with("@param "))
                .map(|tag| format!(" * {tag}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "TYPE_HINT".to_string(),
            tags.iter()
                .find_map(|tag| tag.strip_prefix("@return "))
                .unwrap_or("void")
                .to_string(),
        ),
        (
            "THROWS_DOC".to_string(),
            tags.iter()
                .filter(|tag| tag.starts_with("@throws "))
                .map(|tag| format!(" * {tag}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    ]
    .into_iter()
    .collect();
    let rendered = set.try_render(template, &vars).ok()?;
    if !rendered.trim().starts_with("/**") || !rendered.trim().ends_with("*/") {
        return None;
    }
    let start = usize::from(range.start());
    let indent: String = source[start..]
        .chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .collect();
    let updated = phpdoc_gen::update(
        &rendered,
        &tags
            .iter()
            .map(|tag| (*tag).to_string())
            .collect::<Vec<_>>(),
        &indent,
    );
    let rendered_tags: Vec<_> = updated
        .lines()
        .map(|line| line.trim().trim_start_matches('*').trim())
        .collect();
    if tags.iter().any(|tag| {
        matches!(tag.split_whitespace().next(), Some("@param" | "@return"))
            && !rendered_tags.iter().any(|line| {
                line.strip_prefix(tag)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            })
    }) {
        return None;
    }
    Some(format!("{indent}{updated}\n"))
}

/// The PHP index is immutable while a background Code Vision job runs. Replace
/// indexed files with open buffers before constructing its reverse hierarchy.
fn php_vision_index(mut index: PhpIndex, open: &[(PathBuf, String)]) -> PhpIndex {
    for (path, text) in open {
        let origin = index
            .files()
            .iter()
            .find(|file| file.path == *path)
            .map_or(PhpOrigin::Project, |file| file.origin.clone());
        index.insert(
            path.clone(),
            origin,
            rustphp_index::php::extract::scan(text),
        );
    }
    index
}

/// A navigable hierarchy hit, including the expected name for stale-index checks.
type PhpImplementorLocation = (PathBuf, TextRange, String);
type PhpImplementationResults = Vec<(PhpImplementorLens, Vec<PhpImplementorLocation>)>;

/// One source of truth for the number painted and the locations opened on click.
fn php_implementations(
    index: &PhpIndex,
    filter: &PhpIndexFilter,
    path: &std::path::Path,
    text: &str,
) -> PhpImplementationResults {
    use rustphp_semantic::php::usages::{self, DeclKind};
    let graph = TypeGraph::build(index, filter);
    let Some(file) = index.files().iter().find(|file| file.path == path) else {
        return Vec::new();
    };
    usages::declarations(text)
        .into_iter()
        .filter_map(|decl| {
            if decl.kind == DeclKind::Function {
                return None;
            }
            let symbol = file.symbols.iter().find(|symbol| {
                symbol.start == u32::from(decl.range.start())
                    && symbol.end == u32::from(decl.range.end())
                    && match decl.kind {
                        DeclKind::Class => symbol.kind.is_class_like(),
                        DeclKind::Method => symbol.kind == PhpSymbolKind::Method,
                        DeclKind::Function => false,
                    }
            })?;
            let (hits, bounded): (Vec<_>, _) = match decl.kind {
                DeclKind::Class => {
                    let subs = graph.all_subtypes(&symbol.fqn);
                    let bounded = subs.len() >= 2000;
                    (
                        subs.iter()
                            .filter_map(|fqn| index.class(fqn, filter))
                            .collect(),
                        bounded,
                    )
                }
                DeclKind::Method => {
                    let (class, method) = symbol.fqn.split_once("::")?;
                    let bounded = graph.all_subtypes(class).len() >= 2000;
                    (
                        graph.overriding_methods(index, filter, class, method),
                        bounded,
                    )
                }
                DeclKind::Function => return None,
            };
            let locations: Vec<_> = hits
                .into_iter()
                .map(|hit| {
                    (
                        hit.file.path.clone(),
                        TextRange::new(
                            TextSize::new(hit.symbol.start),
                            TextSize::new(hit.symbol.end),
                        ),
                        hit.symbol.name.clone(),
                    )
                })
                .collect();
            let lens = PhpImplementorLens {
                range: decl.range,
                declaration: decl.declaration,
                line: text[..usize::from(decl.range.start())]
                    .matches('\n')
                    .count(),
                name: decl.name,
                count: locations.len(),
                bounded,
            };
            Some((lens, locations))
        })
        .collect()
}

impl IdeApp {
    fn php_doc_options(&self, i: usize) -> DocOptions {
        let d = &self.settings.editor.preferences.php_doc;
        let style = self.php_style_for(self.tabs[i].state.path.as_deref());
        DocOptions {
            native_types: d.native_types,
            throws: d.throws,
            use_fqcn: style.flag("PHPDOC_USE_FQCN"),
            generate_return_void: style.flag("PHPDOC_GENERATE_RETURN_VOID"),
        }
    }

    fn php_doc_throws_policy(&self) -> phpdoc_gen::ThrowsPolicy {
        phpdoc_gen::ThrowsPolicy {
            depth: self
                .settings
                .inspections
                .php_doc_throws_depth
                .min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH)
                .min(64) as u8,
            // These editor commands are synchronous; background API consumers
            // can attach their task's cancellation token to the same policy.
            cancellation: None,
        }
    }

    /// Gives the PHP editor `i` the semantic model's PHPDoc tags for its
    /// `/**` stub (called from the PHP tick).
    pub(super) fn php_doc_provider(&mut self, i: usize) {
        if !self.settings.php_language_server.native_code_insight() {
            self.tabs[i].state.phpdoc_tags = None;
            return;
        }
        let db = self.php_db();
        let path = self.tabs[i]
            .state
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.php"));
        let options = self.php_doc_options(i);
        let unchecked = self.settings.inspections.php_unchecked_exceptions.clone();
        let throws_policy = self.php_doc_throws_policy();
        self.tabs[i].state.phpdoc_tags = Some(crate::editor::state::PhpDocTagsProvider(Arc::new(
            move |text: &str, offset: usize| {
                db.set_overlay(path.clone(), text);
                phpdoc_gen::doc_tags_with_policy(
                    &db,
                    &path,
                    TextSize::new(offset as u32),
                    options,
                    &unchecked,
                    &throws_policy,
                )
            },
        )));
    }

    /// Generate › PHPDoc Comment: a new block, or the existing one updated.
    pub(super) fn php_generate_phpdoc(&mut self, i: usize) {
        let path = self.php_doc_path(i);
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        let caret = self.tabs[i].state.primary().head();
        match phpdoc_gen::generate_or_update_with_policy(
            &db,
            &path,
            caret,
            self.php_doc_options(i),
            &self.settings.inspections.php_unchecked_exceptions,
            &self.php_doc_throws_policy(),
        ) {
            Some((range, doc)) => {
                let text = self.tabs[i].state.doc.text();
                let doc =
                    function_doc_from_template(&text, caret, range, &doc, &self.template_set())
                        .unwrap_or(doc);
                self.tabs[i]
                    .state
                    .apply_text_edits(vec![(range, doc)], "Generate PHPDoc");
            }
            None => {
                self.set_status("The PHPDoc comment is up to date (or no declaration at the caret)")
            }
        }
    }

    /// Alt+Enter on a declaration line or in its doc comment: "Generate
    /// PHPDoc comment" / "Update PHPDoc comment".
    pub(super) fn php_doc_intentions(
        &mut self,
        i: usize,
    ) -> Vec<rustphp_analysis::inspections::QuickFix> {
        if self.tabs[i].state.language != Language::Php
            || !self.settings.php_language_server.native_code_insight()
        {
            return Vec::new();
        }
        let path = self.php_doc_path(i);
        let text = self.tabs[i].state.doc.text();
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        let caret = self.tabs[i].state.primary().head();
        let Some((range, doc)) = phpdoc_gen::generate_or_update_with_policy(
            &db,
            &path,
            caret,
            self.php_doc_options(i),
            &self.settings.inspections.php_unchecked_exceptions,
            &self.php_doc_throws_policy(),
        ) else {
            return Vec::new();
        };
        let at = usize::from(caret);
        let line_start = text[..at].rfind('\n').map_or(0, |p| p + 1);
        let (title, applies) = if range.is_empty() {
            // The declaration starts on the line below the insertion point.
            let decl_line = usize::from(range.start());
            ("Generate PHPDoc comment", decl_line == line_start)
        } else {
            let after = usize::from(range.end());
            (
                "Update PHPDoc comment",
                range.contains_inclusive(caret) || line_start == after + 1,
            )
        };
        if !applies {
            return Vec::new();
        }
        vec![rustphp_analysis::inspections::QuickFix {
            title: title.into(),
            edits: vec![(range, doc)],
        }]
    }

    /// Generate › PHPDoc Blocks: every undocumented declaration of the
    /// selection, else of the class at the caret, else of the file.
    pub(super) fn php_generate_phpdoc_blocks(&mut self, i: usize) {
        let path = self.php_doc_path(i);
        let text = self.tabs[i].state.doc.text();
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        let state = &self.tabs[i].state;
        let range = if state.has_selection() {
            Some(state.primary().range())
        } else {
            let root = rustphp_syntax::php::parse(&text).syntax_node();
            rustphp_syntax::php::query::enclosing_class(&root, state.primary().head()).map(|c| {
                use rustphp_syntax::php::ast::PhpAstNode;
                c.syntax().text_range()
            })
        };
        let edits = phpdoc_gen::generate_all_with_policy(
            &db,
            &path,
            range,
            self.php_doc_options(i),
            &self.settings.inspections.php_unchecked_exceptions,
            &self.php_doc_throws_policy(),
        );
        if edits.is_empty() {
            self.set_status("Everything is documented");
            return;
        }
        let n = edits.len();
        self.tabs[i]
            .state
            .apply_text_edits(edits, "Generate PHPDoc blocks");
        self.set_status(format!(
            "Added {n} PHPDoc block{}",
            if n == 1 { "" } else { "s" }
        ));
    }

    fn php_doc_path(&self, i: usize) -> PathBuf {
        self.tabs[i]
            .state
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.php"))
    }

    /// Ctrl+B / Ctrl+click on a name in a PHP doc comment (types, `@see`,
    /// `{@link}`): its declaration.
    pub(super) fn php_doc_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Php)
        else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        let (tokens, _) = rustphp_syntax::php::tokenize(&text);
        let in_doc = tokens.iter().any(|t| {
            t.kind == rustphp_syntax::php::PhpTokenKind::DocComment
                && t.range.start() < offset
                && offset < t.range.end()
        });
        if !in_doc || !self.settings.php_language_server.native_code_insight() {
            return false;
        }
        let path = self.php_doc_path(i);
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        match resolve_at(&db, &path, offset).and_then(|r| r.location()) {
            Some(location) => {
                self.navigate_to(&location.path, location.range);
            }
            None => self.set_status("Cannot find declaration to go to"),
        }
        true
    }

    /// External Documentation for a vendor class or member: the package's
    /// documentation (`support.docs`, else `homepage` of its composer.json);
    /// for a runtime class the php.net class page.
    pub(super) fn php_package_doc_url(&mut self, i: usize, offset: TextSize) -> Option<String> {
        if !self.settings.php_language_server.native_code_insight() {
            return None;
        }
        let path = self.php_doc_path(i);
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        let resolved = resolve_at(&db, &path, offset)?;
        let location = resolved.location()?;
        let parts: Vec<_> = location.path.components().collect();
        if let Some(v) = parts.iter().rposition(|c| c.as_os_str() == "vendor") {
            if parts.len() > v + 3 {
                let dir: PathBuf = parts[..v + 3].iter().collect();
                let json: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(dir.join("composer.json")).ok()?)
                        .ok()?;
                return package_doc_url(&json);
            }
        }
        let in_stubs = location
            .path
            .components()
            // TODO(scrub/php-crates): rustphp_core::php_names::is_stubs_dir
            // (also recognises upstream stub checkouts by hash).
            .any(|c| {
                c.as_os_str().to_str().is_some_and(|name| {
                    name == "stubs" || name.starts_with("php-runtime-stubs")
                })
            });
        if in_stubs {
            return stub_doc_url(&resolved);
        }
        None
    }
}

/// The documentation page of a Composer package: `support.docs`, else
/// `support.wiki`, else `homepage`, else its Packagist page (every installed
/// package has one), so Shift+F1 on a vendor symbol always opens something.
fn package_doc_url(json: &serde_json::Value) -> Option<String> {
    let support = &json["support"];
    support["docs"]
        .as_str()
        .or_else(|| support["wiki"].as_str())
        .or_else(|| json["homepage"].as_str())
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| {
            let name = json["name"].as_str()?.trim();
            let (vendor, package) = name.split_once('/')?;
            let ok = |part: &str| {
                part.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            };
            (ok(vendor) && ok(package))
                .then(|| format!("https://packagist.org/packages/{vendor}/{package}"))
        })
}

/// The php.net manual page of a runtime symbol declared in the bundled
/// stubs: `class.<name>.php`, `<class>.<method>.php`, `function.<name>.php`,
/// constants on the class page.
fn stub_doc_url(resolved: &Resolved) -> Option<String> {
    let slug = |fqn: &str| {
        fqn.trim_start_matches('\\')
            .to_ascii_lowercase()
            .replace(['\\', '_'], "-")
    };
    match resolved {
        Resolved::Class { fqn, .. } => Some(format!(
            "https://www.php.net/manual/en/class.{}.php",
            slug(fqn)
        )),
        Resolved::Function { fqn, .. } => Some(format!(
            "https://www.php.net/manual/en/function.{}.php",
            slug(fqn)
        )),
        Resolved::Member(member) => {
            let class = slug(&member.class.fqn);
            Some(match member.kind {
                MemberKind::Method => format!(
                    "https://www.php.net/manual/en/{class}.{}.php",
                    slug(&member.name)
                ),
                MemberKind::Property | MemberKind::Constant | MemberKind::EnumCase => {
                    format!("https://www.php.net/manual/en/class.{class}.php")
                }
            })
        }
        Resolved::Constant { .. } | Resolved::Variable { .. } => None,
    }
}

#[cfg(test)]
mod external_doc_tests {
    use super::*;

    #[test]
    fn package_docs_fall_back_to_wiki_homepage_and_packagist() {
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(
            package_doc_url(&json(
                r#"{"name":"a/b","homepage":"https://h","support":{"docs":"https://d","wiki":"https://w"}}"#
            ))
            .as_deref(),
            Some("https://d")
        );
        assert_eq!(
            package_doc_url(&json(
                r#"{"name":"a/b","homepage":"https://h","support":{"wiki":"https://w"}}"#
            ))
            .as_deref(),
            Some("https://w")
        );
        assert_eq!(
            package_doc_url(&json(r#"{"name":"a/b","homepage":"https://h"}"#)).as_deref(),
            Some("https://h")
        );
        assert_eq!(
            package_doc_url(&json(r#"{"name":"monolog/monolog","homepage":"ftp://x"}"#)).as_deref(),
            Some("https://packagist.org/packages/monolog/monolog")
        );
        assert_eq!(package_doc_url(&json(r#"{"name":"../x"}"#)), None);
        assert_eq!(package_doc_url(&json(r#"{"description":"no name"}"#)), None);
    }

    #[test]
    fn stub_symbols_open_their_php_net_pages() {
        assert_eq!(
            stub_doc_url(&Resolved::Class {
                fqn: "\\DateTimeImmutable".into(),
                class: None
            })
            .as_deref(),
            Some("https://www.php.net/manual/en/class.datetimeimmutable.php")
        );
        assert_eq!(
            stub_doc_url(&Resolved::Function {
                fqn: "array_map".into(),
                function: None
            })
            .as_deref(),
            Some("https://www.php.net/manual/en/function.array-map.php")
        );
    }
}

impl IdeApp {
    /// Snapshot the current PHP index and every open PHP editor for Code Vision.
    pub(super) fn php_vision_inputs(
        &self,
    ) -> (
        Option<Arc<crate::php_index::PhpIndexBuild>>,
        Vec<(PathBuf, String)>,
    ) {
        let build = self.php_index.current();
        let open = self
            .tabs
            .iter()
            .filter(|t| t.state.language == Language::Php)
            .filter_map(|t| Some((t.state.path.clone()?, t.state.doc.text())))
            .collect();
        (build, open)
    }

    /// Background producer; the same hierarchy query is used on click.
    pub(super) fn php_implementor_lenses(
        build: Option<Arc<crate::php_index::PhpIndexBuild>>,
        open: Vec<(PathBuf, String)>,
        path: PathBuf,
        text: String,
    ) -> Vec<PhpImplementorLens> {
        let mut open = open;
        if !open.iter().any(|(p, _)| *p == path) {
            open.push((path.clone(), text.clone()));
        }
        let filter = build
            .as_ref()
            .map_or_else(PhpIndexFilter::default, |b| b.plan.filter.clone());
        let index = build
            .as_ref()
            .map_or_else(PhpIndex::default, |b| b.index.clone());
        let index = php_vision_index(index, &open);
        php_implementations(&index, &filter, &path, &text)
            .into_iter()
            .map(|(lens, _)| lens)
            .collect()
    }

    /// Revalidate the editor version and the hierarchy before showing results.
    pub(super) fn php_code_vision_find_implementors(
        &mut self,
        target: crate::editor::code_vision_view::FindUsagesTarget,
    ) {
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.state.doc.identity() == target.document)
        else {
            return;
        };
        let state = &self.tabs[i].state;
        if state.doc.version() != target.version || state.path.as_ref() != Some(&target.path) {
            return;
        }
        let text = state.doc.text();
        let (build, mut open) = self.php_vision_inputs();
        if !open.iter().any(|(p, _)| *p == target.path) {
            open.push((target.path.clone(), text.clone()));
        }
        let filter = build
            .as_ref()
            .map_or_else(PhpIndexFilter::default, |b| b.plan.filter.clone());
        let index = build
            .as_ref()
            .map_or_else(PhpIndex::default, |b| b.index.clone());
        let index = php_vision_index(index, &open);
        let Some((lens, locations)) = php_implementations(&index, &filter, &target.path, &text)
            .into_iter()
            .find(|(lens, _)| lens.declaration == target.range && lens.name == target.name)
        else {
            return;
        };
        let mut found = Vec::new();
        for (path, range, symbol_name) in locations {
            let source = open
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, text)| text.clone())
                .or_else(|| std::fs::read_to_string(&path).ok());
            let Some(source) = source else { continue };
            let start = usize::from(range.start());
            let end = usize::from(range.end());
            if !source
                .get(start..end)
                .is_some_and(|name| name.eq_ignore_ascii_case(&symbol_name))
            {
                continue;
            }
            let line_start = source[..start].rfind('\n').map_or(0, |p| p + 1);
            let line_end = source[end..].find('\n').map_or(source.len(), |p| end + p);
            found.push(rustphp_semantic::usages::Usage {
                path,
                range,
                line: source[..start].matches('\n').count(),
                column: start - line_start,
                line_text: source[line_start..line_end].to_string(),
                is_write: false,
                is_definition: true,
                dynamic: false,
                non_code: false,
            });
        }
        self.usages_title = format!("Implementors of '{}' ({})", lens.name, found.len());
        self.set_status(format!("{} implementor(s) of '{}'", found.len(), lens.name));
        self.usages = found;
        self.bottom = Some(BottomTool::Find);
    }

    /// A Code Vision usage count clicked in a PHP editor: the references to
    /// that declaration in the Find tool window.
    pub(super) fn php_code_vision_find(
        &mut self,
        target: crate::editor::code_vision_view::FindUsagesTarget,
    ) {
        use rustphp_semantic::php::usages;
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.state.doc.identity() == target.document)
        else {
            return;
        };
        let text = self.tabs[i].state.doc.text();
        let Some(decl) = usages::declarations(&text)
            .into_iter()
            .find(|d| d.range == target.range)
        else {
            return;
        };
        let mut files: Vec<(PathBuf, String)> = self
            .tabs
            .iter()
            .filter(|t| t.state.language == Language::Php)
            .filter_map(|t| Some((t.state.path.clone()?, t.state.doc.text())))
            .collect();
        if let Some(build) = self.php_index.current() {
            for f in build.index.files() {
                if f.origin == rustphp_index::php::PhpOrigin::Project
                    && !files.iter().any(|(p, _)| *p == f.path)
                {
                    if let Ok(t) = std::fs::read_to_string(&f.path) {
                        files.push((f.path.clone(), t));
                    }
                }
            }
        }
        let mut found = Vec::new();
        for (path, file_text) in &files {
            for range in usages::find_in(&decl, &target.path, path, file_text) {
                let start = usize::from(range.start());
                let line_start = file_text[..start].rfind('\n').map_or(0, |p| p + 1);
                let line_end = file_text[start..]
                    .find('\n')
                    .map_or(file_text.len(), |p| start + p);
                found.push(rustphp_semantic::usages::Usage {
                    path: path.clone(),
                    range,
                    line: file_text[..start].matches('\n').count(),
                    column: start - line_start,
                    line_text: file_text[line_start..line_end].to_string(),
                    is_write: false,
                    is_definition: false,
                    dynamic: true,
                    non_code: false,
                });
            }
        }
        self.usages_title = format!("Usages of '{}' ({})", target.name, found.len());
        self.set_status(format!("{} usage(s) of '{}'", found.len(), target.name));
        self.usages = found;
        self.bottom = Some(BottomTool::Find);
    }

    /// Code Vision usage counts for the active PHP editor: declarations of
    /// the file counted over the project's PHP files in the background.
    pub(super) fn php_code_vision_usages(
        &mut self,
        i: usize,
    ) -> Option<Vec<rustphp_search::code_vision::UsageLens>> {
        let key = (
            self.tabs[i].state.doc.identity(),
            self.tabs[i].state.doc.version(),
            self.php_index.generation(),
        );
        if let Some((k, job)) = &mut self.php_editor_vision {
            if *k == key {
                if let Some(Ok(lenses)) = job.try_result() {
                    let lenses = lenses.clone();
                    return Some(lenses);
                }
                return None;
            }
        }
        let path = self.php_doc_path(i);
        let text = self.tabs[i].state.doc.text();
        let files: Vec<PathBuf> = self
            .php_index
            .current()
            .map(|b| {
                b.index
                    .files()
                    .iter()
                    .filter(|f| f.origin == rustphp_index::php::PhpOrigin::Project)
                    .map(|f| f.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let open: Vec<(PathBuf, String)> = self
            .tabs
            .iter()
            .filter(|t| t.state.language == Language::Php)
            .filter_map(|t| Some((t.state.path.clone()?, t.state.doc.text())))
            .collect();
        let handle = rustphp_core::TaskManager::global()
            .task("PHP usage counts")
            .hidden()
            .spawn(move |progress| {
                use rustphp_semantic::php::usages;
                let decls = usages::declarations(&text);
                let mut counts = vec![0; decls.len()];
                let mut seen = std::collections::HashSet::new();
                for (p, t) in &open {
                    seen.insert(p.clone());
                    usages::count_in(&decls, &path, p, t, &mut counts);
                }
                if !seen.contains(&path) {
                    usages::count_in(&decls, &path, &path, &text, &mut counts);
                    seen.insert(path.clone());
                }
                for p in files.iter().filter(|p| !seen.contains(*p)) {
                    progress.check()?;
                    if let Ok(t) = std::fs::read_to_string(p) {
                        usages::count_in(&decls, &path, p, &t, &mut counts);
                    }
                }
                let line_of = |offset: TextSize| text[..usize::from(offset)].matches('\n').count();
                Ok(decls
                    .into_iter()
                    .zip(counts)
                    .map(|(d, usages)| rustphp_search::code_vision::UsageLens {
                        range: d.range,
                        declaration: d.declaration,
                        line: line_of(d.range.start()),
                        name: d.name,
                        usages,
                    })
                    .collect())
            });
        self.php_editor_vision = Some((key, handle));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn php_app(text: &str) -> (IdeApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.php");
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        (app, dir)
    }

    const CODE: &str = "<?php\nnamespace App;\n\nclass Repo\n{\n    /**\n     * @throws \\RuntimeException\n     */\n    public function find(int $id): Repo { return $this; }\n}\n\nfunction load(Repo $r, $n = 2)\n{\n    return $r->find($n);\n}\n";

    #[test]
    fn phpdoc_generation_uses_file_style_including_editorconfig() {
        let code = "<?php
namespace Demo;
function target(): void {}";
        let (mut app, dir) = php_app(code);
        app.settings.code_style.php.set("PHPDOC_USE_FQCN", "true");
        assert!(app.php_doc_options(0).use_fqcn);
        assert!(!app.php_doc_options(0).generate_return_void);
        std::fs::write(dir.path().join(".editorconfig"), "root = true\n[*.php]\nij_php_phpdoc_use_fqcn = false\nij_php_phpdoc_generate_return_void = true\n").unwrap();
        rustphp_settings::editorconfig::invalidate_cache();
        let options = app.php_doc_options(0);
        assert!(!options.use_fqcn);
        assert!(options.generate_return_void);
        app.tabs[0]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                code.find("function").unwrap() as u32,
            ))]);
        app.php_generate_phpdoc(0);
        assert!(app.tabs[0].state.doc.text().contains("@return void"));
    }

    #[test]
    fn generate_phpdoc_uses_project_function_template_without_losing_inferred_tags() {
        use rustphp_templates::file::{self as ft, FileTemplate, TemplateStore};

        let (mut app, dir) = php_app(CODE);
        let mut store = TemplateStore::default();
        store.upsert(
            true,
            FileTemplate::new(
                "PHP Function Doc Comment",
                "php",
                "",
                "/**\n * Project function documentation\n${PARAM_DOC}\n * @return ${TYPE_HINT}\n */",
                "",
            ),
        );
        ft::save_store(&ft::project_store_path(dir.path()), &store).unwrap();
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                CODE.find("function load").unwrap() as u32,
            ))]);
        app.php_generate_phpdoc(i);
        let generated = app.tabs[i].state.doc.text();
        assert!(
            generated.contains(" * Project function documentation"),
            "{generated}"
        );
        assert!(generated.contains(" * @param Repo $r"), "{generated}");
        assert!(generated.contains(" * @param int $n"), "{generated}");
        assert!(generated.contains(" * @return Repo"), "{generated}");
        assert!(
            generated.matches("@throws \\RuntimeException").count() == 1,
            "default UI policy keeps the authored tag but must not add another: {generated}"
        );
        assert!(app.tabs[i].state.undo());
        assert_eq!(app.tabs[i].state.doc.text(), CODE);
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                CODE.find("function find").unwrap() as u32,
            ))]);
        app.php_generate_phpdoc(i);
        let updated = app.tabs[i].state.doc.text();
        assert!(updated.contains(" * @param int $id"), "{updated}");
        assert!(
            updated.contains(" * @throws \\RuntimeException"),
            "{updated}"
        );
        assert!(!updated.contains("Project function documentation"));

        let (mut default_app, _dir) = php_app(CODE);
        let i = default_app.active.unwrap();
        default_app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                CODE.find("function load").unwrap() as u32,
            ))]);
        default_app.php_generate_phpdoc(i);
        let generated = default_app.tabs[i].state.doc.text();
        assert!(generated.contains(" * @param Repo $r"), "{generated}");
        assert!(!generated.contains("Project function documentation"));
    }

    #[test]
    fn stub_generate_and_doc_navigation() {
        let (mut app, _dir) = php_app(CODE);
        let i = app.active.unwrap();
        app.php_doc_provider(i);
        // `/**` + Enter above `function load` gets the semantic tags.
        let at = CODE.find("function load").unwrap();
        app.tabs[i].state.apply_text_edits(
            vec![(TextRange::empty(TextSize::new(at as u32)), "/**\n".into())],
            "t",
        );
        let caret = TextSize::new((at + 3) as u32);
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(caret)]);
        let opts = app.edit_options();
        app.tabs[i].state.newline(&opts);
        let text = app.tabs[i].state.doc.text();
        assert!(
            text.contains("/**\n * \n * @param Repo $r\n * @param int $n\n * @return Repo\n */\nfunction load"),
            "{text}"
        );
        // Generate › PHPDoc Comment on an undocumented function updates nothing twice.
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                text.find("function load").unwrap() as u32,
            ))]);
        app.php_generate_phpdoc(i);
        assert_eq!(
            app.tabs[i]
                .state
                .doc
                .text()
                .matches("@param Repo $r")
                .count(),
            1
        );
        // Doc navigation: `Repo` in the generated `@param` goes to the class.
        let text = app.tabs[i].state.doc.text();
        let at = text.find("@param Repo").unwrap() + "@param ".len() + 1;
        assert!(app.php_doc_navigation(TextSize::new(at as u32)));
        let caret = usize::from(
            app.tabs[app.active.unwrap()]
                .state
                .primary()
                .range()
                .start(),
        );
        assert!(
            text[caret..].starts_with("Repo\n{"),
            "{}",
            &text[caret..caret + 10]
        );
        // Blocks for the whole file.
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(0))]);
        app.php_generate_phpdoc_blocks(i);
        assert!(app.tabs[i]
            .state
            .doc
            .text()
            .contains("/**\n * Class Repo\n */\nclass Repo"));
    }

    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_doc_intention_and_code_vision_usages() {
        let (mut app, _dir) = php_app(CODE);
        let i = app.active.unwrap();
        let at = CODE.find("function load").unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(at as u32))]);
        let fixes = app.php_doc_intentions(i);
        assert!(fixes
            .iter()
            .any(|fix| fix.title == "Generate PHPDoc comment"));

        let declaration = rustphp_semantic::php::usages::declarations(CODE)
            .into_iter()
            .find(|decl| decl.name == "Repo")
            .unwrap();
        let state = &app.tabs[i].state;
        let target = crate::editor::code_vision_view::FindUsagesTarget {
            document: state.doc.identity(),
            version: state.doc.version(),
            path: state.path.clone().unwrap(),
            range: declaration.range,
            name: declaration.name,
        };
        app.php_code_vision_find(target);
        assert!(app
            .usages
            .iter()
            .any(|usage| usage.line_text.contains("Repo $r")));
        assert!(matches!(app.bottom, Some(BottomTool::Find)));
    }

    #[test]
    fn php_implementors_distinguish_types_and_methods_and_use_open_overlays() {
        let path = PathBuf::from("/vision/base.php");
        let child = PathBuf::from("/vision/child.php");
        let base = "<?php\nnamespace App;\ninterface Contract { public function run(); }\nclass Base implements Contract { public function run() {} }\n";
        let disk = "<?php namespace App; class Old extends Base {}";
        let unsaved = "<?php namespace App; class Child extends Base { public function run() {} } class Grandchild extends Child {}";
        let mut index = PhpIndex::default();
        index.insert(
            path.clone(),
            PhpOrigin::Project,
            rustphp_index::php::scan(base),
        );
        index.insert(
            child.clone(),
            PhpOrigin::Project,
            rustphp_index::php::scan(disk),
        );
        let overlay = php_vision_index(index.clone(), &[(child.clone(), unsaved.into())]);
        let results = php_implementations(&overlay, &PhpIndexFilter::default(), &path, base);
        let by_name = |name: &str, is_method: bool| {
            results.iter().find(|(lens, _)| {
                lens.name == name
                    && base[usize::from(lens.declaration.start())..].starts_with(if is_method {
                        "public"
                    } else {
                        "class"
                    })
            })
        };
        let class = by_name("Base", false).unwrap();
        assert_eq!(class.0.count, 2);
        assert!(class.1.iter().all(|(p, _, _)| p == &child));
        let contract = results
            .iter()
            .find(|(lens, _)| lens.name == "Contract")
            .unwrap();
        assert_eq!(contract.0.count, 3);
        let methods: Vec<_> = results
            .iter()
            .filter(|(lens, _)| lens.name == "run")
            .collect();
        assert_eq!(methods.len(), 2);
        assert_eq!(methods[0].0.count, 2); // Base and Child implement Contract::run.
        assert_eq!(methods[1].0.count, 1); // Child overrides Base::run.
        let stale = php_implementations(&index, &PhpIndexFilter::default(), &path, base);
        assert_eq!(
            stale
                .iter()
                .find(|(lens, _)| lens.name == "Base")
                .unwrap()
                .0
                .count,
            1
        );
    }

    #[test]
    fn php_implementor_click_rejects_stale_editor_version() {
        let (mut app, _dir) = php_app("<?php class ParentType {}\n");
        let i = app.active.unwrap();
        let state = &app.tabs[i].state;
        let target = crate::editor::code_vision_view::FindUsagesTarget {
            document: state.doc.identity(),
            version: state.doc.version() + 1,
            path: state.path.clone().unwrap(),
            range: rustphp_semantic::php::usages::declarations(&state.doc.text())[0].declaration,
            name: "ParentType".into(),
        };
        app.php_code_vision_find_implementors(target);
        assert!(app.usages.is_empty());
        assert!(!matches!(app.bottom, Some(BottomTool::Find)));
    }

    #[test]
    fn reader_mode_regions_for_phpdoc_in_vendor_files() {
        use crate::editor::doc_render;
        let roots = [PathBuf::from("/proj")];
        assert!(doc_render::opens_read_only(
            std::path::Path::new("/proj/vendor/acme/lib/src/A.php"),
            &[],
            &roots
        ));
        assert!(!doc_render::opens_read_only(
            std::path::Path::new("/proj/src/A.php"),
            &[],
            &roots
        ));
        let mut state = crate::editor::EditorState::from_text(
            "<?php\n/**\n * Summary.\n * @param int $a The a\n */\nfunction f($a) {}\n$x = 1; /** inline */\n",
            Language::Php,
        );
        let regions = doc_render::regions(&mut state);
        assert_eq!(regions.len(), 1);
        assert_eq!((regions[0].first_line, regions[0].last_line), (1, 4));
    }

    #[test]
    fn unchecked_policy_changes_refresh_cached_inspection_options_without_index_edits() {
        let (mut app, _dir) = php_app(CODE);
        let before = app.php_options();
        assert_eq!(
            before.unchecked_exceptions.as_ref().unwrap(),
            &app.settings.inspections.php_unchecked_exceptions
        );
        let expected = rustphp_semantic::php::exceptions::DEFAULT_UNCHECKED
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        assert_eq!(app.settings.inspections.php_unchecked_exceptions, expected);
        app.settings.inspections.php_unchecked_exceptions.clear();
        let after = app.php_options();
        assert_eq!(after.unchecked_exceptions, Some(Vec::new()));
        assert!(!Arc::ptr_eq(&before, &after));
    }
}
