//! Explicit trusted Python scripts run under the existing supervised process
//! owner. This is an IDE API bridge, not an OS sandbox like the WASM host.
use super::*;
use rustpy_plugins::runtime::{self, Capability, Request, Response, RuntimeManifest};
use std::{collections::BTreeSet, io::Write, time::Duration};
const SCRIPT_JOB: u64 = 1 << 63;
pub(super) struct Pending {
    task: rustpy_core::TaskHandle<Response>,
    request: Request,
    root: PathBuf,
    workspace: u64,
    document: Option<(rustpy_text::DocumentId, u64, usize)>,
    stopping: bool,
}
pub(super) struct State {
    pub source: String,
    consent: bool,
    pending: Option<Pending>,
    message: String,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(pending) = &self.pending {
            pending.task.cancel();
        }
    }
}
impl Default for State {
    fn default() -> Self {
        Self{source:"ide.notify('Hello from the IDE API')\nif ide.document:\n    print(ide.document['path'])\n".into(),consent:false,pending:None,message:String::new()}
    }
}
impl IdeApp {
    pub(super) fn plugin_script_jobs(&self) -> Vec<(u64, String)> {
        self.plugin_runtime
            .script
            .pending
            .iter()
            .map(|pending| (pending.task.id() | SCRIPT_JOB, "IDE Python script".into()))
            .collect()
    }
    pub(super) fn stop_plugin_script(&mut self, id: u64) -> bool {
        if let Some(pending) = self
            .plugin_runtime
            .script
            .pending
            .as_mut()
            .filter(|pending| pending.task.id() | SCRIPT_JOB == id)
        {
            pending.stopping = true;
            pending.task.cancel();
            true
        } else {
            false
        }
    }
    pub(super) fn stop_all_plugin_scripts(&mut self) {
        if let Some(pending) = self.plugin_runtime.script.pending.as_mut() {
            pending.stopping = true;
            pending.task.cancel();
        }
    }
    pub(super) fn retire_plugin_script(&mut self, ctx: &egui::Context) -> bool {
        self.stop_all_plugin_scripts();
        if let Some(pending) = self.plugin_runtime.script.pending.as_mut() {
            if pending.task.try_result().is_none() {
                ctx.request_repaint_after(Duration::from_millis(25));
                return true;
            }
        }
        self.plugin_runtime.script.pending = None;
        false
    }
    pub(super) fn run_ide_script(&mut self, action: Option<String>) {
        if self.project_safe_mode()
            || !self.plugin_runtime.script.consent
            || self.plugin_runtime.script.pending.is_some()
        {
            return;
        }
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let root = project.root.clone();
        let python = if self
            .settings
            .plugins
            .scripting_interpreter
            .trim()
            .is_empty()
        {
            project
                .interpreter
                .as_ref()
                .map(|interpreter| interpreter.path.clone())
        } else {
            Some(PathBuf::from(
                self.settings.plugins.scripting_interpreter.trim(),
            ))
        };
        let Some(python) = python else {
            self.plugin_runtime.script.message = "Select a Python interpreter first".into();
            return;
        };
        if self.plugin_runtime.script.source.len() > 64 * 1024 {
            self.plugin_runtime.script.message = "IDE scripts are limited to 64 KiB".into();
            return;
        }
        let document = self
            .active
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| usize::from(tab.state.doc.len()) <= 512 * 1024)
            .map(|tab| runtime::Document {
                path: tab
                    .state
                    .path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
                source: tab.state.doc.text(),
                version: tab.state.doc.version(),
                offset: usize::from(tab.state.primary().head()),
            });
        let captured = document.as_ref().and_then(|document| {
            self.active
                .and_then(|index| self.tabs.get(index))
                .map(|tab| (tab.state.doc.identity(), document.version, document.offset))
        });
        let request = Request {
            api_version: 1,
            event: if action.is_some() { "action" } else { "script" }.into(),
            action,
            document,
        };
        let result = (|| -> Result<_, String> {
            let directory = Settings::config_dir().join("plugin-scripts");
            std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
            let mut input =
                tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
            serde_json::to_writer(
                &mut input,
                &serde_json::json!({"script":self.plugin_runtime.script.source,"request":request}),
            )
            .map_err(|e| e.to_string())?;
            input.flush().map_err(|e| e.to_string())?;
            let source_request = request.clone();
            let worker_root = root.clone();
            let task = rustpy_core::TaskManager::global()
                .task("IDE Python script")
                .spawn(move |progress| {
                    let mut command = std::process::Command::new(&python);
                    command
                        .args(["-I", "-S", "-c", include_str!("plugin_scripting.py")])
                        .arg(input.path())
                        .current_dir(worker_root)
                        .env_clear();
                    let (stdout, stderr) = rustpy_project::native_skeleton::supervised_tool(
                        &mut command,
                        progress.token(),
                        Duration::from_secs(10),
                        runtime::MAX_MESSAGE as u64,
                    )
                    .map_err(|error| rustpy_core::TaskError::Failed(error.to_string()))?;
                    let response: Response = serde_json::from_slice(&stdout).map_err(|error| {
                        rustpy_core::TaskError::Failed(format!(
                            "Invalid IDE script response: {error}; {}",
                            String::from_utf8_lossy(&stderr)
                        ))
                    })?;
                    let manifest = RuntimeManifest {
                        api_version: 1,
                        module: "script.wasm".into(),
                        capabilities: [
                            Capability::DocumentRead,
                            Capability::DocumentWrite,
                            Capability::Actions,
                            Capability::ToolWindows,
                            Capability::Inspections,
                            Capability::Completion,
                        ]
                        .into_iter()
                        .collect::<BTreeSet<_>>(),
                    };
                    runtime::validate_response(&response, &manifest, &source_request)
                        .map_err(rustpy_core::TaskError::Failed)?;
                    Ok(response)
                });
            Ok(Pending {
                task,
                request,
                root: root.clone(),
                workspace: self.file_session,
                document: captured,
                stopping: false,
            })
        })();
        match result {
            Ok(pending) => {
                self.plugin_runtime.script.pending = Some(pending);
                self.plugin_runtime.script.message = "Running under a 10-second deadline…".into();
            }
            Err(error) => self.plugin_runtime.script.message = error,
        }
    }
    pub(super) fn poll_plugin_script(&mut self, ctx: &egui::Context) {
        let trusted = !self.project_safe_mode();
        let Some(pending) = self.plugin_runtime.script.pending.as_mut() else {
            return;
        };
        let current = trusted
            && pending.workspace == self.file_session
            && self
                .project
                .as_ref()
                .is_some_and(|project| project.root == pending.root);
        if !current {
            pending.stopping = true;
            pending.task.cancel();
        }
        let Some(result) = pending.task.try_result() else {
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        };
        let pending = self.plugin_runtime.script.pending.take().unwrap();
        if !current || pending.stopping || pending.task.is_cancelled() {
            self.plugin_runtime.script.message =
                "IDE script cancelled; its editor results were discarded".into();
            return;
        }
        match result {
            Ok(response) => {
                self.plugin_runtime.script.message = response.status.clone();
                self.publish_plugin_response(
                    "ide-script",
                    &pending.request.event,
                    pending.document,
                    response,
                );
            }
            Err(error) => self.plugin_runtime.script.message = error.to_string(),
        }
    }
    pub(super) fn plugin_scripting_window(&mut self, ctx: &egui::Context) {
        let mut open = self.plugin_runtime.scripting;
        if !open {
            return;
        }
        egui::Window::new("IDE Scripting Console").open(&mut open).default_width(700.).show(ctx,|ui|{
            ui.colored_label(self.theme.warning,"Python scripts run with your OS permissions. They are supervised and cancellable, not sandboxed. WASM plugins use the separate isolated host.");
            ui.horizontal(|ui|{ui.label("Python executable (empty: selected SDK)");if ui.text_edit_singleline(&mut self.settings.plugins.scripting_interpreter).changed(){self.plugin_runtime.script.consent=false;self.stop_all_plugin_scripts();self.plugin_runtime.entries.remove("ide-script");let _=self.settings.save();}});
            if ui.add(egui::TextEdit::multiline(&mut self.plugin_runtime.script.source).code_editor().desired_rows(14)).changed(){self.plugin_runtime.script.consent=false;self.stop_all_plugin_scripts();self.plugin_runtime.entries.remove("ide-script");}
            ui.label("API: ide.document (path/source/version/offset), ide.notify(text), ide.replace(start,end,text), ide.inspect(...), ide.complete(...), ide.register_action(id,title), ide.tool_window(id,title,text,actions). Offsets are UTF-8 bytes. Action callbacks rerun this script with ide.event / ide.action.");
            ui.checkbox(&mut self.plugin_runtime.script.consent,"I authorize this script to run with my OS permissions");
            if ui.add_enabled(!self.project_safe_mode()&&self.plugin_runtime.script.consent&&self.plugin_runtime.script.pending.is_none(),egui::Button::new("Run script")).clicked(){self.run_ide_script(None);}
            if let Some(id)=self.plugin_script_jobs().first().map(|(id,_)|*id){if ui.button("Stop script").clicked(){self.stop_plugin_script(id);}}
            ui.label(&self.plugin_runtime.script.message);
        });
        self.plugin_runtime.scripting = open;
    }
}
