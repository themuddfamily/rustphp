//! Git tool window: Local Changes (commit), Log, and branch operations
//! (roadmap §4.1).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{Color32, Sense, Vec2};
use rustpy_vcs::{CommitFile, CommitInfo, FileStatus, GitRepo, StatusEntry};

use crate::git_jobs::{GitJobs, GitOp};
use crate::history_store;
use crate::theme::UiTheme;

/// A destructive operation waiting for the user's confirmation.
#[derive(Clone, Debug, PartialEq)]
enum Confirm {
    /// Rollback of one file. `deletes`: the file is not in HEAD, so a rollback
    /// deletes it; then only `delete_local` (off by default) allows that, otherwise
    /// the file is just unstaged.
    Rollback { path: PathBuf, deletes: bool, delete_local: bool },
    /// Delete an unversioned file.
    DeleteUnversioned(PathBuf),
    /// Reset Current Branch to Here › Hard.
    ResetHard(String),
    DropStash { index: usize, message: String },
    /// Abort the merge / rebase / cherry-pick in progress.
    Abort(String),
}

impl Confirm {
    fn title(&self) -> &'static str {
        match self {
            Confirm::Rollback { .. } => "Rollback Changes",
            Confirm::DeleteUnversioned(_) => "Delete Unversioned File",
            Confirm::ResetHard(_) => "Reset --hard",
            Confirm::DropStash { .. } => "Drop Stash",
            Confirm::Abort(_) => "Abort Operation",
        }
    }

    fn button(&self) -> &'static str {
        match self {
            Confirm::Rollback { deletes: true, delete_local: false, .. } => "Unstage",
            Confirm::Rollback { .. } => "Rollback",
            Confirm::DeleteUnversioned(_) => "Delete",
            Confirm::ResetHard(_) => "Reset",
            Confirm::DropStash { .. } => "Drop",
            Confirm::Abort(_) => "Abort",
        }
    }

    fn message(&self, root: &Path) -> String {
        let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
        match self {
            Confirm::Rollback { path, deletes: false, .. } => format!("Discard the changes to {} and restore the committed version?", rel(path)),
            Confirm::Rollback { path, deletes: true, .. } => format!("{} is not in the last commit: rolling it back removes it from Git. The local file is kept unless you delete it below.", rel(path)),
            Confirm::DeleteUnversioned(path) => format!("Delete the unversioned file {}?", rel(path)),
            Confirm::ResetHard(id) => format!("Reset the current branch to {} and discard all uncommitted changes in tracked files?", &id[..7.min(id.len())]),
            Confirm::DropStash { index, message } => format!("Drop stash@{{{index}}} ({message})? Its changes cannot be recovered."),
            Confirm::Abort(op) => format!("Abort the {op} in progress? Conflict resolutions and other changes made during it are discarded."),
        }
    }

    /// Whether the working tree content is copied to Local History first.
    fn keeps_history(&self) -> bool {
        !matches!(self, Confirm::DropStash { .. } | Confirm::Rollback { deletes: true, delete_local: false, .. })
    }

    /// What the dialog says about Local History (None: nothing is kept).
    fn history_note(&self) -> Option<&'static str> {
        if !self.keeps_history() {
            return None;
        }
        Some(match self {
            Confirm::Rollback { path, .. } | Confirm::DeleteUnversioned(path) if path.is_file() && !history_store::can_snapshot(path) => "This file is binary or larger than 2 MB, so Local History cannot keep a copy: its current content will be lost.",
            Confirm::Rollback { .. } | Confirm::DeleteUnversioned(_) => "The current content is copied to Local History first.",
            _ => "Changed text files are copied to Local History first (binary files and files over 2 MB are not).",
        })
    }
}

/// Copies the files Git reports as changed (and, with `untracked`, unversioned
/// files) to Local History before an operation rewrites the working tree.
pub fn snapshot_working_tree(repo: &GitRepo, root: &Path, label: &str, untracked: bool) -> usize {
    snapshot_working_tree_in(&history_store::base_dir(), repo, root, label, untracked)
}

fn snapshot_working_tree_in(base: &Path, repo: &GitRepo, root: &Path, label: &str, untracked: bool) -> usize {
    let paths: Vec<PathBuf> = repo.status().unwrap_or_default().into_iter().filter(|e| untracked || e.status != FileStatus::Untracked).map(|e| e.path).collect();
    if paths.is_empty() {
        return 0;
    }
    history_store::snapshot_paths(base, Some(root), &paths, label, false)
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum GitTab {
    LocalChanges,
    Log,
    /// Git commands the IDE ran and their output.
    Console,
}

pub enum GitEvent {
    OpenFile(PathBuf),
    /// Open the conflict resolver for a path.
    ResolveConflict(PathBuf),
    /// Navigate to a commit in the log (e.g. from annotations).
    ShowCommit(String),
    Status(String),
    /// Files on disk changed (rollback/checkout): reload editors.
    FilesChanged,
    /// "Generate with AI" in the commit message box.
    GenerateCommitMessage,
    /// Push the current branch (directly, or through the Push dialog).
    Push,
    /// Fetch or Pull in the background.
    Run(GitOp),
}

pub struct GitPanel {
    /// Grammar hints under the commit message (Settings › Inspections › Grammar).
    pub check_grammar: bool,
    pub tab: GitTab,
    /// Lane layout for the log (parallel to `log` when not filtered).
    pub graph: Vec<rustpy_vcs::GraphCommit>,
    pub all_branches: bool,
    /// Log restricted to one file's history.
    pub log_filter: Option<PathBuf>,
    pub conflicts: Vec<PathBuf>,
    pub operation: Option<String>,
    pub stashes: Vec<rustpy_vcs::StashEntry>,
    pub stash_message: String,
    pub stash_untracked: bool,
    pub merge_message: String,
    pub entries: Vec<StatusEntry>,
    pub checked: HashSet<PathBuf>,
    pub message: String,
    pub amend: bool,
    pub log: Vec<CommitInfo>,
    pub selected_commit: Option<String>,
    commit_files: Vec<CommitFile>,
    selected_file: Option<PathBuf>,
    diff_text: String,
    pub last_refresh: f64,
    pub focus_message: bool,
    pub new_branch_name: String,
    pub branch_popup: bool,
    /// Destructive operation waiting for confirmation.
    confirm: Option<Confirm>,
    /// Local History note of the pending confirmation, keyed by its message.
    confirm_note: Option<(String, Option<&'static str>)>,
    /// Project root (Local History is kept per project).
    root: PathBuf,
    /// Background fetch/pull/push, the Git console and ask-pass prompts.
    pub jobs: GitJobs,
}

impl Default for GitPanel {
    fn default() -> Self {
        Self { tab: GitTab::LocalChanges, graph: Vec::new(), all_branches: false, log_filter: None, conflicts: Vec::new(), operation: None, stashes: Vec::new(), stash_message: String::new(), stash_untracked: false, merge_message: String::new(), entries: Vec::new(), checked: HashSet::new(), message: String::new(), amend: false, log: Vec::new(), selected_commit: None, commit_files: Vec::new(), selected_file: None, diff_text: String::new(), last_refresh: -100.0, focus_message: false, new_branch_name: String::new(), branch_popup: false, check_grammar: true, confirm: None, confirm_note: None, root: PathBuf::new(), jobs: GitJobs::default() }
    }
}

/// File status → text color (PyCharm "File Status Colors").
pub fn status_color(status: FileStatus, theme: &UiTheme) -> Option<Color32> {
    Some(match status {
        FileStatus::Unmodified => return None,
        FileStatus::Untracked => if theme.dark { Color32::from_rgb(0xD1, 0x67, 0x5A) } else { Color32::from_rgb(0xBF, 0x3F, 0x24) },
        FileStatus::Added => if theme.dark { Color32::from_rgb(0x73, 0xBE, 0x70) } else { Color32::from_rgb(0x0A, 0x7A, 0x0A) },
        FileStatus::Modified => if theme.dark { Color32::from_rgb(0x6C, 0x9E, 0xE2) } else { Color32::from_rgb(0x00, 0x32, 0xA0) },
        FileStatus::Deleted => Color32::from_gray(0x80),
        FileStatus::Renamed => if theme.dark { Color32::from_rgb(0x3A, 0xA7, 0xA3) } else { Color32::from_rgb(0x00, 0x7C, 0x7C) },
        FileStatus::Conflicted => if theme.dark { Color32::from_rgb(0xD5, 0x75, 0x6C) } else { Color32::from_rgb(0xC0, 0x1F, 0x1F) },
        FileStatus::Ignored => Color32::from_gray(0x6E),
    })
}

impl GitPanel {
    /// Reloads status and log from the repository.
    pub fn refresh(&mut self, repo: &GitRepo, now: f64) {
        self.entries = repo.status().unwrap_or_default();
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
        // Newly appeared files default to checked (like PyCharm's default changelist).
        let known: HashSet<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        self.checked.retain(|p| known.contains(p));
        for e in &self.entries {
            if e.status != FileStatus::Untracked && e.status != FileStatus::Ignored {
                self.checked.insert(e.path.clone());
            }
        }
        self.reload_log(repo);
        self.conflicts = repo.conflicts().unwrap_or_default();
        self.operation = repo.current_operation();
        self.stashes = repo.stash_list().unwrap_or_default();
        self.last_refresh = now;
    }

    fn reload_log(&mut self, repo: &GitRepo) {
        match &self.log_filter {
            Some(path) => {
                self.log = repo.file_history(path, 300).unwrap_or_default();
                self.graph.clear();
            }
            None => {
                self.graph = repo.log_graph(300, self.all_branches).unwrap_or_default();
                self.log = repo.log(300).unwrap_or_default();
            }
        }
    }

    /// Shows the history of one file in the Log tab.
    pub fn show_file_history(&mut self, repo: &GitRepo, path: &Path) {
        self.log_filter = Some(path.to_path_buf());
        self.tab = GitTab::Log;
        self.selected_commit = None;
        self.reload_log(repo);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, repo: Option<&GitRepo>, root: &Path, now: f64) -> Vec<GitEvent> {
        let mut events = Vec::new();
        if self.root != root {
            self.root = root.to_path_buf();
            self.confirm = None;
        }
        let Some(repo) = repo else {
            ui.label(egui::RichText::new("This project is not under Git version control.").color(theme.text_dim));
            if ui.button("Create Git Repository").clicked() {
                match GitRepo::init(root) {
                    Ok(_) => events.push(GitEvent::Status("Git repository created".into())),
                    Err(e) => events.push(GitEvent::Status(format!("Cannot create repository: {e}"))),
                }
            }
            return events;
        };
        if now - self.last_refresh > 2.0 {
            self.refresh(repo, now);
        }
        ui.horizontal(|ui| {
            if ui.selectable_label(self.tab == GitTab::LocalChanges, format!("Local Changes ({})", self.entries.len())).clicked() {
                self.tab = GitTab::LocalChanges;
            }
            if ui.selectable_label(self.tab == GitTab::Log, "Log").clicked() {
                self.tab = GitTab::Log;
            }
            if ui.selectable_label(self.tab == GitTab::Console, "Console").on_hover_text("Git commands run by the IDE and their output").clicked() {
                self.tab = GitTab::Console;
            }
            if ui.small_button("⟳").on_hover_text("Refresh").clicked() {
                self.refresh(repo, now);
            }
            let busy = self.jobs.is_busy();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, egui::Button::new("Fetch")).on_hover_text("Fetch all remotes (in the background)").clicked() {
                    events.push(GitEvent::Run(GitOp::Fetch));
                }
                if ui.add_enabled(!busy, egui::Button::new("Pull")).on_hover_text("Fast-forward the current branch (in the background)").clicked() {
                    events.push(GitEvent::Run(GitOp::Pull));
                }
                if ui.add_enabled(!busy, egui::Button::new("Push")).on_hover_text("Push the current branch; Git › Push… shows what will be pushed first").clicked() {
                    events.push(GitEvent::Push);
                }
                self.jobs.status_ui(ui, theme);
            });
        });
        ui.separator();
        match self.tab {
            GitTab::LocalChanges => self.local_changes(ui, theme, repo, now, &mut events),
            GitTab::Log => self.log_ui(ui, theme, repo, &mut events),
            GitTab::Console => self.jobs.console_ui(ui, theme),
        }
        self.confirm_window(ui.ctx(), theme, repo, now, &mut events);
        events
    }

    /// The pending confirmation, as a small window; runs the operation on OK.
    fn confirm_window(&mut self, ctx: &egui::Context, theme: &UiTheme, repo: &GitRepo, now: f64, events: &mut Vec<GitEvent>) {
        let Some(mut c) = self.confirm.take() else { return };
        let mut decided: Option<bool> = None;
        egui::Window::new(c.title()).id(egui::Id::new("git_confirm")).collapsible(false).resizable(false).default_width(460.0).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).order(egui::Order::Foreground).show(ctx, |ui| {
            let message = c.message(&self.root);
            ui.label(&message);
            if let Confirm::Rollback { deletes: true, delete_local, .. } = &mut c {
                ui.checkbox(delete_local, "Delete the local copy too");
            }
            if self.confirm_note.as_ref().is_none_or(|(m, _)| *m != message) {
                self.confirm_note = Some((message.clone(), c.history_note()));
            }
            if let Some((_, Some(note))) = &self.confirm_note {
                ui.label(egui::RichText::new(*note).color(theme.text_dim).small());
            }
            ui.horizontal(|ui| {
                if ui.button(egui::RichText::new(c.button()).color(theme.error)).clicked() {
                    decided = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    decided = Some(false);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                decided = Some(false);
            }
        });
        match decided {
            Some(true) => self.run_confirmed(c, repo, now, events),
            Some(false) => {}
            None => self.confirm = Some(c),
        }
    }

    fn run_confirmed(&mut self, c: Confirm, repo: &GitRepo, now: f64, events: &mut Vec<GitEvent>) {
        let root = self.root.clone();
        let base = history_store::base_dir();
        let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
        let msg = match &c {
            Confirm::Rollback { path, deletes: true, delete_local: false } => repo.unstage(path).map(|_| format!("Unstaged {} (the file was kept)", rel(path))),
            Confirm::Rollback { path, deletes, .. } => {
                history_store::snapshot_paths(&base, Some(&root), std::slice::from_ref(path), "Before rollback", *deletes);
                repo.rollback(path).map(|_| format!("Rolled back {}", rel(path)))
            }
            Confirm::DeleteUnversioned(path) => {
                history_store::snapshot_paths(&base, Some(&root), std::slice::from_ref(path), "Before delete", true);
                std::fs::remove_file(path).map(|_| format!("Deleted {}", rel(path))).map_err(anyhow::Error::from)
            }
            Confirm::ResetHard(id) => {
                snapshot_working_tree(repo, &root, "Before reset --hard", false);
                repo.reset(id, rustpy_vcs::ResetMode::Hard).map(|_| format!("Reset to {}", &id[..7.min(id.len())]))
            }
            Confirm::DropStash { index, .. } => {
                let r = repo.stash_drop(*index).map(|_| "Stash dropped".to_string());
                self.stashes = repo.stash_list().unwrap_or_default();
                r
            }
            Confirm::Abort(op) => {
                snapshot_working_tree(repo, &root, &format!("Before {op} abort"), false);
                repo.abort_operation().map(|_| format!("{} aborted", capitalize(op)))
            }
        };
        events.push(GitEvent::Status(match msg {
            Ok(m) => m,
            Err(e) => format!("{} failed: {e}", c.title()),
        }));
        events.push(GitEvent::FilesChanged);
        self.refresh(repo, now);
    }

    fn local_changes(&mut self, ui: &mut egui::Ui, theme: &UiTheme, repo: &GitRepo, now: f64, events: &mut Vec<GitEvent>) {
        let root = repo.root().to_path_buf();
        egui::Panel::right("git_commit_pane").resizable(true).default_size(380.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Commit Message").strong());
                if ui.small_button("Generate with AI").on_hover_text("Write the message from the checked changes with the AI Assistant").clicked() {
                    events.push(GitEvent::GenerateCommitMessage);
                }
            });
            let resp = ui.add(egui::TextEdit::multiline(&mut self.message).desired_rows(5).desired_width(f32::INFINITY).hint_text("Commit message"));
            if self.focus_message {
                resp.request_focus();
                self.focus_message = false;
            }
            // Grammar hints for the commit message, each with a one-click fix.
            if self.check_grammar && !self.message.trim().is_empty() {
                let issues = rustpy_grammar::check_prose(&self.message);
                let mut apply: Option<rustpy_grammar::Issue> = None;
                for issue in issues.iter().take(5) {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("Grammar: {}", issue.message)).color(theme.warning).small());
                        if let Some(r) = issue.replacements.first() {
                            if ui.small_button(format!("→ {r}")).clicked() {
                                apply = Some(issue.clone());
                            }
                        }
                    });
                }
                if let Some(i) = apply {
                    self.message = rustpy_grammar::apply_first_fixes(&self.message, &[i]);
                }
            }
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.amend, "Amend").changed() && self.amend && self.message.trim().is_empty() {
                    self.message = repo.head_message().unwrap_or_default();
                }
                let n = self.checked.len();
                let can = (!self.message.trim().is_empty() && n > 0) || self.amend;
                if ui.add_enabled(can, egui::Button::new(format!("Commit ({n})"))).clicked() {
                    let paths: Vec<PathBuf> = self.checked.iter().cloned().collect();
                    match repo.commit(&paths, self.message.trim(), self.amend) {
                        Ok(id) => {
                            events.push(GitEvent::Status(format!("Committed {} file(s) as {}", paths.len(), &id[..7])));
                            self.message.clear();
                            self.amend = false;
                            self.refresh(repo, now);
                        }
                        Err(e) => events.push(GitEvent::Status(format!("Commit failed: {e}"))),
                    }
                }
                if ui.add_enabled(!self.message.trim().is_empty() && !self.checked.is_empty(), egui::Button::new("Commit and Push…")).clicked() {
                    let paths: Vec<PathBuf> = self.checked.iter().cloned().collect();
                    match repo.commit(&paths, self.message.trim(), false) {
                        Ok(_) => {
                            self.message.clear();
                            self.refresh(repo, now);
                            events.push(GitEvent::Push);
                        }
                        Err(e) => events.push(GitEvent::Status(format!("Commit failed: {e}"))),
                    }
                }
            });
            ui.separator();
            // Diff preview of the selected file.
            if let Some(sel) = self.selected_file.clone() {
                ui.label(egui::RichText::new(sel.strip_prefix(&root).unwrap_or(&sel).display().to_string()).color(theme.text_dim).small());
                egui::ScrollArea::both().id_salt("git_local_diff").auto_shrink([false, false]).show(ui, |ui| {
                    diff_text_ui(ui, theme, &self.diff_text);
                });
            }
        });
        egui::ScrollArea::vertical().id_salt("git_changes").auto_shrink([false, false]).show(ui, |ui| {
            // Merge / rebase in progress and conflicts.
            if let Some(op) = self.operation.clone() {
                egui::Frame::new().fill(theme.hover_bg).inner_margin(egui::Margin::same(6)).corner_radius(3).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{} in progress", capitalize(&op))).strong().color(theme.warning));
                        if self.conflicts.is_empty() && op == "merge" {
                            ui.add(egui::TextEdit::singleline(&mut self.merge_message).hint_text("Merge commit message").desired_width(220.0));
                            if ui.button("Finish merge").clicked() {
                                let msg = if self.merge_message.trim().is_empty() { "Merge".to_string() } else { self.merge_message.trim().to_string() };
                                events.push(GitEvent::Status(match repo.finish_merge(&msg) {
                                    Ok(id) => format!("Merge committed as {}", &id[..7.min(id.len())]),
                                    Err(e) => e.to_string(),
                                }));
                                self.refresh(repo, now);
                            }
                        }
                        if ui.button(egui::RichText::new("Abort…").color(theme.error)).clicked() {
                            self.confirm = Some(Confirm::Abort(op.clone()));
                        }
                    });
                });
            }
            if !self.conflicts.is_empty() {
                ui.label(egui::RichText::new(format!("Merge Conflicts ({})", self.conflicts.len())).strong().color(theme.error));
                let conflicts = self.conflicts.clone();
                for p in conflicts {
                    let rel = p.strip_prefix(&root).unwrap_or(&p).display().to_string();
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(egui::RichText::new(&rel).color(theme.error));
                        if ui.small_button("Resolve…").clicked() {
                            events.push(GitEvent::ResolveConflict(p.clone()));
                        }
                        if ui.small_button("Accept Yours").clicked() {
                            history_store::snapshot_paths(&history_store::base_dir(), Some(&self.root), std::slice::from_ref(&p), "Before resolve", false);
                            match repo.conflict_sides(&p).and_then(|(_, ours, _)| repo.resolve_conflict(&p, &ours)) {
                                Ok(()) => events.push(GitEvent::FilesChanged),
                                Err(e) => events.push(GitEvent::Status(e.to_string())),
                            }
                            self.refresh(repo, now);
                        }
                        if ui.small_button("Accept Theirs").clicked() {
                            history_store::snapshot_paths(&history_store::base_dir(), Some(&self.root), std::slice::from_ref(&p), "Before resolve", false);
                            match repo.conflict_sides(&p).and_then(|(_, _, theirs)| repo.resolve_conflict(&p, &theirs)) {
                                Ok(()) => events.push(GitEvent::FilesChanged),
                                Err(e) => events.push(GitEvent::Status(e.to_string())),
                            }
                            self.refresh(repo, now);
                        }
                    });
                }
                ui.separator();
            }
            let mut toggle: Option<PathBuf> = None;
            let groups: [(&str, Vec<usize>); 2] = [
                ("Changes", self.entries.iter().enumerate().filter(|(_, e)| e.status != FileStatus::Untracked).map(|(i, _)| i).collect()),
                ("Unversioned Files", self.entries.iter().enumerate().filter(|(_, e)| e.status == FileStatus::Untracked).map(|(i, _)| i).collect()),
            ];
            let mut rollback: Option<PathBuf> = None;
            let mut delete: Option<PathBuf> = None;
            let mut select: Option<PathBuf> = None;
            let mut open: Option<PathBuf> = None;
            for (title, idxs) in groups {
                if idxs.is_empty() {
                    continue;
                }
                ui.horizontal(|ui| {
                    let all = idxs.iter().all(|i| self.checked.contains(&self.entries[*i].path));
                    let mut v = all;
                    if ui.checkbox(&mut v, "").changed() {
                        for i in &idxs {
                            let p = self.entries[*i].path.clone();
                            if v {
                                self.checked.insert(p);
                            } else {
                                self.checked.remove(&p);
                            }
                        }
                    }
                    ui.label(egui::RichText::new(format!("{title} ({})", idxs.len())).strong());
                });
                for i in idxs {
                    let e = &self.entries[i];
                    let rel = e.path.strip_prefix(&root).unwrap_or(&e.path).display().to_string();
                    let color = status_color(e.status, theme).unwrap_or(theme.text);
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        let mut c = self.checked.contains(&e.path);
                        if ui.checkbox(&mut c, "").changed() {
                            toggle = Some(e.path.clone());
                        }
                        let label = ui.add(egui::Label::new(egui::RichText::new(&rel).color(color)).sense(Sense::click()));
                        if label.clicked() {
                            select = Some(e.path.clone());
                        }
                        if label.double_clicked() {
                            open = Some(e.path.clone());
                        }
                        label.context_menu(|ui| {
                            if ui.button("Show Diff").clicked() {
                                select = Some(e.path.clone());
                                ui.close();
                            }
                            if ui.button("Open in Editor").clicked() {
                                open = Some(e.path.clone());
                                ui.close();
                            }
                            if e.status == FileStatus::Untracked {
                                if ui.button("Delete…").clicked() {
                                    delete = Some(e.path.clone());
                                    ui.close();
                                }
                            } else if ui.button("Rollback…").clicked() {
                                rollback = Some(e.path.clone());
                                ui.close();
                            }
                        });
                        ui.label(egui::RichText::new(e.status.label()).color(theme.text_dim).small());
                    });
                }
            }
            if let Some(p) = toggle {
                if !self.checked.remove(&p) {
                    self.checked.insert(p);
                }
            }
            if let Some(p) = select {
                let current = std::fs::read_to_string(&p).unwrap_or_default();
                let old = repo.head_text(&p).unwrap_or_default();
                self.diff_text = unified_diff(&old, &current, &p.strip_prefix(&root).unwrap_or(&p).display().to_string());
                self.selected_file = Some(p);
            }
            if let Some(p) = open {
                events.push(GitEvent::OpenFile(p));
            }
            if let Some(p) = rollback {
                self.confirm = Some(Confirm::Rollback { deletes: repo.head_text(&p).is_none(), delete_local: false, path: p });
            }
            if let Some(p) = delete {
                self.confirm = Some(Confirm::DeleteUnversioned(p));
            }
            if self.entries.is_empty() {
                ui.label(egui::RichText::new("No changes").color(theme.text_dim));
            }
        });
    }

    fn log_ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, repo: &GitRepo, events: &mut Vec<GitEvent>) {
        let root = repo.root().to_path_buf();
        ui.horizontal(|ui| {
            if let Some(f) = self.log_filter.clone() {
                ui.label(egui::RichText::new(format!("History: {}", f.strip_prefix(&root).unwrap_or(&f).display())).strong());
                if ui.small_button("Show all commits").clicked() {
                    self.log_filter = None;
                    self.reload_log(repo);
                }
            } else if ui.checkbox(&mut self.all_branches, "All branches").changed() {
                self.reload_log(repo);
            }
            ui.separator();
            ui.label(egui::RichText::new(format!("Stashes ({})", self.stashes.len())).color(theme.text_dim));
            ui.add(egui::TextEdit::singleline(&mut self.stash_message).hint_text("Stash message").desired_width(160.0));
            ui.checkbox(&mut self.stash_untracked, "untracked");
            if ui.small_button("Stash changes").clicked() {
                let msg = self.stash_message.trim().to_string();
                snapshot_working_tree(repo, &self.root, "Before stash", self.stash_untracked);
                events.push(GitEvent::Status(match repo.stash_push(Some(msg.as_str()).filter(|m| !m.is_empty()), self.stash_untracked) {
                    Ok(()) => "Changes stashed".into(),
                    Err(e) => e.to_string(),
                }));
                self.stash_message.clear();
                events.push(GitEvent::FilesChanged);
                self.stashes = repo.stash_list().unwrap_or_default();
            }
            let stashes = self.stashes.clone();
            for st in stashes.iter().take(5) {
                ui.menu_button(format!("stash@{{{}}}: {}", st.index, truncate(&st.message, 28)), |ui| {
                    if ui.button("Pop").clicked() {
                        snapshot_working_tree(repo, &self.root, "Before unstash", false);
                        events.push(GitEvent::Status(match repo.stash_pop(st.index) { Ok(()) => "Stash popped".into(), Err(e) => e.to_string() }));
                        events.push(GitEvent::FilesChanged);
                        self.stashes = repo.stash_list().unwrap_or_default();
                        ui.close();
                    }
                    if ui.button("Apply").clicked() {
                        snapshot_working_tree(repo, &self.root, "Before unstash", false);
                        events.push(GitEvent::Status(match repo.stash_apply(st.index) { Ok(()) => "Stash applied".into(), Err(e) => e.to_string() }));
                        events.push(GitEvent::FilesChanged);
                        ui.close();
                    }
                    if ui.button("Drop…").clicked() {
                        self.confirm = Some(Confirm::DropStash { index: st.index, message: truncate(&st.message, 60) });
                        ui.close();
                    }
                });
            }
        });
        ui.separator();
        egui::Panel::right("git_log_details").resizable(true).default_size(420.0).show(ui, |ui| {
            let Some(id) = self.selected_commit.clone() else {
                ui.label(egui::RichText::new("Select a commit to see details").color(theme.text_dim));
                return;
            };
            let Some(c) = self.log.iter().find(|c| c.id == id).cloned() else { return };
            ui.label(egui::RichText::new(&c.message).color(theme.text));
            ui.label(egui::RichText::new(format!("{} <{}> · {} · {}", c.author, c.email, c.date_string(), c.short_id)).color(theme.text_dim).small());
            ui.separator();
            let mut pick: Option<PathBuf> = None;
            for f in &self.commit_files {
                let rel = f.path.strip_prefix(&root).unwrap_or(&f.path).display().to_string();
                let color = status_color(f.status, theme).unwrap_or(theme.text);
                let resp = ui.add(egui::Label::new(egui::RichText::new(format!("{rel}   +{} −{}", f.additions, f.deletions)).color(color)).sense(Sense::click()));
                if resp.clicked() {
                    pick = Some(f.path.clone());
                }
            }
            if let Some(p) = pick {
                self.diff_text = repo.commit_file_diff(&id, &p).unwrap_or_default();
                self.selected_file = Some(p);
            }
            if self.selected_file.is_some() && !self.diff_text.is_empty() {
                ui.separator();
                egui::ScrollArea::both().id_salt("git_commit_diff").auto_shrink([false, false]).show(ui, |ui| {
                    diff_text_ui(ui, theme, &self.diff_text);
                });
            }
        });
        egui::ScrollArea::vertical().id_salt("git_log").auto_shrink([false, false]).show(ui, |ui| {
            let mut pick: Option<String> = None;
            let mut op: Option<(String, LogOp)> = None;
            let lane_w = 14.0;
            let graph_w = if self.graph.is_empty() { 0.0 } else { (self.graph.iter().map(|g| g.lane_count).max().unwrap_or(1) as f32 * lane_w + 8.0).min(140.0) };
            let lane_colors = [Color32::from_rgb(0x4A, 0x88, 0xC7), Color32::from_rgb(0x59, 0xA8, 0x69), Color32::from_rgb(0xC7, 0x7C, 0x3A), Color32::from_rgb(0xB0, 0x6A, 0xC9), Color32::from_rgb(0xC9, 0x5A, 0x5A), Color32::from_rgb(0x3A, 0xB0, 0xB0)];
            let graph_by_id: std::collections::HashMap<&str, &rustpy_vcs::GraphCommit> = self.graph.iter().map(|g| (g.id.as_str(), g)).collect();
            for c in &self.log {
                let selected = self.selected_commit.as_deref() == Some(c.id.as_str());
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 2.0, theme.selection_inactive_bg);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                }
                let mut x = rect.left() + 6.0;
                let y = rect.center().y;
                if let Some(g) = graph_by_id.get(c.id.as_str()) {
                    let lane_x = |lane: usize| rect.left() + 8.0 + lane as f32 * lane_w;
                    for (from, to) in &g.lanes_in {
                        let color = lane_colors[*to % lane_colors.len()];
                        ui.painter().line_segment([egui::Pos2::new(lane_x(*from), y), egui::Pos2::new(lane_x(*to), rect.bottom() + 11.0)], egui::Stroke::new(1.5, color));
                    }
                    // Continue lanes that pass through this row from the previous row.
                    let color = lane_colors[g.lane % lane_colors.len()];
                    ui.painter().line_segment([egui::Pos2::new(lane_x(g.lane), rect.top() - 11.0), egui::Pos2::new(lane_x(g.lane), y)], egui::Stroke::new(1.5, color));
                    ui.painter().circle_filled(egui::Pos2::new(lane_x(g.lane), y), 4.0, color);
                    x += graph_w;
                }
                resp.context_menu(|ui| {
                    if ui.button("Checkout Revision").clicked() {
                        op = Some((c.id.clone(), LogOp::Checkout));
                        ui.close();
                    }
                    if ui.button("Cherry-pick").clicked() {
                        op = Some((c.id.clone(), LogOp::CherryPick));
                        ui.close();
                    }
                    if ui.button("Revert Commit").clicked() {
                        op = Some((c.id.clone(), LogOp::Revert));
                        ui.close();
                    }
                    ui.menu_button("Reset Current Branch to Here", |ui| {
                        for (label, mode) in [("Soft (keep changes staged)", rustpy_vcs::ResetMode::Soft), ("Mixed (keep changes)", rustpy_vcs::ResetMode::Mixed), ("Hard (discard changes)…", rustpy_vcs::ResetMode::Hard)] {
                            if ui.button(label).clicked() {
                                op = Some((c.id.clone(), LogOp::Reset(mode)));
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Create Tag…").clicked() {
                        op = Some((c.id.clone(), LogOp::Tag));
                        ui.close();
                    }
                    if ui.button("Copy Revision Number").clicked() {
                        ui.ctx().copy_text(c.id.clone());
                        ui.close();
                    }
                });
                for r in &c.refs {
                    let bg = if r.starts_with("origin/") || r.contains('/') { Color32::from_rgb(0x4A, 0x6F, 0x4A) } else { Color32::from_rgb(0x4A, 0x88, 0xC7) };
                    let galley = ui.fonts_mut(|f| f.layout_no_wrap(r.clone(), egui::FontId::proportional(11.0), Color32::WHITE));
                    let w = galley.size().x + 8.0;
                    ui.painter().rect_filled(egui::Rect::from_min_size(egui::Pos2::new(x, y - 8.0), Vec2::new(w, 16.0)), 3.0, bg);
                    ui.painter().galley(egui::Pos2::new(x + 4.0, y - galley.size().y / 2.0), galley, Color32::WHITE);
                    x += w + 4.0;
                }
                let summary_w = rect.width() - (x - rect.left()) - 320.0;
                let mut summary = c.summary.clone();
                let max_chars = (summary_w / 7.0).max(10.0) as usize;
                if summary.chars().count() > max_chars {
                    summary = summary.chars().take(max_chars.saturating_sub(1)).collect::<String>() + "…";
                }
                ui.painter().text(egui::Pos2::new(x, y), egui::Align2::LEFT_CENTER, summary, egui::FontId::proportional(13.0), theme.text);
                ui.painter().text(egui::Pos2::new(rect.right() - 230.0, y), egui::Align2::LEFT_CENTER, &c.author, egui::FontId::proportional(12.0), theme.text_dim);
                ui.painter().text(egui::Pos2::new(rect.right() - 110.0, y), egui::Align2::LEFT_CENTER, c.date_string(), egui::FontId::proportional(12.0), theme.text_dim);
                ui.painter().text(egui::Pos2::new(rect.right() - 6.0, y), egui::Align2::RIGHT_CENTER, &c.short_id, egui::FontId::monospace(12.0), theme.text_dim);
                if resp.clicked() {
                    pick = Some(c.id.clone());
                }
            }
            if let Some(id) = pick {
                self.commit_files = repo.commit_files(&id).unwrap_or_default();
                self.selected_commit = Some(id);
                self.selected_file = None;
                self.diff_text.clear();
            }
            if let Some((id, LogOp::Reset(rustpy_vcs::ResetMode::Hard))) = &op {
                self.confirm = Some(Confirm::ResetHard(id.clone()));
                op = None;
            }
            if let Some((id, op)) = op {
                let short = id[..7.min(id.len())].to_string();
                let label = match op {
                    LogOp::Checkout => "Before checkout",
                    LogOp::CherryPick => "Before cherry-pick",
                    LogOp::Revert => "Before revert commit",
                    LogOp::Reset(_) | LogOp::Tag => "",
                };
                if !label.is_empty() {
                    snapshot_working_tree(repo, &self.root, label, false);
                }
                let result = match op {
                    LogOp::Checkout => repo.checkout_commit(&id).map(|_| format!("Checked out {short} (detached HEAD)")),
                    LogOp::CherryPick => repo.cherry_pick(&id).map(|c| if c.is_empty() { format!("Cherry-picked {short}") } else { format!("Cherry-pick of {short} has {} conflict(s)", c.len()) }),
                    LogOp::Revert => repo.revert_commit(&id).map(|c| if c.is_empty() { format!("Reverted {short}") } else { format!("Revert of {short} has {} conflict(s)", c.len()) }),
                    LogOp::Reset(mode) => repo.reset(&id, mode).map(|_| format!("Reset to {short}")),
                    LogOp::Tag => {
                        let name = format!("tag-{short}");
                        repo.create_tag(&name, None).map(|_| format!("Created tag {name} (rename it in the Branches dialog)"))
                    }
                };
                events.push(GitEvent::Status(match result { Ok(m) => m, Err(e) => e.to_string() }));
                events.push(GitEvent::FilesChanged);
                self.refresh(repo, 0.0);
            }
            if self.log.is_empty() {
                ui.label(egui::RichText::new("No commits yet").color(theme.text_dim));
            }
        });
    }
}

#[derive(Clone, Copy)]
enum LogOp {
    Checkout,
    CherryPick,
    Revert,
    Reset(rustpy_vcs::ResetMode),
    Tag,
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

/// Renders unified diff text with +/- coloring.
pub fn diff_text_ui(ui: &mut egui::Ui, theme: &UiTheme, text: &str) {
    let mono = egui::FontId::monospace(12.0);
    for line in text.lines() {
        let (color, bg) = if line.starts_with('+') && !line.starts_with("+++") {
            (theme.success, Some(if theme.dark { Color32::from_rgb(0x29, 0x44, 0x36) } else { Color32::from_rgb(0xDD, 0xFF, 0xDD) }))
        } else if line.starts_with('-') && !line.starts_with("---") {
            (theme.error, Some(if theme.dark { Color32::from_rgb(0x4B, 0x2B, 0x2B) } else { Color32::from_rgb(0xFF, 0xDD, 0xDD) }))
        } else if line.starts_with("@@") {
            (theme.accent, None)
        } else {
            (theme.text_dim, None)
        };
        let mut rt = egui::RichText::new(line).font(mono.clone()).color(color);
        if let Some(bg) = bg {
            rt = rt.background_color(bg);
        }
        ui.label(rt);
    }
}

/// Builds a unified diff for display.
pub fn unified_diff(old: &str, new: &str, name: &str) -> String {
    use similar::TextDiff;
    let diff = TextDiff::from_lines(old, new);
    diff.unified_diff().context_radius(3).header(&format!("a/{name}"), &format!("b/{name}")).to_string()
}

/// Map used by the project tree for file colors.
pub type StatusMap = HashMap<PathBuf, FileStatus>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmations_describe_what_happens() {
        let root = Path::new("/p");
        let added = Confirm::Rollback { path: root.join("new.py"), deletes: true, delete_local: false };
        assert_eq!(added.button(), "Unstage", "an added file is kept unless the box is ticked");
        assert!(!added.keeps_history());
        assert!(added.message(root).contains("new.py"));
        let delete = Confirm::Rollback { path: root.join("new.py"), deletes: true, delete_local: true };
        assert_eq!(delete.button(), "Rollback");
        assert!(delete.keeps_history());
        let modified = Confirm::Rollback { path: root.join("a.py"), deletes: false, delete_local: false };
        assert!(modified.message(root).starts_with("Discard the changes to a.py"));
        assert!(Confirm::ResetHard("0123456789abcdef".into()).message(root).contains("0123456"));
        assert!(!Confirm::DropStash { index: 0, message: "wip".into() }.keeps_history());
        assert!(Confirm::Abort("merge".into()).keeps_history());
    }

    #[test]
    fn working_tree_snapshot_covers_changed_files() {
        let dir = std::env::temp_dir().join(format!("rustpy-gitpanel-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let work = dir.join("repo");
        std::fs::create_dir_all(&work).unwrap();
        let repo = GitRepo::init(&work).unwrap();
        let root = repo.root().to_path_buf();
        std::fs::write(root.join("a.py"), "a = 1\n").unwrap();
        repo.commit(&[root.join("a.py")], "init", false).unwrap();
        std::fs::write(root.join("a.py"), "a = 2\n").unwrap();
        std::fs::write(root.join("scratch.py"), "tmp\n").unwrap();
        let base = dir.join("history");
        assert_eq!(snapshot_working_tree_in(&base, &repo, &root, "Before reset --hard", false), 1, "tracked changes only");
        assert_eq!(snapshot_working_tree_in(&base, &repo, &root, "Before stash", true), 1, "a.py is unchanged since; scratch.py is new");
        let entries = history_store::list_entries(&history_store::file_dir(&base, Some(&root), &root.join("a.py")));
        assert_eq!(entries.len(), 1);
        assert_eq!(std::fs::read_to_string(&entries[0].file).unwrap(), "a = 2\n");
        std::fs::remove_dir_all(dir).ok();
    }
}
