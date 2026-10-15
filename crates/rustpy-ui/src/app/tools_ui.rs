//! External Tools and File Watchers in the application (Settings › Tools):
//! the macro values of the active editor, the `$Prompt$` dialog, the tool
//! menus, and running a tool directly (no shell script) in the Run tool window.

use super::*;
use crate::external_tools::{self, InvocationError, MacroContext};
use rustpy_settings::ExternalTool;

/// `$Prompt$`: the value asked before a tool runs.
pub(super) struct ToolPromptState {
    pub tool: ExternalTool,
    pub file: Option<PathBuf>,
    pub value: String,
}

impl IdeApp {
    /// Macro values for `file` (default: the active editor's file). Caret and
    /// selection come from the active editor when it shows that file.
    pub(super) fn macro_context(&self, file: Option<&Path>) -> MacroContext {
        let tab = self.active.and_then(|i| self.tabs.get(i));
        let file = file
            .map(Path::to_path_buf)
            .or_else(|| tab.and_then(|t| t.state.path.clone()));
        let tab = tab.filter(|t| t.state.path.is_some() && t.state.path == file);
        let mut ctx = MacroContext {
            file,
            project_root: self.project.as_ref().map(|p| p.root.clone()),
            interpreter: self
                .project
                .as_ref()
                .and_then(|p| p.interpreter.as_ref())
                .map(|i| i.path.clone()),
            ..Default::default()
        };
        if let Some(t) = tab {
            let s = &t.state;
            let pos = s.primary_position();
            ctx.line = Some(pos.line as usize + 1);
            ctx.column = Some(pos.column as usize + 1);
            let range = s.primary().range();
            if !range.is_empty() {
                let text = s.doc.text();
                ctx.selected_text = text
                    .get(usize::from(range.start())..usize::from(range.end()))
                    .map(str::to_string);
                ctx.selection_lines = Some((
                    s.doc.line_of(range.start()) + 1,
                    s.doc.line_of(range.end()) + 1,
                ));
            }
        }
        ctx
    }

    /// Runs an External Tool on `file` (default: the active editor's file),
    /// asking for `$Prompt$` first when the tool uses it.
    pub(super) fn run_tool(
        &mut self,
        tool: ExternalTool,
        file: Option<PathBuf>,
        prompt: Option<String>,
    ) {
        let mut ctx = self.macro_context(file.as_deref());
        // The clipboard is read only for tools that use it.
        if [&tool.program, &tool.arguments, &tool.working_dir]
            .iter()
            .any(|s| s.contains("$ClipboardContent$"))
        {
            ctx.clipboard = self.clipboard_text();
        }
        ctx.prompt = prompt;
        match external_tools::tool_invocation(&tool, &ctx) {
            Ok(inv) => self.run_invocation(&tool.name, inv, tool.show_console),
            Err(InvocationError::NeedsPrompt) => {
                self.dialog = Dialog::ToolPrompt(Box::new(ToolPromptState {
                    tool,
                    file,
                    value: String::new(),
                }))
            }
            Err(InvocationError::NoProgram) => self.set_status(format!(
                "External tool \"{}\" has no program (Settings › Tools › External Tools)",
                tool.name
            )),
        }
    }

    /// Runs the configured tool called `name`.
    fn run_tool_named(&mut self, name: &str, file: Option<PathBuf>) {
        match self
            .settings
            .external_tools
            .iter()
            .find(|t| t.name == name)
            .cloned()
        {
            Some(tool) => self.run_tool(tool, file, None),
            None => self.set_status(format!("No external tool named \"{name}\"")),
        }
    }

    /// Starts a tool's process in the Run tool window. Tools are not run
    /// configurations: they are not listed or selected in the run
    /// configuration chooser, so Shift+F10 keeps running what it ran before.
    fn run_invocation(&mut self, name: &str, inv: external_tools::Invocation, show_console: bool) {
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        let working_dir = inv
            .working_dir
            .map(|d| root.join(d))
            .unwrap_or_else(|| root.clone());
        let cfg = RunConfig {
            name: name.to_string(),
            kind: RunConfigKind::Program {
                program: inv.program,
                args: inv.args,
            },
            working_dir: Some(working_dir),
            temporary: true,
            add_content_roots: false,
            add_source_roots: false,
            ..Default::default()
        };
        self.start_program_session(cfg, show_console);
    }

    /// Spawns a [`RunConfigKind::Program`] configuration as a Run tool window tab.
    pub(super) fn start_program_session(&mut self, cfg: RunConfig, show: bool) {
        if self.safe_mode {
            self.set_status("Safe mode: external tools are disabled until the project is trusted");
            return;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            self.set_status("Open a project to run external tools");
            return;
        };
        if show {
            // As in PyCharm, documents are saved before a tool runs (a File
            // Watcher runs right after its file was saved).
            if !self.save_all() {
                return;
            }
        }
        let id = self.next_session_id;
        self.next_session_id += 1;
        self.run_panel
            .add_session(RunSession::spawn(id, &cfg, None, &root));
        if show {
            self.bottom = Some(BottomTool::Run);
        }
    }

    /// File Watchers: runs the enabled watchers whose pattern matches the saved file.
    pub(super) fn run_file_watchers(&mut self, path: &Path) {
        if self.safe_mode { return; }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let watchers: Vec<rustpy_settings::FileWatcher> = self
            .settings
            .file_watchers
            .iter()
            .filter(|w| w.enabled && rustpy_settings::editorconfig::glob_match(&w.pattern, &name))
            .cloned()
            .collect();
        for w in watchers {
            let ctx = self.macro_context(Some(path));
            match external_tools::build_invocation(&w.program, &w.arguments, "", &ctx, |p| {
                p.is_file()
            }) {
                Ok(inv) => self.run_invocation(&format!("File watcher: {}", w.name), inv, false),
                Err(InvocationError::NeedsPrompt) => self.set_status(format!(
                    "File watcher \"{}\": $Prompt$ cannot be used in a file watcher",
                    w.name
                )),
                Err(InvocationError::NoProgram) => {
                    self.set_status(format!("File watcher \"{}\" has no program", w.name))
                }
            }
        }
    }

    /// Once per frame: offers the tools to the context menus, runs a tool
    /// chosen in a menu.
    pub(super) fn external_tools_tick(&mut self, ctx: &egui::Context) {
        external_tools::publish(ctx, &self.settings.external_tools, &self.keymap);
        if let Some(t) = self.pending_tool.take() {
            self.run_tool(t, None, None);
        }
        if let Some(req) = external_tools::take_request(ctx) {
            self.run_tool_named(&req.name, req.file);
        }
        // A tool's own shortcut, never a key the keymap binds: those ran their
        // action already, or are editor actions the editor runs later this frame.
        if matches!(self.dialog, Dialog::None) {
            if let Some(name) =
                external_tools::take_shortcut(ctx, &self.settings.external_tools, &self.keymap)
            {
                self.run_tool_named(&name, None);
            }
        }
    }

    /// The `$Prompt$` dialog: OK runs the tool with the value.
    pub(super) fn tool_prompt_dialog(&mut self, ctx: &egui::Context, mut st: Box<ToolPromptState>) {
        let mut open = true;
        let (mut ok, mut cancel) = (false, false);
        egui::Window::new(format!("Run {}", st.tool.name))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Enter the value for $Prompt$:");
                let r = ui.add(egui::TextEdit::singleline(&mut st.value).desired_width(360.0));
                r.request_focus();
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    ok = true;
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        ok = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if ok {
            let ToolPromptState { tool, file, value } = *st;
            self.run_tool(tool, file, Some(value));
            self.focus_editor = true;
        } else if open && !cancel {
            self.dialog = Dialog::ToolPrompt(st);
        } else {
            self.focus_editor = true;
        }
    }
}
