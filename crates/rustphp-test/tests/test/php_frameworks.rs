//! Real Codeception, Behat, PHPSpec and Infection runs through [`TestRun`]
//! (JUnit / Infection reports): static discovery of the real test files,
//! results and failure locations in the tree, reruns of failed tests by id,
//! Codeception Xdebug coverage, Behat `behat.yml` profile selection and the
//! Create Test templates.
//!
//! Each framework has its own Composer project under
//! `RUSTPHP_PHP_TESTFX` (default `/root/.local/share/rustphp-tools/testfx`):
//! `codeception/`, `behat/`, `phpspec/` and `infection/`, built from the
//! sources in `tests/fixtures/php/testfx/<name>` with `composer install`.
//! A test skips when its project (`vendor/bin/<tool>`) is missing.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_test::php::related::{NewTest, TestFlavour};
use rustphp_test::php::{discover_php_file, framework_for_file, CoverageDriver, PhpTestOptions};
use rustphp_test::{Framework, Outcome, Summary, TestEvent, TestKind, TestRun, TestRunOptions};

fn project(name: &str, tool: &str) -> Option<PathBuf> {
    let base = std::env::var_os("RUSTPHP_PHP_TESTFX")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root/.local/share/rustphp-tools/testfx"));
    let dir = base.join(name);
    dir.join("vendor/bin")
        .join(tool)
        .is_file()
        .then_some(dir)
        .or_else(|| {
            eprintln!("no {name} fixture project ({tool} missing); skipping");
            None
        })
}

type Outcomes = Vec<(String, Outcome)>;

fn run(
    framework: Framework,
    root: &Path,
    targets: &[&str],
    php: Option<PhpTestOptions>,
) -> (Outcomes, Summary, Vec<TestEvent>, String) {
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
    let command_line = run.command_line.clone();
    let mut events = Vec::new();
    let start = Instant::now();
    while run.is_running() && start.elapsed() < Duration::from_secs(180) {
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
    (results, summary, events, command_line)
}

/// The line the tree recorded for the result `id`.
fn collected_line(events: &[TestEvent], suffix: &str) -> Option<usize> {
    events.iter().find_map(|e| match e {
        TestEvent::Collected { id, line, .. } if id.ends_with(suffix) => *line,
        _ => None,
    })
}

fn traceback(events: &[TestEvent], suffix: &str) -> String {
    events
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.id.ends_with(suffix) => Some(r.traceback.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Static discovery (what the gutter and the tree show before a run) of one file.
fn discovered(root: &Path, rel: &str) -> Vec<(String, TestKind, usize)> {
    let path = root.join(rel);
    let source = std::fs::read_to_string(&path).unwrap();
    let item = discover_php_file(root, &path, &source).expect("the file has tests");
    item.walk()
        .iter()
        .skip(1)
        .map(|i| (i.id.clone(), i.kind, i.line))
        .collect()
}

const CEST: &str = "tests/Unit/CalcCest.php::Tests\\Unit\\CalcCest";
const UNIT: &str = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest";

#[test]
fn codeception_discovery_runs_rerun_and_coverage() {
    let Some(root) = project("codeception", "codecept") else {
        return;
    };
    // Discovery + gutter: the Cest's public methods and the Unit class's tests.
    let cest = root.join("tests/Unit/CalcCest.php");
    let source = std::fs::read_to_string(&cest).unwrap();
    assert_eq!(
        framework_for_file(&root, &cest, &source),
        Framework::Codeception
    );
    assert_eq!(
        discovered(&root, "tests/Unit/CalcCest.php"),
        [
            (CEST.to_string(), TestKind::Class, 10),
            (format!("{CEST}::addsNumbers"), TestKind::Function, 12),
            (
                format!("{CEST}::divisionByZeroErrors"),
                TestKind::Function,
                17
            ),
            (format!("{CEST}::failsOnPurpose"), TestKind::Function, 22),
        ]
    );
    let unit = root.join("tests/Unit/CalcTest.php");
    let source = std::fs::read_to_string(&unit).unwrap();
    assert_eq!(
        framework_for_file(&root, &unit, &source),
        Framework::Codeception
    );
    assert_eq!(
        discovered(&root, "tests/Unit/CalcTest.php")
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<Vec<_>>(),
        [
            UNIT,
            &format!("{UNIT}::testAddPasses"),
            &format!("{UNIT}::testAddFails"),
            &format!("{UNIT}::testSkipped"),
        ]
    );
    // The whole suite directory into the tree.
    let (results, summary, events, _) = run(Framework::Codeception, &root, &["tests/Unit"], None);
    assert_eq!(
        results,
        [
            (format!("{CEST}::addsNumbers"), Outcome::Passed),
            (format!("{CEST}::divisionByZeroErrors"), Outcome::Error),
            (format!("{CEST}::failsOnPurpose"), Outcome::Failed),
            (format!("{UNIT}::testAddPasses"), Outcome::Passed),
            (format!("{UNIT}::testAddFails"), Outcome::Failed),
            (format!("{UNIT}::testSkipped"), Outcome::Skipped),
        ],
        "{events:?}"
    );
    assert_eq!(
        (
            summary.passed,
            summary.failed,
            summary.errors,
            summary.skipped
        ),
        (2, 2, 1, 1)
    );
    // Failure locations: the report's trace names the test file and line.
    let trace = traceback(&events, "::failsOnPurpose");
    assert!(trace.contains("tests/Unit/CalcCest.php:24"), "{trace}");
    let trace = traceback(&events, "::testAddFails");
    assert!(trace.contains("tests/Unit/CalcTest.php:19"), "{trace}");
    assert!(events.iter().any(
        |e| matches!(e, TestEvent::Collected { id, path: Some(p), .. } if id.ends_with("::testAddFails") && p == &unit)
    ));
    // Rerun failed: one test (`file:method`), then two across classes (`--filter`).
    let failed = format!("{CEST}::failsOnPurpose");
    let (rerun, _, _, command) = run(Framework::Codeception, &root, &[&failed], None);
    assert_eq!(rerun, [(failed.clone(), Outcome::Failed)]);
    assert!(
        command.contains("tests/Unit/CalcCest.php:failsOnPurpose"),
        "{command}"
    );
    let other = format!("{UNIT}::testAddFails");
    let (two, _, _, command) = run(Framework::Codeception, &root, &[&failed, &other], None);
    assert_eq!(
        two,
        [(failed, Outcome::Failed), (other, Outcome::Failed)],
        "{command}"
    );
    assert!(
        command.contains("--filter=/(failsOnPurpose|testAddFails)$/"),
        "{command}"
    );
    // Coverage through Xdebug into Clover.
    let dir = tempfile::tempdir().unwrap();
    let clover = dir.path().join("clover.xml");
    let options = PhpTestOptions {
        coverage: Some(CoverageDriver::Xdebug),
        coverage_file: Some(clover.clone()),
        ..Default::default()
    };
    let passed = format!("{CEST}::addsNumbers");
    let (results, _, _, command) = run(Framework::Codeception, &root, &[&passed], Some(options));
    assert_eq!(results, [(passed, Outcome::Passed)], "{command}");
    let text = std::fs::read_to_string(&clover).expect("Codeception wrote Clover");
    assert!(text.contains("src/Calc.php"), "{text}");
    let report = rustphp_run::coverage_clover::load_clover_xml(&text, &root).unwrap();
    let calc = report
        .files
        .iter()
        .find(|f| f.path.ends_with("src/Calc.php"))
        .expect("Calc.php is in the Clover report");
    assert!(calc.executed.contains(&11), "{calc:?}");
    assert!(calc.missing.contains(&16), "{calc:?}");
    // Create Test: the Cest template.
    let subject = root.join("src/Calc.php");
    let source = std::fs::read_to_string(&subject).unwrap();
    let new = NewTest::for_subject(&root, &subject, &source, TestFlavour::Cest);
    assert_eq!(new.file(), root.join("tests/Unit/CalcCest.php"));
    let generated = new.source();
    assert!(generated.contains("class CalcCest"), "{generated}");
    assert!(generated.contains("UnitTester $I"), "{generated}");
    assert!(
        generated.contains("public function addWorks(UnitTester $I)"),
        "{generated}"
    );
}

const FEATURE: &str = "features/calc.feature::Calculator";

#[test]
fn behat_scenarios_outline_rows_reruns_and_profiles() {
    let Some(root) = project("behat", "behat") else {
        return;
    };
    let feature = root.join("features/calc.feature");
    assert_eq!(framework_for_file(&root, &feature, ""), Framework::Behat);
    // `behat.yml` profiles are discovered statically for the run configuration.
    let discovery = rustphp_test::php::behat::discover(&root, "", &Default::default());
    assert_eq!(
        discovery.profiles.keys().cloned().collect::<Vec<_>>(),
        ["ci", "default"],
        "{:?}",
        discovery.unknown
    );
    assert_eq!(discovery.suites("ci"), ["default"]);
    let (results, summary, events, _) = run(Framework::Behat, &root, &["features"], None);
    assert_eq!(
        results,
        [
            (format!("{FEATURE}::Adding two numbers"), Outcome::Passed),
            (format!("{FEATURE}::A wrong sum"), Outcome::Failed),
            (format!("{FEATURE}::An undefined step"), Outcome::Error),
            (format!("{FEATURE}::Many sums #1"), Outcome::Passed),
            (format!("{FEATURE}::Many sums #2"), Outcome::Failed),
            (format!("{FEATURE}::Many sums #3"), Outcome::Passed),
        ],
        "{events:?}"
    );
    assert_eq!((summary.passed, summary.failed, summary.errors), (3, 2, 1));
    // The tree knows where each scenario (and outline row) is.
    assert_eq!(collected_line(&events, "::A wrong sum"), Some(11));
    assert_eq!(collected_line(&events, "::An undefined step"), Some(16));
    assert_eq!(collected_line(&events, "::Many sums #2"), Some(28));
    let trace = traceback(&events, "::A wrong sum");
    assert_eq!(trace, format!("{}:11", feature.display()));
    // Rerun: one outline row, then two failed scenarios by name.
    let row = format!("{FEATURE}::Many sums #2");
    let (one, _, _, command) = run(Framework::Behat, &root, &[&row], None);
    assert_eq!(one, [(row, Outcome::Failed)], "{command}");
    assert!(command.contains("features/calc.feature:28"), "{command}");
    let a = format!("{FEATURE}::A wrong sum");
    let b = format!("{FEATURE}::Many sums #2");
    let (two, _, _, command) = run(Framework::Behat, &root, &[&a, &b], None);
    // `--name` selects scenarios by name, so the whole outline reruns.
    assert!(
        command.contains("--name=/^(A wrong sum|Many sums)$/"),
        "{command}"
    );
    assert_eq!(
        two,
        [
            (a, Outcome::Failed),
            (format!("{FEATURE}::Many sums #1"), Outcome::Passed),
            (b, Outcome::Failed),
            (format!("{FEATURE}::Many sums #3"), Outcome::Passed),
        ],
        "{command}"
    );
    // Profile selection from the run configuration: `--profile ci` adds the
    // CI feature and its context; the default profile does not know it.
    let options = PhpTestOptions {
        behat_profile: "ci".into(),
        ..Default::default()
    };
    let (results, _, _, command) = run(Framework::Behat, &root, &[], Some(options));
    assert!(command.contains("--profile ci"), "{command}");
    assert!(
        results.contains(&(
            "features/ci.feature::CI only::Running under the CI profile".into(),
            Outcome::Passed
        )),
        "{results:?}"
    );
    assert_eq!(results.len(), 7, "{results:?}");
    // The default profile's suite does not include the CI feature: Behat
    // finds no specifications and the run reports that instead of results.
    let (results, _, events, command) =
        run(Framework::Behat, &root, &["features/ci.feature"], None);
    assert!(!command.contains("--profile"), "{command}");
    assert!(results.is_empty(), "{results:?}");
    assert!(
        events.iter().any(
            |e| matches!(e, TestEvent::Failed(message) if message.contains("without a report"))
        ),
        "{events:?}"
    );
}

const SPEC: &str = "spec/App/CalcSpec.php::spec\\App\\CalcSpec";

#[test]
fn phpspec_discovery_examples_rerun_and_template() {
    let Some(root) = project("phpspec", "phpspec") else {
        return;
    };
    let spec = root.join("spec/App/CalcSpec.php");
    let source = std::fs::read_to_string(&spec).unwrap();
    assert_eq!(
        framework_for_file(&root, &spec, &source),
        Framework::PhpSpec
    );
    assert_eq!(
        discovered(&root, "spec/App/CalcSpec.php"),
        [
            (SPEC.to_string(), TestKind::Class, 10),
            (
                format!("{SPEC}::it_is_initializable"),
                TestKind::Function,
                12
            ),
            (format!("{SPEC}::it_adds_numbers"), TestKind::Function, 17),
            (
                format!("{SPEC}::it_fails_on_a_wrong_sum"),
                TestKind::Function,
                22
            ),
            (
                format!("{SPEC}::it_errors_on_division_by_zero"),
                TestKind::Function,
                27
            ),
            (format!("{SPEC}::it_is_pending"), TestKind::Function, 32),
        ]
    );
    let (results, summary, events, _) = run(Framework::PhpSpec, &root, &["spec"], None);
    assert_eq!(
        results,
        [
            (format!("{SPEC}::it_is_initializable"), Outcome::Passed),
            (format!("{SPEC}::it_adds_numbers"), Outcome::Passed),
            (format!("{SPEC}::it_fails_on_a_wrong_sum"), Outcome::Failed),
            (
                format!("{SPEC}::it_errors_on_division_by_zero"),
                Outcome::Skipped
            ),
            (format!("{SPEC}::it_is_pending"), Outcome::Skipped),
        ],
        "{events:?}"
    );
    assert_eq!((summary.passed, summary.failed, summary.skipped), (2, 1, 2));
    assert_eq!(
        collected_line(&events, "::it_fails_on_a_wrong_sum"),
        Some(22)
    );
    let trace = traceback(&events, "::it_fails_on_a_wrong_sum");
    assert_eq!(trace, format!("{}:24", spec.display()), "{events:?}");
    let failed = format!("{SPEC}::it_fails_on_a_wrong_sum");
    let (rerun, _, _, command) = run(Framework::PhpSpec, &root, &[&failed], None);
    assert_eq!(rerun, [(failed, Outcome::Failed)], "{command}");
    assert!(command.contains("spec/App/CalcSpec.php:22"), "{command}");
    // Spec ↔ class navigation and the spec template.
    let subject = root.join("src/Calc.php");
    assert_eq!(
        rustphp_test::php::related::test_candidates(&root, &subject),
        std::slice::from_ref(&spec)
    );
    assert_eq!(
        rustphp_test::php::related::subject_candidates(&root, &spec),
        std::slice::from_ref(&subject)
    );
    let source = std::fs::read_to_string(&subject).unwrap();
    let new = NewTest::for_subject(&root, &subject, &source, TestFlavour::Spec);
    assert_eq!(new.file(), spec);
    let generated = new.source();
    assert!(generated.contains("namespace spec\\App;"), "{generated}");
    assert!(
        generated.contains("class CalcSpec extends ObjectBehavior"),
        "{generated}"
    );
    assert!(
        generated.contains("function it_is_initializable()"),
        "{generated}"
    );
}

#[test]
fn infection_reports_escaped_mutants_and_msi() {
    let Some(root) = project("infection", "infection") else {
        return;
    };
    // A private configuration: the fixture's `tmpDir` is shared by every run
    // on the machine (concurrent runs overwrote each other's mutants and
    // coverage), and Infection's default per-mutant timeout turned a mutant
    // that was merely slow on a loaded machine into a timed-out one. Paths are
    // absolute because Infection resolves them against the configuration file.
    let private = tempfile::tempdir().unwrap();
    let configuration = private.path().join("infection.json5");
    std::fs::write(
        &configuration,
        serde_json::json!({
            "source": { "directories": [root.join("src")] },
            "logs": { "text": "/dev/null" },
            "mutators": { "@default": true },
            "tmpDir": private.path().join("infection-tmp"),
            "timeout": 300,
            "phpUnit": { "configDir": root },
        })
        .to_string(),
    )
    .unwrap();
    let options = PhpTestOptions {
        configuration: Some(configuration),
        ..Default::default()
    };
    let (results, summary, events, command) =
        run(Framework::Infection, &root, &[], Some(options));
    assert!(command.contains("--configuration="), "{command}");
    assert_eq!(
        results,
        [(
            "src/Calc.php::Escaped mutants::GreaterThan (line 16) #1".to_string(),
            Outcome::Failed
        )],
        "{events:?}\n{command}"
    );
    assert_eq!(collected_line(&events, "(line 16) #1"), Some(16));
    assert_eq!(
        traceback(&events, "(line 16) #1"),
        format!("{}:16", root.join("src/Calc.php").display())
    );
    assert_eq!((summary.passed, summary.failed), (4, 1));
    assert!(events.iter().any(|e| matches!(e, TestEvent::Output(line, _) if line.contains("Mutation Score Indicator (MSI): 80%"))));
    assert!(root.join(".rustphp/infection-report.html").is_file());
}
