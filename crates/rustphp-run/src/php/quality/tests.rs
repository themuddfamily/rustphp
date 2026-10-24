use super::*;
use crate::php::PathInterpreter;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/php_quality")
            .join(name),
    )
    .unwrap()
}

fn parse(tool: QualityTool, name: &str) -> Vec<Finding> {
    parse_output(
        tool,
        &fixture(name),
        Path::new("/project"),
        &ToolConfig::for_tool(tool),
    )
    .unwrap()
}

fn lines(findings: &[Finding]) -> Vec<(usize, String)> {
    findings.iter().map(|f| (f.line, f.rule.clone())).collect()
}

#[test]
fn phpcs_json() {
    let findings = parse(QualityTool::Phpcs, "phpcs.json");
    assert_eq!(findings.len(), 11);
    assert_eq!(findings[0].path, PathBuf::from("/project/src/Sample.php"));
    let camel = findings
        .iter()
        .find(|f| f.rule.ends_with("NotCamelCaps"))
        .unwrap();
    assert_eq!((camel.line, camel.column), (10, Some(12)));
    assert!(!camel.fixable);
    assert!(camel
        .message
        .contains("(PSR1.Methods.CamelCapsMethodName.NotCamelCaps)"));
    assert_eq!(
        camel.code(),
        "phpcs:PSR1.Methods.CamelCapsMethodName.NotCamelCaps"
    );
    assert_eq!(findings.iter().filter(|f| f.fixable).count(), 10);
}

#[test]
fn php_cs_fixer_diff_hunks_become_lines() {
    let findings = parse(QualityTool::PhpCsFixer, "php-cs-fixer.json");
    let ranges: Vec<(usize, Option<usize>)> =
        findings.iter().map(|f| (f.line, f.end_line)).collect();
    // The blank line after `<?php`, the class/method braces and the nested ifs.
    assert_eq!(ranges, [(1, Some(1)), (4, Some(5)), (10, Some(11))]);
    assert!(findings
        .iter()
        .all(|f| f.fixable && f.path == Path::new("/project/src/Sample.php")));
    assert_eq!(
        parse::diff_ranges("@@ -3,2 +3,3 @@\n a\n+b\n c\n"),
        [(3, 3)]
    );
}

#[test]
fn phpstan_psalm_phpmd_pint() {
    let stan = parse(QualityTool::Phpstan, "phpstan.json");
    assert_eq!(
        lines(&stan),
        [
            (7, "return.type".to_string()),
            (10, "missingType.return".into()),
            (10, "missingType.parameter".into()),
            (10, "missingType.parameter".into()),
            (10, "missingType.parameter".into()),
            (12, "function.notFound".into()),
        ]
    );
    assert!(stan[5].message.contains("💡 Learn more"));
    let psalm = parse(QualityTool::Psalm, "psalm.json");
    assert!(lines(&psalm).contains(&(5, "InvalidReturnType".into())));
    let unused = psalm.iter().find(|f| f.rule == "UnusedVariable").unwrap();
    assert_eq!(
        (unused.line, unused.column, unused.end_column),
        (6, Some(9), Some(16))
    );
    let md = parse(QualityTool::Phpmd, "phpmd.json");
    assert!(lines(&md).contains(&(6, "UnusedLocalVariable".into())));
    assert!(md
        .iter()
        .all(|f| f.path == Path::new("/project/src/Sample.php")));
    let pint = parse(QualityTool::Pint, "pint.json");
    assert_eq!(pint.len(), 1);
    assert!(pint[0].message.contains("braces_position"));
    assert_eq!(pint[0].path, PathBuf::from("/project/src/Sample.php"));
    assert!(parse_output(
        QualityTool::Phpstan,
        "PHP Fatal error",
        Path::new("/p"),
        &ToolConfig::default()
    )
    .is_err());
}

#[test]
fn suppression_comments() {
    let text = fixture("Sample.php");
    let stan = parse(QualityTool::Phpstan, "phpstan.json");
    let fix = suppression_fix(&stan[0], &text).unwrap();
    assert_eq!(fix.insert, "        // @phpstan-ignore return.type\n");
    assert_eq!(&text[fix.offset..fix.offset + 18], "        return $a;");
    let psalm = parse(QualityTool::Psalm, "psalm.json");
    let unused = psalm.iter().find(|f| f.rule == "UnusedVariable").unwrap();
    assert_eq!(
        suppression_fix(unused, &text).unwrap().insert,
        "        /** @psalm-suppress UnusedVariable */\n"
    );
    // PHPMD: a docblock on the method around the finding.
    let md = parse(QualityTool::Phpmd, "phpmd.json");
    let unused = md.iter().find(|f| f.rule == "UnusedLocalVariable").unwrap();
    let fix = suppression_fix(unused, &text).unwrap();
    assert_eq!(
        fix.title,
        "Suppress with @SuppressWarnings(PHPMD.UnusedLocalVariable)"
    );
    assert_eq!(
        fix.insert,
        "    /**\n     * @SuppressWarnings(PHPMD.UnusedLocalVariable)\n     */\n"
    );
    assert!(text[fix.offset..].starts_with("    public function bad("));
    // Into an existing docblock.
    let documented = text.replace(
        "    public function bad(",
        "    /**\n     * Bad.\n     */\n    public function bad(",
    );
    let shifted = Finding {
        line: unused.line + 3,
        ..unused.clone()
    };
    let fix = suppression_fix(&shifted, &documented).unwrap();
    assert_eq!(
        fix.insert,
        "     * @SuppressWarnings(PHPMD.UnusedLocalVariable)\n"
    );
    assert!(documented[fix.offset..].starts_with("     */"));
}

#[test]
fn command_lines_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    for name in ["phpstan", "phpcs", "phpcbf"] {
        std::fs::write(
            root.join("vendor/bin").join(name),
            "#!/usr/bin/env php\n<?php\n",
        )
        .unwrap();
    }
    let file = root.join("src/A.php");
    let mut config = ToolConfig::for_tool(QualityTool::Phpstan);
    config.level = "8".into();
    config.memory_limit = "1G".into();
    let command = tool_command(
        QualityTool::Phpstan,
        &config,
        root,
        Purpose::Analyze(std::slice::from_ref(&file)),
        &PathInterpreter,
        true,
    )
    .unwrap();
    assert_eq!(command.program, PathBuf::from("php"));
    let stan = root
        .join("vendor/bin/phpstan")
        .to_string_lossy()
        .into_owned();
    let file_arg = file.to_string_lossy().into_owned();
    assert_eq!(
        command.args,
        [
            stan.as_str(),
            "analyse",
            "--error-format=json",
            "--no-progress",
            "--no-interaction",
            "--level=8",
            "--memory-limit=1G",
            file_arg.as_str()
        ]
    );
    // A project phpstan.neon wins over the configured level.
    std::fs::write(root.join("phpstan.neon"), "").unwrap();
    assert!(
        !tool_args(QualityTool::Phpstan, &config, root, Purpose::Analyze(&[]))
            .iter()
            .any(|a| a.starts_with("--level"))
    );
    // phpcs → phpcbf for fixes.
    let fix = tool_command(
        QualityTool::Phpcs,
        &ToolConfig::for_tool(QualityTool::Phpcs),
        root,
        Purpose::Fix(&file),
        &PathInterpreter,
        true,
    )
    .unwrap();
    assert!(fix.args[0].ends_with("vendor/bin/phpcbf"));
    assert!(fix.args.contains(&"--standard=PSR12".to_string()));
    // A missing tool is reported.
    assert!(tool_command(
        QualityTool::Psalm,
        &ToolConfig {
            path: "missing/psalm".into(),
            ..ToolConfig::for_tool(QualityTool::Psalm)
        },
        root,
        Purpose::Analyze(&[]),
        &PathInterpreter,
        true
    )
    .is_ok_and(|c| c.program == root.join("missing/psalm")));
    // Settings round trip.
    let mut settings = QualityToolsSettings::default();
    settings.tool_mut(QualityTool::Phpstan).enabled = true;
    settings.tool_mut(QualityTool::Phpcs).ruleset = "PSR2".into();
    settings.external_formatter = Some(QualityTool::PhpCsFixer);
    settings.save(root).unwrap();
    let loaded = QualityToolsSettings::load(root);
    assert_eq!(loaded, settings);
    assert_eq!(loaded.enabled(), [QualityTool::Phpstan]);
    assert_eq!(loaded.tool(QualityTool::Phpcs).ruleset, "PSR2");
    assert_eq!(
        loaded.tool(QualityTool::Pint),
        ToolConfig::for_tool(QualityTool::Pint)
    );
}
