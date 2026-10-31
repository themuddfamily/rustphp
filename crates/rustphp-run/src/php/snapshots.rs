//! One entry point for the PHP profiler snapshot formats the Profiler opens:
//! Xdebug cachegrind files, php-spx full-report pairs and flat text reports,
//! and XHProf / Tideways-XHProf callgraphs (JSON or PHP-serialized). Opening a
//! snapshot for a project applies the chosen PHP server's path mappings so
//! container or remote paths navigate to host files; formats that record only
//! symbols keep them unchanged.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;
use rustphp_project::php::remote::PathMapping;

use super::{spx, xdebug_profile, xhprof, xhprof_serialized};
use crate::profile::ProfileReport;

/// php-spx writes its reports here unless `spx.data_dir` says otherwise.
pub const SPX_DEFAULT_DATA_DIR: &str = "/tmp/spx";

/// XHProf runs saved by `xhprof_lib` (`<run>.<source>.xhprof`), their JSON
/// exports, and Tideways-XHProf equivalents.
pub fn is_xhprof_name(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("xhprof" | "tideways")
    ) || [
        ".xhprof.json",
        ".tideways.json",
        ".xhprof.ser",
        ".tideways.ser",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

/// Whether a file name denotes any supported PHP profiler snapshot.
pub fn is_snapshot_name(path: &Path) -> bool {
    xdebug_profile::is_snapshot_name(path) || spx::is_snapshot_name(path) || is_xhprof_name(path)
}

/// Import a PHP snapshot recognised by its name, or by its content for SPX
/// flat reports captured into `.txt` / `.log` files. `None` means the file
/// is not a PHP snapshot (a pstat, a saved report, …).
pub fn import(path: &Path) -> Result<Option<ProfileReport>> {
    if xdebug_profile::is_snapshot_name(path) {
        return xdebug_profile::load_snapshot(path).map(Some);
    }
    if spx::is_snapshot_name(path) {
        return spx::load_snapshot(path).map(Some);
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if is_xhprof_name(path) {
        let json = name.ends_with(".json");
        let limit = if json {
            xhprof::MAX_JSON_BYTES
        } else {
            xhprof_serialized::MAX_SERIALIZED_BYTES
        };
        let bytes = bounded(path, limit)?;
        let mut report = if json {
            xhprof::parse(&serde_json::from_slice(&bytes)?)?
        } else {
            xhprof_serialized::parse(&bytes)?
        };
        report.raw_file = Some(path.into());
        return Ok(Some(report));
    }
    if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("txt" | "log")
    ) {
        let mut prefix = Vec::new();
        std::fs::File::open(path)?
            .take(64 * 1024)
            .read_to_end(&mut prefix)?;
        if String::from_utf8_lossy(&prefix).contains("*** SPX Report ***") {
            return spx::load_snapshot(path).map(Some);
        }
    }
    Ok(None)
}

fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= limit,
        "PHP profiler snapshot exceeds the {limit}-byte import limit"
    );
    Ok(bytes)
}

/// The path mappings a snapshot opened in `root` is translated with: the
/// named PHP server's, else the single mapped server's. Several mapped servers
/// without a choice give `None` (paths stay as recorded rather than guessed);
/// a missing or ambiguous explicit choice is an error.
pub fn project_server_mappings(
    root: &Path,
    server_name: Option<&str>,
) -> Result<Option<Vec<PathMapping>>> {
    let settings = rustphp_project::php::PhpProjectSettings::load(root);
    let mut servers: Vec<_> = settings
        .servers
        .iter()
        .map(|server| (server.name.as_str(), server.path_mappings(root)))
        .filter(|(_, mappings)| !mappings.is_empty())
        .collect();
    let Some(name) = server_name else {
        return Ok((servers.len() == 1).then(|| servers.remove(0).1));
    };
    let mut matches = servers.iter().filter(|(server, _)| *server == name);
    let selected = matches
        .next()
        .ok_or_else(|| anyhow::anyhow!("PHP server '{name}' has no configured path mappings"))?;
    anyhow::ensure!(
        matches.next().is_none(),
        "More than one PHP server named '{name}'"
    );
    Ok(Some(selected.1.clone()))
}

/// Open any supported snapshot for a project, mapping recorded absolute paths
/// through the selected PHP server (see `project_server_mappings`).
pub fn load_for_project_server(
    path: &Path,
    root: &Path,
    server_name: Option<&str>,
) -> Result<ProfileReport> {
    let mut report = import(path)?.ok_or_else(|| {
        anyhow::anyhow!(
            "{} is not an Xdebug, SPX or XHProf profiler snapshot",
            path.display()
        )
    })?;
    if let Some(mappings) = project_server_mappings(root, server_name)? {
        xdebug_profile::map_report_paths(&mut report, &mappings);
    }
    Ok(report)
}

/// The newest supported snapshot in `dir` written at or after `since`. SPX
/// pairs count once, by their metadata file.
pub fn newest_snapshot(dir: &Path, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            is_snapshot_name(&path)
                && !path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("spx-full-") && !name.ends_with(".json"))
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then_some((modified, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

/// Where Tools › Analyze looks for the newest snapshot, in order: the
/// project's profile directory, the project, the temporary directory
/// (Xdebug's and XHProf's default output), and SPX's data directory.
pub fn default_snapshot_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        root.join(".rustphp").join("profiles"),
        root.to_path_buf(),
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
        PathBuf::from(SPX_DEFAULT_DATA_DIR),
    ];
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_every_supported_snapshot_name_once() {
        for name in [
            "cachegrind.out.123.gz",
            "spx-full-abc.json",
            "spx-flat-live.txt",
            "run.xhprof",
            "run.tideways",
            "a.xhprof.json",
            "a.tideways.ser",
        ] {
            assert!(is_snapshot_name(Path::new(name)), "{name}");
        }
        for name in ["index.php", "profile.pstat", "report.json", "notes.txt"] {
            assert!(!is_snapshot_name(Path::new(name)), "{name}");
        }
        let dir = tempfile::tempdir().unwrap();
        for name in ["spx-full-k.json", "spx-full-k.txt.gz", "x.php"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        assert_eq!(
            newest_snapshot(dir.path(), SystemTime::UNIX_EPOCH),
            Some(dir.path().join("spx-full-k.json"))
        );
        assert!(
            default_snapshot_dirs(Path::new("/p")).contains(&PathBuf::from(SPX_DEFAULT_DATA_DIR))
        );
    }

    #[test]
    fn unknown_files_and_unmapped_servers_are_reported_truthfully() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("profile.pstat");
        std::fs::write(&other, "x").unwrap();
        assert!(import(&other).unwrap().is_none());
        assert!(load_for_project_server(&other, dir.path(), None)
            .unwrap_err()
            .to_string()
            .contains("not an Xdebug, SPX or XHProf"));
        assert_eq!(project_server_mappings(dir.path(), None).unwrap(), None);
        assert!(project_server_mappings(dir.path(), Some("missing")).is_err());
    }
}
