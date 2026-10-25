//! PHP actions on save and commit checks (roadmap §5): the quality-tool fixer
//! and Optimize Imports in the save transaction; before commit, Analyze with
//! the PHP quality tools, Optimize Imports and Run Tests (PHPUnit/Pest) on
//! the checked PHP files.
use super::*;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::quality::{self, Finding, FindingSeverity, QualityTool};
use rustphp_run::php::PhpInterpreterRegistry;

/// A quality-tool analysis of the files checked for commit.
pub(crate) struct CommitCheck {
    signature: u64,
    handle: TaskHandle<(Vec<Finding>, Vec<String>)>,
}

/// Outcome of the last PHP commit check.
#[derive(Default)]
pub(crate) struct PhpCommit {
    pub(crate) job: Option<CommitCheck>,
    /// Signature of the checked files that passed (or whose findings were reviewed).
    pub(crate) passed: Option<u64>,
}

/// Fixers offered as PHP actions on save: `(settings id, label)`.
pub(super) const SAVE_FIXERS: [(&str, &str); 4] = [
    ("", "None"),
    ("php-cs-fixer", "PHP CS Fixer"),
    ("phpcs", "PHP_CodeSniffer (phpcbf)"),
    ("pint", "Laravel Pint"),
];

impl IdeApp {
    /// PHP actions on save: Optimize Imports, then the selected fixer, on the
    /// candidate text (the save writes the result in one undoable step).
    pub(super) fn prepare_php_save_candidate(
        &self,
        path: &Path,
        source: &str,
    ) -> anyhow::Result<String> {
        let mut candidate = source.to_string();
        if self.settings.save_actions.php_optimize_imports {
            candidate = rustphp_run::php::imports::optimize_imports(&candidate);
        }
        if self.settings.code_style.rearrange_on_save {
            let style = self.php_style_for(Some(path));
            if let Ok(edits) = rustphp_format::php::arrange::php_rearrange_edits(&candidate, &style)
            {
                candidate = rustphp_format::php::apply(&candidate, &edits);
            }
        }
        let fixer = self.settings.save_actions.php_fixer.trim().to_string();
        if let Some(tool) = QualityTool::from_id(&fixer).filter(|tool| tool.fixes()) {
            if self.project_safe_mode() {
                anyhow::bail!("Trust the project before running {} on save", tool.label());
            }
            let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
                anyhow::bail!("Open a project to run {} on save", tool.label());
            };
            let settings = quality::QualityToolsSettings::load(&root);
            let registry = PhpInterpreterRegistry::load(&root);
            candidate = quality::format_text(
                tool,
                &settings.tool(tool),
                &root,
                path,
                &candidate,
                &registry,
                true,
            )
            .map_err(anyhow::Error::msg)?;
        }
        Ok(candidate)
    }

    /// Checked PHP files of the commit (absolute, existing).
    fn checked_php_files(&self) -> Vec<PathBuf> {
        let root = self.project_root();
        let mut files: Vec<PathBuf> = self
            .git_panel
            .checked
            .iter()
            .map(|path| {
                if path.is_absolute() {
                    path.clone()
                } else {
                    root.join(path)
                }
            })
            .filter(|path| rustphp_run::php::is_php_script(path) && path.is_file())
            .collect();
        files.sort();
        files.dedup();
        files
    }

    /// Before commit: the PHP quality tools must pass on the checked PHP
    /// files. `true` lets the commit proceed; `false` waits for (or reports)
    /// the analysis.
    pub(super) fn php_commit_quality_ready(&mut self) -> bool {
        if !self.git_panel.commit_workspace.php_quality_check {
            return true;
        }
        let files = self.checked_php_files();
        if files.is_empty() {
            return true;
        }
        let signature = self.commit_preparation_signature();
        if self.php_commit.passed == Some(signature) {
            return true;
        }
        if self.php_commit.job.is_some() {
            self.set_status(
                "PHP quality tools are analysing the commit; submit again when they finish",
            );
            return false;
        }
        self.start_php_commit_quality(files, signature);
        false
    }

    /// Runs the enabled PHP quality tools on `files` for the commit dialog.
    pub(super) fn start_php_commit_quality(&mut self, files: Vec<PathBuf>, signature: u64) {
        if self.project_safe_mode() {
            self.report_git_status("Trust the project before running PHP quality tools".into());
            return;
        }
        let Some((root, settings)) = self.php_quality_settings() else {
            return;
        };
        let tools: Vec<_> = settings
            .enabled()
            .into_iter()
            .map(|tool| (tool, settings.tool(tool)))
            .collect();
        if tools.is_empty() {
            self.php_commit.passed = Some(signature);
            self.report_git_status(
                "No PHP quality tools are enabled (Settings › PHP › Quality Tools)".into(),
            );
            return;
        }
        let handle = TaskManager::global()
            .task("PHP quality tools: commit check")
            .spawn(move |progress| {
                let registry = PhpInterpreterRegistry::load(&root);
                let mut findings = Vec::new();
                let mut errors = Vec::new();
                for (tool, config) in tools {
                    progress.check()?;
                    progress.set_text(tool.label());
                    match quality::analyze(tool, &config, &root, &files, &registry, true) {
                        Ok(found) => {
                            findings.extend(found.into_iter().filter(|f| files.contains(&f.path)))
                        }
                        Err(error) => errors.push(error),
                    }
                }
                Ok((findings, errors))
            });
        self.php_commit.job = Some(CommitCheck { signature, handle });
        self.report_git_status("Analysing the checked PHP files with the quality tools".into());
    }

    /// Per frame: the result of the PHP commit check.
    pub(super) fn poll_php_commit(&mut self) {
        let Some(result) = self
            .php_commit
            .job
            .as_mut()
            .and_then(|job| job.handle.try_result())
        else {
            return;
        };
        let signature = self
            .php_commit
            .job
            .take()
            .map(|job| job.signature)
            .unwrap_or_default();
        let (findings, errors) = match result {
            Ok(found) => found,
            Err(TaskError::Cancelled) => return,
            Err(TaskError::Failed(error)) => (Vec::new(), vec![error]),
        };
        let root = self.project_root();
        let results = &mut self.git_panel.commit_workspace.results;
        results.retain(|line| !line.starts_with("PHP "));
        for error in &errors {
            results.push(format!("PHP quality tool failed: {error}"));
        }
        let problems = findings
            .iter()
            .filter(|f| {
                matches!(
                    f.severity,
                    FindingSeverity::Error | FindingSeverity::Warning
                )
            })
            .count();
        for finding in findings.iter().take(200) {
            results.push(format!(
                "PHP {}:{}: {}",
                finding
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&finding.path)
                    .display(),
                finding.line,
                finding.message
            ));
        }
        let blocking = (problems > 0 || !errors.is_empty())
            && self.git_panel.commit_workspace.require_clean_checks;
        if blocking {
            self.php_commit.passed = None;
            self.report_git_status(format!(
                "Commit check failed: the PHP quality tools found {} problem(s); review Local Changes",
                findings.len()
            ));
        } else {
            // Findings that do not block are shown once; the next submit commits.
            self.php_commit.passed = Some(signature);
            self.report_git_status(if findings.is_empty() && errors.is_empty() {
                "PHP quality tools found no problems; submit when ready".to_string()
            } else {
                format!(
                    "PHP quality tools found {} problem(s); review them, then submit again to commit",
                    findings.len()
                )
            });
        }
    }

    /// Commit "Optimize imports" for the checked PHP files (open editors get
    /// an undoable edit, closed files are rewritten). Returns the count changed.
    pub(super) fn optimize_checked_php_imports(&mut self) -> usize {
        let mut changed = 0;
        for path in self.checked_php_files() {
            if let Some(index) = self
                .tabs
                .iter()
                .position(|tab| tab.state.path.as_deref() == Some(path.as_path()))
            {
                let text = self.tabs[index].state.doc.text();
                let optimized = rustphp_run::php::imports::optimize_imports(&text);
                if optimized != text {
                    self.tabs[index].state.apply_text_edits(
                        vec![(
                            TextRange::new(0.into(), (text.len() as u32).into()),
                            optimized,
                        )],
                        "Optimize Imports",
                    );
                    changed += 1;
                }
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                let optimized = rustphp_run::php::imports::optimize_imports(&text);
                if optimized != text && std::fs::write(&path, optimized).is_ok() {
                    changed += 1;
                }
            }
        }
        changed
    }

    /// Commit "Run tests" for PHP: PHPUnit / Pest on the checked test files
    /// (or the whole suite when none of them is a test). False when the
    /// commit has no PHP files or the project has no PHP test framework.
    pub(super) fn run_php_commit_tests(&mut self) -> bool {
        let root = self.project_root();
        let Some(framework) = rustphp_test::php::detect_php_framework(&root) else {
            return false;
        };
        let files = self.checked_php_files();
        if files.is_empty() {
            return false;
        }
        let targets: Vec<String> = files
            .iter()
            .filter(|path| rustphp_test::php::related::is_php_test(&root, path))
            .map(|path| {
                path.strip_prefix(&root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        let kind = if framework == rustphp_test::Framework::Pest {
            rustphp_project::configuration_types::ConfigurationType::Pest
        } else {
            rustphp_project::configuration_types::ConfigurationType::PhpUnit
        };
        let target = if targets.len() == 1 {
            targets[0].clone()
        } else {
            String::new()
        };
        let cfg = rustphp_project::configuration_types::php_test_config(kind, &root, &target);
        self.launch_php_tests(&cfg, crate::run_context::RunMode::Run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../../../rustphp-run/tests/fixtures/php_quality/Sample.php");

    fn project() -> Option<(tempfile::TempDir, PathBuf)> {
        let fixture = std::env::var_os("RUSTPHP_PHP_QUALITY_PROJECT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p5qt"));
        if !fixture.join("vendor/bin/php-cs-fixer").is_file() {
            return None;
        }
        let dir = tempfile::Builder::new()
            .prefix("qt-save-")
            .tempdir_in(&fixture)
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::os::unix::fs::symlink(fixture.join("vendor"), root.join("vendor")).unwrap();
        Some((dir, root))
    }

    #[test]
    fn php_actions_on_save_optimize_imports_and_run_the_fixer() {
        let Some((_dir, root)) = project() else {
            return;
        };
        let file = root.join("src/Sample.php");
        let source = SAMPLE.replace("namespace App;\n", "namespace App;\n\nuse Foo\\Unused;\n");
        std::fs::write(&file, &source).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.settings.save_actions.php_optimize_imports = true;
        app.settings.save_actions.php_fixer = "php-cs-fixer".into();
        let candidate = app.prepare_php_save_candidate(&file, &source).unwrap();
        assert!(!candidate.contains("use Foo\\Unused;"), "{candidate}");
        assert!(candidate.contains("class Sample\n{"), "{candidate}");
        // The save writes the prepared candidate.
        app.open_file(&file);
        let index = app.active.unwrap();
        let end = app.tabs[index].state.doc.len();
        app.tabs[index]
            .state
            .apply_text_edits(vec![(TextRange::new(end, end), "\n".into())], "edit");
        assert!(app.save_tab_prepared(index));
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(
            saved.contains("class Sample\n{") && !saved.contains("use Foo\\Unused;"),
            "{saved}"
        );
    }

    #[test]
    fn arrange_on_save_runs_without_a_fixer_or_import_optimization() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("Sample.php");
        std::fs::write(
            &file,
            "<?php\nclass Sample {\n    private function z() {}\n    public function a() {}\n}\n",
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.settings.code_style.rearrange_on_save = true;
        app.open_file(&file);
        let i = app.active.unwrap();
        let end = app.tabs[i].state.doc.len();
        app.tabs[i]
            .state
            .apply_text_edits(vec![(TextRange::new(end, end), "\n".into())], "edit");
        assert!(app.save_tab_prepared(i));
        let text = std::fs::read_to_string(file).unwrap();
        let a = text.find("function a(").unwrap();
        let z = text.find("function z(").unwrap();
        assert!(a < z, "{text}");
    }

    #[test]
    fn commit_runs_the_quality_tools_on_checked_php_files() {
        let Some((_dir, root)) = project() else {
            return;
        };
        let file = root.join("src/Sample.php");
        std::fs::write(&file, SAMPLE).unwrap();
        let mut settings = quality::QualityToolsSettings::default();
        let stan = settings.tool_mut(QualityTool::Phpstan);
        stan.enabled = true;
        stan.level = "8".into();
        settings.save(&root).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.git_panel.checked = [file.clone()].into();
        app.git_panel.commit_workspace.php_quality_check = true;
        app.git_panel.commit_workspace.require_clean_checks = true;
        assert!(
            !app.prepare_commit_workspace_submission(),
            "the check runs first"
        );
        let start = std::time::Instant::now();
        while app.php_commit.job.is_some() && start.elapsed().as_secs() < 120 {
            app.poll_php_commit();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let results = app.git_panel.commit_workspace.results.join("\n");
        assert!(
            results.contains("PHP src/Sample.php:7: PHPStan: Method App\\Sample::bad()"),
            "{results}"
        );
        assert!(
            !app.prepare_commit_workspace_submission(),
            "blocked by the findings"
        );
        let start = std::time::Instant::now();
        while app.php_commit.job.is_some() && start.elapsed().as_secs() < 120 {
            app.poll_php_commit();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert_eq!(app.php_commit.passed, None);
        // Fixed code passes and the commit proceeds.
        std::fs::write(&file, "<?php\nnamespace App;\n\nfinal class Sample\n{\n    public function ok(): int\n    {\n        return 1;\n    }\n}\n").unwrap();
        assert!(!app.prepare_commit_workspace_submission());
        let start = std::time::Instant::now();
        while app.php_commit.job.is_some() && start.elapsed().as_secs() < 120 {
            app.poll_php_commit();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(
            app.prepare_commit_workspace_submission(),
            "{:?}",
            app.git_panel.commit_workspace.results
        );
        // Commit Optimize Imports on a checked PHP file.
        std::fs::write(&file, "<?php\nnamespace App;\n\nuse B\\Two;\nuse A\\One;\nuse C\\Unused;\n\nnew One(); new Two();\n").unwrap();
        assert_eq!(app.optimize_checked_php_imports(), 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "<?php\nnamespace App;\n\nuse A\\One;\nuse B\\Two;\n\nnew One(); new Two();\n"
        );
    }
}
