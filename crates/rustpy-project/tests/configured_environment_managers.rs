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
