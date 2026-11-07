//! Native PHP Reformat Code (file or selection), Optimize Imports and
//! Rearrange Code, driven by Settings › Code Style › PHP
//! (`settings.code_style.php`) with `.editorconfig` overrides (`indent_*`,
//! `tab_width`, `max_line_length` and `ij_php_*`).
use super::*;
use rustphp_format::php::{self as php_format, PhpEdit};
use rustphp_settings::php_style::PhpStyle;

impl IdeApp {
    /// The PHP code style for a file: the scheme plus its EditorConfig.
    pub(super) fn php_style_for(&self, path: Option<&Path>) -> PhpStyle {
        let mut style = self.settings.code_style.php.clone();
        if let Some(path) = path {
            let props = self.settings.editor.editorconfig_for(path);
            if let Some(indent) = &props.indent_style {
                style.import_editorconfig_property("indent_style", indent);
            }
            if let Some(size) = props.indent_size {
                style.import_editorconfig_property("indent_size", &size.to_string());
            }
            if let Some(width) = props.tab_width {
                style.import_editorconfig_property("tab_width", &width.to_string());
            }
            if let Some(length) = props.max_line_length {
                style.import_editorconfig_property("max_line_length", &length.to_string());
            }
            if let Some(size) = props.ide.continuation_indent_size {
                style
                    .import_editorconfig_property("ij_continuation_indent_size", &size.to_string());
            }
            for (key, value) in [
                ("ij_smart_tabs", props.ide.smart_tabs),
                ("ij_wrap_on_typing", props.ide.wrap_on_typing),
                (
                    "ij_formatter_tags_enabled",
                    props.ide.formatter_tags_enabled,
                ),
            ] {
                if let Some(value) = value {
                    style.import_editorconfig_property(key, &value.to_string());
                }
            }
            // `ij_php_*` and the generic `ij_*` keys the PHP style knows.
            for (key, value) in &props.unsupported_ide {
                if key.starts_with("ij_") {
                    style.import_editorconfig_property(key, value);
                }
            }
        }
        style
    }

    /// Optimize Imports on `text` for the save and commit actions: the
    /// style-aware optimizer, else (file does not parse) the text-level one.
    pub(super) fn php_optimized_imports_text(&self, path: Option<&Path>, text: &str) -> String {
        let style = self.php_style_for(path);
        php_format::imports::optimize_php_imports(text, &style)
            .unwrap_or_else(|_| rustphp_run::php::imports::optimize_imports(text))
    }

    fn php_apply(&mut self, index: usize, edits: Vec<PhpEdit>, label: &str, done: &str) {
        if edits.is_empty() {
            self.set_status(match label {
                "Optimize Imports" => "Imports are already optimized",
                "Rearrange Code" => "Members are already arranged",
                _ => "Already formatted",
            });
            return;
        }
        let original = self.tabs[index].state.doc.text();
        let changed = {
            let formatted = php_format::apply(&original, &edits);
            crate::editor::save_actions::changed_lines(&original, &formatted).len()
        };
        self.tabs[index].state.apply_text_edits(
            edits
                .into_iter()
                .map(|edit| (edit.range, edit.text))
                .collect(),
            label,
        );
        self.set_status(format!("{done}: {changed} lines changed"));
        self.editor_format_notification(done);
    }

    /// Ctrl+Alt+L in a PHP file: the native formatter on the selection (its
    /// whole lines) or the whole file.
    pub(super) fn php_reformat(&mut self, index: usize, use_selection: bool) {
        let tab = &self.tabs[index];
        let text = tab.state.doc.text();
        let path = tab.state.path.clone();
        let style = self.php_style_for(path.as_deref());
        let range = (use_selection && tab.state.primary().has_selection()).then(|| {
            let range = tab.state.primary().range();
            let start = usize::from(range.start()).min(text.len());
            let end = usize::from(range.end()).min(text.len());
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
            TextRange::new((line_start as u32).into(), (line_end as u32).into())
        });
        let edits = match php_format::php_format_edits(&text, &style, range) {
            Ok(edits) => edits,
            Err(error) => {
                self.set_status(format!("Cannot reformat: {error}"));
                return;
            }
        };
        let whole_file = range.is_none();
        let rearrange = whole_file && self.settings.code_style.php_reformat_rearrange;
        let optimize = whole_file && self.settings.code_style.php_reformat_optimize_imports;
        if !rearrange && !optimize {
            self.php_apply(index, edits, "Reformat Code", "Code reformatted");
            return;
        }
        // The dialog's "Rearrange code" / "Optimize imports" options: the
        // formatted text is rearranged, then its imports optimized, in one
        // undoable step.
        let formatted = php_format::apply(&text, &edits);
        let mut output = formatted;
        if rearrange {
            let orders = self.php_supertype_method_orders(path.as_deref(), &output);
            let overridden = |decl: &rustphp_syntax::php::PhpSyntaxNode, name: &str| {
                orders
                    .get(&decl.text_range().start())
                    .and_then(|names| names.iter().position(|n| n.eq_ignore_ascii_case(name)))
            };
            if let Ok(edits) =
                php_format::arrange::php_rearrange_edits_with(&output, &style, &overridden)
            {
                output = php_format::apply(&output, &edits);
            }
        }
        if optimize {
            if let Ok(edits) = php_format::imports::php_import_edits(&output, &style) {
                output = php_format::apply(&output, &edits);
            }
        }
        let edits = if output == text {
            Vec::new()
        } else {
            vec![PhpEdit {
                range: TextRange::new(0.into(), (text.len() as u32).into()),
                text: output,
            }]
        };
        self.php_apply(index, edits, "Reformat Code", "Code reformatted");
    }

    pub(super) fn php_optimize_imports(&mut self, index: usize) {
        if self.tabs[index].state.doc.is_read_only() {
            self.set_status("Cannot optimize read-only imports");
            return;
        }
        let tab = &self.tabs[index];
        let text = tab.state.doc.text();
        let style = self.php_style_for(tab.state.path.as_deref());
        match php_format::imports::php_import_edits(&text, &style) {
            Ok(edits) => self.php_apply(index, edits, "Optimize Imports", "Imports optimized"),
            Err(error) => self.set_status(format!("Cannot optimize imports: {error}")),
        }
    }

    pub(super) fn php_rearrange(&mut self, index: usize) {
        if !self.refresh_file_permissions(index) {
            return;
        }
        let tab = &self.tabs[index];
        let text = tab.state.doc.text();
        let path = tab.state.path.clone();
        let style = self.php_style_for(path.as_deref());
        let orders = self.php_supertype_method_orders(path.as_deref(), &text);
        let overridden = |decl: &rustphp_syntax::php::PhpSyntaxNode, name: &str| {
            orders
                .get(&decl.text_range().start())
                .and_then(|names| names.iter().position(|n| n.eq_ignore_ascii_case(name)))
        };
        match php_format::arrange::php_rearrange_edits_with(&text, &style, &overridden) {
            Ok(edits) => self.php_apply(index, edits, "Rearrange Code", "Code rearranged"),
            Err(error) => self.set_status(format!("Cannot rearrange: {error}")),
        }
    }

    /// For each class-like declaration of `text` (by start offset): the
    /// method names of its supertypes in declaration order (semantic model).
    pub(super) fn php_supertype_method_orders(
        &mut self,
        path: Option<&Path>,
        text: &str,
    ) -> std::collections::HashMap<TextSize, Vec<String>> {
        use rustphp_syntax::php::PhpNodeKind as N;
        let mut out = std::collections::HashMap::new();
        let path = path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("untitled.php"));
        let db = self.php_db();
        db.set_overlay(path.clone(), text);
        let Some(model) = db.file_model(&path) else {
            return out;
        };
        let root = rustphp_syntax::php::parse(text).syntax_node();
        for decl in root.descendants().filter(|n| {
            matches!(
                n.kind().node(),
                Some(N::ClassDecl | N::EnumDecl | N::TraitDecl | N::InterfaceDecl)
            )
        }) {
            let Some(ident) = decl
                .children()
                .find(|c| c.kind().node() == Some(N::Identifier))
            else {
                continue;
            };
            let Some(class) = model
                .classes
                .iter()
                .find(|c| c.location.range == ident.text_range())
            else {
                continue;
            };
            let mut names: Vec<String> = Vec::new();
            for (super_class, _) in db.hierarchy(&class.self_type()).iter().skip(1) {
                for m in &super_class.methods {
                    if !m.magic && !names.iter().any(|n| n.eq_ignore_ascii_case(&m.name)) {
                        names.push(m.name.clone());
                    }
                }
            }
            if !names.is_empty() {
                out.insert(decl.text_range().start(), names);
            }
        }
        out
    }

    /// The active tab when it is a PHP editor.
    pub(super) fn active_php_tab(&self) -> Option<usize> {
        self.active
            .filter(|&i| i < self.tabs.len() && self.tabs[i].state.language == Language::Php)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with(text: &str) -> IdeApp {
        let mut app = IdeApp::new(Settings::default(), None);
        app.push_tab(EditorState::from_text(text, Language::Php));
        app.active = Some(app.tabs.len() - 1);
        app
    }

    #[test]
    fn reformat_code_uses_the_native_php_formatter() {
        let mut app = app_with("<?php\nif($a){\nf();\n}\n");
        app.request_reformat(false);
        assert_eq!(
            app.tabs[0].state.doc.text(),
            "<?php\nif ($a) {\n    f();\n}\n"
        );
        // One undo step restores the original.
        app.tabs[0].state.undo();
        assert_eq!(app.tabs[0].state.doc.text(), "<?php\nif($a){\nf();\n}\n");
    }

    #[test]
    fn reformat_code_with_rearrange_and_optimize_imports_on() {
        let source = "<?php\nuse B\\Unused;\nuse A\\Used;\nclass A extends Used\n{\n    public function f(){}\n    const C = 1;\n}\n";
        let mut app = app_with(source);
        app.settings.code_style.php_reformat_rearrange = true;
        app.settings.code_style.php_reformat_optimize_imports = true;
        app.request_reformat(false);
        assert_eq!(
            app.tabs[0].state.doc.text(),
            "<?php\nuse A\\Used;\n\nclass A extends Used\n{\n    const C = 1;\n\n    public function f()\n    {\n    }\n}\n"
        );
        app.tabs[0].state.undo();
        assert_eq!(app.tabs[0].state.doc.text(), source, "one undo step");
        // A selection reformat never rearranges.
        let mut app =
            app_with("<?php\nclass A\n{\n    public function f() {}\n    const C = 1;\n}\n");
        app.settings.code_style.php_reformat_rearrange = true;
        let start = rustphp_core::TextSize::from(6);
        app.tabs[0].state.carets = vec![crate::editor::Caret::new(
            start,
            start + rustphp_core::TextSize::from(5),
        )];
        app.reformat_code();
        assert!(app.tabs[0]
            .state
            .doc
            .text()
            .contains("function f() {}\n    const C"));
    }

    #[test]
    fn reformat_respects_the_selection_and_the_php_style() {
        let mut app = app_with("<?php\n$a=1;\n$b=2;\n");
        app.settings
            .code_style
            .php
            .set("SPACE_AROUND_ASSIGNMENT_OPERATORS", "false");
        app.reformat_code();
        assert_eq!(app.tabs[0].state.doc.text(), "<?php\n$a=1;\n$b=2;\n");
        app.settings
            .code_style
            .php
            .set("SPACE_AROUND_ASSIGNMENT_OPERATORS", "true");
        let start = rustphp_core::TextSize::from(12);
        app.tabs[0].state.carets = vec![crate::editor::Caret::new(
            start,
            start + rustphp_core::TextSize::from(3),
        )];
        app.reformat_code();
        assert_eq!(app.tabs[0].state.doc.text(), "<?php\n$a=1;\n$b = 2;\n");
    }

    #[test]
    fn php_on_type_style_is_opt_in_and_respects_editorconfig_disable() {
        let mut app = app_with("<?php\nif ($a) { foo(); }\n");
        assert!(app.edit_options_for(0).php_format_on_type.is_none());
        app.settings
            .code_style
            .php
            .set("REFORMAT_ON_TYPING", "true");
        assert!(app.edit_options_for(0).php_format_on_type.is_some());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".editorconfig"),
            "root=true\n[*.php]\nij_formatter_enabled=false\n",
        )
        .unwrap();
        app.tabs[0].state.path = Some(dir.path().join("test.php"));
        assert!(app.edit_options_for(0).php_format_on_type.is_none());
    }

    #[test]
    fn optimize_imports_and_rearrange_for_php() {
        let mut app = app_with("<?php\nuse B\\Unused;\nuse A\\Used;\nnew Used();\n");
        app.optimize_imports_action();
        assert_eq!(
            app.tabs[0].state.doc.text(),
            "<?php\nuse A\\Used;\nnew Used();\n"
        );
        let mut app =
            app_with("<?php\nclass A\n{\n    public function f() {}\n    const C = 1;\n}\n");
        app.request_rearrange();
        assert_eq!(
            app.tabs[0].state.doc.text(),
            "<?php\nclass A\n{\n    const C = 1;\n    public function f() {}\n}\n"
        );
    }
}
