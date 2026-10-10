//! Local History (snapshots independent of VCS), Compare with Clipboard,
//! Compare Files and the Markdown split preview.

use super::*;
use crate::diff_view::SideBySide;

#[derive(Clone, Debug)]
pub(super) struct HistoryEntry {
    pub file: PathBuf,
    pub label: String,
    pub time: i64,
}

pub(super) struct LocalHistoryState {
    pub path: PathBuf,
    pub entries: Vec<HistoryEntry>,
    pub selected: usize,
    pub diff: Option<SideBySide>,
    pub snapshot_text: String,
}

pub(super) struct DiffDialog {
    pub title: String,
    pub left_title: String,
    pub right_title: String,
    pub diff: SideBySide,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum MarkdownMode {
    EditorOnly,
    #[default]
    Split,
    PreviewOnly,
}

fn hash_path(p: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn history_dir(root: Option<&Path>, path: &Path) -> PathBuf {
    let project = root.map(hash_path).unwrap_or_else(|| "no-project".into());
    Settings::config_dir().join("local_history").join(project).join(hash_path(path))
}

pub(super) fn list_entries(dir: &Path) -> Vec<HistoryEntry> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { continue };
            let Some((ts, label)) = stem.split_once('_') else { continue };
            let Ok(time) = ts.parse::<i64>() else { continue };
            out.push(HistoryEntry { file: p.clone(), label: label.replace('-', " "), time });
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.time));
    out
}

fn format_time(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_else(|| ms.to_string())
}

impl IdeApp {
    /// Stores the current text of tab `i` as a Local History snapshot (deduplicated against the newest one).
    pub(super) fn snapshot(&mut self, i: usize, label: &str) {
        let Some(tab) = self.tabs.get(i) else { return };
        let Some(path) = tab.state.path.clone() else { return };
        let text = tab.state.doc.text();
        self.snapshot_text(&path, &text, label);
    }

    /// Stores `text` as a Local History snapshot of `path` — also for files
    /// that are not open (before Replace in Files rewrites them on disk).
    pub(super) fn snapshot_text(&self, path: &Path, text: &str, label: &str) {
        if path.starts_with("<typeshed>") {
            return;
        }
        let root = self.project.as_ref().map(|p| p.root.clone());
        let dir = history_dir(root.as_deref(), path);
        let entries = list_entries(&dir);
        if let Some(newest) = entries.first() {
            if std::fs::read_to_string(&newest.file).map(|t| t == text).unwrap_or(false) {
                return;
            }
        }
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let ts = chrono::Local::now().timestamp_millis();
        let safe_label: String = label.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        let _ = std::fs::write(dir.join(format!("{ts}_{safe_label}.txt")), text);
        // Keep the newest 100 snapshots.
        for old in entries.iter().skip(99) {
            let _ = std::fs::remove_file(&old.file);
        }
    }

    pub(super) fn open_local_history(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return };
        let Some(path) = tab.state.path.clone() else {
            self.set_status("Local History is available for files on disk");
            return;
        };
        let root = self.project.as_ref().map(|p| p.root.clone());
        let dir = history_dir(root.as_deref(), &path);
        let entries = list_entries(&dir);
        let mut st = LocalHistoryState { path, entries, selected: 0, diff: None, snapshot_text: String::new() };
        self.select_history_entry(&mut st, 0);
        self.dialog = Dialog::LocalHistory(Box::new(st));
    }

    fn select_history_entry(&self, st: &mut LocalHistoryState, idx: usize) {
        st.selected = idx;
        let Some(e) = st.entries.get(idx) else {
            st.diff = None;
            return;
        };
        let old = std::fs::read_to_string(&e.file).unwrap_or_default();
        let current = self.tabs.iter().find(|t| t.state.path.as_deref() == Some(st.path.as_path())).map(|t| t.state.doc.text()).unwrap_or_default();
        st.diff = Some(SideBySide::new(&old, &current));
        st.snapshot_text = old;
    }

    pub(super) fn local_history_dialog(&mut self, ctx: &egui::Context, mut st: Box<LocalHistoryState>) {
        let theme = self.theme.clone();
        let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
        let mut open = true;
        let mut select: Option<usize> = None;
        let mut revert = false;
        let mut esc = false;
        let title = format!("Local History — {}", st.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        egui::Window::new(title).collapsible(false).resizable(true).default_size([1000.0, 600.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            egui::Panel::left("lh_entries").resizable(true).default_size(260.0).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("lh_list").auto_shrink([false, false]).show(ui, |ui| {
                    if st.entries.is_empty() {
                        ui.label(egui::RichText::new("No snapshots yet. Snapshots are taken on save, before reformatting and before refactorings.").color(theme.text_dim));
                    }
                    for (i, e) in st.entries.iter().enumerate() {
                        let text = format!("{}\n{}", format_time(e.time), e.label);
                        if ui.selectable_label(i == st.selected, text).clicked() {
                            select = Some(i);
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(st.diff.is_some(), egui::Button::new("Revert to this snapshot")).clicked() {
                    revert = true;
                }
                if let Some(d) = &st.diff {
                    ui.label(egui::RichText::new(format!("{} changed line(s)", d.changes)).color(theme.text_dim));
                }
            });
            ui.separator();
            if let Some(d) = &st.diff {
                let left = st.entries.get(st.selected).map(|e| format!("Snapshot {} ({})", format_time(e.time), e.label)).unwrap_or_default();
                d.ui(ui, &theme, mono.clone(), &left, "Current");
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                esc = true;
            }
        });
        if let Some(i) = select {
            self.select_history_entry(&mut st, i);
        }
        if revert {
            if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(st.path.as_path())) {
                self.snapshot(i, "Before revert");
                let tab = &mut self.tabs[i];
                let whole = TextRange::new(TextSize::new(0), tab.state.doc.len());
                tab.state.apply(vec![rustpy_text::Edit::replace(whole, st.snapshot_text.clone())], vec![crate::editor::Caret::at(TextSize::new(0))], rustpy_text::EditGroup::Separate, Some("Revert from Local History"));
                self.set_status("Reverted from Local History");
                let sel = st.selected;
                self.select_history_entry(&mut st, sel);
            }
        }
        if esc {
            open = false;
        }
        if open {
            self.dialog = Dialog::LocalHistory(st);
        } else {
            self.focus_editor = true;
        }
    }

    pub(super) fn compare_with_clipboard(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return };
        let k = tab.state.primary();
        let (text, title) = if k.has_selection() { (tab.state.doc.slice(k.range()), "Selection".to_string()) } else { (tab.state.doc.text(), tab.state.title()) };
        // egui exposes the clipboard only through paste events; use the last copied text as fallback.
        let clip = self.clipboard_history.first().cloned().unwrap_or_default();
        let _ = ctx;
        let diff = SideBySide::new(&clip, &text);
        self.dialog = Dialog::Diff(Box::new(DiffDialog { title: "Compare with Clipboard".into(), left_title: "Clipboard".into(), right_title: title, diff }));
    }

    pub(super) fn compare_files(&mut self, other: &Path) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return };
        let text = tab.state.doc.text();
        let title = tab.state.title();
        let other_text = std::fs::read_to_string(other).unwrap_or_default();
        let diff = SideBySide::new(&other_text, &text);
        self.dialog = Dialog::Diff(Box::new(DiffDialog { title: "Compare Files".into(), left_title: other.display().to_string(), right_title: title, diff }));
    }

    pub(super) fn diff_dialog(&mut self, ctx: &egui::Context, st: Box<DiffDialog>) {
        let theme = self.theme.clone();
        let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
        let mut open = true;
        let mut esc = false;
        egui::Window::new(&st.title).collapsible(false).resizable(true).default_size([1000.0, 600.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.label(egui::RichText::new(format!("{} changed line(s)", st.diff.changes)).color(theme.text_dim));
            st.diff.ui(ui, &theme, mono.clone(), &st.left_title, &st.right_title);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                esc = true;
            }
        });
        if open && !esc {
            self.dialog = Dialog::Diff(st);
        } else {
            self.focus_editor = true;
        }
    }

    /// Markdown preview panel for the active tab; returns true when the editor should be hidden.
    pub(super) fn markdown_preview(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let theme = self.theme.clone();
        let mode = self.markdown_mode;
        if mode == MarkdownMode::EditorOnly {
            return false;
        }
        let text = self.tabs[i].state.doc.text();
        let base = self.settings.appearance.ui_font_size.max(11.0) + 1.0;
        let mut new_mode = mode;
        let render = |ui: &mut egui::Ui, new_mode: &mut MarkdownMode| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Preview").color(theme.text_dim).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (label, m) in [("Preview", MarkdownMode::PreviewOnly), ("Split", MarkdownMode::Split), ("Editor", MarkdownMode::EditorOnly)] {
                        if ui.selectable_label(*new_mode == m, label).clicked() {
                            *new_mode = m;
                        }
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("md_preview_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width());
                crate::markdown_view::render_markdown(ui, &theme, &text, base);
            });
        };
        match mode {
            MarkdownMode::Split => {
                let w = ui.available_width() / 2.0;
                egui::Panel::right("md_preview").resizable(true).default_size(w).min_size(160.0).frame(egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::same(10))).show(ui, |ui| render(ui, &mut new_mode));
                self.markdown_mode = new_mode;
                false
            }
            MarkdownMode::PreviewOnly => {
                egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    render(ui, &mut new_mode);
                });
                self.markdown_mode = new_mode;
                true
            }
            MarkdownMode::EditorOnly => false,
        }
    }
}
