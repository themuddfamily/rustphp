//! Git policy shared by CLI jobs and local commit operations.
use crate::{GitEnv, GitRepo};
use rustpy_settings::VcsPreferences;
use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, RwLock},
};
static POLICY: LazyLock<RwLock<VcsPreferences>> =
    LazyLock::new(|| RwLock::new(VcsPreferences::default()));
static GITHUB_AUTH: RwLock<String> = RwLock::new(String::new());
pub fn github_authorization(header: String) {
    if let Ok(mut value) = GITHUB_AUTH.write() {
        *value = header;
    }
}
pub fn configure(value: &VcsPreferences) {
    if let Ok(mut policy) = POLICY.write() {
        *policy = value.clone();
    }
}
pub fn current() -> VcsPreferences {
    POLICY.read().map(|p| p.clone()).unwrap_or_default()
}
pub fn apply(command: &mut std::process::Command) {
    if let Ok(header) = GITHUB_AUTH.read() {
        if !header.is_empty() {
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader")
                .env("GIT_CONFIG_VALUE_0", header.as_str());
        }
    }
    let policy = current();
    if matches!(policy.autocrlf.as_str(), "true" | "false" | "input") {
        command.args(["-c", &format!("core.autocrlf={}", policy.autocrlf)]);
    }
    if !policy.credential_helper {
        command.args(["-c", "credential.helper="]);
    }
    if policy.sign_commits {
        command.args([
            "-c",
            "commit.gpgsign=true",
            "-c",
            &format!("gpg.format={}", policy.signing_format),
        ]);
        if !policy.signing_key.is_empty() {
            command.args(["-c", &format!("user.signingkey={}", policy.signing_key)]);
        }
    }
    if !policy.ssh_executable.is_empty() || !policy.ssh_key.is_empty() {
        // Shell-quote each path: GIT_SSH_COMMAND is interpreted by Git's shell.
        fn quote(s: &str) -> String {
            format!("'{}'", s.replace('\'', "'\\''"))
        }
        let executable = if policy.ssh_executable.is_empty() {
            "ssh"
        } else {
            &policy.ssh_executable
        };
        let mut ssh = quote(executable);
        if !policy.ssh_key.is_empty() {
            ssh.push_str(&format!(
                " -i {} -o IdentitiesOnly=yes",
                quote(&policy.ssh_key)
            ));
        }
        command.env("GIT_SSH_COMMAND", ssh);
    }
}
pub fn protected(branch: &str, patterns: &str) -> bool {
    patterns
        .split([',', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|p| wildcard(p, branch))
}
fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut i, mut j, mut star, mut back) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == b'?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == b'*' {
            star = Some(i);
            i += 1;
            back = j;
        } else if let Some(s) = star {
            back += 1;
            j = back;
            i = s + 1;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == b'*' {
        i += 1;
    }
    i == p.len()
}
impl GitRepo {
    pub fn ignored_files(&self) -> anyhow::Result<Vec<PathBuf>> {
        let mut options = git2::StatusOptions::new();
        options
            .include_ignored(true)
            .recurse_ignored_dirs(false)
            .include_untracked(false);
        Ok(self
            .repo
            .statuses(Some(&mut options))?
            .iter()
            .filter(|e| e.status().is_ignored())
            .filter_map(|e| e.path().ok().map(|p| self.root.join(p)))
            .collect())
    }
    pub fn ignore_sources(&self) -> Vec<PathBuf> {
        let mut paths = vec![
            self.root.join(".gitignore"),
            self.repo.path().join("info/exclude"),
            self.root.join(".ignore"),
        ];
        if let Ok(path) = self
            .repo
            .config()
            .and_then(|c| c.get_path("core.excludesfile"))
        {
            paths.push(path);
        }
        paths
    }
    pub fn stage(&self, path: &Path) -> anyhow::Result<()> {
        let _operation = crate::RepositoryOperation::enter(&self.root, "Git stage")?;
        let rel = path.strip_prefix(&self.root)?;
        Self::run_git_in(
            &self.root,
            &[
                "add".into(),
                "-A".into(),
                "--".into(),
                rel.to_string_lossy().into_owned(),
            ],
        )?;
        Ok(())
    }
    pub fn commit_with_policy(
        &self,
        paths: &[PathBuf],
        message: &str,
        amend: bool,
        env: &GitEnv,
    ) -> anyhow::Result<String> {
        let policy = current();
        let staging_area = policy.staging_area
            || env
                .vars
                .iter()
                .any(|(key, value)| key == "RUSTPY_COMMIT_INDEX" && value == "1");
        if policy.warn_detached && self.repo.head_detached().unwrap_or(false) {
            anyhow::bail!("Detached HEAD: create or check out a branch, or disable the detached HEAD warning in Git settings");
        }
        if staging_area && policy.warn_crlf {
            let index = self.repo.index()?;
            let head = self.repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            for entry in index.iter() {
                let name = String::from_utf8_lossy(&entry.path);
                if head
                    .as_ref()
                    .and_then(|tree| tree.get_path(Path::new(name.as_ref())).ok())
                    .is_some_and(|old| old.id() == entry.id)
                {
                    continue;
                }
                if let Ok(blob) = self.repo.find_blob(entry.id) {
                    let bytes = blob.content();
                    if !bytes.contains(&0) && bytes.windows(2).any(|pair| pair == b"\r\n") {
                        anyhow::bail!("The staged version of {} contains CRLF. Restage with core.autocrlf=input/true, or disable the CRLF warning before committing the index",String::from_utf8_lossy(&entry.path));
                    }
                }
            }
        }
        if !staging_area && policy.warn_crlf {
            for path in paths {
                let Ok(bytes) = std::fs::read(path) else {
                    continue;
                };
                if bytes.contains(&0) || !bytes.windows(2).any(|s| s == b"\r\n") {
                    continue;
                }
                if policy.fix_crlf {
                    let normalized: Vec<u8> = bytes
                        .iter()
                        .enumerate()
                        .filter_map(|(i, b)| {
                            (*b != b'\r' || bytes.get(i + 1) != Some(&b'\n')).then_some(*b)
                        })
                        .collect();
                    std::fs::write(path, normalized)?;
                } else {
                    anyhow::bail!("{} contains CRLF line separators; enable Fix CRLF or disable the warning in Git settings", path.display());
                }
            }
        }
        // The CLI runs hooks, configured GPG/SSH signing, autocrlf filters and commit-msg validation.
        let _operation = crate::RepositoryOperation::enter(&self.root, "Git commit")?;
        let mut args = vec!["commit".into(), "-m".into(), message.into()];
        // Hooks must not try to launch an editor without a terminal.
        if amend {
            args.push("--amend".into());
        }
        if policy.sign_off {
            args.push("--signoff".into());
        }
        if !staging_area && self.repo.state() == git2::RepositoryState::Clean {
            // Stage selected untracked files first; --only keeps unrelated index entries out.
            for path in paths {
                let rel = path.strip_prefix(&self.root)?;
                if !path.exists() && self.repo.index()?.get_path(rel, 0).is_none() {
                    continue;
                }
                let output = crate::git_command(
                    &self.root,
                    &[
                        "add".into(),
                        "--".into(),
                        rel.to_string_lossy().into_owned(),
                    ],
                    env,
                )
                .output()?;
                if !output.status.success() {
                    anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr));
                }
            }
            args.push("--only".into());
            args.push("--".into());
            args.extend(
                paths
                    .iter()
                    .filter_map(|p| p.strip_prefix(&self.root).ok())
                    .map(|p| p.to_string_lossy().into_owned()),
            );
        }
        let result = crate::git_command(&self.root, &args, env)
            .env("GIT_EDITOR", "true")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .output()?;
        if !result.status.success() {
            anyhow::bail!(
                "{}",
                crate::describe_failure(&String::from_utf8_lossy(&result.stderr))
            );
        }
        Ok(git2::Repository::open(&self.root)?
            .head()?
            .target()
            .ok_or_else(|| anyhow::anyhow!("Git did not create a commit"))?
            .to_string())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn protected_patterns_are_anchored() {
        assert!(super::protected("release/2026", "main,release/*"));
        assert!(!super::protected("feature/main", "main,release/*"));
    }
}
