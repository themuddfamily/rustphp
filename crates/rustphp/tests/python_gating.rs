//! The PHP-only default build serves the headless commands (`lsp`, `format`,
//! `inspect`) with the native PHP engine; the inherited Python engines stay
//! out of it, so Python files are never reformatted.

#![cfg(not(feature = "python"))]

use std::process::{Command, Stdio};

#[test]
fn format_leaves_python_files_alone_without_the_python_feature() {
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
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x=1\n");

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
