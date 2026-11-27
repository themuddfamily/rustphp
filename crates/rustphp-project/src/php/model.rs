//! Named PHP CLI interpreters (Settings › PHP › CLI Interpreter) and their
//! persistence: shared ones in the IDE configuration, project ones in the
//! project's `.rustphp` directory.

use super::remote::{
    map_to_local, map_to_remote, remote_command_line, CommandLine, PathMapping, PhpTarget,
    RemoteLaunch,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Visibility of an interpreter definition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterpreterScope {
    /// Available in every project ("Visible for all projects").
    #[default]
    Shared,
    /// Stored with and visible in one project only.
    Project,
}

/// One `-d name=value` configuration option.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IniDirective {
    pub name: String,
    pub value: String,
}

impl IniDirective {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// Persisted debugger override; absence uses matching probe metadata, then Xdebug 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DebuggerKind {
    Xdebug3,
    Xdebug2,
    ZendDebugger,
}
impl DebuggerKind {
    pub fn select(explicit: Option<Self>, info: Option<&super::probe::PhpInfo>) -> Self {
        explicit.unwrap_or_else(|| match info {
            Some(info) if info.xdebug.is_some() => {
                if info
                    .xdebug
                    .as_ref()
                    .is_some_and(|x| x.version.split('.').next() == Some("2"))
                {
                    Self::Xdebug2
                } else {
                    Self::Xdebug3
                }
            }
            Some(info) if info.zend_debugger.is_some() => Self::ZendDebugger,
            _ => Self::Xdebug3,
        })
    }
}

/// A configured PHP CLI interpreter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpInterpreter {
    /// Unique display name (`PHP 8.4`, `Docker php:8.3-cli`).
    pub name: String,
    /// PHP executable: a local path, or the path on the remote target.
    pub php: String,
    #[serde(default, skip)]
    pub scope: InterpreterScope,
    pub target: PhpTarget,
    /// Additional `-d` configuration options.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<IniDirective>,
    /// `-c` configuration file (path on the target).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file: Option<String>,
    /// Debugger extension loaded only for debug sessions (`-dzend_extension=`),
    /// so ordinary runs stay fast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debugger_extension: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debugger_kind: Option<DebuggerKind>,
    /// Explicit path mappings (in addition to the target's implicit ones).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_mappings: Vec<PathMapping>,
}

impl PhpInterpreter {
    pub fn local(name: impl Into<String>, php: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            php: php.into().to_string_lossy().into_owned(),
            scope: InterpreterScope::Shared,
            target: PhpTarget::Local,
            options: Vec::new(),
            config_file: None,
            debugger_extension: None,
            debugger_kind: None,
            path_mappings: Vec::new(),
        }
    }

    pub fn remote(name: impl Into<String>, target: PhpTarget, php: impl Into<String>) -> Self {
        Self {
            target,
            php: php.into(),
            ..Self::local(name, "")
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Enter an interpreter name".into());
        }
        if self.php.trim().is_empty() || self.php.starts_with('-') {
            return Err("Choose a PHP executable".into());
        }
        if self.php.chars().any(char::is_control) {
            return Err("The PHP executable must be a single-line value".into());
        }
        if !self.target.is_remote() && !Path::new(&self.php).is_absolute() {
            return Err("Choose an absolute PHP executable path".into());
        }
        for option in &self.options {
            if option.name.trim().is_empty()
                || option.name.contains('=')
                || option.name.chars().any(char::is_whitespace)
            {
                return Err(format!(
                    "Invalid configuration option name {:?}",
                    option.name
                ));
            }
        }
        self.target.validate()
    }

    /// Implicit target mappings followed by the explicit ones.
    pub fn mappings(&self, project_root: &Path) -> Vec<PathMapping> {
        let mut mappings = self.target.implicit_mappings(project_root);
        mappings.extend(self.path_mappings.iter().cloned());
        mappings
    }

    /// Local → target path (identity for a local interpreter).
    pub fn map_to_remote(&self, project_root: &Path, local: &Path) -> Option<String> {
        if !self.target.is_remote() {
            return Some(local.to_string_lossy().into_owned());
        }
        map_to_remote(&self.mappings(project_root), local)
    }

    /// Target → local path (identity for a local interpreter).
    pub fn map_to_local(&self, project_root: &Path, remote: &str) -> Option<PathBuf> {
        if !self.target.is_remote() {
            return Some(PathBuf::from(remote));
        }
        map_to_local(&self.mappings(project_root), remote)
    }

    /// `php -c … -d …` before the caller's arguments.
    pub fn php_prefix(&self, debug: bool) -> Vec<String> {
        let mut argv = vec![self.php.clone()];
        if let Some(file) = self.config_file.as_deref().filter(|f| !f.is_empty()) {
            argv.extend(["-c".into(), file.into()]);
        }
        if debug {
            if let Some(ext) = self.debugger_extension.as_deref().filter(|e| !e.is_empty()) {
                argv.extend(["-d".into(), format!("zend_extension={ext}")]);
            }
        }
        for option in &self.options {
            argv.extend(["-d".into(), format!("{}={}", option.name, option.value)]);
        }
        argv
    }

    /// The local process running `php <args>` on this interpreter. Arguments
    /// and the working directory under a mapped root are translated to the
    /// target's paths.
    pub fn command_line(
        &self,
        project_root: &Path,
        args: &[String],
        cwd: Option<&Path>,
    ) -> Result<CommandLine, String> {
        self.command_line_with(project_root, args, cwd, false)
    }

    /// [`Self::command_line`] for a debug session (loads the debugger extension).
    pub fn command_line_with(
        &self,
        project_root: &Path,
        args: &[String],
        cwd: Option<&Path>,
        debug: bool,
    ) -> Result<CommandLine, String> {
        self.validate()?;
        let remote = self.target.is_remote();
        let mappings = self.mappings(project_root);
        let mut php_argv = self.php_prefix(debug);
        php_argv.extend(args.iter().map(|arg| {
            if remote && Path::new(arg).is_absolute() {
                map_to_remote(&mappings, Path::new(arg)).unwrap_or_else(|| arg.clone())
            } else {
                arg.clone()
            }
        }));
        let remote_cwd = if remote {
            cwd.and_then(|dir| map_to_remote(&mappings, dir))
        } else {
            None
        };
        if matches!(self.target, PhpTarget::ContainerExec(_))
            && cwd.is_some()
            && remote_cwd.is_none()
        {
            return Err("Container execution working directory has no mapping".into());
        }
        remote_command_line(
            &self.target,
            RemoteLaunch {
                php_argv,
                remote_cwd,
                project_root,
                local_cwd: cwd,
            },
        )
    }
}

/// A list of interpreters in one storage location.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpInterpreterList {
    #[serde(default)]
    pub interpreters: Vec<PhpInterpreter>,
}

impl PhpInterpreterList {
    pub fn load(path: &Path, scope: InterpreterScope) -> Self {
        let mut list: Self = std::fs::read(path)
            .ok()
            .filter(|bytes| bytes.len() <= 4 << 20)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for interpreter in &mut list.interpreters {
            interpreter.scope = scope;
        }
        list
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, json + "\n")?;
        std::fs::rename(temp, path)
    }
}

/// Shared interpreters: `<config>/php/interpreters.json`.
pub fn shared_store_path() -> PathBuf {
    rustphp_settings::Settings::config_dir()
        .join("php")
        .join("interpreters.json")
}

/// Project interpreters: `<project>/.rustphp/php-interpreters.json`.
pub fn project_store_path(project_root: &Path) -> PathBuf {
    project_root.join(".rustphp").join("php-interpreters.json")
}

/// Shared and project interpreters together, as listed in Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpInterpreters {
    pub interpreters: Vec<PhpInterpreter>,
}

impl PhpInterpreters {
    /// Loads from explicit locations (tests, settings import).
    pub fn load_from(shared: &Path, project: Option<&Path>) -> Self {
        let mut interpreters =
            PhpInterpreterList::load(shared, InterpreterScope::Shared).interpreters;
        if let Some(project) = project {
            for interpreter in
                PhpInterpreterList::load(project, InterpreterScope::Project).interpreters
            {
                if !interpreters.iter().any(|i| i.name == interpreter.name) {
                    interpreters.push(interpreter);
                }
            }
        }
        Self { interpreters }
    }

    pub fn load(project_root: Option<&Path>) -> Self {
        let project = project_root.map(project_store_path);
        Self::load_from(&shared_store_path(), project.as_deref())
    }

    pub fn save_to(&self, shared: &Path, project: Option<&Path>) -> std::io::Result<()> {
        let pick = |scope| PhpInterpreterList {
            interpreters: self
                .interpreters
                .iter()
                .filter(|i| i.scope == scope)
                .cloned()
                .collect(),
        };
        pick(InterpreterScope::Shared).save(shared)?;
        if let Some(project) = project {
            let list = pick(InterpreterScope::Project);
            if list.interpreters.is_empty() && !project.exists() {
                return Ok(());
            }
            list.save(project)?;
        }
        Ok(())
    }

    pub fn save(&self, project_root: Option<&Path>) -> std::io::Result<()> {
        let project = project_root.map(project_store_path);
        self.save_to(&shared_store_path(), project.as_deref())
    }

    pub fn find(&self, name: &str) -> Option<&PhpInterpreter> {
        self.interpreters.iter().find(|i| i.name == name)
    }

    /// A name not used yet: `PHP 8.4`, `PHP 8.4 (2)`, …
    pub fn unique_name(&self, base: &str) -> String {
        if self.find(base).is_none() {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} ({n})"))
            .find(|name| self.find(name).is_none())
            .expect("unbounded")
    }

    /// Adds discovered local binaries that are not configured yet; returns
    /// how many were added. Names come from the binary (`php8.3`) until a probe
    /// supplies the version.
    pub fn add_discovered(&mut self, found: &[super::discovery::DiscoveredPhp]) -> usize {
        let mut added = 0;
        for php in found {
            let path = php.path.to_string_lossy();
            if self
                .interpreters
                .iter()
                .any(|i| !i.target.is_remote() && i.php == path)
            {
                continue;
            }
            let stem = php
                .path
                .file_name()
                .map(|s| s.to_string_lossy().trim_end_matches(".exe").to_string())
                .unwrap_or_else(|| "php".into());
            let name = self.unique_name(&format!("{stem} ({})", php.origin));
            self.interpreters
                .push(PhpInterpreter::local(name, &php.path));
            added += 1;
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::super::remote::*;
    use super::*;
    use crate::test_paths::{abs, abs_str};

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn line(i: &PhpInterpreter, a: &[&str], cwd: Option<&str>) -> CommandLine {
        i.command_line(&abs("/home/u/app"), &args(a), cwd.map(abs).as_deref())
            .unwrap()
    }

    #[test]
    fn local_interpreter_passes_config_and_options() {
        let mut php = PhpInterpreter::local("PHP 8.4", abs("/usr/bin/php8.4"));
        php.config_file = Some(abs_str("/etc/php/custom.ini"));
        php.options = vec![IniDirective::new("memory_limit", "-1")];
        php.debugger_extension = Some("xdebug.so".into());
        let run = line(
            &php,
            &[abs_str("/home/u/app/index.php").as_str()],
            Some("/home/u/app"),
        );
        assert_eq!(run.program, abs("/usr/bin/php8.4"));
        assert_eq!(
            run.args,
            args(&[
                "-c",
                abs_str("/etc/php/custom.ini").as_str(),
                "-d",
                "memory_limit=-1",
                abs_str("/home/u/app/index.php").as_str()
            ])
        );
        assert_eq!(run.cwd, Some(abs("/home/u/app")));
        let debug = php
            .command_line_with(&abs("/home/u/app"), &[], None, true)
            .unwrap();
        assert_eq!(debug.args[2..4], args(&["-d", "zend_extension=xdebug.so"]));
    }

    #[test]
    fn docker_run_mounts_the_project_and_maps_paths() {
        let target = PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            docker: None,
            network: Some("backend".into()),
            volumes: vec![format!("{}:/data:ro", abs_str("/data"))],
            run_options: "--add-host db:10.0.0.2 -e 'APP_ENV=test'".into(),
        });
        let php = PhpInterpreter::remote("Docker", target, "php");
        let run = line(
            &php,
            &[abs_str("/home/u/app/bin/run.php").as_str(), "-v"],
            Some("/home/u/app/bin"),
        );
        assert_eq!(run.program, PathBuf::from("docker"));
        assert_eq!(
            run.args,
            args(&[
                "run",
                "--rm",
                "-i",
                "--network",
                "backend",
                "-v",
                format!("{}:/opt/project", abs_str("/home/u/app")).as_str(),
                "-v",
                format!("{}:/data:ro", abs_str("/data")).as_str(),
                "-w",
                "/opt/project/bin",
                "--add-host",
                "db:10.0.0.2",
                "-e",
                "APP_ENV=test",
                "--entrypoint=",
                "php:8.3-cli",
                "php",
                "/opt/project/bin/run.php",
                "-v"
            ])
        );
        assert_eq!(
            php.map_to_local(&abs("/home/u/app"), "/opt/project/src/A.php"),
            Some(abs("/home/u/app/src/A.php"))
        );
    }

    #[test]
    fn docker_extra_bind_mounts_map_paths_and_explicit_roots_win() {
        let root = &abs("/home/u/app");
        let mut php = PhpInterpreter::remote(
            "Docker mounts",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                volumes: vec![
                    format!("{}:/srv/app:ro", abs_str("/home/u/app")),
                    format!("{}:/srv/shared", abs_str("/home/u/shared")),
                    "cache_data:/var/cache".into(),
                ],
                ..Default::default()
            }),
            "php",
        );
        assert_eq!(
            php.mappings(root).len(),
            3,
            "named volumes do not map host paths"
        );
        assert_eq!(
            php.map_to_remote(root, &root.join("src/Order.php")),
            Some("/srv/app/src/Order.php".into())
        );
        assert_eq!(
            php.map_to_local(root, "/srv/shared/Shared.php"),
            Some(abs("/home/u/shared/Shared.php"))
        );
        let run = php
            .command_line(
                root,
                &[root.join("src/Order.php").display().to_string()],
                Some(root),
            )
            .unwrap();
        assert!(run.args.windows(2).any(|pair| pair[0] == "-v"
            && pair[1] == format!("{}:/srv/app:ro", abs_str("/home/u/app")).as_str()));
        assert!(run
            .args
            .windows(2)
            .any(|pair| pair[0] == "-w" && pair[1] == "/srv/app"));
        php.path_mappings.push(PathMapping::new(root, "/explicit"));
        assert_eq!(
            php.map_to_remote(root, &root.join("src/Order.php")),
            Some("/explicit/src/Order.php".into())
        );
    }

    #[test]
    fn compose_exec_and_run_with_files_and_env_files() {
        let mut compose = ComposeTarget {
            service: "app".into(),
            compose_files: vec![
                abs("/home/u/app/docker-compose.yml").into(),
                abs("/home/u/app/docker-compose.dev.yml").into(),
            ],
            project_name: Some("shop".into()),
            mode: ComposeMode::Exec,
            env_files: vec![abs("/home/u/app/.env.docker").into()],
            docker: Some("/usr/bin/docker".into()),
        };
        let mut php = PhpInterpreter::remote("Compose", PhpTarget::Compose(compose.clone()), "php");
        php.path_mappings = vec![PathMapping::new(abs("/home/u/app"), "/var/www/html")];
        let exec = line(
            &php,
            &[abs_str("/home/u/app/artisan").as_str(), "list"],
            Some("/home/u/app"),
        );
        assert_eq!(exec.program, PathBuf::from("/usr/bin/docker"));
        assert_eq!(
            exec.args,
            args(&[
                "compose",
                "-f",
                abs_str("/home/u/app/docker-compose.yml").as_str(),
                "-f",
                abs_str("/home/u/app/docker-compose.dev.yml").as_str(),
                "-p",
                "shop",
                "--env-file",
                abs_str("/home/u/app/.env.docker").as_str(),
                "exec",
                "-T",
                "-w",
                "/var/www/html",
                "--",
                "app",
                "php",
                "/var/www/html/artisan",
                "list"
            ])
        );
        assert_eq!(exec.cwd, Some(abs("/home/u/app")));
        compose.mode = ComposeMode::Run;
        compose.compose_files.clear();
        compose.env_files.clear();
        compose.project_name = None;
        php.target = PhpTarget::Compose(compose);
        let run = line(&php, &["-v"], None);
        assert_eq!(
            run.args,
            args(&[
                "compose",
                "run",
                "--rm",
                "-T",
                "--no-deps",
                "--",
                "app",
                "php",
                "-v"
            ])
        );
    }

    #[test]
    fn compose_bind_mounts_use_the_first_file_base_and_explicit_mappings_win() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("infra")).unwrap();
        for name in ["src", "new_src", "shared", "tests"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(
            root.join("infra/compose.yml"),
            "services:\n  php:\n    volumes:\n      - ../src:/srv/app:ro\n      - pg_data:/var/lib/postgresql/data\n      - type: bind\n        source: ../shared\n        target: /srv/shared\n  worker:\n    volumes:\n      - ../src:/not-php\n",
        )
        .unwrap();
        std::fs::write(
            root.join("infra/override.yml"),
            "services:\n  php:\n    volumes:\n      - ../new_src:/srv/app\n      - type: bind\n        source: ../tests\n        target: /srv/tests\n      - type: volume\n        source: database\n        target: /srv/database\n",
        )
        .unwrap();
        let compose = ComposeTarget {
            service: "php".into(),
            compose_files: vec!["infra/compose.yml".into(), "infra/override.yml".into()],
            ..Default::default()
        };
        let mut php = PhpInterpreter::remote("Compose", PhpTarget::Compose(compose), "php");
        assert_eq!(
            php.mappings(root),
            vec![
                PathMapping::new(root.join("shared"), "/srv/shared"),
                PathMapping::new(root.join("new_src"), "/srv/app"),
                PathMapping::new(root.join("tests"), "/srv/tests"),
            ]
        );
        assert_eq!(
            php.map_to_remote(root, &root.join("new_src/index.php")),
            Some("/srv/app/index.php".into())
        );
        assert_eq!(
            php.map_to_local(root, "/srv/shared/Order.php"),
            Some(root.join("shared/Order.php"))
        );
        assert_eq!(php.map_to_local(root, "/srv/database/table"), None);
        php.path_mappings = vec![PathMapping::new(root.join("new_src"), "/explicit")];
        assert_eq!(
            php.map_to_remote(root, &root.join("new_src/index.php")),
            Some("/explicit/index.php".into())
        );
        let launch = php
            .command_line(
                root,
                &[root.join("new_src/index.php").display().to_string()],
                Some(&root.join("new_src")),
            )
            .unwrap();
        assert!(launch.args.contains(&"/explicit/index.php".to_string()));
        assert!(launch.args.contains(&"/explicit".to_string()));
    }

    #[test]
    fn compose_defaults_ignore_named_and_interpolated_volumes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(
            root.join("compose.yaml"),
            "services:\n  php:\n    volumes:\n      - .:/srv/app\n      - database:/data\n      - ${MOUNT}:/srv/unknown\n",
        )
        .unwrap();
        std::fs::write(
            root.join("compose.override.yml"),
            "services:\n  php:\n    volumes:\n      - ./tests:/srv/tests:ro\n",
        )
        .unwrap();
        let php = PhpInterpreter::remote(
            "Compose",
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                ..Default::default()
            }),
            "php",
        );
        assert_eq!(php.mappings(root).len(), 2);
        assert_eq!(
            php.map_to_remote(root, &root.join("config.php")),
            Some("/srv/app/config.php".into())
        );
        assert_eq!(
            php.map_to_remote(root, &root.join("tests/OrderTest.php")),
            Some("/srv/tests/OrderTest.php".into())
        );
        assert_eq!(php.map_to_local(root, "/srv/unknown/secret"), None);
        assert_eq!(php.map_to_local(root, "/data/table"), None);
    }

    #[test]
    fn wsl_maps_windows_drives() {
        let php = PhpInterpreter::remote(
            "WSL",
            PhpTarget::Wsl(WslTarget {
                distribution: "Ubuntu-24.04".into(),
                user: Some("dev".into()),
            }),
            "/usr/bin/php",
        );
        let root = Path::new(r"C:\work\app");
        let run = php.command_line(root, &[], Some(root)).unwrap();
        assert_eq!(run.program, PathBuf::from("wsl.exe"));
        assert_eq!(
            run.args,
            args(&[
                "--distribution",
                "Ubuntu-24.04",
                "--user",
                "dev",
                "--cd",
                "/mnt/c/work/app",
                "--exec",
                "/usr/bin/php"
            ])
        );
        let default =
            PhpInterpreter::remote("WSL default", PhpTarget::Wsl(WslTarget::default()), "php");
        let default_run = default
            .command_line(root, &["-v".into()], Some(root))
            .unwrap();
        assert_eq!(default_run.program, PathBuf::from("wsl.exe"));
        assert_eq!(
            default_run.args,
            args(&["--cd", "/mnt/c/work/app", "--exec", "php", "-v"])
        );
        assert_eq!(
            default.map_to_remote(root, &root.join("src/main.php")),
            Some("/mnt/c/work/app/src/main.php".into())
        );
    }

    #[test]
    fn ssh_quotes_one_remote_command_and_uses_the_password_safe_key() {
        let mut ssh = SshTarget {
            host: "build.example.com".into(),
            port: 2222,
            user: "deploy".into(),
            auth: SshAuth::KeyPair {
                key_file: "/home/u/.ssh/id_ed25519".into(),
            },
            jump_host: Some("bastion".into()),
            ..Default::default()
        };
        let mut php = PhpInterpreter::remote("SSH", PhpTarget::Ssh(ssh.clone()), "/usr/bin/php");
        php.path_mappings = vec![PathMapping::new(abs("/home/u/app"), "/srv/app")];
        let run = line(
            &php,
            &["-r", "echo 'hi';", abs_str("/home/u/app/x y.php").as_str()],
            Some("/home/u/app"),
        );
        assert_eq!(run.program, PathBuf::from("ssh"));
        assert_eq!(
            run.args,
            args(&[
                "-p",
                "2222",
                "-J",
                "bastion",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-i",
                "/home/u/.ssh/id_ed25519",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "StrictHostKeyChecking=yes",
                "-T",
                "--",
                "deploy@build.example.com",
                r#"cd '/srv/app' && exec '/usr/bin/php' '-r' 'echo '\''hi'\'';' '/srv/app/x y.php'"#
            ])
        );
        assert_eq!(run.password_key, None);
        ssh.auth = SshAuth::Password;
        php.target = PhpTarget::Ssh(ssh);
        let run = line(&php, &["-v"], None);
        assert!(run.args.contains(&"BatchMode=no".to_string()));
        assert_eq!(
            run.password_key.as_deref(),
            Some("deployment/sftp://deploy@build.example.com:2222")
        );
    }

    #[test]
    fn vagrant_runs_from_the_vagrantfile_directory() {
        let php = PhpInterpreter::remote(
            "Vagrant",
            PhpTarget::Vagrant(VagrantTarget {
                vagrantfile_dir: abs("/home/u/app").into(),
                machine: Some("web".into()),
                provider: Some("libvirt".into()),
            }),
            "php",
        );
        let run = line(
            &php,
            &[abs_str("/home/u/app/index.php").as_str()],
            Some("/home/u/app/public"),
        );
        assert_eq!(run.program, PathBuf::from("vagrant"));
        assert_eq!(
            run.args,
            args(&[
                "ssh",
                "web",
                "-c",
                "cd '/vagrant/public' && exec 'php' '/vagrant/index.php'",
                "--",
                "-T"
            ])
        );
        assert_eq!(run.cwd, Some(abs("/home/u/app")));
        assert_eq!(
            run.env,
            [(
                "VAGRANT_DEFAULT_PROVIDER".to_string(),
                "libvirt".to_string()
            )]
        );
    }

    #[test]
    fn invalid_definitions_are_rejected() {
        assert!(PhpInterpreter::local("", "/usr/bin/php")
            .validate()
            .is_err());
        assert!(PhpInterpreter::local("x", "php").validate().is_err());
        let docker = PhpInterpreter::remote("d", PhpTarget::Docker(DockerTarget::default()), "php");
        assert!(docker.validate().is_err());
        let mut bad = PhpInterpreter::local("x", "/usr/bin/php");
        bad.options = vec![IniDirective::new("a=b", "c")];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn shared_and_project_lists_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("config/php/interpreters.json");
        let project = dir.path().join("app/.rustphp/php-interpreters.json");
        let mut all = PhpInterpreters::default();
        all.interpreters
            .push(PhpInterpreter::local("PHP 8.4", "/usr/bin/php8.4"));
        let mut docker = PhpInterpreter::remote(
            "Docker",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        docker.scope = InterpreterScope::Project;
        docker.options = vec![IniDirective::new("display_errors", "1")];
        all.interpreters.push(docker);
        all.save_to(&shared, Some(&project)).unwrap();
        let loaded = PhpInterpreters::load_from(&shared, Some(&project));
        assert_eq!(loaded, all);
        assert_eq!(loaded.unique_name("PHP 8.4"), "PHP 8.4 (2)");
        let shared_only = PhpInterpreters::load_from(&shared, None);
        assert_eq!(shared_only.interpreters.len(), 1);
    }

    #[test]
    fn compose_bind_mount_and_php_probe_work_with_cached_image() {
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::write(
            root.join("compose.yml"),
            "services:\n  php:\n    image: php:8.3-cli\n    working_dir: /srv/app\n    cpuset: '0-9'\n    volumes:\n      - .:/srv/app\n",
        )
        .unwrap();
        std::fs::write(
            root.join("hello.php"),
            "<?php echo getcwd(), '|', __FILE__;",
        )
        .unwrap();
        let interpreter = PhpInterpreter::remote(
            "Compose PHP 8.3",
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                compose_files: vec!["compose.yml".into()],
                project_name: Some(format!("rustphp-smoke-{}", std::process::id())),
                mode: ComposeMode::Run,
                ..Default::default()
            }),
            "php",
        );
        assert_eq!(
            interpreter.map_to_remote(root, &root.join("hello.php")),
            Some("/srv/app/hello.php".into())
        );
        let info = super::super::probe::probe(&interpreter, root).unwrap();
        assert!(info.version.starts_with("8.3."), "{info:?}");
        let launch = interpreter
            .command_line(
                root,
                &[root.join("hello.php").display().to_string()],
                Some(root),
            )
            .unwrap();
        let output = launch.to_command().output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "/srv/app|/srv/app/hello.php"
        );
    }

    #[test]
    fn docker_extra_bind_mount_is_readable_in_cached_php_image() {
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        let root = project.path().join("app");
        let shared = project.path().join("shared");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&shared).unwrap();
        std::fs::write(shared.join("message.txt"), "bound Docker PHP").unwrap();
        let interpreter = PhpInterpreter::remote(
            "Docker extra mount",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                volumes: vec![format!("{}:/srv/shared:ro", shared.display())],
                run_options: "--cpuset-cpus=0-9".into(),
                ..Default::default()
            }),
            "php",
        );
        assert_eq!(
            interpreter.map_to_remote(&root, &shared.join("message.txt")),
            Some("/srv/shared/message.txt".into())
        );
        let launch = interpreter
            .command_line(
                &root,
                &[
                    "-r".into(),
                    "echo file_get_contents('/srv/shared/message.txt');".into(),
                ],
                Some(&root),
            )
            .unwrap();
        let output = launch.to_command().output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "bound Docker PHP");
    }

    #[test]
    fn discovered_binaries_are_added_once() {
        let mut all = PhpInterpreters::default();
        let found = [super::super::discovery::DiscoveredPhp {
            path: "/usr/bin/php8.3".into(),
            origin: "system".into(),
        }];
        assert_eq!(all.add_discovered(&found), 1);
        assert_eq!(all.add_discovered(&found), 0);
        assert_eq!(all.interpreters[0].name, "php8.3 (system)");
    }
}
