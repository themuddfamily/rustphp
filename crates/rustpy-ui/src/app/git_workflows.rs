//! Git Branches popup and Update Project (roadmap §4.1 Branches, Operations):
//! remote branches checked out as local tracking branches, Smart Checkout when
//! local changes are in the way, New Branch from any branch, merge, rebase and
//! pull into the current branch, and Update Project by merge or rebase on a
//! worker thread.

use super::*;
use rustpy_vcs::{CheckoutOutcome, SyncOutcome, UpdateMethod};

/// Options of the Update Project dialog (saved to Settings › Version Control › Git).
pub(super) struct UpdateDialog {
    method: UpdateMethod,
    autostash: bool,
    dont_ask: bool,
}

/// What the Branches popup asked for in a frame.
enum BranchOp {
    Create(String),
    Checkout(String),
    CheckoutRemote(String),
    SmartCheckout(String),
    NewBranchFrom { start: String, name: String, checkout: bool },
    Merge(String),
    Rebase(String),
    Pull { remote_ref: String, method: UpdateMethod },
    Compare(String),
    Delete(String),
    Rename { old: String, new: String },
    DeleteTag(String),
}

/// Status line for an update, pull or rebase.
pub(super) fn describe_sync(what: &str, out: &SyncOutcome) -> String {
    let n = out.conflicts.len();
    if out.up_to_date {
        format!("{what}: already up to date")
    } else if n > 0 && out.stopped.is_some() {
        format!("{what} stopped on {n} conflict(s): resolve them in the Git tool window, then Continue")
    } else if n > 0 {
        format!("{what} finished, but re-applying your local changes conflicted in {n} file(s); they are also kept in the stash")
    } else if out.fast_forward {
        format!("{what}: fast-forwarded {} commit(s)", out.incoming)
    } else if out.incoming > 0 {
        format!("{what}: {} incoming commit(s) integrated", out.incoming)
    } else {
        format!("{what}: done")
    }
}

/// Status line for a (smart) checkout.
fn describe_checkout(name: &str, out: &CheckoutOutcome) -> String {
    if !out.stashed {
        format!("Checked out '{name}'")
    } else if !out.conflicts.is_empty() {
        format!("Checked out '{name}'; re-applying your local changes conflicted in {} file(s): resolve them in the Git tool window (the changes are also kept in stash@{{0}})", out.conflicts.len())
    } else if out.stash_kept {
        format!("Checked out '{name}'; your local changes could not be re-applied and are kept in stash@{{0}}")
    } else {
        format!("Checked out '{name}' (local changes were stashed and re-applied)")
    }
}

/// Whether a pointer button went down inside `area` this frame.
fn pressed_in(ui: &egui::Ui, area: egui::Rect) -> bool {
    ui.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| area.contains(p)))
}

/// Why a git operation failed, in one line (git's `error:`/`fatal:` line).
fn short_error(e: &anyhow::Error) -> String {
    rustpy_vcs::failure_reason(e)
}

impl BranchOp {
    /// The Local History label of the snapshot taken before an operation that
    /// rewrites files in the working tree (pulls snapshot on their worker).
    fn history_label(&self) -> Option<&'static str> {
        match self {
            BranchOp::Checkout(_) | BranchOp::CheckoutRemote(_) | BranchOp::SmartCheckout(_) | BranchOp::NewBranchFrom { checkout: true, .. } => Some("Before checkout"),
            BranchOp::Merge(_) => Some("Before merge"),
            BranchOp::Rebase(_) => Some("Before rebase"),
            _ => None,
        }
    }

    /// Whether the operation rewrites files in the working tree, so the editors
    /// must be saved first: a checkout must see unsaved edits (Smart Checkout
    /// keeps them) and must not leave buffers of the previous branch behind.
    fn changes_files(&self) -> bool {
        match self {
            BranchOp::Checkout(_) | BranchOp::CheckoutRemote(_) | BranchOp::SmartCheckout(_) | BranchOp::Merge(_) | BranchOp::Rebase(_) | BranchOp::Pull { .. } => true,
            BranchOp::NewBranchFrom { checkout, .. } => *checkout,
            BranchOp::Create(_) | BranchOp::Compare(_) | BranchOp::Delete(_) | BranchOp::Rename { .. } | BranchOp::DeleteTag(_) => false,
        }
    }
}

impl IdeApp {
    /// Runs a git job on a worker thread with its own repository handle; its
    /// message goes to the status bar and the Git views refresh when it is done.
    /// The changed files are first copied to Local History under `history_label`
    /// (on the worker, before the job touches them).
    pub(super) fn spawn_git_job(&mut self, busy: &str, history_label: &str, job: impl FnOnce(&GitRepo) -> String + Send + 'static) {
        let Some((root, hist_root)) = self.project.as_ref().and_then(|p| p.git.as_ref().map(|g| (g.root().to_path_buf(), p.root.clone()))) else {
            self.set_status("Not a Git repository");
            return;
        };
        let label = history_label.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let msg = match GitRepo::discover(&root) {
                Some(repo) => {
                    crate::git_panel::snapshot_working_tree(&repo, &hist_root, &label, false);
                    job(&repo)
                }
                None => "Not a Git repository".to_string(),
            };
            let _ = tx.send(msg);
        });
        self.background_status.push(rx);
        self.set_status(busy);
    }

    /// After a background job: reload editors whose files changed and show
    /// conflicts an update or pull stopped on.
    pub(super) fn after_background_job(&mut self) {
        self.reload_changed_files();
        self.git_panel.last_refresh = -100.0;
        let conflicted = self.project.as_ref().and_then(|p| p.git.as_ref()).is_some_and(|g| !g.conflicts().unwrap_or_default().is_empty());
        if conflicted {
            self.bottom = Some(BottomTool::Git);
            self.git_panel.tab = crate::git_panel::GitTab::LocalChanges;
        }
    }

    /// The Git tool window commits, rolls back, stashes and checks out files on
    /// disk, so (like PyCharm before VCS actions) the editors are saved when the
    /// pointer is pressed in the tool window's content (the rest of `ui`), before
    /// a button's click fires on release. Otherwise Commit would record the saved
    /// text rather than what the editor shows, and Rollback would leave the edits
    /// in a buffer that is not reloaded.
    pub(super) fn save_before_git_panel_input(&mut self, ui: &egui::Ui) {
        if pressed_in(ui, ui.available_rect_before_wrap()) && self.tabs.iter().any(|t| t.state.doc.is_modified()) {
            self.save_all();
        }
    }

    /// Update Project (Ctrl+T, Git › Pull): asks for merge or rebase unless
    /// "Don't show again" was chosen.
    pub(super) fn update_project(&mut self) {
        if self.project.as_ref().and_then(|p| p.git.as_ref()).is_none() {
            self.set_status("Not a Git repository");
            return;
        }
        let vcs = &self.settings.vcs;
        if vcs.update_dont_ask {
            self.run_update(UpdateMethod::from_setting(&vcs.update_method), vcs.update_autostash);
        } else {
            self.dialog = Dialog::UpdateProject(UpdateDialog { method: UpdateMethod::from_setting(&vcs.update_method), autostash: vcs.update_autostash, dont_ask: false });
        }
    }

    fn run_update(&mut self, method: UpdateMethod, autostash: bool) {
        self.save_all();
        self.spawn_git_job("Updating project…", "Before update", move |repo| match repo.update(method, autostash) {
            Ok(out) => describe_sync("Update Project", &out),
            Err(e) => format!("Update Project failed: {}", short_error(&e)),
        });
    }

    pub(super) fn update_project_dialog(&mut self, ctx: &egui::Context, mut st: UpdateDialog) {
        let theme = self.theme.clone();
        let mut open = true;
        let (mut go, mut cancel) = (false, false);
        let (branch, upstream) = self.project.as_ref().and_then(|p| p.git.as_ref()).map(|g| (g.current_branch(), g.upstream_of_current())).unwrap_or((None, None));
        egui::Window::new("Update Project").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            let name = branch.as_deref().unwrap_or("HEAD");
            match &upstream {
                Some(u) => ui.label(format!("Update '{name}' from '{u}'")),
                None => ui.label(egui::RichText::new(format!("'{name}' has no upstream branch: push it first or check out a remote branch")).color(theme.warning)),
            };
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Update type").strong());
            ui.radio_value(&mut st.method, UpdateMethod::Merge, "Merge incoming changes into the current branch");
            ui.radio_value(&mut st.method, UpdateMethod::Rebase, "Rebase the current branch on top of incoming changes");
            ui.add_space(4.0);
            ui.checkbox(&mut st.autostash, "Stash local changes before updating and restore them afterwards");
            ui.checkbox(&mut st.dont_ask, "Don't show again (Settings › Version Control › Git)");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                go = ui.add_enabled(upstream.is_some(), egui::Button::new("Update")).clicked() || (upstream.is_some() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if go {
            let vcs = &mut self.settings.vcs;
            vcs.update_method = st.method.setting().to_string();
            vcs.update_autostash = st.autostash;
            vcs.update_dont_ask = st.dont_ask;
            let _ = self.settings.save();
            self.run_update(st.method, st.autostash);
        } else if open && !cancel {
            self.dialog = Dialog::UpdateProject(st);
        }
    }

    /// The Git Branches popup.
    pub(super) fn branches_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let theme = self.theme.clone();
        let mut op: Option<BranchOp> = None;
        let mut cancel_prompt = false;
        egui::Window::new("Git Branches").collapsible(false).resizable(true).default_width(380.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            let Some(git) = self.project.as_ref().and_then(|p| p.git.as_ref()) else {
                ui.label("Not a Git repository");
                return;
            };
            let gp = &mut self.git_panel;
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut gp.new_branch_name).hint_text("New branch name").desired_width(220.0));
                if ui.add_enabled(!gp.new_branch_name.trim().is_empty(), egui::Button::new("Create & Checkout")).clicked() {
                    op = Some(BranchOp::Create(gp.new_branch_name.trim().to_string()));
                }
            });
            if let Some(target) = gp.blocked_checkout.clone() {
                egui::Frame::new().fill(theme.hover_bg).inner_margin(egui::Margin::same(6)).corner_radius(3).show(ui, |ui| {
                    ui.label(egui::RichText::new(format!("Your local changes would be overwritten by checking out '{target}'.")).color(theme.warning));
                    ui.horizontal(|ui| {
                        if ui.button("Smart Checkout").on_hover_text("Stash the changes, check out, and re-apply them").clicked() {
                            op = Some(BranchOp::SmartCheckout(target.clone()));
                        }
                        if ui.button("Don't Checkout").clicked() {
                            cancel_prompt = true;
                        }
                    });
                });
            }
            if let Some((start, name, checkout)) = gp.branch_from.as_mut() {
                egui::Frame::new().fill(theme.hover_bg).inner_margin(egui::Margin::same(6)).corner_radius(3).show(ui, |ui| {
                    ui.label(egui::RichText::new(format!("New branch from '{start}'")).strong());
                    ui.horizontal(|ui| {
                        let resp = ui.add(egui::TextEdit::singleline(name).hint_text("Branch name").desired_width(200.0));
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !name.trim().is_empty() {
                            op = Some(BranchOp::NewBranchFrom { start: start.clone(), name: name.trim().to_string(), checkout: *checkout });
                        }
                        ui.checkbox(checkout, "Checkout");
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Create")).clicked() {
                            op = Some(BranchOp::NewBranchFrom { start: start.clone(), name: name.trim().to_string(), checkout: *checkout });
                        }
                        if ui.button("Cancel").clicked() {
                            cancel_prompt = true;
                        }
                    });
                });
            }
            ui.separator();
            let branches = git.branches();
            let (local, remote): (Vec<_>, Vec<_>) = branches.into_iter().partition(|b| !b.is_remote);
            egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.label(egui::RichText::new("Local Branches").strong().color(theme.text_dim));
                for b in &local {
                    let text = if b.is_current { format!("● {}", b.name) } else { format!("   {}", b.name) };
                    let resp = ui
                        .horizontal(|ui| {
                            let r = ui.selectable_label(b.is_current, egui::RichText::new(text).color(theme.text));
                            if let Some(up) = &b.upstream {
                                ui.label(egui::RichText::new(format!("tracks {up}")).color(theme.text_dim).small());
                            }
                            r
                        })
                        .inner;
                    if resp.clicked() && !b.is_current {
                        op = Some(BranchOp::Checkout(b.name.clone()));
                    }
                    resp.context_menu(|ui| {
                        if !b.is_current && ui.button("Checkout").clicked() {
                            op = Some(BranchOp::Checkout(b.name.clone()));
                            ui.close();
                        }
                        if ui.button(format!("New Branch from '{}'…", b.name)).clicked() {
                            gp.branch_from = Some((b.name.clone(), String::new(), true));
                            ui.close();
                        }
                        if !b.is_current {
                            if ui.button(format!("Merge '{}' into current", b.name)).clicked() {
                                op = Some(BranchOp::Merge(b.name.clone()));
                                ui.close();
                            }
                            if ui.button(format!("Rebase current onto '{}'", b.name)).clicked() {
                                op = Some(BranchOp::Rebase(b.name.clone()));
                                ui.close();
                            }
                            if ui.button("Compare with current").clicked() {
                                op = Some(BranchOp::Compare(b.name.clone()));
                                ui.close();
                            }
                            if ui.button("Delete").clicked() {
                                op = Some(BranchOp::Delete(b.name.clone()));
                                ui.close();
                            }
                        }
                        if ui.button("Rename to the name typed above").clicked() {
                            op = Some(BranchOp::Rename { old: b.name.clone(), new: gp.new_branch_name.trim().to_string() });
                            ui.close();
                        }
                    });
                }
                let tags = git.tags().unwrap_or_default();
                if !tags.is_empty() {
                    ui.label(egui::RichText::new("Tags").strong().color(theme.text_dim));
                    for (name, target) in &tags {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("   {name}")).color(theme.text));
                            ui.label(egui::RichText::new(target).color(theme.text_dim).small());
                            if ui.small_button("×").on_hover_text("Delete tag").clicked() {
                                op = Some(BranchOp::DeleteTag(name.clone()));
                            }
                        });
                    }
                }
                if !remote.is_empty() {
                    ui.label(egui::RichText::new("Remote Branches").strong().color(theme.text_dim));
                    for b in &remote {
                        let resp = ui.selectable_label(false, egui::RichText::new(format!("   {}", b.name)).color(theme.text_dim)).on_hover_text("Click to check out as a local branch tracking it");
                        if resp.clicked() {
                            op = Some(BranchOp::CheckoutRemote(b.name.clone()));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Checkout").clicked() {
                                op = Some(BranchOp::CheckoutRemote(b.name.clone()));
                                ui.close();
                            }
                            if ui.button(format!("New Branch from '{}'…", b.name)).clicked() {
                                let short = git.split_remote_ref(&b.name).map(|(_, s)| s).unwrap_or_default();
                                gp.branch_from = Some((b.name.clone(), short, true));
                                ui.close();
                            }
                            if ui.button("Compare with current").clicked() {
                                op = Some(BranchOp::Compare(b.name.clone()));
                                ui.close();
                            }
                            if ui.button(format!("Rebase current onto '{}'", b.name)).clicked() {
                                op = Some(BranchOp::Rebase(b.name.clone()));
                                ui.close();
                            }
                            if ui.button("Pull into current using merge").clicked() {
                                op = Some(BranchOp::Pull { remote_ref: b.name.clone(), method: UpdateMethod::Merge });
                                ui.close();
                            }
                            if ui.button("Pull into current using rebase").clicked() {
                                op = Some(BranchOp::Pull { remote_ref: b.name.clone(), method: UpdateMethod::Rebase });
                                ui.close();
                            }
                        });
                    }
                }
            });
        });
        if cancel_prompt {
            self.git_panel.blocked_checkout = None;
            self.git_panel.branch_from = None;
        }
        let keep_open = match op {
            Some(op) => self.run_branch_op(op),
            None => true,
        };
        if let Some(d) = self.pending_dialog.take() {
            self.dialog = d;
        } else if open && keep_open {
            self.dialog = Dialog::Branches;
        } else {
            self.git_panel.blocked_checkout = None;
            self.git_panel.branch_from = None;
        }
    }

    /// Runs a Branches popup operation; returns whether the popup stays open
    /// (a prompt is waiting or the input needs fixing).
    fn run_branch_op(&mut self, op: BranchOp) -> bool {
        if op.changes_files() {
            self.save_all();
        }
        let Some(git) = self.project.as_ref().and_then(|p| p.git.as_ref()) else { return false };
        // Checkout, merge and rebase rewrite files: copy the changed ones to Local History first.
        if let Some(label) = op.history_label() {
            let hist_root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
            crate::git_panel::snapshot_working_tree(git, &hist_root, label, false);
        }
        let autostash = self.settings.vcs.update_autostash;
        let mut files_changed = true;
        let mut keep_open = false;
        let mut show_conflicts = false;
        let mut blocked: Option<String> = None;
        let msg = match op {
            BranchOp::Create(name) => {
                files_changed = false;
                match git.create_branch(&name, true) {
                    Ok(()) => {
                        self.git_panel.new_branch_name.clear();
                        format!("Switched to new branch '{name}'")
                    }
                    Err(e) if GitRepo::is_checkout_conflict(&e) => {
                        self.git_panel.new_branch_name.clear();
                        blocked = Some(name.clone());
                        format!("Created branch '{name}'; local changes block checking it out")
                    }
                    Err(e) => {
                        keep_open = true;
                        e.to_string()
                    }
                }
            }
            BranchOp::Checkout(name) => match git.checkout_branch(&name) {
                Ok(()) => format!("Checked out '{name}'"),
                Err(e) if GitRepo::is_checkout_conflict(&e) => {
                    blocked = Some(name.clone());
                    format!("Local changes block checking out '{name}'")
                }
                Err(e) => e.to_string(),
            },
            BranchOp::CheckoutRemote(remote_ref) => match git.checkout_remote_branch(&remote_ref) {
                Ok(m) => m,
                Err(e) if GitRepo::is_checkout_conflict(&e) => {
                    let local = git.split_remote_ref(&remote_ref).map(|(_, b)| b).unwrap_or(remote_ref.clone());
                    blocked = Some(local.clone());
                    format!("Local changes block checking out '{local}' (tracking '{remote_ref}')")
                }
                Err(e) => e.to_string(),
            },
            BranchOp::SmartCheckout(name) => {
                self.git_panel.blocked_checkout = None;
                match git.smart_checkout(&name) {
                    Ok(out) => {
                        show_conflicts = !out.conflicts.is_empty();
                        describe_checkout(&name, &out)
                    }
                    Err(e) => format!("Smart Checkout failed: {e:#}"),
                }
            }
            BranchOp::NewBranchFrom { start, name, checkout } => match git.create_branch_from(&name, &start, checkout) {
                Ok(()) => {
                    self.git_panel.branch_from = None;
                    files_changed = checkout;
                    if checkout {
                        format!("Switched to new branch '{name}' (from '{start}')")
                    } else {
                        format!("Created branch '{name}' from '{start}'")
                    }
                }
                Err(e) if GitRepo::is_checkout_conflict(&e) => {
                    self.git_panel.branch_from = None;
                    blocked = Some(name.clone());
                    format!("Created branch '{name}'; local changes block checking it out")
                }
                Err(e) => {
                    keep_open = true;
                    files_changed = false;
                    e.to_string()
                }
            },
            BranchOp::Merge(name) => match git.merge_branch(&name) {
                Ok(o) if o.up_to_date => "Already up to date".into(),
                Ok(o) if !o.conflicts.is_empty() => {
                    show_conflicts = true;
                    format!("Merge has {} conflict(s): resolve them in the Git tool window, then Continue", o.conflicts.len())
                }
                Ok(o) if o.fast_forward => format!("Fast-forwarded to '{name}'"),
                Ok(_) => format!("Merged '{name}'"),
                Err(e) => e.to_string(),
            },
            BranchOp::Rebase(name) => {
                match git.rebase_onto(&name, autostash) {
                    Ok(out) => {
                        show_conflicts = !out.conflicts.is_empty();
                        describe_sync(&format!("Rebase onto '{name}'"), &out)
                    }
                    Err(e) => format!("Rebase onto '{name}' failed: {}", short_error(&e)),
                }
            }
            BranchOp::Pull { remote_ref, method } => {
                let what = format!("Pull '{remote_ref}' ({})", method.setting());
                let busy = format!("Pulling '{remote_ref}'…");
                self.spawn_git_job(&busy, "Before pull", move |repo| match repo.pull_into_current(&remote_ref, method, autostash) {
                    Ok(out) => describe_sync(&what, &out),
                    Err(e) => format!("{what} failed: {}", short_error(&e)),
                });
                return false;
            }
            BranchOp::Compare(name) => {
                let diffs = git.compare_with_branch(&name).unwrap_or_default();
                self.pending_dialog = Some(Dialog::CompareBranch { branch: name, diffs, selected: 0 });
                return false;
            }
            BranchOp::Delete(name) => {
                files_changed = false;
                match git.delete_branch(&name, false) {
                    Ok(()) => format!("Deleted branch '{name}'"),
                    Err(e) => e.to_string(),
                }
            }
            BranchOp::Rename { old, new } => {
                files_changed = false;
                if new.is_empty() {
                    keep_open = true;
                    "Type the new name in the field above first".to_string()
                } else {
                    match git.rename_branch(&old, &new) {
                        Ok(()) => {
                            self.git_panel.new_branch_name.clear();
                            format!("Renamed '{old}' to '{new}'")
                        }
                        Err(e) => e.to_string(),
                    }
                }
            }
            BranchOp::DeleteTag(name) => {
                files_changed = false;
                keep_open = true;
                match git.delete_tag(&name) {
                    Ok(()) => format!("Deleted tag {name}"),
                    Err(e) => e.to_string(),
                }
            }
        };
        if let Some(b) = blocked {
            self.git_panel.blocked_checkout = Some(b);
            keep_open = true;
        }
        self.set_status(msg);
        if let Some(p) = &mut self.project {
            p.git_refreshed = -100.0;
        }
        self.git_panel.last_refresh = -100.0;
        if files_changed {
            self.reload_changed_files();
        }
        if show_conflicts {
            self.bottom = Some(BottomTool::Git);
            self.git_panel.tab = crate::git_panel::GitTab::LocalChanges;
        }
        keep_open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_messages() {
        let up = SyncOutcome { up_to_date: true, ..SyncOutcome::default() };
        assert_eq!(describe_sync("Update Project", &up), "Update Project: already up to date");
        let stopped = SyncOutcome { conflicts: vec![PathBuf::from("a.py")], stopped: Some("rebase".into()), ..SyncOutcome::default() };
        assert!(describe_sync("Update Project", &stopped).contains("stopped on 1 conflict(s)"));
        let ff = SyncOutcome { fast_forward: true, incoming: 3, ..SyncOutcome::default() };
        assert_eq!(describe_sync("Pull", &ff), "Pull: fast-forwarded 3 commit(s)");
        let co = CheckoutOutcome { stashed: true, conflicts: vec![PathBuf::from("a.py")], stash_kept: true };
        assert!(describe_checkout("feature", &co).contains("conflicted in 1 file(s)"));
        assert_eq!(describe_checkout("main", &CheckoutOutcome::default()), "Checked out 'main'");
    }

    #[test]
    fn branch_ops_that_rewrite_files_save_the_editors_first() {
        for op in [BranchOp::Checkout("x".into()), BranchOp::CheckoutRemote("origin/x".into()), BranchOp::SmartCheckout("x".into()), BranchOp::Merge("x".into()), BranchOp::Rebase("x".into())] {
            assert!(op.changes_files());
        }
        assert!(BranchOp::NewBranchFrom { start: "origin/x".into(), name: "x".into(), checkout: true }.changes_files());
        assert!(!BranchOp::NewBranchFrom { start: "origin/x".into(), name: "x".into(), checkout: false }.changes_files());
        assert!(!BranchOp::Create("x".into()).changes_files(), "a new branch at HEAD leaves the files alone");
        assert!(!BranchOp::Delete("x".into()).changes_files());
    }

    #[test]
    fn branch_ops_that_rewrite_files_snapshot_them_first() {
        for (op, label) in [(BranchOp::Checkout("x".into()), "Before checkout"), (BranchOp::CheckoutRemote("origin/x".into()), "Before checkout"), (BranchOp::SmartCheckout("x".into()), "Before checkout"), (BranchOp::Merge("x".into()), "Before merge"), (BranchOp::Rebase("x".into()), "Before rebase")] {
            assert_eq!(op.history_label(), Some(label));
        }
        assert_eq!(BranchOp::NewBranchFrom { start: "origin/x".into(), name: "x".into(), checkout: true }.history_label(), Some("Before checkout"));
        assert_eq!(BranchOp::NewBranchFrom { start: "origin/x".into(), name: "x".into(), checkout: false }.history_label(), None);
        for op in [BranchOp::Create("x".into()), BranchOp::Delete("x".into()), BranchOp::DeleteTag("v1".into()), BranchOp::Compare("x".into())] {
            assert_eq!(op.history_label(), None);
        }
    }

    #[test]
    fn only_a_press_inside_the_tool_window_counts() {
        let ctx = egui::Context::default();
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 300.0), egui::vec2(800.0, 300.0));
        let mut seen = Vec::new();
        for pos in [egui::pos2(100.0, 400.0), egui::pos2(100.0, 100.0)] {
            for pressed in [true, false] {
                let events = vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }];
                let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| seen.push(pressed_in(ui, area)));
                out.textures_delta.clear();
            }
        }
        assert_eq!(seen, vec![true, false, false, false], "press inside, release inside, press outside, release outside");
    }
}
