//! File-system helpers for tests.

use std::path::Path;

/// Links directory `target` at `link` (a symlink; on Windows a directory symlink, which
/// needs Developer Mode or the symlink privilege). Fixture tests use it to share a
/// provisioned `vendor` directory with a scratch project.
pub(crate) fn link_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link)
    }
}
