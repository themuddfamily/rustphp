//! Real-Docker acceptance of the DDEV, Lando and Dev Container interpreters:
//! running containers are discovered through the Docker CLI (context,
//! `ps`, `inspect`), imported as container-exec interpreters, and PHP runs
//! through the owned exec transport of the built `rustphp` binary.
//!
//! DDEV and Lando need their own CLIs, accounts-free but Docker-in-Docker
//! heavy (router, database, web images), so their containers are started
//! with the labels/environment those tools put on their PHP service (DDEV:
//! `com.ddev.approot` + Compose service `web`; Lando: `LANDO_APP_ROOT`,
//! `LANDO_SERVICE_TYPE=php:*`, `LANDO_SERVICE_NAME`, `LANDO_WEBROOT_USER`).
//! The Dev Container is started by the real `devcontainer up` when
//! `RUSTPHP_DEVCONTAINER_CLI` names the CLI, else with the same labels.
//!
//! ```text
//! RUSTPHP_DEV_ENV_DOCKER_DIR=<dir the Docker daemon can bind> \
//! RUSTPHP_BIN=<target>/debug/rustphp [RUSTPHP_DEVCONTAINER_CLI=<devcontainer>] \
//! cargo test -p rustphp-project --test project -- --ignored --nocapture dev_environment_docker::
//! ```
//! Needs the `php:8.3-cli` image locally.
use rustphp_project::php::dev_environment_runtime::{discover, DockerInspector};
use rustphp_project::php::dev_environments::{detect, DevEnvironmentKind};
use rustphp_project::php::PhpTarget;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const IMAGE: &str = "php:8.3-cli";

/// Removes the started containers and the fixture project, also on failure.
struct Containers(Vec<String>, PathBuf);
impl Drop for Containers {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            let _ = Command::new("docker")
                .args(["rm", "-f"])
                .args(&self.0)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn full_id(id: &str) -> String {
    docker(&["inspect", "--format", "{{.Id}}", id])
}

/// Runs `argv` with a bounded wait and returns (exit code, stdout, stderr).
fn run(mut command: Command, limit: Duration) -> (Option<i32>, String, String) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    (status, out.join().unwrap(), err.join().unwrap())
}

#[test]
#[ignore = "needs Docker, php:8.3-cli and a built rustphp (RUSTPHP_DEV_ENV_DOCKER_DIR, RUSTPHP_BIN)"]
fn ddev_lando_and_dev_container_interpreters_run_php_in_running_containers() {
    let base = PathBuf::from(std::env::var_os("RUSTPHP_DEV_ENV_DOCKER_DIR").unwrap());
    let helper = PathBuf::from(std::env::var_os("RUSTPHP_BIN").unwrap());
    let name = format!("devenv-{}", std::process::id());
    let root = base.join(&name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".ddev")).unwrap();
    std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
    std::fs::write(
        root.join(".ddev/config.yaml"),
        "name: shop\ntype: php\nphp_version: \"8.3\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".lando.yml"),
        "name: blog\nrecipe: lamp\nconfig:\n  php: '8.3'\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".devcontainer/devcontainer.json"),
        format!(
            "{{\n  // PHP image, workspace under /workspaces\n  \"name\": \"php\",\n  \"image\": \"{IMAGE}\",\n  \"workspaceFolder\": \"/workspaces/{name}\",\n}}\n"
        ),
    )
    .unwrap();
    std::fs::write(root.join("marker.txt"), "rustphp-marker\n").unwrap();
    // World-readable for the Lando web user.
    let _ = Command::new("chmod")
        .args(["-R", "a+rX"])
        .arg(&root)
        .status();
    let root = root.canonicalize().unwrap();
    let root_text = root.to_string_lossy().into_owned();
    let mut containers = Containers(Vec::new(), root.clone());

    let ddev = docker(&[
        "run",
        "-d",
        "--label",
        &format!("com.ddev.approot={root_text}"),
        "--label",
        "com.docker.compose.service=web",
        "--label",
        "com.docker.compose.project=ddev-shop",
        "-v",
        &format!("{root_text}:/var/www/html"),
        IMAGE,
        "sleep",
        "600",
    ]);
    containers.0.push(ddev.clone());
    let lando = docker(&[
        "run",
        "-d",
        "-e",
        &format!("LANDO_APP_ROOT={root_text}"),
        "-e",
        "LANDO_SERVICE_TYPE=php:8.3",
        "-e",
        "LANDO_SERVICE_NAME=appserver",
        "-e",
        "LANDO_WEBROOT_USER=www-data",
        "-v",
        &format!("{root_text}:/app"),
        IMAGE,
        "sleep",
        "600",
    ]);
    containers.0.push(lando.clone());
    let devcontainer = match std::env::var_os("RUSTPHP_DEVCONTAINER_CLI") {
        Some(cli) => {
            let cli = PathBuf::from(cli);
            // Output goes to a file: the CLI leaves helpers (`docker events`)
            // holding inherited pipes after it exits.
            let up = |limit: Duration| {
                let log = base.join(format!("{name}-devcontainer-up.log"));
                let file = std::fs::File::create(&log).unwrap();
                let mut child = Command::new(&cli)
                    .args(["up", "--workspace-folder"])
                    .arg(&root)
                    .stdin(Stdio::null())
                    .stdout(file.try_clone().unwrap())
                    .stderr(file)
                    .spawn()
                    .unwrap();
                let started = Instant::now();
                let code = loop {
                    if let Some(status) = child.try_wait().unwrap() {
                        break status.code();
                    }
                    if started.elapsed() > limit {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                };
                let output = std::fs::read_to_string(&log).unwrap_or_default();
                let _ = std::fs::remove_file(&log);
                (code, output)
            };
            let running = || {
                docker(&[
                    "ps",
                    "-q",
                    "--filter",
                    &format!("label=devcontainer.local_folder={root_text}"),
                ])
            };
            // On some daemons (snap Docker) the first `up` never sees the
            // container's `start` event although the container runs; a second
            // `up` adopts the running container and completes the setup.
            let (mut code, mut output) = up(Duration::from_secs(90));
            let id = running();
            if !id.is_empty() {
                containers.0.push(id.clone());
            }
            if code != Some(0) && !id.is_empty() {
                (code, output) = up(Duration::from_secs(180));
            }
            assert_eq!(code, Some(0), "devcontainer up: {output}");
            let id = running();
            assert!(!id.is_empty(), "devcontainer up started no container");
            id
        }
        None => docker(&[
            "run",
            "-d",
            "--label",
            &format!("devcontainer.local_folder={root_text}"),
            "--label",
            &format!("devcontainer.config_file={root_text}/.devcontainer/devcontainer.json"),
            "--label",
            "devcontainer.metadata=[{}]",
            "-v",
            &format!("{root_text}:/workspaces/{name}"),
            IMAGE,
            "sleep",
            "600",
        ]),
    };
    containers.0.push(devcontainer.clone());
    let ids = [
        (
            DevEnvironmentKind::Ddev,
            full_id(&ddev),
            "/var/www/html",
            "root",
        ),
        (
            DevEnvironmentKind::Lando,
            full_id(&lando),
            "/app",
            "www-data",
        ),
        (
            DevEnvironmentKind::DevContainer,
            full_id(&devcontainer),
            &*format!("/workspaces/{name}"),
            "root",
        ),
    ]
    .map(|(kind, id, dir, user)| (kind, id, dir.to_string(), user));

    let environments = detect(&root);
    let kinds: Vec<_> = environments.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            DevEnvironmentKind::Ddev,
            DevEnvironmentKind::Lando,
            DevEnvironmentKind::DevContainer
        ]
    );
    let inspector = DockerInspector {
        docker: PathBuf::from("docker"),
    };
    let cancel = AtomicBool::new(false);
    let candidates = discover(
        &root,
        &environments,
        "default",
        &inspector,
        Path::new("docker"),
        &cancel,
    )
    .unwrap();
    for (kind, id, dir, user) in &ids {
        let found: Vec<_> = candidates
            .iter()
            .filter(|c| match &c.interpreter.target {
                PhpTarget::ContainerExec(target) => target.container_id == *id,
                _ => false,
            })
            .collect();
        assert_eq!(
            found.len(),
            1,
            "{kind:?}: exactly one interpreter for its container"
        );
        let candidate = found[0];
        assert_eq!(candidate.environment, *kind);
        let PhpTarget::ContainerExec(target) = &candidate.interpreter.target else {
            unreachable!()
        };
        assert_eq!(&target.workspace_root, dir);
        let line = candidate
            .interpreter
            .target
            .command_line(
                &root,
                vec![
                    "php".into(),
                    "-r".into(),
                    "echo getcwd(), '|', PHP_MAJOR_VERSION, '.', PHP_MINOR_VERSION, '|', trim(file_get_contents('marker.txt')), '|', posix_getpwuid(posix_geteuid())['name'];".into(),
                ],
                &root,
            )
            .unwrap();
        let mut command = Command::new(&helper);
        command.args(&line.args).envs(line.env.iter().cloned());
        if let Some(cwd) = &line.cwd {
            command.current_dir(cwd);
        }
        let (code, out, err) = run(command, Duration::from_secs(60));
        eprintln!("{kind:?} {}: {out} {err}", candidate.interpreter.name);
        assert_eq!(code, Some(0), "{kind:?}: {err}");
        assert_eq!(out, format!("{dir}|8.3|rustphp-marker|{user}"), "{kind:?}");
    }
    drop(containers);
}
