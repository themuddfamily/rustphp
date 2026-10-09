//! RustPy IDE — test discovery and test running (roadmap §3.4).
//!
//! * [`discover_file`] / [`discover_project`]: static discovery of pytest-style
//!   and `unittest` tests from the syntax tree (no Python needed).
//! * [`detect_framework`]: pytest vs. unittest for a project/interpreter.
//! * [`TestRun`]: runs tests through an embedded Python reporter that streams
//!   JSON events (`##rustpy-test## {...}` lines) which are turned into
//!   [`TestEvent`]s by [`TestRun::poll`].
//! * [`parse_failure_location`]: finds the project frame of a failure for
//!   "jump to source".
//!
//! Test ids use the pytest node-id form everywhere, relative to the project
//! root: `tests/test_x.py::TestA::test_b` (nested classes add more `::`
//! segments). The same ids are produced for `unittest` runs, so the UI can
//! match results to discovered items regardless of framework.

mod discover;
mod runner;

pub use discover::{discover_file, discover_file_in, discover_project, is_test_file, node_id_to_unittest_name, TestItem, TestKind};
pub use runner::{detect_framework, parse_failure_location, project_uses_pytest, pytest_available, Framework, Outcome, Summary, TestEvent, TestResult, TestRun};
