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
    pub(super) fn apply_save_actions(&mut self, i: usize, baseline_bytes: Option<&[u8]>) -> Result<(), rustpy_text::EncodingError> {
        let Some(tab) = self.tabs.get_mut(i) else { return Ok(()) };
        let Some(path) = tab.state.path.clone() else { return Ok(()) };
        if tab.state.doc.is_read_only() || tab.image.is_some() {
            return Ok(());
        }
        if path.file_name().is_some_and(|n| n == ".editorconfig") {
            rustpy_settings::editorconfig::invalidate_cache();
        }
        let ec = rustpy_settings::editorconfig::resolve_cached(&path);
        let policy = SavePolicy::resolve(self.settings.editor.strip_trailing_spaces_on_save, self.settings.editor.ensure_newline_at_eof, &ec);
        let doc = &tab.state.doc;
        // "Modified lines" are the lines that differ from the file on disk.
        let disk = if policy.strip == StripTrailing::ModifiedLines { baseline_bytes.map(|b| Document::from_bytes(b).map(|doc| doc.text())).transpose()? } else { None };
        // Trailing spaces on caret lines stay (the user may be typing there).
        let mut keep: HashSet<usize> = tab.state.carets.iter().map(|c| doc.line_of(c.head())).collect();
        // In Markdown two trailing spaces are a hard line break: keep them.
        if tab.state.language == Language::Markdown {
            keep.extend((0..doc.line_count()).filter(|&l| doc.line_text(l).ends_with("  ")));
        }
        let strings = if policy.strip != StripTrailing::None && tab.state.language.is_pythonic() { save_actions::python_string_ranges(&doc.text()) } else { Vec::new() };
        let edits = save_actions::save_edits(doc, &policy, disk.as_deref(), &keep, &strings);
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
                enc.encode(&tab.state.doc.text())?;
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
