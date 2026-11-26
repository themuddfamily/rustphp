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

/// PCOV (loaded for the system PHP): Clover XML with line, class and method
/// coverage; the extension is not loaded a second time, and the `Auto`
/// driver resolves to PCOV ahead of Xdebug.
#[test]
fn pcov_coverage_writes_clover_and_auto_prefers_it() {
    let Some(root) = project() else { return };
    let pcov_loaded = std::process::Command::new("php")
        .args(["-r", "echo extension_loaded('pcov') ? 'yes' : 'no';"])
        .output()
        .map(|o| o.stdout == b"yes")
        .unwrap_or(false);
    if !pcov_loaded {
        eprintln!("PCOV is not loaded; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for driver in [CoverageDriver::Pcov, CoverageDriver::Auto] {
        let clover = dir.path().join(format!("{driver:?}.xml"));
        let options = TestRunOptions {
            php: Some(PhpTestOptions {
                coverage: Some(driver),
                coverage_file: Some(clover.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let target = format!("{CLASS}::testAddPasses");
        let mut run = TestRun::start_with(
            1,
            Framework::PhpUnit,
            Path::new("php"),
            &root,
            std::slice::from_ref(&target),
            &[],
            &options,
        )
        .expect("the run starts");
        assert!(
            run.command_line.contains("-dpcov.enabled=1")
                && run
                    .command_line
                    .contains(&format!("-dpcov.directory={}", root.display())),
            "{driver:?}: {}",
            run.command_line
        );
        assert!(
            !run.command_line.contains("-dextension=pcov") && !run.command_line.contains("xdebug"),
            "{driver:?}: {}",
            run.command_line
        );
        let mut events = Vec::new();
        let start = Instant::now();
        while run.is_running() && start.elapsed() < Duration::from_secs(120) {
            events.extend(run.poll());
            std::thread::sleep(Duration::from_millis(20));
        }
        events.extend(run.poll());
        assert!(
            events.iter().any(|e| matches!(e, TestEvent::Result(r) if r.id == target && r.outcome == Outcome::Passed)),
            "{events:?}"
        );
        assert!(
            !events.iter().any(
                |e| matches!(e, TestEvent::Output(line, _) if line.contains("already loaded"))
            ),
            "{events:?}"
        );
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
        assert_eq!(calc.missing, [13, 14, 16], "div() did not");
        let symbols: Vec<(&str, &str, usize, usize)> = report
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.covered, s.statements))
            .collect();
        assert_eq!(
            symbols,
            [
                ("App\\Calc", "class", 1, 4),
                ("App\\Calc::add", "method", 1, 1),
                ("App\\Calc::div", "method", 0, 3),
            ]
        );
        assert!((report.total_percent - 25.0).abs() < 0.01);
    }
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

/// The PHPUnit version-matrix projects (`composer require --dev
/// phpunit/phpunit:^9` / `^10` / `^11` next to each other, see
/// `RUSTPHP_PHPUNIT_MATRIX`, default `/tmp/rustpy-work/tmp/p3-phpunit`):
/// `phpunit9` runs annotated tests, `phpunit10` annotated and attributed
/// ones, `phpunit11` attributed ones.
fn matrix_project(name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("RUSTPHP_PHPUNIT_MATRIX")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p3-phpunit"));
    let dir = base.join(name);
    dir.join("vendor/bin/phpunit").is_file().then_some(dir)
}

fn expected_class_results(class: &str) -> Vec<(String, Outcome)> {
    vec![
        (format!("{class}::testAddPasses"), Outcome::Passed),
        (format!("{class}::testAddFails"), Outcome::Failed),
        (format!("{class}::testSkipped"), Outcome::Skipped),
        (format!("{class}::testError"), Outcome::Error),
        (
            format!("{class}::testSums[\"one plus one\"]"),
            Outcome::Passed,
        ),
        (
            format!("{class}::testSums[\"two plus two\"]"),
            Outcome::Failed,
        ),
    ]
}

/// PHPUnit 9, 10 and 11 (annotations: `@dataProvider` / `@group`;
/// attributes: `#[DataProvider]` / `#[Group]`): the same tree, rerun of the
/// failed ids, one data set and one group through every version.
#[test]
fn phpunit_version_matrix_annotations_and_attributes() {
    let matrix = [
        ("phpunit9", vec!["AnnotatedCalcTest"]),
        ("phpunit10", vec!["AnnotatedCalcTest", "AttributedCalcTest"]),
        ("phpunit11", vec!["AttributedCalcTest"]),
    ];
    let mut covered = 0;
    for (name, classes) in matrix {
        let Some(root) = matrix_project(name) else {
            eprintln!("no {name} project; skipping");
            continue;
        };
        covered += 1;
        let version = std::process::Command::new("php")
            .arg(root.join("vendor/bin/phpunit"))
            .arg("--version")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let major = name.trim_start_matches("phpunit");
        assert!(
            version.starts_with(&format!("PHPUnit {major}.")),
            "{name}: {version}"
        );
        let ids: Vec<String> = classes
            .iter()
            .map(|class| format!("tests/{class}.php::Tests\\{class}"))
            .collect();
        let expected: Vec<(String, Outcome)> = ids
            .iter()
            .flat_map(|class| expected_class_results(class))
            .collect();
        let (results, summary, events) = run(Framework::PhpUnit, &root, &["tests"], None);
        assert_eq!(results, expected, "{name}: {events:?}");
        assert!(summary.exit_code.is_some_and(|code| code != 0), "{name}");
        assert_eq!(
            (
                summary.passed,
                summary.failed,
                summary.skipped,
                summary.errors
            ),
            (2 * ids.len(), 2 * ids.len(), ids.len(), ids.len()),
            "{name}"
        );
        // Failure locations point into the test (not PHPUnit) for every version.
        let fails = format!("{}::testAddFails", ids[0]);
        let traceback = events
            .iter()
            .find_map(|e| match e {
                TestEvent::Result(r) if r.id == fails => Some(r.traceback.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            traceback.lines().next().map(str::trim),
            Some(format!("{}/tests/{}.php:19", root.display(), classes[0]).as_str()),
            "{name}: {traceback}"
        );
        let failed: Vec<&str> = results
            .iter()
            .filter(|(_, outcome)| outcome.is_problem())
            .map(|(id, _)| id.as_str())
            .collect();
        let (rerun, _, events) = run(Framework::PhpUnit, &root, &failed, None);
        assert_eq!(
            rerun.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            failed,
            "{name}: {events:?}"
        );
        let options = PhpTestOptions {
            groups: vec!["slow".into()],
            ..Default::default()
        };
        let (group, _, events) = run(Framework::PhpUnit, &root, &["tests"], Some(options));
        assert_eq!(
            group,
            ids.iter()
                .map(|class| (format!("{class}::testAddFails"), Outcome::Failed))
                .collect::<Vec<_>>(),
            "{name}: {events:?}"
        );
        let one = format!("{}::testSums[\"one plus one\"]", ids[0]);
        let (data_set, summary, events) = run(Framework::PhpUnit, &root, &[&one], None);
        assert_eq!(data_set, [(one, Outcome::Passed)], "{name}: {events:?}");
        assert!(summary.is_success(), "{name}");
    }
    if covered == 0 {
        eprintln!("no PHPUnit matrix projects; skipping");
    }
}

/// `RUSTPHP_DOCKER_TESTS=1` with the `phpunit11` matrix project: the suite
/// runs on a Docker interpreter (`php:8.3-cli`, project mounted at
/// `/opt/project`), and the container's locations and failure frames are
/// mapped back to the host project in the tree and in the rerun.
#[test]
fn docker_remote_phpunit_maps_container_paths_to_the_host() {
    if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
        return;
    }
    let Some(root) = matrix_project("phpunit11") else {
        eprintln!("no phpunit11 project; skipping");
        return;
    };
    use rustphp_project::php::{
        project_store_path, DockerTarget, PhpInterpreter, PhpInterpreterList, PhpTarget,
    };
    let name = "Docker php:8.3-cli";
    PhpInterpreterList {
        interpreters: vec![PhpInterpreter::remote(
            name,
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        )],
    }
    .save(&project_store_path(&root))
    .unwrap();
    let options = PhpTestOptions {
        interpreter: name.into(),
        ..Default::default()
    };
    let run_options = TestRunOptions {
        php: Some(options.clone()),
        ..Default::default()
    };
    let mut first = TestRun::start_with(
        1,
        Framework::PhpUnit,
        Path::new("php"),
        &root,
        &["tests".to_string()],
        &[],
        &run_options,
    )
    .expect("the run starts");
    assert!(
        first.command_line.starts_with("docker run --rm -i -v ")
            && first
                .command_line
                .contains(&format!("{}:/opt/project", root.display()))
            && first
                .command_line
                .contains("php /opt/project/vendor/bin/phpunit --teamcity tests"),
        "{}",
        first.command_line
    );
    let mut events = Vec::new();
    let start = Instant::now();
    while first.is_running() && start.elapsed() < Duration::from_secs(120) {
        events.extend(first.poll());
        std::thread::sleep(Duration::from_millis(20));
    }
    events.extend(first.poll());
    let class = "tests/AttributedCalcTest.php::Tests\\AttributedCalcTest";
    let results: Vec<(String, Outcome)> = events
        .iter()
        .filter_map(|e| match e {
            TestEvent::Result(r) => Some((r.id.clone(), r.outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(results, expected_class_results(class), "{events:?}");
    // The container ran PHP 8.3; the tree knows the host files.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TestEvent::Output(line, _) if line.contains("Runtime:") && line.contains("PHP 8.3."))),
        "{events:?}"
    );
    let host_file = root.join("tests/AttributedCalcTest.php");
    assert!(
        events.iter().any(|e| matches!(
            e,
            TestEvent::Collected { id, path: Some(path), .. }
                if id == &format!("{class}::testAddFails") && path == &host_file
        )),
        "{events:?}"
    );
    let tracebacks: Vec<(String, String)> = events
        .iter()
        .filter_map(|e| match e {
            TestEvent::Result(r) if r.outcome.is_problem() => {
                Some((r.id.clone(), r.traceback.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        tracebacks,
        [
            (
                format!("{class}::testAddFails"),
                format!("{}:19", host_file.display())
            ),
            (
                format!("{class}::testError"),
                format!(
                    "{}:14\n{}:29",
                    root.join("src/Calc.php").display(),
                    host_file.display()
                )
            ),
            (
                format!("{class}::testSums[\"two plus two\"]"),
                format!("{}:40", host_file.display())
            ),
        ]
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TestEvent::Result(r) if r.traceback.contains("/opt/project"))),
        "container paths leaked: {events:?}"
    );
    // Rerun the failed ids through the same interpreter: only those run.
    let failed: Vec<&str> = tracebacks.iter().map(|(id, _)| id.as_str()).collect();
    let (rerun, _, events) = run(Framework::PhpUnit, &root, &failed, Some(options));
    assert_eq!(
        rerun.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        failed,
        "{events:?}"
    );
}
