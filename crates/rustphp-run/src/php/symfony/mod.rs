//! Symfony support (roadmap §8): project detection and settings, the routes,
//! services, parameters and console commands of the application (from the
//! compiled container XML dump, `bin/console` JSON output and the sources),
//! and the completion/navigation contexts in PHP, YAML and Twig-related code.
pub mod container_json;
pub mod context;
pub mod extras;
pub mod fixes;
pub mod route_config;
pub mod runtime;
pub mod scan;
pub mod service_config;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Settings › PHP › Frameworks › Symfony (`.rustphp/symfony.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SymfonySettings {
    /// `None` follows detection; `Some(false)` turns support off.
    pub enabled: Option<bool>,
    /// The console script (blank: `bin/console`).
    pub console: String,
    /// The compiled container XML (blank: `var/cache/dev/*Container.xml`).
    pub container_xml: String,
    /// Templates directory (blank: `templates`).
    pub templates: String,
    /// Run `bin/console` for routes and commands (else sources only).
    pub use_console: bool,
    /// Source loader environment (default dev); never executes the Kernel.
    pub route_environment: String,
    /// Additional static entry files/directories/globs, relative or absolute.
    pub route_entrypoints: Vec<String>,
    /// Static DI config entry files/directories/globs, relative or absolute.
    pub service_entrypoints: Vec<String>,
    /// Explicit @BundleAlias DI import roots, relative or absolute.
    pub service_import_roots: BTreeMap<String, String>,
    /// Explicit @BundleAlias roots, relative to the project root or absolute.
    pub route_import_roots: BTreeMap<String, String>,
}

impl Default for SymfonySettings {
    fn default() -> Self {
        Self {
            enabled: None,
            console: String::new(),
            container_xml: String::new(),
            templates: String::new(),
            use_console: true,
            route_environment: "dev".into(),
            route_entrypoints: Vec::new(),
            service_entrypoints: Vec::new(),
            service_import_roots: BTreeMap::new(),
            route_import_roots: BTreeMap::new(),
        }
    }
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".rustphp").join("symfony.json")
}

impl SymfonySettings {
    pub fn load(root: &Path) -> Self {
        std::fs::read(settings_path(root))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = settings_path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json + "\n")
    }

    /// Source imports and runtime commands use the same environment default.
    pub fn effective_route_environment(&self) -> &str {
        if self.route_environment.is_empty() {
            "dev"
        } else {
            &self.route_environment
        }
    }

    pub fn console_path(&self, root: &Path) -> PathBuf {
        let path = self.console.trim();
        if path.is_empty() {
            root.join("bin/console")
        } else {
            root.join(path)
        }
    }

    pub fn templates_dir(&self, root: &Path) -> PathBuf {
        let path = self.templates.trim();
        root.join(if path.is_empty() { "templates" } else { path })
    }

    /// The compiled container: the configured file, else the newest
    /// `var/cache/dev/*Container.xml`.
    pub fn container_path(&self, root: &Path) -> Option<PathBuf> {
        if !self.container_xml.trim().is_empty() {
            return Some(root.join(self.container_xml.trim()));
        }
        let dir = root.join("var/cache/dev");
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.ends_with("Container.xml"))
            })
            .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
            .collect();
        found.sort();
        found.pop().map(|(_, path)| path)
    }
}

/// Is `root` a Symfony application (`symfony/framework-bundle` required, or a
/// kernel with `config/bundles.php` and `bin/console`)?
pub fn detect(root: &Path) -> bool {
    let composer = std::fs::read_to_string(root.join("composer.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&composer).unwrap_or_default();
    let requires = ["require", "require-dev"]
        .iter()
        .any(|section| manifest[*section].get("symfony/framework-bundle").is_some());
    requires || (root.join("config/bundles.php").is_file() && root.join("bin/console").is_file())
}

/// Is Symfony support on for this project (settings, else detection)?
pub fn enabled(root: &Path, settings: &SymfonySettings) -> bool {
    settings.enabled.unwrap_or_else(|| detect(root))
}

/// A source location (1-based line).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
}

/// A route.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub name: String,
    pub path: String,
    /// `GET|HEAD`, or `ANY`.
    pub methods: String,
    /// `App\Controller\BlogController::show`.
    pub controller: String,
    /// Where the route is declared (attribute or YAML), else the controller method.
    pub location: Option<Location>,
}

/// A container service (or alias).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    pub class: String,
    /// The aliased id for aliases.
    pub alias: String,
    pub public: bool,
    pub tags: Vec<String>,
    /// The definition in `config/services.*`, else the class file.
    pub location: Option<Location>,
}

/// A console command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub usage: String,
    /// The `#[AsCommand]` class, when it is in the project.
    pub location: Option<Location>,
}

/// What the IDE knows about a Symfony application.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SymfonyProject {
    pub routes: Vec<Route>,
    /// Dynamic/unavailable imports make absence unprovable in source mode.
    pub route_incomplete: bool,
    pub container: service_config::ContainerModel,
    /// Ephemeral runtime evidence: never deserialize it as a fresh capture.
    #[serde(skip)]
    pub runtime_container: Option<std::sync::Arc<container_json::Snapshot>>,
    pub services: Vec<Service>,
    pub parameters: BTreeMap<String, String>,
    pub commands: Vec<Command>,
    /// Template paths relative to the templates directory.
    pub templates: Vec<String>,
    /// Problems while loading (console failures, unreadable container).
    pub errors: Vec<String>,
    /// Translation keys (default domain first) → their text.
    pub translations: BTreeMap<String, String>,
    /// Where each translation key is defined.
    pub translation_files: Vec<(String, Location)>,
    /// Roles and voter attributes.
    pub roles: Vec<String>,
    /// Event names (`kernel.request`, event classes) and descriptions.
    pub events: Vec<(String, String)>,
    /// `.env` variables and their values.
    pub env: BTreeMap<String, String>,
}

impl SymfonyProject {
    pub fn route(&self, name: &str) -> Option<&Route> {
        self.routes.iter().find(|r| r.name == name)
    }
    pub fn service(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }
    pub fn command(&self, name: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.name == name)
    }
}

/// Runs `php bin/console <args>` (with `--no-interaction`) and returns its stdout.
pub fn console(
    php: &Path,
    root: &Path,
    settings: &SymfonySettings,
    args: &[&str],
) -> Result<String, String> {
    let mut config = runtime::configuration(root, settings, args)?;
    let mut spec = config
        .type_options
        .clone()
        .ok_or("Missing Symfony PHP configuration")?;
    spec.executable = php.to_path_buf();
    config = spec.materialize_at(&config, root)?;
    config.type_options = Some(spec);
    let bound =
        super::interpreter::bind_launch_owned(config, &super::interpreter::PathInterpreter, root)?;
    runtime::capture(bound, root, &rustphp_core::CancellationToken::new())
}

/// Routes from `bin/console debug:router --format=json`.
pub fn routes_from_router_json(json: &str) -> Vec<Route> {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut routes: Vec<Route> = value
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, route)| Route {
            name: name.clone(),
            path: route["path"].as_str().unwrap_or_default().to_string(),
            methods: route["method"].as_str().unwrap_or("ANY").to_string(),
            controller: route["defaults"]["_controller"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            location: None,
        })
        .collect();
    routes.sort_by(|a, b| a.name.cmp(&b.name));
    routes
}

/// Commands from `bin/console list --format=json` (hidden ones skipped).
pub fn commands_from_list_json(json: &str) -> Vec<Command> {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    value["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|command| !command["hidden"].as_bool().unwrap_or(false))
        .filter_map(|command| {
            let name = command["name"].as_str()?.to_string();
            (!name.starts_with('_')).then(|| Command {
                name,
                description: command["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                usage: command["usage"]
                    .as_array()
                    .and_then(|u| u.first())
                    .and_then(|u| u.as_str())
                    .unwrap_or_default()
                    .to_string(),
                location: None,
            })
        })
        .collect()
}

/// Loads the application model: the container dump, the console (when
/// enabled) and the sources, merged (sources add locations and anything the
/// console does not know yet).
pub fn load(root: &Path, settings: &SymfonySettings, php: &Path) -> SymfonyProject {
    load_with_overlays(root, settings, php, &[])
}
/// Editor source snapshots include unsaved PHP, XML and YAML configuration.
/// Callers must set use_console=false for automatic refreshes.
pub fn load_with_overlays(
    root: &Path,
    settings: &SymfonySettings,
    php: &Path,
    overlays: &[(PathBuf, String)],
) -> SymfonyProject {
    load_with_console(root, settings, overlays, |args| {
        console(php, root, settings, args)
    })
}

/// Caller-owned console execution seam. Automatic loads pass use_console=false;
/// explicit refreshes supply captured, bounded JSON from their selected runtime.
pub fn load_with_console(
    root: &Path,
    settings: &SymfonySettings,
    overlays: &[(PathBuf, String)],
    run_console: impl FnMut(&[&str]) -> Result<String, String>,
) -> SymfonyProject {
    load_with_console_and_container(root, settings, overlays, None, None, run_console)
}
pub fn load_with_console_and_container(
    root: &Path,
    settings: &SymfonySettings,
    overlays: &[(PathBuf, String)],
    previous: Option<std::sync::Arc<container_json::Snapshot>>,
    editors: Option<container_json::EditorInputs>,
    mut run_console: impl FnMut(&[&str]) -> Result<String, String>,
) -> SymfonyProject {
    let mut project = SymfonyProject::default();
    let mut sources = scan::scan_auxiliary_sources(root);
    let inventory = route_config::load(root, settings, overlays);
    sources.routes = inventory.routes;
    project.route_incomplete = inventory.incomplete;
    project.errors.extend(inventory.errors);
    // Services and parameters from the compiled container.
    if let Some(xml) = settings.container_path(root) {
        match std::fs::read_to_string(&xml) {
            Ok(text) => {
                let (services, parameters) = scan::container_xml(&text);
                project.services = services;
                project.parameters = parameters;
            }
            Err(error) => project.errors.push(format!("{}: {error}", xml.display())),
        }
    }
    let compiled_services = project.services.clone();
    let compiled_parameters = project.parameters.clone();
    project.container = service_config::load_with_compiled(
        root,
        settings,
        overlays,
        &project.services,
        &project.parameters,
    );
    sources.services = project.container.services();
    sources.parameters = project
        .container
        .parameters
        .iter()
        .filter_map(|(name, value)| {
            if let service_config::ConfigValue::Literal(value) = value {
                Some((name.clone(), value.clone()))
            } else {
                None
            }
        })
        .collect();
    if settings.use_console {
        let mut expected = project.container.input_stamps.clone();
        if let Some(editors) = &editors {
            for (path, stamp) in &editors.stamps {
                if expected.contains_key(path) {
                    expected.insert(path.clone(), *stamp);
                }
            }
        }
        let before = container_json::DiskInputs::capture(root, settings, &expected);
        let pending = before.pending(&expected) || editors.as_ref().is_some_and(|e| e.dirty);
        match run_console(&["debug:router", "--format=json"]).and_then(|json| {
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|error| format!("Invalid Symfony router JSON: {error}"))?;
            if !value.is_object() {
                return Err("Symfony router JSON must be an object".into());
            }
            Ok(json)
        }) {
            Ok(json) => {
                project.routes = routes_from_router_json(&json);
                project.route_incomplete = false;
            }
            Err(error) => project.errors.push(error),
        }
        match run_console(&["list", "--format=json"]).and_then(|json| {
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|error| format!("Invalid Symfony command JSON: {error}"))?;
            if !value
                .get("commands")
                .is_some_and(|commands| commands.is_array())
            {
                return Err("Symfony command JSON must contain a commands array".into());
            }
            Ok(json)
        }) {
            Ok(json) => project.commands = commands_from_list_json(&json),
            Err(error) => project.errors.push(error),
        }
        let previous_inputs_match = previous
            .as_ref()
            .is_some_and(|snapshot| snapshot.disk_inputs == before.stamps);
        let mut runtime = previous
            .as_ref()
            .map(|snapshot| snapshot.as_ref().clone())
            .unwrap_or_default();
        runtime.previous_inputs_match = previous_inputs_match;
        runtime.normal_valid = false;
        runtime.hidden_valid = false;
        runtime.parameters_valid = false;
        for (args, hidden) in [
            (container_json::SERVICES, Some(false)),
            (container_json::HIDDEN, Some(true)),
            (container_json::PARAMETERS, None),
        ] {
            let result = run_console(args).and_then(|json| match hidden {
                Some(hidden) => runtime.merge_services(&json, hidden),
                None => runtime.merge_parameters(&json),
            });
            if let Err(error) = result {
                project.errors.push(format!("{}: {error}", args.join(" ")));
            }
        }
        let after = container_json::DiskInputs::capture(root, settings, &expected);
        runtime.pending_overlays = pending;
        runtime.inputs_stable = before.complete && after.complete && before.stamps == after.stamps;
        if runtime.normal_valid && runtime.hidden_valid && runtime.parameters_valid {
            if runtime.inputs_stable {
                runtime.disk_inputs = after.stamps.clone();
            } else {
                runtime.disk_inputs.clear();
            }
        }
        if runtime.pending_overlays {
            project.errors.push("Symfony runtime container describes saved files; unsaved editor definitions take precedence and runtime typing is not authoritative".into());
        }
        if !runtime.inputs_stable {
            project.errors.push("Symfony source inputs changed during runtime refresh; container typing is not authoritative".into());
        }
        project.container = service_config::load_with_runtime(
            root,
            settings,
            overlays,
            &compiled_services,
            &compiled_parameters,
            Some(&runtime),
        );
        sources.services = project.container.services();
        sources.parameters = project
            .container
            .parameters
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    match runtime.raw_parameters.get(name).filter(|_| {
                        runtime.saved_file_precedence()
                            || !project.container.parameter_locations.contains_key(name)
                    }) {
                        Some(serde_json::Value::String(value)) => value.clone(),
                        Some(value) => value.to_string(),
                        None => container_json::parameter_text(value),
                    },
                )
            })
            .collect();
        project.runtime_container = Some(std::sync::Arc::new(runtime));
    }
    // Sources: route/command/service definitions and their locations.
    for route in sources.routes {
        match project.routes.iter_mut().find(|r| r.name == route.name) {
            Some(known) => known.location = route.location,
            None => project.routes.push(route),
        }
    }
    for route in &mut project.routes {
        if route.location.is_none() {
            route.location = scan::method_location(root, &sources.classes, &route.controller);
        }
    }
    for command in sources.commands {
        match project.commands.iter_mut().find(|c| c.name == command.name) {
            Some(known) => known.location = command.location,
            None => project.commands.push(command),
        }
    }
    for service in sources.services {
        match project.services.iter_mut().find(|s| s.id == service.id) {
            Some(known) => *known = service,
            None => project.services.push(service),
        }
    }
    for (key, value) in sources.parameters {
        project.parameters.insert(key, value);
    }
    for service in &mut project.services {
        if service.location.is_none() {
            if let Some(path) = sources.classes.get(&service.class) {
                service.location = Some(Location {
                    path: path.clone(),
                    line: 1,
                });
            }
        }
    }
    project.services.retain(|service| {
        !project.container.removed.contains(&service.id)
            && !project
                .container
                .definitions
                .get(&service.id)
                .is_some_and(|d| d.excluded)
    });
    project.container.merge_compiled(&project.services);
    project.errors.extend(project.container.errors.clone());
    project.templates = scan::templates(&settings.templates_dir(root));
    extras::load(root, &mut project);
    project.routes.sort_by(|a, b| a.name.cmp(&b.name));
    project.commands.sort_by(|a, b| a.name.cmp(&b.name));
    project.services.sort_by(|a, b| a.id.cmp(&b.id));
    project
}

#[cfg(test)]
mod skeleton_tests;
#[cfg(test)]
mod tests;
