//! PHP dev environments (roadmap "PHP dev environments"): Laravel Sail
//! (`vendor/bin/sail` + its Compose file), DDEV (`.ddev/config.yaml`),
//! Lando (`.lando.yml`) and Dev Containers (`.devcontainer/devcontainer.json`
//! with PHP). Sail becomes a Docker Compose interpreter, so Artisan,
//! Composer, tests and the debugger run inside its `laravel.test` service.

use std::path::{Path, PathBuf};

use super::model::{InterpreterScope, PhpInterpreter};
use super::remote::{ComposeMode, ComposeTarget, PathMapping, PhpTarget};

/// Configuration discovery never reads an unbounded project file.
pub(super) fn read_configuration(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(1024 * 1024 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 1024 * 1024).then_some(text)
}

/// Where Sail mounts the application.
pub const SAIL_APP_ROOT: &str = "/var/www/html";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevEnvironmentKind {
    Sail,
    Ddev,
    Lando,
    DevContainer,
}

impl DevEnvironmentKind {
    pub fn label(self) -> &'static str {
        match self {
            DevEnvironmentKind::Sail => "Laravel Sail",
            DevEnvironmentKind::Ddev => "DDEV",
            DevEnvironmentKind::Lando => "Lando",
            DevEnvironmentKind::DevContainer => "Dev Container",
        }
    }
}

/// A detected dev environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevEnvironment {
    pub kind: DevEnvironmentKind,
    /// The configuration file found.
    pub config: PathBuf,
    /// The Compose service running PHP (Sail: `laravel.test`).
    pub service: Option<String>,
    /// The PHP version, when the configuration names it.
    pub php_version: Option<String>,
}

const COMPOSE_FILES: &[&str] = &[
    "compose.yaml",
    "compose.yml",
    "docker-compose.yml",
    "docker-compose.yaml",
];

/// The services of a Compose file: `(name, body)` of each entry under
/// `services:` (indentation-based; enough for the files Sail publishes).
pub fn compose_services(yaml: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_services = false;
    let mut service_indent: Option<usize> = None;
    for line in yaml.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        if indent == 0 {
            in_services = trimmed.starts_with("services:");
            service_indent = None;
            continue;
        }
        if !in_services {
            continue;
        }
        let indent_of_service = *service_indent.get_or_insert(indent);
        if indent == indent_of_service && trimmed.trim_end().ends_with(':') {
            let name = trimmed
                .trim()
                .trim_end_matches(':')
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string();
            out.push((name, String::new()));
        } else if indent > indent_of_service {
            if let Some((_, body)) = out.last_mut() {
                body.push_str(trimmed.trim());
                body.push('\n');
            }
        }
    }
    out
}

/// Laravel Sail: `vendor/bin/sail` (or `laravel/sail` required) and a
/// Compose file with a service built from Sail's runtimes.
pub fn detect_sail(root: &Path) -> Option<DevEnvironment> {
    let installed = root.join("vendor/bin/sail").exists()
        || read_configuration(&root.join("composer.json"))
            .is_some_and(|t| t.contains("\"laravel/sail\""));
    if !installed {
        return None;
    }
    let config = COMPOSE_FILES
        .iter()
        .map(|f| root.join(f))
        .find(|p| p.is_file())?;
    let yaml = read_configuration(&config)?;
    let services = compose_services(&yaml);
    let (service, body) = services
        .iter()
        .find(|(name, _)| name == "laravel.test")
        .or_else(|| {
            services
                .iter()
                .find(|(_, body)| body.contains("vendor/laravel/sail"))
        })?;
    // `context: ./vendor/laravel/sail/runtimes/8.4` / `image: sail-8.4/app`.
    let php_version = body.lines().find_map(|l| {
        let at = l
            .find("runtimes/")
            .map(|i| i + "runtimes/".len())
            .or_else(|| l.find("sail-").map(|i| i + "sail-".len()))?;
        let version: String = l[at..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        (!version.is_empty()).then_some(version)
    });
    Some(DevEnvironment {
        kind: DevEnvironmentKind::Sail,
        config,
        service: Some(service.clone()),
        php_version,
    })
}

/// Every dev environment of the project (Sail first).
pub fn detect(root: &Path) -> Vec<DevEnvironment> {
    let mut out: Vec<DevEnvironment> = detect_sail(root).into_iter().collect();
    let ddev = root.join(".ddev/config.yaml");
    if let Some(text) = read_configuration(&ddev) {
        let php_version = text.lines().find_map(|l| {
            l.trim()
                .strip_prefix("php_version:")
                .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        });
        out.push(DevEnvironment {
            kind: DevEnvironmentKind::Ddev,
            config: ddev,
            service: Some("web".into()),
            php_version,
        });
    }
    let lando = root.join(".lando.yml");
    if let Some(text) = read_configuration(&lando) {
        let php_version = text.lines().find_map(|l| {
            l.trim()
                .strip_prefix("php:")
                .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
                .filter(|v| !v.is_empty())
        });
        out.push(DevEnvironment {
            kind: DevEnvironmentKind::Lando,
            config: lando,
            service: Some("appserver".into()),
            php_version,
        });
    }
    for candidate in [
        root.join(".devcontainer/devcontainer.json"),
        root.join(".devcontainer.json"),
    ] {
        let Some(text) = read_configuration(&candidate) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        // The PHP feature (`ghcr.io/devcontainers/features/php`) or a PHP image.
        if !(lower.contains("features/php") || lower.contains("php:") || lower.contains("/php")) {
            continue;
        }
        let php_version = text.find("features/php").and_then(|at| {
            let rest = &text[at..];
            let v = rest.find("\"version\"")?;
            let after = &rest[v + 9..];
            let start = after.find('"')? + 1;
            let end = after[start..].find('"')? + start;
            Some(after[start..end].to_string())
        });
        out.push(DevEnvironment {
            kind: DevEnvironmentKind::DevContainer,
            config: candidate,
            service: None,
            php_version,
        });
        break;
    }
    out
}

/// The Docker Compose interpreter running PHP in Sail's service, with the
/// project mapped to `/var/www/html` (project-scoped).
pub fn sail_interpreter(root: &Path, sail: &DevEnvironment) -> PhpInterpreter {
    let service = sail
        .service
        .clone()
        .unwrap_or_else(|| "laravel.test".into());
    let target = PhpTarget::Compose(ComposeTarget {
        service: service.clone(),
        compose_files: vec![sail.config.clone()],
        project_name: None,
        mode: ComposeMode::Exec,
        env_files: [root.join(".env")]
            .into_iter()
            .filter(|p| p.is_file())
            .collect(),
        docker: None,
    });
    let mut interpreter = PhpInterpreter::remote(
        match &sail.php_version {
            Some(v) => format!("Sail PHP {v} ({service})"),
            None => format!("Sail ({service})"),
        },
        target,
        "php",
    );
    interpreter.scope = InterpreterScope::Project;
    interpreter.path_mappings = vec![PathMapping::new(root, SAIL_APP_ROOT)];
    interpreter
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAIL_COMPOSE: &str = r#"services:
    laravel.test:
        build:
            context: './vendor/laravel/sail/runtimes/8.4'
            dockerfile: Dockerfile
        image: 'sail-8.4/app'
        ports:
            - '${APP_PORT:-80}:80'
    mysql:
        image: 'mysql/mysql-server:8.0'
networks:
    sail:
        driver: bridge
"#;

    #[test]
    fn detects_sail_and_builds_its_compose_interpreter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(detect(root).is_empty());
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::write(root.join("vendor/bin/sail"), "#!/usr/bin/env bash\n").unwrap();
        std::fs::write(root.join("docker-compose.yml"), SAIL_COMPOSE).unwrap();
        std::fs::write(root.join(".env"), "APP_PORT=8080\n").unwrap();
        let services: Vec<_> = compose_services(SAIL_COMPOSE)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(services, ["laravel.test", "mysql"]);
        let sail = detect_sail(root).unwrap();
        assert_eq!(sail.service.as_deref(), Some("laravel.test"));
        assert_eq!(sail.php_version.as_deref(), Some("8.4"));
        let interpreter = sail_interpreter(root, &sail);
        assert_eq!(interpreter.name, "Sail PHP 8.4 (laravel.test)");
        assert_eq!(interpreter.scope, InterpreterScope::Project);
        let PhpTarget::Compose(compose) = &interpreter.target else {
            panic!("a Compose interpreter")
        };
        assert_eq!(compose.service, "laravel.test");
        assert_eq!(compose.mode, ComposeMode::Exec);
        assert_eq!(compose.compose_files, [root.join("docker-compose.yml")]);
        assert_eq!(compose.env_files, [root.join(".env")]);
        assert_eq!(
            interpreter
                .map_to_remote(root, &root.join("artisan"))
                .as_deref(),
            Some("/var/www/html/artisan")
        );
        assert!(interpreter.target.validate().is_ok());
    }

    #[test]
    fn detects_ddev_lando_and_dev_containers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".ddev")).unwrap();
        std::fs::write(
            root.join(".ddev/config.yaml"),
            "name: shop\ntype: laravel\nphp_version: \"8.3\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".lando.yml"),
            "name: blog\nrecipe: laravel\nconfig:\n  php: '8.2'\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
        std::fs::write(
            root.join(".devcontainer/devcontainer.json"),
            r#"{"image": "mcr.microsoft.com/devcontainers/base", "features": {"ghcr.io/devcontainers/features/php:1": {"version": "8.4"}}}"#,
        )
        .unwrap();
        let found: Vec<_> = detect(root)
            .into_iter()
            .map(|e| format!("{} {}", e.kind.label(), e.php_version.unwrap_or_default()))
            .collect();
        assert_eq!(found, ["DDEV 8.3", "Lando 8.2", "Dev Container 8.4"]);
    }
}
