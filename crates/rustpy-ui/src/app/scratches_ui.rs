//! New Scratch File (Ctrl+Alt+Shift+Insert) and scratch-file actions
//! (roadmap §1.6 "Scratch files").

use super::*;
use crate::scratches;

impl IdeApp {
    /// Creates a scratch file with extension `ext` and opens it.
    pub(super) fn create_scratch(&mut self, ext: &str) {
        let dir = scratches::scratch_dir();
        match scratches::create(&dir, ext) {
            Ok(path) => {
                self.open_file(&path);
                if let Some(p) = &mut self.project {
                    p.tree.invalidate(&dir);
                    p.tree.expanded.insert(dir.clone());
                }
                self.set_status(format!(
                    "Created {} in {}",
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    dir.display()
                ));
            }
            Err(e) => self.set_status(format!(
                "Cannot create a scratch file in {}: {e}",
                dir.display()
            )),
        }
    }

    /// Scratch file › Change Language: renames the extension and re-highlights open editors.
    pub(super) fn change_scratch_language(&mut self, path: &Path, ext: &str) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.state.path.as_deref() == Some(path))
        {
            if self.tabs[i].state.doc.is_modified() {
                self.save_tab(i);
            }
        }
        match scratches::change_language(path, ext) {
            Ok(new_path) => {
                for t in &mut self.tabs {
                    if t.state.path.as_deref() == Some(path) {
                        t.state.path = Some(new_path.clone());
                        t.state.set_language(Language::from_path(&new_path));
                    }
                }
                self.invalidate_analysis_paths(&[path.to_path_buf(), new_path.clone()]);
                if let Some(p) = &mut self.project {
                    p.tree.invalidate_all();
                }
                self.set_status(format!(
                    "{} is now {}",
                    new_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    scratches::language_of(&new_path)
                ));
            }
            Err(e) => self.set_status(format!("Cannot change the language: {e}")),
        }
    }

    /// The New Scratch File language picker: type to filter, arrows and Enter.
    pub(super) fn new_scratch_dialog(
        &mut self,
        ctx: &egui::Context,
        mut query: String,
        mut selected: usize,
    ) {
        let theme = self.theme.clone();
        let q = query.to_lowercase();
        let langs: Vec<(&str, &str)> = scratches::LANGUAGES
            .iter()
            .copied()
            .filter(|(name, ext)| {
                q.is_empty() || name.to_lowercase().contains(&q) || ext.starts_with(&q)
            })
            .collect();
        selected = selected.min(langs.len().saturating_sub(1));
        let mut chosen: Option<&str> = None;
        let mut open = true;
        let (down, up, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if down && selected + 1 < langs.len() {
            selected += 1;
        }
        if up {
            selected = selected.saturating_sub(1);
        }
        if enter {
            chosen = langs.get(selected).map(|(_, ext)| *ext);
        }
        egui::Window::new("New Scratch File")
            .collapsible(false)
            .resizable(false)
            .default_width(300.0)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 120.0))
            .open(&mut open)
            .show(ctx, |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .desired_width(280.0)
                        .hint_text("Language"),
                );
                resp.request_focus();
                for (i, (name, ext)) in langs.iter().enumerate() {
                    let label =
                        egui::RichText::new(format!("{name}  (.{ext})")).color(if i == selected {
                            theme.text
                        } else {
                            theme.text_dim
                        });
                    if ui.selectable_label(i == selected, label).clicked() {
                        chosen = Some(ext);
                    }
                }
                if langs.is_empty() {
                    ui.label(egui::RichText::new("No matching language").color(theme.text_dim));
                }
                ui.label(
                    egui::RichText::new(format!("Saved in {}", scratches::scratch_dir().display()))
                        .color(theme.text_dim)
                        .small(),
                );
            });
        if let Some(ext) = chosen {
            self.create_scratch(ext);
        } else if open && !esc {
            self.dialog = Dialog::NewScratch(query, selected);
        } else {
            self.focus_editor = true;
        }
    }
}
