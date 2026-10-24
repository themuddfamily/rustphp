use super::*;
use crate::{Outcome, TestEvent};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/php")
            .join(name),
    )
    .unwrap()
}

fn parse(name: &str) -> Vec<TestEvent> {
    let mut parser = TeamCityParser::new(Path::new("/project"));
    let mut events = Vec::new();
    for line in fixture(name).lines() {
        events.extend(parser.line(line, false));
    }
    events.extend(parser.finish(1));
    events
}

fn results(events: &[TestEvent]) -> Vec<(String, Outcome)> {
    events
        .iter()
        .filter_map(|e| match e {
            TestEvent::Result(r) => Some((r.id.clone(), r.outcome)),
            _ => None,
        })
        .collect()
}

#[test]
fn phpunit_teamcity_output_becomes_results() {
    let events = parse("phpunit_teamcity.txt");
    let class = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest";
    assert_eq!(
        results(&events),
        [
            (format!("{class}::testAddPasses"), Outcome::Passed),
            (format!("{class}::testAddFails"), Outcome::Failed),
            (format!("{class}::testSkipped"), Outcome::Skipped),
            (format!("{class}::testError"), Outcome::Error),
            (
                format!("{class}::testSums[\"one plus one\"]"),
                Outcome::Passed
            ),
            (
                format!("{class}::testSums[\"two plus two\"]"),
                Outcome::Failed
            ),
        ]
    );
    // The class and the data-provider method are collected as parents.
    assert!(events
        .iter()
        .any(|e| matches!(e, TestEvent::Collected { id, .. } if id == class)));
    assert!(events.iter().any(
        |e| matches!(e, TestEvent::Collected { id, .. } if id == &format!("{class}::testSums"))
    ));
    let failed = events
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.id.ends_with("testAddFails") => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(failed.message, "Failed asserting that 3 is identical to 4.");
    assert_eq!(failed.traceback, "/project/tests/Unit/CalcTest.php:19");
    assert_eq!(
        crate::parse_failure_location(&failed.traceback, Path::new("/project")),
        Some((PathBuf::from("/project/tests/Unit/CalcTest.php"), 19))
    );
    let Some(TestEvent::Done(summary)) = events.last() else {
        panic!("no summary")
    };
    assert_eq!(
        (
            summary.passed,
            summary.failed,
            summary.skipped,
            summary.errors
        ),
        (2, 2, 1, 1)
    );
}

#[test]
fn comparison_failures_carry_expected_and_actual() {
    let events = parse("phpunit_comparison.txt");
    let string = events
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.id.ends_with("::testStr") => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        string.comparison(),
        Some(("'line1\nline2'", "'line1\nline3'"))
    );
    let array = events
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.id.ends_with("::testEq") => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert!(array.expected.as_deref().unwrap().contains("'b' => 'it's'"));
    let outcomes = results(&events);
    assert!(outcomes.contains(&(
        "tests/EqTest.php::EqTest::testIncomplete".into(),
        Outcome::Skipped
    )));
    assert!(outcomes.contains(&(
        "tests/EqTest.php::EqTest::testRisky".into(),
        Outcome::Failed
    )));
}

#[test]
fn pest_teamcity_output_becomes_results() {
    let events = parse("pest_teamcity.txt");
    let file = "tests/Pest/CalcPestTest.php";
    assert_eq!(
        results(&events),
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
        ]
    );
    let failure = events
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.id.ends_with("fails on purpose") => Some(r.traceback.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        crate::parse_failure_location(&failure, Path::new("/project")),
        Some((PathBuf::from("/project/tests/Pest/CalcPestTest.php"), 9))
    );
}

#[test]
fn targets_become_paths_and_filters() {
    let root = Path::new("/project");
    let class = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest";
    let (paths, filter) = target_args(
        Framework::PhpUnit,
        root,
        &[
            format!("{class}::testAddFails"),
            format!("{class}::testSums[\"two plus two\"]"),
        ],
    );
    assert_eq!(paths, ["tests/Unit/CalcTest.php"]);
    assert_eq!(
        filter.as_deref(),
        Some("/(?:Tests\\\\Unit\\\\CalcTest::testAddFails(?: with data set .*)?$|Tests\\\\Unit\\\\CalcTest::testSums with data set \"two plus two\"$)/")
    );
    let (_, filter) = target_args(Framework::PhpUnit, root, &[class.to_string()]);
    assert_eq!(filter.as_deref(), Some("/(?:Tests\\\\Unit\\\\CalcTest::)/"));
    // A whole file among the targets runs whole files.
    let (paths, filter) = target_args(
        Framework::PhpUnit,
        root,
        &["tests/Other".into(), format!("{class}::testAddFails")],
    );
    assert_eq!(paths, ["tests/Other", "tests/Unit/CalcTest.php"]);
    assert_eq!(filter, None);
    let (paths, filter) = target_args(
        Framework::Pest,
        root,
        &[
            "tests/P.php::division::it divides".into(),
            "tests/P.php::it sums[\"(0, 0)\"]".into(),
        ],
    );
    assert_eq!(paths, ["tests/P.php"]);
    assert_eq!(
        filter.as_deref(),
        Some("`division` → it divides(?: with data set .*)?$|`division` → `it divides` → |it sums with data set \"\\(0, 0\\)\"$")
    );
}

#[test]
fn command_lines_for_coverage_and_debug() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    std::fs::write(root.join("vendor/bin/phpunit"), "<?php").unwrap();
    std::fs::write(root.join("vendor/bin/pest"), "<?php").unwrap();
    let mut options = PhpTestOptions {
        coverage: Some(CoverageDriver::Xdebug),
        coverage_file: Some("/tmp/c.xml".into()),
        groups: vec!["slow".into()],
        directives: vec![("memory_limit".into(), "1G".into())],
        ..Default::default()
    };
    let (program, args, env) = command_args(
        Framework::PhpUnit,
        Path::new("/usr/bin/php"),
        root,
        &["tests/Unit".into()],
        &["--stop-on-failure".into()],
        &options,
        false,
    )
    .unwrap();
    assert_eq!(program, PathBuf::from("/usr/bin/php"));
    let runner = root
        .join("vendor/bin/phpunit")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        args,
        [
            "-dmemory_limit=1G",
            "-dzend_extension=xdebug",
            "-dxdebug.mode=coverage",
            runner.as_str(),
            "--teamcity",
            "--group",
            "slow",
            "--coverage-clover",
            "/tmp/c.xml",
            "--stop-on-failure",
            "tests/Unit"
        ]
    );
    assert_eq!(env, [("XDEBUG_MODE".to_string(), "coverage".to_string())]);
    // Already loaded: no second zend_extension; PCOV and the debug seam.
    options.coverage = Some(CoverageDriver::Pcov);
    options.debug = Some((9003, "RUSTPHP".into()));
    let (_, args, _) = command_args(
        Framework::Pest,
        Path::new("php"),
        root,
        &[],
        &[],
        &options,
        true,
    )
    .unwrap();
    assert!(args.contains(&"-dextension=pcov".to_string()));
    assert!(args.contains(&"-dxdebug.mode=debug".to_string()));
    assert!(args.contains(&"-dxdebug.client_port=9003".to_string()));
    assert!(!args.contains(&"-dzend_extension=xdebug".to_string()));
    assert!(args.contains(&"--colors=never".to_string()));
    assert!(args.iter().any(|a| a.ends_with("vendor/bin/pest")));
}

#[test]
fn framework_detection_and_go_to_test() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("composer.json"),
        r#"{"require-dev":{"phpunit/phpunit":"^11"},"autoload":{"psr-4":{"App\\":"src/"}},"autoload-dev":{"psr-4":{"Tests\\":"tests/"}}}"#,
    )
    .unwrap();
    assert_eq!(detect_php_framework(root), Some(Framework::PhpUnit));
    std::fs::create_dir_all(root.join("src/Money")).unwrap();
    std::fs::create_dir_all(root.join("tests/Unit/Money")).unwrap();
    std::fs::create_dir_all(root.join("tests/Unit/Other")).unwrap();
    let subject = root.join("src/Money/Wallet.php");
    std::fs::write(
        &subject,
        "<?php\nnamespace App\\Money;\n\nfinal class Wallet\n{\n    public function deposit(int $a): void {}\n    public static function empty(): self {}\n    private function secret(): void {}\n    public function __construct() {}\n}\n",
    )
    .unwrap();
    let mirrored = root.join("tests/Unit/Money/WalletTest.php");
    let other = root.join("tests/Unit/Other/WalletTest.php");
    std::fs::write(&mirrored, "<?php").unwrap();
    std::fs::write(&other, "<?php").unwrap();
    assert_eq!(
        related::test_candidates(root, &subject),
        [mirrored.clone(), other]
    );
    assert_eq!(
        related::subject_candidates(root, &mirrored),
        std::slice::from_ref(&subject)
    );
    assert!(related::is_php_test(root, &mirrored));
    assert!(!related::is_php_test(root, &subject));
    let source = std::fs::read_to_string(&subject).unwrap();
    let mut new =
        related::NewTest::for_subject(root, &subject, &source, related::TestFlavour::PhpUnit);
    assert_eq!(new.class, "WalletTest");
    assert_eq!(new.namespace, "Tests\\Unit\\Money");
    assert_eq!(new.file(), root.join("tests/Unit/Money/WalletTest.php"));
    assert_eq!(new.methods, ["deposit", "empty"]);
    new.set_up = true;
    let generated = new.source();
    assert!(generated.contains("namespace Tests\\Unit\\Money;"));
    assert!(generated.contains("use App\\Money\\Wallet;"));
    assert!(generated.contains("final class WalletTest extends TestCase"));
    assert!(generated.contains("protected function setUp(): void"));
    assert!(generated.contains("public function testDeposit(): void"));
    let classes = discover_phpunit(&generated, "t.php");
    assert_eq!(classes[0].1.len(), 2, "the generated tests are discovered");
    new.flavour = related::TestFlavour::Pest;
    let pest = new.source();
    assert!(pest.contains("it('deposit', function () {"));
    assert_eq!(discover_pest(&pest, "t.php").len(), 2);
}
