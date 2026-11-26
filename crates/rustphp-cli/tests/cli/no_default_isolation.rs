//! Native behavior is tested in Cargo workspace feature-unified builds too.
//! A dependency's `python` feature can be enabled by another workspace member
//! while this crate's own feature is off; that does not prove isolation.
//!
//! Strict standalone dependency-isolation gate (run from the repository root):
//! `RUSTPHP_EXPECT_PYTHON_ISOLATION=1 cargo test --locked -p rustphp-cli --no-default-features --test cli -- --test-threads=2 no_default_isolation::`
//! Apply the shared CPU/niceness/Cargo-lock/TMPDIR controls in `qa/README.md`.
//! Strict mode must fail if any dev/normal dependency unexpectedly enables the
//! parser; it never infers the execution context from parser availability.

#![cfg(not(feature = "python"))]

fn assert_python_is_unavailable_in_strict_mode() {
    let Some(strict) = std::env::var_os("RUSTPHP_EXPECT_PYTHON_ISOLATION") else {
        // Ordinary workspace tests retain native assertions without claiming
        // standalone dependency isolation from this crate's cfg alone.
        return;
    };
    assert_eq!(
        strict.to_str(),
        Some("1"),
        "strict-isolation marker must be 1 or unset"
    );
    let parse = rustphp_syntax::parse("value = 1\n");
    assert!(
        !parse.ok(),
        "a dev dependency silently enabled Python parsing"
    );
    assert!(parse
        .errors()
        .iter()
        .any(|error| error.message.contains("requires the python feature")));
}

#[test]
fn php_format_arguments_remain_available_with_cli_python_feature_disabled() {
    assert_python_is_unavailable_in_strict_mode();
    assert!(!rustphp_cli::format::DEFAULT_MASKS.contains(&"*.py"));
    assert!(rustphp_cli::format::DEFAULT_MASKS.contains(&"*.php"));
    let cli = rustphp_cli::parse(["format", "src/App.php"]).unwrap();
    assert!(matches!(cli.command, rustphp_cli::Command::Format(args)
        if args.paths == vec![std::path::PathBuf::from("src/App.php")]));
}
