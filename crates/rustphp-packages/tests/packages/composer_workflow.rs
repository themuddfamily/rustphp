//! A real Composer run on a tiny fixture project (`fixtures/composer/tiny`):
//! install from Packagist, list and classify the packages, run a script,
//! require/remove a package, `outdated`, `validate` and the vulnerability
//! check. Needs `composer`, `php` and network access, so it only runs with
//! `RUSTPHP_NETWORK_TESTS=1`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_packages::composer::{
    self, audit, editing, lock, project, ComposerAction, ComposerExecutable,
};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Runs an action with streamed output, like the IDE console; returns the
/// exit code and the output.
fn run(exe: &ComposerExecutable, dir: &Path, action: &ComposerAction) -> (i32, Vec<String>) {
    let mut task = exe.spawn(dir, &action.label(), &action.args()).unwrap();
    let start = Instant::now();
    let mut lines = Vec::new();
    while task.is_running() {
        lines.extend(task.poll());
        assert!(
            start.elapsed() < Duration::from_secs(600),
            "{} timed out",
            action.label()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    lines.extend(task.poll());
    (task.exit_code().unwrap_or(-1), lines)
}

#[test]
fn composer_install_run_and_audit_on_a_fixture_project() {
    if std::env::var_os("RUSTPHP_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set RUSTPHP_NETWORK_TESTS=1");
        return;
    }
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/composer/tiny");
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tiny");
    copy_dir(&fixture, &dir);

    assert_eq!(
        project::banner(&dir, true),
        Some(project::ComposerBanner::Install)
    );
    let exe = composer::detect(&dir).expect("composer installed");
    let version = exe.version(&dir).unwrap();
    assert!(version.starts_with("Composer"), "{version}");

    // Our validation agrees with `composer validate`.
    let text = std::fs::read_to_string(dir.join("composer.json")).unwrap();
    let problems = editing::validate(&text, Some(&dir));
    assert!(problems.is_empty(), "{problems:?}");
    let (code, out) = run(&exe, &dir, &ComposerAction::Validate);
    assert_eq!(code, 0, "{out:#?}");

    let (code, out) = run(&exe, &dir, &ComposerAction::Install);
    assert_eq!(code, 0, "{out:#?}");
    assert!(dir.join("vendor/psr/log/src/LoggerInterface.php").is_file());
    assert!(out.iter().any(|l| l.contains("psr/log")), "{out:#?}");
    assert_eq!(project::banner(&dir, true), None);

    let packages = lock::project_packages(&dir).unwrap();
    let psr = packages
        .iter()
        .find(|p| p.package.name == "psr/log")
        .unwrap();
    assert_eq!(psr.dependency, lock::Dependency::Direct);
    assert!(psr.installed);
    assert!(psr.package.version.starts_with('3'), "{psr:?}");

    let (code, out) = run(
        &exe,
        &dir,
        &ComposerAction::RunScript {
            name: "greet".into(),
            args: vec![],
        },
    );
    assert_eq!(code, 0, "{out:#?}");
    assert!(
        out.iter().any(|l| l == "hello from composer script"),
        "{out:#?}"
    );

    // The autoloader works with the PSR-4 root.
    let php = std::process::Command::new("php")
        .current_dir(&dir)
        .args([
            "-r",
            "require 'vendor/autoload.php'; echo (new Tiny\\Greeter())->greet('IDE');",
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&php.stdout), "Hello, IDE!");

    let (code, out) = run(
        &exe,
        &dir,
        &ComposerAction::Require {
            specs: vec!["psr/container:^2.0".into()],
            dev: true,
        },
    );
    assert_eq!(code, 0, "{out:#?}");
    let manifest = composer::ComposerJson::load(&dir).unwrap();
    assert_eq!(
        manifest.section_of("psr/container"),
        Some(composer::Section::RequireDev)
    );
    let (code, out) = run(
        &exe,
        &dir,
        &ComposerAction::Remove {
            packages: vec!["psr/container".into()],
            dev: true,
        },
    );
    assert_eq!(code, 0, "{out:#?}");
    assert!(!dir.join("vendor/psr/container").exists());

    let (code, out, err) = exe
        .run(&dir, &ComposerAction::Outdated { direct: false }.args())
        .unwrap();
    assert_eq!(code, 0, "{err}");
    project::parse_outdated(&out).unwrap();

    let (code, out) = run(&exe, &dir, &ComposerAction::DumpAutoload { optimize: true });
    assert_eq!(code, 0, "{out:#?}");

    // psr/log 3 has no known advisories: both sources answer, nothing found.
    let report = audit::check_project(&dir, Some(&exe), true).unwrap();
    assert!(report.packages.is_empty(), "{report:?}");
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}

/// An old guzzlehttp/psr7 is reported by both sources, with an upgrade.
#[test]
fn vulnerability_check_finds_a_vulnerable_lock() {
    if std::env::var_os("RUSTPHP_NETWORK_TESTS").is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(
        dir.join("composer.json"),
        r#"{"require": {"guzzlehttp/psr7": "2.4.1"}, "config": {"audit": {"block-insecure": false}}}"#,
    )
    .unwrap();
    let exe = composer::detect(dir).expect("composer installed");
    let (code, _, err) = exe
        .run(dir, &["update".to_string(), "--no-install".to_string()])
        .unwrap();
    assert_eq!(code, 0, "{err}");
    let report = audit::check_project(dir, Some(&exe), true).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let p = &report.packages[0];
    assert_eq!(p.name, "guzzlehttp/psr7");
    assert!(p
        .advisories
        .iter()
        .any(|a| a.aliases.iter().any(|x| x == "CVE-2023-29197")));
    assert!(
        p.advisories
            .iter()
            .any(|a| a.source == audit::AdvisorySource::Both),
        "{:#?}",
        p.advisories
    );
    let fix = p.upgrade_to.as_deref().unwrap();
    assert!(
        composer::ComposerVersion::parse(fix).unwrap()
            > composer::ComposerVersion::parse("2.4.5").unwrap()
    );
    let action = p.upgrade_action(None).unwrap();
    assert_eq!(action.args()[0], "require");
}
