//! Real PHPUnit and Pest runs through [`TestRun`] (TeamCity output), rerun of
//! failed tests by id, and Xdebug coverage into Clover XML.
//!
//! The project is `tests/fixtures/php/project` with its Composer dependencies
//! installed (`composer install`); point `RUSTPHP_PHP_TEST_PROJECT` at such a
//! copy (default `/tmp/rustpy-work/tmp/p3fx`). Without it the tests skip.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_test::php::{CoverageDriver, PhpTestOptions};
use rustphp_test::{Framework, Outcome, Summary, TestEvent, TestRun, TestRunOptions};

fn project() -> Option<PathBuf> {
    let dir = std::env::var_os("RUSTPHP_PHP_TEST_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p3fx"));
    (dir.join("vendor/bin/phpunit").is_file() && dir.join("vendor/bin/pest").is_file())
        .then_some(dir)
        .or_else(|| {
            eprintln!("no PHPUnit/Pest fixture project; skipping");
            None
        })
}

fn run(
    framework: Framework,
    root: &Path,
    targets: &[&str],
    php: Option<PhpTestOptions>,
) -> (Vec<(String, Outcome)>, Summary, Vec<TestEvent>) {
    let options = TestRunOptions {
        php,
        ..Default::default()
    };
    let targets: Vec<String> = targets.iter().map(|t| t.to_string()).collect();
    let mut run = TestRun::start_with(
        1,
        framework,
        Path::new("php"),
        root,
        &targets,
        &[],
        &options,
    )
    .expect("the run starts");
    let mut events = Vec::new();
    let start = Instant::now();
    while run.is_running() && start.elapsed() < Duration::from_secs(120) {
        events.extend(run.poll());
        std::thread::sleep(Duration::from_millis(20));
    }
    events.extend(run.poll());
    let results = events
        .iter()
        .filter_map(|e| match e {
            TestEvent::Result(r) => Some((r.id.clone(), r.outcome)),
            _ => None,
        })
        .collect();
    let summary = events
        .iter()
        .find_map(|e| match e {
            TestEvent::Done(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no summary: {events:?}"));
    (results, summary, events)
}

const CLASS: &str = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest";

#[test]
fn phpunit_pass_fail_skip_error_and_data_sets() {
    let Some(root) = project() else { return };
    let (results, summary, events) = run(Framework::PhpUnit, &root, &["tests/Unit"], None);
    assert_eq!(
        results,
        [
            (format!("{CLASS}::testAddPasses"), Outcome::Passed),
            (format!("{CLASS}::testAddFails"), Outcome::Failed),
            (format!("{CLASS}::testSkipped"), Outcome::Skipped),
            (format!("{CLASS}::testError"), Outcome::Error),
            (
                format!("{CLASS}::testSums[\"one plus one\"]"),
                Outcome::Passed
            ),
            (
                format!("{CLASS}::testSums[\"two plus two\"]"),
                Outcome::Failed
            ),
        ],
        "{events:?}"
    );
    assert!(summary.exit_code.is_some_and(|code| code != 0));
    // Rerun failed tests by id: only those run.
    let failed: Vec<&str> = results
        .iter()
        .filter(|(_, outcome)| outcome.is_problem())
        .map(|(id, _)| id.as_str())
        .collect();
    let (rerun, _, _) = run(Framework::PhpUnit, &root, &failed, None);
    assert_eq!(
        rerun.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        failed
    );
    // A group and one data set.
    let options = PhpTestOptions {
        groups: vec!["slow".into()],
        ..Default::default()
    };
    let (group, _, _) = run(Framework::PhpUnit, &root, &["tests/Unit"], Some(options));
    assert_eq!(group, [(format!("{CLASS}::testAddFails"), Outcome::Failed)]);
    let one = format!("{CLASS}::testSums[\"one plus one\"]");
    let (data_set, summary, _) = run(Framework::PhpUnit, &root, &[&one], None);
    assert_eq!(data_set, [(one, Outcome::Passed)]);
    assert!(summary.is_success());
}

#[test]
fn pest_tests_describe_blocks_and_datasets() {
    let Some(root) = project() else { return };
    let file = "tests/Pest/CalcPestTest.php";
    let (results, _, events) = run(Framework::Pest, &root, &[file], None);
    assert_eq!(
        results,
        [
            (format!("{file}::it adds numbers"), Outcome::Passed),
            (format!("{file}::fails on purpose"), Outcome::Failed),
            (format!("{file}::division::it divides"), Outcome::Passed),
            (format!("{file}::division::it is skipped"), Outcome::Skipped),
            (
                format!("{file}::it sums with dataset[\"(1, 1)\"]"),
                Outcome::Passed
            ),
            (
                format!("{file}::it sums with dataset[\"(0, 0)\"]"),
                Outcome::Failed
            ),
        ],
        "{events:?}"
    );
    // Rerun failed (a plain test and one dataset row), then a describe group.
    let failed = [
        format!("{file}::fails on purpose"),
        format!("{file}::it sums with dataset[\"(0, 0)\"]"),
    ];
    let failed: Vec<&str> = failed.iter().map(String::as_str).collect();
    let (rerun, _, _) = run(Framework::Pest, &root, &failed, None);
    assert_eq!(
        rerun.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        failed
    );
    let group = format!("{file}::division");
    let (inside, _, _) = run(Framework::Pest, &root, &[&group], None);
    assert_eq!(
        inside.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        [
            format!("{file}::division::it divides"),
            format!("{file}::division::it is skipped")
        ]
    );
}

#[test]
fn xdebug_coverage_writes_clover() {
    let Some(root) = project() else { return };
    let dir = tempfile::tempdir().unwrap();
    let clover = dir.path().join("clover.xml");
    let options = PhpTestOptions {
        coverage: Some(CoverageDriver::Xdebug),
        coverage_file: Some(clover.clone()),
        ..Default::default()
    };
    let target = format!("{CLASS}::testAddPasses");
    let (results, _, events) = run(Framework::PhpUnit, &root, &[&target], Some(options));
    assert_eq!(results, [(target, Outcome::Passed)], "{events:?}");
    let report = rustphp_run::coverage_clover::load_clover_xml(
        &std::fs::read_to_string(&clover).expect("clover written"),
        &root,
    )
    .unwrap();
    let calc = report
        .files
        .iter()
        .find(|f| f.path.ends_with("src/Calc.php"))
        .expect("Calc.php measured");
    assert_eq!(calc.executed, [8], "add() ran");
    assert!(calc.missing.contains(&13), "div() did not");
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "App\\Calc::add" && s.covered == 1));
}

/// ParaTest (`parallel`): the same results as PHPUnit, reported through
/// ParaTest's TeamCity output.
#[test]
fn paratest_runs_in_parallel_with_the_same_results() {
    let Some(root) = project() else { return };
    if !root.join("vendor/bin/paratest").is_file() {
        eprintln!("no ParaTest; skipping");
        return;
    }
    let options = PhpTestOptions {
        parallel: true,
        ..Default::default()
    };
    let (results, summary, events) = run(Framework::PhpUnit, &root, &["tests/Unit"], Some(options));
    let mut outcomes: Vec<(String, Outcome)> = results;
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));
    let passed = outcomes
        .iter()
        .filter(|(_, o)| *o == Outcome::Passed)
        .count();
    let failed = outcomes.iter().filter(|(_, o)| o.is_problem()).count();
    assert_eq!(passed, 2, "{events:?}");
    assert_eq!(failed, 3, "{events:?}");
    assert!(summary.exit_code.is_some_and(|code| code != 0));
}
