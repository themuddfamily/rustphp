//! Push and remotes (roadmap §4.1 "Push (dialog with commits preview …,
//! target remote/branch editing, push tags, force push with lease with
//! protected-branch check, push to new remote branch tracking)", "Manage
//! Remotes").

use anyhow::{anyhow, bail};
use git2::BranchType;

use crate::{CommitInfo, GitRepo};

/// Where Push sends the current branch by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub local_branch: String,
    /// The upstream's remote, else `origin`, else the first remote; `None`
    /// when the repository has no remote.
    pub remote: Option<String>,
    /// The branch on the remote: the upstream's, else the local name.
    pub remote_branch: String,
    /// The local branch tracks a remote branch.
    pub has_upstream: bool,
}

/// "Push tags" in the Push dialog.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum PushTags {
    #[default]
    None,
    /// Annotated tags on the pushed commits (`--follow-tags`).
    CurrentBranch,
    /// Every local tag (`--tags`).
    All,
}

impl PushTags {
    pub fn label(self) -> &'static str {
        match self {
            PushTags::None => "None",
            PushTags::CurrentBranch => "Current Branch",
            PushTags::All => "All",
        }
    }
}

/// One push, as chosen in the Push dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushRequest {
    pub local_branch: String,
    pub remote: String,
    pub remote_branch: String,
    /// Make the pushed branch the upstream of the local one (`-u`).
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub tags: PushTags,
}

impl PushRequest {
    /// The default push of `target` (`None` without a remote).
    pub fn from_target(target: &PushTarget) -> Option<PushRequest> {
        Some(PushRequest { local_branch: target.local_branch.clone(), remote: target.remote.clone()?, remote_branch: target.remote_branch.clone(), set_upstream: !target.has_upstream, force_with_lease: false, tags: PushTags::None })
    }

    /// `git push` arguments. The refspec names both branches, so the push
    /// works without an upstream and whatever `push.default` says.
    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["push".to_string(), "--porcelain".into(), "--progress".into()];
        if self.set_upstream {
            a.push("--set-upstream".into());
        }
        if self.force_with_lease {
            a.push("--force-with-lease".into());
        }
        match self.tags {
            PushTags::None => {}
            PushTags::CurrentBranch => a.push("--follow-tags".into()),
            PushTags::All => a.push("--tags".into()),
        }
        a.push(self.remote.clone());
        a.push(format!("refs/heads/{}:refs/heads/{}", self.local_branch, self.remote_branch));
        a
    }

    /// `origin/main`, for messages.
    pub fn target_label(&self) -> String {
        format!("{}/{}", self.remote, self.remote_branch)
    }
}

/// Branches force pushes are refused for ("Protected branches" default).
pub fn is_protected_branch(name: &str) -> bool {
    matches!(name, "main" | "master")
}

/// Whether `name` can name a remote (`origin`, `upstream`, `my-fork`).
pub fn is_valid_remote_name(name: &str) -> bool {
    !name.trim().is_empty() && name == name.trim() && git2::Remote::is_valid_name(name)
}

/// Whether `name` can name a branch on the remote.
pub fn is_valid_branch_name(name: &str) -> bool {
    !name.is_empty() && git2::Reference::is_valid_name(&format!("refs/heads/{name}"))
}

/// A ref line of `git push --porcelain`: `<flag>\t<from>:<to>\t<summary>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushedRef {
    /// ` ` fast-forward, `+` forced, `-` deleted, `*` new, `!` rejected, `=` up to date.
    pub flag: char,
    pub from: String,
    pub to: String,
    pub summary: String,
}

impl PushedRef {
    pub fn rejected(&self) -> bool {
        self.flag == '!'
    }
}

/// The ref lines of `git push --porcelain` output.
pub fn parse_push_porcelain(output: &str) -> Vec<PushedRef> {
    let mut out = Vec::new();
    for line in output.lines() {
        let mut chars = line.chars();
        let (Some(flag), Some('\t')) = (chars.next(), chars.next()) else { continue };
        if !" +-*!=".contains(flag) {
            continue;
        }
        let rest = &line[2..];
        let (refs, summary) = rest.split_once('\t').unwrap_or((rest, ""));
        let (from, to) = refs.split_once(':').unwrap_or(("", refs));
        out.push(PushedRef { flag, from: from.to_string(), to: to.to_string(), summary: summary.trim().to_string() });
    }
    out
}

/// One-line result of a push for the status bar.
pub fn push_result_message(req: &PushRequest, success: bool, output: &str, commits: Option<usize>) -> String {
    let refs = parse_push_porcelain(output);
    let target = req.target_label();
    let mine = refs.iter().find(|r| r.to == format!("refs/heads/{}", req.remote_branch));
    if let Some(r) = mine.filter(|r| r.rejected()) {
        let hint = if r.summary.contains("fetch first") || r.summary.contains("non-fast-forward") {
            ": the remote has commits you do not have. Update the project, then push again"
        } else if r.summary.contains("stale info") {
            ": the remote branch changed since the last fetch"
        } else {
            ""
        };
        return format!("Push to {target} rejected ({}){hint}", rejection_reason(&r.summary));
    }
    if !success {
        // `fatal:` explains more than the closing "error: failed to push some refs".
        let last = |prefix: &str| output.lines().rev().map(str::trim).find(|l| l.starts_with(prefix));
        let line = last("fatal:").or_else(|| last("ERROR:")).or_else(|| last("error:")).or_else(|| output.lines().rev().map(str::trim).find(|l| !l.is_empty() && *l != "Done")).unwrap_or("git push failed");
        return format!("Push to {target} failed: {}", crate::job::describe_failure(line));
    }
    match mine.map(|r| r.flag) {
        Some('=') => format!("Everything up to date on {target}"),
        Some('*') => format!("Pushed {} to new branch {target}{}", commit_count(commits), if req.set_upstream { " (now tracked)" } else { "" }),
        Some('+') => format!("Force-pushed {} to {target}", commit_count(commits)),
        _ => format!("Pushed {} to {target}", commit_count(commits)),
    }
}

/// `fetch first` from `[rejected] (fetch first)`.
fn rejection_reason(summary: &str) -> String {
    match (summary.find('('), summary.rfind(')')) {
        (Some(a), Some(b)) if b > a => summary[a + 1..b].to_string(),
        _ => summary.trim_matches(['[', ']']).to_string(),
    }
}

fn commit_count(n: Option<usize>) -> String {
    match n {
        Some(1) => "1 commit".into(),
        Some(n) => format!("{n} commits"),
        None => "commits".into(),
    }
}

impl GitRepo {
    /// The current branch's default push target; `None` for a detached HEAD
    /// or a branch without commits.
    pub fn push_target(&self) -> Option<PushTarget> {
        let head = self.repo.head().ok()?;
        if !head.is_branch() {
            return None;
        }
        let local_branch = head.shorthand().ok()?.to_string();
        let refname = format!("refs/heads/{local_branch}");
        let upstream_remote = self.repo.branch_upstream_remote(&refname).ok().and_then(|b| b.as_str().ok().map(str::to_owned));
        let upstream_merge = self.repo.branch_upstream_merge(&refname).ok().and_then(|b| b.as_str().ok().map(str::to_owned));
        let remotes = self.remotes();
        if let (Some(remote), Some(merge)) = (upstream_remote.filter(|r| remotes.contains(r)), upstream_merge) {
            let remote_branch = merge.strip_prefix("refs/heads/").unwrap_or(&merge).to_string();
            return Some(PushTarget { local_branch, remote: Some(remote), remote_branch, has_upstream: true });
        }
        let remote = if remotes.iter().any(|r| r == "origin") { Some("origin".to_string()) } else { remotes.first().cloned() };
        Some(PushTarget { remote_branch: local_branch.clone(), local_branch, remote, has_upstream: false })
    }

    /// Whether `remote` has `branch` (as far as the last fetch knows).
    pub fn remote_branch_exists(&self, remote: &str, branch: &str) -> bool {
        self.repo.find_branch(&format!("{remote}/{branch}"), BranchType::Remote).is_ok()
    }

    /// Commits a push of `local_branch` to `remote`/`remote_branch` sends:
    /// those not on the remote-tracking branch, or, for a new branch, not on
    /// any branch of that remote. Newest first, at most `limit`; the flag
    /// says whether more were left out.
    pub fn outgoing_commits(&self, local_branch: &str, remote: &str, remote_branch: &str, limit: usize) -> anyhow::Result<(Vec<CommitInfo>, bool)> {
        let tip = self.repo.find_branch(local_branch, BranchType::Local).map_err(|_| anyhow!("no local branch '{local_branch}'"))?.get().peel_to_commit()?.id();
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        walk.push(tip)?;
        match self.repo.find_branch(&format!("{remote}/{remote_branch}"), BranchType::Remote).ok().and_then(|b| b.get().target()) {
            Some(oid) => walk.hide(oid)?,
            None => {
                let prefix = format!("refs/remotes/{remote}/");
                for r in self.repo.references()?.flatten() {
                    if r.name().ok().is_some_and(|n| n.starts_with(&prefix)) {
                        if let Some(oid) = r.resolve().ok().and_then(|r| r.target()) {
                            walk.hide(oid)?;
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        let mut more = false;
        for oid in walk {
            let oid = oid?;
            if out.len() == limit {
                more = true;
                break;
            }
            let c = self.repo.find_commit(oid)?;
            let id = oid.to_string();
            out.push(CommitInfo {
                short_id: id[..7.min(id.len())].to_string(),
                id,
                summary: c.summary().ok().flatten().unwrap_or("").to_string(),
                message: c.message().unwrap_or("").to_string(),
                author: c.author().name().unwrap_or("").to_string(),
                email: c.author().email().unwrap_or("").to_string(),
                time: c.time().seconds(),
                parents: c.parent_ids().map(|p| p.to_string()).collect(),
                refs: Vec::new(),
            });
        }
        Ok((out, more))
    }

    /// Changes the URL of a remote (fetch and push).
    pub fn set_remote_url(&self, name: &str, url: &str) -> anyhow::Result<()> {
        let url = url.trim();
        if url.is_empty() {
            bail!("the URL is empty");
        }
        self.repo.find_remote(name).map_err(|_| anyhow!("no remote '{name}'"))?;
        self.repo.remote_set_url(name, url)?;
        if self.repo.find_remote(name)?.pushurl().ok().flatten().is_some() {
            self.repo.remote_set_pushurl(name, Some(url))?;
        }
        Ok(())
    }

    /// Renames a remote (its remote-tracking branches and the upstream
    /// settings of local branches follow).
    pub fn rename_remote(&self, old: &str, new: &str) -> anyhow::Result<()> {
        if old == new {
            return Ok(());
        }
        if !is_valid_remote_name(new) {
            bail!("'{new}' is not a valid remote name");
        }
        if self.remotes().iter().any(|r| r == new) {
            bail!("a remote named '{new}' already exists");
        }
        let problems = self.repo.remote_rename(old, new)?;
        for p in problems.iter() {
            log::warn!("rename remote {old} -> {new}: could not update the refspec {p:?}");
        }
        Ok(())
    }

    /// Adds a remote after checking the name and URL.
    pub fn add_remote_checked(&self, name: &str, url: &str) -> anyhow::Result<()> {
        let (name, url) = (name.trim(), url.trim());
        if !is_valid_remote_name(name) {
            bail!("'{name}' is not a valid remote name");
        }
        if url.is_empty() {
            bail!("the URL is empty");
        }
        if url.chars().any(char::is_whitespace) {
            bail!("the URL contains spaces");
        }
        if self.remotes().iter().any(|r| r == name) {
            bail!("a remote named '{name}' already exists");
        }
        self.add_remote(name, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(args).current_dir(dir).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@e").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@e").env("GIT_TERMINAL_PROMPT", "0").output().expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn has_git() -> bool {
        std::process::Command::new("git").arg("--version").output().is_ok()
    }

    /// A work tree with one commit on `main` and an empty bare `origin`.
    fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (bare, work) = (dir.path().join("origin.git"), dir.path().join("work"));
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        git(&bare, &["init", "--bare", "-q", "-b", "main"]);
        git(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "1").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "first"]);
        (dir, bare, work)
    }

    fn commit(work: &Path, file: &str, msg: &str) {
        std::fs::write(work.join(file), msg).unwrap();
        git(work, &["add", "."]);
        git(work, &["commit", "-q", "-m", msg]);
    }

    fn run(work: &Path, req: &PushRequest) -> (bool, String) {
        let mut job = crate::GitJob::spawn(work, &req.args(), &crate::GitEnv::default()).unwrap();
        assert!(job.wait(std::time::Duration::from_secs(60)));
        (job.succeeded(), job.output())
    }

    #[test]
    fn first_push_to_a_new_remote_sets_the_upstream_and_clears_outgoing() {
        if !has_git() {
            return;
        }
        let (_dir, bare, work) = setup();
        let repo = GitRepo::discover(&work).unwrap();
        // No remote yet: nowhere to push.
        let t = repo.push_target().unwrap();
        assert_eq!(t.remote, None);
        assert!(PushRequest::from_target(&t).is_none());
        repo.add_remote_checked("origin", bare.to_str().unwrap()).unwrap();
        let t = repo.push_target().unwrap();
        assert_eq!(t, PushTarget { local_branch: "main".into(), remote: Some("origin".into()), remote_branch: "main".into(), has_upstream: false });
        commit(&work, "b.txt", "second");
        let (out, more) = repo.outgoing_commits("main", "origin", "main", 100).unwrap();
        assert_eq!(out.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(), vec!["second", "first"]);
        assert!(!more);
        let (out, more) = repo.outgoing_commits("main", "origin", "main", 1).unwrap();
        assert_eq!((out.len(), more), (1, true));
        assert!(!repo.remote_branch_exists("origin", "main"));
        let req = PushRequest::from_target(&t).unwrap();
        assert!(req.set_upstream);
        assert_eq!(req.args(), vec!["push", "--porcelain", "--progress", "--set-upstream", "origin", "refs/heads/main:refs/heads/main"]);
        let (ok, output) = run(&work, &req);
        assert!(ok, "{output}");
        assert_eq!(push_result_message(&req, ok, &output, Some(2)), "Pushed 2 commits to new branch origin/main (now tracked)");
        let repo = GitRepo::discover(&work).unwrap();
        assert_eq!(repo.upstream_of_current().as_deref(), Some("origin/main"));
        let t = repo.push_target().unwrap();
        assert!(t.has_upstream);
        assert!(repo.remote_branch_exists("origin", "main"));
        assert!(repo.outgoing_commits("main", "origin", "main", 100).unwrap().0.is_empty());
        // Pushing again changes nothing.
        let req = PushRequest::from_target(&t).unwrap();
        assert!(!req.set_upstream);
        let (ok, output) = run(&work, &req);
        assert!(ok);
        assert_eq!(push_result_message(&req, ok, &output, Some(0)), "Everything up to date on origin/main");
    }

    #[test]
    fn feature_branches_push_under_another_name_and_rejections_are_reported() {
        if !has_git() {
            return;
        }
        let (dir, bare, work) = setup();
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        let repo = GitRepo::discover(&work).unwrap();
        repo.create_branch("feature", true).unwrap();
        commit(&work, "f.txt", "feature work");
        let repo = GitRepo::discover(&work).unwrap();
        let t = repo.push_target().unwrap();
        assert_eq!((t.local_branch.as_str(), t.has_upstream), ("feature", false));
        // A new branch: only the commit that no remote branch has is outgoing.
        let (out, _) = repo.outgoing_commits("feature", "origin", "feature", 100).unwrap();
        assert_eq!(out.len(), 1);
        let mut req = PushRequest::from_target(&t).unwrap();
        req.remote_branch = "review/feature".into();
        let (ok, output) = run(&work, &req);
        assert!(ok, "{output}");
        assert!(git(&bare, &["branch", "--list"]).contains("review/feature"));
        assert_eq!(GitRepo::discover(&work).unwrap().upstream_of_current().as_deref(), Some("origin/review/feature"));
        // Someone else pushes to main; our main diverges: rejected.
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
        commit(&other, "o.txt", "theirs");
        git(&other, &["push", "-q", "origin", "main"]);
        git(&work, &["checkout", "-q", "main"]);
        commit(&work, "m.txt", "ours");
        let repo = GitRepo::discover(&work).unwrap();
        let req = PushRequest::from_target(&repo.push_target().unwrap()).unwrap();
        let (ok, output) = run(&work, &req);
        assert!(!ok);
        let msg = push_result_message(&req, ok, &output, Some(1));
        assert!(msg.starts_with("Push to origin/main rejected (fetch first): "), "{msg}\n{output}");
        // --force-with-lease against a stale tracking ref is refused too.
        let mut forced = req.clone();
        forced.force_with_lease = true;
        let (ok, output) = run(&work, &forced);
        assert!(!ok, "{output}");
        assert_eq!(push_result_message(&forced, ok, &output, None), "Push to origin/main rejected (stale info): the remote branch changed since the last fetch");
    }

    #[test]
    fn porcelain_lines_are_parsed() {
        let out = "To /tmp/origin.git\n*\trefs/heads/main:refs/heads/main\t[new branch]\n!\trefs/heads/x:refs/heads/x\t[rejected] (fetch first)\nDone\n";
        let refs = parse_push_porcelain(out);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0], PushedRef { flag: '*', from: "refs/heads/main".into(), to: "refs/heads/main".into(), summary: "[new branch]".into() });
        assert!(refs[1].rejected());
        assert_eq!(refs[1].summary, "[rejected] (fetch first)");
    }

    #[test]
    fn remote_names_and_urls_are_managed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = GitRepo::init(dir.path()).unwrap();
        assert!(repo.add_remote_checked("bad name", "x").is_err());
        assert!(repo.add_remote_checked("origin", "  ").is_err());
        assert!(repo.add_remote_checked("origin", "git@github.com:me/repo.git").is_ok());
        assert!(repo.add_remote_checked("origin", "x").unwrap_err().to_string().contains("already exists"));
        repo.set_remote_url("origin", "https://github.com/me/repo.git").unwrap();
        assert_eq!(repo.remotes_with_urls().unwrap(), vec![("origin".to_string(), "https://github.com/me/repo.git".to_string())]);
        assert!(repo.set_remote_url("nope", "x").is_err());
        repo.rename_remote("origin", "upstream").unwrap();
        assert_eq!(repo.remotes(), vec!["upstream".to_string()]);
        assert!(repo.rename_remote("upstream", "a b").is_err());
        assert!(is_valid_branch_name("feature/x") && !is_valid_branch_name("a..b") && !is_valid_branch_name(""));
        assert!(is_protected_branch("main") && is_protected_branch("master") && !is_protected_branch("dev"));
    }
}
