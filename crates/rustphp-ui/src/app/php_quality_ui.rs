//! PHP quality tools in the IDE (roadmap §7): on-the-fly external-annotator
//! inspections (on save and when the editor is idle) as editor annotations
//! and Problems, quick-fixes (suppression comments, "Fix the file"),
//! batch runs in Inspect Code, external formatters for Reformat Code, and
//! Settings › PHP › Quality Tools.
use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_analysis::inspections::QuickFix;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::quality::{
    self, Finding, FindingSeverity, QualityTool, QualityToolsSettings, ToolConfig,
};
use rustphp_run::php::PhpInterpreterRegistry;
#[cfg(test)]
use std::process::Command;
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

/// Shared runner owns both the process tree and SSH credential responder.
fn owned_quality_output(
    command: &quality::ToolCommand,
    timeout: Duration,
    progress: &rustphp_core::ProgressReporter,
) -> Result<quality::ToolOutput, String> {
    quality::run_tool_cancellable(command, timeout, progress.token())
}

pub(super) fn analyze_owned(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    files: &[PathBuf],
    registry: &PhpInterpreterRegistry,
    trusted: bool,
    progress: &rustphp_core::ProgressReporter,
) -> Result<Vec<Finding>, String> {
    let command = quality::tool_command(
        tool,
        config,
        root,
        quality::Purpose::Analyze(files),
        registry,
        trusted,
    )?;
    let output = owned_quality_output(
        &command,
        Duration::from_secs(config.timeout_secs.max(1)),
        progress,
    )?;
    let mut findings =
        quality::parse_output(tool, &output.stdout, root, config).map_err(|error| {
            let detail = output
                .stderr
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("");
            format!("{}: {error} {detail}", tool.label())
        })?;
    if !command.mapper.is_empty() {
        for finding in &mut findings {
            finding.path = command.mapper.map(&finding.path);
        }
    }
    Ok(findings)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn format_owned(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    path: &Path,
    text: &str,
    registry: &PhpInterpreterRegistry,
    trusted: bool,
    progress: &rustphp_core::ProgressReporter,
) -> Result<String, String> {
    if let Some(command) =
        quality::remote_format_command(tool, config, root, path, text, registry, trusted)?
    {
        let output = owned_quality_output(
            &command,
            Duration::from_secs(config.timeout_secs.max(1)),
            progress,
        )?;
        return quality::formatted_output(tool, output);
    }
    let dir = tempfile::Builder::new()
        .prefix("php-quality-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    let copy = dir.path().join(path.file_name().unwrap_or_default());
    std::fs::write(&copy, text).map_err(|error| error.to_string())?;
    let command = quality::tool_command(
        tool,
        config,
        root,
        quality::Purpose::Fix(&copy),
        registry,
        trusted,
    )?;
    let output = owned_quality_output(
        &command,
        Duration::from_secs(config.timeout_secs.max(1)),
        progress,
    )?;
    if !quality::fixer_succeeded(tool, output.code) {
        return Err(format!(
            "{} failed ({:?}): {}",
            tool.label(),
            output.code,
            output.stderr.trim()
        ));
    }
    std::fs::read_to_string(copy).map_err(|error| error.to_string())
}

/// How long a clean PHP editor must be idle before the tools run.
const IDLE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Findings of one analysis of a file, with the fixers' results.
// Keep external PHP quality results distinct from the Python semantic
// `Analysis` imported by the parent app when that feature is enabled.
struct QualityAnalysis {
    findings: Vec<Finding>,
    /// "Fix the file" results: `(tool, fixed text)`.
    fixed: Vec<(QualityTool, String)>,
    errors: Vec<String>,
}

struct FormatterJob {
    root: PathBuf,
    document: rustphp_text::DocumentId,
    version: u64,
    path: PathBuf,
    text: String,
    tool: QualityTool,
    handle: TaskHandle<String>,
}

struct Job {
    document: rustphp_text::DocumentId,
    version: u64,
    path: PathBuf,
    handle: TaskHandle<QualityAnalysis>,
}

/// State of the PHP quality tools on the app.
#[derive(Default)]
pub(crate) struct PhpQuality {
    /// Settings per project root (re-read when they change on disk).
    settings: Option<(PathBuf, QualityToolsSettings)>,
    jobs: Vec<Job>,
    formatter: Option<FormatterJob>,
    /// `(document, version)` analysed or being analysed.
    analysed: std::collections::HashSet<(rustphp_text::DocumentId, u64)>,
    /// When the active document's version was first seen (idle detection).
    seen: Option<(rustphp_text::DocumentId, u64, std::time::Instant)>,
    pub(crate) last_errors: Vec<String>,
    /// "Generate / update baseline" running off the UI thread.
    baseline: Option<(QualityTool, TaskHandle<PathBuf>)>,
}

fn code_is_quality(code: &str) -> bool {
    QualityTool::ALL
        .iter()
        .any(|tool| code.starts_with(&format!("{}:", tool.id())) || code == tool.id())
}

fn severity(severity: FindingSeverity) -> rustphp_core::Severity {
    match severity {
        FindingSeverity::Error => rustphp_core::Severity::Error,
        FindingSeverity::Warning => rustphp_core::Severity::Warning,
        FindingSeverity::WeakWarning => rustphp_core::Severity::WeakWarning,
        FindingSeverity::Info => rustphp_core::Severity::Info,
    }
}

/// The text range of a finding: its columns on the line, else the line's text.
pub(super) fn finding_range(text: &str, finding: &Finding) -> TextRange {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_span = |line: usize| {
        let index = line.saturating_sub(1).min(starts.len().saturating_sub(1));
        let start = starts[index];
        let end = starts
            .get(index + 1)
            .map(|next| next - 1)
            .unwrap_or(text.len());
        (start, end)
    };
    let (line_start, line_end) = line_span(finding.line);
    let column = |line_start: usize, line_end: usize, column: usize| {
        let mut offset = line_start;
        for (count, (index, _)) in text[line_start..line_end].char_indices().enumerate() {
            if count + 1 == column {
                return line_start + index;
            }
            offset = line_start + index;
        }
        offset.max(line_end.min(line_start + column.saturating_sub(1)))
    };
    let (mut start, mut end) = match (finding.column, finding.end_column) {
        (Some(column_from), Some(column_to))
            if finding.end_line.unwrap_or(finding.line) == finding.line =>
        {
            (
                column(line_start, line_end, column_from),
                column(line_start, line_end, column_to),
            )
        }
        (Some(column_from), None) => {
            // From the column to the end of its word.
            let from = column(line_start, line_end, column_from);
            let word = text[from..line_end]
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                .map(|n| from + n)
                .unwrap_or(line_end);
            (from, if word > from { word } else { line_end })
        }
        _ => {
            // The line without its indentation (through `end_line` when given).
            let indent = text[line_start..line_end]
                .find(|c: char| !c.is_whitespace())
                .map(|n| line_start + n)
                .unwrap_or(line_start);
            let end = finding
                .end_line
                .filter(|end| *end > finding.line)
                .map(|end| line_span(end).1)
                .unwrap_or(line_end);
            (indent, end)
        }
    };
    end = end.max(start).min(text.len());
    start = start.min(end);
    if start == end && end < line_end {
        end = line_end;
    }
    TextRange::new((start as u32).into(), (end as u32).into())
}

impl IdeApp {
    /// Cancel queued jobs and terminate their running, owned quality-tool
    /// process trees promptly when project trust is revoked.
    /// Files changed outside the editor's typing (Rector applied): re-analyse.
    pub(super) fn php_quality_changed(&mut self) {
        self.php_quality.analysed.clear();
    }

    pub(super) fn cancel_php_quality(&mut self) {
        self.cancel_php_save_commit();
        if let Some(job) = self.php_quality.formatter.take() {
            job.handle.cancel();
        }
        for job in self.php_quality.jobs.drain(..) {
            job.handle.cancel();
        }
        if let Some((_, job)) = self.php_quality.baseline.take() {
            job.cancel();
        }
        self.php_quality.analysed.clear();
        self.php_quality.seen = None;
        self.php_quality.last_errors.clear();
    }

    /// The project's quality-tool settings (cached per root, re-read after a save).
    pub(super) fn php_quality_settings(&mut self) -> Option<(PathBuf, QualityToolsSettings)> {
        let root = self.project.as_ref().map(|p| p.root.clone())?;
        if self
            .php_quality
            .settings
            .as_ref()
            .is_none_or(|(owner, _)| owner != &root)
        {
            self.php_quality.settings = Some((root.clone(), QualityToolsSettings::load(&root)));
        }
        self.php_quality.settings.clone()
    }

    /// A PHP file was saved: run the on-the-fly tools on it.
    pub(super) fn php_quality_saved(&mut self, path: &Path) {
        if quality::settings_path(&self.project_root()) == path {
            self.php_quality.settings = None;
            return;
        }
        if !rustphp_run::php::is_php_script(path) {
            return;
        }
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.state.path.as_deref() == Some(path))
        {
            self.start_php_quality(index);
        }
    }

    /// Starts the enabled on-the-fly tools on the (saved) file of tab `index`.
    pub(super) fn start_php_quality(&mut self, index: usize) -> bool {
        if self.project_safe_mode() {
            return false;
        }
        let Some((root, settings)) = self.php_quality_settings() else {
            return false;
        };
        let tools: Vec<(QualityTool, ToolConfig)> = settings
            .enabled()
            .into_iter()
            .map(|tool| (tool, settings.tool(tool)))
            .filter(|(_, config)| config.on_the_fly)
            .collect();
        let tab = &self.tabs[index];
        let Some(path) = tab.state.path.clone().filter(|p| p.is_file()) else {
            return false;
        };
        if tools.is_empty() || tab.state.doc.is_modified() {
            return false;
        }
        let key = (tab.state.doc.identity(), tab.state.doc.version());
        self.php_quality.analysed.insert(key);
        self.php_quality.jobs.retain(|job| {
            if job.path == path {
                job.handle.cancel();
                false
            } else {
                true
            }
        });
        let text = tab.state.doc.text();
        let file = path.clone();
        let trusted = !self.project_safe_mode();
        let handle = TaskManager::global()
            .task(format!(
                "PHP quality tools: {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ))
            .spawn(move |progress| {
                let registry = PhpInterpreterRegistry::load(&root);
                let mut analysis = QualityAnalysis {
                    findings: Vec::new(),
                    fixed: Vec::new(),
                    errors: Vec::new(),
                };
                for (tool, config) in tools {
                    progress.check()?;
                    progress.set_text(tool.label());
                    match analyze_owned(
                        tool,
                        &config,
                        &root,
                        std::slice::from_ref(&file),
                        &registry,
                        trusted,
                        progress,
                    ) {
                        Ok(findings) => {
                            let findings: Vec<Finding> =
                                findings.into_iter().filter(|f| f.path == file).collect();
                            if tool.fixes() && !findings.is_empty() {
                                if let Ok(fixed) = format_owned(
                                    tool, &config, &root, &file, &text, &registry, trusted,
                                    progress,
                                ) {
                                    if fixed != text {
                                        analysis.fixed.push((tool, fixed));
                                    }
                                }
                            }
                            analysis.findings.extend(findings);
                        }
                        Err(error) => analysis.errors.push(error),
                    }
                }
                Ok(analysis)
            });
        self.php_quality.jobs.push(Job {
            document: key.0,
            version: key.1,
            path,
            handle,
        });
        true
    }

    pub(super) fn php_formatter_pending(&self) -> bool {
        self.php_quality.formatter.is_some() || self.php_save_formatting_pending()
    }

    /// Per frame: idle runs for the active clean PHP editor, and finished analyses.
    pub(super) fn poll_php_quality(&mut self) {
        if self.project_safe_mode() {
            self.cancel_php_quality();
            return;
        }
        self.poll_php_formatter();
        self.poll_php_baseline();
        if let Some(index) = self.active.filter(|&i| i < self.tabs.len()) {
            let state = &self.tabs[index].state;
            if state.language == Language::Php && !state.doc.is_modified() {
                let key = (state.doc.identity(), state.doc.version());
                let now = std::time::Instant::now();
                match self.php_quality.seen {
                    Some((document, version, since))
                        if (document, version) == key
                            && now.duration_since(since) >= IDLE
                            && !self.php_quality.analysed.contains(&key) =>
                    {
                        if !self.start_php_quality(index) {
                            self.php_quality.analysed.insert(key);
                        }
                    }
                    Some((document, version, _)) if (document, version) == key => {}
                    _ => self.php_quality.seen = Some((key.0, key.1, now)),
                }
            }
        }
        let mut finished = Vec::new();
        self.php_quality
            .jobs
            .retain_mut(|job| match job.handle.try_result() {
                Some(result) => {
                    finished.push((job.document, job.version, job.path.clone(), result));
                    false
                }
                None => true,
            });
        for (document, version, path, result) in finished {
            match result {
                Ok(analysis) => self.publish_php_quality(document, version, &path, analysis),
                Err(TaskError::Cancelled) => {}
                Err(TaskError::Failed(error)) => self.set_status(error),
            }
        }
    }

    /// Generates or updates the PHPStan / Psalm baseline in the background.
    pub(super) fn start_php_baseline(&mut self, tool: QualityTool) -> bool {
        if self.project_safe_mode() {
            self.set_status("Trust the project before running PHP quality tools");
            return false;
        }
        let Some((root, settings)) = self.php_quality_settings() else {
            return false;
        };
        if let Some((_, job)) = self.php_quality.baseline.take() {
            job.cancel();
        }
        let config = settings.tool(tool);
        let handle = TaskManager::global()
            .task(format!("{}: generate baseline", tool.label()))
            .spawn(move |progress| {
                let registry = PhpInterpreterRegistry::load(&root);
                let result = quality::baseline_command_cancellable(
                    tool,
                    &config,
                    &root,
                    &registry,
                    true,
                    progress.token(),
                );
                if progress.token().is_cancelled() {
                    return Err(TaskError::Cancelled);
                }
                result.map_err(TaskError::Failed)
            });
        self.php_quality.baseline = Some((tool, handle));
        self.set_status(format!("{}: generating the baseline…", tool.label()));
        true
    }

    pub(super) fn php_baseline_running(&self) -> bool {
        self.php_quality.baseline.is_some()
    }

    fn poll_php_baseline(&mut self) {
        let Some(result) = self
            .php_quality
            .baseline
            .as_mut()
            .and_then(|(_, job)| job.try_result())
        else {
            return;
        };
        let Some((tool, _)) = self.php_quality.baseline.take() else {
            return;
        };
        match result {
            Ok(file) => {
                self.php_quality.analysed.clear();
                self.set_status(format!(
                    "{} baseline written to {}",
                    tool.label(),
                    file.display()
                ))
            }
            Err(TaskError::Failed(error)) => self.set_status(error),
            Err(TaskError::Cancelled) => {}
        }
    }

    fn publish_php_quality(
        &mut self,
        document: rustphp_text::DocumentId,
        version: u64,
        _path: &Path,
        analysis: QualityAnalysis,
    ) {
        self.php_quality.last_errors = analysis.errors.clone();
        if let Some(error) = analysis.errors.first() {
            self.set_status(error.lines().next().unwrap_or(error).to_string());
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.state.doc.identity() == document && tab.state.doc.version() == version)
        else {
            return;
        };
        let text = tab.state.doc.text();
        let mut diagnostics: Vec<rustphp_core::Diagnostic> = Vec::new();
        let mut fixes: Vec<(TextRange, Vec<QuickFix>)> = Vec::new();
        for finding in &analysis.findings {
            let range = finding_range(&text, finding);
            diagnostics.push(rustphp_core::Diagnostic::new(
                range,
                severity(finding.severity),
                finding.code(),
                finding.message.clone(),
            ));
            let mut offered: Vec<QuickFix> = Vec::new();
            if finding.fixable {
                if let Some((tool, fixed)) = analysis
                    .fixed
                    .iter()
                    .find(|(tool, _)| *tool == finding.tool)
                {
                    offered.push(QuickFix {
                        title: format!("Fix the file with {}", tool.label()),
                        edits: vec![(
                            TextRange::new(0.into(), (text.len() as u32).into()),
                            fixed.clone(),
                        )],
                    });
                }
            }
            if let Some(suppression) = quality::suppression_fix(finding, &text) {
                let at: TextSize = (suppression.offset as u32).into();
                offered.push(QuickFix {
                    title: suppression.title,
                    edits: vec![(TextRange::empty(at), suppression.insert)],
                });
            }
            if !offered.is_empty() {
                fixes.push((range, offered));
            }
        }
        // Other external annotators (language servers) keep their findings.
        if let Some((previous_version, previous)) = &tab.state.external_diagnostics {
            if *previous_version == version {
                diagnostics.extend(
                    previous
                        .iter()
                        .filter(|d| !code_is_quality(d.code.as_str()))
                        .cloned(),
                );
            }
        }
        diagnostics.truncate(1024);
        tab.state.external_diagnostics = Some((version, diagnostics));
        tab.state.external_fixes = Some((version, fixes));
    }

    /// Reformat Code on a PHP file with the selected external formatter
    /// (PHP CS Fixer, `phpcbf` or Pint). Returns false when none is selected.
    pub(super) fn php_external_format(&mut self, index: usize) -> bool {
        let Some((root, settings)) = self.php_quality_settings() else {
            return false;
        };
        let Some(tool) = settings.external_formatter else {
            return false;
        };
        if self.project_safe_mode() {
            self.set_status("Trust the project before running an external formatter");
            return true;
        }
        let state = &self.tabs[index].state;
        let Some(path) = state.path.clone() else {
            return false;
        };
        let text = state.doc.text();
        let document = state.doc.identity();
        let version = state.doc.version();
        let config = settings.tool(tool);
        if let Some(job) = self.php_quality.formatter.take() {
            job.handle.cancel();
        }
        let worker_root = root.clone();
        let worker_path = path.clone();
        let worker_text = text.clone();
        let handle = TaskManager::global()
            .task(format!("Reformat Code: {}", tool.label()))
            .spawn(move |progress| {
                progress.check()?;
                let registry = PhpInterpreterRegistry::load(&worker_root);
                format_owned(
                    tool,
                    &config,
                    &worker_root,
                    &worker_path,
                    &worker_text,
                    &registry,
                    true,
                    progress,
                )
                .map_err(TaskError::Failed)
            });
        self.php_quality.formatter = Some(FormatterJob {
            root,
            document,
            version,
            path,
            text,
            tool,
            handle,
        });
        self.set_status(format!("Formatting with {}", tool.label()));
        true
    }

    /// Keep the UI responsive so trust revocation can cancel the owned process
    /// tree. Never apply a result to a changed document or another project.
    fn poll_php_formatter(&mut self) {
        let Some(job) = self.php_quality.formatter.as_mut() else {
            return;
        };
        let index = self.tabs.iter().position(|tab| {
            tab.state.doc.identity() == job.document
                && tab.state.doc.version() == job.version
                && tab.state.path.as_ref() == Some(&job.path)
        });
        if self.project.as_ref().map(|project| &project.root) != Some(&job.root) || index.is_none()
        {
            job.handle.cancel();
            self.php_quality.formatter = None;
            return;
        }
        let Some(result) = job.handle.try_result() else {
            return;
        };
        let job = self.php_quality.formatter.take().unwrap();
        match result {
            Ok(formatted) if formatted == job.text => self.set_status("Already formatted"),
            Ok(formatted) => {
                let lines = crate::editor::save_actions::changed_lines(&job.text, &formatted).len();
                self.tabs[index.unwrap()].state.apply_text_edits(
                    vec![(
                        TextRange::new(0.into(), (job.text.len() as u32).into()),
                        formatted,
                    )],
                    "Reformat Code",
                );
                self.set_status(format!(
                    "{lines} lines reformatted with {}",
                    job.tool.label()
                ));
            }
            Err(TaskError::Cancelled) => {}
            Err(TaskError::Failed(error)) => self.set_status(error),
        }
    }

    /// Inspect Code: the enabled tools over the project's PHP files, as
    /// Project Errors rows `(path, [(line, column, diagnostic)])`.
    pub(super) fn php_quality_batch(
        &mut self,
    ) -> Option<
        impl FnOnce(&rustphp_core::ProgressReporter) -> Vec<super::project_problems::FileErrors>
            + Send
            + 'static,
    > {
        if self.project_safe_mode() {
            return None;
        }
        let (root, settings) = self.php_quality_settings()?;
        let tools: Vec<(QualityTool, ToolConfig)> = settings
            .enabled()
            .into_iter()
            .map(|tool| (tool, settings.tool(tool)))
            .collect();
        if tools.is_empty() {
            return None;
        }
        let trusted = !self.project_safe_mode();
        Some(move |progress: &rustphp_core::ProgressReporter| {
            let registry = PhpInterpreterRegistry::load(&root);
            let files: Vec<PathBuf> = rustphp_project::files::project_files_in_with_cancel(
                &rustphp_project::ProjectScope::new(root.clone()),
                &|| progress.is_cancelled(),
            )
            .into_iter()
            .filter(|p| {
                rustphp_run::php::is_php_script(p)
                    && !p.components().any(|c| c.as_os_str() == "vendor")
            })
            .take(5000)
            .collect();
            let mut by_file: std::collections::BTreeMap<
                PathBuf,
                Vec<(usize, usize, rustphp_core::Diagnostic)>,
            > = Default::default();
            for (tool, config) in tools {
                if progress.is_cancelled() || files.is_empty() {
                    break;
                }
                progress.set_text(tool.label());
                let findings =
                    match analyze_owned(tool, &config, &root, &files, &registry, trusted, progress)
                    {
                        Ok(findings) => findings,
                        Err(error) => {
                            log::warn!("{error}");
                            continue;
                        }
                    };
                for finding in findings {
                    let text = std::fs::read_to_string(&finding.path).unwrap_or_default();
                    let range = finding_range(&text, &finding);
                    by_file.entry(finding.path.clone()).or_default().push((
                        finding.line.saturating_sub(1),
                        finding.column.unwrap_or(1).saturating_sub(1),
                        rustphp_core::Diagnostic::new(
                            range,
                            severity(finding.severity),
                            finding.code(),
                            finding.message.clone(),
                        ),
                    ));
                }
            }
            by_file
                .into_iter()
                .map(|(path, mut rows)| {
                    rows.sort_by_key(|(line, column, _)| (*line, *column));
                    (path, rows)
                })
                .collect()
        })
    }

    /// Settings › PHP › Quality Tools.
    pub(super) fn page_php_quality_tools(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        ui.heading(crate::i18n::tr_static("Quality Tools"));
        let Some((root, mut settings)) = self.php_quality_settings() else {
            ui.label(
                egui::RichText::new(crate::i18n::tr_static(
                    "Open a project to configure its PHP quality tools.",
                ))
                .color(dim),
            );
            return;
        };
        let before = settings.clone();
        let interpreters = PhpInterpreterRegistry::load(&root).names();
        ui.label(
            egui::RichText::new(
                crate::i18n::tr_static("Tools run on the fly (on save and when the editor is idle) as inspections, in Code › Inspect Code, and as quick-fixes. Stored in .rustphp/php-quality-tools.json."),
            )
            .color(dim)
            .small(),
        );
        ui.horizontal(|ui| {
            let label = ui.label(crate::i18n::tr_static(
                "External formatter (Reformat Code):",
            ));
            egui::ComboBox::from_id_salt("php_external_formatter")
                .selected_text(
                    settings
                        .external_formatter
                        .map(|t| t.label())
                        .unwrap_or(crate::i18n::tr_static("None (built-in)")),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut settings.external_formatter,
                        None,
                        crate::i18n::tr_static("None (built-in)"),
                    );
                    for tool in QualityTool::ALL.into_iter().filter(|t| t.fixes()) {
                        let label = if tool == QualityTool::Phpcs {
                            "PHP_CodeSniffer (phpcbf)"
                        } else {
                            tool.label()
                        };
                        ui.selectable_value(&mut settings.external_formatter, Some(tool), label);
                    }
                })
                .combo_labelled(&label);
        });
        let mut baseline: Option<QualityTool> = None;
        let mut rector_preview = false;
        let baseline_running = self.php_baseline_running();
        for tool in QualityTool::ALL {
            let detected = quality::detected(&root, tool);
            let config_file = quality::detected_config(&root, tool);
            let config = settings.tool_mut(tool);
            ui.separator();
            // Detection: `vendor/bin/<tool>` and the project configuration file.
            let found: Vec<String> = detected
                .then(|| format!("vendor/bin/{}", tool.binary()))
                .into_iter()
                .chain(
                    config_file
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map(|name| name.to_string_lossy().into_owned()),
                )
                .collect();
            egui::CollapsingHeader::new(if found.is_empty() {
                format!("{}  ({})", tool.label(), crate::i18n::tr_static("not detected"))
            } else {
                format!("{}  ({})", tool.label(), found.join(" · "))
            })
            .id_salt(("php_quality_tool", tool.id()))
            .default_open(config.enabled)
            .show(ui, |ui| {
                ui.checkbox(&mut config.enabled, crate::i18n::tr_static("Enabled"));
                ui.checkbox(&mut config.on_the_fly, crate::i18n::tr_static("Run on the fly (on save / idle)"));
                egui::Grid::new(("php_quality_grid", tool.id()))
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        let label = ui.label(crate::i18n::tr_static("Interpreter"));
                        egui::ComboBox::from_id_salt(("php_quality_interpreter", tool.id()))
                            .selected_text(if config.interpreter.is_empty() {
                                crate::i18n::tr_static("Project Default")
                            } else {
                                config.interpreter.as_str()
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut config.interpreter,
                                    String::new(),
                                    crate::i18n::tr_static("Project Default"),
                                );
                                for name in &interpreters {
                                    ui.selectable_value(
                                        &mut config.interpreter,
                                        name.clone(),
                                        name,
                                    );
                                }
                            })
                            .combo_labelled(&label);
                        ui.end_row();
                        let field =
                            |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| {
                                ui.label(crate::i18n::tr(label));
                                ui.add(
                                    egui::TextEdit::singleline(value)
                                        .desired_width(340.0)
                                        .hint_text(crate::i18n::tr(hint)),
                                );
                                ui.end_row();
                            };
                        field(
                            ui,
                            "Path",
                            &mut config.path,
                            &crate::i18n::tr_fmt("blank: vendor/bin/{binary}", &[("binary", &tool.binary())]),
                        );
                        field(
                            ui,
                            "Configuration file",
                            &mut config.config,
                            match tool {
                                QualityTool::Phpcs => "phpcs.xml (blank: auto)",
                                QualityTool::PhpCsFixer => ".php-cs-fixer.dist.php (blank: auto)",
                                QualityTool::Phpstan => "phpstan.neon (blank: auto)",
                                QualityTool::Psalm => "psalm.xml (blank: auto)",
                                QualityTool::Phpmd => "custom ruleset XML",
                                QualityTool::Pint => "pint.json (blank: auto)",
                                QualityTool::Rector => "rector.php (blank: auto)",
                                QualityTool::Deptrac => "deptrac.yaml (blank: auto)",
                            },
                        );
                        match tool {
                            QualityTool::Phpcs => {
                                field(
                                    ui,
                                    "Coding standard",
                                    &mut config.ruleset,
                                    "PSR12, PSR2, Squiz, PEAR, Zend or a path",
                                );
                                field(
                                    ui,
                                    "installed_paths",
                                    &mut config.installed_paths,
                                    "vendor/slevomat/coding-standard",
                                );
                                ui.label("");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut config.show_sniff, crate::i18n::tr_static("Show sniff names"));
                                    ui.checkbox(
                                        &mut config.warnings_as_weak,
                                        crate::i18n::tr_static("Warnings as weak warnings"),
                                    );
                                });
                                ui.end_row();
                            }
                            QualityTool::PhpCsFixer => {
                                field(
                                    ui,
                                    "Ruleset",
                                    &mut config.ruleset,
                                    "@PSR12, @PER-CS, @Symfony, @PhpCsFixer",
                                );
                                ui.label("");
                                ui.checkbox(&mut config.allow_risky, crate::i18n::tr_static("Allow risky rules"));
                                ui.end_row();
                            }
                            QualityTool::Phpstan => {
                                field(ui, "Level", &mut config.level, "0–10 or max");
                                field(ui, "Autoload file", &mut config.autoload, "optional");
                            }
                            QualityTool::Psalm => {
                                ui.label("");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut config.show_info, crate::i18n::tr_static("Show info"));
                                    ui.checkbox(
                                        &mut config.find_unused,
                                        crate::i18n::tr_static("Find unused code (batch)"),
                                    );
                                    ui.label(crate::i18n::tr_static("Threads"));
                                    ui.add(egui::DragValue::new(&mut config.threads).range(1..=64));
                                });
                                ui.end_row();
                            }
                            QualityTool::Phpmd => {
                                field(
                                    ui,
                                    "Rulesets",
                                    &mut config.ruleset,
                                    "cleancode,codesize,controversial,design,naming,unusedcode",
                                );
                            }
                            QualityTool::Pint => {
                                field(
                                    ui,
                                    "Preset",
                                    &mut config.ruleset,
                                    "laravel, psr12, per, symfony (blank: pint.json)",
                                );
                            }
                            QualityTool::Rector => {
                                ui.label("");
                                ui.label(crate::i18n::tr_static("Proposed changes show as annotations with their diff; \"Fix the file with Rector\" applies them."));
                                ui.end_row();
                            }
                            QualityTool::Deptrac => {
                                ui.label("");
                                ui.label(crate::i18n::tr_static("Layer violations of deptrac.yaml show as annotations (whole-project analysis)."));
                                ui.end_row();
                            }
                        }
                        field(
                            ui,
                            "Memory limit",
                            &mut config.memory_limit,
                            "e.g. 1G or -1",
                        );
                        ui.label(crate::i18n::tr_static("Timeout (s)"));
                        ui.add(egui::DragValue::new(&mut config.timeout_secs).range(1..=3600));
                        ui.end_row();
                    });
                if matches!(tool, QualityTool::Phpstan | QualityTool::Psalm)
                    && ui
                        .add_enabled(
                            !baseline_running,
                            egui::Button::new(crate::i18n::tr_static("Generate / update baseline")),
                        )
                        .clicked()
                {
                    baseline = Some(tool);
                }
                if tool == QualityTool::Rector
                    && ui
                        .button(crate::i18n::tr_static("Run Rector (Preview Changes)…"))
                        .clicked()
                {
                    rector_preview = true;
                }
            });
        }
        if settings != before {
            match settings.save(&root) {
                Ok(()) => {
                    self.php_quality.settings = Some((root.clone(), settings.clone()));
                    self.php_quality.analysed.clear();
                }
                Err(error) => {
                    self.set_status(format!("Cannot save the quality tool settings: {error}"))
                }
            }
        }
        if let Some(tool) = baseline {
            self.start_php_baseline(tool);
        }
        if rector_preview {
            self.open_rector_preview();
        }
        if let Some(error) = self.php_quality.last_errors.first() {
            ui.separator();
            ui.label(
                egui::RichText::new(format!("Last run: {error}"))
                    .color(self.theme.warning)
                    .small(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../../../rustphp-run/tests/fixtures/php_quality/Sample.php");

    #[cfg(unix)]
    #[test]
    fn cancelled_quality_job_kills_only_its_owned_process_tree() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::Builder::new()
            .prefix("qt-cancel-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        let marker = root.join("started");
        let late = root.join("late");
        let unrelated = root.join("unrelated");
        let executable = root.join("quality.sh");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf started > \"$1\"\nsleep 30\nprintf late > \"$2\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut other = Command::new("sh")
            .args(["-c", "sleep 0.2; printf ok > \"$1\"", "unrelated"])
            .arg(&unrelated)
            .spawn()
            .unwrap();
        let command = quality::ToolCommand {
            tool: QualityTool::Phpcs,
            program: executable,
            args: vec![
                marker.to_string_lossy().into_owned(),
                late.to_string_lossy().into_owned(),
            ],
            cwd: root.to_path_buf(),
            env: Vec::new(),
            mapper: Default::default(),
            password_key: None,
            input: None,
        };
        let progress = rustphp_core::ProgressReporter::new();
        let cancel = progress.token().clone();
        let worker = std::thread::spawn(move || {
            owned_quality_output(&command, Duration::from_secs(30), &progress)
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() {
            assert!(Instant::now() < deadline, "quality child did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        cancel.cancel();
        assert!(worker.join().unwrap().unwrap_err().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(other.wait().unwrap().success());
        assert!(unrelated.exists(), "unrelated process was interrupted");
        assert!(
            !late.exists(),
            "cancelled quality tool wrote after trust loss"
        );
    }

    #[cfg(unix)]
    fn formatter_project(script: &str) -> (tempfile::TempDir, IdeApp, usize) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        let executable = root.join("formatter.sh");
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = root.join("Sample.php");
        std::fs::write(&file, SAMPLE).unwrap();
        let mut settings = QualityToolsSettings {
            external_formatter: Some(QualityTool::PhpCsFixer),
            ..Default::default()
        };
        settings.tool_mut(QualityTool::PhpCsFixer).path = executable.to_string_lossy().into();
        settings.save(&root).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.settings.trust_project(&root);
        app.safe_mode = false;
        app.open_file(&file);
        let index = app.active.unwrap();
        (dir, app, index)
    }

    #[cfg(unix)]
    #[test]
    fn formatter_trust_revocation_cancels_owned_tree_and_keeps_document() {
        let (dir, mut app, index) = formatter_project(
            "#!/bin/sh\nprintf started > started\n(sleep 0.6; printf late > late) &\nwait\n",
        );
        let text = app.tabs[index].state.doc.text();
        let mut unrelated = Command::new("sh")
            .args(["-c", "sleep 0.8; printf ok > unrelated"])
            .current_dir(dir.path())
            .spawn()
            .unwrap();
        assert!(app.php_external_format(index));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !dir.path().join("started").exists() {
            assert!(Instant::now() < deadline, "formatter did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        app.settings.trusted_projects.clear();
        app.refresh_project_trust();
        assert!(app.safe_mode);
        assert!(app.php_quality.formatter.is_none());
        assert!(unrelated.wait().unwrap().success());
        assert!(
            !dir.path().join("late").exists(),
            "formatter descendant survived trust loss"
        );
        assert!(dir.path().join("unrelated").exists());
        app.poll_php_quality();
        assert_eq!(app.tabs[index].state.doc.text(), text);
        std::fs::remove_file(dir.path().join("started")).unwrap();
        assert!(app.php_external_format(index));
        assert!(app.php_quality.formatter.is_none());
        assert!(!dir.path().join("started").exists());
    }

    #[cfg(unix)]
    #[test]
    fn formatter_applies_only_to_unchanged_document() {
        let (_dir, mut app, index) = formatter_project(
            "#!/bin/sh\nfor file do :; done\nprintf '<?php // formatted\\n' > \"$file\"\n",
        );
        assert!(app.php_external_format(index));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.php_quality.formatter.is_some() {
            assert!(Instant::now() < deadline, "formatter did not finish");
            app.poll_php_quality();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.tabs[index].state.doc.text(), "<?php // formatted\n");
        assert!(app.php_external_format(index));
        app.tabs[index].state.apply_text_edits(
            vec![(TextRange::new(0.into(), 0.into()), "// user edit\n".into())],
            "User edit",
        );
        app.poll_php_quality();
        assert!(app.php_quality.formatter.is_none());
        assert_eq!(
            app.tabs[index].state.doc.text(),
            "// user edit\n<?php // formatted\n"
        );
    }

    /// A scratch project inside the quality-tool fixture (tools in `vendor/bin`).
    fn project() -> Option<(tempfile::TempDir, PathBuf)> {
        let fixture = std::env::var_os("RUSTPHP_PHP_QUALITY_PROJECT")
            .or_else(|| std::env::var_os("RUSTPHP_PHP_QUALITY_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p5qt"));
        if !fixture.join("vendor/bin/phpstan").is_file() {
            return None;
        }
        let dir = tempfile::Builder::new()
            .prefix("qt-ui-")
            .tempdir_in(&fixture)
            .unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/Sample.php"), SAMPLE).unwrap();
        crate::symlink_dir_for_tests(fixture.join("vendor"), root.join("vendor")).unwrap();
        Some((dir, root))
    }

    #[test]
    fn ranges_follow_columns_or_lines() {
        let text = "<?php\n    $value = 1;\nreturn;\n";
        let finding = |line, column, end_column| Finding {
            tool: QualityTool::Psalm,
            path: PathBuf::new(),
            line,
            column,
            end_line: None,
            end_column,
            severity: FindingSeverity::Warning,
            message: String::new(),
            rule: String::new(),
            fixable: false,
        };
        let slice = |r: TextRange| &text[usize::from(r.start())..usize::from(r.end())];
        assert_eq!(
            slice(finding_range(text, &finding(2, Some(5), Some(11)))),
            "$value"
        );
        assert_eq!(
            slice(finding_range(text, &finding(2, Some(5), None))),
            "$value"
        );
        assert_eq!(
            slice(finding_range(text, &finding(2, None, None))),
            "$value = 1;"
        );
        assert_eq!(slice(finding_range(text, &finding(9, None, None))), "");
        assert!(code_is_quality("phpstan:return.type"));
        assert!(!code_is_quality("intelephense:P1013"));
    }

    /// PHP quality annotations and their edits must not require Python's
    /// semantic `Analysis` or `InspectionOptions` in a PHP-only build.
    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_quality_findings_keep_external_quick_fixes() {
        let text = "<?php\n$value = 1;\n";
        let finding = Finding {
            tool: QualityTool::PhpCsFixer,
            path: PathBuf::from("sample.php"),
            line: 2,
            column: Some(1),
            end_line: None,
            end_column: Some(7),
            severity: FindingSeverity::Warning,
            message: "Fix value".into(),
            rule: "value.rule".into(),
            fixable: true,
        };
        let range = finding_range(text, &finding);
        let fix = QuickFix {
            title: "Fix the file with PHP CS Fixer".into(),
            edits: vec![(range, "$value".into())],
        };
        let analysis = QualityAnalysis {
            findings: vec![finding],
            fixed: vec![(QualityTool::PhpCsFixer, "$value".into())],
            errors: Vec::new(),
        };
        assert_eq!(analysis.findings[0].tool, QualityTool::PhpCsFixer);
        assert_eq!(
            &text[usize::from(range.start())..usize::from(range.end())],
            "$value"
        );
        assert_eq!(fix.edits[0].0, range);
        assert!(code_is_quality(&analysis.findings[0].code()));
    }

    #[cfg(unix)]
    #[test]
    fn safe_mode_blocks_vendor_quality_tools_until_trust_and_after_revocation() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let file = root.join("src/Sample.php");
        std::fs::write(&file, "<?php echo 'safe';\n").unwrap();
        let marker = root.join("quality.marker");
        let executable = root.join("vendor/bin/phpcs");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\nprintf ran > '{}'\nprintf '{{\"files\":{{}}}}\\n'\n",
                marker.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut settings = QualityToolsSettings::default();
        settings.tool_mut(QualityTool::Phpcs).enabled = true;
        settings.save(&root).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.open_file(&file);
        let index = app.active.unwrap();
        app.settings.trusted_projects.clear();
        app.safe_mode = true;
        assert!(!app.start_php_quality(index));
        assert!(app.php_quality_batch().is_none());
        assert!(!marker.exists());

        app.settings.trust_project(&root);
        app.safe_mode = false;
        assert!(app.start_php_quality(index));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.php_quality.jobs.is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "quality worker did not finish"
            );
            app.poll_php_quality();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "ran");
        std::fs::remove_file(&marker).unwrap();
        app.settings.trusted_projects.clear();
        app.refresh_project_trust();
        assert!(app.safe_mode);
        assert!(!app.start_php_quality(index));
        assert!(app.php_quality.jobs.is_empty());
        assert!(app.php_quality.analysed.is_empty());
        assert!(!marker.exists());
    }

    #[test]
    fn phpstan_annotations_quick_fixes_and_external_formatter() {
        let Some((_dir, root)) = project() else {
            return;
        };
        let mut settings = QualityToolsSettings::default();
        {
            let stan = settings.tool_mut(QualityTool::Phpstan);
            stan.enabled = true;
            stan.level = "8".into();
        }
        settings.tool_mut(QualityTool::PhpCsFixer).enabled = true;
        settings.external_formatter = Some(QualityTool::PhpCsFixer);
        settings.save(&root).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let file = root.join("src/Sample.php");
        app.open_file(&file);
        let index = app.active.unwrap();
        assert!(app.start_php_quality(index), "the on-the-fly tools start");
        let start = std::time::Instant::now();
        while !app.php_quality.jobs.is_empty() && start.elapsed().as_secs() < 120 {
            app.poll_php_quality();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(
            app.php_quality.last_errors.is_empty(),
            "{:?}",
            app.php_quality.last_errors
        );
        let state = &mut app.tabs[index].state;
        let diagnostics = state.diagnostics();
        let stan = diagnostics
            .iter()
            .find(|d| d.code == "phpstan:return.type")
            .expect("PHPStan annotation");
        assert_eq!(state.doc.line_of(stan.range.start()), 6);
        assert!(diagnostics
            .iter()
            .any(|d| d.code.starts_with("php-cs-fixer")));
        let fixes = crate::app::analysis_jobs::current_quick_fixes(state).into_owned();
        let titles: Vec<&str> = fixes
            .iter()
            .flat_map(|(_, f)| f.iter().map(|f| f.title.as_str()))
            .collect();
        assert!(
            titles.contains(&"Ignore this error (@phpstan-ignore return.type)"),
            "{titles:?}"
        );
        assert!(
            titles.contains(&"Fix the file with PHP CS Fixer"),
            "{titles:?}"
        );
        // Reformat Code uses the selected external formatter.
        assert!(app.php_external_format(index));
        let deadline = Instant::now() + Duration::from_secs(120);
        while app.php_quality.formatter.is_some() {
            assert!(Instant::now() < deadline, "formatter did not finish");
            app.poll_php_quality();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(app.tabs[index].state.doc.text().contains("class Sample\n{"));
    }

    /// Editor annotations from PHP_CodeSniffer, PHPStan and PHP Mess Detector
    /// on their lines, then the PHPMD suppression quick-fix applied in the
    /// editor silences that rule on the next (save) run.
    #[test]
    fn annotations_from_several_tools_and_phpmd_suppression_quick_fix() {
        let Some((_dir, root)) = project() else {
            return;
        };
        let mut settings = QualityToolsSettings::default();
        settings.tool_mut(QualityTool::Phpcs).enabled = true;
        settings.tool_mut(QualityTool::Phpstan).enabled = true;
        settings.tool_mut(QualityTool::Phpstan).level = "8".into();
        settings.tool_mut(QualityTool::Phpmd).enabled = true;
        settings.save(&root).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let file = root.join("src/Sample.php");
        app.open_file(&file);
        let index = app.active.unwrap();
        let analyse = |app: &mut IdeApp| {
            assert!(app.start_php_quality(index), "the on-the-fly tools start");
            let deadline = Instant::now() + Duration::from_secs(180);
            while !app.php_quality.jobs.is_empty() {
                assert!(Instant::now() < deadline, "quality tools did not finish");
                app.poll_php_quality();
                std::thread::sleep(Duration::from_millis(30));
            }
            assert!(
                app.php_quality.last_errors.is_empty(),
                "{:?}",
                app.php_quality.last_errors
            );
        };
        analyse(&mut app);
        let state = &mut app.tabs[index].state;
        let lines: Vec<(String, usize)> = state
            .diagnostics()
            .iter()
            .map(|d| (d.code.to_string(), state.doc.line_of(d.range.start()) + 1))
            .collect();
        for expected in [
            ("phpcs:PSR1.Methods.CamelCapsMethodName.NotCamelCaps", 10),
            ("phpstan:return.type", 7),
            ("phpmd:UnusedLocalVariable", 6),
        ] {
            assert!(
                lines.contains(&(expected.0.to_string(), expected.1)),
                "{expected:?} in {lines:?}"
            );
        }
        let fixes = crate::app::analysis_jobs::current_quick_fixes(state).into_owned();
        let fix = fixes
            .iter()
            .flat_map(|(_, f)| f.iter())
            .find(|f| f.title == "Suppress with @SuppressWarnings(PHPMD.UnusedLocalVariable)")
            .cloned()
            .expect("PHPMD suppression quick-fix");
        state.apply_text_edits(fix.edits, &fix.title);
        let text = state.doc.text();
        assert!(
            text.contains("    /**\n     * @SuppressWarnings(PHPMD.UnusedLocalVariable)\n     */\n    public function bad("),
            "{text}"
        );
        std::fs::write(&file, &text).unwrap();
        app.tabs[index].state.doc.mark_saved();
        analyse(&mut app);
        let codes: Vec<String> = app.tabs[index]
            .state
            .diagnostics()
            .iter()
            .map(|d| d.code.to_string())
            .collect();
        assert!(
            !codes.iter().any(|c| c == "phpmd:UnusedLocalVariable"),
            "{codes:?}"
        );
        assert!(
            codes.iter().any(|c| c == "phpstan:return.type"),
            "{codes:?}"
        );
    }
}
