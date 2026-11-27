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
        false,
    )
    .unwrap();
    assert_eq!(program, PathBuf::from("/usr/bin/php"));
    let runner = root
        .join("vendor")
        .join("bin")
        .join("phpunit")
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
        false,
    )
    .unwrap();
    assert!(args.contains(&"-dextension=pcov".to_string()));
    assert!(args.contains(&"-dpcov.enabled=1".to_string()));
    assert!(args.contains(&format!("-dpcov.directory={}", root.display())));
    assert!(args.contains(&"-dxdebug.mode=debug".to_string()));
    assert!(args.contains(&"-dxdebug.client_port=9003".to_string()));
    assert!(!args.contains(&"-dzend_extension=xdebug".to_string()));
    assert!(args.contains(&"--colors=never".to_string()));
    assert!(args
        .iter()
        .any(|a| Path::new(a).ends_with("vendor/bin/pest")));
    // PCOV already loaded (php.ini): no second `extension=pcov` (a PHP warning).
    options.debug = None;
    let (_, args, _) = command_args(
        Framework::PhpUnit,
        Path::new("php"),
        root,
        &[],
        &[],
        &options,
        false,
        true,
    )
    .unwrap();
    assert!(!args.contains(&"-dextension=pcov".to_string()), "{args:?}");
    assert!(args.contains(&"-dpcov.enabled=1".to_string()));
    assert!(!args.iter().any(|a| a.starts_with("-dxdebug")));
}

#[test]
fn auto_coverage_driver_prefers_pcov_then_xdebug_then_phpdbg() {
    use CoverageDriver::*;
    assert_eq!(Auto.resolve(true, true), Pcov);
    assert_eq!(Auto.resolve(true, false), Pcov);
    assert_eq!(Auto.resolve(false, true), Xdebug);
    assert_eq!(Auto.resolve(false, false), Phpdbg);
    for driver in [Xdebug, Pcov, Phpdbg] {
        assert_eq!(driver.resolve(true, true), driver);
    }
    assert_eq!(CoverageDriver::default(), Auto);
    assert_eq!(serde_json::to_string(&Auto).unwrap(), "\"auto\"");
    assert_eq!(
        serde_json::from_str::<CoverageDriver>("\"pcov\"").unwrap(),
        Pcov
    );
    // Detection probes the local PHP when one is installed.
    if let Ok(php) = which::which("php") {
        let resolved = Auto.detect(&php, &[]);
        assert_ne!(resolved, Auto);
        let pcov = std::process::Command::new(&php)
            .args(["-r", "echo extension_loaded('pcov') ? 'yes' : 'no';"])
            .output()
            .map(|o| o.stdout == b"yes")
            .unwrap_or(false);
        if pcov {
            assert_eq!(resolved, Pcov);
        } else {
            assert_ne!(resolved, Pcov);
        }
    }
}

#[test]
fn phpdbg_is_rejected_for_php_code_coverage_10_and_later() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(phpdbg_unsupported(root), None, "unknown versions pass");
    std::fs::create_dir_all(root.join("vendor/composer")).unwrap();
    let installed = root.join("vendor/composer/installed.json");
    std::fs::write(
        &installed,
        r#"{"packages":[{"name":"phpunit/phpunit","version":"13.4.3"},{"name":"phpunit/php-code-coverage","version":"14.4.1"}]}"#,
    )
    .unwrap();
    let reason = phpdbg_unsupported(root).expect("php-code-coverage 14 has no phpdbg driver");
    assert!(
        reason.starts_with(
            "phpdbg is not supported by this PHPUnit/php-code-coverage version (PHPUnit 13.4.3 / php-code-coverage 14.4.1"
        ),
        "{reason}"
    );
    assert!(reason.ends_with("use PCOV or Xdebug as the coverage driver"));
    // Composer 1 wrote a bare array; php-code-coverage 9 still drove phpdbg.
    std::fs::write(
        &installed,
        r#"[{"name":"phpunit/phpunit","version":"9.6.0"},{"name":"phpunit/php-code-coverage","version":"v9.2.30"}]"#,
    )
    .unwrap();
    assert_eq!(phpdbg_unsupported(root), None);
    std::fs::write(
        &installed,
        r#"[{"name":"phpunit/phpunit","version":"10.5.0"}]"#,
    )
    .unwrap();
    assert!(
        phpdbg_unsupported(root).is_some(),
        "PHPUnit 10 implies php-code-coverage 10"
    );

    // A phpdbg "Run with Coverage" fails to start with that reason instead of
    // running the tests without a report.
    std::fs::write(
        &installed,
        r#"{"packages":[{"name":"phpunit/php-code-coverage","version":"14.4.1"}]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    std::fs::write(root.join("vendor/bin/phpunit"), "<?php").unwrap();
    let options = crate::TestRunOptions {
        php: Some(PhpTestOptions {
            coverage: Some(CoverageDriver::Phpdbg),
            coverage_file: Some(root.join("clover.xml")),
            ..Default::default()
        }),
        ..Default::default()
    };
    let error = crate::TestRun::start_with(
        1,
        Framework::PhpUnit,
        Path::new("php"),
        root,
        &[],
        &[],
        &options,
    )
    .err()
    .expect("phpdbg coverage does not start")
    .to_string();
    assert!(error.contains("phpdbg is not supported"), "{error}");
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

fn report(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/php_reports")
            .join(name),
    )
    .unwrap()
}

#[test]
fn codeception_phpspec_behat_and_infection_reports() {
    let root = Path::new("/project");
    let outcomes = |events: &[TestEvent]| results(events);
    let cc = report::junit_events(Framework::Codeception, root, &report("codeception.xml"));
    assert_eq!(
        outcomes(&cc),
        [
            (
                "tests/Unit/CalcCest.php::Tests\\Unit\\CalcCest::addsNumbers".to_string(),
                Outcome::Passed
            ),
            (
                "tests/Unit/CalcCest.php::Tests\\Unit\\CalcCest::failsOnPurpose".into(),
                Outcome::Failed
            ),
            (
                "tests/Unit/CalcCest.php::Tests\\Unit\\CalcCest::skipped".into(),
                Outcome::Skipped
            ),
            (
                "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest::testPositive".into(),
                Outcome::Passed
            ),
        ]
    );
    let failure = cc
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.outcome == Outcome::Failed => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        crate::parse_failure_location(&failure.traceback, root),
        Some((PathBuf::from("/project/tests/Unit/CalcCest.php"), 16))
    );
    let spec = report::junit_events(Framework::PhpSpec, root, &report("phpspec.xml"));
    assert_eq!(
        outcomes(&spec),
        [
            (
                "spec/App/CalcSpec.php::spec\\App\\CalcSpec::it_is_initializable".to_string(),
                Outcome::Passed
            ),
            (
                "spec/App/CalcSpec.php::spec\\App\\CalcSpec::it_adds_numbers".into(),
                Outcome::Passed
            ),
            (
                "spec/App/CalcSpec.php::spec\\App\\CalcSpec::it_fails_on_purpose".into(),
                Outcome::Failed
            ),
            (
                "spec/App/CalcSpec.php::spec\\App\\CalcSpec::it_is_pending".into(),
                Outcome::Skipped
            ),
        ]
    );
    let failed = spec
        .iter()
        .find_map(|e| match e {
            TestEvent::Result(r) if r.outcome == Outcome::Failed => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        failed
            .message
            .contains("Expected <value>[integer:4]</value>"),
        "{}",
        failed.message
    );
    assert_eq!(failed.traceback, "/project/spec/App/CalcSpec.php:22");
    let behat = report::junit_events(Framework::Behat, root, &report("behat.xml"));
    assert_eq!(
        outcomes(&behat),
        [
            (
                "features/calc.feature::Calculator::Adding two numbers".to_string(),
                Outcome::Passed
            ),
            (
                "features/calc.feature::Calculator::A wrong expectation".into(),
                Outcome::Failed
            ),
            (
                "features/calc.feature::Calculator::Undefined step".into(),
                Outcome::Error
            ),
            (
                "features/calc.feature::Calculator::Many sums #1".into(),
                Outcome::Passed
            ),
            (
                "features/calc.feature::Calculator::Many sums #2".into(),
                Outcome::Failed
            ),
        ]
    );
    let infection = report::infection_events(root, &report("infection-gitlab.json"));
    assert_eq!(
        outcomes(&infection),
        [(
            "src/Calc.php::Escaped mutants::GreaterThan (line 13) #1".to_string(),
            Outcome::Failed
        )]
    );
    let feature = "Feature: F\n  Scenario: One\n    Given x\n\n  Scenario Outline: Many\n    Given <a>\n    Examples:\n      | a |\n      | 1 |\n      | 2 |\n";
    assert_eq!(report::scenario_line(feature, "One"), Some(2));
    assert_eq!(report::scenario_line(feature, "Many #2"), Some(10));
    assert_eq!(report::scenario_line(feature, "Many"), Some(5));
}

#[test]
fn cests_and_specs_are_discovered() {
    let cest = "<?php\nnamespace Tests\\Unit;\nfinal class CalcCest\n{\n    public function _before(): void {}\n    public function addsNumbers(UnitTester $I): void {}\n    private function helper(): void {}\n}\n";
    let found = discover_phpunit(cest, "tests/Unit/CalcCest.php");
    let names: Vec<&str> = found[0].1.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["addsNumbers"]);
    let spec = "<?php\nnamespace spec\\App;\nuse PhpSpec\\ObjectBehavior;\nclass CalcSpec extends ObjectBehavior\n{\n    function let() {}\n    function it_adds() {}\n    function its_total_is_zero() {}\n}\n";
    let found = discover_phpunit(spec, "spec/App/CalcSpec.php");
    let names: Vec<&str> = found[0].1.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["it_adds", "its_total_is_zero"]);
    assert_eq!(found[0].0.id, "spec/App/CalcSpec.php::spec\\App\\CalcSpec");
}

#[test]
fn spec_and_cest_navigation_and_templates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("composer.json"),
        r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("spec/App")).unwrap();
    let subject = root.join("src/Calc.php");
    std::fs::write(&subject, "<?php\nnamespace App;\nfinal class Calc\n{\n    public function addTwo(): int { return 2; }\n}\n").unwrap();
    let spec = root.join("spec/App/CalcSpec.php");
    std::fs::write(&spec, "<?php").unwrap();
    assert_eq!(
        related::test_candidates(root, &subject),
        std::slice::from_ref(&spec)
    );
    assert_eq!(
        related::subject_candidates(root, &spec),
        std::slice::from_ref(&subject)
    );
    let source = std::fs::read_to_string(&subject).unwrap();
    let mut new =
        related::NewTest::for_subject(root, &subject, &source, related::TestFlavour::Spec);
    let text = new.source();
    assert!(text.contains("namespace spec\\App;"), "{text}");
    assert!(
        text.contains("class CalcSpec extends ObjectBehavior"),
        "{text}"
    );
    assert!(text.contains("function it_add_two()"), "{text}");
    assert_eq!(
        discover_phpunit(&text, "spec/App/CalcSpec.php")[0].1.len(),
        2
    );
    new.flavour = related::TestFlavour::Cest;
    let cest = new.source();
    assert!(cest.contains("final class CalcCest"), "{cest}");
    assert!(new.file().ends_with("CalcCest.php"));
    assert_eq!(discover_phpunit(&cest, "tests/CalcCest.php")[0].1.len(), 1);
}

#[test]
fn report_frameworks_take_configured_executable_configuration_suite_and_groups() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut settings = settings::PhpTestFrameworks::default();
    settings.codeception = settings::RunnerDefaults {
        executable: "tools/codecept.phar".into(),
        configuration: "ci/codeception.yml".into(),
    };
    settings.phpspec.configuration = "phpspec.ci.yml".into();
    settings.infection.executable = "tools/infection.phar".into();
    settings.save(root).unwrap();
    let saved = std::fs::read_to_string(settings::settings_path(root)).unwrap();
    assert!(
        !saved.contains("\"behat\""),
        "empty tools are omitted: {saved}"
    );
    // Gutter/rerun options resolve the tool profile once.
    let mut options = PhpTestOptions::default();
    settings::resolve_framework_options(root, Framework::Codeception, &mut options).unwrap();
    assert_eq!(options.runner, Some("tools/codecept.phar".into()));
    assert_eq!(options.configuration, Some("ci/codeception.yml".into()));
    let mut explicit = PhpTestOptions {
        configuration: Some("own.yml".into()),
        ..Default::default()
    };
    settings::resolve_framework_options(root, Framework::Codeception, &mut explicit).unwrap();
    assert_eq!(explicit.configuration, Some("own.yml".into()));
    // Run configuration fields override the defaults.
    let profile = settings.effective(None);
    let mut codecept =
        profile.framework_options(Framework::Codeception, "", "", "slow, db", "Unit");
    assert_eq!(codecept.configuration, Some("ci/codeception.yml".into()));
    codecept.coverage = None;
    let out = root.join("out");
    let (_, args, _, _) = report_command(
        Framework::Codeception,
        Path::new("php"),
        root,
        &[],
        &[],
        &codecept,
        true,
        &out,
    )
    .unwrap();
    assert_eq!(args[0], root.join("tools/codecept.phar").to_string_lossy());
    let joined = args.join(" ");
    assert!(joined.contains("-c ci/codeception.yml"), "{joined}");
    assert!(joined.contains("-g slow -g db"), "{joined}");
    assert_eq!(args.last().unwrap(), "Unit", "{joined}");
    let spec = profile.framework_options(Framework::PhpSpec, "", "", "", "");
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    std::fs::write(root.join("vendor/bin/phpspec"), "").unwrap();
    let (_, args, _, _) = report_command(
        Framework::PhpSpec,
        Path::new("php"),
        root,
        &[],
        &[],
        &spec,
        true,
        &out,
    )
    .unwrap();
    assert!(
        args.contains(&"--config=phpspec.ci.yml".to_string()),
        "{args:?}"
    );
    let infection =
        profile.framework_options(Framework::Infection, "infection.ci.json5", "", "", "");
    let (_, args, _, _) = report_command(
        Framework::Infection,
        Path::new("php"),
        root,
        &[],
        &[],
        &infection,
        true,
        &out,
    )
    .unwrap();
    assert_eq!(args[0], root.join("tools/infection.phar").to_string_lossy());
    assert!(
        args.contains(&"--configuration=infection.ci.json5".to_string()),
        "{args:?}"
    );
    // PHPUnit/Pest keep their library profile.
    assert!(profile
        .framework_options(Framework::PhpUnit, "", "", "", "")
        .runner
        .is_none());
}
