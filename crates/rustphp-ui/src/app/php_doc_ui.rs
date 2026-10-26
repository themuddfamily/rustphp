//! PHPDoc in the editor (roadmap "PHPDoc generation", "PHPDoc editing",
//! "Bundled PHP documentation"): the semantic `/**` stub, Generate › PHPDoc
//! Comment / PHPDoc Blocks, navigation from names in doc comments, package
//! documentation URLs for External Documentation, and Code Vision usage
//! counts for PHP declarations.

use super::*;
use rustphp_semantic::php::phpdoc_gen::{self, DocOptions};
use rustphp_semantic::php::query::{resolve_at, Resolved};

impl IdeApp {
    fn php_doc_options(&self) -> DocOptions {
        let d = &self.settings.editor.preferences.php_doc;
        DocOptions {
            native_types: d.native_types,
            throws: d.throws,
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
        let options = self.php_doc_options();
        self.tabs[i].state.phpdoc_tags = Some(crate::editor::state::PhpDocTagsProvider(Arc::new(
            move |text: &str, offset: usize| {
                db.set_overlay(path.clone(), text);
                phpdoc_gen::doc_tags(&db, &path, TextSize::new(offset as u32), options)
            },
        )));
    }

    /// Generate › PHPDoc Comment: a new block, or the existing one updated.
    pub(super) fn php_generate_phpdoc(&mut self, i: usize) {
        let path = self.php_doc_path(i);
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        let caret = self.tabs[i].state.primary().head();
        match phpdoc_gen::generate_or_update(&db, &path, caret, self.php_doc_options()) {
            Some(edit) => {
                self.tabs[i]
                    .state
                    .apply_text_edits(vec![edit], "Generate PHPDoc");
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
        let Some((range, doc)) =
            phpdoc_gen::generate_or_update(&db, &path, caret, self.php_doc_options())
        else {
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
        let edits = phpdoc_gen::generate_all(&db, &path, range, self.php_doc_options());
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
                return json["support"]["docs"]
                    .as_str()
                    .or_else(|| json["homepage"].as_str())
                    .map(str::to_string);
            }
        }
        let in_stubs = location
            .path
            .components()
            .any(|c| matches!(c.as_os_str().to_str(), Some("rustphp-stubs" | "stubs")));
        if in_stubs {
            if let Resolved::Class { fqn, .. } = &resolved {
                return Some(format!(
                    "https://www.php.net/manual/en/class.{}.php",
                    fqn.to_ascii_lowercase().replace('\\', "-")
                ));
            }
        }
        None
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
            text.contains("/**\n * \n * @param Repo $r\n * @param int $n\n * @return Repo\n * @throws \\RuntimeException\n */\nfunction load"),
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
}
