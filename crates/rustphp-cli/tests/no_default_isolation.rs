#![cfg(not(feature = "python"))]

fn assert_python_is_unavailable() {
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
fn php_format_arguments_remain_available_without_python_dependency_features() {
    assert_python_is_unavailable();
    let cli = rustphp_cli::parse(["format", "src/App.php"]).unwrap();
    assert!(matches!(cli.command, rustphp_cli::Command::Format(args)
        if args.paths == vec![std::path::PathBuf::from("src/App.php")]));
}
