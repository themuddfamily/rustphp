//! Profiling keeps the ordinary TeamCity runner and its configured test selection.
use super::PhpTestOptions;
use crate::Framework;
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub(super) fn validate(
    framework: Framework,
    options: &PhpTestOptions,
    args: &[String],
) -> Result<()> {
    if options.profile_dir.is_none() {
        return Ok(());
    }
    ensure!(
        matches!(framework, Framework::PhpUnit | Framework::Pest),
        "Test profiling currently supports PHPUnit and Pest"
    );
    ensure!(
        options.coverage.is_none() && options.debug.is_none(),
        "Profile tests separately from Debug or Coverage"
    );
    ensure!(!options.parallel && !args.iter().any(|a| a == "--parallel" || a.starts_with("--parallel=") || a == "--process-isolation"),
        "PHP test profiling supports a single PHP process; disable parallel execution and process isolation");
    Ok(())
}

/// Fail visibly for child-process profiles rather than presenting a subset as a suite.
/// The caller owns a fresh directory for each run, so stale reports cannot be imported.
pub fn load_report(directory: &Path) -> Result<rustphp_run::profile::ProfileReport> {
    let mut snapshots = Vec::new();
    for (count, entry) in std::fs::read_dir(directory)?.enumerate() {
        ensure!(count < 1024, "Too many files in the test profile directory");
        let path = entry?.path();
        if path.is_file() && rustphp_run::php::xdebug_profile::is_snapshot_name(&path) {
            snapshots.push(path);
        }
    }
    ensure!(snapshots.len() <= 1, "The test run produced multiple PHP process snapshots; suite profile aggregation is unavailable. Disable process isolation and parallel execution");
    let path = snapshots.first().context(
        "Xdebug wrote no test profile; check that Xdebug is installed and profiling is enabled",
    )?;
    rustphp_run::php::xdebug_profile::load_snapshot(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_command_preserves_test_selection_and_forces_profile_mode() {
        let root = Path::new("/project");
        let options = PhpTestOptions {
            runner: Some("vendor/bin/pest".into()),
            profile_dir: Some("/profiles/run-1".into()),
            test_suite: "unit".into(),
            groups: vec!["fast".into()],
            ..Default::default()
        };
        let (_, args, env) = super::super::command_args(
            Framework::Pest,
            Path::new("php"),
            root,
            &["tests/CartTest.php::it adds".into()],
            &["--stop-on-failure".into()],
            &options,
            true,
        )
        .unwrap();
        assert!(args.contains(&"-dxdebug.mode=profile".into()));
        assert!(args.contains(&"-dxdebug.output_dir=/profiles/run-1".into()));
        assert!(args.contains(&"--teamcity".into()));
        assert!(args.contains(&"--filter".into()));
        assert!(args.contains(&"--stop-on-failure".into()));
        assert!(env.contains(&("XDEBUG_MODE".into(), "profile".into())));
        let parallel = PhpTestOptions {
            parallel: true,
            ..options.clone()
        };
        assert!(validate(Framework::Pest, &parallel, &[]).is_err());
        assert!(validate(
            Framework::PhpUnit,
            &options,
            &["--process-isolation".into()]
        )
        .is_err());
        assert!(validate(Framework::Behat, &options, &[]).is_err());
    }
    #[test]
    fn missing_and_multiple_snapshots_are_explicit_errors() {
        let directory = tempfile::tempdir().unwrap();
        assert!(load_report(directory.path())
            .unwrap_err()
            .to_string()
            .contains("no test profile"));
        for name in ["cachegrind.out.1", "cachegrind.out.2"] {
            std::fs::write(directory.path().join(name), "").unwrap();
        }
        assert!(load_report(directory.path())
            .unwrap_err()
            .to_string()
            .contains("multiple PHP process"));
    }
}
