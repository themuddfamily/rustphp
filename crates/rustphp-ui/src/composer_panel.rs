//! Composer tool window (the reference IDE's Composer support and the packages view
//! built like the Python Packages tool window): the project's packages from
//! `composer.lock` / `vendor/composer/installed.json` (direct, dev and
//! transitive) with available updates (`composer outdated`) and known
//! vulnerabilities (OSV Packagist + `composer audit`), Packagist search with
//! versions and descriptions, require / remove / update, the project
//! actions (install, update, dump-autoload, validate) and Settings › PHP ›
//! Composer (executable, `composer.phar` download, synchronization options).
//!
//! Commands that change the project run in the Run tool window through
//! [`ComposerEvent::Run`]; lookups run on worker threads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::Receiver;
use egui::{Sense, Vec2};
use rustphp_packages::composer::{
    self, audit::AuditReport, constraint::recommended_constraint, ComposerAction, ComposerChoice,
    ComposerExecutable, ComposerSettings, Freshness, OutdatedPackage, Packagist, PackagistHit,
    PackagistPackage, PhpLauncher, ProjectPackage,
};

use crate::a11y::AccessibleCombo;
use crate::theme::UiTheme;

/// What the panel asks the IDE to do.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerEvent {
    /// Run a Composer action in the Run tool window.
    Run(ComposerAction),
    OpenUrl(String),
    OpenFile(PathBuf),
    Status(String),
    /// Open Languages & Frameworks › PHP › Composer.
    OpenSettings,
}

type Rx<T> = Option<Receiver<Result<T, String>>>;

/// The Composer tool window.
#[derive(Default)]
pub struct ComposerPanel {
    project: Option<PathBuf>,
    pub settings: ComposerSettings,
    /// The project interpreter's launcher, for "Composer through the
    /// interpreter".
    launcher: Option<Arc<dyn PhpLauncher>>,
    packages: Vec<ProjectPackage>,
    packages_rx: Rx<Vec<ProjectPackage>>,
    load_error: Option<String>,
    /// Modification times of composer.json / composer.lock / installed.json
    /// at the last load.
    stamps: Vec<Option<std::time::SystemTime>>,
    outdated: HashMap<String, OutdatedPackage>,
    outdated_rx: Rx<Vec<OutdatedPackage>>,
    audit: Option<AuditReport>,
    audit_rx: Rx<AuditReport>,
    audit_status: Option<String>,
    /// Run the vulnerability check once the packages are loaded.
    pub audit_pending: bool,
    filter: String,
    show_transitive: bool,
    selected: Option<String>,
    details: Option<PackagistPackage>,
    details_rx: Rx<(PackagistPackage, Freshness)>,
    details_error: Option<String>,
    search: Vec<PackagistHit>,
    search_rx: Rx<(Vec<PackagistHit>, Freshness)>,
    search_offline: bool,
    /// The Require form: package, chosen version constraint, dev.
    require_version: String,
    require_dev: bool,
    exe_check_rx: Rx<String>,
    exe_status: Option<String>,
    download_rx: Rx<PathBuf>,
    packagist: Packagist,
    /// The project is trusted. Untrusted projects never run Composer (it
    /// loads the project's plugins and scripts, and the selected executable
    /// may be a project-local `composer.phar`): no `outdated`, `audit` or
    /// version check. Reading `composer.json` / `composer.lock`, Packagist
    /// and OSV lookups still work.
    trusted: bool,
}

/// Why a Composer process does not start in an untrusted project.
pub const UNTRUSTED: &str =
    "Safe mode: Composer does not run in an untrusted project (File → Trust Project)";

fn stamp(path: &Path) -> Option<std::time::SystemTime> {
    path.metadata().ok()?.modified().ok()
}

fn spawn<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

fn take<T>(rx: &mut Rx<T>) -> Option<Result<T, String>> {
    let got = rx.as_ref()?.try_recv().ok()?;
    *rx = None;
    Some(got)
}

impl ComposerPanel {
    /// Binds the panel to a project (reloads its settings and packages when
    /// it changed) and the project interpreter's launcher.
    pub fn set_project(&mut self, root: Option<&Path>, launcher: Option<Arc<dyn PhpLauncher>>) {
        self.launcher = launcher;
        if self.project.as_deref() == root {
            return;
        }
        *self = ComposerPanel {
            project: root.map(Path::to_path_buf),
            settings: root.map(ComposerSettings::load).unwrap_or_default(),
            launcher: self.launcher.take(),
            trusted: self.trusted,
            show_transitive: true,
            ..Default::default()
        };
        self.refresh();
    }

    pub fn project(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    /// The Composer executable the settings select.
    pub fn executable(&self) -> Option<ComposerExecutable> {
        let root = self.project.as_deref()?;
        self.settings.executable(root, self.launcher.clone())
    }

    /// Marks the bound project trusted or not; becoming trusted reloads the
    /// lists (the outdated check runs Composer).
    pub fn set_trusted(&mut self, trusted: bool) {
        if self.trusted == trusted {
            return;
        }
        self.trusted = trusted;
        if trusted {
            self.refresh();
        }
    }

    /// [`Self::executable`] when the panel may run it: only in a trusted project.
    fn runnable(&self) -> Option<ComposerExecutable> {
        self.trusted.then(|| self.executable()).flatten()
    }

    fn files(&self) -> Vec<PathBuf> {
        let Some(root) = &self.project else {
            return Vec::new();
        };
        vec![
            root.join("composer.json"),
            root.join("composer.lock"),
            root.join("vendor/composer/installed.json"),
        ]
    }

    /// Reloads the package list (and the outdated list when Composer is
    /// available).
    pub fn refresh(&mut self) {
        let Some(root) = self.project.clone() else {
            return;
        };
        self.stamps = self.files().iter().map(|f| stamp(f)).collect();
        let r = root.clone();
        self.packages_rx = Some(spawn(move || {
            composer::project_packages(&r).map_err(|e| format!("{e:#}"))
        }));
        if root.join("composer.lock").is_file() {
            if let Some(exe) = self.runnable() {
                self.outdated_rx = Some(spawn(move || {
                    let (_, out, err) = exe
                        .run(&root, &ComposerAction::Outdated { direct: false }.args())
                        .map_err(|e| format!("{e:#}"))?;
                    composer::parse_outdated(&out).map_err(|e| format!("{e:#}: {}", err.trim()))
                }));
            }
        }
    }

    /// Re-reads the lists when the Composer files changed (after install,
    /// require, …); call every few frames.
    pub fn refresh_if_changed(&mut self) {
        if self.packages_rx.is_some() {
            return;
        }
        let now: Vec<_> = self.files().iter().map(|f| stamp(f)).collect();
        if now != self.stamps {
            self.refresh();
            if self.settings.check_vulnerabilities && self.audit.is_some() {
                self.audit_pending = true;
            }
        }
    }

    /// Starts the vulnerability check of `composer.lock`.
    pub fn check_vulnerabilities(&mut self) {
        let Some(root) = self.project.clone() else {
            return;
        };
        if !root.join("composer.lock").is_file() {
            self.audit_status = Some("No composer.lock: run Install first".into());
            return;
        }
        // Untrusted: OSV only, without `composer audit`.
        let exe = self.runnable();
        self.audit_status = Some(if exe.is_some() {
            "Checking composer.lock (OSV, composer audit)…".into()
        } else {
            "Checking composer.lock (OSV)…".into()
        });
        self.audit_rx = Some(spawn(move || {
            composer::check_project(&root, exe.as_ref(), true).map_err(|e| format!("{e:#}"))
        }));
    }

    fn poll(&mut self) {
        if let Some(result) = take(&mut self.packages_rx) {
            match result {
                Ok(p) => {
                    self.packages = p;
                    self.load_error = None;
                }
                Err(e) => {
                    self.packages.clear();
                    self.load_error = Some(e);
                }
            }
            if self.audit_pending {
                self.audit_pending = false;
                self.check_vulnerabilities();
            }
        }
        if let Some(result) = take(&mut self.outdated_rx) {
            match result {
                Ok(rows) => self.outdated = rows.into_iter().map(|r| (r.name.clone(), r)).collect(),
                Err(e) => log::info!("composer outdated: {e}"),
            }
        }
        if let Some(result) = take(&mut self.audit_rx) {
            match result {
                Ok(report) => {
                    let n = report.packages.len();
                    let advisories: usize =
                        report.packages.iter().map(|p| p.advisories.len()).sum();
                    let mut status = if n == 0 {
                        "No known vulnerabilities in composer.lock".to_string()
                    } else {
                        format!(
                            "{advisories} known vulnerabilit{} in {n} package{}",
                            if advisories == 1 { "y" } else { "ies" },
                            if n == 1 { "" } else { "s" }
                        )
                    };
                    if !report.errors.is_empty() {
                        status.push_str(&format!(" ({})", report.errors.join("; ")));
                    }
                    self.audit_status = Some(status);
                    self.audit = Some(report);
                }
                Err(e) => self.audit_status = Some(format!("Vulnerability check failed: {e}")),
            }
        }
        if let Some(result) = take(&mut self.details_rx) {
            match result {
                Ok((p, freshness)) => {
                    self.details_error = (freshness == Freshness::Offline)
                        .then(|| "Offline: cached Packagist data".to_string());
                    if self.require_version.is_empty() {
                        self.require_version = p
                            .latest_stable()
                            .and_then(recommended_constraint)
                            .unwrap_or_default();
                    }
                    self.details = Some(p);
                }
                Err(e) => {
                    self.details = None;
                    self.details_error = Some(e);
                }
            }
        }
        if let Some(result) = take(&mut self.search_rx) {
            match result {
                Ok((hits, freshness)) => {
                    self.search_offline = freshness == Freshness::Offline;
                    self.search = hits;
                }
                Err(e) => {
                    self.search.clear();
                    self.details_error = Some(e);
                }
            }
        }
        if let Some(result) = take(&mut self.exe_check_rx) {
            self.exe_status = Some(result.unwrap_or_else(|e| format!("Not working: {e}")));
        }
        if let Some(result) = take(&mut self.download_rx) {
            match result {
                Ok(path) => {
                    self.exe_status = Some(format!("Downloaded {}", path.display()));
                    self.settings.executable = ComposerChoice::Phar {
                        path: PathBuf::from("composer.phar"),
                    };
                    self.save_settings();
                }
                Err(e) => self.exe_status = Some(format!("Download failed: {e}")),
            }
        }
    }

    fn busy(&self) -> bool {
        self.packages_rx.is_some()
            || self.outdated_rx.is_some()
            || self.audit_rx.is_some()
            || self.details_rx.is_some()
            || self.search_rx.is_some()
            || self.exe_check_rx.is_some()
            || self.download_rx.is_some()
    }

    fn save_settings(&mut self) {
        if let Some(root) = &self.project {
            if let Err(e) = self.settings.save(root) {
                self.exe_status = Some(format!("Cannot save the Composer settings: {e:#}"));
            }
        }
    }

    fn select(&mut self, name: &str) {
        if self.selected.as_deref() == Some(name) {
            return;
        }
        self.selected = Some(name.to_string());
        self.details = None;
        self.details_rx = None;
        self.details_error = None;
        self.require_version.clear();
        if composer::manifest::is_platform_package(name) {
            return;
        }
        let client = self.packagist.clone();
        let name = name.to_string();
        self.details_rx = Some(spawn(move || {
            client.package(&name).map_err(|e| format!("{e:#}"))
        }));
    }

    fn search_packagist(&mut self, query: &str) {
        let client = self.packagist.clone();
        let q = query.to_string();
        self.search_rx = Some(spawn(move || {
            client.search(&q, 20).map_err(|e| format!("{e:#}"))
        }));
    }

    fn vulnerabilities_of(&self, name: &str) -> usize {
        self.audit
            .as_ref()
            .and_then(|r| {
                r.packages
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
            })
            .map_or(0, |p| p.advisories.len())
    }

    /// Draws the tool window.
    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Vec<ComposerEvent> {
        let mut events = Vec::new();
        self.poll();
        if self.busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        let Some(root) = self.project.clone() else {
            ui.label(
                egui::RichText::new(crate::i18n::tr_static(
                    "Open a project to manage its Composer packages.",
                ))
                .color(theme.text_dim),
            );
            return events;
        };
        let exe = self.executable();
        let has_manifest = root.join("composer.json").is_file();
        ui.horizontal_wrapped(|ui| {
            let run = |events: &mut Vec<ComposerEvent>, action: ComposerAction| {
                events.push(ComposerEvent::Run(action))
            };
            if !has_manifest {
                if ui
                    .add_enabled(
                        exe.is_some(),
                        egui::Button::new(crate::i18n::tr_static("Initialize Composer")),
                    )
                    .on_hover_text("composer init")
                    .clicked()
                {
                    let name = root
                        .file_name()
                        .map(|n| {
                            n.to_string_lossy()
                                .to_lowercase()
                                .chars()
                                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                                .collect::<String>()
                                .trim_matches('-')
                                .to_string()
                        })
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "project".into());
                    run(
                        &mut events,
                        ComposerAction::Init {
                            name: format!("app/{name}"),
                            package_type: Some("project".into()),
                            description: None,
                        },
                    );
                }
            } else {
                if ui
                    .add_enabled(
                        exe.is_some(),
                        egui::Button::new(crate::i18n::tr_static("Install")),
                    )
                    .on_hover_text("composer install")
                    .clicked()
                {
                    run(&mut events, ComposerAction::Install);
                }
                if ui
                    .add_enabled(
                        exe.is_some(),
                        egui::Button::new(crate::i18n::tr_static("Update")),
                    )
                    .on_hover_text(crate::i18n::tr_static("composer update (all packages)"))
                    .clicked()
                {
                    run(
                        &mut events,
                        ComposerAction::Update {
                            packages: Vec::new(),
                        },
                    );
                }
                if ui
                    .add_enabled(
                        exe.is_some(),
                        egui::Button::new(crate::i18n::tr_static("Dump autoload")),
                    )
                    .on_hover_text("composer dump-autoload --optimize")
                    .clicked()
                {
                    run(&mut events, ComposerAction::DumpAutoload { optimize: true });
                }
                if ui
                    .add_enabled(
                        exe.is_some(),
                        egui::Button::new(crate::i18n::tr_static("Validate")),
                    )
                    .on_hover_text("composer validate")
                    .clicked()
                {
                    run(&mut events, ComposerAction::Validate);
                }
                if ui
                    .add_enabled(
                        self.audit_rx.is_none(),
                        egui::Button::new(crate::i18n::tr_static("Check vulnerabilities")),
                    )
                    .on_hover_text(crate::i18n::tr_static(
                        "Check composer.lock against OSV (Packagist) and composer audit",
                    ))
                    .clicked()
                {
                    self.check_vulnerabilities();
                }
            }
            if ui
                .button("⟳")
                .on_hover_text(crate::i18n::tr_static("Refresh"))
                .clicked()
            {
                self.refresh();
            }
            if ui
                .button(crate::i18n::tr_static("⚙ Settings"))
                .on_hover_text(crate::i18n::tr_static(
                    "Languages & Frameworks › PHP › Composer",
                ))
                .clicked()
            {
                events.push(ComposerEvent::OpenSettings);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = exe
                    .as_ref()
                    .map(|e| e.label())
                    .unwrap_or_else(|| "Composer not found".into());
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(label)
                            .color(if exe.is_some() {
                                theme.text_dim
                            } else {
                                theme.warning
                            })
                            .small(),
                    )
                    .truncate(),
                );
            });
        });
        if let Some(s) = &self.audit_status {
            let bad = s.starts_with("Vulnerability check failed")
                || self.audit.as_ref().is_some_and(|r| !r.packages.is_empty());
            ui.label(egui::RichText::new(s).small().color(if bad {
                theme.error
            } else {
                theme.text_dim
            }));
        }
        ui.separator();
        if let Some(e) = &self.load_error {
            if has_manifest {
                ui.colored_label(theme.error, e);
            } else {
                ui.label(egui::RichText::new(crate::i18n::tr_static("This project has no composer.json. Initialize Composer to manage its dependencies.")).color(theme.text_dim));
            }
        }
        egui::Panel::left("composer_pkg_list")
            .resizable(true)
            .default_size(460.0)
            .min_size(260.0)
            .show(ui, |ui| self.list_ui(ui, theme, &mut events));
        egui::CentralPanel::default().show(ui, |ui| self.details_ui(ui, theme, &root, &mut events));
        events
    }

    /// Languages & Frameworks › PHP › Composer (shown on that settings page).
    pub fn settings_ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, root: &Path) {
        self.poll();
        let mut changed = false;
        ui.group(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr_static("Settings › PHP › Composer")).strong());
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr_static("Composer:"));
                let current = match &self.settings.executable {
                    ComposerChoice::Auto => "Detect (project composer.phar, then system composer)",
                    ComposerChoice::Phar { .. } => "composer.phar",
                    ComposerChoice::Executable { .. } => "Composer executable",
                    ComposerChoice::Interpreter { .. } => "Through the project PHP interpreter",
                };
                egui::ComboBox::from_id_salt("composer_exe_kind").selected_text(crate::i18n::tr_static(current)).show_ui(ui, |ui| {
                    let choices = [
                        (ComposerChoice::Auto, "Detect (project composer.phar, then system composer)"),
                        (ComposerChoice::Phar { path: "composer.phar".into() }, "composer.phar"),
                        (ComposerChoice::Executable { path: composer::detect(root).and_then(|e| match e { ComposerExecutable::Binary(p) => Some(p), _ => None }).unwrap_or_else(|| "/usr/local/bin/composer".into()) }, "Composer executable"),
                        (ComposerChoice::Interpreter { phar: None }, "Through the project PHP interpreter"),
                    ];
                    for (choice, label) in choices {
                        let same = std::mem::discriminant(&choice) == std::mem::discriminant(&self.settings.executable);
                        if ui.selectable_label(same, crate::i18n::tr(label)).clicked() && !same {
                            self.settings.executable = choice;
                            changed = true;
                        }
                    }
                }).combo_named(crate::i18n::tr_static("Composer executable"));
            });
            match &mut self.settings.executable {
                ComposerChoice::Phar { path } | ComposerChoice::Executable { path } => {
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Path:"));
                        let mut text = path.display().to_string();
                        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(360.0)).changed() {
                            *path = PathBuf::from(text);
                            changed = true;
                        }
                    });
                }
                ComposerChoice::Interpreter { phar } => {
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("composer.phar (optional):"));
                        let mut text = phar.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(300.0).hint_text(crate::i18n::tr_static("empty: the environment's composer"))).changed() {
                            *phar = (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
                            changed = true;
                        }
                        if self.launcher.is_none() {
                            ui.colored_label(theme.warning, crate::i18n::tr_static("No project PHP interpreter: detection is used"));
                        }
                    });
                }
                ComposerChoice::Auto => {}
            }
            if matches!(self.settings.executable, ComposerChoice::Phar { .. } | ComposerChoice::Auto) {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr_static("PHP for composer.phar:"));
                    let mut text = self.settings.php.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                    if ui.add(egui::TextEdit::singleline(&mut text).desired_width(300.0).hint_text("php on PATH")).changed() {
                        self.settings.php = (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
                        changed = true;
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(self.download_rx.is_none(), egui::Button::new(crate::i18n::tr_static("Download composer.phar"))).on_hover_text(crate::i18n::tr_static("Download the latest stable composer.phar from getcomposer.org into the project (checksum verified)")).clicked() {
                    let dir = root.to_path_buf();
                    self.exe_status = Some("Downloading composer.phar…".into());
                    self.download_rx = Some(spawn(move || composer::download_phar(&dir).map_err(|e| format!("{e:#}"))));
                }
                if ui.add_enabled(self.exe_check_rx.is_none(), egui::Button::new(crate::i18n::tr_static("Test"))).on_hover_text("composer --version").clicked() {
                    if !self.trusted {
                        self.exe_status = Some(UNTRUSTED.into());
                    } else if let Some(exe) = self.executable() {
                        let dir = root.to_path_buf();
                        self.exe_check_rx = Some(spawn(move || exe.version(&dir).map_err(|e| format!("{e:#}"))));
                    } else {
                        self.exe_status = Some("Composer not found".into());
                    }
                }
                if let Some(s) = &self.exe_status {
                    ui.label(egui::RichText::new(s).small().color(theme.text_dim));
                }
            });
            changed |= ui.checkbox(&mut self.settings.synchronize_ide_settings, crate::i18n::tr_static("Synchronize IDE settings with composer.json")).on_hover_text(crate::i18n::tr_static("PSR-4 roots become source/test roots with namespace prefixes; language level from require.php; vendor excluded from project code; frameworks detected")).changed();
            changed |= ui.checkbox(&mut self.settings.add_packages_as_libraries, crate::i18n::tr_static("Add packages as libraries")).changed();
            changed |= ui.checkbox(&mut self.settings.check_vulnerabilities, crate::i18n::tr_static("Check composer.lock for vulnerabilities after changes")).changed();
            if self.settings.synchronize_ide_settings {
                if let Ok(manifest) = composer::ComposerJson::load(root) {
                    let sync = composer::ide_sync(root, &manifest);
                    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
                    let roots: Vec<String> = sync.source_roots.iter().map(|(p, ns)| format!("{} ({ns})", rel(p))).collect();
                    let tests: Vec<String> = sync.test_roots.iter().map(|(p, ns)| format!("{} ({ns})", rel(p))).collect();
                    let dim = |t: String| egui::RichText::new(t).small().color(theme.text_dim);
                    ui.label(dim(crate::i18n::tr_fmt("Sources: {roots}", &[("roots", &if roots.is_empty() { "—".into() } else { roots.join(", ") })])));
                    ui.label(dim(crate::i18n::tr_fmt("Tests: {roots}", &[("roots", &if tests.is_empty() { "—".into() } else { tests.join(", ") })])));
                    ui.label(dim(crate::i18n::tr_fmt(
                        "Language level: {level} · Excluded: {excluded} · Frameworks: {frameworks}",
                        &[("level", &sync.language_level.as_deref().unwrap_or("—")), ("excluded", &sync.excluded.iter().map(|p| rel(p)).collect::<Vec<_>>().join(", ")), ("frameworks", &if sync.frameworks.is_empty() { "—".to_string() } else { sync.frameworks.join(", ") })],
                    )));
                }
            }
        });
        if changed {
            self.save_settings();
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, events: &mut Vec<ComposerEvent>) {
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(crate::i18n::tr_static("Filter, or search Packagist…"))
                    .desired_width(220.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui
                .button(crate::i18n::tr_static("Search Packagist"))
                .clicked()
                || enter)
                && self.filter.trim().len() >= 2
            {
                let q = self.filter.trim().to_string();
                self.search_packagist(&q);
            }
            ui.checkbox(
                &mut self.show_transitive,
                crate::i18n::tr_static("Transitive"),
            );
        });
        let filter = self.filter.trim().to_lowercase();
        let mut select: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("composer_pkg_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.packages.is_empty() && self.packages_rx.is_some() {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_static("Loading packages…"))
                            .color(theme.text_dim),
                    );
                }
                let rows: Vec<(String, String, &'static str, Option<String>, bool)> = self
                    .packages
                    .iter()
                    .filter(|p| self.show_transitive || p.dependency.is_direct())
                    .filter(|p| {
                        filter.is_empty() || p.package.name.to_lowercase().contains(&filter)
                    })
                    .map(|p| {
                        (
                            p.package.name.clone(),
                            p.package.version.clone(),
                            crate::i18n::tr_static(p.dependency.label()),
                            self.outdated.get(&p.package.name).map(|o| o.latest.clone()),
                            p.installed,
                        )
                    })
                    .collect();
                for (name, version, kind, latest, installed) in rows {
                    let selected = self.selected.as_deref() == Some(name.as_str());
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
                    let resp = ui.interact(
                        rect,
                        ui.id().with(("composer-package", &name)),
                        Sense::click(),
                    );
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            selected,
                            format!("{name} {version} {kind}"),
                        )
                    });
                    if selected {
                        ui.painter().rect_filled(rect, 2.0, theme.selection_bg);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                    }
                    let font = egui::FontId::proportional(13.0);
                    let text_color = if selected && !theme.high_contrast {
                        egui::Color32::WHITE
                    } else {
                        theme.text
                    };
                    ui.painter().text(
                        egui::Pos2::new(rect.left() + 8.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &name,
                        font.clone(),
                        text_color,
                    );
                    let shown = if version.is_empty() {
                        crate::i18n::tr_static("not installed").to_string()
                    } else if installed {
                        version.clone()
                    } else {
                        format!("{version} (not in vendor)")
                    };
                    ui.painter().text(
                        egui::Pos2::new(rect.right() - 110.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        shown,
                        font.clone(),
                        theme.text_dim,
                    );
                    ui.painter().text(
                        egui::Pos2::new(rect.right() - 6.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        latest
                            .map(|l| format!("↑ {l}"))
                            .unwrap_or_else(|| kind.to_string()),
                        egui::FontId::proportional(11.0),
                        theme.accent,
                    );
                    let vulns = self.vulnerabilities_of(&name);
                    if vulns > 0 {
                        ui.painter().text(
                            egui::Pos2::new(rect.right() - 200.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("⚠ {vulns}"),
                            egui::FontId::proportional(12.0),
                            theme.error,
                        );
                    }
                    if resp.clicked() {
                        select = Some(name.clone());
                    }
                }
                if !self.search.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(if self.search_offline {
                            "Packagist (offline, cached)"
                        } else {
                            "Packagist"
                        })
                        .small()
                        .color(theme.text_dim),
                    );
                    let hits = self.search.clone();
                    for hit in hits {
                        let selected = self.selected.as_deref() == Some(hit.name.as_str());
                        let resp = ui
                            .selectable_label(
                                selected,
                                format!("{}  — {}", hit.name, hit.description),
                            )
                            .on_hover_text(format!(
                                "{} downloads · {} favers",
                                hit.downloads, hit.favers
                            ));
                        if resp.clicked() {
                            select = Some(hit.name.clone());
                        }
                    }
                }
            });
        if let Some(name) = select {
            self.select(&name);
        }
        let _ = events;
    }

    fn details_ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        root: &Path,
        events: &mut Vec<ComposerEvent>,
    ) {
        let Some(name) = self.selected.clone() else {
            ui.label(
                egui::RichText::new(crate::i18n::tr_static(
                    "Select a package to see its details, or search Packagist to add one.",
                ))
                .color(theme.text_dim),
            );
            return;
        };
        let row = self
            .packages
            .iter()
            .find(|p| p.package.name == name)
            .cloned();
        ui.heading(&name);
        if let Some(p) = &row {
            ui.label(format!(
                "{} · {}{}",
                if p.package.version.is_empty() {
                    crate::i18n::tr_static("not installed").to_string()
                } else {
                    p.package.version.clone()
                },
                crate::i18n::tr_static(p.dependency.label()),
                p.constraint
                    .as_ref()
                    .map(|c| format!(" · composer.json: {c}"))
                    .unwrap_or_default()
            ));
            if !p.package.description.is_empty() {
                ui.label(&p.package.description);
            }
            if let Some(replacement) = &p.package.abandoned {
                ui.colored_label(
                    theme.warning,
                    if replacement.is_empty() {
                        crate::i18n::tr_static("Abandoned").to_string()
                    } else {
                        crate::i18n::tr_fmt(
                            "Abandoned: use {replacement}",
                            &[("replacement", &replacement)],
                        )
                    },
                );
            }
        }
        if let Some(d) = &self.details {
            if row.is_none() && !d.description.is_empty() {
                ui.label(&d.description);
            }
            ui.label(
                egui::RichText::new(crate::i18n::tr_fmt(
                    "Latest: {version}",
                    &[("version", &d.latest_stable().unwrap_or("—"))],
                ))
                .color(theme.text_dim),
            );
        } else if self.details_rx.is_some() {
            ui.label(
                egui::RichText::new(crate::i18n::tr_static("Loading from Packagist…"))
                    .color(theme.text_dim),
            );
        }
        if let Some(e) = &self.details_error {
            ui.label(egui::RichText::new(e).small().color(theme.text_dim));
        }
        ui.horizontal_wrapped(|ui| {
            let urls: Vec<(&str, String)> = [
                Some(("Packagist", composer::manifest::packagist_url(&name))),
                self.details
                    .as_ref()
                    .and_then(|d| d.homepage.clone())
                    .or_else(|| row.as_ref().and_then(|r| r.package.homepage.clone()))
                    .map(|u| ("Homepage", u)),
                self.details
                    .as_ref()
                    .and_then(|d| d.source.clone())
                    .or_else(|| row.as_ref().and_then(|r| r.package.source.clone()))
                    .map(|u| ("Source", u)),
            ]
            .into_iter()
            .flatten()
            .collect();
            for (label, url) in urls {
                if ui
                    .link(crate::i18n::tr(label))
                    .on_hover_text(&url)
                    .clicked()
                {
                    events.push(ComposerEvent::OpenUrl(url));
                }
            }
            let vendor = root.join("vendor").join(&name).join("composer.json");
            if vendor.is_file() && ui.link("vendor/…/composer.json").clicked() {
                events.push(ComposerEvent::OpenFile(vendor));
            }
        });
        ui.separator();
        match &row {
            Some(p) if p.dependency.is_direct() => {
                ui.horizontal(|ui| {
                    if ui
                        .button(crate::i18n::tr_static("Update"))
                        .on_hover_text(format!("composer update {name}"))
                        .clicked()
                    {
                        events.push(ComposerEvent::Run(ComposerAction::Update {
                            packages: vec![name.clone()],
                        }));
                    }
                    if ui
                        .button(
                            egui::RichText::new(crate::i18n::tr_static("Remove"))
                                .color(theme.error),
                        )
                        .on_hover_text(format!("composer remove {name}"))
                        .clicked()
                    {
                        events.push(ComposerEvent::Run(ComposerAction::Remove {
                            packages: vec![name.clone()],
                            dev: p.dependency.is_dev(),
                        }));
                    }
                });
            }
            Some(_) => {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_static(
                        "Transitive dependency (required by other packages)",
                    ))
                    .small()
                    .color(theme.text_dim),
                );
            }
            None => {}
        }
        // Require (add, or change the constraint of) the package.
        if !composer::manifest::is_platform_package(&name) {
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr_static("Version:"));
                let versions: Vec<String> = self
                    .details
                    .as_ref()
                    .map(|d| d.versions.iter().take(30).cloned().collect())
                    .unwrap_or_default();
                egui::ComboBox::from_id_salt("composer_require_version")
                    .selected_text(if self.require_version.is_empty() {
                        "latest".to_string()
                    } else {
                        self.require_version.clone()
                    })
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.require_version.is_empty(),
                                crate::i18n::tr_static("latest (Composer picks)"),
                            )
                            .clicked()
                        {
                            self.require_version.clear();
                        }
                        let mut seen = Vec::new();
                        for v in &versions {
                            for option in [recommended_constraint(v), Some(v.clone())]
                                .into_iter()
                                .flatten()
                            {
                                if seen.contains(&option) {
                                    continue;
                                }
                                if ui
                                    .selectable_label(self.require_version == option, &option)
                                    .clicked()
                                {
                                    self.require_version = option.clone();
                                }
                                seen.push(option);
                            }
                        }
                    })
                    .combo_named(crate::i18n::tr_static("Version constraint"));
                ui.checkbox(&mut self.require_dev, "--dev");
                let verb = if row.as_ref().is_some_and(|r| r.dependency.is_direct()) {
                    "Change version"
                } else {
                    "Require"
                };
                if ui.button(verb).on_hover_text("composer require").clicked() {
                    let spec = if self.require_version.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}:{}", self.require_version)
                    };
                    events.push(ComposerEvent::Run(ComposerAction::Require {
                        specs: vec![spec],
                        dev: self.require_dev,
                    }));
                }
            });
        }
        // Vulnerabilities of the selected package.
        if let Some(v) = self
            .audit
            .as_ref()
            .and_then(|r| {
                r.packages
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(&name))
            })
            .cloned()
        {
            ui.separator();
            ui.colored_label(
                theme.error,
                crate::i18n::tr_fmt(
                    if v.advisories.len() == 1 {
                        "{count} known vulnerability in {version}"
                    } else {
                        "{count} known vulnerabilities in {version}"
                    },
                    &[("count", &v.advisories.len()), ("version", &v.version)],
                ),
            );
            if let Some(fix) = &v.upgrade_to {
                let manifest = composer::ComposerJson::load(root).ok();
                if let Some(action) = v.upgrade_action(manifest.as_ref()) {
                    if ui
                        .button(crate::i18n::tr_fmt(
                            "Upgrade to {version}",
                            &[("version", &fix)],
                        ))
                        .on_hover_text(action.label())
                        .clicked()
                    {
                        events.push(ComposerEvent::Run(action));
                    }
                }
            }
            egui::ScrollArea::vertical()
                .id_salt("composer_vulns")
                .max_height(180.0)
                .show(ui, |ui| {
                    for a in &v.advisories {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    a.severity.clone().unwrap_or_else(|| "UNKNOWN".into()),
                                )
                                .small()
                                .color(theme.error),
                            );
                            let title = if a.title.is_empty() {
                                a.id.clone()
                            } else {
                                format!("{}: {}", a.id, a.title)
                            };
                            match &a.link {
                                Some(link) => {
                                    if ui
                                        .link(title)
                                        .on_hover_text(crate::i18n::tr_fmt(
                                            "Affected: {versions}",
                                            &[("versions", &a.affected)],
                                        ))
                                        .clicked()
                                    {
                                        events.push(ComposerEvent::OpenUrl(link.clone()));
                                    }
                                }
                                None => {
                                    ui.label(title);
                                }
                            }
                        });
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_links_and_install_button_emit_correct_ui_events_offline() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require":{"acme/tool":"^2"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("composer.lock"),
            r#"{"packages":[{
            "name":"acme/tool","version":"2.1.0","description":"Local fixture",
            "homepage":"https://example.test/home",
            "source":{"type":"git","url":"https://example.test/source.git"}
        }]}"#,
        )
        .unwrap();
        let mut panel = ComposerPanel {
            project: Some(dir.path().into()),
            selected: Some("acme/tool".into()),
            packages: composer::project_packages(dir.path()).unwrap(),
            settings: ComposerSettings {
                executable: ComposerChoice::Executable {
                    path: dir.path().join("fake-composer"),
                },
                ..Default::default()
            },
            trusted: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let theme = UiTheme::dark();
        let frame = |panel: &mut ComposerPanel, events| {
            let mut emitted = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(1200.0, 750.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    emitted = panel.ui(ui, &theme);
                },
            );
            let links: Vec<_> = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let label = node.label()?;
                    if !matches!(label, "Packagist" | "Homepage" | "Source" | "Install") {
                        return None;
                    }
                    let bounds = node.bounds()?;
                    Some((
                        label.to_string(),
                        egui::Pos2::new(
                            ((bounds.x0 + bounds.x1) / 2.0) as f32,
                            ((bounds.y0 + bounds.y1) / 2.0) as f32,
                        ),
                    ))
                })
                .collect();
            output.drop_without_applying_deltas();
            (emitted, links)
        };
        let click = |panel: &mut ComposerPanel, pos| {
            let mut emitted = Vec::new();
            for event in [
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ] {
                emitted.extend(frame(panel, vec![event]).0);
            }
            emitted
        };
        frame(&mut panel, vec![]);
        let (_, links) = frame(&mut panel, vec![]);
        for (label, event) in [
            (
                "Packagist",
                ComposerEvent::OpenUrl("https://packagist.org/packages/acme/tool".into()),
            ),
            (
                "Homepage",
                ComposerEvent::OpenUrl("https://example.test/home".into()),
            ),
            (
                "Source",
                ComposerEvent::OpenUrl("https://example.test/source".into()),
            ),
            ("Install", ComposerEvent::Run(ComposerAction::Install)),
        ] {
            let point = links
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("{label} is not a rendered control: {links:?}"))
                .1;
            assert_eq!(
                click(&mut panel, point),
                [event],
                "{label} at {point:?}; {links:?}"
            );
        }
        assert!(
            !dir.path().join("vendor").exists(),
            "the UI fixture never runs Composer"
        );
    }

    #[test]
    fn choosing_platform_package_discards_pending_other_package_links() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let mut panel = ComposerPanel {
            selected: Some("acme/tool".into()),
            details_rx: Some(rx),
            ..Default::default()
        };
        panel.select("php");
        assert!(panel.details_rx.is_none());
        assert!(panel.details.is_none());
        assert!(
            tx.send(Ok((PackagistPackage::default(), Freshness::Offline)))
                .is_err(),
            "a superseded lookup cannot publish stale links for php"
        );
    }

    #[test]
    fn untrusted_projects_never_start_composer_processes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("composer.json"), "{}").unwrap();
        std::fs::write(dir.path().join("composer.lock"), r#"{"packages": []}"#).unwrap();
        ComposerSettings {
            executable: ComposerChoice::Executable {
                path: dir.path().join("vendor/bin/composer"),
            },
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        let mut panel = ComposerPanel::default();
        panel.set_project(Some(dir.path()), None);
        assert!(panel.executable().is_some());
        assert!(panel.runnable().is_none());
        // No `composer outdated`, and the audit is OSV-only.
        assert!(panel.outdated_rx.is_none());
        panel.check_vulnerabilities();
        assert_eq!(
            panel.audit_status.as_deref(),
            Some("Checking composer.lock (OSV)…")
        );
        // Trusting the project starts the outdated check with that executable.
        panel.set_trusted(true);
        assert!(panel.outdated_rx.is_some());
        assert!(panel.runnable().is_some());
    }

    #[test]
    fn binds_to_a_project_and_lists_its_packages() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"psr/log": "^3"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("composer.lock"),
            r#"{"packages": [{"name": "psr/log", "version": "3.0.2"}]}"#,
        )
        .unwrap();
        let mut panel = ComposerPanel::default();
        panel.set_project(Some(dir.path()), None);
        assert_eq!(panel.project(), Some(dir.path()));
        let start = std::time::Instant::now();
        while panel.packages_rx.is_some() && start.elapsed() < std::time::Duration::from_secs(10) {
            panel.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(panel.packages.len(), 1);
        assert_eq!(panel.packages[0].package.version, "3.0.2");
        // Settings changes persist per project.
        panel.settings.check_vulnerabilities = false;
        panel.save_settings();
        assert!(!ComposerSettings::load(dir.path()).check_vulnerabilities);
        // A changed lock is picked up.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            dir.path().join("composer.lock"),
            r#"{"packages": [{"name": "psr/log", "version": "3.0.3"}]}"#,
        )
        .unwrap();
        panel.refresh_if_changed();
        assert!(panel.packages_rx.is_some());
    }
}
