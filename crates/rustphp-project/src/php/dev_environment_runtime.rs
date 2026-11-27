//! Import only proven running container identities; never execute dev-tool hooks.
use super::{
    dev_environments::{DevEnvironment, DevEnvironmentKind},
    model::{InterpreterScope, PhpInterpreter},
    remote::{map_to_remote, ContainerExecTarget, PathMapping, PhpTarget},
};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub environment: DevEnvironmentKind,
    pub service: String,
    pub interpreter: PhpInterpreter,
}
/// A deliberately narrow executor contract for fixtures and trusted async discovery.
pub trait Inspector {
    fn output(&self, args: &[String], cancel: &AtomicBool) -> Result<Vec<u8>, String>;
}
pub struct DockerInspector {
    pub docker: PathBuf,
}
impl Inspector for DockerInspector {
    fn output(&self, args: &[String], cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        if cancel.load(Ordering::Acquire) {
            return Err("Container discovery cancelled".into());
        }
        let mut command = Command::new(&self.docker);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("DOCKER_HOST")
            .env_remove("DOCKER_CONTEXT");
        rustphp_core::process_tree::ProcessTree::prepare(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| "Cannot inspect running development containers")?;
        let tree = match rustphp_core::process_tree::ProcessTree::new(&mut child) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cannot own Docker inspection".into());
            }
        };
        let mut output = child
            .stdout
            .take()
            .ok_or("Missing Docker metadata output")?;
        let exceeded = Arc::new(AtomicBool::new(false));
        let overflow = exceeded.clone();
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = output
                .by_ref()
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes);
            if bytes.len() > 4 * 1024 * 1024 {
                overflow.store(true, Ordering::Release);
            }
            result.map(|_| bytes)
        });
        let until = Instant::now() + Duration::from_secs(10);
        let result = loop {
            if cancel.load(Ordering::Acquire)
                || exceeded.load(Ordering::Acquire)
                || Instant::now() >= until
            {
                tree.force(&mut child);
                let _ = child.wait();
                break Err(
                    "Container discovery cancelled, timed out or exceeded its metadata bound"
                        .to_string(),
                );
            }
            match tree.poll(&mut child) {
                Ok(Some(status)) => {
                    break if status.success() {
                        Ok(())
                    } else {
                        Err("Docker metadata inspection failed".into())
                    }
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => {
                    tree.force(&mut child);
                    let _ = child.wait();
                    break Err("Cannot inspect running development containers".into());
                }
            }
        };
        let bytes = reader
            .join()
            .map_err(|_| "Docker metadata reader failed")?
            .map_err(|_| "Cannot read Docker metadata")?;
        result?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("Docker metadata exceeds 4 MiB".into());
        }
        Ok(bytes)
    }
}
fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
fn jsonc(text: &str) -> Result<serde_json::Value, String> {
    if text.len() > 1024 * 1024 {
        return Err("Dev Container configuration exceeds 1 MiB".into());
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut i = 0;
    let mut string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            string = true;
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                bytes[i] = b' ';
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            bytes[i] = b' ';
            bytes[i + 1] = b' ';
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] != b'\n' {
                    bytes[i] = b' ';
                }
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return Err("Unclosed Dev Container comment".into());
            }
            bytes[i] = b' ';
            bytes[i + 1] = b' ';
            i += 2;
            continue;
        }
        i += 1;
    }
    string = false;
    escaped = false;
    for i in 0..bytes.len() {
        if string {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                string = false;
            }
        } else if bytes[i] == b'"' {
            string = true;
        } else if bytes[i] == b',' {
            let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
            if matches!(next, Some(b'}' | b']')) {
                bytes[i] = b' ';
            }
        }
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid Dev Container JSONC".into())
}
fn expand_workspace(text: &str, root: &Path, mapped: &str) -> Result<String, String> {
    let text = text
        .replace(
            "${localWorkspaceFolderBasename}",
            root.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(""),
        )
        .replace("${containerWorkspaceFolder}", mapped);
    if text.contains("${") || !text.starts_with('/') || text.split('/').any(|part| part == "..") {
        return Err("Dev Container workspace requires explicit resolved settings".into());
    }
    Ok(text)
}
/// Parse whitelisted fields only. Full inspect/env data is never persisted/logged.
pub fn candidates(
    root: &Path,
    environments: &[DevEnvironment],
    context: &str,
    daemon: &str,
    docker: &Path,
    inspect: &serde_json::Value,
) -> Result<Vec<Candidate>, String> {
    if !(daemon.starts_with("unix://") || daemon.starts_with("npipe://")) {
        return Err("Automatic workspace proof requires a local Docker daemon; use explicit container mappings in CLI Interpreters".into());
    }
    let normalized_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let root = normalized_root.as_path();
    let entries = inspect
        .as_array()
        .ok_or("Invalid Docker inspection result")?;
    if entries.len() > 128 {
        return Err("Container discovery exceeds 128 running containers".into());
    }
    let mut result = Vec::new();
    for entry in entries {
        if entry["State"]["Running"] != true {
            continue;
        }
        let Some(id) = entry["Id"]
            .as_str()
            .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        let labels = &entry["Config"]["Labels"];
        let env: std::collections::BTreeMap<&str, &str> = entry["Config"]["Env"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str()?.split_once('='))
            .collect();
        let mappings: Vec<_> = entry["Mounts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|mount| mount["Type"] == "bind")
            .filter_map(|mount| {
                let source = PathBuf::from(mount["Source"].as_str()?);
                let destination = mount["Destination"].as_str()?;
                if !destination.starts_with('/') || !source.is_absolute() {
                    return None;
                }
                let source = source.canonicalize().unwrap_or(source);
                let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
                (root.starts_with(&source) || source.starts_with(&root))
                    .then(|| PathMapping::new(source, destination))
            })
            .collect();
        let Some(mapped) = map_to_remote(&mappings, root) else {
            continue;
        };
        for environment in environments {
            let mut user = entry["Config"]["User"]
                .as_str()
                .filter(|user| !user.is_empty())
                .map(str::to_string);
            let mut execution_environment = None;
            let service = match environment.kind {
                DevEnvironmentKind::Sail => continue,
                DevEnvironmentKind::Ddev => {
                    if !labels["com.ddev.approot"]
                        .as_str()
                        .is_some_and(|path| same_path(Path::new(path), root))
                        || labels["com.docker.compose.service"] != "web"
                    {
                        continue;
                    }
                    "web".to_string()
                }
                DevEnvironmentKind::Lando => {
                    if !env
                        .get("LANDO_APP_ROOT")
                        .is_some_and(|path| same_path(Path::new(path), root))
                        || !env
                            .get("LANDO_SERVICE_TYPE")
                            .is_some_and(|kind| kind.starts_with("php"))
                    {
                        continue;
                    }
                    if let Some(value) = env.get("LANDO_WEBROOT_USER") {
                        user = Some((*value).into());
                    }
                    env.get("LANDO_SERVICE_NAME")
                        .ok_or("Lando PHP service has no identity")?
                        .to_string()
                }
                DevEnvironmentKind::DevContainer => {
                    if !labels["devcontainer.local_folder"]
                        .as_str()
                        .is_some_and(|path| same_path(Path::new(path), root))
                    {
                        continue;
                    }
                    let Some(config) = labels["devcontainer.config_file"].as_str() else {
                        continue;
                    };
                    let config_path = if config.starts_with("file:") {
                        url::Url::parse(config)
                            .ok()
                            .and_then(|url| url.to_file_path().ok())
                    } else {
                        Some(PathBuf::from(config))
                    };
                    if !config_path.is_some_and(|path| same_path(&path, &environment.config)) {
                        continue;
                    }
                    let mut layers = Vec::new();
                    if let Some(metadata) = labels["devcontainer.metadata"].as_str() {
                        if metadata.len() > 65536 {
                            return Err("Dev Container metadata exceeds bounds".into());
                        }
                        let metadata: serde_json::Value = serde_json::from_str(metadata)
                            .map_err(|_| "Invalid Dev Container metadata")?;
                        match metadata {
                            serde_json::Value::Array(items) => layers.extend(items),
                            serde_json::Value::Object(_) => layers.push(metadata),
                            _ => return Err("Invalid Dev Container metadata".into()),
                        }
                    }
                    let text = super::dev_environments::read_configuration(&environment.config)
                        .ok_or("Cannot read bounded Dev Container configuration")?;
                    let config = jsonc(&text)?;
                    layers.push(config.clone());
                    let (settings, selected_user) =
                        super::devcontainer_environment::Environment::from_layers(&layers)?;
                    if let Some(value) = selected_user {
                        // Preserve templates without consulting host secrets or executing
                        // PHP. The helper resolves/revalidates the actual exec user.
                        if !value.contains("${") {
                            user = Some(value);
                        }
                    }
                    execution_environment = Some(settings);
                    if let Some(folder) = config["workspaceFolder"].as_str() {
                        let folder = expand_workspace(folder, root, &mapped)?;
                        if !(folder == mapped || folder.starts_with(&format!("{mapped}/"))) {
                            return Err(
                                "Dev Container workspaceFolder is not inside the proven bind mount"
                                    .into(),
                            );
                        }
                    }
                    labels["com.docker.compose.service"]
                        .as_str()
                        .unwrap_or("workspace")
                        .to_string()
                }
            };
            let target = ContainerExecTarget {
                container_id: id.into(),
                context: context.into(),
                daemon_host: daemon.into(),
                docker: Some(docker.into()),
                user,
                workspace_root: mapped.clone(),
                workspace_local: root.to_path_buf(),
                control_php: "php".into(),
                devcontainer_environment: execution_environment,
            };
            target.validate()?;
            let mut interpreter = PhpInterpreter::remote(
                format!(
                    "{} PHP ({service}, {})",
                    environment.kind.label(),
                    &id[..12]
                ),
                PhpTarget::ContainerExec(target),
                "php",
            );
            interpreter.scope = InterpreterScope::Project;
            interpreter.path_mappings = mappings.clone();
            result.push(Candidate {
                environment: environment.kind,
                service,
                interpreter,
            });
        }
    }
    Ok(result)
}

pub fn discover(
    root: &Path,
    environments: &[DevEnvironment],
    context: &str,
    inspector: &dyn Inspector,
    docker: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<Candidate>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Container discovery cancelled".into());
    }
    if context.is_empty() || context.starts_with('-') || context.chars().any(char::is_control) {
        return Err("Choose an explicit Docker context".into());
    }
    let prefix = vec!["--context".to_string(), context.to_string()];
    let mut args = prefix.clone();
    args.extend(["context".into(), "inspect".into(), context.into()]);
    let context_info: serde_json::Value = serde_json::from_slice(&inspector.output(&args, cancel)?)
        .map_err(|_| "Invalid Docker context metadata")?;
    let daemon = context_info[0]["Endpoints"]["docker"]["Host"]
        .as_str()
        .ok_or("Docker context has no endpoint")?;
    if !(daemon.starts_with("unix://") || daemon.starts_with("npipe://")) {
        return Err(
            "Remote Docker daemon requires explicit user mappings in CLI Interpreters".into(),
        );
    }
    let mut args = prefix.clone();
    args.extend([
        "ps".into(),
        "--no-trunc".into(),
        "--format".into(),
        "{{.ID}}".into(),
    ]);
    let ids = inspector.output(&args, cancel)?;
    let ids = std::str::from_utf8(&ids).map_err(|_| "Invalid Docker container list")?;
    let ids: Vec<_> = ids.lines().filter(|id| !id.is_empty()).collect();
    if ids.len() > 128 {
        return Err("Container discovery exceeds 128 running containers".into());
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids
        .iter()
        .any(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("Docker returned a non-immutable container ID".into());
    }
    let mut args = prefix;
    args.extend(["inspect".into(), "--type".into(), "container".into()]);
    args.extend(ids.iter().map(|id| id.to_string()));
    let info: serde_json::Value = serde_json::from_slice(&inspector.output(&args, cancel)?)
        .map_err(|_| "Invalid running-container metadata")?;
    candidates(root, environments, context, daemon, docker, &info)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info(root: &Path, kind: DevEnvironmentKind, config: &Path) -> serde_json::Value {
        let labels = match kind {
            DevEnvironmentKind::Ddev => {
                serde_json::json!({"com.ddev.approot":root,"com.docker.compose.service":"web"})
            }
            DevEnvironmentKind::DevContainer => {
                serde_json::json!({"devcontainer.local_folder":root,"devcontainer.config_file":config,"devcontainer.metadata":"[{\"remoteUser\":\"vscode\"}]"})
            }
            _ => serde_json::json!({}),
        };
        serde_json::json!([{"Id":"a".repeat(64),"State":{"Running":true},"Config":{"User":"1000","Labels":labels,"Env":[format!("LANDO_APP_ROOT={}",root.display()),"LANDO_SERVICE_TYPE=php","LANDO_SERVICE_NAME=appserver","LANDO_WEBROOT_USER=www-data","SECRET=not-persisted"]},"Mounts":[{"Type":"bind","Source":root,"Destination":"/workspace"}]}])
    }
    #[test]
    fn ddev_lando_and_devcontainers_import_actual_running_ids_users_and_bind_roots() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("devcontainer.json");
        std::fs::write(
            &config,
            "{ // comment\n \"workspaceFolder\": \"/workspace\", \"remoteUser\": \"developer\", }",
        )
        .unwrap();
        for kind in [
            DevEnvironmentKind::Ddev,
            DevEnvironmentKind::Lando,
            DevEnvironmentKind::DevContainer,
        ] {
            let env = DevEnvironment {
                kind,
                config: config.clone(),
                service: None,
                php_version: None,
            };
            let result = candidates(
                dir.path(),
                &[env],
                "default",
                "unix:///socket",
                Path::new("/usr/bin/docker"),
                &info(dir.path(), kind, &config),
            )
            .unwrap();
            assert_eq!(result.len(), 1);
            let target = &result[0].interpreter.target;
            let PhpTarget::ContainerExec(target) = target else {
                panic!("real target")
            };
            assert_eq!(target.container_id, "a".repeat(64));
            assert_eq!(target.workspace_root, "/workspace");
            if kind == DevEnvironmentKind::DevContainer {
                assert_eq!(
                    target
                        .devcontainer_environment
                        .as_ref()
                        .unwrap()
                        .user_env_probe,
                    "loginInteractiveShell"
                );
            } else {
                assert!(target.devcontainer_environment.is_none());
            }
            assert_eq!(
                target.user.as_deref(),
                Some(match kind {
                    DevEnvironmentKind::Lando => "www-data",
                    DevEnvironmentKind::DevContainer => "developer",
                    _ => "1000",
                })
            );
            let json = serde_json::to_string(&result[0].interpreter).unwrap();
            assert!(!json.contains("not-persisted"));
            assert!(!json.contains("SECRET"));
        }
    }
    #[test]
    fn importing_declared_user_templates_does_not_resolve_host_environment_or_probe() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("devcontainer.json");
        std::fs::write(
            &config,
            r#"{"remoteUser":"${localEnv:RUSTPHP_EXEC_USER:developer}"}"#,
        )
        .unwrap();
        let environment = DevEnvironment {
            kind: DevEnvironmentKind::DevContainer,
            config: config.clone(),
            service: None,
            php_version: None,
        };
        let result = candidates(
            dir.path(),
            &[environment],
            "default",
            "unix:///socket",
            Path::new("docker"),
            &info(dir.path(), DevEnvironmentKind::DevContainer, &config),
        )
        .unwrap();
        let PhpTarget::ContainerExec(target) = &result[0].interpreter.target else {
            panic!("container")
        };
        assert_eq!(
            target.declared_user(),
            Some("${localEnv:RUSTPHP_EXEC_USER:developer}")
        );
        assert_eq!(target.user.as_deref(), Some("1000"));
        assert_eq!(
            target
                .devcontainer_environment
                .as_ref()
                .unwrap()
                .execution_user
                .as_deref(),
            Some("${localEnv:RUSTPHP_EXEC_USER:developer}")
        );
    }
    #[test]
    fn stopped_unrelated_volume_only_and_remote_daemon_inputs_never_guess_mappings() {
        let root = &crate::test_paths::abs("/project");
        let config = &crate::test_paths::abs("/project/.ddev/config.yaml");
        let env = DevEnvironment {
            kind: DevEnvironmentKind::Ddev,
            config: config.into(),
            service: None,
            php_version: None,
        };
        let base = info(root, DevEnvironmentKind::Ddev, config);
        let parse = |value: &serde_json::Value| {
            candidates(
                root,
                std::slice::from_ref(&env),
                "default",
                "unix:///socket",
                Path::new("docker"),
                value,
            )
            .unwrap()
        };
        let mut stopped = base.clone();
        stopped[0]["State"]["Running"] = false.into();
        assert!(parse(&stopped).is_empty());
        let mut volume = base.clone();
        volume[0]["Mounts"][0]["Type"] = "volume".into();
        assert!(parse(&volume).is_empty());
        let mut unrelated = base.clone();
        unrelated[0]["Config"]["Labels"]["com.ddev.approot"] = "/other".into();
        assert!(parse(&unrelated).is_empty());
        assert!(candidates(
            root,
            &[env],
            "remote",
            "ssh://host",
            Path::new("docker"),
            &base
        )
        .is_err());
    }
    #[test]
    fn jsonc_preserves_strings_and_accepts_trailing_commas() {
        let value =
            jsonc("{\"url\":\"https://host/path//text\",/* comment */\"items\":[1,2,],}").unwrap();
        assert_eq!(value["url"], "https://host/path//text");
        assert_eq!(value["items"].as_array().unwrap().len(), 2);
    }
    struct Fake {
        calls: std::sync::Mutex<Vec<Vec<String>>>,
        replies: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    }
    impl Inspector for Fake {
        fn output(&self, args: &[String], _: &AtomicBool) -> Result<Vec<u8>, String> {
            assert!(!args
                .iter()
                .any(|arg| matches!(arg.as_str(), "up" | "start" | "build" | "exec")));
            self.calls.lock().unwrap().push(args.to_vec());
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .ok_or("unexpected metadata request".into())
        }
    }
    #[test]
    fn discovery_uses_only_context_ps_and_inspect_contracts() {
        let root = &crate::test_paths::abs("/project");
        let config = &crate::test_paths::abs("/project/.ddev/config.yaml");
        let env = DevEnvironment {
            kind: DevEnvironmentKind::Ddev,
            config: config.into(),
            service: None,
            php_version: None,
        };
        let fake = Fake {
            calls: Default::default(),
            replies: std::sync::Mutex::new(std::collections::VecDeque::from([
                serde_json::to_vec(
                    &serde_json::json!([{"Endpoints":{"docker":{"Host":"unix:///socket"}}}]),
                )
                .unwrap(),
                format!("{}\n", "a".repeat(64)).into_bytes(),
                serde_json::to_vec(&info(root, DevEnvironmentKind::Ddev, config)).unwrap(),
            ])),
        };
        let result = discover(
            root,
            &[env],
            "default",
            &fake,
            Path::new("docker"),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(fake.calls.lock().unwrap().len(), 3);
    }
}
