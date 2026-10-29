//! RustPHP IDE — test discovery and test running (roadmap §3.4).
//!
//! * [`discover_file`] / [`discover_project`]: static discovery of pytest-style
//!   and `unittest` tests from the syntax tree (no Python needed);
//!   [`discover_features`] / [`discover_feature_file_in`] for behave
//!   `.feature` files.
//! * [`detect_framework`]: pytest vs. unittest for a project/interpreter;
//!   [`detect_framework_for`] also picks behave / Twisted Trial for targets.
//! * [`TestRun`]: runs tests and turns their output into [`TestEvent`]s
//!   polled with [`TestRun::poll`]. pytest and unittest run through an
//!   embedded Python reporter that streams JSON events
//!   (`##rustphp-test## {...}` lines); [`Framework::Behave`] runs
//!   `python -m behave` with a `json.pretty` report file (plus the `plain`
//!   formatter on the console for live progress), [`Framework::Trial`] runs
//!   `python -m twisted.trial --reporter=timing` and parses its text output.
//! * [`parse_behave_json`] / [`parse_trial_output`]: the same conversions for
//!   recorded output.
//! * [`parse_failure_location`]: finds the project frame of a failure for
//!   "jump to source".
//!
//! Test ids use the pytest node-id form everywhere, relative to the project
//! root: `tests/test_x.py::TestA::test_b` (nested classes add more `::`
//! segments). The same ids are produced for `unittest` and Trial runs, so the
//! UI can match results to discovered items regardless of framework. behave
//! ids are `features/x.feature::Feature name::Scenario name` (the feature is
//! the suite, every scenario / outline row a test).

mod behave;
mod discover;
#[cfg(feature = "python")]
pub mod integration;
pub mod php;
#[cfg(feature = "python")]
pub use integration::{is_test_file_in, tox_environment_plans, PytestConfiguration};
#[cfg(feature = "python")]
pub mod related;
mod runner;
#[cfg(feature = "python")]
mod trial;

pub use behave::{
    behave_args, behave_feature_id, behave_targets, discover_feature_file_in, discover_features,
    is_feature_file, parse_behave_json, parse_behave_report, project_uses_behave, BehaveIndex,
};
#[cfg(feature = "python")]
pub use discover::{discover_file, discover_file_in, discover_parsed_in, discover_project};
pub use discover::{is_test_file, node_id_to_unittest_name, TestItem, TestKind};
pub use runner::{
    behave_available, configured_framework, detect_framework, parse_failure_location,
    project_uses_pytest, provision_reporter, pytest_available, trial_available, Framework, Outcome,
    Summary, TestEvent, TestMetadata, TestResult, TestRun, TestRunOptions,
};
#[cfg(feature = "python")]
pub use runner::{detect_framework_for, project_uses_trial};
#[cfg(feature = "python")]
pub use trial::{
    file_uses_trial, parse_trial_output, trial_args, trial_module_name, TrialIds, TrialParser,
    TRIAL_REPORTER,
};

mod debug_events;

#[cfg(all(test, not(feature = "python")))]
mod php_only_discovery_tests {
    use super::{php, TestKind};

    #[test]
    fn disabled_python_launchers_do_not_probe_or_provision() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("pytest.ini"), "[pytest]\n").unwrap();
        assert!(!super::project_uses_pytest(root.path()));
        assert_eq!(super::configured_framework(root.path(), "pytest"), None);
        let scripts = root.path().join("scripts");
        let error = super::provision_reporter(&scripts).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert!(!scripts.exists());
        for framework in [
            super::Framework::Pytest,
            super::Framework::Behave,
            super::Framework::Trial,
        ] {
            let error = match super::TestRun::start(
                1,
                framework,
                root.path(),
                root.path(),
                &[],
                &[],
                &[],
            ) {
                Ok(_) => panic!("disabled Python framework started"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("requires the python feature"));
        }
    }

    #[test]
    fn phpunit_and_pest_keep_shared_test_kinds_without_python_ast() {
        let unit = php::discover_phpunit(
            "<?php class CalcTest extends PHPUnit\\Framework\\TestCase { public function testAdds(): void {} }",
            "tests/CalcTest.php",
        );
        assert_eq!(unit.len(), 1);
        assert_eq!(unit[0].0.kind, TestKind::Class);
        assert_eq!(unit[0].1[0].kind, TestKind::Function);
        let pest = php::discover_pest(
            "<?php it('works', fn () => expect(true)->toBeTrue());",
            "tests/FeatureTest.php",
        );
        assert_eq!(pest.len(), 1);
        assert_eq!(pest[0].kind, TestKind::Function);
        assert_eq!(pest[0].id, "tests/FeatureTest.php::it works");
    }
}
