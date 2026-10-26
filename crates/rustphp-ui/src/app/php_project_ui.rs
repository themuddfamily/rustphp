//! New Project › PHP project types (rustphp's PHP generators): an empty PHP
//! project, a Composer package, `composer create-project` from a Packagist
//! template (Laravel, Symfony, …), a WordPress plugin and a Drupal module.
//! `composer create-project` runs in the background; its output is shown in
//! the dialog and the project opens when it finishes.

use super::project_dialogs::FileBrowser;
use super::*;
use crate::a11y::AccessibleCombo;
use crate::i18n::tr_static;
use rustphp_project::php::project_types::{
    self as types, ExistingFilesServer, PhpProjectOptions, PhpProjectPlan, PhpProjectType,
    COMPOSER_TEMPLATES,
};
use std::io::BufRead;
use std::sync::{Arc, Mutex};

/// A running `composer create-project`.
pub(super) struct CreateProjectJob {
    lines: crossbeam_channel::Receiver<String>,
    done: crossbeam_channel::Receiver<Result<(), String>>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    root: PathBuf,
    plan: PhpProjectPlan,
    git_init: bool,
}

impl Drop for CreateProjectJob {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

pub(super) struct NewPhpProjectState {
    pub browser: FileBrowser,
    pub kind: PhpProjectType,
    pub options: PhpProjectOptions,
    pub git_init: bool,
    /// "PHP Project from Existing Files": the web server scenario.
    pub server: ExistingFilesServer,
    pub output: Vec<String>,
    pub job: Option<CreateProjectJob>,
    pub error: Option<String>,
}

impl NewPhpProjectState {
    pub fn new(start: PathBuf, kind: PhpProjectType) -> Self {
        Self {
            browser: FileBrowser::for_creation(start),
            kind,
            options: PhpProjectOptions {
                name: "untitled".into(),
                ..Default::default()
            },
            git_init: false,
            server: ExistingFilesServer::None,
            output: Vec::new(),
            job: None,
            error: None,
        }
    }
}

/// Output lines, the exit result and the process of a started create-project.
type StartedJob = (
    crossbeam_channel::Receiver<String>,
    crossbeam_channel::Receiver<Result<(), String>>,
    Arc<Mutex<Option<std::process::Child>>>,
);

fn start_create_project(
    composer: &Path,
    args: &[String],
    cwd: &Path,
) -> Result<StartedJob, String> {
    let mut command = std::process::Command::new(composer);
    command
        .args(args)
        .current_dir(cwd)
        .env("COMPOSER_NO_INTERACTION", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start {}: {e}", composer.display()))?;
    let (line_tx, lines) = crossbeam_channel::unbounded();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = line_tx.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stream)
                .lines()
                .map_while(Result::ok)
            {
                // Composer's --ansi colours: keep the text.
                let plain = strip_ansi(&line);
                if tx.send(plain).is_err() {
                    break;
                }
            }
        });
    }
    let child = Arc::new(Mutex::new(Some(child)));
    let (done_tx, done) = crossbeam_channel::bounded(1);
    let waiter = child.clone();
    std::thread::spawn(move || loop {
        let status = {
            let mut guard = waiter.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => Some(Ok(status)),
                Some(Err(e)) => Some(Err(e.to_string())),
                Some(Ok(None)) => None,
                None => Some(Err("cancelled".into())),
            }
        };
        match status {
            Some(Ok(status)) if status.success() => {
                let _ = done_tx.send(Ok(()));
                return;
            }
            Some(Ok(status)) => {
                let _ = done_tx.send(Err(format!("composer create-project failed ({status})")));
                return;
            }
            Some(Err(e)) => {
                let _ = done_tx.send(Err(e));
                return;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    });
    Ok((lines, done, child))
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

impl IdeApp {
    /// File › New Project / Welcome › New Project always starts with PHP project
    /// types. Python-enabled builds offer the legacy wizard as an opt-in link.
    pub(super) fn open_new_project_dialog(&mut self, kind: Option<PhpProjectType>) {
        self.dialog = Dialog::NewPhpProject(Box::new(NewPhpProjectState::new(
            self.project_creation_directory(),
            kind.unwrap_or_default(),
        )));
    }

    pub(super) fn new_php_project_dialog(
        &mut self,
        ctx: &egui::Context,
        mut st: Box<NewPhpProjectState>,
    ) {
        let theme = self.theme.clone();
        // A running create-project: collect output, finish when it ends.
        let mut finished: Option<Result<(), String>> = None;
        if let Some(job) = &st.job {
            st.output.extend(job.lines.try_iter());
            if let Ok(result) = job.done.try_recv() {
                // Late lines after exit.
                std::thread::sleep(std::time::Duration::from_millis(50));
                st.output.extend(job.lines.try_iter());
                finished = Some(result);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if st.output.len() > 2000 {
            let excess = st.output.len() - 2000;
            st.output.drain(..excess);
        }
        if let Some(result) = finished {
            let job = st.job.take().expect("job");
            match result.and_then(|()| self.finish_php_project(&job.root, &job.plan, job.git_init))
            {
                Ok(()) => return,
                Err(e) => st.error = Some(e),
            }
        }
        let running = st.job.is_some();
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        let mut python = false;
        egui::Window::new(tr_static("New PHP Project"))
            .collapsible(false)
            .resizable(true)
            .vscroll(true)
            .default_size([680.0, 520.0])
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label(egui::RichText::new(tr_static("Project type")).strong());
                        egui::ComboBox::from_id_salt("new_php_project_kind")
                            .height(420.0)
                            .selected_text(tr_static(st.kind.label()))
                            .show_ui(ui, |ui| {
                                for kind in PhpProjectType::ALL {
                                    ui.selectable_value(&mut st.kind, kind, tr_static(kind.label()))
                                        .on_hover_text(tr_static(kind.description()));
                                }
                            })
                            .response
                            .combo_labelled(&label);
                        if crate::PYTHON && ui.button(tr_static("Python and web projects…")).clicked() {
                            python = true;
                        }
                    });
                    ui.label(egui::RichText::new(tr_static(st.kind.description())).color(theme.text_dim));
                    let existing = st.kind == PhpProjectType::ExistingFiles;
                    if existing {
                        existing_files_ui(ui, &mut st.server);
                    }
                    egui::Grid::new("new_php_project_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        if existing {
                            return;
                        }
                        let label = ui.label(tr_static("Name:"));
                        let name = ui.add(egui::TextEdit::singleline(&mut st.options.name).desired_width(300.0)).labelled_by(label.id);
                        if ui.memory(|m| m.focused().is_none()) {
                            name.request_focus();
                        }
                        ui.end_row();
                        ui.label(tr_static("Location:"));
                        ui.label(egui::RichText::new(st.browser.dir.join(st.options.name.trim()).display().to_string()).color(theme.text_dim));
                        ui.end_row();
                        match st.kind {
                            PhpProjectType::ComposerPackage => {
                                let label = ui.label(tr_static("Package name:"));
                                let hint = types::package_name(&PhpProjectOptions { package: String::new(), ..st.options.clone() });
                                ui.add(egui::TextEdit::singleline(&mut st.options.package).hint_text(hint).desired_width(300.0)).labelled_by(label.id);
                                ui.end_row();
                                let label = ui.label(tr_static("Namespace:"));
                                ui.add(egui::TextEdit::singleline(&mut st.options.namespace).desired_width(300.0)).labelled_by(label.id);
                                ui.end_row();
                                let label = ui.label(tr_static("PHP version constraint:"));
                                ui.add(egui::TextEdit::singleline(&mut st.options.php_constraint).desired_width(300.0)).labelled_by(label.id);
                                ui.end_row();
                            }
                            PhpProjectType::ComposerProject => {
                                let label = ui.label(tr_static("Packagist template:"));
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(&mut st.options.template).desired_width(220.0)).labelled_by(label.id);
                                    egui::ComboBox::from_id_salt("php_composer_template")
                                        .selected_text(tr_static("Popular"))
                                        .show_ui(ui, |ui| {
                                            for (package, description) in COMPOSER_TEMPLATES {
                                                if ui.selectable_label(st.options.template == *package, format!("{package} — {description}")).clicked() {
                                                    st.options.template = package.to_string();
                                                }
                                            }
                                        })
                                        .response
                                        .combo_named(tr_static("Popular templates"));
                                });
                                ui.end_row();
                                let label = ui.label(tr_static("Version (optional):"));
                                ui.add(egui::TextEdit::singleline(&mut st.options.template_version).hint_text("^11.0").desired_width(160.0)).labelled_by(label.id);
                                ui.end_row();
                            }
                            PhpProjectType::Laravel | PhpProjectType::Symfony => {
                                let label = ui.label(tr_static("Version (optional):"));
                                ui.add(egui::TextEdit::singleline(&mut st.options.template_version).desired_width(160.0)).labelled_by(label.id);
                                ui.end_row();
                            }
                            _ => {}
                        }
                    });
                    if st.kind.uses_create_project() {
                        let composer = types::find_composer(None);
                        ui.label(egui::RichText::new(match &composer {
                            Some(path) => format!("{} {}", tr_static("Runs composer create-project with"), path.display()),
                            None => tr_static("Composer was not found on PATH; install it to create this project.").to_string(),
                        }).color(if composer.is_some() { theme.text_dim } else { theme.error }));
                    }
                    ui.label(egui::RichText::new(tr_static(if existing { "Project folder (existing sources)" } else { "Parent directory" })).strong());
                    let _ = st.browser.ui(ui, &theme, false, 170.0);
                    ui.checkbox(&mut st.git_init, tr_static("Create Git repository"));
                });
                if running || !st.output.is_empty() {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if running {
                            ui.spinner();
                            ui.label(tr_static("composer create-project is running…"));
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("php_create_project_output").max_height(160.0).stick_to_bottom(true).show(ui, |ui| {
                        for line in &st.output {
                            ui.monospace(line);
                        }
                    });
                }
                if let Some(e) = &st.error {
                    ui.colored_label(theme.error, e);
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr_static("Cancel")).clicked() {
                        cancel = true;
                    }
                    let ready = st.kind == PhpProjectType::ExistingFiles || !st.options.name.trim().is_empty();
                    if ui.add_enabled(!running && ready, egui::Button::new(tr_static("Create"))).clicked() {
                        create = true;
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
            });
        if python {
            self.dialog =
                Dialog::NewProject(Box::new(NewProjectState::new(st.browser.dir.clone())));
            return;
        }
        if create {
            st.error = None;
            match self.start_php_project(&mut st) {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => st.error = Some(e),
            }
        }
        if open && !cancel {
            self.dialog = Dialog::NewPhpProject(st);
        } else {
            // Dropping a running job kills composer.
            self.focus_editor = true;
        }
    }

    /// Validates and creates the project; `Ok(true)` when it is open already,
    /// `Ok(false)` when `composer create-project` started.
    fn start_php_project(&mut self, st: &mut NewPhpProjectState) -> Result<bool, String> {
        if st.kind == PhpProjectType::ExistingFiles {
            return self.open_existing_php_project(st).map(|()| true);
        }
        let name = st.options.name.trim().to_string();
        if name.is_empty() || matches!(name.as_str(), "." | "..") || name.contains(['/', '\\']) {
            return Err("Enter a project name without directory separators".into());
        }
        let parent =
            rustphp_settings::project_directory::validate(Path::new(st.browser.path_input.trim()))?;
        let root = parent.join(&name);
        if root.exists()
            && std::fs::read_dir(&root)
                .map_err(|e| e.to_string())?
                .next()
                .is_some()
        {
            return Err(format!(
                "{} already exists and is not empty",
                root.display()
            ));
        }
        let plan = types::plan(st.kind, &st.options, &root)?;
        if let Some(args) = &plan.create_project {
            let composer = types::find_composer(None).ok_or("Composer was not found on PATH")?;
            std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
            let (lines, done, child) = start_create_project(&composer, args, &parent)?;
            st.output = vec![format!("$ composer {}", args.join(" "))];
            st.job = Some(CreateProjectJob {
                lines,
                done,
                child,
                root,
                plan,
                git_init: st.git_init,
            });
            return Ok(false);
        }
        if plan.download_wordpress {
            std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            let (line_tx, lines) = crossbeam_channel::unbounded();
            let (done_tx, done) = crossbeam_channel::bounded(1);
            let target = root.clone();
            std::thread::spawn(move || {
                let progress = |line: String| {
                    let _ = line_tx.send(line);
                };
                let result = rustphp_project::php::wordpress::download_latest(&target, &progress)
                    .map(|_| ());
                let _ = done_tx.send(result);
            });
            st.output = vec![format!("WordPress → {}", root.display())];
            st.job = Some(CreateProjectJob {
                lines,
                done,
                child: Arc::new(Mutex::new(None)),
                root,
                plan,
                git_init: st.git_init,
            });
            return Ok(false);
        }
        if !self.save_all() {
            return Err("Save or close the modified files first".into());
        }
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        types::write_files(&plan, &root).map_err(|e| e.to_string())?;
        self.finish_php_project(&root, &plan, st.git_init)?;
        Ok(true)
    }

    /// "PHP Project from Existing Files": the chosen folder becomes the
    /// project; a web server scenario adds a deployment server.
    fn open_existing_php_project(&mut self, st: &NewPhpProjectState) -> Result<(), String> {
        let folder = PathBuf::from(st.browser.path_input.trim());
        if let Some(problem) = types::existing_folder_problem(&folder) {
            return Err(problem);
        }
        st.server.validate()?;
        if !self.save_all() {
            return Err("Save or close the modified files first".into());
        }
        let folder = folder.canonicalize().map_err(|e| e.to_string())?;
        if let Some(server) =
            rustphp_deploy::php_interpreter::server_for_existing_files(&st.server, &folder)
        {
            let mut config = rustphp_deploy::config::DeploymentConfig::load(&folder)
                .map_err(|e| format!("{e:#}"))?;
            let mut server = server;
            let base = server.name.clone();
            let mut n = 2;
            while config.servers.iter().any(|s| s.name == server.name) {
                server.name = format!("{base} ({n})");
                n += 1;
            }
            config.default_server = Some(server.name.clone());
            config.servers.push(server);
            config.save(&folder).map_err(|e| format!("{e:#}"))?;
        }
        let plan = types::plan(
            PhpProjectType::ExistingFiles,
            &PhpProjectOptions {
                name: folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "project".into()),
                ..Default::default()
            },
            &folder,
        )?;
        self.finish_php_project(&folder, &plan, st.git_init)
    }

    /// Opens the created project (trusted: the user just made it) and its main file.
    fn finish_php_project(
        &mut self,
        root: &Path,
        plan: &PhpProjectPlan,
        git_init: bool,
    ) -> Result<(), String> {
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if !plan.runs.is_empty() {
            use rustphp_project::project_templates::TemplateProgram;
            let mut store = RunConfigStore::load(&root);
            for run in &plan.runs {
                let program =
                    match &run.program {
                        TemplateProgram::Npm => super::project_setup::find_on_path("npm")
                            .unwrap_or_else(|| "npm".into()),
                        TemplateProgram::Node => super::project_setup::find_on_path("node")
                            .unwrap_or_else(|| "node".into()),
                        TemplateProgram::External(path) => path.clone(),
                        TemplateProgram::Python => continue,
                    };
                let config = RunConfig {
                    name: run.name.clone(),
                    kind: RunConfigKind::Program {
                        program,
                        args: run.args.clone(),
                    },
                    working_dir: Some(root.clone()),
                    env: run.environment.clone(),
                    ..Default::default()
                };
                store.upsert(config);
            }
            // The development server is the configuration to start with.
            store.selected = plan
                .runs
                .iter()
                .find(|run| run.args == ["run", "dev"])
                .or(plan.runs.first())
                .map(|run| run.name.clone());
            store.save(&root).map_err(|e| e.to_string())?;
        }
        if git_init && !root.join(".git").exists() {
            let _ = std::process::Command::new(rustphp_vcs::git_program())
                .args(["init", "-q"])
                .current_dir(&root)
                .stdin(std::process::Stdio::null())
                .status();
        }
        if self.settings.trust_project(&root) {
            self.settings.save().map_err(|e| e.to_string())?;
        }
        self.open_project(&root);
        if !self.project.as_ref().is_some_and(|p| p.root == root) {
            return Err(format!(
                "{} was created but could not be opened",
                root.display()
            ));
        }
        let file = plan.open.as_ref().map(|p| root.join(p)).or_else(|| {
            ["public/index.php", "index.php", "src/Kernel.php"]
                .iter()
                .map(|p| root.join(p))
                .find(|p| p.is_file())
        });
        if let Some(file) = file.filter(|f| f.is_file()) {
            self.open_file(&file);
        }
        self.focus_editor = true;
        Ok(())
    }
}

/// The web server questions of "PHP Project from Existing Files".
fn existing_files_ui(ui: &mut egui::Ui, server: &mut ExistingFilesServer) {
    let mut index = server.index();
    for (i, label) in ExistingFilesServer::LABELS.iter().enumerate() {
        ui.radio_value(&mut index, i, tr_static(label));
    }
    if index != server.index() {
        *server = ExistingFilesServer::from_index(index);
    }
    let row = |ui: &mut egui::Ui, label: &'static str, value: &mut String| {
        ui.horizontal(|ui| {
            let label = ui.label(tr_static(label));
            ui.add(egui::TextEdit::singleline(value).desired_width(280.0))
                .labelled_by(label.id);
        });
    };
    let folder_row = |ui: &mut egui::Ui, folder: &mut PathBuf| {
        let mut text = folder.display().to_string();
        ui.horizontal(|ui| {
            let label = ui.label(tr_static("Web server document folder:"));
            if ui
                .add(egui::TextEdit::singleline(&mut text).desired_width(280.0))
                .labelled_by(label.id)
                .changed()
            {
                *folder = PathBuf::from(text.trim());
            }
        });
    };
    match server {
        ExistingFilesServer::None => {}
        ExistingFilesServer::LocalInPlace { url } => row(ui, "Project URL:", url),
        ExistingFilesServer::LocalCopy { folder, url }
        | ExistingFilesServer::Mounted { folder, url } => {
            folder_row(ui, folder);
            row(ui, "Project URL:", url);
        }
        ExistingFilesServer::Remote {
            sftp,
            host,
            port,
            user,
            root_path,
            url,
        } => {
            ui.horizontal(|ui| {
                ui.radio_value(sftp, true, "SFTP");
                ui.radio_value(sftp, false, "FTP");
            });
            row(ui, "Host:", host);
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("Port:"));
                ui.add(egui::DragValue::new(port).range(1..=65535))
                    .labelled_by(label.id);
            });
            row(ui, "User name:", user);
            row(ui, "Root path:", root_path);
            row(ui, "Project URL:", url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_starts_with_php_types_in_both_feature_modes() {
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_new_project_dialog(None);
        assert!(matches!(
            &app.dialog,
            Dialog::NewPhpProject(state) if state.kind == PhpProjectType::default()
        ));
        for kind in PhpProjectType::ALL {
            app.open_new_project_dialog(Some(kind));
            assert!(matches!(
                &app.dialog,
                Dialog::NewPhpProject(state) if state.kind == kind
            ));
        }
    }

    #[test]
    fn ansi_codes_are_stripped() {
        assert_eq!(
            strip_ansi("\u{1b}[32mInstalling\u{1b}[39m psr/log"),
            "Installing psr/log"
        );
    }

    #[test]
    fn existing_files_open_with_a_deployment_server() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("legacy");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("index.php"), "<?php echo 1;\n").unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        let mut st = NewPhpProjectState::new(folder.clone(), PhpProjectType::ExistingFiles);
        st.browser.path_input = folder.display().to_string();
        st.server = ExistingFilesServer::LocalInPlace {
            url: "http://localhost/legacy".into(),
        };
        assert_eq!(app.start_php_project(&mut st), Ok(true));
        assert_eq!(
            app.project.as_ref().map(|p| p.root.clone()),
            Some(folder.clone())
        );
        let config = rustphp_deploy::config::DeploymentConfig::load(&folder).unwrap();
        assert_eq!(config.servers.len(), 1);
        assert_eq!(config.default_server.as_deref(), Some("Local web server"));
        assert_eq!(
            config.servers[0].web_url.as_deref(),
            Some("http://localhost/legacy")
        );
        assert!(app
            .tabs
            .iter()
            .any(|t| t.state.path.as_deref() == Some(folder.join("index.php").as_path())));
        let mut missing = NewPhpProjectState::new(folder.clone(), PhpProjectType::ExistingFiles);
        missing.browser.path_input = folder.join("nope").display().to_string();
        assert!(app.start_php_project(&mut missing).is_err());
    }

    #[test]
    fn web_project_types_get_npm_run_configurations() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        let mut st = NewPhpProjectState::new(parent.clone(), PhpProjectType::Vue);
        st.options.name = "front".into();
        st.browser.path_input = parent.display().to_string();
        assert_eq!(app.start_php_project(&mut st), Ok(true));
        let root = parent.join("front");
        assert!(root.join("src/App.vue").is_file());
        let store = RunConfigStore::load(&root);
        assert_eq!(
            store.selected.as_deref(),
            Some("Frontend development server")
        );
        assert!(store.configs.len() >= 3, "{:?}", store.configs.len());
    }

    #[test]
    fn composer_package_project_is_created_and_opened() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        let mut st = NewPhpProjectState::new(parent.clone(), PhpProjectType::ComposerPackage);
        st.options.name = "shop".into();
        st.browser.path_input = parent.display().to_string();
        assert_eq!(app.start_php_project(&mut st), Ok(true));
        let root = parent.join("shop");
        assert!(root.join("composer.json").is_file());
        assert_eq!(
            app.project.as_ref().map(|p| p.root.clone()),
            Some(root.clone())
        );
        // PSR-4 roots came from composer.json when the project opened.
        let model = app.project.as_ref().unwrap().tree.model();
        assert_eq!(model.package_prefix(&root.join("src")), Some("App"));
        // A second project with the same name is refused.
        let mut again = NewPhpProjectState::new(parent.clone(), PhpProjectType::Empty);
        again.options.name = "shop".into();
        again.browser.path_input = parent.display().to_string();
        assert!(app
            .start_php_project(&mut again)
            .unwrap_err()
            .contains("not empty"));
    }
}
