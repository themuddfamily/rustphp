//! Real Codeception, Behat, PHPSpec and Infection runs through [`TestRun`]
//! (JUnit / Infection reports), with reruns of failed tests by id.
//!
//! The project is `tests/fixtures/php/frameworks` with its Composer
//! dependencies installed; set `RUSTPHP_PHP_FRAMEWORKS_PROJECT` (default
//! `/tmp/rustpy-work/tmp/p7fx`). Without it the tests skip.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_test::php::{CoverageDriver, PhpTestOptions};
use rustphp_test::{Framework, Outcome, Summary, TestEvent, TestRun, TestRunOptions};

fn project() -> Option<PathBuf> {
    let dir = std::env::var_os("RUSTPHP_PHP_FRAMEWORKS_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p7fx"));
    ["codecept", "behat", "phpspec", "infection"]
        .iter()
        .all(|tool| dir.join("vendor/bin").join(tool).is_file())
        .then_some(dir)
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
    while run.is_running() && start.elapsed() < Duration::from_secs(300) {
        events.extend(run.poll());
        std::thread::sleep(Duration::from_millis(30));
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

const CEST: &str = "tests/Unit/CalcCest.php::Tests\\Unit\\CalcCest";

#[test]
fn codeception_cests_units_rerun_and_coverage() {
    let Some(root) = project() else { return };
    let (results, summary, events) = run(Framework::Codeception, &root, &["tests/Unit"], None);
    assert!(
        results.contains(&(format!("{CEST}::addsNumbers"), Outcome::Passed)),
        "{events:?}"
    );
    assert!(results.contains(&(format!("{CEST}::failsOnPurpose"), Outcome::Failed)));
    assert!(results.contains(&(format!("{CEST}::skipped"), Outcome::Skipped)));
    assert!(results.contains(&(
        "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest::testPositive".into(),
        Outcome::Passed
    )));
    assert_eq!(summary.failed, 1);
    let failed = format!("{CEST}::failsOnPurpose");
    let (rerun, _, _) = run(Framework::Codeception, &root, &[&failed], None);
    assert_eq!(rerun, [(failed.clone(), Outcome::Failed)]);
    let passed = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest::testPositive";
    let (two, _, _) = run(Framework::Codeception, &root, &[&failed, passed], None);
    assert_eq!(two.len(), 2, "{two:?}");
    // Coverage through Xdebug into Clover.
    let dir = tempfile::tempdir().unwrap();
    let clover = dir.path().join("clover.xml");
    let options = PhpTestOptions {
        coverage: Some(CoverageDriver::Xdebug),
        coverage_file: Some(clover.clone()),
        ..Default::default()
    };
    run(Framework::Codeception, &root, &[passed], Some(options));
    let text = std::fs::read_to_string(&clover).expect("Codeception wrote Clover");
    assert!(text.contains("Calc.php"), "{text}");
}

#[test]
fn behat_scenarios_outline_rows_and_reruns() {
    let Some(root) = project() else { return };
    let feature = "features/calc.feature::Calculator";
    let (results, _, events) = run(Framework::Behat, &root, &["features"], None);
    assert_eq!(
        results,
        [
            (format!("{feature}::Adding two numbers"), Outcome::Passed),
            (format!("{feature}::A wrong expectation"), Outcome::Failed),
            (format!("{feature}::Undefined step"), Outcome::Error),
            (format!("{feature}::Many sums #1"), Outcome::Passed),
            (format!("{feature}::Many sums #2"), Outcome::Failed),
        ],
        "{events:?}"
    );
    // The tree knows where each scenario is.
    assert!(events.iter().any(|e| matches!(e, TestEvent::Collected { id, line: Some(11), .. } if id.ends_with("A wrong expectation"))));
    let row = format!("{feature}::Many sums #2");
    let (one, _, _) = run(Framework::Behat, &root, &[&row], None);
    assert_eq!(one, [(row, Outcome::Failed)]);
    let a = format!("{feature}::Adding two numbers");
    let b = format!("{feature}::A wrong expectation");
    let (two, _, _) = run(Framework::Behat, &root, &[&a, &b], None);
    assert_eq!(two, [(a, Outcome::Passed), (b, Outcome::Failed)]);
}

#[test]
fn phpspec_examples_and_rerun() {
    let Some(root) = project() else { return };
    let spec = "spec/App/CalcSpec.php::spec\\App\\CalcSpec";
    let (results, _, events) = run(Framework::PhpSpec, &root, &["spec"], None);
    assert_eq!(
        results,
        [
            (format!("{spec}::it_is_initializable"), Outcome::Passed),
            (format!("{spec}::it_adds_numbers"), Outcome::Passed),
            (format!("{spec}::it_fails_on_purpose"), Outcome::Failed),
            (format!("{spec}::it_is_pending"), Outcome::Skipped),
        ],
        "{events:?}"
    );
    let failed = format!("{spec}::it_fails_on_purpose");
    let (rerun, _, _) = run(Framework::PhpSpec, &root, &[&failed], None);
    assert_eq!(rerun, [(failed, Outcome::Failed)]);
}

#[test]
fn infection_reports_escaped_mutants_and_msi() {
    let Some(root) = project() else { return };
    let (results, summary, events) = run(Framework::Infection, &root, &[], None);
    assert_eq!(
        results,
        [(
            "src/Calc.php::Escaped mutants::GreaterThan (line 13) #1".to_string(),
            Outcome::Failed
        )],
        "{events:?}"
    );
    assert_eq!((summary.passed, summary.failed), (4, 1));
    assert!(events.iter().any(|e| matches!(e, TestEvent::Output(line, _) if line.contains("Mutation Score Indicator (MSI): 80%"))));
    assert!(root.join(".rustphp/infection-report.html").is_file());
}
