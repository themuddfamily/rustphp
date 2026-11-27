//! PHP actions on save and commit checks (roadmap §5): the quality-tool fixer
//! and Optimize Imports in the save transaction; before commit, Analyze with
//! the PHP quality tools, Optimize Imports and Run Tests (PHPUnit/Pest) on
//! the checked PHP files.
use super::*;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::quality::{self, Finding, FindingSeverity, QualityTool};
use rustphp_run::php::PhpInterpreterRegistry;

/// Suspension point in the isolated save candidate; no editor or disk writes
/// have happened when this request is returned to the save pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PhpSaveFormatRequest {
    root: PathBuf,
    path: PathBuf,
    source: String,
    tool: QualityTool,
    config: quality::ToolConfig,
}

impl std::fmt::Display for PhpSaveFormatRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PHP save formatter is pending")
    }
}
impl std::error::Error for PhpSaveFormatRequest {}

pub(super) struct PhpSaveFormatOutput {
    request: PhpSaveFormatRequest,
    formatted: String,
}

struct PhpSaveJob {
    request: PhpSaveFormatRequest,
    tab_id: egui::Id,
    document: rustphp_text::DocumentId,
    version: u64,
    session: u64,
    carets: Vec<crate::editor::Caret>,
    baseline: Option<rustphp_core::vfs::ContentRevision>,
    handle: TaskHandle<String>,
}

impl PhpSaveJob {
    fn current_index(&self, app: &IdeApp) -> Option<usize> {
        if app.file_session != self.session
            || app.project.as_ref().map(|project| &project.root) != Some(&self.request.root)
            || app
                .disk_revisions
                .get(&self.request.path)
                .copied()
                .flatten()
                != self.baseline
        {
            return None;
        }
        app.tabs.iter().position(|tab| {
            tab.view.id == self.tab_id
                && tab.state.path.as_ref() == Some(&self.request.path)
                && tab.state.doc.identity() == self.document
                && tab.state.doc.version() == self.version
                && tab.state.carets == self.carets
        })
    }
}

/// A quality-tool analysis of the files checked for commit.
pub(crate) struct CommitCheck {
    signature: u64,
    root: PathBuf,
    handle: TaskHandle<CommitFindings>,
}

/// Quality-tool findings, tool errors and native PHP inspection problems
/// (`path`, 1-based line, severity, message) of a commit check.
type CommitFindings = (
    Vec<Finding>,
    Vec<String>,
    Vec<(PathBuf, usize, rustphp_core::Severity, String)>,
);

/// Outcome of the last PHP commit check.
#[derive(Default)]
pub(crate) struct PhpCommit {
    pub(crate) job: Option<CommitCheck>,
    /// Signature of the checked files that passed (or whose findings were reviewed).
    pub(crate) passed: Option<u64>,
    save_jobs: Vec<PhpSaveJob>,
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
        output: Option<&PhpSaveFormatOutput>,
    ) -> anyhow::Result<String> {
        let mut candidate = source.to_string();
        if self.settings.save_actions.php_optimize_imports
            || self.settings.code_style.optimize_imports_on_save
        {
            candidate = self.php_optimized_imports_text(Some(path), &candidate);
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
            let request = PhpSaveFormatRequest {
                root,
                path: path.into(),
                source: candidate,
                tool,
                config: settings.tool(tool),
            };
            return match output {
                Some(output) if output.request == request => Ok(output.formatted.clone()),
                Some(_) => {
                    anyhow::bail!("PHP save candidate or formatter settings changed; save again")
                }
                None => Err(request.into()),
            };
        }
        if output.is_some() {
            anyhow::bail!("PHP save formatter changed; save again");
        }
        Ok(candidate)
    }

    pub(super) fn start_php_save_formatter(&mut self, index: usize, request: PhpSaveFormatRequest) {
        if let Some(job) = self
            .php_commit
            .save_jobs
            .iter()
            .find(|job| job.request == request && job.current_index(self) == Some(index))
        {
            if !job.handle.is_cancelled() {
                self.set_status("PHP save formatter is still running");
                return;
            }
        }
        self.php_commit.save_jobs.retain(|job| {
            if job.request.path == request.path {
                job.handle.cancel();
                false
            } else {
                true
            }
        });
        let worker = request.clone();
        let handle = TaskManager::global()
            .task("PHP formatter: save")
            .spawn(move |progress| {
                progress.check()?;
                let registry = PhpInterpreterRegistry::load(&worker.root);
                super::php_quality_ui::format_owned(
                    worker.tool,
                    &worker.config,
                    &worker.root,
                    &worker.path,
                    &worker.source,
                    &registry,
                    true,
                    progress,
                )
                .map_err(TaskError::Failed)
            });
        let tab = &self.tabs[index];
        self.php_commit.save_jobs.push(PhpSaveJob {
            baseline: self.disk_revisions.get(&request.path).copied().flatten(),
            request,
            tab_id: tab.view.id,
            document: tab.state.doc.identity(),
            version: tab.state.doc.version(),
            session: self.file_session,
            carets: tab.state.carets.clone(),
            handle,
        });
        self.set_status("Formatting PHP before save; the file has not been written yet");
    }

    pub(super) fn php_save_formatting_pending(&self) -> bool {
        !self.php_commit.save_jobs.is_empty()
    }

    pub(super) fn cancel_php_save_commit(&mut self) {
        for job in self.php_commit.save_jobs.drain(..) {
            job.handle.cancel();
        }
        if let Some(job) = self.php_commit.job.take() {
            job.handle.cancel();
        }
        self.php_commit.passed = None;
    }

    fn poll_php_save_formatters(&mut self) {
        // Take ownership while checking other app state, then retain only live
        // requests. Completed requests resume the normal checked save pipeline.
        let mut pending = Vec::new();
        for mut job in std::mem::take(&mut self.php_commit.save_jobs) {
            let Some(index) = job.current_index(self) else {
                job.handle.cancel();
                self.set_status("PHP save cancelled: editor or project changed; save again");
                continue;
            };
            match job.handle.try_result() {
                None => pending.push(job),
                Some(Ok(formatted)) => {
                    let output = PhpSaveFormatOutput {
                        request: job.request,
                        formatted,
                    };
                    self.save_tab_with_php_output(index, Some(&output));
                }
                Some(Err(TaskError::Cancelled)) => {}
                Some(Err(TaskError::Failed(error))) => {
                    self.set_status(format!("PHP save failed: {error}"))
                }
            }
        }
        self.php_commit.save_jobs.extend(pending);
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

    pub(super) fn php_commit_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.commit_preparation_signature().hash(&mut hasher);
        for file in self.checked_php_files() {
            file.hash(&mut hasher);
            // The tools analyse disk content, including for an open editor.
            std::fs::read(&file).ok().hash(&mut hasher);
        }
        let settings = quality::QualityToolsSettings::load(&self.project_root());
        serde_json::to_vec(&settings).ok().hash(&mut hasher);
        hasher.finish()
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
        if self.project_safe_mode() {
            self.cancel_php_save_commit();
            self.set_status("Trust the project before running PHP commit checks");
            return false;
        }
        if self.php_save_formatting_pending() {
            self.set_status("Wait for PHP saves before running commit checks");
            return false;
        }
        let signature = self.php_commit_signature();
        if self.php_commit.passed == Some(signature) {
            return true;
        }
        if self.php_commit.job.is_some() {
            self.set_status(
                "PHP quality tools are analysing the commit; submit again when they finish",
            );
            return false;
        }
        self.start_php_commit_quality(files, signature, false);
        false
    }

    /// Runs the enabled PHP quality tools on `files` for the commit dialog;
    /// `inspect` ("Analyze code") also runs the native PHP inspections.
    pub(super) fn start_php_commit_quality(
        &mut self,
        files: Vec<PathBuf>,
        signature: u64,
        inspect: bool,
    ) {
        if self.project_safe_mode() {
            self.report_git_status("Trust the project before running PHP quality tools".into());
            return;
        }
        if let Some(job) = self.php_commit.job.take() {
            job.handle.cancel();
        }
        self.php_commit.passed = None;
        let Some(root) = self.project.as_ref().map(|project| project.root.clone()) else {
            return;
        };
        let settings = quality::QualityToolsSettings::load(&root);
        let tools: Vec<_> = settings
            .enabled()
            .into_iter()
            .map(|tool| (tool, settings.tool(tool)))
            .collect();
        let native = if inspect {
            let Some(db) = self.php_index_db() else {
                self.report_git_status(
                    "The PHP index is still being built; run Analyze code again when it finishes"
                        .into(),
                );
                return;
            };
            Some((db, self.php_policy(), self.php_options()))
        } else {
            None
        };
        if tools.is_empty() && native.is_none() {
            self.php_commit.passed = Some(signature);
            self.report_git_status(
                "No PHP quality tools are enabled (Settings › PHP › Quality Tools)".into(),
            );
            return;
        }
        let owner = root.clone();
        let handle = TaskManager::global()
            .task("PHP quality tools: commit check")
            .spawn(move |progress| {
                let registry = PhpInterpreterRegistry::load(&root);
                let mut findings = Vec::new();
                let mut errors = Vec::new();
                let mut inspections = Vec::new();
                if let Some((db, policy, options)) = native {
                    progress.set_text("PHP inspections");
                    let mut options = (*options).clone();
                    options.cancellation = Some(progress.token().clone());
                    for file in &files {
                        progress.check()?;
                        let text = std::fs::read_to_string(file).unwrap_or_default();
                        for problem in super::php_inspections_ui::inspect_php(
                            &db,
                            file,
                            policy.as_ref(),
                            "",
                            &options,
                        ) {
                            let start =
                                usize::from(problem.diagnostic.range.start()).min(text.len());
                            let line = text.as_bytes()[..start]
                                .iter()
                                .filter(|b| **b == b'\n')
                                .count()
                                + 1;
                            inspections.push((
                                file.clone(),
                                line,
                                problem.diagnostic.severity,
                                problem.diagnostic.message.clone(),
                            ));
                        }
                    }
                }
                for (tool, config) in tools {
                    progress.check()?;
                    progress.set_text(tool.label());
                    match super::php_quality_ui::analyze_owned(
                        tool, &config, &root, &files, &registry, true, progress,
                    ) {
                        Ok(found) => {
                            findings.extend(found.into_iter().filter(|f| files.contains(&f.path)))
                        }
                        Err(error) => errors.push(error),
                    }
                }
                Ok((findings, errors, inspections))
            });
        self.php_commit.job = Some(CommitCheck {
            signature,
            root: owner,
            handle,
        });
        self.report_git_status("Analysing the checked PHP files with the quality tools".into());
    }

    /// Per frame: the result of the PHP commit check.
    pub(super) fn poll_php_commit(&mut self) {
        if self.project_safe_mode() {
            self.cancel_php_save_commit();
            return;
        }
        self.poll_php_save_formatters();
        if self.php_commit.job.as_ref().is_some_and(|job| {
            self.project.as_ref().map(|project| &project.root) != Some(&job.root)
                || self.php_commit_signature() != job.signature
                || self.php_save_formatting_pending()
        }) {
            if let Some(job) = self.php_commit.job.take() {
                job.handle.cancel();
            }
            self.php_commit.passed = None;
            self.report_git_status(
                "PHP commit check cancelled: source or project changed; submit again".into(),
            );
            return;
        }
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
        let (findings, errors, inspections) = match result {
            Ok(found) => found,
            Err(TaskError::Cancelled) => return,
            Err(TaskError::Failed(error)) => (Vec::new(), vec![error], Vec::new()),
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
            .count()
            + inspections
                .iter()
                .filter(|(_, _, severity, _)| *severity >= rustphp_core::Severity::Warning)
                .count();
        for (path, line, _, message) in inspections.iter().take(200) {
            results.push(format!(
                "PHP inspection {}:{line}: {message}",
                path.strip_prefix(&root).unwrap_or(path).display(),
            ));
        }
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
        let total = findings.len() + inspections.len();
        let source = if inspections.is_empty() {
            "PHP quality tools"
        } else {
            "PHP inspections and quality tools"
        };
        let blocking = (problems > 0 || !errors.is_empty())
            && self.git_panel.commit_workspace.require_clean_checks;
        if blocking {
            self.php_commit.passed = None;
            self.report_git_status(format!(
                "Commit check failed: the {source} found {total} problem(s); review Local Changes"
            ));
        } else {
            // Findings that do not block are shown once; the next submit commits.
            self.php_commit.passed = Some(signature);
            self.report_git_status(if total == 0 && errors.is_empty() {
                format!("{source} found no problems; submit when ready")
            } else {
                format!(
                    "{source} found {total} problem(s); review them, then submit again to commit"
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
                let optimized = self.php_optimized_imports_text(Some(&path), &text);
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
                let optimized = self.php_optimized_imports_text(Some(&path), &text);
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

    fn wait_for_saves(app: &mut IdeApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while app.php_save_formatting_pending() {
            assert!(
                std::time::Instant::now() < deadline,
                "save formatter did not finish"
            );
            app.poll_php_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    fn fake_project(script: &str) -> (tempfile::TempDir, IdeApp, usize, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        let tool = root.join("quality.sh");
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut settings = quality::QualityToolsSettings::default();
        settings.tool_mut(QualityTool::PhpCsFixer).path = tool.to_string_lossy().into();
        settings.tool_mut(QualityTool::Phpcs).path = tool.to_string_lossy().into();
        settings.save(&root).unwrap();
        let file = root.join("Sample.php");
        std::fs::write(&file, "<?php\nuse Foo\\Unused;\n$value=1;\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.settings.trust_project(&root);
        app.safe_mode = false;
        app.settings.save_actions.php_fixer = "php-cs-fixer".into();
        app.settings.save_actions.php_optimize_imports = true;
        app.open_file(&file);
        let index = app.active.unwrap();
        let end = app.tabs[index].state.doc.len();
        app.tabs[index].state.apply_text_edits(
            vec![(TextRange::new(end, end), "// user edit\n".into())],
            "User edit",
        );
        (dir, app, index, file)
    }

    #[cfg(unix)]
    fn wait_for_marker(path: &Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !path.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "quality process did not start"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn async_php_save_is_atomic_and_preserves_undo_and_commit_order() {
        let (dir, mut app, index, file) = fake_project(
            "#!/bin/sh\nprintf started > started\nwhile [ ! -f release ]; do sleep 0.02; done\nfor file do :; done\nprintf '// fixed\\n' >> \"$file\"\n",
        );
        let disk = std::fs::read_to_string(&file).unwrap();
        let edited = app.tabs[index].state.doc.text();
        let history = app.tabs[index].state.doc.undo_history().len();
        assert!(!app.save_tab_prepared(index));
        wait_for_marker(&dir.path().join("started"));
        assert!(
            !app.prepare_commit_workspace_submission(),
            "commit cannot pass pending save"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), disk);
        assert_eq!(app.tabs[index].state.doc.text(), edited);
        // Save All / repeated Save must retain the current job.
        assert!(!app.save_tab_prepared(index));
        assert_eq!(app.php_commit.save_jobs.len(), 1);
        std::fs::write(dir.path().join("release"), "").unwrap();
        wait_for_saves(&mut app);
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains("Unused"));
        assert!(saved.ends_with("// fixed\n"));
        assert_eq!(app.tabs[index].state.doc.text(), saved);
        assert!(!app.tabs[index].state.doc.is_modified());
        assert_eq!(app.tabs[index].state.doc.undo_history().len(), history + 1);
        assert!(app.tabs[index].state.undo());
        assert_eq!(app.tabs[index].state.doc.text(), edited);
    }

    #[cfg(unix)]
    #[test]
    fn trust_revocation_cancels_save_and_commit_owned_children() {
        let (dir, mut app, index, file) = fake_project(
            "#!/bin/sh\nprintf started > started\n(sleep 0.6; printf late > late) &\nwait\n",
        );
        let disk = std::fs::read_to_string(&file).unwrap();
        let edited = app.tabs[index].state.doc.text();
        let mut unrelated = std::process::Command::new("sh")
            .args(["-c", "sleep 0.8; printf ok > unrelated"])
            .current_dir(dir.path())
            .spawn()
            .unwrap();
        assert!(!app.save_tab_prepared(index));
        wait_for_marker(&dir.path().join("started"));
        app.settings.trusted_projects.clear();
        app.refresh_project_trust();
        assert!(!app.php_save_formatting_pending());
        assert!(unrelated.wait().unwrap().success());
        assert!(!dir.path().join("late").exists());
        assert!(dir.path().join("unrelated").exists());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), disk);
        assert_eq!(app.tabs[index].state.doc.text(), edited);
        assert!(!app.save_tab_prepared(index));
        assert!(!app.php_save_formatting_pending());

        // The commit analysis uses the same owned runner and revocation hook.
        std::fs::remove_file(dir.path().join("started")).unwrap();
        app.settings.trust_project(dir.path());
        app.safe_mode = false;
        let mut settings = quality::QualityToolsSettings::load(dir.path());
        settings.tool_mut(QualityTool::Phpcs).enabled = true;
        settings.save(dir.path()).unwrap();
        app.git_panel.checked = [file].into();
        let signature = app.php_commit_signature();
        app.start_php_commit_quality(app.checked_php_files(), signature, false);
        wait_for_marker(&dir.path().join("started"));
        app.settings.trusted_projects.clear();
        app.refresh_project_trust();
        assert!(app.php_commit.job.is_none());
        assert!(app.php_commit.passed.is_none());
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert!(!dir.path().join("late").exists());
    }

    #[cfg(unix)]
    #[test]
    fn async_php_save_rejects_editor_and_disk_changes() {
        let (dir, mut app, index, file) = fake_project(
            "#!/bin/sh\nprintf started > started\nwhile [ ! -f release ]; do sleep 0.02; done\nfor file do :; done\nprintf '// fixed\\n' >> \"$file\"\n",
        );
        let disk = std::fs::read_to_string(&file).unwrap();
        assert!(!app.save_tab_prepared(index));
        wait_for_marker(&dir.path().join("started"));
        app.tabs[index].state.apply_text_edits(
            vec![(TextRange::new(0.into(), 0.into()), "// newer\n".into())],
            "New edit",
        );
        let edited = app.tabs[index].state.doc.text();
        app.poll_php_commit();
        assert!(!app.php_save_formatting_pending());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), disk);
        assert_eq!(app.tabs[index].state.doc.text(), edited);
        // A fresh Save captures the new editor, but still refuses external disk changes.
        assert!(!app.save_tab_prepared(index));
        std::fs::write(&file, "<?php // external\n").unwrap();
        std::fs::write(dir.path().join("release"), "").unwrap();
        wait_for_saves(&mut app);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "<?php // external\n"
        );
        assert_eq!(app.tabs[index].state.doc.text(), edited);
        assert!(app.tabs[index].state.doc.is_modified());
    }

    #[cfg(unix)]
    #[test]
    fn commit_check_rejects_changed_disk_even_with_unchanged_open_editor() {
        let (dir, mut app, _index, file) = fake_project(
            "#!/bin/sh\nprintf started > started\nwhile [ ! -f release ]; do sleep 0.02; done\nprintf '{\"files\":{}}'\n",
        );
        let mut settings = quality::QualityToolsSettings::load(dir.path());
        settings.tool_mut(QualityTool::Phpcs).enabled = true;
        settings.save(dir.path()).unwrap();
        app.git_panel.checked = [file.clone()].into();
        app.git_panel.commit_workspace.php_quality_check = true;
        assert!(!app.php_commit_quality_ready());
        wait_for_marker(&dir.path().join("started"));
        std::fs::write(&file, "<?php // external\n").unwrap();
        app.poll_php_commit();
        assert!(app.php_commit.job.is_none());
        assert!(app.php_commit.passed.is_none());
        // A cached success must also be invalidated by a later disk edit.
        app.php_commit.passed = Some(app.php_commit_signature());
        std::fs::write(&file, "<?php // another external edit\n").unwrap();
        assert!(!app.php_commit_quality_ready());
        assert!(app.php_commit.job.is_some());
        app.cancel_php_save_commit();
    }

    fn project() -> Option<(tempfile::TempDir, PathBuf)> {
        let fixture = std::env::var_os("RUSTPHP_PHP_QUALITY_PROJECT")
            .or_else(|| std::env::var_os("RUSTPHP_PHP_QUALITY_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p5qt"));
        if !fixture.join("vendor/bin/php-cs-fixer").is_file() {
            return None;
        }
        let dir = tempfile::Builder::new()
            .prefix("qt-save-")
            .tempdir_in(&fixture)
            .unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        crate::symlink_dir_for_tests(fixture.join("vendor"), root.join("vendor")).unwrap();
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
        // The save writes the prepared candidate.
        app.open_file(&file);
        let index = app.active.unwrap();
        let end = app.tabs[index].state.doc.len();
        app.tabs[index]
            .state
            .apply_text_edits(vec![(TextRange::new(end, end), "\n".into())], "edit");
        assert!(!app.save_tab_prepared(index));
        wait_for_saves(&mut app);
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(
            saved.contains("class Sample\n{") && !saved.contains("use Foo\\Unused;"),
            "{saved}"
        );
    }

    #[test]
    fn code_style_optimize_imports_on_save_applies_to_php_with_the_style() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("Sample.php");
        std::fs::write(
            &file,
            "<?php\nnamespace App;\n\nuse B\\Two;\nuse function C\\f;\nuse A\\One;\nuse C\\Unused;\n\nnew One(); new Two(); f();\n",
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.settings.code_style.optimize_imports_on_save = true;
        app.settings
            .code_style
            .php
            .set("IMPORTS_SORT_ALGORITHM", "length");
        app.settings
            .code_style
            .php
            .set("IMPORTS_BLANK_LINE_BETWEEN_GROUPS", "false");
        app.open_file(&file);
        let i = app.active.unwrap();
        let end = app.tabs[i].state.doc.len();
        app.tabs[i]
            .state
            .apply_text_edits(vec![(TextRange::new(end, end), "\n".into())], "edit");
        assert!(app.save_tab_prepared(i));
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "<?php\nnamespace App;\n\nuse A\\One;\nuse B\\Two;\nuse function C\\f;\n\nnew One(); new Two(); f();\n\n"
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
    fn analyze_code_before_commit_runs_native_php_inspections() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = tempfile::tempdir().unwrap();
        let file = root.join("Broken.php");
        std::fs::write(&file, "<?php\nfunction broken( {\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.php_index.sync(Some(root), std::iter::empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.php_index.current().is_none() {
            app.php_index.maintain(cache.path());
            assert!(
                std::time::Instant::now() < deadline,
                "PHP index did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.git_panel.checked = [file.clone()].into();
        app.git_panel.commit_workspace.require_clean_checks = true;
        let signature = app.php_commit_signature();
        app.start_php_commit_quality(app.checked_php_files(), signature, true);
        let start = std::time::Instant::now();
        while app.php_commit.job.is_some() && start.elapsed().as_secs() < 60 {
            app.poll_php_commit();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let results = &app.git_panel.commit_workspace.results;
        assert!(
            results
                .iter()
                .any(|line| line.starts_with("PHP inspection Broken.php:2:")),
            "{results:?}"
        );
        assert_eq!(
            app.php_commit.passed, None,
            "a syntax error blocks the commit"
        );
        // "Analyze PHP files with quality tools" alone stays tool-only.
        app.git_panel.commit_workspace.results.clear();
        app.start_php_commit_quality(app.checked_php_files(), signature, false);
        assert!(app.php_commit.job.is_none());
        assert_eq!(app.php_commit.passed, Some(signature));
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
        std::fs::write(&file, "<?php\nnamespace App;\n\nuse B\\Two;\nuse A\\One;\nuse C\\Unused;\nuse const D\\K;\n\nnew One(); new Two(); echo K;\n").unwrap();
        assert_eq!(app.optimize_checked_php_imports(), 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "<?php\nnamespace App;\n\nuse A\\One;\nuse B\\Two;\n\nuse const D\\K;\n\nnew One(); new Two(); echo K;\n",
            "grouped by type per the code style"
        );
    }
}
