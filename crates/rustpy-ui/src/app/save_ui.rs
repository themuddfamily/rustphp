//! Save actions and the status-bar line separator widget (roadmap §0.2, §1.6
//! "Line separators", EditorConfig on save).

use std::collections::HashSet;

use super::*;
use crate::editor::save_actions::{self, SavePolicy};
use rustpy_settings::StripTrailing;
use rustpy_text::LineEnding;

impl IdeApp {
    /// Runs before tab `i` is written: strips trailing spaces (Settings › Editor ›
    /// General › On Save, or EditorConfig `trim_trailing_whitespace`) and adds
    /// the final line break as one undo step, then applies EditorConfig
    /// `end_of_line` and `charset`.
    pub(super) fn apply_save_actions(&mut self, i: usize, baseline_bytes: Option<&[u8]>) -> anyhow::Result<()> {
        let Some(tab) = self.tabs.get(i) else { return Ok(()) };
        let Some(path) = tab.state.path.clone() else { return Ok(()) };
        if tab.state.doc.is_read_only() || tab.image.is_some() {
            return Ok(());
        }
        if path.file_name().is_some_and(|n| n == ".editorconfig") {
            rustpy_settings::editorconfig::invalidate_cache();
        }
        let ec = rustpy_settings::editorconfig::resolve_cached(&path);
        let policy = SavePolicy::resolve(self.settings.editor.strip_trailing_spaces_on_save, self.settings.editor.ensure_newline_at_eof, &ec);
        // Undo can restore a different editor codec after conversion. The
        // verified disk baseline still uses the last successfully written or
        // explicitly reloaded codec; do not reinterpret it as the live format.
        let baseline_encoding = if policy.strip == StripTrailing::ModifiedLines && baseline_bytes.is_some() {
            self.encoding_override(&path).map_err(anyhow::Error::msg)?
        } else { None };
        let tab = &mut self.tabs[i];
        let doc = &tab.state.doc;
        // "Modified lines" are the lines that differ from the file on disk.
        let disk = if policy.strip == StripTrailing::ModifiedLines { baseline_bytes.map(|b| Document::from_bytes_with_policy(b, rustpy_text::SourcePolicy::for_path(&path), baseline_encoding).map(|doc| doc.text())).transpose()? } else { None };
        // Trailing spaces on caret lines stay (the user may be typing there).
        let mut keep: HashSet<usize> = tab.state.carets.iter().map(|c| doc.line_of(c.head())).collect();
        // In Markdown two trailing spaces are a hard line break: keep them.
        if tab.state.language == Language::Markdown {
            keep.extend((0..doc.line_count()).filter(|&l| doc.line_text(l).ends_with("  ")));
        }
        let strings = if policy.strip != StripTrailing::None && tab.state.language.is_pythonic() { save_actions::python_string_ranges(&doc.text()) } else { Vec::new() };
        let edits = save_actions::save_edits(doc, &policy, disk.as_deref(), &keep, &strings);
        // Validate the exact proposed disk representation before touching the
        // live document, its carets, undo history, or format metadata.
        let mut proposed = doc.text();
        for edit in edits.iter().rev() {
            proposed.replace_range(usize::from(edit.range.start())..usize::from(edit.range.end()), &edit.text);
        }
        let ending = policy.line_ending.unwrap_or(doc.line_ending());
        let encoding = policy.encoding.unwrap_or(doc.encoding());
        let bytes = encoding.encode_with_policy(&ending.apply(&proposed), rustpy_text::SourcePolicy::for_path(&path))?;
        if rustpy_text::is_python_source_path(&path) {
            rustpy_text::Encoding::decode_python_source(&bytes)?;
        }
        if !edits.is_empty() {
            tab.state.apply_text_edits(edits.into_iter().map(|e| (e.range, e.text)).collect(), "Save Actions");
        }
        if let Some(le) = policy.line_ending {
            if tab.state.doc.line_ending() != le || tab.state.doc.has_mixed_line_endings() {
                tab.state.doc.set_line_ending(le);
            }
        }
        if let Some(enc) = policy.encoding {
            if enc != tab.state.doc.encoding() {
                tab.state.doc.set_encoding(enc);
            }
        }
        Ok(())
    }

    /// Status-bar line separator of the active editor. Mixed separators show a
    /// warning; choosing a separator converts every line (the file is marked
    /// modified until it is saved).
    pub(super) fn line_separator_widget(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.active.filter(|i| *i < self.tabs.len()) else { return };
        let theme = self.theme.clone();
        let (le, mixed) = (self.tabs[i].state.doc.line_ending(), self.tabs[i].state.doc.has_mixed_line_endings());
        let (text, color) = if mixed { (format!("{} (mixed)", le.label()), theme.warning) } else { (le.label().to_string(), theme.text) };
        let mut chosen: Option<LineEnding> = None;
        let resp = ui.menu_button(egui::RichText::new(text).color(color), |ui| {
            if mixed {
                ui.label(egui::RichText::new("This file mixes line separators").color(theme.warning));
                if ui.button(format!("Convert Line Separators to {}", le.label())).clicked() {
                    chosen = Some(le);
                    ui.close();
                }
                ui.separator();
            }
            ui.label(egui::RichText::new("Line Separator").color(theme.text_dim).small());
            for (label, v) in [("LF - Unix and macOS (\\n)", LineEnding::Lf), ("CRLF - Windows (\\r\\n)", LineEnding::CrLf), ("CR - Classic Mac OS (\\r)", LineEnding::Cr)] {
                if ui.selectable_label(le == v && !mixed, label).clicked() {
                    chosen = Some(v);
                    ui.close();
                }
            }
        });
        let hover = if mixed { format!("Line separators are mixed: saving converts every line to {}. Click to choose another separator.", le.label()) } else { "Line separator: click to convert".to_string() };
        resp.response.on_hover_text(hover);
        if let Some(v) = chosen {
            let tab = &mut self.tabs[i];
            if tab.state.doc.is_read_only() || tab.image.is_some() {
                self.set_status("The file is read-only: its line separators cannot be changed");
                return;
            }
            tab.state.doc.set_line_ending(v);
            let msg = if tab.state.doc.is_modified() { format!("Line separators: {} (save the file to convert it)", v.label()) } else { format!("Line separators: {}", v.label()) };
            self.set_status(msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpy_text::Encoding;

    fn fixture(text: &str, encoding: Encoding, editorconfig: &str) -> (tempfile::TempDir, IdeApp, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.py");
        std::fs::write(&path, encoding.encode(text).unwrap()).unwrap();
        std::fs::write(dir.path().join(".editorconfig"), editorconfig).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.editor.strip_trailing_spaces_on_save = StripTrailing::All;
        settings.editor.ensure_newline_at_eof = true;
        let mut app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        assert_eq!(app.project.as_ref().unwrap().root, dir.path());
        assert!(app.tabs.is_empty());
        app.open_file(&path);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].state.path.as_deref(), Some(path.as_path()));
        (dir, app, path)
    }

    #[test]
    fn failed_save_preflight_preserves_live_text_carets_history_format_and_disk() {
        let (_dir, mut app, path) = fixture("# coding: latin-1\r\nx=1  \r\n# end", Encoding::Latin1, "root=true\n[*]\nend_of_line=lf\ncharset=latin1\n");
        let end = app.tabs[0].state.doc.len();
        app.tabs[0].state.apply_text_edits(vec![(TextRange::empty(end), "😀".into())], "Unrepresentable edit");
        app.tabs[0].state.set_carets(vec![crate::editor::Caret::at(TextSize::new(0))]);
        let doc = &app.tabs[0].state.doc;
        let text = doc.text();
        let version = doc.version();
        let history = doc.undo_history();
        let current = doc.current_history();
        let format = (doc.encoding(), doc.line_ending(), doc.has_mixed_line_endings());
        let carets = app.tabs[0].state.carets.clone();
        let disk = std::fs::read(&path).unwrap();
        let revision = app.disk_revisions[&path];
        assert!(!app.save_tab(0));
        let doc = &app.tabs[0].state.doc;
        assert_eq!(doc.text(), text);
        assert_eq!(doc.version(), version);
        assert_eq!(doc.undo_history(), history);
        assert_eq!(doc.current_history(), current);
        assert_eq!((doc.encoding(), doc.line_ending(), doc.has_mixed_line_endings()), format);
        assert_eq!(app.tabs[0].state.carets, carets);
        assert!(doc.is_modified());
        assert_eq!(std::fs::read(&path).unwrap(), disk);
        assert_eq!(app.disk_revisions[&path], revision);
    }
    #[test]
    fn successful_save_preflight_preserves_multicaret_and_one_undo_cleanup() {
        let original = "a=1  \nb=2  \n# end";
        let (_dir, mut app, path) = fixture(original, Encoding::Utf8, "root=true\n[*]\nend_of_line=crlf\ncharset=utf-8-bom\n");
        let end = app.tabs[0].state.doc.len();
        app.tabs[0].state.set_carets(vec![crate::editor::Caret::at(TextSize::new(0)), crate::editor::Caret::at(end)]);
        assert!(app.save_tab(0));
        let cleaned = "a=1  \nb=2\n# end\n";
        assert_eq!(app.tabs[0].state.doc.text(), cleaned);
        assert_eq!(app.tabs[0].state.carets.len(), 2);
        assert_eq!(std::fs::read(&path).unwrap(), Encoding::Utf8Bom.encode(&LineEnding::CrLf.apply(cleaned)).unwrap());
        assert!(!app.tabs[0].state.doc.is_modified());
        let history = app.tabs[0].state.doc.undo_history();
        let version = app.tabs[0].state.doc.version();
        assert!(app.save_tab(0));
        assert_eq!(app.tabs[0].state.doc.undo_history(), history);
        assert_eq!(app.tabs[0].state.doc.version(), version);
        assert_eq!(app.tabs[0].state.doc.undo_label(), Some("Save Actions"));
        assert!(app.tabs[0].state.doc.undo().is_some());
        assert_eq!(app.tabs[0].state.doc.text(), original);
        assert!(!app.tabs[0].state.doc.can_undo(), "all cleanup text edits form one undo unit");
    }

    #[test]
    fn save_preflight_rejects_python_utf16_before_any_live_format_or_text_change() {
        let (_dir, mut app, path) = fixture("a=1  \nb=2  ", Encoding::Utf8, "root=true\n[*]\ncharset=utf-16le\nend_of_line=crlf\n");
        let text = app.tabs[0].state.doc.text();
        let history = app.tabs[0].state.doc.undo_history();
        let version = app.tabs[0].state.doc.version();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!app.save_tab(0));
        assert_eq!(app.tabs[0].state.doc.text(), text);
        assert_eq!(app.tabs[0].state.doc.version(), version);
        assert_eq!(app.tabs[0].state.doc.undo_history(), history);
        assert_eq!(app.tabs[0].state.doc.encoding(), Encoding::Utf8);
        assert_eq!(app.tabs[0].state.doc.line_ending(), LineEnding::Lf);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn save_preflight_keeps_readonly_and_nested_undo_boundaries() {
        let (_dir, mut app, path) = fixture("a=1  \nb=2  ", Encoding::Utf8, "root=true\n[*]\n");
        let disk = std::fs::read(&path).unwrap();
        app.tabs[0].state.doc.set_read_only(true);
        let version = app.tabs[0].state.doc.version();
        app.apply_save_actions(0, Some(&disk)).unwrap();
        assert_eq!(app.tabs[0].state.doc.version(), version);
        assert_eq!(app.tabs[0].state.doc.text(), "a=1  \nb=2  ");
        app.tabs[0].state.doc.set_read_only(false);
        let before: Vec<_> = app.tabs[0].state.carets.iter().map(|c| c.sel).collect();
        let outer = app.tabs[0].state.doc.begin_transaction(&before, Some("Outer command")).unwrap();
        app.apply_save_actions(0, Some(&disk)).unwrap();
        assert_eq!(app.tabs[0].state.doc.transaction_depth(), 1);
        let after: Vec<_> = app.tabs[0].state.carets.iter().map(|c| c.sel).collect();
        app.tabs[0].state.doc.commit_transaction(outer, &after).unwrap();
        assert_eq!(app.tabs[0].state.doc.undo_label(), Some("Outer command"));
        app.tabs[0].state.doc.undo().unwrap();
        assert_eq!(app.tabs[0].state.doc.text(), "a=1  \nb=2  ");
        assert!(!app.tabs[0].state.doc.can_undo());
    }

}
