//! Root-admitted real providers only. Run serially with the repository's CPU,
//! priority and thread caps, a private TMPDIR, and an absolute selected SDK.
//! This covers the public manager/registry backend, not App selection widgets.

#![cfg(target_os = "linux")]

use rustpy_core::CancellationToken;
use rustpy_project::environment_manager::{Event, Manager, Registry, Request, Task};
use rustpy_project::interpreter::Interpreter;
use rustpy_project::native_skeleton::supervised_tool;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn python(python: &Path, root: &Path, script: &str, args: &[&Path]) -> Vec<u8> {
    let mut command = Command::new(python);
    command
        .args(["-I", "-c", script])
        .args(args)
        .current_dir(root);
    supervised_tool(
        &mut command,
        &CancellationToken::new(),
        Duration::from_secs(60),
        1024 * 1024,
    )
    .expect("actual selected Python operation failed")
    .0
}

struct OwnedTask {
    task: Task,
    terminal: bool,
}

impl OwnedTask {
    fn start(request: Request) -> Self {
        Self {
            task: Task::start(request, true).unwrap(),
            terminal: false,
        }
    }
}

impl Drop for OwnedTask {
    fn drop(&mut self) {
        if self.terminal {
            return;
        }
        self.task.cancel();
        // Cancellation is a request, not physical retirement. Keep the private
        // project alive until the worker has returned from supervised tooling
        // and probing, including when an assertion unwinds the fixture.
        loop {
            if matches!(self.task.poll(), Some(Event::Finished(_))) {
                self.terminal = true;
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn complete(task: &mut OwnedTask) -> (Interpreter, Vec<String>) {
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut progress = Vec::new();
    loop {
        if let Some(event) = task.task.poll() {
            match event {
                Event::Progress(message) => progress.push(message),
                Event::Finished(result) => {
                    task.terminal = true;
                    return (result.expect("actual environment manager failed"), progress);
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "environment manager timed out: {progress:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires RUSTPY_ENVIRONMENT_MANAGERS_ADMITTED=1 and absolute RUSTPY_ENVIRONMENT_PYTHON; actual offline venv/pip provider"]
fn configured_virtualenv_task_installs_probes_reuses_and_persists_registry() {
    assert_eq!(
        std::env::var("RUSTPY_ENVIRONMENT_MANAGERS_ADMITTED").as_deref(),
        Ok("1"),
        "explicit real-provider admission is required"
    );
    let base = PathBuf::from(
        std::env::var_os("RUSTPY_ENVIRONMENT_PYTHON").expect("select the absolute real Python SDK"),
    );
    assert!(
        base.is_absolute() && base.is_file(),
        "missing admitted SDK: {base:?}"
    );
    let temporary_root =
        PathBuf::from(std::env::var_os("TMPDIR").expect("private TMPDIR required"));
    assert!(temporary_root.is_absolute() && temporary_root.is_dir());
    let private = tempfile::Builder::new()
        .prefix("configured-environment-")
        .tempdir_in(temporary_root)
        .unwrap();
    let root = private.path().join("project π");
    let other = private.path().join("second project");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    let wheel = root.join("rustpy_acceptance_payload-1.0-py3-none-any.whl");
    // Build only an owned, dependency-free wheel with stdlib zipfile. The real
    // manager still creates the environment, invokes pip and probes the SDK.
    python(
        &base,
        &root,
        r#"import sys, zipfile
files = {
 'rustpy_acceptance_payload.py': 'VALUE = 42\nTEXT = "π"\n',
 'rustpy_acceptance_payload-1.0.dist-info/METADATA': 'Metadata-Version: 2.1\nName: rustpy-acceptance-payload\nVersion: 1.0\n',
 'rustpy_acceptance_payload-1.0.dist-info/WHEEL': 'Wheel-Version: 1.0\nGenerator: RustPy acceptance\nRoot-Is-Purelib: true\nTag: py3-none-any\n',
}
files['rustpy_acceptance_payload-1.0.dist-info/RECORD'] = ''.join(name + ',,\n' for name in files) + 'rustpy_acceptance_payload-1.0.dist-info/RECORD,,\n'
with zipfile.ZipFile(sys.argv[1], 'w') as archive:
 for name, content in files.items(): archive.writestr(name, content)
"#,
        &[&wheel],
    );
    std::fs::write(
        root.join("requirements.txt"),
        "--no-index\n./rustpy_acceptance_payload-1.0-py3-none-any.whl\n",
    )
    .unwrap();
    let location = root.join("SDK π");
    let request = Request {
        root: root.clone(),
        manager: Manager::Virtualenv,
        existing: false,
        executable: base.clone(),
        base: base.clone(),
        location: location.clone(),
        python_version: String::new(),
        inherit_site_packages: false,
        install: true,
    };
    assert!(Task::start(request.clone(), false).is_err());
    assert!(
        !location.exists(),
        "untrusted admission must not create an SDK"
    );
    let mut task = OwnedTask::start(request.clone());
    let (created, progress) = complete(&mut task);
    assert_eq!(
        progress.len(),
        2,
        "create and actual pip install must both run"
    );
    assert!(created.is_venv);
    assert_eq!(created.prefix, location);
    assert_eq!(created.path, location.join("bin/python"));
    let output = python(
        &created.path,
        &root,
        "import json, os, sys, rustpy_acceptance_payload as p; print(json.dumps([p.VALUE, p.TEXT, sys.executable, sys.prefix, os.getcwd()]))",
        &[],
    );
    let observed: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        observed,
        serde_json::json!([42, "π", created.path, location, root])
    );
    assert!(
        Task::start(request.clone(), true).is_err(),
        "new must not overwrite an existing SDK"
    );
    let mut existing = OwnedTask::start(Request {
        existing: true,
        root: other.clone(),
        ..request
    });
    let (reused, progress) = complete(&mut existing);
    assert!(
        progress.is_empty(),
        "existing SDK reuse must not run creation/install"
    );
    assert_eq!(reused.path, created.path);
    assert_eq!(reused.version, created.version);

    let extra = other.join("extra π");
    std::fs::create_dir(&extra).unwrap();
    let removed = reused
        .sys_path
        .first()
        .expect("probe must publish search paths")
        .clone();
    let mut registry = Registry::default();
    registry.remember(created, &root, "First SDK", false);
    registry.entries[0].paths.push(extra.clone());
    registry.entries[0].removed_paths.push(removed.clone());
    registry.remember(reused.clone(), &other, " Renamed SDK π ", true);
    let path = private.path().join("private-registry.json");
    registry.save(&path).unwrap();
    let registry = Registry::load(&path);
    assert_eq!(registry.entries.len(), 1);
    assert_eq!(registry.entries[0].name, "Renamed SDK π");
    assert!(registry.entries[0].shared);
    assert_eq!(registry.entries[0].projects, vec![root, other]);
    let mut selected = reused;
    registry.apply_paths(&mut selected);
    assert!(selected.sys_path.contains(&extra));
    assert!(!selected.sys_path.contains(&removed));
    registry.apply_paths(&mut selected);
    assert_eq!(selected.sys_path.iter().filter(|p| *p == &extra).count(), 1);
}

#[test]
#[ignore = "requires explicit real Poetry CLI and selected Python; creates private Poetry config/cache and installs an owned wheel"]
fn configured_poetry_task_locks_installs_probes_and_reuses_private_sdk() {
    const SELECTOR: &str = "configured_poetry_task_locks_installs_probes_and_reuses_private_sdk";
    assert_eq!(
        std::env::var("RUSTPY_ENVIRONMENT_MANAGERS_ADMITTED").as_deref(),
        Ok("1")
    );
    let base = PathBuf::from(
        std::env::var_os("RUSTPY_ENVIRONMENT_PYTHON").expect("absolute selected SDK required"),
    );
    let poetry = PathBuf::from(
        std::env::var_os("RUSTPY_POETRY_CLI").expect("absolute real Poetry CLI required"),
    );
    for provider in [&base, &poetry] {
        assert!(
            provider.is_absolute() && provider.is_file(),
            "missing admitted provider: {provider:?}"
        );
    }
    if let Some(private) = std::env::var_os("RUSTPY_POETRY_FIXTURE_CHILD") {
        let private = PathBuf::from(private);
        assert!(private.is_absolute() && private.is_dir());
        for (key, leaf) in [
            ("POETRY_CONFIG_DIR", "config"),
            ("POETRY_CACHE_DIR", "cache"),
            ("VIRTUALENV_OVERRIDE_APP_DATA", "virtualenv"),
        ] {
            assert_eq!(
                std::env::var_os(key).map(PathBuf::from),
                Some(private.join(leaf))
            );
        }
        assert_eq!(
            std::env::var("POETRY_VIRTUALENVS_IN_PROJECT").as_deref(),
            Ok("true")
        );
        assert_eq!(
            std::env::var("POETRY_VIRTUALENVS_OPTIONS_NO_PIP").as_deref(),
            Ok("true")
        );
        let root = private.join("Poetry project π");
        std::fs::create_dir(&root).unwrap();
        let wheel = root.join("rustpy_poetry_payload-1.0-py3-none-any.whl");
        python(
            &base,
            &root,
            r#"import sys, zipfile
files = {
 'rustpy_poetry_payload.py': 'VALUE = 42\nTEXT = "π"\n',
 'rustpy_poetry_payload-1.0.dist-info/METADATA': 'Metadata-Version: 2.1\nName: rustpy-poetry-payload\nVersion: 1.0\n',
 'rustpy_poetry_payload-1.0.dist-info/WHEEL': 'Wheel-Version: 1.0\nGenerator: RustPy acceptance\nRoot-Is-Purelib: true\nTag: py3-none-any\n',
}
files['rustpy_poetry_payload-1.0.dist-info/RECORD'] = ''.join(name + ',,\n' for name in files) + 'rustpy_poetry_payload-1.0.dist-info/RECORD,,\n'
with zipfile.ZipFile(sys.argv[1], 'w') as archive:
 for name, content in files.items(): archive.writestr(name, content)
"#,
            &[&wheel],
        );
        std::fs::write(
            root.join("pyproject.toml"),
            r#"[tool.poetry]
name = "rustpy-poetry-project"
version = "1.0"
description = "Private real-provider acceptance"
authors = ["RustPy acceptance"]
package-mode = false
[tool.poetry.dependencies]
python = ">=3.10,<4.0"
rustpy-poetry-payload = { path = "rustpy_poetry_payload-1.0-py3-none-any.whl" }
"#,
        )
        .unwrap();
        let location = root.join(".venv");
        let request = Request {
            root: root.clone(),
            manager: Manager::Poetry,
            existing: false,
            executable: poetry.clone(),
            base,
            location: location.clone(),
            python_version: String::new(),
            inherit_site_packages: false,
            install: true,
        };
        assert!(Task::start(request.clone(), false).is_err());
        assert!(!location.exists());
        // Produce the genuine dependency lock without creating an environment:
        // the public Task, not preparation, must create the selected SDK.
        let mut command = Command::new(&poetry);
        command
            .args(["lock", "--no-interaction"])
            .env("POETRY_VIRTUALENVS_CREATE", "false")
            .current_dir(&root);
        supervised_tool(
            &mut command,
            &CancellationToken::new(),
            Duration::from_secs(120),
            1024 * 1024,
        )
        .expect("real offline Poetry lock preparation failed");
        assert!(
            !location.exists(),
            "lock preparation must not create the SDK"
        );
        let lock_before =
            std::fs::read(root.join("poetry.lock")).expect("real Poetry must produce a lockfile");
        let mut task = OwnedTask::start(request.clone());
        let (created, progress) = complete(&mut task);
        assert_eq!(
            progress.len(),
            2,
            "public Task must execute env use and install"
        );
        assert!(created.is_venv);
        assert_eq!(created.path, location.join("bin/python"));
        assert_eq!(created.prefix, location);
        assert_eq!(
            std::fs::read(root.join("poetry.lock")).unwrap(),
            lock_before
        );
        let observed: serde_json::Value = serde_json::from_slice(&python(
            &created.path, &root,
            "import json, os, sys, rustpy_poetry_payload as p; print(json.dumps([p.VALUE, p.TEXT, sys.executable, sys.prefix, os.getcwd()]))",
            &[],
        )).unwrap();
        assert_eq!(
            observed,
            serde_json::json!([42, "π", created.path, location, root])
        );
        let other = private.join("second project π");
        std::fs::create_dir(&other).unwrap();
        let mut reuse = OwnedTask::start(Request {
            existing: true,
            root: other.clone(),
            ..request
        });
        let (reused, progress) = complete(&mut reuse);
        assert!(progress.is_empty());
        assert_eq!(reused.path, created.path);
        let mut registry = Registry::default();
        registry.remember(created, &root, "Poetry SDK", false);
        registry.remember(reused, &other, "Shared Poetry π", true);
        let registry_path = private.join("registry.json");
        registry.save(&registry_path).unwrap();
        let loaded = Registry::load(&registry_path);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].name, "Shared Poetry π");
        assert!(loaded.entries[0].shared);
        assert_eq!(loaded.entries[0].projects, vec![root, other]);
        return;
    }
    // Isolate manager variables in a genuine test-binary child: never mutate
    // process-global environment while Rust's test harness is multithreaded.
    let temporary_root =
        PathBuf::from(std::env::var_os("TMPDIR").expect("private TMPDIR required"));
    assert!(temporary_root.is_absolute() && temporary_root.is_dir());
    let private = tempfile::Builder::new()
        .prefix("configured-poetry-")
        .tempdir_in(temporary_root)
        .unwrap();
    for leaf in ["config", "cache", "virtualenv", "tmp"] {
        std::fs::create_dir(private.path().join(leaf)).unwrap();
    }
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            SELECTOR,
            "--ignored",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("RUSTPY_POETRY_FIXTURE_CHILD", private.path())
        .env("POETRY_CONFIG_DIR", private.path().join("config"))
        .env("POETRY_CACHE_DIR", private.path().join("cache"))
        .env(
            "VIRTUALENV_OVERRIDE_APP_DATA",
            private.path().join("virtualenv"),
        )
        .env("TMPDIR", private.path().join("tmp"))
        .env("POETRY_VIRTUALENVS_IN_PROJECT", "true")
        .env("POETRY_VIRTUALENVS_CREATE", "true")
        .env("POETRY_VIRTUALENVS_OPTIONS_NO_PIP", "true")
        .env("POETRY_VIRTUALENVS_OPTIONS_SYSTEM_SITE_PACKAGES", "false")
        .env("POETRY_KEYRING_ENABLED", "false")
        .env("POETRY_NO_INTERACTION", "1")
        .env("POETRY_INSTALLER_PARALLEL", "false")
        .env("POETRY_INSTALLER_MAX_WORKERS", "2")
        .env_remove("VIRTUAL_ENV")
        .env_remove("CONDA_PREFIX")
        .env_remove("CONDA_DEFAULT_ENV");
    // Nested supervised manager processes own separate process groups. Never
    // hard-kill this controller at an outer deadline while its OwnedTask is
    // draining those owners. Retain the controller and its directory until it
    // exits; the centrally admitted outer runner owns emergency interruption.
    struct OwnedController {
        child: std::process::Child,
        reaped: bool,
    }
    impl Drop for OwnedController {
        fn drop(&mut self) {
            while !self.reaped {
                match self.child.wait() {
                    Ok(_) => self.reaped = true,
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }
    }
    let mut controller = OwnedController {
        child: child
            .spawn()
            .expect("start isolated actual Poetry acceptance"),
        reaped: false,
    };
    let status = controller
        .child
        .wait()
        .expect("reap actual Poetry controller");
    controller.reaped = true;
    assert!(
        status.success(),
        "isolated actual Poetry acceptance failed: {status}"
    );
}
