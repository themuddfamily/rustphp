//! Project tool window: lazy file tree (roadmap §2.7 Project View, §0.3).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};

use crate::theme::UiTheme;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

pub enum TreeAction {
    OpenFile(PathBuf),
    /// Double-click: open as a regular (non-preview) tab.
    OpenFileDoubleClick(PathBuf),
    SelectDir(PathBuf),
    /// New file in a directory with a template kind.
    NewFile(PathBuf, &'static str),
    NewDirectory(PathBuf),
    NewPackage(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    CopyPath(PathBuf),
    /// Run a script, a test file or the tests of a directory.
    Run(PathBuf),
    /// Debug a script, a test file or the tests of a directory.
    Debug(PathBuf),
    OpenInTerminal(PathBuf),
    AddToGitignore(PathBuf),
    RevealInFiles(PathBuf),
    MarkSourceRoot(PathBuf),
    MarkExcluded(PathBuf),
    Unmark(PathBuf),
    /// Local History › Show History (a folder lists deleted files too).
    LocalHistory(PathBuf),
    /// Find (false) / Replace (true) in Files scoped to a directory.
    FindInDirectory(PathBuf, bool),
    /// "Scratches and Consoles" › New Scratch File.
    NewScratch,
    /// A scratch file's "Change Language": rename it to this extension.
    ChangeScratchLanguage(PathBuf, &'static str),
}

pub struct ProjectTree {
    pub root: PathBuf,
    pub expanded: HashSet<PathBuf>,
    pub source_roots: HashSet<PathBuf>,
    pub excluded: HashSet<PathBuf>,
    pub selected: Option<PathBuf>,
    pub show_hidden: bool,
    cache: HashMap<PathBuf, Vec<Entry>>,
    /// Path to reveal & select on next render (autoscroll from source).
    reveal: Option<PathBuf>,
    /// VCS status per path (files and propagated directories).
    pub vcs_status: HashMap<PathBuf, rustpy_vcs::FileStatus>,
    /// The IDE scratches folder shown as "Scratches and Consoles" (None: hidden).
    pub scratches_dir: Option<PathBuf>,
    /// Rows being drawn belong to the scratches node (scratch context menu).
    in_scratches: bool,
}

const HIDDEN_DIRS: &[&str] = &[".git", "__pycache__", ".mypy_cache", ".pytest_cache", ".ruff_cache", "node_modules", ".rustpy"];

impl ProjectTree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Self { root: root.clone(), expanded: HashSet::new(), source_roots: HashSet::new(), excluded: HashSet::new(), selected: None, show_hidden: false, cache: HashMap::new(), reveal: None, vcs_status: HashMap::new(), scratches_dir: Some(crate::scratches::scratch_dir()), in_scratches: false };
        t.expanded.insert(root);
        t
    }

    pub fn invalidate(&mut self, dir: &Path) {
        self.cache.remove(dir);
    }

    pub fn invalidate_all(&mut self) {
        self.cache.clear();
    }

    pub fn reveal(&mut self, path: &Path) {
        if path.starts_with(&self.root) {
            let mut p = path.parent();
            while let Some(dir) = p {
                self.expanded.insert(dir.to_path_buf());
                if dir == self.root {
                    break;
                }
                p = dir.parent();
            }
            self.selected = Some(path.to_path_buf());
            self.reveal = Some(path.to_path_buf());
        }
    }

    fn children(&mut self, dir: &Path) -> Vec<Entry> {
        if let Some(c) = self.cache.get(dir) {
            return c.clone();
        }
        let mut entries: Vec<Entry> = match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false) || (e.file_type().map(|t| t.is_symlink()).unwrap_or(false) && e.path().is_dir());
                    if !self.show_hidden && (HIDDEN_DIRS.contains(&name.as_str()) || (name.starts_with('.') && is_dir && name != ".github")) {
                        return None;
                    }
                    Some(Entry { path: e.path(), name, is_dir })
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        self.cache.insert(dir.to_path_buf(), entries.clone());
        entries
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Option<TreeAction> {
        let mut action = None;
        let root = self.root.clone();
        let root_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        egui::ScrollArea::both().auto_shrink([false, false]).id_salt("project_tree").show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            self.row(ui, theme, &Entry { path: root.clone(), name: root_name, is_dir: true }, 0, &mut action, true);
            if let Some(dir) = self.scratches_dir.clone() {
                self.in_scratches = true;
                self.row(ui, theme, &Entry { path: dir, name: "Scratches and Consoles".into(), is_dir: true }, 0, &mut action, true);
                self.in_scratches = false;
            }
        });
        self.reveal = None;
        action
    }

    /// Context menu of the scratches node and of scratch files.
    fn scratch_menu(ui: &mut egui::Ui, entry: &Entry, is_root: bool, action: &mut Option<TreeAction>) {
        if is_root || entry.is_dir {
            if ui.button("New Scratch File…").clicked() {
                *action = Some(TreeAction::NewScratch);
                ui.close();
            }
        } else {
            if entry.name.ends_with(".py") && ui.button("Run").clicked() {
                *action = Some(TreeAction::Run(entry.path.clone()));
                ui.close();
            }
            if ui.button("Rename…").clicked() {
                *action = Some(TreeAction::Rename(entry.path.clone()));
                ui.close();
            }
            ui.menu_button("Change Language", |ui| {
                let current = entry.path.extension().and_then(|e| e.to_str()).unwrap_or("");
                for (name, ext) in crate::scratches::LANGUAGES {
                    if ui.selectable_label(current == *ext, *name).clicked() {
                        *action = Some(TreeAction::ChangeScratchLanguage(entry.path.clone(), ext));
                        ui.close();
                    }
                }
            });
            if ui.button("Delete…").clicked() {
                *action = Some(TreeAction::Delete(entry.path.clone()));
                ui.close();
            }
            ui.separator();
            if ui.button("Copy Path").clicked() {
                *action = Some(TreeAction::CopyPath(entry.path.clone()));
                ui.close();
            }
        }
        if ui.button("Reveal in File Manager").clicked() {
            *action = Some(TreeAction::RevealInFiles(entry.path.clone()));
            ui.close();
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, theme: &UiTheme, entry: &Entry, depth: usize, action: &mut Option<TreeAction>, is_root: bool) {
        let row_h = 22.0;
        let indent = 14.0 * depth as f32 + 6.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(100.0), row_h), Sense::click());
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        let expanded = entry.is_dir && self.expanded.contains(&entry.path);
        if selected {
            ui.painter().rect_filled(rect, 0.0, theme.selection_inactive_bg);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 0.0, theme.hover_bg);
        }
        if self.reveal.as_deref() == Some(entry.path.as_path()) {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
        let mut x = rect.left() + indent;
        let cy = rect.center().y;
        if entry.is_dir {
            // Expand/collapse triangle.
            let tri = if expanded { [Pos2::new(x, cy - 2.0), Pos2::new(x + 8.0, cy - 2.0), Pos2::new(x + 4.0, cy + 3.0)] } else { [Pos2::new(x + 1.0, cy - 4.0), Pos2::new(x + 6.0, cy), Pos2::new(x + 1.0, cy + 4.0)] };
            ui.painter().add(egui::Shape::convex_polygon(tri.to_vec(), theme.text_dim, Stroke::NONE));
        }
        x += 14.0;
        // Icon.
        let icon_rect = Rect::from_center_size(Pos2::new(x + 7.0, cy), Vec2::splat(13.0));
        paint_icon(ui.painter(), icon_rect, entry, is_root, theme);
        x += 20.0;
        let mut color = if selected && !theme.dark { Color32::BLACK } else { theme.text };
        if entry.is_dir && self.excluded.contains(&entry.path) {
            color = theme.text_disabled;
        }
        if entry.is_dir && self.source_roots.contains(&entry.path) {
            color = Color32::from_rgb(0x6E, 0xB8, 0x8A);
        }
        if let Some(st) = self.vcs_status.get(&entry.path) {
            if let Some(c) = crate::git_panel::status_color(*st, theme) {
                color = c;
            }
        }
        ui.painter().text(Pos2::new(x, cy), egui::Align2::LEFT_CENTER, &entry.name, egui::FontId::proportional(13.0), color);

        if resp.clicked() {
            self.selected = Some(entry.path.clone());
            if entry.is_dir {
                if expanded {
                    self.expanded.remove(&entry.path);
                } else {
                    self.expanded.insert(entry.path.clone());
                }
                *action = Some(TreeAction::SelectDir(entry.path.clone()));
            } else {
                *action = Some(TreeAction::OpenFile(entry.path.clone()));
            }
        }
        if resp.double_clicked() && !entry.is_dir {
            *action = Some(TreeAction::OpenFileDoubleClick(entry.path.clone()));
        }
        let dir_for_new = if entry.is_dir { entry.path.clone() } else { entry.path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()) };
        let in_scratches = self.in_scratches;
        resp.context_menu(|ui| {
            self.selected = Some(entry.path.clone());
            if in_scratches {
                Self::scratch_menu(ui, entry, is_root, action);
                return;
            }
            ui.menu_button("New", |ui| {
                for (label, kind) in [("Python File", "python"), ("Python Unit Test", "unittest"), ("Python pytest", "pytest"), ("Python Stub (.pyi)", "stub"), ("File", "file"), ("Markdown File", "markdown"), ("JSON File", "json"), ("requirements.txt", "requirements")] {
                    if ui.button(label).clicked() {
                        *action = Some(TreeAction::NewFile(dir_for_new.clone(), kind));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Python Package").clicked() {
                    *action = Some(TreeAction::NewPackage(dir_for_new.clone()));
                    ui.close();
                }
                if ui.button("Directory").clicked() {
                    *action = Some(TreeAction::NewDirectory(dir_for_new.clone()));
                    ui.close();
                }
            });
            if entry.is_dir || entry.name.ends_with(".py") {
                // Scripts run as scripts; test files and directories run their tests.
                // The label parses the file: keep it while the menu is open (per file version).
                let modified = std::fs::metadata(&entry.path).and_then(|m| m.modified()).ok();
                let label_id = egui::Id::new(("run_menu_label", &entry.path, modified));
                let name = match ui.data(|d| d.get_temp::<String>(label_id)) {
                    Some(name) => name,
                    None => {
                        let name = crate::run_context::config_for_path(&self.root, &entry.path).name;
                        ui.data_mut(|d| d.insert_temp(label_id, name.clone()));
                        name
                    }
                };
                if ui.button(format!("▶ Run '{name}'")).clicked() {
                    *action = Some(TreeAction::Run(entry.path.clone()));
                    ui.close();
                }
                if ui.button(format!("🐞 Debug '{name}'")).clicked() {
                    *action = Some(TreeAction::Debug(entry.path.clone()));
                    ui.close();
                }
            }
            if ui.button("Open in Terminal").clicked() {
                *action = Some(TreeAction::OpenInTerminal(dir_for_new.clone()));
                ui.close();
            }
            if entry.is_dir {
                ui.separator();
                if ui.button("Find in Files…").clicked() {
                    *action = Some(TreeAction::FindInDirectory(entry.path.clone(), false));
                    ui.close();
                }
                if ui.button("Replace in Files…").clicked() {
                    *action = Some(TreeAction::FindInDirectory(entry.path.clone(), true));
                    ui.close();
                }
            }
            ui.separator();
            if !is_root {
                if ui.button("Rename…").clicked() {
                    *action = Some(TreeAction::Rename(entry.path.clone()));
                    ui.close();
                }
                if ui.button("Delete…").clicked() {
                    *action = Some(TreeAction::Delete(entry.path.clone()));
                    ui.close();
                }
                if ui.button("Add to .gitignore").clicked() {
                    *action = Some(TreeAction::AddToGitignore(entry.path.clone()));
                    ui.close();
                }
            }
            if ui.button("Copy Path").clicked() {
                *action = Some(TreeAction::CopyPath(entry.path.clone()));
                ui.close();
            }
            if ui.button("Reveal in File Manager").clicked() {
                *action = Some(TreeAction::RevealInFiles(entry.path.clone()));
                ui.close();
            }
            ui.menu_button("Local History", |ui| {
                let hint = if entry.is_dir { "Snapshots of the files in this folder, including deleted ones" } else { "Snapshots of this file" };
                if ui.button("Show History").on_hover_text(hint).clicked() {
                    *action = Some(TreeAction::LocalHistory(entry.path.clone()));
                    ui.close();
                }
            });
            if entry.is_dir && !is_root {
                ui.menu_button("Mark Directory as", |ui| {
                    let is_src = self.source_roots.contains(&entry.path);
                    let is_exc = self.excluded.contains(&entry.path);
                    if ui.selectable_label(is_src, "Sources Root").clicked() {
                        *action = Some(if is_src { TreeAction::Unmark(entry.path.clone()) } else { TreeAction::MarkSourceRoot(entry.path.clone()) });
                        ui.close();
                    }
                    if ui.selectable_label(is_exc, "Excluded").clicked() {
                        *action = Some(if is_exc { TreeAction::Unmark(entry.path.clone()) } else { TreeAction::MarkExcluded(entry.path.clone()) });
                        ui.close();
                    }
                });
            }
        });
        resp.on_hover_text(entry.path.display().to_string());

        if entry.is_dir && expanded {
            let children = self.children(&entry.path);
            for child in &children {
                self.row(ui, theme, child, depth + 1, action, false);
            }
        }
    }
}

fn paint_icon(p: &egui::Painter, r: Rect, entry: &Entry, is_root: bool, theme: &UiTheme) {
    if entry.is_dir {
        let color = if is_root { Color32::from_rgb(0x59, 0xA8, 0x69) } else if theme.dark { Color32::from_rgb(0xAF, 0xB1, 0xB3) } else { Color32::from_rgb(0x6E, 0x6E, 0x6E) };
        let body = Rect::from_min_max(Pos2::new(r.left(), r.top() + 3.0), r.max);
        p.rect_filled(body, 1.5, color);
        p.rect_filled(Rect::from_min_max(r.min, Pos2::new(r.left() + 6.0, r.top() + 4.0)), 1.0, color);
        return;
    }
    let ext = entry.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let (bg, label) = match ext.as_str() {
        "py" | "pyw" => (Color32::from_rgb(0x3E, 0x7C, 0xB8), "py"),
        "pyi" => (Color32::from_rgb(0x8A, 0x6E, 0xC4), "pi"),
        "md" => (Color32::from_rgb(0x4A, 0x6F, 0xA5), "M"),
        "json" | "toml" | "yaml" | "yml" | "ini" | "cfg" => (Color32::from_rgb(0xB0, 0x8A, 0x2E), "{}"),
        "txt" | "rst" => (Color32::from_rgb(0x80, 0x80, 0x80), "T"),
        "html" | "htm" => (Color32::from_rgb(0xE3, 0x6F, 0x3B), "<>"),
        "css" | "scss" => (Color32::from_rgb(0x2E, 0x6F, 0xB0), "#"),
        "js" | "ts" => (Color32::from_rgb(0xD8, 0xB2, 0x2A), "js"),
        "sh" => (Color32::from_rgb(0x4E, 0xAA, 0x4E), "$"),
        "lock" => (Color32::from_rgb(0x80, 0x80, 0x80), "L"),
        _ => (if theme.dark { Color32::from_rgb(0x75, 0x75, 0x75) } else { Color32::from_rgb(0x9A, 0x9A, 0x9A) }, ""),
    };
    p.rect_filled(r, 2.0, bg);
    if !label.is_empty() {
        p.text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(8.0), Color32::WHITE);
    }
}
