//! The PHP-only default build refuses the headless commands that only serve
//! the inherited Python engines (`lsp`, `format`, `inspect`) instead of
//! running Python analysis.

#![cfg(not(feature = "python"))]

use std::process::{Command, Stdio};

#[test]
fn python_only_commands_are_not_available_without_the_python_feature() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.py");
    std::fs::write(&file, "x=1\n").unwrap();
    let file = file.to_string_lossy().into_owned();
    let project = dir.path().to_string_lossy().into_owned();
    let out = dir.path().join("out").to_string_lossy().into_owned();
    for (name, args) in [
        ("lsp", vec!["lsp"]),
        ("format", vec!["format", file.as_str()]),
        (
            "inspect",
            vec!["inspect", project.as_str(), "Default", out.as_str()],
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_rustphp"))
            .args(&args)
            .env("RUSTPHP_CONFIG_DIR", dir.path().join("config"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("rustphp {name}: not available in this build")),
            "{name}: {stderr}"
        );
    }
    // Formatting did not touch the Python file.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x=1\n");
}

#[test]
fn help_does_not_list_python_only_commands_without_the_python_feature() {
    for args in [
        vec!["--help"],
        vec!["help", "inspect"],
        vec!["lsp", "--help"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_rustphp"))
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains("rustphp diff <left>"), "{args:?}: {help}");
        for hidden in ["rustphp lsp", "rustphp format", "rustphp inspect"] {
            assert!(!help.contains(hidden), "{args:?} lists {hidden}: {help}");
        }
    }
}
