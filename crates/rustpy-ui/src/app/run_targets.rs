//! What the run actions start or stop: the context configuration of the
//! editor's file (Run/Debug context configuration, Run with Coverage and
//! Profile without a selected configuration), the pytest node id behind a
//! test's ▶ gutter icon, and the process Stop (Ctrl+F2, the toolbar ■)
//! stops. (A Run tab's Rerun: `RunConfigStore::config_for_rerun`.)

use std::path::Path;

use rustpy_run::{RunConfig, RunConfigStore};
use rustpy_syntax::ast::{self, AstNode};

use super::IdeApp;

/// A process that Stop can stop, in the order Stop looks for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopTarget {
    Tests,
    Debug,
    Coverage,
    Profiler,
    /// The active Run tab's process, else every running one.
    Run,
}

impl StopTarget {
    const ORDER: [StopTarget; 5] = [StopTarget::Tests, StopTarget::Debug, StopTarget::Coverage, StopTarget::Profiler, StopTarget::Run];

    /// The first target (in [`StopTarget::ORDER`]) whose flag in `running` is set.
    fn first_running(running: [bool; 5]) -> Option<StopTarget> {
        Self::ORDER.into_iter().zip(running).find_map(|(target, on)| on.then_some(target))
    }
}

impl IdeApp {
    /// What Stop stops: the test run, the debug session, Run with Coverage,
    /// Profile, else the Run tool window's processes. `None` when nothing
    /// runs (the toolbar ■ is disabled then).
    pub(super) fn stop_target(&self) -> Option<StopTarget> {
        let debug = self.debug.as_ref().is_some_and(|d| d.is_active());
        StopTarget::first_running([self.test_panel.is_running(), debug, self.coverage_panel.is_running(), self.profiler_panel.is_running(), self.run_panel.has_running()])
    }

    /// Stop (Ctrl+F2, the toolbar ■).
    pub(super) fn stop_running(&mut self) {
        match self.stop_target() {
            Some(StopTarget::Tests) => self.test_panel.stop(),
            Some(StopTarget::Debug) => {
                if let Some(d) = &mut self.debug {
                    d.stop();
                }
            }
            Some(StopTarget::Coverage) => self.coverage_panel.stop(),
            Some(StopTarget::Profiler) => self.profiler_panel.stop(),
            Some(StopTarget::Run) | None => self.stop_action(),
        }
    }

    /// The configuration that runs the editor's file `path` from its context
    /// (Ctrl+Shift+F10, Ctrl+Shift+F9, Run with Coverage and Profile without
    /// a selected configuration): pytest for a test file, else the script's
    /// configuration.
    pub(super) fn context_config_for_file(&self, path: &Path) -> RunConfig {
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        test_file_config(self.project.as_ref().map(|p| &p.run_configs), &root, path).unwrap_or_else(|| self.script_run_config(path))
    }
}

/// The pytest configuration of a test file (`test_*.py`, `*_test.py`) run
/// from its editor: the stored configuration for that target, else a new
/// temporary one that replaces no other. `None` for any other file.
pub(super) fn test_file_config(store: Option<&RunConfigStore>, root: &Path, path: &Path) -> Option<RunConfig> {
    let name = path.file_name().and_then(|n| n.to_str())?;
    if !(name.starts_with("test_") || name.ends_with("_test.py")) {
        return None;
    }
    let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
    Some(match store {
        Some(store) => store.context_config_for_pytest(&rel, None, root),
        None => RunConfig::for_pytest(&rel, root),
    })
}

/// The pytest node id of the function or class whose `def` / `class`
/// keyword is on `line0` (0-based) of a file whose id is `file_id`: the
/// enclosing classes are part of it (`file::Class::method`,
/// `file::Outer::Inner`). `None` when no definition starts on that line.
pub(super) fn test_node_id_at(file_id: &str, text: &str, line0: usize) -> Option<String> {
    let start = text.split_inclusive('\n').take(line0).map(str::len).sum::<usize>();
    let end = start + text[start..].find('\n').unwrap_or(text.len() - start);
    let parse = rustpy_syntax::parse(text);
    for node in parse.syntax_node().descendants() {
        let (keyword, name) = if let Some(f) = ast::FuncDef::cast(node.clone()) {
            (f.def_token(), f.name_text())
        } else if let Some(c) = ast::ClassDef::cast(node.clone()) {
            (c.class_token(), c.name_text())
        } else {
            continue;
        };
        let Some(keyword) = keyword else { continue };
        let at = usize::from(keyword.text_range().start());
        if at < start || at > end {
            continue;
        }
        let mut parts: Vec<String> = node.ancestors().skip(1).filter_map(ast::ClassDef::cast).map(|c| c.name_text()).collect();
        parts.reverse();
        parts.push(name);
        return Some(format!("{file_id}::{}", parts.join("::")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpy_run::RunConfigKind;

    const TESTS: &str = "from main import greet\n\n\ndef test_greet():\n    assert greet()\n\n\nimport unittest\n\n\nclass TestExtra(unittest.TestCase):\n    def test_passes(self):\n        self.assertEqual(1 + 1, 2)\n\n    class TestNested:\n        async def test_inner(self):\n            pass\n\n\ntry:\n    def test_guarded():\n        pass\nexcept ImportError:\n    pass\n";

    /// QA: the ▶ of `def test_passes` inside `class TestExtra` ran
    /// `tests/test_main.py::test_passes`, which pytest cannot find.
    #[test]
    fn gutter_node_ids_include_the_enclosing_classes() {
        let id = |line| test_node_id_at("tests/test_main.py", TESTS, line);
        assert_eq!(id(3).as_deref(), Some("tests/test_main.py::test_greet"));
        assert_eq!(id(10).as_deref(), Some("tests/test_main.py::TestExtra"));
        assert_eq!(id(11).as_deref(), Some("tests/test_main.py::TestExtra::test_passes"));
        assert_eq!(id(14).as_deref(), Some("tests/test_main.py::TestExtra::TestNested"));
        assert_eq!(id(15).as_deref(), Some("tests/test_main.py::TestExtra::TestNested::test_inner"));
        assert_eq!(id(20).as_deref(), Some("tests/test_main.py::test_guarded"), "module-level tests in a try block");
        assert_eq!(id(4), None, "no definition starts on the line");
        assert_eq!(id(99), None);
        assert_eq!(test_node_id_at("t.py", "def test_last():\n    pass", 0).as_deref(), Some("t.py::test_last"));
    }

    /// QA: Ctrl+Shift+F9 in a test file debugged it as a script.
    #[test]
    fn test_files_run_and_debug_under_pytest() {
        let root = Path::new("/proj");
        let cfg = test_file_config(None, root, Path::new("/proj/tests/test_main.py")).expect("a test file");
        assert_eq!(cfg.kind, RunConfigKind::Pytest { target: "tests/test_main.py".into(), keywords: String::new() });
        assert_eq!(cfg.working_dir.as_deref(), Some(root));
        assert!(test_file_config(None, root, Path::new("/proj/pkg/util_test.py")).is_some());
        assert_eq!(test_file_config(None, root, Path::new("/proj/main.py")), None);
        // A stored configuration for the file is reused (its keywords apply).
        let mut store = RunConfigStore::default();
        let mut stored = RunConfig::for_pytest("tests/test_main.py", root);
        stored.temporary = false;
        stored.kind = RunConfigKind::Pytest { target: "tests/test_main.py".into(), keywords: "slow".into() };
        stored.name = "slow tests".into();
        store.upsert(stored.clone());
        assert_eq!(test_file_config(Some(&store), root, Path::new("/proj/tests/test_main.py")), Some(stored));
    }

    /// QA: Ctrl+F2 and the toolbar ■ ignored Run with Coverage and Profile.
    #[test]
    fn stop_finds_coverage_and_profiler_runs() {
        assert_eq!(StopTarget::first_running([false, false, true, false, false]), Some(StopTarget::Coverage));
        assert_eq!(StopTarget::first_running([false, false, false, true, false]), Some(StopTarget::Profiler));
        assert_eq!(StopTarget::first_running([false, false, true, false, true]), Some(StopTarget::Coverage));
        assert_eq!(StopTarget::first_running([true, true, true, true, true]), Some(StopTarget::Tests));
        assert_eq!(StopTarget::first_running([false, false, false, false, true]), Some(StopTarget::Run));
        assert_eq!(StopTarget::first_running([false; 5]), None);
    }
}
