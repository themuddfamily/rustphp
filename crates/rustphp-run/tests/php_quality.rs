//! Real runs of PHP_CodeSniffer, PHP CS Fixer, PHPStan, Psalm, PHPMD and Pint
//! on a Composer fixture project (`RUSTPHP_PHP_QUALITY_PROJECT`, default
//! `/tmp/rustpy-work/tmp/p5qt`, with the tools in `vendor/bin` and a
//! `psalm.xml`); skipped when it is missing.
use std::path::{Path, PathBuf};

use rustphp_run::php::quality::{
    analyze, baseline_command, fix_file, format_text, suppression_fix, Finding, QualityTool,
    ToolConfig,
};
use rustphp_run::php::PathInterpreter;

const SAMPLE: &str = include_str!("fixtures/php_quality/Sample.php");

fn project() -> Option<(tempfile::TempDir, PathBuf)> {
    let fixture = std::env::var_os("RUSTPHP_PHP_QUALITY_PROJECT")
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
    std::os::unix::fs::symlink(fixture.join("vendor"), root.join("vendor")).unwrap();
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
