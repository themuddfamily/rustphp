//! Profiler tool window: cProfile statistics with callers / callees.

use std::path::{Path, PathBuf};

use egui::Sense;
use rustphp_run::{ProfileReport, ProfileRun};

use crate::theme::UiTheme;
mod metrics;
mod views;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileView {
    #[default]
    Statistics,
    CallTree,
    CallGraph,
    FlameGraph,
    Comparison,
}
enum FileResult {
    Imported(ProfileReport, bool),
    Saved(PathBuf),
    Failed(String),
}

pub enum ProfilerEvent {
    Navigate(PathBuf, usize),
    FetchRemote { interpreter: String, path: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Name,
    TotTime,
    CumTime,
    Calls,
    OwnMemory,
    TotalMemory,
    PeakMemory,
}

fn memory_label(bytes: Option<i64>) -> String {
    bytes.map_or_else(|| "—".into(), |bytes| format!("{bytes} B"))
}

pub struct ProfilerPanel {
    pub options: rustphp_run::profile::ProfileOptions,
    pub python: Option<PathBuf>,
    view: ProfileView,
    baseline: Option<ProfileReport>,
    file_path: String,
    remote_path: String,
    remote_interpreter: String,
    remote_request: Option<(String, String)>,
    snapshot_server: Option<String>,
    snapshot_server_root: Option<PathBuf>,
    file_rx: Option<std::sync::mpsc::Receiver<FileResult>>,
    graph_zoom: f32,
    graph_root: Option<usize>,
    metric_key: Option<String>,
    metric_inclusive: bool,
    descending: bool,
    accessibility_blocked: bool,
    pub run: Option<ProfileRun>,
    pub report: Option<ProfileReport>,
    pub log: Vec<(String, bool)>,
    pub sort: SortBy,
    pub project_only: bool,
    pub selected: Option<usize>,
    pub filter: String,
    pub show_log: bool,
}

impl Default for ProfilerPanel {
    fn default() -> Self {
        Self {
            options: Default::default(),
            python: None,
            view: Default::default(),
            baseline: None,
            file_path: String::new(),
            remote_path: String::new(),
            remote_interpreter: String::new(),
            remote_request: None,
            snapshot_server: None,
            snapshot_server_root: None,
            file_rx: None,
            graph_zoom: 1.0,
            graph_root: None,
            metric_key: None,
            metric_inclusive: false,
            descending: true,
            accessibility_blocked: false,
            run: None,
            report: None,
            log: Vec::new(),
            sort: SortBy::TotTime,
            project_only: true,
            selected: None,
            filter: String::new(),
            show_log: false,
        }
    }
}

impl ProfilerPanel {
    /// The selected server is valid only for the project where it was chosen.
    pub(crate) fn php_snapshot_server(&self, root: &Path) -> Option<&str> {
        (self.snapshot_server_root.as_deref() == Some(root))
            .then_some(self.snapshot_server.as_deref())
            .flatten()
    }

    fn available_php_snapshot_servers(&mut self, root: &Path) -> Vec<String> {
        if self.snapshot_server_root.as_deref() != Some(root) {
            self.snapshot_server = None;
            self.snapshot_server_root = Some(root.to_path_buf());
        }
        let servers: Vec<String> = rustphp_project::php::PhpProjectSettings::load(root)
            .servers
            .iter()
            .filter(|server| !server.path_mappings(root).is_empty())
            .map(|server| server.name.clone())
            .collect();
        if self
            .snapshot_server
            .as_ref()
            .is_some_and(|name| !servers.contains(name))
        {
            self.snapshot_server = None;
        }
        servers
    }

    /// Chooses the PHP server whose mappings translate the next opened
    /// snapshot (the "PHP snapshot server" combo); `None` leaves paths as
    /// recorded. Unknown names are dropped like a removed server.
    #[cfg(test)]
    pub(crate) fn select_php_snapshot_server(&mut self, root: &Path, name: Option<&str>) {
        let servers = self.available_php_snapshot_servers(root);
        self.snapshot_server = name
            .filter(|name| servers.iter().any(|server| server == name))
            .map(str::to_string);
    }

    pub(crate) fn set_accessibility_owner(&mut self, available: bool) {
        self.accessibility_blocked = !available;
    }

    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.is_running())
    }

    /// Stops the running process (■ Stop here, Ctrl+F2, the toolbar ■).
    pub fn stop(&mut self) {
        if let Some(r) = &mut self.run {
            r.stop();
        }
    }

    pub fn start(&mut self, run: ProfileRun) {
        self.graph_root = None;
        self.log.clear();
        self.log.push((format!("$ {}", run.command_line), false));
        self.report = None;
        self.selected = None;
        self.show_log = true;
        self.run = Some(run);
    }

    /// Shows a report loaded elsewhere (an Xdebug snapshot).
    pub fn show_report(&mut self, report: ProfileReport, message: String) {
        self.log.push((message, false));
        if let Some(path) = &report.raw_file {
            self.file_path = path.display().to_string();
        }
        // Symbol-only formats have no project files to filter by.
        if report.engine.starts_with("xhprof") || report.engine == "spx" {
            self.project_only = false;
        }
        self.graph_root = None;
        self.selected = None;
        self.show_log = false;
        self.report = Some(report);
    }

    pub fn poll(&mut self) -> bool {
        let changed = self.poll_files();
        let Some(run) = &mut self.run else {
            return changed;
        };
        let lines = run.poll();
        let mut changed = changed || !lines.is_empty();
        self.log.extend(lines);
        if !run.is_running() {
            // (An error is in `lines` already.)
            if let Some(r) = run.report() {
                self.report = Some(r.clone());
                self.show_log = false;
            }
            self.run = None;
            changed = true;
        }
        changed
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        mono: egui::FontId,
        root: &Path,
    ) -> Vec<ProfilerEvent> {
        let mut events = Vec::new();
        self.file_controls(ui, root);
        if let Some((interpreter, path)) = self.remote_request.take() {
            events.push(ProfilerEvent::FetchRemote { interpreter, path });
        }
        ui.horizontal(|ui| {
            if self.is_running() {
                ui.label(egui::RichText::new(crate::i18n::tr_static("Profiling…")).color(theme.warning));
                if ui
                    .button(egui::RichText::new(crate::i18n::tr_static("■ Stop")).color(theme.error))
                    .clicked()
                {
                    self.stop();
                }
                if ui.button(crate::i18n::tr_static("Finish and collect")).on_hover_text(crate::i18n::tr_static("Interrupt the program and save its profile, including long-running servers")).clicked(){if let Some(run)=&mut self.run{run.finish_and_collect();}}
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            } else if let Some(r) = &self.report {
                if !r.has_timing() {
                    ui.label(crate::i18n::tr_static("Timing was not recorded"));
                } else {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_fmt(
                        "{functions} functions, {count} {unit}, {seconds}s ({metric})",
                        &[("functions", &r.functions.len()), ("count", &r.total_calls),
                        ("unit", &crate::i18n::tr_static(if r.sampling { "weighted samples" } else { "calls" })),
                        ("seconds", &format!("{:.3}", r.total_time)),
                        ("metric", &crate::i18n::tr_static(match r.effective_time_metric() {
                            rustphp_run::profile::TimeMetric::Cpu => "CPU time",
                            rustphp_run::profile::TimeMetric::Idle => "Idle time",
                            _ => "Wall time",
                        }))],
                    ))
                    .strong(),
                );
                }
            } else {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_static(empty_profile_hint()))
                        .color(theme.text_dim),
                );
            }
            ui.separator();
            for (label, s) in [
                ("Name",SortBy::Name),
                ("Own time", SortBy::TotTime),
                ("Total time", SortBy::CumTime),
                ("Calls", SortBy::Calls),
            ] {
                if self.metric_key.is_some() && !matches!(s, SortBy::Name | SortBy::Calls) { continue; }
                let enabled = self.report.as_ref().is_none_or(|r| r.has_timing()) || matches!(s, SortBy::Name | SortBy::Calls);
                if ui.add_enabled(enabled, egui::Button::selectable(self.sort == s, crate::i18n::tr_static(label))).clicked() {
                    self.sort = s;
                }
            }
            if self.metric_key.is_none() && self.report.as_ref().is_some_and(|report| report.functions.iter().any(|f| f.own_memory_bytes.is_some() || f.total_memory_bytes.is_some())) {
                for (label, sort) in [("Own memory", SortBy::OwnMemory), ("Total memory", SortBy::TotalMemory)] {
                    if ui.selectable_label(self.sort == sort, crate::i18n::tr_static(label)).clicked() {
                        self.sort = sort;
                    }
                }
            }
            if self.metric_key.is_none() && self
                .report
                .as_ref()
                .is_some_and(|report| report.functions.iter().any(|f| f.peak_memory_bytes.is_some()))
                && ui
                    .selectable_label(self.sort == SortBy::PeakMemory, crate::i18n::tr_static("Peak memory"))
                    .clicked()
            {
                self.sort = SortBy::PeakMemory;
            }
            ui.checkbox(&mut self.project_only, crate::i18n::tr_static("Project code only"));
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(crate::i18n::tr_static("Filter"))
                    .desired_width(140.0),
            );
            ui.toggle_value(&mut self.show_log, crate::i18n::tr_static("Output"));
            ui.checkbox(&mut self.descending,crate::i18n::tr_static("Descending"));
        });
        let source = self
            .report
            .as_ref()
            .and_then(|report| self.selected.and_then(|index| report.functions.get(index)))
            .filter(|function| !function.is_builtin())
            .map(|function| (PathBuf::from(&function.file), function.line));
        if ui
            .add_enabled(
                !self.accessibility_blocked && source.is_some(),
                egui::Button::new(crate::i18n::tr_static("Open selected source")),
            )
            .clicked()
        {
            if let Some((path, line)) = source {
                events.push(ProfilerEvent::Navigate(path, line));
            }
        }
        ui.separator();
        if self.show_log || self.report.is_none() {
            egui::ScrollArea::vertical()
                .id_salt("profile_log")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .max_height(if self.report.is_some() {
                    100.0
                } else {
                    f32::INFINITY
                })
                .show(ui, |ui| {
                    for (line, err) in &self.log {
                        ui.label(egui::RichText::new(line).font(mono.clone()).color(if *err {
                            theme.error
                        } else {
                            theme.text
                        }));
                    }
                });
            if self.report.is_some() {
                ui.separator();
            }
        }
        let Some(r) = self.report.clone() else {
            return events;
        };
        let metric_comparison = self.baseline.as_ref().is_some_and(|baseline| {
            r.metrics.iter().any(|a| {
                baseline
                    .metrics
                    .iter()
                    .any(|b| a.key == b.key && a.unit == b.unit)
            })
        });
        if (!r.has_timing() || !r.has_callgraph())
            && !(self.view == ProfileView::Comparison && metric_comparison)
        {
            self.view = ProfileView::Statistics;
        }
        if r.flat {
            ui.label(crate::i18n::tr_static(
                "SPX flat reports may include only the highest-ranked functions.",
            ));
        }
        ui.horizontal_wrapped(|ui| {
            for (label, view) in [
                ("Statistics", ProfileView::Statistics),
                ("Call Tree", ProfileView::CallTree),
                ("Call Graph", ProfileView::CallGraph),
                ("Flame graph (aggregate)", ProfileView::FlameGraph),
                ("Compare", ProfileView::Comparison),
            ] {
                let enabled = view == ProfileView::Statistics
                    || r.has_timing() && r.has_callgraph()
                    || view == ProfileView::Comparison && metric_comparison;
                let response = ui
                    .add_enabled_ui(enabled, |ui| {
                        ui.selectable_value(&mut self.view, view, crate::i18n::tr_static(label));
                    })
                    .response;
                if !enabled {
                    response.on_disabled_hover_text(crate::i18n::tr_static(
                        "Unavailable for this report",
                    ));
                }
            }
        });
        if !r.threads.is_empty() {
            ui.collapsing(crate::i18n::tr_static("Threads"), |ui| {
                for thread in &r.threads {
                    ui.label(crate::i18n::tr_fmt(
                        "{id} · {name} · {seconds}s · {schedules} schedules",
                        &[
                            ("id", &thread.id),
                            ("name", &thread.name),
                            ("seconds", &format!("{:.6}", thread.total_time)),
                            ("schedules", &thread.schedules),
                        ],
                    ));
                }
            });
        }
        if self.view != ProfileView::Statistics {
            self.views_ui(ui, theme, &r, root, &mut events);
            return events;
        }
        if self.metric_stats_ui(ui, &r, root, &mut events) {
            return events;
        }
        let mut order: Vec<usize> = match self.sort {
            SortBy::Name => {
                let mut values: Vec<_> = (0..r.functions.len()).collect();
                values.sort_by_key(|index| r.functions[*index].display_name());
                values.reverse();
                values
            }
            SortBy::TotTime => r.sorted_by_tottime(),
            SortBy::CumTime => r.sorted_by_cumtime(),
            SortBy::Calls => {
                let mut v: Vec<usize> = (0..r.functions.len()).collect();
                v.sort_by(|a, b| r.functions[*b].ncalls.cmp(&r.functions[*a].ncalls));
                v
            }
            SortBy::OwnMemory | SortBy::TotalMemory | SortBy::PeakMemory => {
                let mut v: Vec<usize> = (0..r.functions.len()).collect();
                let memory = |index: usize| {
                    let f = &r.functions[index];
                    match self.sort {
                        SortBy::OwnMemory => f.own_memory_bytes,
                        SortBy::TotalMemory => f.total_memory_bytes,
                        _ => f.peak_memory_bytes,
                    }
                };
                v.sort_by_key(|index| std::cmp::Reverse(memory(*index)));
                v
            }
        };
        if !self.descending {
            order.reverse();
        }
        if self.project_only {
            let proj = r.project_functions(root);
            order.retain(|i| proj.contains(i));
        }
        let filter = self.filter.trim().to_lowercase();
        if !filter.is_empty() {
            order.retain(|i| {
                r.functions[*i]
                    .display_name()
                    .to_lowercase()
                    .contains(&filter)
            });
        }
        // Callers / callees of the selection in a bottom pane.
        if let Some(sel) = self.selected.filter(|s| *s < r.functions.len()) {
            egui::Panel::bottom("profile_calls")
                .resizable(true)
                .default_size(140.0)
                .show(ui, |ui| {
                    let f = &r.functions[sel];
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_fmt(
                            "{function} — callers / callees",
                            &[("function", &f.display_name())],
                        ))
                        .strong(),
                    );
                    ui.columns(2, |cols| {
                        for (col, (title, list)) in [
                            ("Callers", r.callers_of(sel)),
                            ("Callees", r.callees_of(sel)),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let ui = &mut cols[col];
                            ui.label(
                                egui::RichText::new(crate::i18n::tr_static(title))
                                    .color(theme.text_dim),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt(("profile_calls", col))
                                .max_height(100.0)
                                .show(ui, |ui| {
                                    for (idx, calls) in list {
                                        let g = &r.functions[idx];
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(format!(
                                                        "{} ×{}",
                                                        g.display_name(),
                                                        calls
                                                    ))
                                                    .color(theme.text),
                                                )
                                                .sense(Sense::click()),
                                            )
                                            .clicked()
                                        {
                                            self.selected = Some(idx);
                                        }
                                    }
                                });
                        }
                    });
                });
        }
        let has_memory = r
            .functions
            .iter()
            .any(|f| f.own_memory_bytes.is_some() || f.total_memory_bytes.is_some());
        let has_peak_memory = r.functions.iter().any(|f| f.peak_memory_bytes.is_some());
        egui::ScrollArea::both()
            .id_salt("profile_table")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("profile_grid")
                    .num_columns(
                        6 + if has_memory { 2 } else { 0 } + if has_peak_memory { 1 } else { 0 },
                    )
                    .striped(true)
                    .spacing([14.0, 3.0])
                    .show(ui, |ui| {
                        for h in [
                            "Function",
                            if r.sampling { "Samples" } else { "Calls" },
                            "Own time",
                            "Own/call",
                            "Total time",
                            "Total/call",
                        ] {
                            ui.label(egui::RichText::new(crate::i18n::tr_static(h)).strong());
                        }
                        if has_memory {
                            ui.label(
                                egui::RichText::new(crate::i18n::tr_static("Own memory")).strong(),
                            );
                            ui.label(
                                egui::RichText::new(crate::i18n::tr_static("Total memory"))
                                    .strong(),
                            );
                        }
                        if has_peak_memory {
                            ui.label(
                                egui::RichText::new(crate::i18n::tr_static("Peak memory")).strong(),
                            );
                        }
                        ui.end_row();
                        for i in order {
                            let f = &r.functions[i];
                            let selected = self.selected == Some(i);
                            let name = egui::RichText::new(f.display_name()).color(if selected {
                                theme.accent
                            } else {
                                theme.text
                            });
                            let resp = ui.add(egui::Label::new(name).sense(Sense::click()));
                            if resp.clicked() {
                                self.selected = Some(i);
                            }
                            if resp.double_clicked() && !f.is_builtin() {
                                events
                                    .push(ProfilerEvent::Navigate(PathBuf::from(&f.file), f.line));
                            }
                            ui.label(if f.ncalls == f.primitive_calls {
                                f.ncalls.to_string()
                            } else {
                                format!("{}/{}", f.ncalls, f.primitive_calls)
                            });
                            ui.label(format!("{:.4}", f.tottime));
                            ui.label(format!("{:.6}", f.per_call()));
                            ui.label(format!("{:.4}", f.cumtime));
                            ui.label(format!("{:.6}", f.cum_per_call()));
                            if has_memory {
                                ui.label(memory_label(f.own_memory_bytes));
                                ui.label(memory_label(f.total_memory_bytes));
                            }
                            if has_peak_memory {
                                ui.label(memory_label(f.peak_memory_bytes));
                            }
                            ui.end_row();
                        }
                    });
            });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_xhprof_without_source_paths_shows_functions_by_default() {
        let mut panel = ProfilerPanel::default();
        let (tx, rx) = std::sync::mpsc::channel();
        panel.file_rx = Some(rx);
        tx.send(FileResult::Imported(
            ProfileReport {
                engine: "xhprof".into(),
                functions: vec![rustphp_run::FunctionStats {
                    file: "~".into(),
                    name: "main()".into(),
                    peak_memory_bytes: Some(0),
                    ..Default::default()
                }],
                ..Default::default()
            },
            false,
        ))
        .unwrap();
        assert!(panel.poll_files());
        assert!(!panel.project_only);
        assert_eq!(
            panel.report.as_ref().unwrap().functions[0].peak_memory_bytes,
            Some(0)
        );
    }

    #[test]
    fn snapshot_server_selection_is_project_scoped_and_tracks_configured_mappings() {
        use rustphp_project::php::{PhpProjectSettings, PhpServer};

        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut settings = PhpProjectSettings::load(first.path());
        for name in ["staging", "production"] {
            settings.servers.push(PhpServer {
                name: name.into(),
                use_path_mappings: true,
                mappings: vec![("$PROJECT_DIR$".into(), "/srv/app".into())],
                ..Default::default()
            });
        }
        settings.save(first.path()).unwrap();
        let mut panel = ProfilerPanel::default();
        assert_eq!(
            panel.available_php_snapshot_servers(first.path()),
            ["staging".to_string(), "production".to_string()]
        );
        assert_eq!(panel.php_snapshot_server(first.path()), None);
        panel.snapshot_server = Some("production".into());
        assert_eq!(panel.php_snapshot_server(first.path()), Some("production"));
        assert_eq!(panel.php_snapshot_server(second.path()), None);
        assert!(panel
            .available_php_snapshot_servers(second.path())
            .is_empty());
        assert_eq!(panel.snapshot_server, None);
        assert_eq!(panel.php_snapshot_server(first.path()), None);
        settings.servers.remove(0);
        settings.save(first.path()).unwrap();
        assert_eq!(
            panel.available_php_snapshot_servers(first.path()),
            ["production".to_string()]
        );
        panel.snapshot_server = Some("production".into());
        settings.servers.clear();
        settings.save(first.path()).unwrap();
        assert!(panel
            .available_php_snapshot_servers(first.path())
            .is_empty());
        assert_eq!(panel.snapshot_server, None);
    }

    #[test]
    fn remote_xdebug_request_is_emitted_once_with_the_selected_interpreter() {
        let root = tempfile::tempdir().unwrap();
        let mut panel = ProfilerPanel {
            remote_request: Some(("docker-php".into(), "/tmp/cachegrind.out.17".into())),
            ..Default::default()
        };
        let context = egui::Context::default();
        let mut events = Vec::new();
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            events = panel.ui(
                ui,
                &UiTheme::dark(),
                egui::FontId::monospace(12.0),
                root.path(),
            );
        });
        output.drop_without_applying_deltas();
        assert!(
            matches!(events.as_slice(), [ProfilerEvent::FetchRemote { interpreter, path }]
            if interpreter == "docker-php" && path == "/tmp/cachegrind.out.17")
        );
        assert!(panel.remote_request.is_none());
    }

    #[test]
    fn memory_cells_distinguish_missing_zero_and_signed_deltas() {
        assert_eq!(memory_label(None), "—");
        assert_eq!(memory_label(Some(0)), "0 B");
        assert_eq!(memory_label(Some(-2048)), "-2048 B");
        assert_eq!(memory_label(Some(8192)), "8192 B");
    }

    /// QA: only the panel's own ■ stopped "Profile"; Ctrl+F2 and the
    /// toolbar ■ now call [`ProfilerPanel::stop`] too.
    #[test]
    fn stop_ends_a_profile_run_with_one_message() {
        // Declared before the console/process so it is removed after them
        // (they write into the directory until they stop).
        let temporary = tempfile::Builder::new()
            .prefix("rustphp-profiler-stop-")
            .tempdir()
            .unwrap();
        let dir = temporary.path().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("loop.py"),
            "import time\nprint('tick', flush=True)\nwhile True:\n    time.sleep(0.05)\n",
        )
        .unwrap();
        let mut cfg = rustphp_project::RunConfig::for_script(&dir.join("loop.py"));
        cfg.interpreter = Some("python3".into());
        let mut panel = ProfilerPanel::default();
        let Ok(run) = rustphp_run::run_with_profiler(1, &cfg, None, &dir) else {
            eprintln!("python3 not available; skipping");
            return;
        };
        panel.start(run);
        let wait = |panel: &mut ProfilerPanel, done: &dyn Fn(&ProfilerPanel) -> bool| {
            let start = std::time::Instant::now();
            while !done(panel) && start.elapsed() < std::time::Duration::from_secs(30) {
                panel.poll();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        wait(&mut panel, &|p| {
            p.log.iter().any(|(l, _)| l == "tick") || !p.is_running()
        });
        if !panel.log.iter().any(|(l, _)| l == "tick") {
            eprintln!("python3 not available; skipping: {:?}", panel.log);
            return;
        }
        assert!(panel.is_running(), "{:?}", panel.log);
        panel.stop();
        wait(&mut panel, &|p| !p.is_running());
        assert!(!panel.is_running());
        let stopped = panel
            .log
            .iter()
            .filter(|(l, err)| *err && l.contains("stopped before"))
            .count();
        assert_eq!(stopped, 1, "{:?}", panel.log);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn empty_profile_hint() -> &'static str {
    #[cfg(feature = "python")]
    {
        "Run → Profile to collect Python or Xdebug statistics, or open a PHP snapshot."
    }
    #[cfg(not(feature = "python"))]
    {
        "Run → Profile to collect Xdebug statistics, or open an XHProf or SPX snapshot."
    }
}

#[cfg(test)]
mod localized_empty_profile_tests {
    #[test]
    fn empty_state_describes_available_profile_sources() {
        let hint = super::empty_profile_hint();
        assert!(hint.contains("Xdebug"));
        #[cfg(not(feature = "python"))]
        {
            assert!(!hint.contains("Python") && !hint.contains("cProfile"));
            assert!(hint.contains("XHProf") && hint.contains("SPX"));
        }
        #[cfg(feature = "python")]
        assert!(hint.contains("Python"));
    }
}
