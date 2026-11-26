//! Tar-, zip-based, gzip- and bzip2-wrapped Phars written by the real PHP
//! engine (`tests/fixtures/phar/generate.php`) are read with the same API as
//! native Phars: entries, stub, alias, metadata bytes and verified signature.
//! When `php` is available the fixtures are also executed to show the run
//! output the IDE's Run 'php x.phar' action produces.

use std::path::{Path, PathBuf};
use std::process::Command;

use rustphp_index::php::phar::{PharArchive, PharContainerKind, PharSignature};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/phar")
        .join(name)
}

fn check(name: &str, kind: PharContainerKind, label: &str) -> PharArchive {
    let path = fixture(name);
    let archive = PharArchive::open(&path).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    assert_eq!(archive.container_kind(), kind, "{name}");
    assert!(archive.is_container_phar(), "{name}");
    let alias = format!("app-{label}.phar");
    assert_eq!(archive.alias(), alias, "{name}");
    assert!(archive.stub().contains("__HALT_COMPILER"), "{name}");
    assert!(
        archive
            .stub()
            .contains(&format!("phar://{alias}/bin/run.php")),
        "{name}: custom stub preserved: {}",
        archive.stub()
    );
    let metadata = archive.raw_metadata();
    assert!(
        metadata.windows(7).any(|w| w == b"fixture")
            && metadata.windows(label.len()).any(|w| w == label.as_bytes()),
        "{name}: serialized metadata kept as inert bytes"
    );
    assert_eq!(
        archive.signature(),
        &PharSignature::Verified("SHA-256"),
        "{name}"
    );
    let hello = archive.entry("src/App/Hello.php").expect(name);
    let text = String::from_utf8(archive.read(hello).unwrap()).unwrap();
    assert!(
        text.contains(&format!("hello from {label} phar")),
        "{name}: {text}"
    );
    let run = archive.entry("bin/run.php").expect(name);
    assert!(archive.read(run).unwrap().starts_with(b"<?php"));
    assert!(
        archive.list("src").contains(&("App".into(), true)),
        "{name}"
    );
    assert!(
        archive
            .list("src/App")
            .contains(&("Hello.php".into(), false)),
        "{name}"
    );
    archive
}

#[test]
fn php_engine_tar_phar() {
    check("app-tar.phar", PharContainerKind::Tar, "tar");
}

#[test]
fn php_engine_gzip_tar_phar() {
    check("app-tgz.phar", PharContainerKind::Tar, "tgz");
}

#[test]
fn bzip2_wrapped_tar_phar() {
    // Whole-archive bzip2 wrapping of the engine-written tar Phar.
    let bytes = std::fs::read(fixture("app-tbz.phar")).unwrap();
    assert!(bytes.starts_with(b"BZh"));
    check("app-tbz.phar", PharContainerKind::Tar, "tar");
}

#[test]
fn php_engine_zip_phar() {
    let archive = check("app-zip.phar", PharContainerKind::Zip, "zip");
    assert!(archive.describe().to_ascii_lowercase().contains("zip"));
}

#[test]
fn php_runs_the_engine_fixtures_with_expected_output() {
    let Ok(php) = Command::new("php").arg("-v").output() else {
        eprintln!("php not installed; skipping run-output check");
        return;
    };
    if !php.status.success() {
        return;
    }
    for (name, label) in [
        ("app-tar.phar", "tar"),
        ("app-tgz.phar", "tgz"),
        ("app-zip.phar", "zip"),
    ] {
        let out = Command::new("php").arg(fixture(name)).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("hello from {label} phar"),
            "{name}"
        );
    }
}
