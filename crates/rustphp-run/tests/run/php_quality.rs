//! Real runs of PHP_CodeSniffer, PHP CS Fixer, PHPStan, Psalm,
//! PHP Mess Detector, Laravel Pint, Rector and Deptrac on a Composer fixture
//! project (`RUSTPHP_PHP_QUALITY_PROJECT` or `RUSTPHP_PHP_QUALITY_DIR`, for
//! example `/root/.local/share/rustphp-tools/quality`, with every tool in
//! `vendor/bin`); skipped when it is missing. Each test works in a scratch
//! project inside the fixture (`src/Sample.php`, layered `src/Domain` and
//! `src/Infrastructure`, `psalm.xml`, `rector.php`, `deptrac.yaml`).
//! Unix only: the scratch project links the fixture's `vendor` with a symlink.
#![cfg(unix)]
use std::path::{Path, PathBuf};

use rustphp_run::php::quality::{
    analyze, apply_rector_diff, baseline_command, detected_config, fix_file, format_text,
    rector_preview, suppression_fix, Finding, FindingSeverity, QualityTool, ToolConfig,
};
use rustphp_run::php::PathInterpreter;

const SAMPLE: &str = include_str!("../fixtures/php_quality/Sample.php");

fn project() -> Option<(tempfile::TempDir, PathBuf)> {
    let fixture = std::env::var_os("RUSTPHP_PHP_QUALITY_PROJECT")
        .or_else(|| std::env::var_os("RUSTPHP_PHP_QUALITY_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p5qt"));
    if !QualityTool::ALL
        .iter()
        .all(|tool| fixture.join("vendor/bin").join(tool.binary()).is_file())
    {
        eprintln!("no quality-tool fixture project; skipping");
        return None;
    }
    // A scratch project inside the fixture (the tools' autoloaders stay valid).
    let dir = tempfile::Builder::new()
        .prefix("qt-")
        .tempdir_in(&fixture)
        .unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/Sample.php"), SAMPLE).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fixture.join("vendor"), root.join("vendor")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(fixture.join("vendor"), root.join("vendor")).unwrap();
    // Layered sources with Rector and Deptrac configurations.
    let layered = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php_quality/project");
    for name in [
        "rector.php",
        "deptrac.yaml",
        "src/Domain/Order.php",
        "src/Infrastructure/Database.php",
    ] {
        let target = root.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(layered.join(name), target).unwrap();
    }
    std::fs::write(
        root.join("psalm.xml"),
        "<?xml version=\"1.0\"?>\n<psalm errorLevel=\"3\" findUnusedBaselineEntry=\"false\" findUnusedCode=\"false\">\n  <projectFiles><directory name=\"src\"/></projectFiles>\n</psalm>\n",
    )
    .unwrap();
    Some((dir, root))
}

fn run(tool: QualityTool, root: &Path, config: &ToolConfig) -> Vec<Finding> {
    analyze(
        tool,
        config,
        root,
        &[root.join("src/Sample.php")],
        &PathInterpreter,
        true,
    )
    .unwrap_or_else(|error| panic!("{}: {error}", tool.label()))
}

fn rules(findings: &[Finding]) -> Vec<(usize, String)> {
    findings.iter().map(|f| (f.line, f.rule.clone())).collect()
}

#[test]
fn every_tool_reports_on_the_sample() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let file = root.join("src/Sample.php");
    let phpcs = run(
        QualityTool::Phpcs,
        &root,
        &ToolConfig::for_tool(QualityTool::Phpcs),
    );
    assert!(
        rules(&phpcs).contains(&(10, "PSR1.Methods.CamelCapsMethodName.NotCamelCaps".into())),
        "{phpcs:?}"
    );
    assert!(phpcs.iter().all(|f| f.path == file));
    let fixer = run(
        QualityTool::PhpCsFixer,
        &root,
        &ToolConfig::for_tool(QualityTool::PhpCsFixer),
    );
    assert!(fixer.iter().any(|f| f.line == 4), "{fixer:?}");
    let mut stan_config = ToolConfig::for_tool(QualityTool::Phpstan);
    stan_config.level = "8".into();
    let stan = run(QualityTool::Phpstan, &root, &stan_config);
    assert!(
        rules(&stan).contains(&(7, "return.type".into())),
        "{stan:?}"
    );
    assert!(stan.iter().all(|f| f.path == file));
    let psalm = run(
        QualityTool::Psalm,
        &root,
        &ToolConfig::for_tool(QualityTool::Psalm),
    );
    assert!(
        rules(&psalm).contains(&(7, "InvalidReturnStatement".into())),
        "{psalm:?}"
    );
    let md = run(
        QualityTool::Phpmd,
        &root,
        &ToolConfig::for_tool(QualityTool::Phpmd),
    );
    assert!(
        rules(&md).contains(&(6, "UnusedLocalVariable".into())),
        "{md:?}"
    );
    let pint = run(
        QualityTool::Pint,
        &root,
        &ToolConfig::for_tool(QualityTool::Pint),
    );
    assert_eq!(pint.len(), 1, "{pint:?}");
    assert_eq!(pint[0].path, file);

    // "Ignore this error": the suppression comment silences PHPStan.
    let finding = stan.iter().find(|f| f.rule == "return.type").unwrap();
    let fix = suppression_fix(finding, SAMPLE).unwrap();
    let mut suppressed = SAMPLE.to_string();
    suppressed.insert_str(fix.offset, &fix.insert);
    std::fs::write(&file, &suppressed).unwrap();
    let after = run(QualityTool::Phpstan, &root, &stan_config);
    assert!(!after.iter().any(|f| f.rule == "return.type"), "{after:?}");
}

#[test]
fn fixers_rewrite_files_and_format_text() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let file = root.join("src/Sample.php");
    for tool in [
        QualityTool::Phpcs,
        QualityTool::PhpCsFixer,
        QualityTool::Pint,
    ] {
        std::fs::write(&file, SAMPLE).unwrap();
        let config = ToolConfig::for_tool(tool);
        fix_file(tool, &config, &root, &file, &PathInterpreter, true)
            .unwrap_or_else(|error| panic!("{}: {error}", tool.label()));
        let fixed = std::fs::read_to_string(&file).unwrap();
        assert_ne!(fixed, SAMPLE, "{} changed the file", tool.label());
        assert!(
            fixed.contains("class Sample\n{"),
            "{}: {fixed}",
            tool.label()
        );
        // External formatter: the same result from text, without touching the file.
        std::fs::write(&file, SAMPLE).unwrap();
        let formatted =
            format_text(tool, &config, &root, &file, SAMPLE, &PathInterpreter, true).unwrap();
        assert_eq!(formatted, fixed, "{}", tool.label());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SAMPLE);
        // A fixed file has no findings left from the fixer itself.
        if tool == QualityTool::PhpCsFixer {
            std::fs::write(&file, &fixed).unwrap();
            assert!(run(tool, &root, &config).is_empty());
        }
    }
}

#[test]
fn baselines_for_phpstan_and_psalm() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let mut config = ToolConfig::for_tool(QualityTool::Phpstan);
    config.level = "8".into();
    let baseline =
        baseline_command(QualityTool::Phpstan, &config, &root, &PathInterpreter, true).unwrap();
    let text = std::fs::read_to_string(&baseline).unwrap();
    assert!(text.contains("return.type"), "{text}");
    let psalm = baseline_command(
        QualityTool::Psalm,
        &ToolConfig::for_tool(QualityTool::Psalm),
        &root,
        &PathInterpreter,
        true,
    )
    .unwrap();
    assert!(std::fs::read_to_string(psalm)
        .unwrap()
        .contains("InvalidReturnStatement"));
}

#[test]
fn phpmd_suppression_and_phpstan_level_override() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let file = root.join("src/Sample.php");
    let config = ToolConfig::for_tool(QualityTool::Phpmd);
    let before = run(QualityTool::Phpmd, &root, &config);
    let unused = before
        .iter()
        .find(|f| f.rule == "UnusedLocalVariable")
        .expect("PHPMD reports the unused variable");
    let fix = suppression_fix(unused, SAMPLE).unwrap();
    let mut suppressed = SAMPLE.to_string();
    suppressed.insert_str(fix.offset, &fix.insert);
    std::fs::write(&file, &suppressed).unwrap();
    let after = run(QualityTool::Phpmd, &root, &config);
    assert!(
        !after.iter().any(|f| f.rule == "UnusedLocalVariable"),
        "{after:?}"
    );
    // A phpstan.neon level wins unless the configured level overrides it.
    std::fs::write(&file, SAMPLE).unwrap();
    std::fs::write(root.join("phpstan.neon"), "parameters:\n    level: 0\n").unwrap();
    let mut stan = ToolConfig::for_tool(QualityTool::Phpstan);
    stan.level = "8".into();
    let level0 = run(QualityTool::Phpstan, &root, &stan);
    assert!(
        !level0.iter().any(|f| f.rule == "return.type"),
        "{level0:?}"
    );
    stan.override_level = true;
    let level8 = run(QualityTool::Phpstan, &root, &stan);
    assert!(level8.iter().any(|f| f.rule == "return.type"), "{level8:?}");
}

#[test]
fn file_watcher_presets_fix_the_file() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let file = root.join("src/Sample.php");
    for name in ["PHP CS Fixer", "Laravel Pint"] {
        std::fs::write(&file, SAMPLE).unwrap();
        let watcher = rustphp_settings::file_watchers::FileWatcher::template(name);
        let expand = |text: &str| {
            text.replace("$ProjectFileDir$", &root.to_string_lossy())
                .replace("$FilePath$", &file.to_string_lossy())
        };
        let args: Vec<String> = expand(&watcher.arguments)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let status = std::process::Command::new(&watcher.program)
            .args(&args)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(
            status.success() || name == "Laravel Pint",
            "{name}: {status}"
        );
        let fixed = std::fs::read_to_string(&file).unwrap();
        assert!(fixed.contains("class Sample\n{"), "{name}: {fixed}");
    }
}

fn apply(text: &str, finding: &Finding) -> String {
    let fix =
        suppression_fix(finding, text).unwrap_or_else(|| panic!("no suppression for {finding:?}"));
    let mut out = text.to_string();
    out.insert_str(fix.offset, &fix.insert);
    out
}

/// Configuration detection, then the project-wide tools (Rector, Deptrac)
/// with findings on the right file and line.
#[test]
fn configuration_detection_rector_and_deptrac_annotations() {
    let Some((_dir, root)) = project() else {
        return;
    };
    assert_eq!(
        detected_config(&root, QualityTool::Psalm),
        Some(root.join("psalm.xml"))
    );
    assert_eq!(
        detected_config(&root, QualityTool::Rector),
        Some(root.join("rector.php"))
    );
    assert_eq!(
        detected_config(&root, QualityTool::Deptrac),
        Some(root.join("deptrac.yaml"))
    );
    assert_eq!(detected_config(&root, QualityTool::Phpstan), None);
    std::fs::write(
        root.join("phpstan.neon.dist"),
        "parameters:\n    level: 8\n",
    )
    .unwrap();
    assert_eq!(
        detected_config(&root, QualityTool::Phpstan),
        Some(root.join("phpstan.neon.dist"))
    );
    // The detected phpstan.neon.dist (level 8) is used without a level.
    let mut stan = ToolConfig::for_tool(QualityTool::Phpstan);
    stan.level = "0".into();
    let found = run(QualityTool::Phpstan, &root, &stan);
    assert!(
        rules(&found).contains(&(7, "return.type".into())),
        "{found:?}"
    );
    std::fs::remove_file(root.join("phpstan.neon.dist")).unwrap();

    let order = root.join("src/Domain/Order.php");
    let rector = analyze(
        QualityTool::Rector,
        &ToolConfig::for_tool(QualityTool::Rector),
        &root,
        std::slice::from_ref(&order),
        &PathInterpreter,
        true,
    )
    .unwrap();
    assert_eq!(rector.len(), 1, "{rector:?}");
    assert_eq!(rector[0].path, order);
    // `$lines = array();` is line 11 (the hunk starts at line 8).
    assert_eq!(rector[0].line, 11, "{rector:?}");
    assert_eq!(rector[0].rule, "LongArrayToShortArrayRector");
    assert!(rector[0].message.contains("+        $lines = [];"));

    let deptrac = analyze(
        QualityTool::Deptrac,
        &ToolConfig::for_tool(QualityTool::Deptrac),
        &root,
        std::slice::from_ref(&order),
        &PathInterpreter,
        true,
    )
    .unwrap();
    // `totals(Database $db)` (line 9) and `first(Database $db)` (line 18).
    assert_eq!(
        deptrac
            .iter()
            .map(|f| (f.path.clone(), f.line))
            .collect::<Vec<_>>(),
        vec![(order.clone(), 9), (order, 18)],
        "{deptrac:?}"
    );
    assert!(deptrac.iter().all(|f| f.severity == FindingSeverity::Error));
    assert!(deptrac[0]
        .message
        .contains("must not depend on App\\Infrastructure\\Database"));
}

/// Project-wide Rector preview: one dry run, a diff per file; applying the
/// selected file changes only that file, and the next preview omits it.
#[test]
fn rector_project_preview_applies_selected_files() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let config = ToolConfig::for_tool(QualityTool::Rector);
    let cancel = rustphp_core::CancellationToken::new();
    let preview = rector_preview(&config, &root, &PathInterpreter, true, &cancel).unwrap();
    let mut files: Vec<PathBuf> = preview.diffs.iter().map(|d| d.path.clone()).collect();
    files.sort();
    let order = root.join("src/Domain/Order.php");
    let database = root.join("src/Infrastructure/Database.php");
    assert_eq!(files, vec![order.clone(), database.clone()], "{preview:?}");
    assert!(preview.errors.is_empty(), "{:?}", preview.errors);
    let before = std::fs::read_to_string(&order).unwrap();
    let selected = preview.diffs.iter().find(|d| d.path == database).unwrap();
    assert_eq!(selected.rectors, vec!["LongArrayToShortArrayRector"]);
    apply_rector_diff(selected).unwrap();
    assert!(std::fs::read_to_string(&database)
        .unwrap()
        .contains("return [1, 2, 3];"));
    assert_eq!(std::fs::read_to_string(&order).unwrap(), before);
    // Applying the same (stale) diff again is refused.
    assert!(apply_rector_diff(selected)
        .unwrap_err()
        .contains("changed since the preview"));
    let again = rector_preview(&config, &root, &PathInterpreter, true, &cancel).unwrap();
    assert_eq!(
        again
            .diffs
            .iter()
            .map(|d| d.path.clone())
            .collect::<Vec<_>>(),
        vec![order]
    );
    // Without rector.php there is nothing to preview.
    std::fs::remove_file(root.join("rector.php")).unwrap();
    assert!(
        rector_preview(&config, &root, &PathInterpreter, true, &cancel)
            .unwrap_err()
            .contains("rector.php")
    );
}

/// The suppression quick-fix of PHP_CodeSniffer, Psalm and PHP Mess Detector
/// (`phpcs:ignore`, `@psalm-suppress`, `@SuppressWarnings(PHPMD.Rule)`)
/// silences exactly the suppressed finding in a real run.
#[test]
fn suppression_quick_fixes_silence_real_findings() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let file = root.join("src/Sample.php");
    let cases: [(QualityTool, &str); 3] = [
        (
            QualityTool::Phpcs,
            "PSR1.Methods.CamelCapsMethodName.NotCamelCaps",
        ),
        (QualityTool::Psalm, "InvalidReturnStatement"),
        (QualityTool::Phpmd, "ShortVariable"),
    ];
    for (tool, rule) in cases {
        std::fs::write(&file, SAMPLE).unwrap();
        let config = ToolConfig::for_tool(tool);
        let before = run(tool, &root, &config);
        let finding = before
            .iter()
            .find(|f| f.rule == rule)
            .unwrap_or_else(|| panic!("{}: no {rule} in {before:?}", tool.label()));
        let suppressed = apply(SAMPLE, finding);
        std::fs::write(&file, &suppressed).unwrap();
        let after = run(tool, &root, &config);
        let count = |findings: &[Finding]| findings.iter().filter(|f| f.rule == rule).count();
        assert!(
            count(&after) < count(&before),
            "{}: {rule} still reported after\n{suppressed}\n{after:?}",
            tool.label()
        );
        // Other findings remain.
        assert!(!after.is_empty(), "{}", tool.label());
    }
}

/// Batch Inspect Code: each analyser over the whole `src` tree reports
/// problems in several files with absolute paths.
#[test]
fn batch_analysis_over_the_source_tree() {
    let Some((_dir, root)) = project() else {
        return;
    };
    let src = root.join("src");
    for tool in [
        QualityTool::Phpcs,
        QualityTool::PhpCsFixer,
        QualityTool::Phpstan,
        QualityTool::Psalm,
        QualityTool::Phpmd,
        QualityTool::Pint,
        QualityTool::Rector,
    ] {
        let mut config = ToolConfig::for_tool(tool);
        config.level = "8".into();
        let findings = analyze(
            tool,
            &config,
            &root,
            std::slice::from_ref(&src),
            &PathInterpreter,
            true,
        )
        .unwrap_or_else(|error| panic!("{}: {error}", tool.label()));
        let mut files: Vec<&PathBuf> = findings.iter().map(|f| &f.path).collect();
        files.sort();
        files.dedup();
        assert!(files.len() >= 2, "{}: {findings:?}", tool.label());
        assert!(
            files.iter().all(|f| f.starts_with(&src) && f.is_file()),
            "{}: {files:?}",
            tool.label()
        );
    }
}
