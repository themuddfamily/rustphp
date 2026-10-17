//! Explicit real-SDK App publication acceptance, isolated from ordinary tests.
use super::*;
use std::time::{Duration, Instant};

struct Fixture {
    app: IdeApp,
    context: egui::Context,
    time: f64,
    // These directories outlive both the App and every admitted environment job.
    _roots: tempfile::TempDir,
}
impl Fixture {
    fn frame(&mut self, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        self.time += 0.05;
        let output = self.context.run_ui(
            egui::RawInput {
                events,
                time: Some(self.time),
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(2000.0, 2400.0),
                )),
                ..Default::default()
            },
            |ui| self.app.interpreter_management_frame(ui.ctx()),
        );
        let tree = output.platform_output.accesskit_update.clone();
        // Retire the atlas before any diagnostic/assertion can unwind.
        output.drop_without_applying_deltas();
        tree.expect("actual manager window must publish an accessibility tree")
    }
    fn button(&mut self, label: &str) -> egui::accesskit::Node {
        let tree = self.frame(Vec::new());
        let nodes: Vec<_> = tree
            .nodes
            .into_iter()
            .filter(|(_, node)| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
            })
            .collect();
        assert_eq!(nodes.len(), 1, "one actual {label} button");
        nodes.into_iter().next().unwrap().1
    }
    fn click(&mut self, label: &str) {
        let bounds = self.button(label).bounds().expect("actual button bounds");
        let point = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
    }
    fn finish(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.app.interpreter_management.task.is_some() {
            self.frame(Vec::new());
            assert!(
                Instant::now() < deadline,
                "actual environment probe/publication did not finish: {:?}",
                self.app.interpreter_management.message
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some((_, task)) = self.app.interpreter_management.task.take() {
            task.cancel();
            // Task::Finished follows the real bounded interpreter probe's return.
            // Do not remove either project while its owned probe can still run.
            loop {
                if matches!(task.poll(), Some(Event::Finished(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.app.cancel_interpreter_management();
    }
}

#[test]
#[ignore = "requires RUSTPY_APP_INTERPRETER_ADMITTED=yes, explicit private real venv Python and fresh private RUSTPY_CONFIG_DIR; run alone"]
fn configured_add_interpreter_widget_publishes_real_sdk_and_preserves_project_authority() {
    assert_eq!(
        std::env::var("RUSTPY_APP_INTERPRETER_ADMITTED").as_deref(),
        Ok("yes")
    );
    assert!(
        !rustpy_settings::trust_all_from_env(),
        "safe-mode control requires trust bypass disabled"
    );
    let python = PathBuf::from(
        std::env::var_os("RUSTPY_APP_INTERPRETER_PYTHON")
            .expect("explicit genuine disposable venv Python required"),
    );
    let sdk_root = PathBuf::from(
        std::env::var_os("RUSTPY_APP_INTERPRETER_SDK_ROOT")
            .expect("explicit private venv root required"),
    );
    assert!(python.is_absolute() && python.is_file() && sdk_root.is_absolute());
    assert!(
        python.starts_with(&sdk_root) && sdk_root.join("pyvenv.cfg").is_file(),
        "admit a genuine existing private venv, never a generated interpreter shim"
    );
    // Admitted roots come from the environment (default: beneath TMPDIR), so
    // the case needs no new top-level /tmp folders.
    let admitted_root = |variable: &str, default: &str| {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(default))
    };
    let phase = admitted_root(
        "RUSTPY_APP_INTERPRETER_PHASE_ROOT",
        "rustpy-tab-policy-source-preparation/row163",
    )
    .canonicalize()
    .unwrap();
    let cleanup = admitted_root("RUSTPY_APP_INTERPRETER_CLEANUP_ROOT", "rustpy-cleanup");
    assert!(
        sdk_root.canonicalize().unwrap().starts_with(&phase),
        "SDK must be explicitly owned beneath row163"
    );
    let config = PathBuf::from(
        std::env::var_os("RUSTPY_CONFIG_DIR").expect("fresh private config directory required"),
    );
    assert!(config.is_absolute() && config.is_dir());
    assert!(
        config
            .canonicalize()
            .unwrap()
            .starts_with(cleanup.canonicalize().unwrap_or(cleanup))
            || config.canonicalize().unwrap().starts_with(&phase)
    );
    assert!(
        !registry_path().exists(),
        "run exactly this ignored case in its own fresh profile"
    );
    let roots = tempfile::Builder::new()
        .prefix("configured-app-sdk-λ-")
        .tempdir()
        .unwrap();
    let first = roots.path().join("first");
    let second = roots.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    // Start untrusted so automatic discovery never probes unadmitted candidates.
    // Only the selected actual manager request below is admitted for execution.
    let app = IdeApp::new(Settings::default(), Some(first.clone()));
    let context = egui::Context::default();
    crate::theme::install_fonts(&context);
    context.enable_accesskit();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let mut f = Fixture {
        app,
        context,
        time: 0.0,
        _roots: roots,
    };
    assert!(f.app.project_safe_mode());
    f.app.open_interpreter_management();
    {
        let state = &mut f.app.interpreter_management;
        state.manager = Manager::System;
        state.existing = true;
        state.executable = python.display().to_string();
        state.location = python.display().to_string();
        state.name = "Admitted private SDK λ".into();
        state.shared = false;
        state.install = false;
    }
    assert!(f.button("Add interpreter").is_disabled());
    f.click("Add interpreter");
    assert!(f.app.interpreter_management.task.is_none());
    assert!(!registry_path().exists());
    // Captured trusted-project input for this feature, without invoking unrelated
    // global rediscovery/terminal startup. This is not Trust-dialog acceptance.
    f.app.settings.trust_project(&first);
    f.app.safe_mode = false;
    assert!(!f.app.project_safe_mode());
    assert!(!f.button("Add interpreter").is_disabled());
    f.click("Add interpreter");
    assert!(
        f.app.interpreter_management.task.is_some(),
        "the real Add button must submit the actual manager request"
    );
    f.finish();
    let selected = f
        .app
        .project
        .as_ref()
        .unwrap()
        .interpreter
        .as_ref()
        .expect("real probe must select the SDK");
    assert_eq!(selected.path, python);
    assert_eq!(
        selected.prefix.canonicalize().unwrap(),
        sdk_root.canonicalize().unwrap()
    );
    assert!(selected.is_venv && !selected.sys_path.is_empty() && !selected.version.is_empty());
    assert_eq!(
        rustpy_project::ProjectModel::load(&first).sdk.as_ref(),
        Some(&python)
    );
    assert_eq!(
        rustpy_settings::Workspace::load(&first)
            .interpreter
            .as_ref(),
        Some(&python)
    );
    assert_eq!(
        f.app.effective_workspace().interpreter.as_ref(),
        Some(&python)
    );
    let registry = Registry::load(&registry_path());
    let entry = registry
        .entries
        .iter()
        .find(|entry| entry.interpreter.path == python)
        .unwrap();
    assert_eq!(entry.name, "Admitted private SDK λ");
    assert!(!entry.shared && entry.projects.contains(&first) && !entry.projects.contains(&second));
    assert_eq!(
        f.app.interpreter_management.selected.as_ref(),
        Some(&python)
    );

    // A second genuine widget request has captured the first project. Replace
    // the active owner before the real result is polled, without inventing an
    // Event or Interpreter. The new Project is constructed by the public App
    // path; hold the original until completion so its files cannot disappear.
    f.click("Use for project");
    assert!(f.app.interpreter_management.task.is_some());
    let mut replacement = IdeApp::new(Settings::default(), Some(second.clone()));
    let old_project = f.app.project.replace(replacement.project.take().unwrap());
    f.app.project_trust_identity = replacement.project_trust_identity.take();
    f.app.safe_mode = true;
    f.finish();
    assert_eq!(f.app.project.as_ref().unwrap().root, second);
    assert!(
        f.app.project.as_ref().unwrap().interpreter.is_none(),
        "late result must not select an SDK in a different project"
    );
    assert!(rustpy_project::ProjectModel::load(&second).sdk.is_none());
    assert!(rustpy_settings::Workspace::load(&second)
        .interpreter
        .is_none());
    let registry = Registry::load(&registry_path());
    let entry = registry
        .entries
        .iter()
        .find(|entry| entry.interpreter.path == python)
        .unwrap();
    assert!(entry.projects.contains(&first) && !entry.projects.contains(&second));
    drop(old_project);
}
