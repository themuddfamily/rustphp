//! Python Console execution from the editor (roadmap §2.11): *Execute
//! Selection in Python Console* (Alt+Shift+E), *Run File in Python Console*,
//! `#%%` code cells (*Run Cell*, ▶ on marker lines) and run configurations
//! with "Run with Python Console".

use super::*;
use crate::editor::console_code;

impl IdeApp {
    /// Starts the Python Console unless it is running: the project interpreter
    /// (or `python3`) with its virtualenv, PYTHONPATH holding the content and
    /// source roots. Returns whether the console runs; never starts in safe mode.
    pub(super) fn ensure_py_console(&mut self) -> bool {
        if self.py_console.is_running() {
            return true;
        }
        if self.safe_mode {
            return false;
        }
        let cwd = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let interpreter = self.project.as_ref().and_then(|p| p.interpreter.as_ref());
        let python = interpreter.map(|i| i.path.clone()).unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "python" } else { "python3" }));
        let mut env = crate::terminal_panel::venv_env(interpreter);
        let pythonpath = self.pythonpath_for(&RunConfig::default()).unwrap_or_else(|| cwd.to_string_lossy().into_owned());
        env.push(("PYTHONPATH".into(), pythonpath));
        self.py_console.start(&python, &cwd, &env, &cwd);
        self.py_console.is_running()
    }

    /// Shows the Python Console for code sent from the editor, starting it when
    /// needed; false (with a status message) when it cannot run.
    fn console_for_editor_code(&mut self) -> bool {
        if self.safe_mode {
            self.set_status("Safe mode: this project is not trusted yet (File → Trust Project to allow running code)");
            return false;
        }
        let running = self.ensure_py_console();
        self.bottom = Some(BottomTool::PythonConsole);
        if !running {
            let why = self.py_console.start_error().unwrap_or("the interpreter did not start").to_string();
            self.set_status(format!("Python Console: {why}"));
        }
        running
    }

    /// *Execute Selection in Python Console* (Alt+Shift+E): the selection, or
    /// the statement on the caret line, after which the caret moves below it so
    /// repeated presses step through the file. The editor keeps the focus.
    pub(super) fn execute_selection_in_console(&mut self) {
        let Some(i) = self.active.filter(|&i| i < self.tabs.len()) else {
            self.set_status("Open a file to execute code in the Python Console");
            return;
        };
        let fragment = console_code::fragment_at_caret(&mut self.tabs[i].state);
        if !fragment.code.is_empty() {
            if !self.console_for_editor_code() {
                return;
            }
            self.py_console.execute_fragment(&fragment.code);
        }
        if let Some(pos) = fragment.next_caret {
            self.tabs[i].state.move_primary_to(pos);
        }
        self.focus_editor = true;
    }

    /// *Run File in Python Console*: saves, then runs the active Python file
    /// with `runfile` in its directory; its variables stay in the console.
    pub(super) fn run_file_in_console(&mut self) {
        let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()).filter(|p| !p.starts_with("<typeshed>") && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "py" || e == "pyw"));
        let Some(path) = path else {
            self.set_status("Run File in Python Console works on Python files");
            return;
        };
        self.save_all();
        if !self.console_for_editor_code() {
            return;
        }
        let wdir = path.parent().map(Path::to_path_buf);
        self.py_console.run_file(&path, &[], wdir.as_deref(), &[]);
    }

    /// *Run Cell* / *Run Cell and Select Below* for the `#%%` cell at the caret.
    pub(super) fn run_cell_at_caret(&mut self, advance: bool) {
        let Some(i) = self.active.filter(|&i| i < self.tabs.len()) else { return };
        let line = self.tabs[i].state.doc.line_of(self.tabs[i].state.primary().head());
        self.run_cell(i, line, advance);
    }

    /// Runs the `#%%` cell of tab `i` that contains `line` (also the ▶ on a
    /// marker line); `advance` moves the caret into the next cell.
    pub(super) fn run_cell(&mut self, i: usize, line: usize, advance: bool) {
        if self.tabs[i].state.language != Language::Python {
            self.set_status("Code cells (#%%) are available in Python files");
            return;
        }
        let text = self.tabs[i].state.doc.text();
        let Some(cell) = console_code::cell_at(&text, line) else {
            self.set_status("No #%% code cells in this file");
            return;
        };
        let code = console_code::cell_code(&text, &cell);
        if code.is_empty() {
            self.set_status("The cell is empty");
        } else {
            if !self.console_for_editor_code() {
                return;
            }
            self.py_console.execute_fragment(&code);
        }
        if advance {
            if let Some(next) = cell.next {
                let state = &mut self.tabs[i].state;
                let target = (next + 1).min(state.doc.line_count().saturating_sub(1));
                state.move_primary_to(rustpy_core::Position::new(target as u32, 0));
            }
        }
        self.focus_editor = true;
    }

    /// The configuration that runs `script` from its editor or the Project view
    /// (Ctrl+Shift+F10, Ctrl+Shift+F9, the gutter ▶): the script's existing
    /// configuration, so "Run with Python Console", parameters and environment
    /// apply, else a new temporary one that does not replace another.
    pub(super) fn script_run_config(&self, script: &Path) -> RunConfig {
        let mut cfg = match &self.project {
            Some(p) => p.run_configs.context_config_for_script(script, &p.root),
            None => RunConfig::for_script(script),
        };
        // Scratch files run from the project root (with the project
        // interpreter) so they can import its modules.
        if cfg.temporary && crate::scratches::is_scratch(script) {
            if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                cfg.working_dir = Some(root);
            }
        }
        cfg
    }

    /// A Python-script configuration with "Run with Python Console" runs with
    /// `runfile` in the console (parameters, working directory and environment
    /// applied) instead of in a Run tab. False for any other configuration.
    pub(super) fn run_config_in_console(&mut self, cfg: &RunConfig) -> bool {
        let RunConfigKind::Python { script } = &cfg.kind else { return false };
        if !cfg.run_with_console {
            return false;
        }
        if let Some(p) = &mut self.project {
            p.run_configs.upsert(cfg.clone());
            let _ = p.run_configs.save(&p.root);
        }
        self.save_all();
        if !self.console_for_editor_code() {
            return true;
        }
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let wdir = cfg.working_dir.clone().unwrap_or(root);
        let script = if script.is_absolute() { script.clone() } else { wdir.join(script) };
        let args = RunConfig::split_args(&cfg.parameters);
        let env: Vec<(String, String)> = cfg.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        self.py_console.run_file(&script, &args, Some(&wdir), &env);
        true
    }
}
