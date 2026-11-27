//! DDEV and Lando acceptance with their real CLIs: projects started by
//! `ddev start` / `lando start` are discovered by "Refresh running
//! environments", imported with "Use selected environment interpreter", and
//! the IDE then runs a PHP script, Composer and a debug session through the
//! environment's PHP service.
//!
//! ```text
//! RUSTPHP_DEV_ENV_CLI_TESTS=1 \
//! RUSTPHP_CONTAINER_EXEC_HELPER=<target>/debug/rustphp \
//! RUSTPHP_DDEV_PROJECT=<started DDEV project> RUSTPHP_LANDO_PROJECT=<started Lando project> \
//! cargo test -p rustphp-ui --lib dev_environment_cli -- --nocapture --test-threads=1
//! ```
//! Each project is a Composer project (`composer.json` requiring a package,
//! `index.php` printing `Hello, devenv` through the autoloader) whose PHP
//! service has Xdebug enabled (`ddev xdebug on`; Lando `xdebug: true`). On
//! WSL2 with the IDE inside WSL, DDEV must point `host.docker.internal` at
//! WSL (`ddev config global --xdebug-ide-location=wsl2`), not Windows. The
//! containers must run on the local Docker daemon; the IDE's listener must
//! accept external connections from the container network.
use super::*;
use crate::plain_path::CanonicalizePlain as _;
use rustphp_packages::composer::{ComposerAction, ComposerChoice, ComposerSettings};
use rustphp_project::php::dev_environments::DevEnvironmentKind;

/// Removes the files the test adds to a real project, also on failure.
struct Added(Vec<PathBuf>);

impl Drop for Added {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn running_sessions_finish(app: &mut IdeApp, what: &str, done: impl Fn(&IdeApp) -> bool) {
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        app.poll_php_debug(&ctx);
        for session in &mut app.run_panel.sessions {
            session.poll();
        }
        if done(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: {:?}; status {:?}",
            app.run_panel
                .sessions
                .iter()
                .map(|s| (s.command_line.clone(), s.status.clone(), s.console.text()))
                .collect::<Vec<_>>(),
            app.status
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn accept(kind: DevEnvironmentKind, variable: &str) {
    if std::env::var_os("RUSTPHP_DEV_ENV_CLI_TESTS").is_none() {
        eprintln!("SKIP: RUSTPHP_DEV_ENV_CLI_TESTS is not set");
        return;
    }
    let Some(root) = std::env::var_os(variable).map(PathBuf::from) else {
        eprintln!("SKIP: {variable} is not set");
        return;
    };
    let helper = std::env::var_os("RUSTPHP_CONTAINER_EXEC_HELPER")
        .map(PathBuf::from)
        .expect("RUSTPHP_CONTAINER_EXEC_HELPER=<built rustphp>");
    assert!(helper.is_absolute() && helper.is_file(), "{helper:?}");
    let root = root.canonicalize_plain().unwrap();
    assert!(root.join("composer.json").is_file() && root.join("index.php").is_file());
    let added = Added(vec![
        root.join("calc.php"),
        rustphp_project::php::project_store_path(&root),
    ]);
    std::fs::write(&added.0[0], SCRIPT).unwrap();
    let _ = std::fs::remove_file(root.join("vendor/autoload.php"));
    ComposerSettings {
        executable: ComposerChoice::Interpreter { phar: None },
        check_vulnerabilities: false,
        ..Default::default()
    }
    .save(&root)
    .unwrap();

    // Discovery and import, as the Frameworks page buttons do.
    let mut app = debug_app(&root);
    app.settings_ui.php.project.debug.accept_external = true;
    assert!(
        app.dev_environments().iter().any(|env| env.kind == kind),
        "{kind:?} configuration detected in {}",
        root.display()
    );
    app.refresh_running_dev_environments();
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.dev_environment_refresh_pending() {
        assert!(Instant::now() < deadline, "discovery did not finish");
        app.poll_php_dev_environment_imports();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.dev_environment_message(), None);
    let candidate = app
        .dev_environment_candidates()
        .iter()
        .find(|candidate| candidate.environment == kind)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no running {kind:?} PHP service: {:?}",
                app.dev_environment_candidates()
            )
        });
    let PhpTarget::ContainerExec(target) = &candidate.interpreter.target else {
        panic!("{candidate:?}");
    };
    eprintln!(
        "{kind:?}: {} service {} container {} user {:?} mappings {:?}",
        candidate.interpreter.name,
        candidate.service,
        &target.container_id[..12],
        target.declared_user(),
        candidate.interpreter.path_mappings
    );
    let user = target.declared_user().unwrap_or_default().to_string();
    let status = app
        .install_dev_interpreter(candidate.clone(), user)
        .unwrap();
    let name = rustphp_project::php::PhpProjectSettings::load(&root)
        .interpreter
        .expect("the imported interpreter is selected");
    assert_eq!(status, format!("CLI interpreter set to {name}"));

    // Composer in the environment (its own `composer`) installs the autoloader.
    let first = app.run_panel.sessions.len();
    app.composer_run(ComposerAction::Install);
    assert_eq!(app.run_panel.sessions.len(), first + 1, "{:?}", app.status);
    running_sessions_finish(&mut app, "composer install", |app| {
        !app.run_panel.sessions[first].is_running()
    });
    let composer = &app.run_panel.sessions[first];
    assert!(
        matches!(composer.status, rustphp_run::SessionStatus::Exited(0)),
        "{:?}: {}",
        composer.status,
        composer.console.text()
    );
    assert!(
        composer
            .console
            .text()
            .contains("Generating autoload files"),
        "{}",
        composer.console.text()
    );
    assert!(root.join("vendor/autoload.php").is_file());

    // A PHP script run through the interpreter uses the installed autoloader.
    let mut cfg = rustphp_run::php::script_config(&root.join("index.php"));
    cfg.type_options.as_mut().unwrap().php.interpreter_id = name.clone();
    app.launch_config(cfg, crate::run_context::RunMode::Run);
    running_sessions_finish(&mut app, "index.php", |app| {
        app.run_panel
            .sessions
            .iter()
            .any(|s| !s.is_running() && s.console.text().contains("Hello, devenv"))
    });

    // Debugging through the environment stops in the project file.
    debug_script_through(&mut app, &root, &name);
    app.toggle_php_listening();
    drop(added);
}

#[test]
fn ddev_project_started_by_the_real_cli_runs_php_composer_and_debugging() {
    accept(DevEnvironmentKind::Ddev, "RUSTPHP_DDEV_PROJECT");
}

#[test]
fn lando_project_started_by_the_real_cli_runs_php_composer_and_debugging() {
    accept(DevEnvironmentKind::Lando, "RUSTPHP_LANDO_PROJECT");
}
