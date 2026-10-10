//! Rename (Shift+F6, roadmap §2.8): in place when every usage is certain and
//! in this file, else the Rename dialog ("Search in comments and strings",
//! Preview) and the Refactoring Preview, which also opens by itself when the
//! rename found dynamic usages, comment/string occurrences or conflicts.
//!
//! Changes are applied all or nothing: every place must still hold the old
//! name. Open editors get one undo step and a Local History snapshot each,
//! closed files a Local History snapshot before they are written. An
//! in-place rename is checked when it ends; "Undo Rename" puts the old name
//! back when the new one merges with, captures or shadows another name.

use super::*;
use crate::refactor_preview::{GroupKind, PreviewItem, RefactorPreview};
use rustpy_semantic::refactor2::FileOp;
use rustpy_semantic::usages::{RenameConflict, RenameOptions, RenamePlan};

/// Where Rename started: the symbol at `offset` in `path`, at document `version`.
#[derive(Clone, Debug)]
struct RenameOrigin {
    path: PathBuf,
    offset: TextSize,
    version: u64,
}

/// The Rename dialog.
pub(super) struct RenameDialogState {
    origin: RenameOrigin,
    /// `method 'run'`.
    what: String,
    name: String,
    search_in_comments: bool,
    error: Option<String>,
    /// The name is selected once the text field exists.
    select_name: bool,
}

/// The Refactoring Preview of a rename.
pub(super) struct RenamePreviewState {
    old_name: String,
    new_name: String,
    what: String,
    preview: RefactorPreview,
    /// Why the preview opened instead of renaming at once.
    reasons: Vec<(String, bool)>,
    error: Option<String>,
}

/// An in-place rename (multi-caret editing of the occurrences) in progress.
pub(super) struct InplaceRename {
    tab_id: egui::Id,
    old_name: String,
    /// The occurrences before typing, in document order.
    original: Vec<TextRange>,
    /// Document length before typing.
    original_len: TextSize,
    /// Index in `original` of the occurrence at the caret.
    primary: usize,
}

/// Problems found when an in-place rename ended.
pub(super) struct RenameProblemsState {
    path: PathBuf,
    old_name: String,
    new_name: String,
    /// The renamed occurrences (holding `new_name`).
    ranges: Vec<TextRange>,
    /// Document version when the problems were found.
    version: u64,
    preview: RefactorPreview,
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn usage_item(u: &Usage, checked: bool) -> PreviewItem {
    let note = if u.is_definition {
        "def"
    } else if u.is_write {
        "write"
    } else {
        ""
    };
    PreviewItem { path: u.path.clone(), range: u.range, line: u.line, column: u.column, line_text: u.line_text.clone(), checked, note: note.into() }
}

fn conflict_item(c: &RenameConflict) -> PreviewItem {
    PreviewItem { path: c.path.clone(), range: c.range, line: c.line, column: c.column, line_text: c.line_text.clone(), checked: false, note: c.message.clone() }
}

/// The preview tree of `plan`, and why it is worth a look (`true`: a conflict).
fn rename_preview(plan: &RenamePlan) -> (RefactorPreview, Vec<(String, bool)>) {
    let mut p = RefactorPreview::default();
    p.add_group(GroupKind::Conflicts, "Conflicts", "Renaming changes what this code means", plan.conflicts.iter().map(conflict_item).collect());
    p.add_group(GroupKind::Code, "Code usages to rename", "Definitions and references resolved to the symbol", plan.code.iter().map(|u| usage_item(u, true)).collect());
    p.add_group(
        GroupKind::Dynamic,
        "Dynamic usages (type unknown or ambiguous)",
        "Attributes of objects whose type is unknown, or may be another class with a member of that name (x: A | B), and keyword arguments of calls that do not resolve, matched by name only: they may belong to another symbol. Check the ones that are this symbol.",
        plan.dynamic.iter().map(|u| usage_item(u, false)).collect(),
    );
    p.add_group(GroupKind::NonCode, "Occurrences in comments and strings", "Whole-word matches in comments and string literals", plan.text.iter().map(|u| usage_item(u, true)).collect());
    let mut reasons = Vec::new();
    if !plan.conflicts.is_empty() {
        reasons.push((format!("{}: the rename changes what the code means.", plural(plan.conflicts.len(), "conflict")), true));
    }
    if !plan.dynamic.is_empty() {
        reasons.push((format!("{} on objects of unknown or ambiguous type matched by name only; renamed only if checked.", plural(plan.dynamic.len(), "dynamic usage")), false));
    }
    if !plan.text.is_empty() {
        reasons.push((format!("{} in comments and strings.", plural(plan.text.len(), "occurrence")), false));
    }
    (p, reasons)
}

/// Edits renaming every place to `new_name`, grouped by file (in first-seen
/// order), sorted, without duplicates.
fn edits_by_file(places: Vec<(PathBuf, TextRange)>, new_name: &str) -> Vec<(PathBuf, Vec<(TextRange, String)>)> {
    let mut by_file: Vec<(PathBuf, Vec<(TextRange, String)>)> = Vec::new();
    for (path, range) in places {
        match by_file.iter_mut().find(|(p, _)| *p == path) {
            Some((_, edits)) => edits.push((range, new_name.to_string())),
            None => by_file.push((path, vec![(range, new_name.to_string())])),
        }
    }
    for (_, edits) in &mut by_file {
        edits.sort_by_key(|(r, _)| r.start());
        edits.dedup_by_key(|(r, _)| *r);
    }
    by_file
}

/// Whether every edited range of an open editor still holds `old_name`.
fn holds_old_name(doc: &rustpy_text::Document, edits: &[(TextRange, String)], old_name: &str) -> bool {
    edits.iter().all(|(r, _)| r.end() <= doc.len() && doc.slice(*r) == old_name)
}

fn file_label(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Checked for every closed file before a rename changes anything: the
/// file still holds `old_name` at each edited range, and it can be written
/// (not read-only, not locked by another program).
fn check_closed_file(path: &Path, edits: &[(TextRange, String)], old_name: &str) -> Result<(), String> {
    let name = file_label(path);
    let text = std::fs::read_to_string(path).map_err(|e| format!("{name} cannot be read ({e}): nothing was renamed"))?;
    usages::apply_rename_edits(&text, edits, old_name).map_err(|_| format!("{name} changed since the usages were found: nothing was renamed. Run Rename again"))?;
    std::fs::OpenOptions::new().append(true).open(path).map_err(|e| format!("{name} cannot be written ({e}): nothing was renamed"))?;
    Ok(())
}

/// The status after a rename was applied to `files` files: an error when
/// some closed files could not be written after all (`failed`), since the
/// code is then only partly renamed.
fn rename_outcome(old_name: &str, new_name: &str, count: usize, files: usize, failed: &[String]) -> Result<String, String> {
    if failed.is_empty() {
        return Ok(format!("Renamed '{old_name}' to '{new_name}': {} in {}", plural(count, "occurrence"), plural(files, "file")));
    }
    let what = if failed.len() == 1 { "1 file was".to_string() } else { format!("{} files were", failed.len()) };
    Err(format!("Rename of '{old_name}' to '{new_name}' is incomplete: {what} not changed ({}). The other files were renamed; Local History keeps their 'Before Rename' versions", failed.join("; ")))
}

/// The status bar while an in-place rename is typed.
fn inplace_status(old_name: &str, occurrences: usize, strings_left_out: usize) -> String {
    let left = if strings_left_out == 0 { String::new() } else { format!(", not the {} with the same text", plural(strings_left_out, "string literal")) };
    format!("Rename in place: type the new name for `{old_name}` ({}{left}); Enter or Esc to finish, Shift+F6 for the dialog", plural(occurrences, "occurrence"))
}

/// The name typed so far in an in-place rename and the occurrences that
/// hold it, derived from the document length: multi-caret typing changes
/// every occurrence alike. `None` when the occurrences differ (something
/// else was edited).
fn inplace_typed(doc: &rustpy_text::Document, st: &InplaceRename) -> Option<(String, Vec<TextRange>)> {
    let n = st.original.len() as i64;
    if n == 0 {
        return None;
    }
    let delta = i64::from(u32::from(doc.len())) - i64::from(u32::from(st.original_len));
    if delta % n != 0 {
        return None;
    }
    let d = delta / n;
    let len = st.old_name.len() as i64 + d;
    if len < 0 {
        return None;
    }
    let mut typed: Option<String> = None;
    let mut ranges = Vec::with_capacity(st.original.len());
    for (k, r) in st.original.iter().enumerate() {
        let start = i64::from(u32::from(r.start())) + k as i64 * d;
        let range = TextRange::at(TextSize::new(u32::try_from(start).ok()?), TextSize::new(len as u32));
        if range.end() > doc.len() {
            return None;
        }
        let text = doc.slice(range);
        if typed.as_ref().is_some_and(|t| *t != text) {
            return None;
        }
        typed = Some(text);
        ranges.push(range);
    }
    Some((typed.unwrap_or_default(), ranges))
}

/// Whether an in-place rename is still being typed: one caret on each
/// occurrence, as it started.
fn inplace_editing(doc: &rustpy_text::Document, carets: &[crate::editor::Caret], st: &InplaceRename) -> bool {
    inplace_typed(doc, st).is_some_and(|(_, ranges)| carets.len() == ranges.len() && carets.iter().all(|k| ranges.iter().any(|r| r.contains_inclusive(k.head()))))
}

impl IdeApp {
    fn tab_index_of(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path))
    }

    /// Refactor › Rename (Shift+F6). Pressed again during an in-place
    /// rename, it continues in the dialog with the name typed so far.
    pub(super) fn start_rename(&mut self) {
        let mut seed = None;
        let mut dialog = false;
        if let Some(st) = self.inplace_rename.take() {
            if let Some(typed) = self.revert_inplace_rename(&st) {
                dialog = true;
                seed = Some(typed).filter(|t| !t.is_empty());
            }
        }
        self.open_rename(dialog, seed);
    }

    fn open_rename(&mut self, force_dialog: bool, seed: Option<String>) {
        self.sync_open_tabs_now();
        let Some(i) = self.active else { return };
        if self.tabs[i].state.language != Language::Python {
            self.set_status("Rename works on Python symbols");
            return;
        }
        let Some((analysis, file)) = self.analysis_file(i) else {
            self.set_status("Rename works on Python symbols in a project");
            return;
        };
        let caret = self.tabs[i].state.primary().head();
        let Some(sym) = usages::symbol_at(&analysis, &file, caret) else {
            self.set_status("Place the caret on a symbol to rename");
            return;
        };
        if let Err(e) = usages::check_rename_target(&analysis, &sym) {
            self.set_status(e);
            return;
        }
        let old_name = sym.name().to_string();
        let search_in_comments = self.settings.refactoring.search_in_comments;
        if self.settings.refactoring.rename_in_place && !force_dialog {
            let files = self.project_files();
            if let Some(r) = usages::inplace_rename(&analysis, &file, caret, &files, search_in_comments) {
                self.begin_inplace_rename(i, old_name, r.ranges, r.strings_left_out);
                return;
            }
        }
        let Some(path) = self.tabs[i].state.path.clone() else { return };
        let version = self.tabs[i].state.doc.version();
        self.dialog = Dialog::Rename(Box::new(RenameDialogState { origin: RenameOrigin { path, offset: caret, version }, what: format!("{} '{old_name}'", sym.kind()), name: seed.unwrap_or(old_name), search_in_comments, error: None, select_name: true }));
    }

    /// Multi-caret editing of every occurrence, the primary caret on the
    /// one under the caret. The status bar mentions the string literals
    /// with the same text that are left as they are.
    fn begin_inplace_rename(&mut self, i: usize, old_name: String, mut ranges: Vec<TextRange>, strings_left_out: usize) {
        ranges.sort_by_key(|r| r.start());
        ranges.dedup();
        let tab = &mut self.tabs[i];
        let head = tab.state.primary().head();
        let primary = ranges.iter().position(|r| r.contains_inclusive(head)).unwrap_or(0);
        let mut order = ranges.clone();
        let first = order.remove(primary);
        order.insert(0, first);
        tab.state.set_carets(order.iter().map(|r| crate::editor::Caret::new(r.start(), r.end())).collect());
        tab.state.last_op = crate::editor::state::LastOp::Other;
        let n = ranges.len();
        self.inplace_rename = Some(InplaceRename { tab_id: tab.view.id, old_name: old_name.clone(), original: ranges, original_len: tab.state.doc.len(), primary });
        self.set_status(inplace_status(&old_name, n, strings_left_out));
    }

    /// Puts the old name back at every occurrence of an in-place rename in
    /// the active editor; returns the name that had been typed.
    fn revert_inplace_rename(&mut self, st: &InplaceRename) -> Option<String> {
        let i = self.active.filter(|&i| self.tabs.get(i).is_some_and(|t| t.view.id == st.tab_id))?;
        let (typed, ranges) = inplace_typed(&self.tabs[i].state.doc, st)?;
        let state = &mut self.tabs[i].state;
        if typed != st.old_name {
            state.apply_text_edits(ranges.iter().map(|r| (*r, st.old_name.clone())).collect(), "Rename");
        }
        let at = st.original.get(st.primary).map(|r| r.start()).unwrap_or_default();
        state.set_carets(vec![crate::editor::Caret::at(at)]);
        Some(typed)
    }

    /// Every frame of the active editor `i`: Enter or Escape ends an in-place
    /// rename (instead of typing at every occurrence), and so does moving a
    /// caret off the occurrences (clicking away); the new name is then
    /// checked. Switching to another editor ends it unchecked.
    pub(super) fn inplace_rename_frame(&mut self, i: usize, ui: &egui::Ui) {
        let Some(st) = self.inplace_rename.take() else { return };
        if self.tabs[i].view.id != st.tab_id {
            return;
        }
        if inplace_editing(&self.tabs[i].state.doc, &self.tabs[i].state.carets, &st) {
            if !ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || inp.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.inplace_rename = Some(st);
                return;
            }
            let head = self.tabs[i].state.primary().head();
            self.tabs[i].state.set_carets(vec![crate::editor::Caret::at(head)]);
        }
        self.finish_inplace_rename(i, st);
    }

    fn finish_inplace_rename(&mut self, i: usize, st: InplaceRename) {
        let Some((new_name, ranges)) = inplace_typed(&self.tabs[i].state.doc, &st) else {
            self.set_status("Rename finished (the occurrences were edited differently, so the result was not checked)");
            return;
        };
        if new_name == st.old_name {
            self.set_status("Rename finished: the name is unchanged");
            return;
        }
        let problems = match usages::check_new_name(&new_name) {
            Err(e) => vec![self.problem_at(i, ranges[0], e)],
            Ok(()) => {
                self.sync_open_tabs_now();
                self.analysis_file(i).map(|(_, f)| usages::inplace_rename_conflicts(&f, &ranges, &st.old_name, &new_name)).unwrap_or_default()
            }
        };
        if problems.is_empty() {
            self.set_status(format!("Renamed `{}` to `{new_name}` ({})", st.old_name, plural(ranges.len(), "occurrence")));
            return;
        }
        let Some(path) = self.tabs[i].state.path.clone() else { return };
        let mut preview = RefactorPreview::default();
        preview.add_group(GroupKind::Conflicts, "Problems", "The renamed code means something else now", problems.iter().map(conflict_item).collect());
        let version = self.tabs[i].state.doc.version();
        self.set_status(format!("Renaming `{}` to `{new_name}`: {}", st.old_name, plural(problems.len(), "problem")));
        self.dialog = Dialog::RenameProblems(Box::new(RenameProblemsState { path, old_name: st.old_name, new_name, ranges, version, preview }));
    }

    /// A problem at `range` of editor `i`.
    fn problem_at(&self, i: usize, range: TextRange, message: String) -> RenameConflict {
        let doc = &self.tabs[i].state.doc;
        let line = doc.offset_to_position(range.start()).line as usize;
        let line_start = doc.position_to_offset(rustpy_core::Position::new(line as u32, 0));
        RenameConflict { path: self.tabs[i].state.path.clone().unwrap_or_default(), range, line, column: usize::from(range.start().checked_sub(line_start).unwrap_or_default()), line_text: doc.line_text(line), message }
    }

    /// The rename the dialog describes, computed on the current editor texts.
    fn plan_rename(&mut self, st: &RenameDialogState) -> Result<RenamePlan, String> {
        self.sync_open_tabs_now();
        let i = self.tab_index_of(&st.origin.path).ok_or("The file is no longer open")?;
        if self.tabs[i].state.doc.version() != st.origin.version {
            return Err("The file changed after Rename started: cancel and start Rename again".into());
        }
        let (analysis, file) = self.analysis_file(i).ok_or("The file is not part of the project's analysis")?;
        let files = self.project_files();
        usages::rename_plan(&analysis, &file, st.origin.offset, st.name.trim(), &files, RenameOptions { search_in_comments: st.search_in_comments })
    }

    /// Renames `old_name` to `new_name` at `places`, all or nothing: if any
    /// place no longer holds `old_name` (its editor or file changed since the
    /// usages were found) or a closed file cannot be written, nothing is
    /// changed. A closed file that still fails to be written makes the
    /// result an error (the rename is incomplete), not a success. Returns
    /// `(occurrences, files)`.
    fn apply_rename_changes(&mut self, old_name: &str, new_name: &str, places: Vec<(PathBuf, TextRange)>) -> Result<(usize, usize), String> {
        let by_file = edits_by_file(places, new_name);
        for (path, edits) in &by_file {
            match self.tab_index_of(path) {
                Some(t) => {
                    if !holds_old_name(&self.tabs[t].state.doc, edits, old_name) {
                        return Err(format!("{} changed since the usages were found: nothing was renamed. Run Rename again", file_label(path)));
                    }
                }
                None => check_closed_file(path, edits, old_name)?,
            }
        }
        let count: usize = by_file.iter().map(|(_, e)| e.len()).sum();
        let files = by_file.len();
        let failed = self.apply_file_ops_failures(by_file.into_iter().map(|(p, e)| FileOp::Edit(p, e)).collect(), "Rename");
        if let Some(p) = &mut self.project {
            p.git_refreshed = -100.0;
        }
        match rename_outcome(old_name, new_name, count, files, &failed) {
            Ok(status) => {
                self.set_status(status);
                Ok((count, files))
            }
            Err(e) => {
                self.set_status(e.clone());
                Err(e)
            }
        }
    }

    pub(super) fn rename_dialog(&mut self, ctx: &egui::Context, mut st: Box<RenameDialogState>) {
        let theme = self.theme.clone();
        let (mut open, mut refactor, mut preview, mut cancel) = (true, false, false, false);
        egui::Window::new("Rename").id(egui::Id::new("rename_dialog")).collapsible(false).resizable(false).default_width(440.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.label(format!("Rename {} and its usages to:", st.what));
            let r = ui.add(egui::TextEdit::singleline(&mut st.name).desired_width(400.0));
            r.request_focus();
            if st.select_name && egui::TextEdit::load_state(ui.ctx(), r.id).is_some() {
                crate::theme::select_all_text(ui, &r, &st.name);
                st.select_name = false;
            }
            if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                refactor = true;
            }
            ui.checkbox(&mut st.search_in_comments, "Search in comments and strings").on_hover_text("Also rename whole-word occurrences in comments and string literals (shown in the preview)");
            if let Some(e) = &st.error {
                ui.label(egui::RichText::new(e).color(theme.error));
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if ui.button("Preview").on_hover_text("Review every change before renaming").clicked() {
                        preview = true;
                    }
                    if ui.button("Refactor").clicked() {
                        refactor = true;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if !(refactor || preview) {
            if open && !cancel {
                self.dialog = Dialog::Rename(st);
            } else {
                self.focus_editor = true;
            }
            return;
        }
        // The checkbox is the setting (Settings › Editor › Refactoring), as in PyCharm.
        if st.search_in_comments != self.settings.refactoring.search_in_comments {
            self.settings.refactoring.search_in_comments = st.search_in_comments;
            let _ = self.settings.save();
        }
        let plan = match self.plan_rename(&st) {
            Ok(plan) => plan,
            Err(e) => {
                st.error = Some(e);
                self.dialog = Dialog::Rename(st);
                return;
            }
        };
        if preview || plan.needs_preview() {
            let (tree, reasons) = rename_preview(&plan);
            self.dialog = Dialog::RenamePreview(Box::new(RenamePreviewState { old_name: plan.old_name, new_name: plan.new_name, what: st.what.clone(), preview: tree, reasons, error: None }));
            return;
        }
        let places = plan.code.iter().map(|u| (u.path.clone(), u.range)).collect();
        match self.apply_rename_changes(&plan.old_name, &plan.new_name, places) {
            Ok(_) => self.focus_editor = true,
            Err(e) => {
                st.error = Some(e);
                self.dialog = Dialog::Rename(st);
            }
        }
    }

    pub(super) fn rename_preview_dialog(&mut self, ctx: &egui::Context, mut st: Box<RenamePreviewState>) {
        let theme = self.theme.clone();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let (mut open, mut apply, mut cancel) = (true, false, false);
        let mut show: Option<(PathBuf, TextRange)> = None;
        let center = ctx.content_rect().center();
        egui::Window::new("Refactoring Preview").id(egui::Id::new("rename_preview")).collapsible(false).resizable(true).default_size([780.0, 460.0]).default_pos(center - Vec2::new(390.0, 260.0)).open(&mut open).show(ctx, |ui| {
            ui.label(egui::RichText::new(format!("Rename {} to '{}'", st.what, st.new_name)).strong().color(theme.text));
            for (reason, conflict) in &st.reasons {
                ui.label(egui::RichText::new(reason).color(if *conflict { theme.error } else { theme.warning }));
            }
            ui.separator();
            let tree_height = (ui.available_height() - 40.0).max(120.0);
            egui::ScrollArea::vertical().id_salt("rename_preview_scroll").max_height(tree_height).auto_shrink([false, false]).show(ui, |ui| {
                show = st.preview.ui(ui, &theme, &root, egui::Id::new("rename_preview_tree"));
            });
            ui.separator();
            if let Some(e) = &st.error {
                ui.label(egui::RichText::new(e).color(theme.error));
            }
            ui.horizontal(|ui| {
                let (n, files) = (st.preview.checked_count(), st.preview.checked_files());
                ui.label(egui::RichText::new(format!("{} in {}", plural(n, "change"), plural(files, "file"))).color(theme.text_dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let label = if st.preview.conflict_count() > 0 { "Do Refactor Anyway" } else { "Do Refactor" };
                    if ui.add_enabled(n > 0, egui::Button::new(label)).clicked() {
                        apply = true;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if let Some((path, range)) = show {
            self.navigate_to(&path, range);
        }
        if apply {
            let places = st.preview.checked().map(|i| (i.path.clone(), i.range)).collect();
            match self.apply_rename_changes(&st.old_name, &st.new_name, places) {
                Ok(_) => {
                    self.focus_editor = true;
                    return;
                }
                Err(e) => st.error = Some(e),
            }
            self.dialog = Dialog::RenamePreview(st);
        } else if open && !cancel {
            self.dialog = Dialog::RenamePreview(st);
        } else {
            self.focus_editor = true;
        }
    }

    pub(super) fn rename_problems_dialog(&mut self, ctx: &egui::Context, mut st: Box<RenameProblemsState>) {
        let theme = self.theme.clone();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let (mut open, mut keep, mut undo) = (true, false, false);
        let mut show: Option<(PathBuf, TextRange)> = None;
        egui::Window::new("Rename: Problems Detected").id(egui::Id::new("rename_problems")).collapsible(false).resizable(true).default_width(620.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.label(egui::RichText::new(format!("Renaming '{}' to '{}' changes what the code means:", st.old_name, st.new_name)).color(theme.text));
            egui::ScrollArea::vertical().id_salt("rename_problems_scroll").max_height(280.0).auto_shrink([false, true]).show(ui, |ui| {
                show = st.preview.ui(ui, &theme, &root, egui::Id::new("rename_problems_tree"));
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Keep Changes").clicked() {
                        keep = true;
                    }
                    if ui.button("Undo Rename").on_hover_text(format!("Put '{}' back at every renamed occurrence", st.old_name)).clicked() {
                        undo = true;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                keep = true;
            }
        });
        if let Some((path, range)) = show {
            self.navigate_to(&path, range);
        }
        if undo {
            match self.undo_inplace_rename(&st) {
                Ok(()) => self.set_status(format!("Rename undone: '{}' is back", st.old_name)),
                Err(e) => self.set_status(e),
            }
            self.focus_editor = true;
        } else if keep || !open {
            self.set_status(format!("Renamed '{}' to '{}' despite {}", st.old_name, st.new_name, plural(st.preview.conflict_count(), "problem")));
            self.focus_editor = true;
        } else {
            self.dialog = Dialog::RenameProblems(st);
        }
    }

    fn undo_inplace_rename(&mut self, st: &RenameProblemsState) -> Result<(), String> {
        let i = self.tab_index_of(&st.path).ok_or("The file is no longer open")?;
        let state = &mut self.tabs[i].state;
        let intact = state.doc.version() == st.version || st.ranges.iter().all(|r| r.end() <= state.doc.len() && state.doc.slice(*r) == st.new_name);
        if !intact {
            return Err("The file changed after the rename: use Edit › Undo instead".into());
        }
        state.apply_text_edits(st.ranges.iter().map(|r| (*r, st.old_name.clone())).collect(), "Undo Rename");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(text: &str, old: &str) -> (rustpy_text::Document, InplaceRename) {
        let doc = rustpy_text::Document::new(text);
        let original: Vec<TextRange> = text.match_indices(old).map(|(i, _)| TextRange::at(TextSize::new(i as u32), TextSize::new(old.len() as u32))).collect();
        let st = InplaceRename { tab_id: egui::Id::new("t"), old_name: old.into(), original, original_len: doc.len(), primary: 0 };
        (doc, st)
    }

    #[test]
    fn the_typed_name_is_found_from_the_document_length() {
        let (_, s) = st("total = 1\nprint(total)\n", "total");
        // Longer, shorter, empty, unchanged.
        for (text, typed) in [("grand_total = 1\nprint(grand_total)\n", "grand_total"), ("t = 1\nprint(t)\n", "t"), (" = 1\nprint()\n", ""), ("total = 1\nprint(total)\n", "total")] {
            let doc = rustpy_text::Document::new(text);
            let (name, ranges) = inplace_typed(&doc, &s).unwrap();
            assert_eq!(name, typed);
            assert!(ranges.iter().all(|r| doc.slice(*r) == typed), "{ranges:?}");
        }
        // Edited unevenly: not checked.
        assert!(inplace_typed(&rustpy_text::Document::new("tota = 1\nprint(total)\n"), &s).is_none());
        assert!(inplace_typed(&rustpy_text::Document::new("abcde = 1\nprint(vwxyz)\n"), &s).is_none());
        // A space typed into the name: the whole typed text, which is no identifier.
        let doc = rustpy_text::Document::new("a b = 1\nprint(a b)\n");
        assert_eq!(inplace_typed(&doc, &s).unwrap().0, "a b");
        let (doc, s) = st("x = 1\n", "x");
        assert_eq!(inplace_typed(&doc, &s).unwrap().0, "x");
    }

    /// Review: string literals with the name (dict keys) are left out of an
    /// in-place rename; the status bar says so.
    #[test]
    fn the_inplace_status_mentions_string_literals_left_out() {
        assert_eq!(inplace_status("name", 2, 0), "Rename in place: type the new name for `name` (2 occurrences); Enter or Esc to finish, Shift+F6 for the dialog");
        assert_eq!(inplace_status("name", 2, 2), "Rename in place: type the new name for `name` (2 occurrences, not the 2 string literals with the same text); Enter or Esc to finish, Shift+F6 for the dialog");
        assert!(inplace_status("x", 1, 1).contains("(1 occurrence, not the 1 string literal with the same text)"));
    }

    #[test]
    fn the_session_lasts_while_every_caret_is_on_an_occurrence() {
        use crate::editor::Caret;
        let at = |n: u32| TextSize::new(n);
        // One occurrence: the selected name, then typing over it, then a click elsewhere.
        let (doc, s) = st("x = 1\n", "x");
        assert!(inplace_editing(&doc, &[Caret::new(at(0), at(1))], &s));
        let typed = rustpy_text::Document::new("abc = 1\n");
        assert!(inplace_editing(&typed, &[Caret::at(at(3))], &s));
        assert!(!inplace_editing(&typed, &[Caret::at(at(6))], &s), "clicked away");
        // Two occurrences: both carets typing; one caret left after a click.
        let (doc, s) = st("total = 1\nprint(total)\n", "total");
        assert!(inplace_editing(&doc, &[Caret::new(at(0), at(5)), Caret::new(at(16), at(21))], &s));
        let typed = rustpy_text::Document::new("t = 1\nprint(t)\n");
        assert!(inplace_editing(&typed, &[Caret::at(at(1)), Caret::at(at(13))], &s));
        assert!(!inplace_editing(&typed, &[Caret::at(at(1))], &s));
        // Edited elsewhere: no longer a rename.
        assert!(!inplace_editing(&rustpy_text::Document::new("total = 12\nprint(total)\n"), &[Caret::at(at(0)), Caret::at(at(17))], &s));
    }

    #[test]
    fn edits_are_grouped_and_checked_before_anything_changes() {
        let r = |s: u32| TextRange::at(TextSize::new(s), TextSize::new(3));
        let places = vec![(PathBuf::from("/p/b.py"), r(10)), (PathBuf::from("/p/a.py"), r(4)), (PathBuf::from("/p/b.py"), r(0)), (PathBuf::from("/p/b.py"), r(10))];
        let by_file = edits_by_file(places, "go");
        assert_eq!(by_file.len(), 2);
        assert_eq!(by_file[0].0, PathBuf::from("/p/b.py"));
        assert_eq!(by_file[0].1.iter().map(|(r, _)| u32::from(r.start())).collect::<Vec<_>>(), vec![0, 10], "sorted, duplicates dropped");
        assert!(by_file.iter().flat_map(|(_, e)| e).all(|(_, t)| t == "go"));
        // An editor whose text moved under the ranges is refused.
        let doc = rustpy_text::Document::new("run = 1\nx = run\n");
        let edits = vec![(r(0), "go".to_string()), (r(12), "go".to_string())];
        assert!(holds_old_name(&doc, &edits, "run"));
        let edited = rustpy_text::Document::new("# moved\nrun = 1\nx = run\n");
        assert!(!holds_old_name(&edited, &edits, "run"));
        assert!(!holds_old_name(&rustpy_text::Document::new("run"), &edits, "run"), "a range past the end");
    }

    /// Keeps a file unwritable while alive.
    struct Unwritable(PathBuf);

    impl Drop for Unwritable {
        fn drop(&mut self) {
            let _ = std::process::Command::new("chattr").arg("-i").arg(&self.0).output();
            if let Ok(meta) = std::fs::metadata(&self.0) {
                let mut perms = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(&self.0, perms);
            }
        }
    }

    fn writable(path: &Path) -> bool {
        std::fs::OpenOptions::new().append(true).open(path).is_ok()
    }

    /// Makes `path` unwritable: read-only, or immutable (`chattr +i`) for
    /// root, whom permissions do not stop. `None` when this system cannot.
    fn unwritable(path: &Path) -> Option<Unwritable> {
        let guard = Unwritable(path.to_path_buf());
        let mut perms = std::fs::metadata(path).ok()?.permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms).ok()?;
        if !writable(path) {
            return Some(guard);
        }
        let _ = std::process::Command::new("chattr").arg("+i").arg(path).output();
        (!writable(path)).then_some(guard)
    }

    /// Review: a closed file that could not be written was reported as
    /// "Renamed …" (apply_file_ops' "not changed" status was overwritten).
    #[test]
    fn closed_files_are_checked_first_and_a_failed_write_is_no_success() {
        let dir = crate::git_jobs::TestDir::new("rename-closed");
        let path = dir.path().join("other.py");
        std::fs::write(&path, "from main import run\nrun()\n").unwrap();
        let r = |s: u32| TextRange::at(TextSize::new(s), TextSize::new(3));
        let edits = vec![(r(17), "go".to_string()), (r(21), "go".to_string())];
        assert_eq!(check_closed_file(&path, &edits, "run"), Ok(()));
        // Changed since the usages were found, or gone: nothing is renamed.
        assert!(check_closed_file(&path, &edits, "jog").unwrap_err().contains("changed since the usages were found: nothing was renamed"));
        assert!(check_closed_file(&dir.path().join("gone.py"), &edits, "run").unwrap_err().contains("cannot be read"));
        // Read-only or locked: refused before anything changes.
        match unwritable(&path) {
            Some(_guard) => {
                let e = check_closed_file(&path, &edits, "run").unwrap_err();
                assert!(e.starts_with("other.py cannot be written (") && e.ends_with("): nothing was renamed"), "{e}");
            }
            None => eprintln!("cannot make a file unwritable here: the write check is not exercised"),
        }
        // Applied: a file that still could not be written makes it an error.
        assert_eq!(rename_outcome("run", "go", 3, 2, &[]), Ok("Renamed 'run' to 'go': 3 occurrences in 2 files".to_string()));
        let e = rename_outcome("run", "go", 3, 2, &["/p/other.py: Permission denied (os error 13)".to_string()]).unwrap_err();
        assert!(e.starts_with("Rename of 'run' to 'go' is incomplete: 1 file was not changed (/p/other.py: Permission denied (os error 13))"), "{e}");
    }

    fn usage(path: &str, line: usize, dynamic: bool) -> Usage {
        Usage { path: PathBuf::from(path), range: TextRange::at(TextSize::new(4), TextSize::new(3)), line, column: 4, line_text: "    run()".into(), is_write: false, is_definition: line == 0, dynamic, non_code: false }
    }

    #[test]
    fn the_preview_groups_a_plan() {
        let plan = RenamePlan { old_name: "run".into(), new_name: "go".into(), code: vec![usage("/p/a.py", 0, false), usage("/p/b.py", 4, false)], dynamic: vec![usage("/p/c.py", 2, true)], text: Vec::new(), conflicts: Vec::new() };
        let (p, reasons) = rename_preview(&plan);
        assert_eq!(p.groups.iter().map(|g| g.kind).collect::<Vec<_>>(), vec![GroupKind::Code, GroupKind::Dynamic]);
        assert_eq!((p.checked_count(), p.checked_files()), (2, 2), "dynamic usages start unchecked");
        assert_eq!(p.groups[0].items[0].note, "def");
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].0.starts_with("1 dynamic usage on objects of unknown or ambiguous type"), "{reasons:?}");
    }
}
