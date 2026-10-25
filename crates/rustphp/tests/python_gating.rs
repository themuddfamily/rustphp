//! The PHP-only default build serves the headless commands (`lsp`, `format`,
//! `inspect`) with the native PHP engine; the inherited Python engines stay
//! out of it, so Python files are never reformatted. Workspace-wide test
//! builds also exercise the hybrid configuration created by Cargo feature unification.

#![cfg(not(feature = "python"))]

use std::process::{Command, Stdio};

#[test]
fn format_respects_the_effective_cli_python_feature() {
    // Cargo workspace-wide tests unify the library crates' default `python`
    // features into this binary even though rustphp's own feature is off.
    // The isolated `-p rustphp --no-default-features` run exercises PHP-only.
    let cli_python = rustphp_cli::format::DEFAULT_MASKS.contains(&"*.py");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.py");
    std::fs::write(&file, "x=1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustphp"))
        .args(["format", file.to_string_lossy().as_ref()])
        .env("RUSTPHP_CONFIG_DIR", dir.path().join("config"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        if cli_python { "x = 1\n" } else { "x=1\n" }
    );
    if cli_python {
        return;
    }

    // A non-PHP file is skipped before decoding, even when its bytes are invalid UTF-8.
    let invalid = dir.path().join("invalid.py");
    std::fs::write(&invalid, [0xff, 0xfe]).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustphp"))
        .args(["format", invalid.to_string_lossy().as_ref()])
        .env("RUSTPHP_CONFIG_DIR", dir.path().join("config"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(std::fs::read(&invalid).unwrap(), [0xff, 0xfe]);
}

#[test]
fn help_lists_the_php_capable_headless_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_rustphp"))
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    for listed in ["rustphp lsp", "rustphp format", "rustphp inspect"] {
        assert!(help.contains(listed), "missing {listed}: {help}");
    }
}
