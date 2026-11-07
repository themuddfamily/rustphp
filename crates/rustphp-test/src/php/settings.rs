//! Settings › PHP › Test Frameworks: project defaults and per-interpreter
//! profiles in `.rustphp/php-test-frameworks.json`.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{CoverageDriver, PhpTestOptions};

/// Where PHPUnit comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhpUnitSource {
    /// `vendor/bin/phpunit` of the Composer autoloader.
    #[default]
    Composer,
    /// A `phpunit.phar` path.
    Phar,
    /// A `phpunit` executable path (or one on the include path / PATH).
    Path,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpTestFrameworkDefaults {
    pub phpunit_source: PhpUnitSource,
    /// `phpunit.phar` or executable for [`PhpUnitSource::Phar`] / [`PhpUnitSource::Path`].
    pub phpunit_path: String,
    /// Default configuration file (blank: `phpunit.xml(.dist)` found by PHPUnit).
    pub default_configuration: String,
    /// Default bootstrap file.
    pub default_bootstrap: String,
    /// Pest executable (blank: `vendor/bin/pest`).
    pub pest_path: String,
    pub coverage_driver: CoverageDriver,
    /// ParaTest / `pest --parallel`.
    pub parallel: bool,
    /// Codeception executable and default `codeception.yml`.
    #[serde(skip_serializing_if = "RunnerDefaults::is_empty")]
    pub codeception: RunnerDefaults,
    /// Behat executable and default `behat.yml`.
    #[serde(skip_serializing_if = "RunnerDefaults::is_empty")]
    pub behat: RunnerDefaults,
    /// PHPSpec executable and default `phpspec.yml`.
    #[serde(skip_serializing_if = "RunnerDefaults::is_empty")]
    pub phpspec: RunnerDefaults,
    /// Infection executable and default `infection.json5`.
    #[serde(skip_serializing_if = "RunnerDefaults::is_empty")]
    pub infection: RunnerDefaults,
}

/// Executable and default configuration file of a report-based framework
/// (blank: `vendor/bin/<tool>` and the tool's own discovery).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunnerDefaults {
    pub executable: String,
    pub configuration: String,
}

impl RunnerDefaults {
    pub fn is_empty(&self) -> bool {
        self.executable.trim().is_empty() && self.configuration.trim().is_empty()
    }
}

/// Project defaults retain their legacy flat JSON representation. An absent
/// interpreter entry inherits; a present entry is a complete independent profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpTestFrameworks {
    #[serde(flatten)]
    pub defaults: PhpTestFrameworkDefaults,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub interpreters: BTreeMap<String, PhpTestFrameworkDefaults>,
}

impl std::ops::Deref for PhpTestFrameworks {
    type Target = PhpTestFrameworkDefaults;
    fn deref(&self) -> &Self::Target {
        &self.defaults
    }
}
impl std::ops::DerefMut for PhpTestFrameworks {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.defaults
    }
}

/// Resolve the configured interpreter before choosing its framework profile.
/// A missing explicit interpreter is an error, never a project-default fallback.
pub fn effective_interpreter(
    lookup: &dyn rustphp_run::php::PhpInterpreterLookup,
    explicit: &str,
) -> Result<Option<rustphp_project::php::PhpInterpreter>, String> {
    if explicit.trim().is_empty() {
        Ok(lookup.project_interpreter())
    } else {
        lookup
            .interpreter(explicit.trim())
            .map(Some)
            .ok_or_else(|| format!("PHP interpreter '{}' is not configured", explicit.trim()))
    }
}

/// [`resolve_options`] for any PHP framework: PHPUnit/Pest use their library
/// profile, the report-based frameworks their executable and configuration.
pub fn resolve_framework_options(
    root: &Path,
    framework: crate::Framework,
    options: &mut PhpTestOptions,
) -> Result<Option<rustphp_project::php::PhpInterpreter>, String> {
    use crate::Framework;
    if matches!(framework, Framework::PhpUnit | Framework::Pest) {
        return resolve_options(root, framework == Framework::Pest, options);
    }
    let registry = rustphp_run::php::PhpInterpreterRegistry::load(root);
    let selected = effective_interpreter(&registry, &options.interpreter)?;
    if !options.framework_defaults_applied {
        let settings = PhpTestFrameworks::load(root);
        let profile = settings.effective(selected.as_ref().map(|i| i.name.as_str()));
        if let Some(tool) = profile.runner_defaults(framework) {
            let path = |text: &str| (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
            if options.runner.is_none() {
                options.runner = path(&tool.executable);
            }
            if options.configuration.is_none() {
                options.configuration = path(&tool.configuration);
            }
        }
    }
    Ok(selected)
}

/// Resolve and snapshot defaults for every launch path, including gutter runs.
/// An applied snapshot with a blank interpreter means the PATH fallback was
/// selected; adding a project interpreter later must not retarget that rerun.
pub fn resolve_options(
    root: &Path,
    pest: bool,
    options: &mut PhpTestOptions,
) -> Result<Option<rustphp_project::php::PhpInterpreter>, String> {
    let registry = rustphp_run::php::PhpInterpreterRegistry::load(root);
    resolve_with(&registry, &PhpTestFrameworks::load(root), pest, options)
}

fn resolve_with(
    lookup: &dyn rustphp_run::php::PhpInterpreterLookup,
    settings: &PhpTestFrameworks,
    pest: bool,
    options: &mut PhpTestOptions,
) -> Result<Option<rustphp_project::php::PhpInterpreter>, String> {
    let selected = if options.framework_defaults_applied && options.interpreter.trim().is_empty() {
        None
    } else {
        effective_interpreter(lookup, &options.interpreter)?
    };
    settings
        .effective(
            selected
                .as_ref()
                .map(|interpreter| interpreter.name.as_str()),
        )
        .apply(pest, options);
    options.interpreter = selected
        .as_ref()
        .map(|interpreter| interpreter.name.clone())
        .unwrap_or_default();
    Ok(selected)
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".rustphp").join("php-test-frameworks.json")
}

impl PhpTestFrameworks {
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

    pub fn effective(&self, interpreter: Option<&str>) -> &PhpTestFrameworkDefaults {
        interpreter
            .and_then(|name| self.interpreters.get(name.trim()))
            .unwrap_or(&self.defaults)
    }

    pub fn inherit(&mut self, interpreter: &str) {
        self.interpreters.remove(interpreter);
    }
    pub fn customize(&mut self, interpreter: &str) {
        self.interpreters
            .entry(interpreter.into())
            .or_insert_with(|| self.defaults.clone());
    }
}

impl PhpTestFrameworkDefaults {
    /// The executable/configuration defaults of a report-based framework.
    pub fn runner_defaults(&self, framework: crate::Framework) -> Option<&RunnerDefaults> {
        use crate::Framework;
        match framework {
            Framework::Codeception => Some(&self.codeception),
            Framework::Behat => Some(&self.behat),
            Framework::PhpSpec => Some(&self.phpspec),
            Framework::Infection => Some(&self.infection),
            _ => None,
        }
    }

    /// The process options of a run configuration of `framework`: PHPUnit and
    /// Pest use [`Self::options`]; the other frameworks take their own
    /// executable and default configuration file (blank values keep them).
    pub fn framework_options(
        &self,
        framework: crate::Framework,
        configuration: &str,
        bootstrap: &str,
        groups: &str,
        suite: &str,
    ) -> PhpTestOptions {
        let Some(tool) = self.runner_defaults(framework) else {
            return self.options(
                framework == crate::Framework::Pest,
                configuration,
                bootstrap,
                groups,
                suite,
            );
        };
        let path = |text: &str| (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
        PhpTestOptions {
            runner: path(&tool.executable),
            configuration: path(configuration).or_else(|| path(&tool.configuration)),
            bootstrap: path(bootstrap),
            test_suite: suite.trim().to_string(),
            groups: groups
                .split(',')
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_string)
                .collect(),
            ..Default::default()
        }
    }

    /// Merge only unset values. Resolved options are snapshots for reruns;
    /// coverage, profiling, debug and explicit run configuration fields survive.
    pub fn apply(&self, pest: bool, options: &mut PhpTestOptions) {
        if options.framework_defaults_applied {
            if let Some(parallel) = options.parallel_override {
                options.parallel = parallel;
            }
            return;
        }
        let defaults = self.options(pest, "", "", "", "");
        if options.runner.is_none() {
            options.runner = defaults.runner;
        }
        if options.configuration.is_none() {
            options.configuration = defaults.configuration;
        }
        if options.bootstrap.is_none() {
            options.bootstrap = defaults.bootstrap;
        }
        options.parallel = options
            .parallel_override
            .unwrap_or(options.parallel || self.parallel);
        options.framework_defaults_applied = true;
    }

    /// The process options of a run: these defaults, overridden by the
    /// configuration's own values (blank values keep the defaults).
    pub fn options(
        &self,
        pest: bool,
        configuration: &str,
        bootstrap: &str,
        groups: &str,
        suite: &str,
    ) -> PhpTestOptions {
        let path = |text: &str| (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
        let runner = if pest {
            path(&self.pest_path)
        } else {
            match self.phpunit_source {
                PhpUnitSource::Composer => None,
                PhpUnitSource::Phar | PhpUnitSource::Path => path(&self.phpunit_path),
            }
        };
        PhpTestOptions {
            runner,
            configuration: path(configuration).or_else(|| path(&self.default_configuration)),
            bootstrap: path(bootstrap).or_else(|| path(&self.default_bootstrap)),
            test_suite: suite.trim().to_string(),
            groups: groups
                .split(',')
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_string)
                .collect(),
            parallel: self.parallel,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let settings = PhpTestFrameworks {
            defaults: PhpTestFrameworkDefaults {
                phpunit_source: PhpUnitSource::Phar,
                phpunit_path: "tools/phpunit.phar".into(),
                default_configuration: "phpunit.xml.dist".into(),
                coverage_driver: CoverageDriver::Pcov,
                ..Default::default()
            },
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        let loaded = PhpTestFrameworks::load(dir.path());
        assert_eq!(loaded, settings);
        let options = loaded.options(false, "", "boot.php", "slow, db", "Unit");
        assert_eq!(options.runner, Some(PathBuf::from("tools/phpunit.phar")));
        assert_eq!(
            options.configuration,
            Some(PathBuf::from("phpunit.xml.dist"))
        );
        assert_eq!(options.bootstrap, Some(PathBuf::from("boot.php")));
        assert_eq!(options.groups, ["slow", "db"]);
        assert_eq!(options.test_suite, "Unit");
        let pest = loaded.options(true, "custom.xml", "", "", "");
        assert_eq!(pest.runner, None);
        assert_eq!(pest.configuration, Some(PathBuf::from("custom.xml")));
    }
    fn profile(path: &str) -> PhpTestFrameworkDefaults {
        PhpTestFrameworkDefaults {
            phpunit_source: PhpUnitSource::Phar,
            phpunit_path: path.into(),
            pest_path: format!("{path}.pest"),
            ..Default::default()
        }
    }

    #[test]
    fn legacy_flat_json_and_independent_interpreter_profiles_roundtrip() {
        let mut settings: PhpTestFrameworks = serde_json::from_str(r#"{"phpunit_source":"phar","phpunit_path":"legacy.phar","default_configuration":"legacy.xml","parallel":true,"coverage_driver":"pcov"}"#).unwrap();
        assert_eq!(
            settings.effective(Some("missing")).phpunit_path,
            "legacy.phar"
        );
        assert!(settings.interpreters.is_empty());
        settings.customize("PHP A");
        settings.interpreters.get_mut("PHP A").unwrap().phpunit_path = "a.phar".into();
        settings
            .interpreters
            .insert("PHP B".into(), PhpTestFrameworkDefaults::default());
        settings.defaults.phpunit_path = "project.phar".into();
        assert_eq!(settings.effective(Some("PHP A")).phpunit_path, "a.phar");
        assert_eq!(
            settings.effective(Some("PHP B")).phpunit_source,
            PhpUnitSource::Composer
        );
        assert!(!settings.effective(Some("PHP B")).parallel);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["phpunit_path"], "project.phar");
        assert!(json.get("defaults").is_none());
        assert_eq!(json["interpreters"]["PHP B"]["parallel"], false);
        assert_eq!(
            serde_json::from_value::<PhpTestFrameworks>(json).unwrap(),
            settings
        );
        let dir = tempfile::tempdir().unwrap();
        settings.save(dir.path()).unwrap();
        assert_eq!(PhpTestFrameworks::load(dir.path()), settings);
        settings.inherit("PHP A");
        assert_eq!(
            settings.effective(Some("PHP A")).phpunit_path,
            "project.phar"
        );
        assert!(settings.interpreters.contains_key("PHP B"));
    }

    struct Lookup {
        project: Option<String>,
    }
    impl rustphp_run::php::PhpInterpreterLookup for Lookup {
        fn interpreter(&self, name: &str) -> Option<rustphp_project::php::PhpInterpreter> {
            ["PHP A", "PHP B"]
                .contains(&name)
                .then(|| rustphp_project::php::PhpInterpreter::local(name, "/fake/php"))
        }
        fn project_interpreter(&self) -> Option<rustphp_project::php::PhpInterpreter> {
            self.project
                .as_deref()
                .and_then(|name| self.interpreter(name))
        }
    }

    #[test]
    fn interpreter_resolution_precedes_defaults_and_pins_reruns_including_path() {
        let mut settings = PhpTestFrameworks {
            defaults: profile("project.phar"),
            ..Default::default()
        };
        settings
            .interpreters
            .insert("PHP A".into(), profile("a.phar"));
        settings
            .interpreters
            .insert("PHP B".into(), profile("b.phar"));
        let lookup = Lookup {
            project: Some("PHP A".into()),
        };
        let mut options = PhpTestOptions::default();
        assert_eq!(
            resolve_with(&lookup, &settings, false, &mut options)
                .unwrap()
                .unwrap()
                .name,
            "PHP A"
        );
        assert_eq!(options.runner, Some("a.phar".into()));
        assert_eq!(options.interpreter, "PHP A");
        let snapshot = options.clone();
        settings
            .interpreters
            .insert("PHP A".into(), profile("changed.phar"));
        let lookup = Lookup {
            project: Some("PHP B".into()),
        };
        resolve_with(&lookup, &settings, false, &mut options).unwrap();
        assert_eq!(options, snapshot);
        let mut explicit = PhpTestOptions {
            interpreter: "PHP B".into(),
            ..Default::default()
        };
        resolve_with(&lookup, &settings, true, &mut explicit).unwrap();
        assert_eq!(explicit.runner, Some("b.phar.pest".into()));
        let mut path = PhpTestOptions::default();
        resolve_with(&Lookup { project: None }, &settings, false, &mut path).unwrap();
        assert!(resolve_with(&lookup, &settings, false, &mut path)
            .unwrap()
            .is_none());
        assert!(path.interpreter.is_empty());
        let mut invalid = PhpTestOptions {
            interpreter: "missing".into(),
            ..Default::default()
        };
        assert!(resolve_with(&lookup, &settings, false, &mut invalid).is_err());
        assert!(!invalid.framework_defaults_applied);
    }

    #[test]
    fn explicit_options_serial_parallel_and_execution_modes_survive_defaults() {
        let defaults = PhpTestFrameworkDefaults {
            parallel: true,
            default_configuration: "default.xml".into(),
            default_bootstrap: "default.php".into(),
            ..profile("default.phar")
        };
        let mut options = PhpTestOptions {
            runner: Some("custom.phar".into()),
            configuration: Some("custom.xml".into()),
            bootstrap: Some("custom.php".into()),
            groups: vec!["unit".into()],
            exclude_groups: vec!["slow".into()],
            test_suite: "Custom".into(),
            directives: vec![("memory_limit".into(), "1G".into())],
            parallel_override: Some(false),
            coverage: Some(CoverageDriver::Phpdbg),
            coverage_file: Some("coverage.xml".into()),
            profile_dir: Some("profile".into()),
            debug: Some((9003, "KEY".into())),
            ..Default::default()
        };
        let mut expected = options.clone();
        expected.framework_defaults_applied = true;
        defaults.apply(false, &mut options);
        assert_eq!(options, expected);
        let json = serde_json::to_vec(&options).unwrap();
        let mut rerun: PhpTestOptions = serde_json::from_slice(&json).unwrap();
        PhpTestFrameworkDefaults::default().apply(false, &mut rerun);
        assert_eq!(rerun, expected);
        let mut inherited = PhpTestOptions::default();
        defaults.apply(false, &mut inherited);
        assert!(inherited.parallel);
        let mut explicit_parallel = PhpTestOptions {
            parallel: true,
            ..Default::default()
        };
        PhpTestFrameworkDefaults::default().apply(false, &mut explicit_parallel);
        assert!(explicit_parallel.parallel);
    }
}
