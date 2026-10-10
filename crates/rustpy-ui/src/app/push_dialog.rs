//! Git › Push… (roadmap §4.1 "Push (dialog with commits preview, target
//! remote/branch editing, push tags, force push with lease with
//! protected-branch check, push to new remote branch tracking)"), "Define
//! remote" for a repository without one, and the quick push of the Git tool
//! window and Commit and Push.

use super::*;
use crate::git_jobs::GitOp;
use rustpy_vcs::{is_protected_branch, is_valid_branch_name, CommitInfo, PushRequest, PushTags};

/// Commits listed in the dialog (more are counted as "and more").
const COMMIT_LIMIT: usize = 300;

pub(super) struct PushState {
    local_branch: String,
    /// `(remote, branch)` the local branch tracks.
    upstream: Option<(String, String)>,
    /// `(name, url)` of every remote.
    remotes: Vec<(String, String)>,
    remote: String,
    remote_branch: String,
    commits: Vec<CommitInfo>,
    more: bool,
    /// The remote has the target branch (per the last fetch).
    exists: bool,
    /// Target the commit list was computed for.
    computed: Option<(String, String)>,
    force: bool,
    tags: PushTags,
    define_name: String,
    define_url: String,
    error: Option<String>,
}

impl PushState {
    fn new(repo: &GitRepo) -> Result<PushState, String> {
        let t = repo.push_target().ok_or("Nothing to push: check out a branch that has commits")?;
        let remotes = repo.remotes_with_urls().unwrap_or_default();
        let upstream = t.has_upstream.then(|| (t.remote.clone().unwrap_or_default(), t.remote_branch.clone()));
        let mut st = PushState { local_branch: t.local_branch, upstream, remotes, remote: t.remote.unwrap_or_default(), remote_branch: t.remote_branch, commits: Vec::new(), more: false, exists: false, computed: None, force: false, tags: PushTags::None, define_name: "origin".into(), define_url: String::new(), error: None };
        st.refresh(repo);
        Ok(st)
    }

    /// Recomputes the outgoing commits after the target changed.
    fn refresh(&mut self, repo: &GitRepo) {
        let key = (self.remote.clone(), self.remote_branch.trim().to_string());
        if self.computed.as_ref() == Some(&key) {
            return;
        }
        self.computed = Some(key);
        if self.remote.is_empty() || !is_valid_branch_name(self.remote_branch.trim()) {
            self.commits.clear();
            self.more = false;
            self.exists = false;
            return;
        }
        let branch = self.remote_branch.trim();
        self.exists = repo.remote_branch_exists(&self.remote, branch);
        match repo.outgoing_commits(&self.local_branch, &self.remote, branch, COMMIT_LIMIT) {
            Ok((c, more)) => {
                self.commits = c;
                self.more = more;
            }
            Err(e) => {
                self.commits.clear();
                self.error = Some(e.to_string());
            }
        }
    }

    fn target_is_upstream(&self) -> bool {
        self.upstream.as_ref().is_some_and(|(r, b)| *r == self.remote && b == self.remote_branch.trim())
    }

    fn request(&self) -> PushRequest {
        PushRequest { local_branch: self.local_branch.clone(), remote: self.remote.clone(), remote_branch: self.remote_branch.trim().to_string(), set_upstream: self.upstream.is_none(), force_with_lease: self.force && !is_protected_branch(self.remote_branch.trim()), tags: self.tags }
    }

    /// Why Push is disabled, if it is.
    fn blocker(&self) -> Option<&'static str> {
        if self.remote.is_empty() {
            return Some("Define a remote first");
        }
        if !is_valid_branch_name(self.remote_branch.trim()) {
            return Some("Enter a valid branch name");
        }
        if self.exists && self.commits.is_empty() && self.tags == PushTags::None {
            return Some("Nothing to push");
        }
        None
    }
}

impl IdeApp {
    fn git_repo(&self) -> Option<&GitRepo> {
        self.project.as_ref().and_then(|p| p.git.as_ref())
    }

    /// Git › Push… (Ctrl+Shift+K).
    pub(super) fn open_push_dialog(&mut self) {
        let Some(g) = self.git_repo() else {
            self.set_status("Not a Git repository");
            return;
        };
        match PushState::new(g) {
            Ok(st) => self.dialog = Dialog::Push(Box::new(st)),
            Err(e) => self.set_status(e),
        }
    }

    /// Push from the Git tool window and Commit and Push: straight to the
    /// default target, or through the Push dialog when Settings › Version
    /// Control › "Confirm before push" is on or no remote is defined.
    pub(super) fn quick_push(&mut self) {
        let Some(g) = self.git_repo() else {
            self.set_status("Not a Git repository");
            return;
        };
        let direct = g.push_target().and_then(|t| PushRequest::from_target(&t)).filter(|_| !self.settings.vcs.confirm_before_push);
        match direct {
            Some(req) => {
                let commits = g.outgoing_commits(&req.local_branch, &req.remote, &req.remote_branch, COMMIT_LIMIT).ok().filter(|(_, more)| !more).map(|(c, _)| c.len());
                self.start_push(req, commits);
            }
            None => self.open_push_dialog(),
        }
    }

    /// Runs a push in the background (the result goes to the status bar and
    /// the Git console).
    pub(super) fn start_push(&mut self, request: PushRequest, commits: Option<usize>) {
        let Some(root) = self.git_repo().map(|g| g.root().to_path_buf()) else { return };
        let args = request.args();
        let status = format!("Pushing {} to {}…", request.local_branch, request.target_label());
        match self.git_panel.jobs.start(GitOp::Push { request, commits }, &root, args) {
            Ok(()) => self.set_status(status),
            Err(e) => self.set_status(format!("Cannot push: {e}")),
        }
    }

    pub(super) fn push_dialog(&mut self, ctx: &egui::Context, mut st: Box<PushState>) {
        let theme = self.theme.clone();
        let Some(repo) = self.project.as_ref().and_then(|p| p.git.as_ref()) else { return };
        st.refresh(repo);
        let title = format!("Push Commits to {}", repo.root().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let (mut open, mut push, mut cancel, mut define) = (true, false, false, false);
        egui::Window::new(title).id(egui::Id::new("git_push_dialog")).collapsible(false).resizable(true).default_width(680.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            // Target: local → remote : branch.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&st.local_branch).strong());
                // The UI font has no arrow glyph; the editor font does.
                ui.label(egui::RichText::new("→").monospace());
                if st.remotes.is_empty() {
                    ui.label(egui::RichText::new("no remote").color(theme.warning));
                } else {
                    egui::ComboBox::from_id_salt("push_remote").selected_text(&st.remote).show_ui(ui, |ui| {
                        for (name, url) in st.remotes.clone() {
                            ui.selectable_value(&mut st.remote, name.clone(), &name).on_hover_text(url);
                        }
                    });
                }
                ui.label(":");
                ui.add(egui::TextEdit::singleline(&mut st.remote_branch).desired_width(220.0)).on_hover_text("Branch on the remote; a new name creates it");
                if !st.remote.is_empty() && !st.exists && is_valid_branch_name(st.remote_branch.trim()) {
                    ui.label(egui::RichText::new(" New ").background_color(theme.accent).color(egui::Color32::WHITE).small()).on_hover_text("The remote has no branch with this name (as of the last fetch): the push creates it");
                }
            });
            if st.upstream.is_none() && !st.remote.is_empty() {
                ui.label(egui::RichText::new(format!("{} will track {}/{} after the push.", st.local_branch, st.remote, st.remote_branch.trim())).color(theme.text_dim).small());
            } else if st.upstream.is_some() && !st.target_is_upstream() {
                let (r, b) = st.upstream.clone().unwrap_or_default();
                ui.label(egui::RichText::new(format!("{} tracks {r}/{b}; pushing elsewhere does not change that.", st.local_branch)).color(theme.text_dim).small());
            }
            // No remote: define one here.
            if st.remotes.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("This repository has no remote. Define one to push to:").color(theme.text));
                egui::Grid::new("push_define_remote").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Name:");
                    ui.add(egui::TextEdit::singleline(&mut st.define_name).desired_width(160.0));
                    ui.end_row();
                    ui.label("URL:");
                    let r = ui.add(egui::TextEdit::singleline(&mut st.define_url).desired_width(440.0).hint_text("git@github.com:user/repo.git or https://github.com/user/repo.git"));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        define = true;
                    }
                    ui.end_row();
                });
                if ui.button("Define Remote").clicked() {
                    define = true;
                }
            }
            ui.separator();
            // Outgoing commits.
            let heading = match (st.commits.len(), st.more) {
                (0, _) if st.remote.is_empty() => "Commits".to_string(),
                (0, _) => "Nothing to push: the remote branch has every commit".to_string(),
                (n, true) => format!("Commits to push ({n}+)"),
                (n, false) => format!("Commits to push ({n})"),
            };
            ui.label(egui::RichText::new(heading).strong());
            egui::ScrollArea::vertical().id_salt("push_commits").max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                for c in &st.commits {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&c.short_id).monospace().color(theme.text_dim));
                        ui.label(egui::RichText::new(&c.summary).color(theme.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(c.date_string()).color(theme.text_dim).small());
                            ui.label(egui::RichText::new(&c.author).color(theme.text_dim).small());
                        });
                    });
                }
                if st.more {
                    ui.label(egui::RichText::new(format!("… and more (only the newest {COMMIT_LIMIT} are listed)")).color(theme.text_dim).small());
                }
            });
            ui.separator();
            // Options.
            ui.horizontal(|ui| {
                ui.label("Push tags:");
                egui::ComboBox::from_id_salt("push_tags").selected_text(st.tags.label()).show_ui(ui, |ui| {
                    for t in [PushTags::None, PushTags::CurrentBranch, PushTags::All] {
                        ui.selectable_value(&mut st.tags, t, t.label());
                    }
                });
            });
            let protected = is_protected_branch(st.remote_branch.trim());
            ui.add_enabled_ui(!protected, |ui| {
                ui.checkbox(&mut st.force, "Force push with lease").on_hover_text("git push --force-with-lease: overwrites the remote branch, unless it moved since the last fetch").on_disabled_hover_text("Force push to a protected branch (main, master) is not allowed");
            });
            if protected {
                st.force = false;
            } else if st.force {
                ui.label(egui::RichText::new("The remote branch is overwritten with your commits.").color(theme.warning).small());
            }
            if let Some(e) = &st.error {
                ui.label(egui::RichText::new(e).color(theme.error));
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let blocker = st.blocker();
                    let label = if st.force { "Force Push" } else { "Push" };
                    let r = ui.add_enabled(blocker.is_none(), egui::Button::new(label));
                    if r.clicked() {
                        push = true;
                    }
                    if let Some(b) = blocker {
                        r.on_disabled_hover_text(b);
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if define {
            let (name, url) = (st.define_name.trim().to_string(), st.define_url.trim().to_string());
            match repo.add_remote_checked(&name, &url) {
                Ok(()) => {
                    st.remotes = repo.remotes_with_urls().unwrap_or_default();
                    st.remote = name.clone();
                    st.computed = None;
                    st.error = None;
                    self.set_status(format!("Remote '{name}' added: {url}"));
                }
                Err(e) => st.error = Some(e.to_string()),
            }
        }
        if push {
            let commits = (!st.more).then_some(st.commits.len());
            let req = st.request();
            self.start_push(req, commits);
            self.focus_editor = true;
        } else if open && !cancel {
            self.dialog = Dialog::Push(st);
        } else {
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").args(args).current_dir(dir).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@e").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@e").output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn the_dialog_targets_the_upstream_or_a_new_branch() {
        if std::process::Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = crate::git_jobs::TestDir::new("push-dialog");
        let (bare, work) = (dir.path().join("o.git"), dir.path().join("w"));
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        git(&bare, &["init", "--bare", "-q", "-b", "main"]);
        git(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a"), "1").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "one"]);
        // No remote: Push is blocked until one is defined.
        let repo = GitRepo::discover(&work).unwrap();
        let st = PushState::new(&repo).unwrap();
        assert!(st.remotes.is_empty());
        assert_eq!(st.blocker(), Some("Define a remote first"));
        repo.add_remote_checked("origin", bare.to_str().unwrap()).unwrap();
        let mut st = PushState::new(&repo).unwrap();
        assert_eq!((st.remote.as_str(), st.remote_branch.as_str(), st.exists), ("origin", "main", false));
        assert_eq!(st.commits.len(), 1);
        assert_eq!(st.blocker(), None);
        let req = st.request();
        assert!(req.set_upstream && !req.force_with_lease);
        // Force is never requested for a protected branch.
        st.force = true;
        assert!(!st.request().force_with_lease);
        st.remote_branch = "topic".into();
        st.refresh(&repo);
        assert!(st.request().force_with_lease);
        st.remote_branch = "bad..name".into();
        st.refresh(&repo);
        assert_eq!(st.blocker(), Some("Enter a valid branch name"));
        // After pushing with an upstream: nothing left to push.
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        let st = PushState::new(&repo).unwrap();
        assert!(st.exists && st.commits.is_empty() && st.target_is_upstream());
        assert_eq!(st.blocker(), Some("Nothing to push"));
        assert!(!st.request().set_upstream);
    }
}
