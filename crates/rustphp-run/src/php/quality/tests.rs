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
        .join("vendor")
        .join("bin")
        .join("phpstan")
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
    assert!(Path::new(&fix.args[0]).ends_with("vendor/bin/phpcbf"));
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

#[cfg(unix)]
#[test]
fn untrusted_explicit_vendor_quality_tool_never_runs() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    let executable = root.join("vendor/bin/phpcs");
    let marker = root.join("executed.marker");
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\nprintf 'ran' > '{}'\nprintf '{{\"files\":{{}}}}\\n'\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let files = [root.join("src/Sample.php")];
    let mut config = ToolConfig::for_tool(QualityTool::Phpcs);
    for path in [
        "vendor/bin/phpcs".to_string(),
        executable.display().to_string(),
    ] {
        config.path = path;
        assert!(tool_command(
            QualityTool::Phpcs,
            &config,
            root,
            Purpose::Analyze(&files),
            &PathInterpreter,
            false,
        )
        .is_err());
        assert!(!marker.exists(), "untrusted quality tool executed");
        let command = tool_command(
            QualityTool::Phpcs,
            &config,
            root,
            Purpose::Analyze(&files),
            &PathInterpreter,
            true,
        )
        .unwrap();
        assert_eq!(command.program, executable);
    }
    let command = tool_command(
        QualityTool::Phpcs,
        &config,
        root,
        Purpose::Analyze(&files),
        &PathInterpreter,
        true,
    )
    .unwrap();
    run_tool(&command, std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "ran");
}

#[test]
fn rector_and_deptrac_json() {
    let findings = parse(QualityTool::Rector, "rector.json");
    assert_eq!(
        findings
            .iter()
            .map(|f| (f.path.clone(), f.line, f.rule.as_str(), f.fixable))
            .collect::<Vec<_>>(),
        vec![(
            PathBuf::from("/project/src/Controller/UserController.php"),
            // The `-` line of `@@ -8,7 +8,7 @@` after three context lines.
            11,
            "LongArrayToShortArrayRector",
            true
        )]
    );
    assert!(
        findings[0]
            .message
            .ends_with("-        $names = array();\n+        $names = [];"),
        "{}",
        findings[0].message
    );
    let diffs = rector_diffs(&fixture("rector.json"), Path::new("/project")).unwrap();
    assert!(diffs[0]
        .diff
        .contains("-        $names = array();\n+        $names = [];"));
    let findings = parse(QualityTool::Deptrac, "deptrac.json");
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].path,
        PathBuf::from("/project/src/Repository/UserRepository.php")
    );
    assert_eq!(findings[0].line, 11);
    assert!(findings[0]
        .message
        .contains("must not depend on App\\Controller\\UserController"));
    assert_eq!(findings[0].severity, FindingSeverity::Error);
    let config = ToolConfig::for_tool(QualityTool::Rector);
    let file = PathBuf::from("src/A.php");
    assert_eq!(
        tool_args(
            QualityTool::Rector,
            &config,
            Path::new("/p"),
            Purpose::Analyze(std::slice::from_ref(&file))
        ),
        vec![
            "process",
            "--dry-run",
            "--output-format=json",
            "--no-progress-bar",
            "src/A.php"
        ]
    );
    assert_eq!(
        tool_args(
            QualityTool::Deptrac,
            &config,
            Path::new("/p"),
            Purpose::Analyze(&[file])
        ),
        vec![
            "analyse",
            "--formatter=json",
            "--no-progress",
            "--no-interaction"
        ]
    );
}

/// Real Rector and Deptrac runs (composer-installed in the directory named
/// by `RUSTPHP_PHP_QUALITY_DIR`; skipped without it).
#[test]
fn real_rector_and_deptrac_runs() {
    let Ok(dir) = std::env::var("RUSTPHP_PHP_QUALITY_DIR") else {
        return;
    };
    let root = PathBuf::from(dir);
    for (tool, binary) in [
        (QualityTool::Rector, "rector"),
        (QualityTool::Deptrac, "deptrac"),
    ] {
        let config = ToolConfig::for_tool(tool);
        let mut command = std::process::Command::new(root.join("vendor/bin").join(binary));
        command
            .args(tool_args(tool, &config, &root, Purpose::Analyze(&[])))
            .current_dir(&root);
        let output = command.output().unwrap();
        let findings = parse_output(
            tool,
            &String::from_utf8_lossy(&output.stdout),
            &root,
            &config,
        )
        .unwrap();
        assert!(
            !findings.is_empty(),
            "{tool:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// PHP trust rules: the synchronous external formatter never starts a
/// project-local fixer in an untrusted project, and a running fixer is killed
/// (descendants included) as soon as its token is cancelled, for example when
/// trust is revoked, without publishing any output.
#[cfg(unix)]
#[test]
fn synchronous_formatter_never_runs_untrusted_and_dies_on_cancellation() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let executable = root.join("vendor/bin/php-cs-fixer");
    let started = root.join("started.marker");
    let late = root.join("late.marker");
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\nprintf started > '{}'\nfor file do :; done\n(sleep 0.6; printf late > '{}'; printf '<?php // formatted\\n' > \"$file\") &\nwait\n",
            started.display(),
            late.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let source = root.join("src/Sample.php");
    let text = "<?php // unformatted\n";
    std::fs::write(&source, text).unwrap();
    let config = ToolConfig {
        path: "vendor/bin/php-cs-fixer".into(),
        ..ToolConfig::for_tool(QualityTool::PhpCsFixer)
    };
    let format = |trusted: bool, cancel: &rustphp_core::CancellationToken| {
        format_text_cancellable(
            QualityTool::PhpCsFixer,
            &config,
            &root,
            &source,
            text,
            &PathInterpreter,
            trusted,
            cancel,
        )
    };

    // Untrusted: the project-local binary is refused before it starts.
    let error = format(false, &rustphp_core::CancellationToken::new()).unwrap_err();
    assert!(!started.exists(), "untrusted formatter ran: {error}");

    // Trusted, then cancelled while the fixer is running: killed promptly,
    // its descendant never writes, and no output is published.
    let cancel = rustphp_core::CancellationToken::new();
    let worker = {
        let cancel = cancel.clone();
        let (config, root, source) = (config.clone(), root.clone(), source.clone());
        std::thread::spawn(move || {
            format_text_cancellable(
                QualityTool::PhpCsFixer,
                &config,
                &root,
                &source,
                text,
                &PathInterpreter,
                true,
                &cancel,
            )
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !started.exists() {
        assert!(Instant::now() < deadline, "formatter did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    let revoked = Instant::now();
    cancel.cancel();
    let error = worker.join().unwrap().unwrap_err();
    assert!(revoked.elapsed() < Duration::from_secs(2), "{error}");
    assert!(error.contains("cancelled"), "{error}");
    std::thread::sleep(Duration::from_millis(900));
    assert!(!late.exists(), "formatter descendant survived cancellation");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), text);

    // An already-cancelled token starts nothing.
    std::fs::remove_file(&started).unwrap();
    let error = format(true, &cancel).unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
    assert!(!started.exists(), "formatter started after cancellation");

    // Trusted and uncancelled: the fixer's output is returned.
    let formatted = format(true, &rustphp_core::CancellationToken::new()).unwrap();
    assert_eq!(formatted, "<?php // formatted\n");
    assert!(started.exists());
    assert_eq!(std::fs::read_to_string(&source).unwrap(), text);
}

#[test]
fn partial_tool_entries_take_their_own_defaults() {
    let settings = QualityToolsSettings::from_json(
        br#"{"tools": {"phpmd": {"enabled": true}, "phpcs": {"enabled": true, "ruleset": "PSR2"}}}"#,
    )
    .unwrap();
    let md = settings.tool(QualityTool::Phpmd);
    assert!(md.enabled);
    assert_eq!(md.ruleset, ToolConfig::for_tool(QualityTool::Phpmd).ruleset);
    assert_eq!(md.level, "");
    let cs = settings.tool(QualityTool::Phpcs);
    assert_eq!((cs.ruleset.as_str(), cs.timeout_secs), ("PSR2", 30));
    assert_eq!(
        settings.enabled(),
        vec![QualityTool::Phpcs, QualityTool::Phpmd]
    );
}
