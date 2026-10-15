//! Patch operations used by the commit workspace. Checks precede mutations.
use crate::GitRepo;
use anyhow::{bail, Context};
use std::path::{Component, Path};
impl GitRepo {
    pub fn workspace_revision(&self) -> String {
        self.repo
            .head()
            .ok()
            .and_then(|head| head.target())
            .map(|id| id.to_string())
            .unwrap_or_default()
    }
    pub fn workspace_patch(&self, staged: bool) -> anyhow::Result<String> {
        let mut options = git2::DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        let tree = self
            .repo
            .head()
            .ok()
            .and_then(|head| head.peel_to_tree().ok());
        let diff = if staged {
            self.repo
                .diff_tree_to_index(tree.as_ref(), None, Some(&mut options))?
        } else {
            self.repo.diff_index_to_workdir(None, Some(&mut options))?
        };
        let mut bytes = Vec::new();
        diff.print(git2::DiffFormat::Patch, |_, _, line| {
            if matches!(line.origin(), '+' | '-' | ' ') {
                bytes.push(line.origin() as u8);
            }
            bytes.extend_from_slice(line.content());
            true
        })?;
        Ok(String::from_utf8(bytes)?)
    }
    /// Libgit2 rejects mismatched context. No path may escape this worktree.
    pub fn workspace_apply_patch(
        &self,
        text: &str,
        index: bool,
        check: bool,
    ) -> anyhow::Result<()> {
        let _operation = crate::RepositoryOperation::enter(self.root(), "Apply patch")?;
        let diff = git2::Diff::from_buffer(text.as_bytes()).context("Invalid unified patch")?;
        for delta in diff.deltas() {
            for file in [delta.old_file(), delta.new_file()] {
                if let Some(path) = file.path() {
                    if path.is_absolute()
                        || path
                            .components()
                            .any(|c| !matches!(c, Component::Normal(_)))
                    {
                        bail!("Patch path escapes repository");
                    }
                    // Do not follow an existing symlink ancestor outside the repository.
                    let mut ancestor = self.root().join(path);
                    while !ancestor.exists() {
                        if !ancestor.pop() {
                            break;
                        }
                    }
                    if ancestor.exists()
                        && !ancestor
                            .canonicalize()?
                            .starts_with(self.root().canonicalize()?)
                    {
                        bail!("Patch follows a symlink outside repository");
                    }
                }
            }
        }
        let mut options = git2::ApplyOptions::new();
        options.check(check);
        self.repo.apply(
            &diff,
            if index {
                git2::ApplyLocation::Index
            } else {
                git2::ApplyLocation::WorkDir
            },
            Some(&mut options),
        )?;
        Ok(())
    }
    pub fn workspace_stage(&self, path: &Path) -> anyhow::Result<()> {
        let _operation = crate::RepositoryOperation::enter(self.root(), "Stage change")?;
        let relative = path
            .strip_prefix(self.root())
            .context("File outside repository")?;
        let mut index = self.repo.index()?;
        if path.exists() {
            index.add_path(relative)?;
        } else {
            index.remove_path(relative)?;
        }
        index.write()?;
        Ok(())
    }
}
