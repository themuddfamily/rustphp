//! Remote PHP interpreter targets: Docker image, Docker Compose service, WSL
//! distribution, SSH host and Vagrant machine. Each turns a PHP invocation into
//! the local command line that runs it there, with path mappings applied.

use crate::interpreter_remote::quote;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Where the project directory appears inside a Docker container when no
/// explicit mapping is configured (the reference IDE's default).
pub const DOCKER_PROJECT_ROOT: &str = "/opt/project";
/// Vagrant's default synced folder for the Vagrantfile directory.
pub const VAGRANT_SYNCED_ROOT: &str = "/vagrant";

/// A local directory and the remote path it is visible under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathMapping {
    pub local: PathBuf,
    pub remote: String,
}

impl PathMapping {
    pub fn new(local: impl Into<PathBuf>, remote: impl Into<String>) -> Self {
        Self {
            local: local.into(),
            remote: remote.into(),
        }
    }
}

fn trim_remote(remote: &str) -> &str {
    let trimmed = remote.trim_end_matches('/');
    if trimmed.is_empty() {
        "/"
    } else {
        trimmed
    }
}

/// The remote spelling of `local` through the most specific mapping.
pub fn map_to_remote(mappings: &[PathMapping], local: &Path) -> Option<String> {
    // `\\?\C:\x` (from `canonicalize`) and `C:\x` are the same path; `Path` compares the
    // verbatim and ordinary prefixes as different components.
    let plain =
        |path: &Path| PathBuf::from(without_verbatim_prefix(&path.to_string_lossy()).as_ref());
    let local = plain(local);
    let mapping = mappings
        .iter()
        .filter(|m| local.starts_with(plain(&m.local)))
        .max_by_key(|m| m.local.components().count())?;
    let mapping_local = plain(&mapping.local);
    let relative = local.strip_prefix(&mapping_local).ok()?;
    let mut out = trim_remote(&mapping.remote).to_string();
    for part in relative.components() {
        if !out.ends_with('/') {
            out.push('/');
        }
        out.push_str(&part.as_os_str().to_string_lossy());
    }
    Some(out)
}

/// The local path of a remote one (stack traces, coverage, debugger frames).
pub fn map_to_local(mappings: &[PathMapping], remote: &str) -> Option<PathBuf> {
    let remote_matches = |m: &PathMapping| {
        let root = trim_remote(&m.remote);
        root == "/" || remote == root || remote.starts_with(&format!("{root}/"))
    };
    let mapping = mappings
        .iter()
        .filter(|m| remote_matches(m))
        .max_by_key(|m| trim_remote(&m.remote).len())?;
    let root = trim_remote(&mapping.remote);
    let rest = remote[root.len().min(remote.len())..].trim_start_matches('/');
    let mut out = mapping.local.clone();
    for part in rest.split('/').filter(|p| !p.is_empty()) {
        out.push(part);
    }
    Some(out)
}

/// `docker run` against an image (a fresh container per launch).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockerTarget {
    pub image: String,
    /// Docker CLI; `docker` from `PATH` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Extra `-v` volume bindings, `host:container[:ro]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<String>,
    /// Extra `docker run` options, split like a shell (`--add-host x:1.2.3.4 -e A=b`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run_options: String,
}

/// Classify Docker's `-v` syntax without executing Docker. Named volumes are
/// allowed but cannot be used to map host source locations in the IDE.
fn docker_bind_mount(volume: &str) -> Result<Option<PathMapping>, String> {
    let volume = volume.trim();
    if volume.is_empty() || volume.chars().any(char::is_control) {
        return Err("Enter a single-line Docker volume binding".into());
    }
    let bytes = volume.as_bytes();
    let windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    let offset = if windows_drive { 2 } else { 0 };
    let separator = volume[offset..]
        .find(':')
        .map(|index| index + offset)
        .ok_or("Docker volumes need a source and an absolute container path")?;
    let source = &volume[..separator];
    let destination = &volume[separator + 1..];
    let (remote, mode) = destination
        .split_once(':')
        .map_or((destination, None), |(remote, mode)| (remote, Some(mode)));
    if !remote.starts_with('/')
        || remote.split('/').any(|part| part == "..")
        || remote.contains('\\')
        || mode.is_some_and(|mode| {
            mode.is_empty() || mode.contains(':') || mode.chars().any(char::is_whitespace)
        })
    {
        return Err("Docker volumes need an absolute container path and optional mode".into());
    }
    if source
        .replace('\\', "/")
        .split('/')
        .any(|part| part == "..")
    {
        return Err("Docker volume source must not contain parent-directory segments".into());
    }
    if Path::new(source).is_absolute() || windows_drive {
        return Ok(Some(PathMapping::new(source, remote)));
    }
    if !source.is_empty()
        && source != "."
        && !source.starts_with('-')
        && source
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Ok(None);
    }
    Err("Docker bind mount source must be an absolute local directory".into())
}

impl DockerTarget {
    /// Host bind mounts in CLI order, excluding named volumes. The project
    /// mount and explicit IDE mappings are merged by `PhpInterpreter::mappings`.
    pub fn bind_mount_mappings(&self) -> Vec<PathMapping> {
        self.volumes
            .iter()
            .filter_map(|volume| docker_bind_mount(volume).ok().flatten())
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeMode {
    /// `docker compose exec` in the running service container.
    #[default]
    Exec,
    /// `docker compose run --rm`, a new container per launch.
    Run,
}

/// A Docker Compose service.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeTarget {
    pub service: String,
    /// `-f` files in order; Compose's default lookup when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compose_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default)]
    pub mode: ComposeMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<PathBuf>,
}

fn compose_host_path(source: &str) -> bool {
    (source == "."
        || source == ".."
        || source.starts_with("./")
        || source.starts_with("../")
        || Path::new(source).is_absolute())
        && !source.contains('$')
        && !source.chars().any(char::is_control)
}

fn compose_local_path(base: &Path, source: &str) -> PathBuf {
    let path = Path::new(source);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    let mut clean = PathBuf::new();
    for component in full.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    clean
}

fn compose_volume(value: &serde_json::Value) -> Option<(&str, &str)> {
    let (source, target) = if let Some(short) = value.as_str() {
        // `SOURCE:TARGET[:MODE]`, where a Windows source starts with a drive
        // (`C:\app:/var/www:ro`, `C:/app:/var/www`).
        let bytes = short.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        let offset = if drive { 2 } else { 0 };
        let separator = short[offset..].find(':')? + offset;
        let source = &short[..separator];
        let mut fields = short[separator + 1..].split(':');
        let target = fields.next()?;
        let _mode = fields.next();
        if fields.next().is_some() {
            return None;
        }
        (source, target)
    } else {
        let object = value.as_object()?;
        if object
            .get("type")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|kind| kind != "bind")
        {
            return None;
        }
        (
            object.get("source")?.as_str()?,
            object.get("target")?.as_str()?,
        )
    };
    (compose_host_path(source)
        && target.starts_with('/')
        && !target.split('/').any(|part| part == "..")
        && !target.chars().any(char::is_control))
    .then_some((source, target))
}

impl ComposeTarget {
    /// Read configured service bind mounts without invoking Docker or evaluating
    /// Compose interpolation. Explicit interpreter mappings may override these.
    pub fn volume_mappings(&self, project_root: &Path) -> Vec<PathMapping> {
        if !project_root.is_absolute() || self.service.is_empty() {
            return Vec::new();
        }
        let files: Vec<PathBuf> = if self.compose_files.is_empty() {
            let Some(default) = [
                "compose.yaml",
                "compose.yml",
                "docker-compose.yaml",
                "docker-compose.yml",
            ]
            .iter()
            .map(|name| project_root.join(name))
            .find(|path| path.is_file()) else {
                return Vec::new();
            };
            let stem = if default
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("docker-compose"))
            {
                "docker-compose"
            } else {
                "compose"
            };
            let mut files = vec![default];
            for extension in ["yaml", "yml"] {
                let override_file = project_root.join(format!("{stem}.override.{extension}"));
                if override_file.is_file() {
                    files.push(override_file);
                }
            }
            files
        } else {
            self.compose_files
                .iter()
                .map(|path| {
                    if path.is_absolute() {
                        path.clone()
                    } else {
                        project_root.join(path)
                    }
                })
                .collect()
        };
        let base = files[0].parent().unwrap_or(project_root).to_path_buf();
        let mut mappings = Vec::new();
        for file in files {
            if !std::fs::metadata(&file).is_ok_and(|metadata| metadata.len() <= 1024 * 1024) {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&file) else {
                continue;
            };
            let Ok(document) = crate::data_formats::yaml_value(&source) else {
                continue;
            };
            let Some(volumes) = document
                .get("services")
                .and_then(|services| services.get(&self.service))
                .and_then(|service| service.get("volumes"))
                .and_then(serde_json::Value::as_array)
            else {
                continue;
            };
            for volume in volumes {
                let Some((source, target)) = compose_volume(volume) else {
                    continue;
                };
                let local = compose_local_path(&base, source);
                if !local.is_absolute() {
                    continue;
                }
                let target = trim_remote(target);
                mappings.retain(|mapping: &PathMapping| trim_remote(&mapping.remote) != target);
                mappings.push(PathMapping::new(local, target));
            }
        }
        mappings
    }
}

/// A WSL distribution (Windows hosts).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WslTarget {
    /// Empty: the default distribution.
    #[serde(default)]
    pub distribution: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SshAuth {
    /// ssh-agent, default keys or `~/.ssh/config`.
    #[default]
    Agent,
    KeyPair {
        key_file: PathBuf,
    },
    /// Password from the password safe, typed through the IDE's askpass bridge.
    Password,
}

/// An SSH host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub auth: SshAuth,
    /// The Deployment server this interpreter shares its host, credentials and
    /// mappings with (Settings › Deployment).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_config_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

impl Default for SshTarget {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 22,
            user: String::new(),
            auth: SshAuth::Agent,
            deployment_server: None,
            ssh_config_file: None,
            jump_host: None,
        }
    }
}

impl SshTarget {
    pub fn destination(&self) -> String {
        if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        }
    }
    /// Password safe key, shared with an SFTP Deployment server on the same
    /// host, user and port.
    pub fn credential_key(&self) -> String {
        rustphp_secrets::deployment_key("sftp", &self.user, &self.host, self.port)
    }
    /// The saved password, if any (never prompts).
    pub fn saved_password(&self) -> Option<String> {
        rustphp_secrets::peek(&self.credential_key())
    }
}

/// A Vagrant machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VagrantTarget {
    /// Directory containing the `Vagrantfile`.
    pub vagrantfile_dir: PathBuf,
    /// Machine name in a multi-machine Vagrantfile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// `VAGRANT_DEFAULT_PROVIDER` (virtualbox, libvirt, docker, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// Execute in one already-running immutable container; never create/remove it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerExecTarget {
    pub container_id: String,
    pub context: String,
    pub daemon_host: String,
    pub docker: Option<PathBuf>,
    pub user: Option<String>,
    pub workspace_root: String,
    pub workspace_local: PathBuf,
    pub control_php: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devcontainer_environment: Option<super::devcontainer_environment::Environment>,
}
impl ContainerExecTarget {
    pub fn declared_user(&self) -> Option<&str> {
        self.devcontainer_environment
            .as_ref()
            .and_then(|settings| settings.execution_user.as_deref())
            .or(self.user.as_deref())
    }
    pub fn set_declared_user(&mut self, value: &str) {
        let value = (!value.trim().is_empty()).then(|| value.trim().to_string());
        if let Some(settings) = &mut self.devcontainer_environment {
            settings.execution_user = value.clone();
        }
        self.user = value.filter(|value| !value.contains("${"));
    }
    pub fn validate(&self) -> Result<(), String> {
        if let Some(environment) = &self.devcontainer_environment {
            environment.validate()?;
        }
        if self.container_id.len() != 64
            || !self
                .container_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("Choose a full immutable Docker container ID".into());
        }
        for value in [&self.context, &self.daemon_host, &self.control_php] {
            if value.trim().is_empty()
                || value.starts_with('-')
                || value.chars().any(char::is_control)
            {
                return Err("Invalid container execution identity".into());
            }
        }
        if !self.workspace_root.starts_with('/')
            || self.workspace_root.chars().any(char::is_control)
            || self.workspace_root.split('/').any(|part| part == "..")
        {
            return Err("Choose an absolute mapped Unix workspace folder".into());
        }
        if !self.workspace_local.is_absolute()
            || self
                .workspace_local
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err("Choose an absolute local workspace mapping".into());
        }
        if !["unix://", "npipe://", "tcp://", "ssh://"]
            .iter()
            .any(|prefix| self.daemon_host.starts_with(prefix))
        {
            return Err("Choose the exact Docker context daemon endpoint".into());
        }
        if url::Url::parse(&self.daemon_host)
            .ok()
            .is_some_and(|url| url.password().is_some())
        {
            return Err("Docker endpoint credentials must stay in its configured context".into());
        }
        if self.user.as_ref().is_some_and(|user| {
            user.is_empty()
                || user.len() > 256
                || user.split(':').count() > 2
                || user
                    .split(':')
                    .any(|part| part.is_empty() || part.starts_with('-'))
                || !user
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-:".contains(&byte))
        }) {
            return Err("Invalid container execution user".into());
        }
        Ok(())
    }
}

/// Where an interpreter runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum PhpTarget {
    Local,
    Docker(DockerTarget),
    ContainerExec(ContainerExecTarget),
    Compose(ComposeTarget),
    Wsl(WslTarget),
    Ssh(SshTarget),
    Vagrant(VagrantTarget),
}

impl PhpTarget {
    pub fn is_remote(&self) -> bool {
        !matches!(self, PhpTarget::Local)
    }
    pub fn kind_label(&self) -> &'static str {
        match self {
            PhpTarget::Local => "Local",
            PhpTarget::Docker(_) => "Docker",
            PhpTarget::ContainerExec(_) => "Running container",
            PhpTarget::Compose(_) => "Docker Compose",
            PhpTarget::Wsl(_) => "WSL",
            PhpTarget::Ssh(_) => "SSH",
            PhpTarget::Vagrant(_) => "Vagrant",
        }
    }
    /// Short target description for the interpreter list.
    pub fn describe(&self) -> String {
        match self {
            PhpTarget::Local => "Local".into(),
            PhpTarget::Docker(d) => format!("Docker: {}", d.image),
            PhpTarget::ContainerExec(c) => format!(
                "Container: {} ({})",
                &c.container_id[..12.min(c.container_id.len())],
                c.context
            ),
            PhpTarget::Compose(c) => format!("Docker Compose: {}", c.service),
            PhpTarget::Wsl(w) if w.distribution.is_empty() => "WSL".into(),
            PhpTarget::Wsl(w) => format!("WSL: {}", w.distribution),
            PhpTarget::Ssh(s) => format!("SSH: {}:{}", s.destination(), s.port),
            PhpTarget::Vagrant(v) => format!("Vagrant: {}", v.vagrantfile_dir.display()),
        }
    }

    /// Mappings that apply without configuration: Docker's project mount,
    /// Compose service bind mounts, the Vagrantfile directory at `/vagrant`,
    /// and Windows drives under `/mnt/<drive>` for WSL.
    pub fn implicit_mappings(&self, project_root: &Path) -> Vec<PathMapping> {
        match self {
            PhpTarget::Docker(d) => {
                let mut mappings = vec![PathMapping::new(project_root, DOCKER_PROJECT_ROOT)];
                mappings.extend(d.bind_mount_mappings());
                mappings
            }
            PhpTarget::ContainerExec(container) => {
                vec![PathMapping::new(
                    &container.workspace_local,
                    &container.workspace_root,
                )]
            }
            PhpTarget::Compose(compose) => compose.volume_mappings(project_root),
            PhpTarget::Vagrant(v) => {
                vec![PathMapping::new(&v.vagrantfile_dir, VAGRANT_SYNCED_ROOT)]
            }
            PhpTarget::Wsl(w) => wsl_mapping(project_root, &w.distribution)
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Run an arbitrary tool on a target using its project mount and working
    /// directory mapping (for example a Node package manager in WSL).
    pub fn command_line(
        &self,
        project_root: &Path,
        argv: Vec<String>,
        cwd: &Path,
    ) -> Result<CommandLine, String> {
        self.command_line_with_mappings(
            project_root,
            argv,
            cwd,
            &self.implicit_mappings(project_root),
        )
    }

    /// Run a tool through the target's inferred or explicitly configured
    /// project path mappings.
    pub fn command_line_with_mappings(
        &self,
        project_root: &Path,
        argv: Vec<String>,
        cwd: &Path,
        mappings: &[PathMapping],
    ) -> Result<CommandLine, String> {
        let remote_cwd = if self.is_remote() {
            Some(map_to_remote(mappings, cwd).ok_or_else(|| {
                format!("{} is not mapped into {}", cwd.display(), self.kind_label())
            })?)
        } else {
            None
        };
        remote_command_line(
            self,
            RemoteLaunch {
                php_argv: argv,
                remote_cwd,
                project_root,
                local_cwd: Some(cwd),
            },
        )
    }

    pub fn validate(&self) -> Result<(), String> {
        let single_line = |value: &str, what: &str| {
            if value.chars().any(char::is_control) {
                Err(format!("{what} must be a single-line value"))
            } else {
                Ok(())
            }
        };
        match self {
            PhpTarget::Local => Ok(()),
            PhpTarget::ContainerExec(container) => container.validate(),
            PhpTarget::Docker(d) => {
                if d.image.trim().is_empty() || d.image.starts_with('-') {
                    return Err("Choose a Docker image".into());
                }
                single_line(&d.image, "The image")?;
                for volume in &d.volumes {
                    docker_bind_mount(volume)?;
                }
                split_options(&d.run_options).map(|_| ())
            }
            PhpTarget::Compose(c) => {
                if c.service.trim().is_empty() || c.service.starts_with('-') {
                    return Err("Choose a Compose service".into());
                }
                single_line(&c.service, "The service")
            }
            PhpTarget::Wsl(w) => {
                if w.distribution.starts_with('-')
                    || (!w.distribution.is_empty() && w.distribution.trim().is_empty())
                {
                    return Err(
                        "Choose a WSL distribution or leave it empty for the default".into(),
                    );
                }
                single_line(&w.distribution, "The distribution")?;
                if let Some(user) = w.user.as_deref().filter(|user| !user.is_empty()) {
                    if user.starts_with('-') || user.trim().is_empty() {
                        return Err("Choose a WSL user or leave it empty for the default".into());
                    }
                    single_line(user, "The user name")?;
                }
                Ok(())
            }
            PhpTarget::Ssh(s) => {
                if s.host.trim().is_empty() || s.host.starts_with('-') || s.user.starts_with('-') {
                    return Err("Choose an SSH host".into());
                }
                single_line(&s.host, "The host")?;
                single_line(&s.user, "The user name")
            }
            PhpTarget::Vagrant(v) => {
                if !v.vagrantfile_dir.is_absolute() {
                    return Err("Choose the directory containing the Vagrantfile".into());
                }
                Ok(())
            }
        }
    }
}

/// Windows' verbatim forms (`\\?\C:\x`, `\\?\UNC\server\share\x`, as returned by
/// `canonicalize`) in their ordinary spelling (`C:\x`, `\\server\share\x`).
pub(crate) fn without_verbatim_prefix(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix("//?/UNC/"))
    {
        std::borrow::Cow::Owned(format!(r"\\{rest}"))
    } else if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
    {
        std::borrow::Cow::Borrowed(rest)
    } else {
        std::borrow::Cow::Borrowed(path)
    }
}

/// A path inside a WSL distribution as Windows sees it (`\\wsl.localhost\Ubuntu\home\u`,
/// `\\wsl$\Ubuntu\home\u`): `(distribution, /home/u)`.
pub fn wsl_unc_path(windows: &str) -> Option<(String, String)> {
    let plain = without_verbatim_prefix(windows).replace('\\', "/");
    let rest = plain.strip_prefix("//")?;
    let (host, rest) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distribution, path) = rest.split_once('/').unwrap_or((rest, ""));
    if distribution.is_empty() {
        return None;
    }
    let path = path.trim_end_matches('/');
    Some((distribution.to_string(), format!("/{path}")))
}

/// `C:\work\app` → `/mnt/c/work/app` (WSL automount); also the verbatim
/// `\\?\C:\work\app`.
pub fn wsl_path(windows: &str) -> Option<String> {
    let windows = without_verbatim_prefix(windows);
    let windows = windows.as_ref();
    let mut chars = windows.chars();
    let drive = chars.next()?;
    if !drive.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    let rest = &windows[2..];
    let rest = rest.replace('\\', "/");
    Some(format!(
        "/mnt/{}{}",
        drive.to_ascii_lowercase(),
        if rest.is_empty() || rest.starts_with('/') {
            rest
        } else {
            format!("/{rest}")
        }
    ))
}

/// The project's WSL path: a drive path through the automount, or a path inside the
/// selected distribution (`\\wsl.localhost\<distribution>\…`). A project inside another
/// distribution has no mapping.
fn wsl_mapping(project_root: &Path, distribution: &str) -> Option<PathMapping> {
    let text = project_root.to_string_lossy();
    let local = PathBuf::from(without_verbatim_prefix(&text).as_ref());
    if let Some((unc_distribution, remote)) = wsl_unc_path(&text) {
        if !distribution.is_empty() && !unc_distribution.eq_ignore_ascii_case(distribution) {
            return None;
        }
        return Some(PathMapping::new(local, remote));
    }
    let remote = wsl_path(&text)?;
    Some(PathMapping::new(local, remote))
}

/// Splits `docker run` options like a POSIX shell (quotes, backslashes) without
/// running one.
pub fn split_options(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => current.push(c),
                        None => return Err("Unterminated quote in options".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => current.push(c),
                            Some(c) => {
                                current.push('\\');
                                current.push(c);
                            }
                            None => return Err("Unterminated quote in options".into()),
                        },
                        Some(c) => current.push(c),
                        None => return Err("Unterminated quote in options".into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next() {
                    current.push(c);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                current.push(c);
            }
        }
    }
    if in_word {
        out.push(current);
    }
    Ok(out)
}

/// A fully resolved local process: what to spawn to run PHP on the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Password safe key of a password the transport will ask for through
    /// the IDE's askpass bridge (SSH password authentication).
    pub password_key: Option<String>,
}

impl CommandLine {
    /// Prepare a private saved-password askpass responder. Keep the returned
    /// guard until this command's process has physically retired.
    pub fn prepare_credentials(
        &self,
        command: &mut std::process::Command,
    ) -> Result<Option<super::credentials::SshPasswordBridge>, String> {
        if self.password_key.is_none() {
            return Ok(None);
        }
        let helper = std::env::current_exe()
            .map_err(|_| "Cannot locate the RustPHP SSH askpass helper".to_string())?;
        self.prepare_credentials_with_helper(command, &helper)
    }

    /// Explicit helper path for embedders and protocol fixtures. The executable
    /// must implement RustPHP's askpass helper dispatch; a test harness does not.
    pub fn prepare_credentials_with_helper(
        &self,
        command: &mut std::process::Command,
        helper: &Path,
    ) -> Result<Option<super::credentials::SshPasswordBridge>, String> {
        let Some(key) = &self.password_key else {
            return Ok(None);
        };
        let destination = self
            .args
            .windows(2)
            .find(|args| args[0] == "--")
            .map(|args| args[1].clone())
            .ok_or("SSH password command has no destination")?;
        let bridge =
            super::credentials::SshPasswordBridge::start(key.clone(), destination, helper)?;
        bridge.configure(command);
        Ok(Some(bridge))
    }

    pub fn to_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &self.env {
            command.env(key, value);
        }
        command
    }
    /// Shell-quoted rendering for logs and the run console header.
    pub fn display(&self) -> String {
        std::iter::once(self.program.to_string_lossy().into_owned())
            .chain(self.args.iter().cloned())
            .map(|word| {
                if !word.is_empty()
                    && word
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%".contains(c))
                {
                    word
                } else {
                    quote(&word)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Inputs of a remote launch, already path-mapped.
pub(crate) struct RemoteLaunch<'a> {
    /// PHP executable on the target followed by its arguments.
    pub php_argv: Vec<String>,
    /// Remote working directory.
    pub remote_cwd: Option<String>,
    pub project_root: &'a Path,
    pub local_cwd: Option<&'a Path>,
}

fn tool(configured: &Option<PathBuf>, name: &str) -> PathBuf {
    configured.clone().unwrap_or_else(|| PathBuf::from(name))
}

/// One command string for transports that hand it to a remote login shell.
fn remote_shell_command(php_argv: &[String], remote_cwd: Option<&str>) -> String {
    let words = php_argv
        .iter()
        .map(|word| quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    match remote_cwd {
        Some(dir) => format!("cd {} && exec {words}", quote(dir)),
        None => format!("exec {words}"),
    }
}

pub(crate) fn remote_command_line(
    target: &PhpTarget,
    launch: RemoteLaunch<'_>,
) -> Result<CommandLine, String> {
    target.validate()?;
    let mut line = CommandLine {
        program: PathBuf::new(),
        args: Vec::new(),
        cwd: launch.local_cwd.map(Path::to_path_buf),
        env: Vec::new(),
        password_key: None,
    };
    match target {
        PhpTarget::Local => {
            let mut argv = launch.php_argv.into_iter();
            line.program = PathBuf::from(argv.next().ok_or("Missing PHP executable")?);
            line.args = argv.collect();
        }
        PhpTarget::ContainerExec(container) => {
            return super::container_exec::command_line(
                container,
                launch.php_argv,
                launch
                    .remote_cwd
                    .or_else(|| Some(container.workspace_root.clone())),
                launch.local_cwd,
            );
        }
        PhpTarget::Docker(d) => {
            line.program = tool(&d.docker, "docker");
            line.args = vec!["run".into(), "--rm".into(), "-i".into()];
            if let Some(network) = d.network.as_deref().filter(|n| !n.is_empty()) {
                line.args.extend(["--network".into(), network.into()]);
            }
            line.args.extend([
                "-v".into(),
                format!(
                    "{}:{DOCKER_PROJECT_ROOT}",
                    launch.project_root.to_string_lossy()
                ),
            ]);
            for volume in d.volumes.iter().filter(|v| !v.trim().is_empty()) {
                line.args.extend(["-v".into(), volume.trim().into()]);
            }
            if let Some(dir) = &launch.remote_cwd {
                line.args.extend(["-w".into(), dir.clone()]);
            }
            line.args.extend(split_options(&d.run_options)?);
            // Docker on Linux needs this alias only for commands that reach
            // the IDE on `host.docker.internal`. Do not require host-gateway
            // support for ordinary interpreter probes or non-debug runs.
            if cfg!(target_os = "linux")
                && launch
                    .php_argv
                    .iter()
                    .any(|arg| arg.contains("host.docker.internal"))
                && !d.run_options.contains("host.docker.internal")
                && d.network.as_deref() != Some("host")
            {
                line.args
                    .push("--add-host=host.docker.internal:host-gateway".into());
            }
            // The image's entrypoint may not run its arguments; PHP is the command.
            line.args.push("--entrypoint=".into());
            line.args.push(d.image.clone());
            line.args.extend(launch.php_argv);
            line.cwd = Some(launch.project_root.to_path_buf());
        }
        PhpTarget::Compose(c) => {
            line.program = tool(&c.docker, "docker");
            line.args.push("compose".into());
            for file in &c.compose_files {
                line.args
                    .extend(["-f".into(), file.to_string_lossy().into_owned()]);
            }
            if let Some(name) = c.project_name.as_deref().filter(|n| !n.is_empty()) {
                line.args.extend(["-p".into(), name.into()]);
            }
            for file in &c.env_files {
                line.args
                    .extend(["--env-file".into(), file.to_string_lossy().into_owned()]);
            }
            match c.mode {
                ComposeMode::Exec => line.args.extend(["exec".into(), "-T".into()]),
                ComposeMode::Run => {
                    line.args
                        .extend(["run".into(), "--rm".into(), "-T".into(), "--no-deps".into()])
                }
            }
            if let Some(dir) = &launch.remote_cwd {
                line.args.extend(["-w".into(), dir.clone()]);
            }
            line.args.push("--".into());
            line.args.push(c.service.clone());
            line.args.extend(launch.php_argv);
            // Compose resolves relative files and `.env` against its directory.
            line.cwd = Some(
                c.compose_files
                    .first()
                    .and_then(|f| f.parent())
                    .filter(|p| p.is_absolute())
                    .unwrap_or(launch.project_root)
                    .to_path_buf(),
            );
        }
        PhpTarget::Wsl(w) => {
            line.program = PathBuf::from("wsl.exe");
            if !w.distribution.is_empty() {
                line.args
                    .extend(["--distribution".into(), w.distribution.clone()]);
            }
            if let Some(user) = w.user.as_deref().filter(|u| !u.is_empty()) {
                line.args.extend(["--user".into(), user.into()]);
            }
            if let Some(dir) = &launch.remote_cwd {
                line.args.extend(["--cd".into(), dir.clone()]);
            }
            line.args.push("--exec".into());
            line.args.extend(launch.php_argv);
        }
        PhpTarget::Ssh(s) => {
            line.program = PathBuf::from("ssh");
            if s.port != 22 {
                line.args.extend(["-p".into(), s.port.to_string()]);
            }
            if let Some(file) = &s.ssh_config_file {
                line.args
                    .extend(["-F".into(), file.to_string_lossy().into_owned()]);
            }
            if let Some(jump) = s.jump_host.as_deref().filter(|j| !j.is_empty()) {
                line.args.extend(["-J".into(), jump.into()]);
            }
            match &s.auth {
                SshAuth::Agent => line.args.extend(["-o".into(), "BatchMode=yes".into()]),
                SshAuth::KeyPair { key_file } => line.args.extend([
                    "-o".into(),
                    "BatchMode=yes".into(),
                    "-o".into(),
                    "IdentitiesOnly=yes".into(),
                    "-i".into(),
                    key_file.to_string_lossy().into_owned(),
                ]),
                SshAuth::Password => {
                    line.args.extend([
                        "-o".into(),
                        "BatchMode=no".into(),
                        "-o".into(),
                        "PreferredAuthentications=password,keyboard-interactive".into(),
                        "-o".into(),
                        "NumberOfPasswordPrompts=1".into(),
                    ]);
                    line.password_key = Some(s.credential_key());
                }
            }
            line.args.extend([
                "-o".into(),
                "ConnectTimeout=10".into(),
                "-o".into(),
                "StrictHostKeyChecking=yes".into(),
                "-T".into(),
                "--".into(),
                s.destination(),
                remote_shell_command(&launch.php_argv, launch.remote_cwd.as_deref()),
            ]);
        }
        PhpTarget::Vagrant(v) => {
            line.program = PathBuf::from("vagrant");
            line.args.push("ssh".into());
            if let Some(machine) = v.machine.as_deref().filter(|m| !m.is_empty()) {
                line.args.push(machine.into());
            }
            line.args.extend([
                "-c".into(),
                remote_shell_command(&launch.php_argv, launch.remote_cwd.as_deref()),
                "--".into(),
                "-T".into(),
            ]);
            if let Some(provider) = v.provider.as_deref().filter(|p| !p.is_empty()) {
                line.env
                    .push(("VAGRANT_DEFAULT_PROVIDER".into(), provider.into()));
            }
            line.cwd = Some(v.vagrantfile_dir.clone());
        }
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_docker_probes_do_not_require_the_host_gateway() {
        let target = PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            docker: None,
            network: None,
            volumes: Vec::new(),
            run_options: String::new(),
        });
        let root = std::env::temp_dir();
        let line = remote_command_line(
            &target,
            RemoteLaunch {
                php_argv: vec!["php".into(), "-v".into()],
                remote_cwd: None,
                project_root: &root,
                local_cwd: None,
            },
        )
        .unwrap();
        assert!(!line
            .args
            .iter()
            .any(|arg| arg.contains("host.docker.internal")));
    }

    /// Docker on Linux maps `host.docker.internal` to the host so Xdebug in
    /// the container reaches the IDE. With `RUSTPHP_DOCKER_TESTS=1` (and a
    /// `php:8.3-cli` image) the container really connects to a listener here.
    #[test]
    fn docker_launches_reach_the_host() {
        let target = PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            docker: None,
            network: None,
            volumes: Vec::new(),
            run_options: String::new(),
        });
        let root = std::env::temp_dir();
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let code = format!("$s = @fsockopen('host.docker.internal', {port}, $e, $m, 10); echo $s ? 'connected' : \"failed: $m\";");
        let line = remote_command_line(
            &target,
            RemoteLaunch {
                php_argv: vec!["php".into(), "-r".into(), code],
                remote_cwd: None,
                project_root: &root,
                local_cwd: None,
            },
        )
        .unwrap();
        if cfg!(target_os = "linux") {
            assert!(
                line.args
                    .contains(&"--add-host=host.docker.internal:host-gateway".to_string()),
                "{:?}",
                line.args
            );
        }
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let accept = std::thread::spawn(move || listener.accept().is_ok());
        let out = std::process::Command::new(&line.program)
            .args(&line.args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            stdout.trim(),
            "connected",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(accept.join().unwrap());
    }

    #[test]
    fn mappings_pick_the_most_specific_root_both_ways() {
        let mappings = [
            PathMapping::new("/home/u/app", "/var/www"),
            PathMapping::new("/home/u/app/vendor", "/opt/vendor/"),
        ];
        assert_eq!(
            map_to_remote(&mappings, Path::new("/home/u/app/src/A.php")).as_deref(),
            Some("/var/www/src/A.php")
        );
        assert_eq!(
            map_to_remote(&mappings, Path::new("/home/u/app/vendor/x/y.php")).as_deref(),
            Some("/opt/vendor/x/y.php")
        );
        assert_eq!(
            map_to_remote(&mappings, Path::new("/home/u/app")).as_deref(),
            Some("/var/www")
        );
        assert_eq!(map_to_remote(&mappings, Path::new("/etc/passwd")), None);
        assert_eq!(
            map_to_local(&mappings, "/var/www/src/A.php"),
            Some(PathBuf::from("/home/u/app/src/A.php"))
        );
        assert_eq!(
            map_to_local(&mappings, "/opt/vendor/x/y.php"),
            Some(PathBuf::from("/home/u/app/vendor/x/y.php"))
        );
        assert_eq!(map_to_local(&mappings, "/var/wwwx/a.php"), None);
        let root = [PathMapping::new("/srv", "/")];
        assert_eq!(map_to_local(&root, "/a/b"), Some(PathBuf::from("/srv/a/b")));
        assert_eq!(
            map_to_remote(&root, Path::new("/srv/a")).as_deref(),
            Some("/a")
        );
    }

    #[test]
    fn wsl_paths() {
        assert_eq!(wsl_path(r"C:\work\app").as_deref(), Some("/mnt/c/work/app"));
        assert_eq!(wsl_path("D:").as_deref(), Some("/mnt/d"));
        assert_eq!(wsl_path("/home/u"), None);
        // `canonicalize` on Windows returns verbatim paths.
        assert_eq!(
            wsl_path(r"\\?\C:\work\app").as_deref(),
            Some("/mnt/c/work/app")
        );
        assert_eq!(wsl_path(r"\\wsl.localhost\Ubuntu\home"), None);
    }

    #[test]
    fn wsl_unc_paths_map_into_the_selected_distribution() {
        for path in [
            r"\\wsl.localhost\Ubuntu\home\dev\app",
            r"\\wsl$\Ubuntu\home\dev\app\",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\dev\app",
            "//wsl.localhost/Ubuntu/home/dev/app",
        ] {
            assert_eq!(
                wsl_unc_path(path),
                Some(("Ubuntu".into(), "/home/dev/app".into())),
                "{path}"
            );
        }
        assert_eq!(
            wsl_unc_path(r"\\wsl.localhost\Ubuntu"),
            Some(("Ubuntu".into(), "/".into()))
        );
        assert_eq!(wsl_unc_path(r"\\server\share\x"), None);
        assert_eq!(wsl_unc_path(r"C:\work"), None);
        let root = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\app");
        let mapping = wsl_mapping(root, "ubuntu").unwrap();
        assert_eq!(mapping.remote, "/home/dev/app");
        assert!(wsl_mapping(root, "Debian").is_none());
        assert_eq!(wsl_mapping(root, "").unwrap().remote, "/home/dev/app");
        // Verbatim paths of files and directories map like their ordinary spelling.
        let mappings = [PathMapping::new(r"C:\work\app", "/mnt/c/work/app")];
        assert_eq!(
            map_to_remote(&mappings, Path::new(r"\\?\C:\work\app\sub\a.php")).as_deref(),
            if cfg!(windows) {
                Some("/mnt/c/work/app/sub/a.php")
            } else {
                None
            }
        );
        let verbatim = wsl_mapping(Path::new(r"\\?\C:\work\app"), "").unwrap();
        assert_eq!(verbatim.local, PathBuf::from(r"C:\work\app"));
        assert_eq!(verbatim.remote, "/mnt/c/work/app");
    }

    #[test]
    fn wsl_distribution_and_user_are_validated_as_separate_arguments() {
        let target = WslTarget {
            distribution: "Ubuntu-24.04".into(),
            user: Some("developer".into()),
        };
        assert!(PhpTarget::Wsl(target.clone()).validate().is_ok());
        let saved = serde_json::to_string(&target).unwrap();
        assert_eq!(serde_json::from_str::<WslTarget>(&saved).unwrap(), target);
        assert!(PhpTarget::Wsl(WslTarget::default()).validate().is_ok());
        for (distribution, user) in [
            ("-evil", Some("dev")),
            ("Ubuntu\nother", Some("dev")),
            ("Ubuntu", Some("-root")),
            ("Ubuntu", Some("user\nother")),
            ("Ubuntu", Some("   ")),
        ] {
            assert!(PhpTarget::Wsl(WslTarget {
                distribution: distribution.into(),
                user: user.map(str::to_string),
            })
            .validate()
            .is_err());
        }
        assert!(
            PhpTarget::Wsl(WslTarget {
                distribution: String::new(),
                user: Some(String::new()),
            })
            .validate()
            .is_ok(),
            "legacy empty user remains the default"
        );
    }

    #[test]
    fn compose_short_volumes_keep_windows_drive_sources() {
        // Drive sources are host paths on Windows only.
        for (short, source, target, windows_only) in [
            (r"C:\app:/var/www:ro", r"C:\app", "/var/www", true),
            ("C:/app:/var/www", "C:/app", "/var/www", true),
            ("./src:/srv/app:ro", "./src", "/srv/app", false),
        ] {
            let expected = (cfg!(windows) || !windows_only).then_some((source, target));
            assert_eq!(
                compose_volume(&serde_json::json!(short)),
                expected,
                "{short}"
            );
        }
        let posix = serde_json::json!("/home/u/app:/srv/app");
        assert_eq!(compose_volume(&posix).is_some(), !cfg!(windows));
        assert_eq!(compose_volume(&serde_json::json!("a:b:c:d")), None);
    }

    #[test]
    fn docker_bind_mounts_validate_paths_and_distinguish_named_volumes() {
        let windows = docker_bind_mount(r"C:\work\app:/srv/app:ro")
            .unwrap()
            .unwrap();
        assert_eq!(windows.local, PathBuf::from(r"C:\work\app"));
        assert_eq!(windows.remote, "/srv/app");
        assert_eq!(docker_bind_mount("cache_data:/var/cache:rw").unwrap(), None);
        for invalid in [
            "",
            ":/srv/app",
            "./app:/srv/app",
            "/home/u/app:relative",
            "/home/u/../app:/srv/app",
            "/home/u/app:/srv/../bad",
            "/home/u/app:/srv/app:ro:rw",
            "/home/u/app:/srv/app\n--privileged",
        ] {
            assert!(docker_bind_mount(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn options_split_like_a_shell() {
        assert_eq!(
            split_options(r#"--add-host 'db:10.0.0.1' -e "A=b c" x\ y"#).unwrap(),
            ["--add-host", "db:10.0.0.1", "-e", "A=b c", "x y"]
        );
        assert!(split_options("'open").is_err());
        assert!(split_options("  ").unwrap().is_empty());
    }
}
