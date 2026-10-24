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
            for (key, value) in &props.unsupported_ide {
                if key.starts_with("ij_php_") {
                    style.import_editorconfig_property(key, value);
                }
            }
        }
        style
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
        let style = self.php_style_for(tab.state.path.as_deref());
        let range = (use_selection && tab.state.primary().has_selection()).then(|| {
            let range = tab.state.primary().range();
            let start = usize::from(range.start()).min(text.len());
            let end = usize::from(range.end()).min(text.len());
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
            TextRange::new((line_start as u32).into(), (line_end as u32).into())
        });
        match php_format::php_format_edits(&text, &style, range) {
            Ok(edits) => self.php_apply(index, edits, "Reformat Code", "Code reformatted"),
            Err(error) => self.set_status(format!("Cannot reformat: {error}")),
        }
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
        let style = self.php_style_for(tab.state.path.as_deref());
        match php_format::arrange::php_rearrange_edits(&text, &style) {
            Ok(edits) => self.php_apply(index, edits, "Rearrange Code", "Code rearranged"),
            Err(error) => self.set_status(format!("Cannot rearrange: {error}")),
        }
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
