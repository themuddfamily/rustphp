//! Behat in the IDE (roadmap §3.4): step definitions of PHP Context classes
//! for Go to Step Definition and the undefined-step inspection, "Create step
//! definition" into a Context class, and running features/scenarios from the
//! `.feature` gutter with Behat.
use super::*;
use rustphp_project::configuration_types::{php_test_config, ConfigurationType};

impl IdeApp {
    /// Does the project use Behat (installed or configured)?
    pub(super) fn behat_project(&self) -> bool {
        let root = self.project_root();
        !root.as_os_str().is_empty()
            && rustphp_test::php::detect_php_frameworks(&root)
                .contains(&rustphp_test::Framework::Behat)
    }

    /// Behat step definitions of the project's PHP Context classes.
    pub(super) fn php_step_definitions(&self) -> Vec<rustphp_gherkin::StepDef> {
        let mut defs = Vec::new();
        for path in self
            .project_files()
            .into_iter()
            .filter(|p| {
                p.extension().is_some_and(|e| e == "php")
                    && !p.components().any(|c| c.as_os_str() == "vendor")
            })
            .take(5000)
        {
            let open = self
                .tabs
                .iter()
                .find(|t| t.state.path.as_deref() == Some(path.as_path()))
                .map(|t| t.state.doc.text());
            let Some(text) = open.or_else(|| std::fs::read_to_string(&path).ok()) else {
                continue;
            };
            if rustphp_gherkin::php_steps::looks_like_behat_context(&text) {
                defs.extend(rustphp_gherkin::php_steps::scan_php_step_definitions(
                    &text, &path,
                ));
            }
        }
        defs
    }

    /// "Create step definition" for Behat: a step method in the Context class
    /// of the existing definitions (else `features/bootstrap/FeatureContext.php`).
    pub(super) fn create_behat_step_definition(&mut self, step_line: &str) -> bool {
        if !self.behat_project() {
            return false;
        }
        let root = self.project_root();
        let feature =
            rustphp_gherkin::parse(&format!("Feature: f\n  Scenario: s\n    {step_line}\n"));
        let Some(step) = feature
            .scenarios
            .first()
            .and_then(|s| s.steps.first())
            .cloned()
        else {
            return true;
        };
        let target = self.behat_step_definition_target(&root);
        let stub = rustphp_gherkin::php_steps::php_step_definition_stub(step.kind, &step.text);
        let existing = std::fs::read_to_string(&target).unwrap_or_default();
        let text = match existing.rfind('}') {
            Some(close) if !existing.trim().is_empty() => {
                let head = existing[..close].trim_end();
                format!("{head}\n\n{stub}}}\n")
            }
            _ => format!(
                "<?php\n\nuse Behat\\Behat\\Context\\Context;\nuse Behat\\Step\\Given;\nuse Behat\\Step\\Then;\nuse Behat\\Step\\When;\n\nfinal class FeatureContext implements Context\n{{\n{stub}}}\n"
            ),
        };
        let result = git_workflows::file_change(&target, "Creating step definition", || {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, &text)
        });
        match result {
            Ok(()) => {
                self.step_defs_cache = None;
                if let Some(index) = self
                    .tabs
                    .iter()
                    .position(|t| t.state.path.as_deref() == Some(target.as_path()))
                {
                    self.reload_tab_from_disk(index);
                }
                let line = text
                    .lines()
                    .position(|l| l.contains(stub.lines().next().unwrap_or("").trim()))
                    .unwrap_or(0);
                self.goto_file_line(&target, line);
                self.set_status(format!("Step definition created in {}", target.display()));
            }
            Err(error) => self.set_status(format!("Cannot write {}: {error}", target.display())),
        }
        true
    }

    /// The Context class a new step definition goes into: the first context
    /// of the preferred `behat.yml` profile's first suite when its file is
    /// known, else `FeatureContext.php` among the existing definitions, else
    /// the first definition's class, else `features/bootstrap/FeatureContext.php`.
    pub(super) fn behat_step_definition_target(&self, root: &Path) -> PathBuf {
        let mut files: Vec<PathBuf> = Vec::new();
        for definition in self.php_step_definitions() {
            if !files.contains(&definition.path) {
                files.push(definition.path.clone());
            }
        }
        let class_file = |class: &str| -> Option<PathBuf> {
            let short = class.rsplit('\\').next().unwrap_or(class);
            let name = format!("{short}.php");
            files
                .iter()
                .find(|file| file.file_name().is_some_and(|f| f == name.as_str()))
                .cloned()
                .or_else(|| {
                    Some(root.join("features/bootstrap").join(&name)).filter(|p| p.is_file())
                })
        };
        let discovery = rustphp_test::php::behat::discover(root, "", &Default::default());
        if let Some(profile) = discovery.profiles.get(&discovery.preferred_profile) {
            let suites = &profile.configuration["suites"];
            let first_suite = suites.as_object().and_then(|suites| suites.values().next());
            let contexts = first_suite
                .and_then(|suite| suite["contexts"].as_array())
                .into_iter()
                .flatten();
            for context in contexts {
                let class = match context {
                    serde_json::Value::String(class) => Some(class.clone()),
                    serde_json::Value::Object(map) => map.keys().next().cloned(),
                    _ => None,
                };
                if let Some(file) = class.as_deref().and_then(class_file) {
                    return file;
                }
            }
        }
        files
            .iter()
            .find(|file| file.file_name().is_some_and(|f| f == "FeatureContext.php"))
            .or_else(|| files.first())
            .cloned()
            .unwrap_or_else(|| root.join("features/bootstrap/FeatureContext.php"))
    }

    /// The ▶ of a `.feature` line in a Behat project: the feature, a scenario
    /// or an outline example row. Returns false for non-Behat projects.
    pub(super) fn behat_gutter_run(
        &mut self,
        index: usize,
        line0: usize,
        mode: crate::run_context::RunMode,
    ) -> bool {
        if !self.behat_project() {
            return false;
        }
        let Some(path) = self.tabs[index].state.path.clone() else {
            return false;
        };
        let root = self.project_root();
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let text = self.tabs[index].state.doc.text();
        let feature = rustphp_gherkin::parse(&text);
        let line = line0 + 1;
        let mut target = rel.clone();
        for scenario in &feature.scenarios {
            if scenario.line == line {
                target = format!("{rel}::{}::{}", feature.name, scenario.name);
            }
            for (k, row) in scenario
                .examples
                .iter()
                .flat_map(|e| e.rows.iter())
                .enumerate()
            {
                if row.line == line {
                    target = format!("{rel}::{}::{} #{}", feature.name, scenario.name, k + 1);
                }
            }
        }
        let cfg = php_test_config(ConfigurationType::Behat, &root, &target);
        self.launch_context(cfg, mode);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real Behat project of `crates/rustphp-test/tests/php_frameworks.rs`
    /// (`RUSTPHP_PHP_TESTFX/behat`, Composer-installed); the test skips without it.
    fn fixture() -> Option<PathBuf> {
        let dir = std::env::var_os("RUSTPHP_PHP_TESTFX")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/root/.local/share/rustphp-tools/testfx"))
            .join("behat");
        dir.join("vendor/bin/behat").is_file().then_some(dir)
    }

    #[test]
    fn behat_create_step_definition_targets_the_suite_context() {
        let Some(root) = fixture() else { return };
        // A copy: the stub is written into the Context class.
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("behat");
        for rel in [
            "behat.yml",
            "composer.json",
            "features/calc.feature",
            "features/ci.feature",
            "features/bootstrap/FeatureContext.php",
            "features/bootstrap/CiContext.php",
        ] {
            std::fs::create_dir_all(copy.join(rel).parent().unwrap()).unwrap();
            std::fs::copy(root.join(rel), copy.join(rel)).unwrap();
        }
        std::fs::create_dir_all(copy.join("vendor/bin")).unwrap();
        std::fs::write(copy.join("vendor/bin/behat"), "").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&copy);
        assert!(app.behat_project());
        // `default` profile → suite `default` → contexts [FeatureContext]: not
        // CiContext.php although it sorts first.
        assert_eq!(
            app.behat_step_definition_target(&copy),
            copy.join("features/bootstrap/FeatureContext.php")
        );
        assert!(app.create_behat_step_definition("And I press the magic button"));
        let context =
            std::fs::read_to_string(copy.join("features/bootstrap/FeatureContext.php")).unwrap();
        assert!(
            context.contains("#[Given('I press the magic button')]"),
            "{context}"
        );
        assert!(
            context.contains("public function iPressTheMagicButton()"),
            "{context}"
        );
        let ci = std::fs::read_to_string(copy.join("features/bootstrap/CiContext.php")).unwrap();
        assert!(!ci.contains("magic"), "{ci}");
        // Without a configured suite context, FeatureContext.php is preferred.
        std::fs::write(
            copy.join("behat.yml"),
            "default:\n  suites:\n    default:\n      paths: [features]\n",
        )
        .unwrap();
        app.step_defs_cache = None;
        assert_eq!(
            app.behat_step_definition_target(&copy),
            copy.join("features/bootstrap/FeatureContext.php")
        );
    }

    #[test]
    fn behat_steps_navigate_and_feature_gutter_runs_behat() {
        let Some(root) = fixture() else { return };
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        assert!(app.behat_project());
        let defs = app.php_step_definitions();
        assert!(defs.iter().any(|d| d.function == "iAdd"), "{defs:?}");
        assert!(
            defs.iter().any(|d| d.function == "theResultShouldBe"),
            "{defs:?}"
        );
        let feature = root.join("features/calc.feature");
        app.open_file(&feature);
        let index = app.active.unwrap();
        // The undefined step (and only it) is reported.
        app.gherkin_diagnostics(index);
        let undefined: Vec<String> = app.tabs[index]
            .state
            .extra_diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(
            undefined,
            ["Undefined step reference: I press the magic button"]
        );
        // ▶ on "Scenario: A wrong sum" (line 11) runs that scenario in Behat.
        app.gutter_run(index, 10, crate::run_context::RunMode::Run);
        assert_eq!(app.bottom, Some(BottomTool::Tests));
        let start = std::time::Instant::now();
        while app.test_panel.is_running() && start.elapsed().as_secs() < 120 {
            app.test_panel.poll();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        app.test_panel.poll();
        assert_eq!(
            app.test_panel.last_run().map(|run| run.framework),
            Some(rustphp_test::Framework::Behat)
        );
        assert!(app
            .test_panel
            .commit_check_result()
            .unwrap()
            .is_err_and(|e| e.contains("1 failures")));
    }
}
