//! Source fixtures for the Python formatter boundary and shared argv utilities.
use rustphp_format::candidate;
#[test]
fn shared_argument_tokenizer_keeps_quoted_paths_without_python_protocol_rules() {
    assert_eq!(
        candidate::parse_arguments(r#"--config 'folder with spaces/php.ini' --dry-run"#).unwrap(),
        ["--config", "folder with spaces/php.ini", "--dry-run"]
    );
    assert!(candidate::parse_arguments("--config 'unfinished").is_err());
}
#[cfg(not(feature = "python"))]
#[test]
fn disabled_python_candidates_refuse_before_executable_lookup_or_stdin_processing() {
    use candidate::{CandidateError, ExternalFormatter, Formatter, FormatterLimits};
    use rustphp_core::CancellationToken;
    use std::{collections::HashMap, path::Path};
    let env = HashMap::new();
    for tool in ["black", "ruff", "isort", "autopep8", "yapf"] {
        let config = ExternalFormatter {
            python: Path::new("/nonexistent/python-must-not-be-spawned"),
            formatter: tool,
            extra_args: "'unterminated",
            cwd: None,
            env: &env,
            limits: FormatterLimits {
                max_input_bytes: 0,
                ..Default::default()
            },
        };
        assert!(
            matches!(
                candidate::format_candidate(
                    "nonempty",
                    Formatter::External(config),
                    &CancellationToken::new()
                ),
                Err(CandidateError::PythonUnavailable)
            ),
            "{tool}"
        );
        assert!(matches!(
            candidate::formatter_arguments(tool, None),
            Err(CandidateError::PythonUnavailable)
        ));
    }
    let options = rustphp_format::FormatOptions::default();
    let token = CancellationToken::new();
    token.cancel();
    assert!(matches!(
        candidate::format_candidate(
            "x=1",
            Formatter::Builtin {
                range: rustphp_syntax::TextRange::new(0.into(), 3.into()),
                options: &options
            },
            &token
        ),
        Err(CandidateError::Cancelled)
    ));
}
#[cfg(feature = "python")]
#[test]
fn enabled_python_formatter_stdin_protocol_remains_available_without_running_tools() {
    assert_eq!(
        candidate::formatter_arguments("black", None).unwrap(),
        ["-q", "-"]
    );
    assert_eq!(
        candidate::formatter_arguments("ruff", Some(std::path::Path::new("a.py"))).unwrap(),
        ["format", "-", "--stdin-filename", "a.py"]
    );
}
#[cfg(not(feature = "python"))]
#[test]
fn shared_owned_command_runner_retains_its_own_limits_in_php_only_mode() {
    // Limit rejection happens before spawn. This proves the generic process
    // runner remains independently callable rather than returning PythonUnavailable.
    let command = std::process::Command::new("must-not-be-spawned");
    let result = candidate::external_command_output(
        "input",
        command,
        candidate::FormatterLimits {
            max_input_bytes: 0,
            ..Default::default()
        },
        false,
        &rustphp_core::CancellationToken::new(),
    );
    assert!(matches!(
        result,
        Err(candidate::CandidateError::InputTooLarge)
    ));
}
