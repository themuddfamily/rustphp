//! Project lifecycle UI: Welcome screen, Open dialog (file browser), New
//! Project wizard (location, interpreter / virtualenv, main.py, git init),
//! Get from VCS (git clone), Close Project.

use super::*;

/// A small egui directory browser (no native dialogs, works under Xvfb).
#[derive(Clone)]
pub(super) struct FileBrowser {
    pub dir: PathBuf,
    pub path_input: String,
    pub entries: Vec<(PathBuf, bool)>,
    pub selected: Option<PathBuf>,
    pub show_hidden: bool,
    dirty: bool,
}

impl FileBrowser {
    pub fn new(dir: PathBuf) -> Self {
        let dir = if dir.is_dir() { dir } else { dirs_home() };
        Self { path_input: dir.display().to_string(), dir, entries: Vec::new(), selected: None, show_hidden: false, dirty: true }
    }

    fn refresh(&mut self) {
        self.dirty = false;
        self.entries.clear();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if !self.show_hidden && name.starts_with('.') {
                    continue;
                }
                let is_dir = p.is_dir();
                self.entries.push((p, is_dir));
            }
        }
        self.entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.file_name().cmp(&b.0.file_name())));
    }

    fn go(&mut self, dir: PathBuf) {
        if dir.is_dir() {
            self.dir = dir;
            self.path_input = self.dir.display().to_string();
            self.selected = None;
            self.dirty = true;
        }
    }

    /// Draws the browser; returns a path when the user double-clicks a file
    /// (or a directory when `pick_dirs`).
    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, pick_files: bool, height: f32) -> Option<PathBuf> {
        if self.dirty {
            self.refresh();
        }
        let mut chosen = None;
        ui.horizontal(|ui| {
            if ui.button("⬆").on_hover_text("Parent directory").clicked() {
                if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
                    self.go(p);
                }
            }
            if ui.button("⌂").on_hover_text("Home").clicked() {
                self.go(dirs_home());
            }
            let r = ui.add(egui::TextEdit::singleline(&mut self.path_input).desired_width(ui.available_width() - 120.0));
            if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let p = PathBuf::from(self.path_input.trim());
                if p.is_dir() {
                    self.go(p);
                } else if p.is_file() && pick_files {
                    chosen = Some(p);
                }
            }
            if ui.checkbox(&mut self.show_hidden, "Hidden").changed() {
                self.dirty = true;
            }
        });
        egui::ScrollArea::vertical().id_salt("file_browser").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
            let entries = self.entries.clone();
            for (p, is_dir) in entries {
                if !is_dir && !pick_files {
                    continue;
                }
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let selected = self.selected.as_ref() == Some(&p);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 3.0, theme.selection_bg);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 3.0, theme.hover_bg);
                }
                let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 14.0, rect.center().y), Vec2::new(14.0, 11.0));
                if is_dir {
                    ui.painter().rect_filled(icon_rect, 2.0, Color32::from_rgb(0xAF, 0xB1, 0xB3));
                    ui.painter().rect_filled(Rect::from_min_size(icon_rect.left_top(), Vec2::new(6.0, 3.0)).translate(Vec2::new(0.0, -2.0)), 1.0, Color32::from_rgb(0xAF, 0xB1, 0xB3));
                } else {
                    let r = Rect::from_center_size(icon_rect.center(), Vec2::new(10.0, 13.0));
                    ui.painter().rect_stroke(r, 1.0, Stroke::new(1.0, theme.text_dim), egui::StrokeKind::Inside);
                    if name.ends_with(".py") {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, "py", egui::FontId::proportional(7.0), theme.accent);
                    }
                }
                let color = if selected { Color32::WHITE } else if is_dir { theme.text } else { theme.text_dim };
                ui.painter().text(Pos2::new(rect.left() + 28.0, rect.center().y), Align2::LEFT_CENTER, &name, egui::FontId::proportional(13.0), color);
                if resp.double_clicked() {
                    if is_dir {
                        self.go(p.clone());
                    } else {
                        chosen = Some(p.clone());
                    }
                } else if resp.clicked() {
                    self.selected = Some(p.clone());
                }
            }
        });
        chosen
    }
}

/// `.gitignore` of a new project with Git: the environment, caches and the
/// per-user RustPy files. The shared ones stay committable (as the
/// `.rustpy/.gitignore` RustPy writes keeps them): `project.json` (content
/// roots and folder marks, so teammates who clone get the same layout), the
/// run configurations and the data sources.
pub(super) const NEW_PROJECT_GITIGNORE: &str = ".venv/\n__pycache__/\n*.pyc\n# RustPy: per-user files; the project structure, run configurations and data sources are shared\n.rustpy/*\n!.rustpy/project.json\n!.rustpy/runConfigurations.json\n!.rustpy/dataSources.json\n";

fn dirs_home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ProjectKind {
    Pure,
    Flask,
    FastApi,
    Django,
}

pub(super) struct NewProjectState {
    pub browser: FileBrowser,
    pub name: String,
    pub kind: ProjectKind,
    pub create_venv: bool,
    /// Create the environment with uv (`uv venv --seed`) instead of `python -m venv`.
    pub use_uv: bool,
    /// `uv` found on PATH.
    pub uv: Option<PathBuf>,
    /// `--system-site-packages`.
    pub inherit_site_packages: bool,
    pub base_interpreter: Option<PathBuf>,
    pub interpreters: Vec<Interpreter>,
    pub interp_rx: Option<crossbeam_channel::Receiver<Vec<Interpreter>>>,
    pub create_main: bool,
    pub git_init: bool,
    pub error: Option<String>,
}

impl NewProjectState {
    pub fn new(start: PathBuf) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::spawn(move || {
            let _ = tx.send(rustpy_run::discover_interpreters(None));
        });
        let uv = super::project_setup::find_on_path("uv");
        Self { browser: FileBrowser::new(start), name: "pythonProject".into(), kind: ProjectKind::Pure, create_venv: true, use_uv: false, uv, inherit_site_packages: false, base_interpreter: None, interpreters: Vec::new(), interp_rx: Some(rx), create_main: true, git_init: false, error: None }
    }
}

pub(super) struct CloneState {
    pub url: String,
    pub dir: String,
    pub rx: Option<crossbeam_channel::Receiver<Result<String, String>>>,
    pub log: String,
}

/// Does `dir` look like a project root worth auto-opening?
pub(super) fn looks_like_project(dir: &Path) -> bool {
    for marker in [".rustpy", ".git", "pyproject.toml", "setup.py", "requirements.txt", ".idea"] {
        if dir.join(marker).exists() {
            return true;
        }
    }
    std::fs::read_dir(dir).map(|rd| rd.flatten().any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("py"))).unwrap_or(false)
}

impl IdeApp {
    pub(super) fn welcome_screen(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, rgb(self.scheme.editor.background));
        let mut open_recent: Option<PathBuf> = None;
        let mut remove_recent: Option<PathBuf> = None;
        egui::Area::new(ui.id().with("welcome")).anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -40.0)).show(ui.ctx(), |ui| {
            ui.set_width(620.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("Welcome to RustPy").size(26.0).color(theme.text));
                ui.label(egui::RichText::new("A PyCharm-style IDE written in Rust").color(theme.text_dim));
                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new("New Project").min_size(Vec2::new(150.0, 34.0))).clicked() {
                        self.dialog = Dialog::NewProject(Box::new(NewProjectState::new(dirs_home())));
                    }
                    if ui.add(egui::Button::new("Open").min_size(Vec2::new(150.0, 34.0))).clicked() {
                        self.dialog = Dialog::OpenPath(Box::new(FileBrowser::new(dirs_home())));
                    }
                    if ui.add(egui::Button::new("Get from VCS").min_size(Vec2::new(150.0, 34.0))).clicked() {
                        self.dialog = Dialog::CloneRepo(Box::new(CloneState { url: String::new(), dir: dirs_home().display().to_string(), rx: None, log: String::new() }));
                    }
                });
                ui.add_space(18.0);
            });
            let recents = self.settings.recent_projects.clone();
            if !recents.is_empty() {
                ui.label(egui::RichText::new("Recent projects").strong().color(theme.text));
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for p in recents {
                        let exists = p.is_dir();
                        ui.horizontal(|ui| {
                            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                            let label = egui::RichText::new(name).color(if exists { theme.text } else { theme.text_disabled }).size(15.0);
                            if ui.add(egui::Label::new(label).sense(Sense::click())).clicked() && exists {
                                open_recent = Some(p.clone());
                            }
                            ui.label(egui::RichText::new(p.display().to_string()).color(theme.text_dim).small());
                            if ui.small_button("×").on_hover_text("Remove from list").clicked() {
                                remove_recent = Some(p.clone());
                            }
                        });
                    }
                });
            }
        });
        if let Some(p) = open_recent {
            self.request_open_project(&p);
        }
        if let Some(p) = remove_recent {
            self.settings.recent_projects.retain(|r| r != &p);
            let _ = self.settings.save();
        }
    }

    pub(super) fn close_project(&mut self) {
        self.save_workspace();
        self.save_all();
        self.cancel_project_tasks();
        self.forget_all_tabs();
        self.project = None;
        self.project_index.files.clear();
        self.bottom = None;
        self.debug = None;
        self.split = None;
        self.set_status("Project closed");
    }

    pub(super) fn open_path_dialog(&mut self, ctx: &egui::Context, mut browser: Box<FileBrowser>) {
        let theme = self.theme.clone();
        let mut open = true;
        let mut chosen: Option<PathBuf> = None;
        let mut cancel = false;
        egui::Window::new("Open File or Project").collapsible(false).resizable(true).default_size([640.0, 480.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.label(egui::RichText::new("Choose a directory to open it as a project, or a file to open it in the editor.").color(theme.text_dim));
            if let Some(p) = browser.ui(ui, &theme, true, 340.0) {
                chosen = Some(p);
            }
            ui.separator();
            ui.horizontal(|ui| {
                let sel = browser.selected.clone();
                let sel_text = sel.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| browser.dir.display().to_string());
                ui.label(egui::RichText::new(sel_text).color(theme.text_dim).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if ui.button("Open").clicked() {
                        chosen = Some(sel.unwrap_or_else(|| browser.dir.clone()));
                    }
                    if ui.button("Open Current Directory as Project").clicked() {
                        chosen = Some(browser.dir.clone());
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if let Some(p) = chosen {
            if p.is_dir() {
                self.request_open_project(&p);
            } else if p.is_file() {
                if self.project.is_none() {
                    let root = p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
                    self.open_project(&root);
                }
                self.open_file(&p);
            }
            self.focus_editor = true;
        } else if open && !cancel {
            self.dialog = Dialog::OpenPath(browser);
        } else {
            self.focus_editor = true;
        }
    }

    pub(super) fn new_project_dialog(&mut self, ctx: &egui::Context, mut st: Box<NewProjectState>) {
        let theme = self.theme.clone();
        if let Some(rx) = &st.interp_rx {
            if let Ok(found) = rx.try_recv() {
                st.interpreters = found;
                st.interp_rx = None;
                if st.base_interpreter.is_none() {
                    st.base_interpreter = st.interpreters.iter().find(|i| !i.is_venv).map(|i| i.path.clone()).or_else(|| st.interpreters.first().map(|i| i.path.clone()));
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new("New Project").collapsible(false).resizable(true).default_size([680.0, 520.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            egui::Grid::new("newproj_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Name:");
                let name = ui.add(egui::TextEdit::singleline(&mut st.name).desired_width(300.0));
                // Typing goes to the dialog's first field, never to the editor behind it.
                if ui.memory(|m| m.focused().is_none()) {
                    name.request_focus();
                }
                ui.end_row();
                ui.label("Location:");
                ui.label(egui::RichText::new(st.browser.dir.join(&st.name).display().to_string()).color(theme.text_dim));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Project type").strong());
                for (label, k) in [("Pure Python", ProjectKind::Pure), ("Flask", ProjectKind::Flask), ("FastAPI", ProjectKind::FastApi), ("Django", ProjectKind::Django)] {
                    ui.selectable_value(&mut st.kind, k, label);
                }
            });
            ui.label(egui::RichText::new("Parent directory").strong());
            let _ = st.browser.ui(ui, &theme, false, 170.0);
            ui.separator();
            ui.label(egui::RichText::new("Interpreter type").strong());
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.create_venv, true, "Project venv (.venv)");
                ui.radio_value(&mut st.create_venv, false, "Custom / system interpreter");
            });
            if st.create_venv {
                ui.horizontal(|ui| {
                    ui.label("Create with:");
                    ui.radio_value(&mut st.use_uv, false, "venv");
                    let has_uv = st.uv.is_some();
                    ui.add_enabled_ui(has_uv, |ui| ui.radio_value(&mut st.use_uv, true, "uv")).response.on_disabled_hover_text("uv was not found on PATH");
                    ui.checkbox(&mut st.inherit_site_packages, "Inherit global site-packages");
                });
                if st.kind != ProjectKind::Pure {
                    ui.label(egui::RichText::new("requirements.txt is installed into .venv once it exists (output in the Python Packages tool window).").color(theme.text_dim).small());
                }
            }
            ui.horizontal(|ui| {
                ui.label(if st.create_venv { "Base interpreter:" } else { "Interpreter:" });
                let current = st.base_interpreter.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(detecting…)".into());
                egui::ComboBox::from_id_salt("newproj_interp").selected_text(current).width(380.0).show_ui(ui, |ui| {
                    for i in &st.interpreters {
                        let label = format!("Python {} — {} ({})", i.version, i.path.display(), i.kind);
                        if ui.selectable_label(st.base_interpreter.as_ref() == Some(&i.path), label).clicked() {
                            st.base_interpreter = Some(i.path.clone());
                        }
                    }
                });
            });
            ui.checkbox(&mut st.create_main, "Create a welcome script (main.py)");
            ui.checkbox(&mut st.git_init, "Create Git repository");
            if let Some(e) = &st.error {
                ui.colored_label(theme.error, e);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if ui.add_enabled(!st.name.trim().is_empty(), egui::Button::new("Create")).clicked() {
                        create = true;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if create {
            let root = st.browser.dir.join(st.name.trim());
            match self.create_project(&root, &st) {
                Ok(()) => {
                    self.focus_editor = true;
                    return;
                }
                Err(e) => st.error = Some(e),
            }
        }
        if open && !cancel {
            self.dialog = Dialog::NewProject(st);
        } else {
            self.focus_editor = true;
        }
    }

    fn create_project(&mut self, root: &Path, st: &NewProjectState) -> Result<(), String> {
        if root.exists() && std::fs::read_dir(root).map(|mut d| d.next().is_some()).unwrap_or(false) {
            return Err(format!("{} already exists and is not empty", root.display()));
        }
        // The new project replaces this one: its editors are saved first.
        if self.tabs.iter().any(|t| t.state.doc.is_modified()) {
            self.save_all();
            let unsaved: Vec<String> = self.tabs.iter().filter(|t| t.state.doc.is_modified()).map(|t| t.state.title()).collect();
            if !unsaved.is_empty() {
                return Err(format!("Save or close these files first: {}", unsaved.join(", ")));
            }
        }
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let root = &root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if st.create_main {
            let main = "# This is a sample Python script.\n\n# Press Shift+F10 to execute it or replace it with your code.\n# Press Double Shift to search everywhere for classes, files, tool windows, actions, and settings.\n\n\ndef print_hi(name: str) -> None:\n    # Use a breakpoint in the code line below to debug your script.\n    print(f\"Hi, {name}\")  # Press Ctrl+F8 to toggle the breakpoint.\n\n\n# Press the green button in the gutter to run the script.\nif __name__ == \"__main__\":\n    print_hi(\"RustPy\")\n";
            std::fs::write(root.join("main.py"), main).map_err(|e| e.to_string())?;
        }
        if st.git_init {
            let _ = std::process::Command::new("git").arg("init").arg("-q").current_dir(root).output();
            let _ = std::fs::write(root.join(".gitignore"), NEW_PROJECT_GITIGNORE);
        }
        // Framework scaffolds (PyCharm Pro project types).
        let mut run_cfg: Option<RunConfig> = None;
        match st.kind {
            ProjectKind::Pure => {}
            ProjectKind::Flask => {
                std::fs::write(root.join("app.py"), "from flask import Flask\n\napp = Flask(__name__)\n\n\n@app.route(\"/\")\ndef index() -> str:\n    return \"Hello from Flask!\"\n\n\nif __name__ == \"__main__\":\n    app.run(debug=True)\n").map_err(|e| e.to_string())?;
                let _ = std::fs::create_dir_all(root.join("templates"));
                let _ = std::fs::create_dir_all(root.join("static"));
                std::fs::write(root.join("requirements.txt"), "flask>=3.0\n").map_err(|e| e.to_string())?;
                run_cfg = Some(RunConfig { name: "Flask (app.py)".into(), kind: rustpy_run::RunConfigKind::PythonModule { module: "flask".into() }, parameters: "--app app run --debug".into(), working_dir: Some(root.to_path_buf()), ..Default::default() });
            }
            ProjectKind::FastApi => {
                std::fs::write(root.join("main.py"), "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/\")\nasync def root() -> dict[str, str]:\n    return {\"message\": \"Hello from FastAPI!\"}\n").map_err(|e| e.to_string())?;
                std::fs::write(root.join("requirements.txt"), "fastapi>=0.110\nuvicorn[standard]>=0.29\n").map_err(|e| e.to_string())?;
                run_cfg = Some(RunConfig { name: "FastAPI (uvicorn)".into(), kind: rustpy_run::RunConfigKind::PythonModule { module: "uvicorn".into() }, parameters: "main:app --reload".into(), working_dir: Some(root.to_path_buf()), ..Default::default() });
            }
            ProjectKind::Django => {
                std::fs::write(root.join("requirements.txt"), "django>=5.0\n").map_err(|e| e.to_string())?;
                // manage.py and the package come from `django startproject`, run with the
                // new environment once Django is installed into it (project_setup).
                run_cfg = Some(RunConfig { name: "Django server".into(), kind: rustpy_run::RunConfigKind::Python { script: root.join("manage.py") }, parameters: "runserver".into(), working_dir: Some(root.to_path_buf()), ..Default::default() });
            }
        }
        // Everything the project needs at open time goes to disk first: the run
        // configuration, the interpreter choice, and trust (the user created it).
        if let Some(cfg) = run_cfg {
            let mut store = RunConfigStore::load(root);
            store.upsert(cfg.clone());
            store.selected = Some(cfg.name.clone());
            let _ = store.save(root);
        }
        let base = st.base_interpreter.clone().unwrap_or_else(|| PathBuf::from("python3"));
        if !st.create_venv {
            if let Some(chosen) = &st.base_interpreter {
                let ws = Workspace { interpreter: Some(chosen.clone()), ..Default::default() };
                let _ = ws.save(root);
            }
        }
        if self.settings.trust_project(root) {
            let _ = self.settings.save();
        }
        self.open_project(root);
        if !self.project.as_ref().is_some_and(|p| &p.root == root) {
            return Err(format!("{} was created but could not be opened", root.display()));
        }
        let django_name = super::project_setup::django_project_name(&st.name);
        let tool = if st.use_uv && st.uv.is_some() { super::project_setup::EnvTool::Uv } else { super::project_setup::EnvTool::Venv };
        let steps = super::project_setup::plan(st.kind, st.create_venv, tool, st.inherit_site_packages, root.join("requirements.txt").is_file(), &django_name);
        let open: Vec<PathBuf> = match st.kind {
            ProjectKind::Pure if st.create_main => vec![root.join("main.py")],
            ProjectKind::Pure => Vec::new(),
            ProjectKind::Flask => vec![root.join("app.py")],
            ProjectKind::FastApi => vec![root.join("main.py")],
            ProjectKind::Django => vec![root.join("manage.py")],
        };
        // Files that exist open now; the others (Django's manage.py) once the setup made them.
        let (now, later): (Vec<PathBuf>, Vec<PathBuf>) = open.into_iter().partition(|f| f.is_file());
        for f in now {
            self.open_file(&f);
        }
        if !steps.is_empty() {
            self.pending_venv = Some(Box::new(super::project_setup::ProjectSetup::new(root.clone(), base, steps, later)));
        }
        Ok(())
    }

    /// Re-runs interpreter discovery for the open project (after creating a venv or
    /// trusting the project). The project's own venvs are probed only once trusted.
    pub(super) fn rediscover_interpreters(&mut self) {
        let trusted = !self.safe_mode;
        let Some(p) = &mut self.project else { return };
        let (tx, rx) = crossbeam_channel::unbounded();
        let root = p.root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(rustpy_run::discover_interpreters_with(Some(&root), trusted));
        });
        p.interpreter_rx = Some(rx);
    }

    pub(super) fn clone_dialog(&mut self, ctx: &egui::Context, mut st: Box<CloneState>) {
        let theme = self.theme.clone();
        let mut open = true;
        let mut cancel = false;
        let mut done: Option<PathBuf> = None;
        if let Some(rx) = &st.rx {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    st.rx = None;
                    done = Some(PathBuf::from(path));
                }
                Ok(Err(e)) => {
                    st.rx = None;
                    st.log = e;
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            }
        }
        if let Some(p) = done {
            self.request_open_project(&p);
            self.focus_editor = true;
            return;
        }
        egui::Window::new("Get from Version Control").collapsible(false).resizable(false).default_width(560.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            egui::Grid::new("clone_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("URL:");
                let url = ui.add(egui::TextEdit::singleline(&mut st.url).hint_text("https://github.com/user/repo.git").desired_width(420.0));
                if ui.memory(|m| m.focused().is_none()) {
                    url.request_focus();
                }
                ui.end_row();
                ui.label("Directory:");
                ui.add(egui::TextEdit::singleline(&mut st.dir).desired_width(420.0));
                ui.end_row();
            });
            let running = st.rx.is_some();
            if !st.log.is_empty() {
                ui.label(egui::RichText::new(&st.log).color(if running { theme.text_dim } else { theme.error }).small());
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if ui.add_enabled(!running && !st.url.trim().is_empty(), egui::Button::new("Clone")).clicked() {
                        let url = st.url.trim().to_string();
                        let name = url.trim_end_matches('/').trim_end_matches(".git").rsplit('/').next().unwrap_or("repo").to_string();
                        let target = PathBuf::from(st.dir.trim()).join(name);
                        let (tx, rx) = crossbeam_channel::unbounded();
                        std::thread::spawn(move || {
                            let out = std::process::Command::new("git").arg("clone").arg(&url).arg(&target).output();
                            let res = match out {
                                Ok(o) if o.status.success() => Ok(target.display().to_string()),
                                Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = tx.send(res);
                        });
                        st.rx = Some(rx);
                        st.log = "Cloning…".into();
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if open && !cancel {
            self.dialog = Dialog::CloneRepo(st);
        } else {
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_gitignore_keeps_the_project_structure_shareable() {
        let mut builder = ignore::gitignore::GitignoreBuilder::new("/p");
        for line in NEW_PROJECT_GITIGNORE.lines() {
            builder.add_line(None, line).unwrap();
        }
        let gitignore = builder.build().unwrap();
        let ignored = |path: &str, dir: bool| gitignore.matched_path_or_any_parents(Path::new("/p").join(path), dir).is_ignore();
        assert!(!ignored(".rustpy/project.json", false), "the project structure can be committed");
        for shared in rustpy_settings::project::SHARED_FILES {
            assert!(!ignored(&format!(".rustpy/{shared}"), false), "{shared} can be shared with a team");
        }
        for per_user in [".rustpy/workspace.json", ".rustpy/deployment.json", ".rustpy/tasks.json", ".rustpy/http-history.log", ".rustpy/coverage/run.coverage"] {
            assert!(ignored(per_user, false), "{per_user}");
        }
        assert!(ignored(".venv", true));
        assert!(ignored("pkg/__pycache__/m.cpython-312.pyc", false));
        assert!(!ignored("main.py", false));
    }

    #[test]
    fn the_rustpy_gitignore_keeps_only_the_shared_files_committable() {
        // Written with the first project.json into an existing repository.
        let dir = std::env::temp_dir().join(format!("rustpy-dir-gitignore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        rustpy_settings::project::ProjectModel::default().save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(".rustpy/.gitignore")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let mut builder = ignore::gitignore::GitignoreBuilder::new("/p/.rustpy");
        for line in text.lines() {
            builder.add_line(None, line).unwrap();
        }
        let gitignore = builder.build().unwrap();
        let ignored = |name: &str| gitignore.matched_path_or_any_parents(Path::new("/p/.rustpy").join(name), false).is_ignore();
        for shared in rustpy_settings::project::SHARED_FILES.into_iter().chain([".gitignore"]) {
            assert!(!ignored(shared), "{shared} can be shared with a team, as documented");
        }
        for per_user in ["workspace.json", "deployment.json", "tasks.json", "http-history.log", "console_history.txt", "runtime_types.json", "coverage/run.coverage", "a-file-of-a-later-version.json"] {
            assert!(ignored(per_user), "{per_user} stays out of version control");
        }
    }
}
