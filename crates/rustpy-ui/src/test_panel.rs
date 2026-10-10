//! Test Runner tool window (roadmap §3.4): tree of tests with live results,
//! failure details with navigation, rerun / rerun failed, captured output.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{Color32, Sense, Vec2};
use rustpy_test::{discover_file_in, discover_project, parse_failure_location, Framework, Outcome, Summary, TestEvent, TestItem, TestKind, TestResult, TestRun};

use crate::theme::UiTheme;

pub enum TestPanelEvent {
    Navigate(PathBuf, usize),
    Status(String),
}

#[derive(Clone)]
struct Node {
    id: String,
    name: String,
    kind: TestKind,
    path: Option<PathBuf>,
    line: Option<usize>,
    children: Vec<Node>,
}

impl Node {
    fn from_item(it: &TestItem) -> Self {
        Node { id: it.id.clone(), name: it.name.clone(), kind: it.kind, path: Some(it.path.clone()), line: Some(it.line), children: it.children.iter().map(Node::from_item).collect() }
    }
}

/// `(framework, interpreter, project root, targets, extra args)` of the last run.
type LastRun = (Framework, PathBuf, PathBuf, Vec<String>, Vec<String>);

#[derive(Default)]
pub struct TestPanel {
    run: Option<TestRun>,
    tree: Vec<Node>,
    results: HashMap<String, TestResult>,
    started: HashSet<String>,
    output: Vec<(String, bool)>,
    summary: Option<Summary>,
    error: Option<String>,
    selected: Option<String>,
    hide_passed: bool,
    show_output: bool,
    collapsed: HashSet<String>,
    last: Option<LastRun>,
    pub next_id: u64,
    total_planned: usize,
}

impl TestPanel {
    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.is_running())
    }

    pub fn has_run(&self) -> bool {
        self.last.is_some()
    }

    /// Starts a test run for `targets` (node ids / paths; empty = whole project).
    pub fn start(&mut self, framework: Framework, interpreter: &Path, root: &Path, targets: Vec<String>, extra_args: Vec<String>) -> Result<(), String> {
        if let Some(r) = &mut self.run {
            r.stop();
        }
        self.results.clear();
        self.started.clear();
        self.output.clear();
        self.summary = None;
        self.error = None;
        self.selected = None;
        self.tree = Vec::new();
        if targets.is_empty() {
            self.tree = discover_project(root).iter().map(Node::from_item).collect();
        } else {
            for t in &targets {
                let (file_part, _) = t.split_once("::").unwrap_or((t.as_str(), ""));
                let path = if Path::new(file_part).is_absolute() { PathBuf::from(file_part) } else { root.join(file_part) };
                if path.is_dir() {
                    for it in discover_project(&path) {
                        self.tree.push(Node::from_item(&it));
                    }
                } else if let Ok(text) = std::fs::read_to_string(&path) {
                    for it in discover_file_in(root, &path, &text) {
                        let mut node = Node::from_item(&it);
                        if t.contains("::") {
                            // Narrow to the selected class / function.
                            node.children.retain(|c| t.starts_with(&c.id) || c.id.starts_with(t.as_str()));
                            for c in &mut node.children {
                                c.children.retain(|g| t.starts_with(&g.id) || g.id.starts_with(t.as_str()));
                            }
                        }
                        self.tree.push(node);
                    }
                }
            }
        }
        self.total_planned = self.tree.iter().map(count_leaves).sum();
        self.next_id += 1;
        match TestRun::start(self.next_id, framework, interpreter, root, &targets, &extra_args, &[]) {
            Ok(run) => {
                self.output.push((format!("$ {}", run.command_line), false));
                self.run = Some(run);
                self.last = Some((framework, interpreter.to_path_buf(), root.to_path_buf(), targets, extra_args));
                Ok(())
            }
            Err(e) => {
                self.error = Some(e.to_string());
                Err(e.to_string())
            }
        }
    }

    pub fn rerun(&mut self) -> Result<(), String> {
        let Some((fw, interp, root, targets, args)) = self.last.clone() else { return Err("No previous test run".into()) };
        self.start(fw, &interp, &root, targets, args)
    }

    pub fn rerun_failed(&mut self) -> Result<(), String> {
        let Some((fw, interp, root, _, args)) = self.last.clone() else { return Err("No previous test run".into()) };
        let failed: Vec<String> = self.results.values().filter(|r| r.outcome.is_problem()).map(|r| r.id.clone()).filter(|id| id.contains("::")).map(|id| id.split('[').next().unwrap_or(&id).to_string()).collect::<HashSet<_>>().into_iter().collect();
        if failed.is_empty() {
            return Err("No failed tests to rerun".into());
        }
        self.start(fw, &interp, &root, failed, args)
    }

    pub fn stop(&mut self) {
        if let Some(r) = &mut self.run {
            r.stop();
        }
    }

    /// Drains runner events; returns true when something changed.
    pub fn poll(&mut self) -> bool {
        let Some(run) = &mut self.run else { return false };
        let events = run.poll();
        self.apply(events)
    }

    /// Applies runner events; returns true when there were any.
    fn apply(&mut self, events: Vec<TestEvent>) -> bool {
        if events.is_empty() {
            return false;
        }
        for ev in events {
            match ev {
                TestEvent::Collected { id, name, path, line } => {
                    if find_node(&self.tree, &id).is_none() {
                        self.insert_collected(id, name, path, line);
                    }
                }
                TestEvent::Started(id) => {
                    self.started.insert(id);
                }
                TestEvent::Result(r) => {
                    if find_node(&self.tree, &r.id).is_none() {
                        self.insert_collected(r.id.clone(), r.id.rsplit("::").next().unwrap_or(&r.id).to_string(), None, None);
                    }
                    // Keep the worst outcome for duplicated ids (teardown errors).
                    let replace = match self.results.get(&r.id) {
                        Some(prev) => r.outcome.is_problem() || !prev.outcome.is_problem(),
                        None => true,
                    };
                    if replace {
                        if self.selected.is_none() && r.outcome.is_problem() {
                            self.selected = Some(r.id.clone());
                        }
                        self.results.insert(r.id.clone(), r);
                    }
                }
                TestEvent::Output(line, err) => self.output.push((line, err)),
                TestEvent::Done(s) => {
                    // Nothing ran ("ERROR: not found", nothing collected): the output says why.
                    if !s.is_success() && s.total() == 0 {
                        self.show_output = true;
                    }
                    self.summary = Some(s);
                }
                TestEvent::Failed(e) => self.error = Some(e),
                TestEvent::Exited(_) => {}
            }
        }
        true
    }

    fn insert_collected(&mut self, id: String, name: String, path: Option<PathBuf>, line: Option<usize>) {
        // Attach parametrized ids / unknown tests under the closest parent by prefix.
        let base = id.split('[').next().unwrap_or(&id).to_string();
        let parent_id = if base != id { Some(base.clone()) } else { base.rsplit_once("::").map(|(p, _)| p.to_string()) };
        let node = Node { id: id.clone(), name, kind: TestKind::Function, path, line, children: Vec::new() };
        if let Some(pid) = parent_id {
            if let Some(parent) = find_node_mut(&mut self.tree, &pid) {
                parent.children.push(node);
                return;
            }
        }
        let file = id.split("::").next().unwrap_or(&id).to_string();
        if let Some(parent) = find_node_mut(&mut self.tree, &file) {
            parent.children.push(node);
        } else {
            self.tree.push(Node { id: file.clone(), name: file, kind: TestKind::Module, path: None, line: None, children: vec![node] });
        }
    }

    fn status_of(&self, node: &Node) -> Status {
        if node.children.is_empty() {
            if let Some(r) = self.results.get(&node.id) {
                return match r.outcome {
                    Outcome::Passed => Status::Passed,
                    Outcome::Failed => Status::Failed,
                    Outcome::Error => Status::Error,
                    Outcome::Skipped => Status::Skipped,
                };
            }
            // A parametrized function is a parent in results space.
            let prefix = format!("{}[", node.id);
            let mut st = Status::NotRun;
            for r in self.results.values().filter(|r| r.id.starts_with(&prefix)) {
                st = st.merge(match r.outcome {
                    Outcome::Passed => Status::Passed,
                    Outcome::Failed => Status::Failed,
                    Outcome::Error => Status::Error,
                    Outcome::Skipped => Status::Skipped,
                });
            }
            if st == Status::NotRun && self.started.contains(&node.id) {
                return Status::Running;
            }
            return st;
        }
        let mut st = Status::NotRun;
        for c in &node.children {
            st = st.merge(self.status_of(c));
        }
        st
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId) -> Vec<TestPanelEvent> {
        let mut events = Vec::new();
        let running = self.is_running();
        ui.horizontal(|ui| {
            if ui.add_enabled(!running && self.last.is_some(), egui::Button::new("▶ Rerun")).on_hover_text("Rerun all tests of the last run").clicked() {
                if let Err(e) = self.rerun() {
                    events.push(TestPanelEvent::Status(e));
                }
            }
            if ui.add_enabled(!running && self.results.values().any(|r| r.outcome.is_problem()), egui::Button::new("↻ Rerun Failed")).clicked() {
                if let Err(e) = self.rerun_failed() {
                    events.push(TestPanelEvent::Status(e));
                }
            }
            if ui.add_enabled(running, egui::Button::new(egui::RichText::new("■ Stop").color(theme.error))).clicked() {
                self.stop();
            }
            ui.separator();
            ui.toggle_value(&mut self.hide_passed, "Hide passed");
            ui.toggle_value(&mut self.show_output, "Output");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = self.summary_text(theme);
                ui.label(egui::RichText::new(text).color(color).strong());
                if let Some(run) = &self.run {
                    ui.label(egui::RichText::new(format!("{} · {:.1}s", run.framework.label(), run.elapsed().as_secs_f32())).color(theme.text_dim));
                }
            });
        });
        // Progress bar.
        let done = self.results.len();
        let planned = self.total_planned.max(done).max(1);
        let frac = if self.summary.is_some() { 1.0 } else { done as f32 / planned as f32 };
        let bar_color = if self.has_problems() { theme.error } else { theme.success };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, theme.hover_bg);
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, 4.0)), 0.0, bar_color);
        if let Some(e) = &self.error {
            ui.label(egui::RichText::new(e).color(theme.error));
        }
        ui.separator();
        if self.show_output {
            egui::Panel::bottom("tests_output").resizable(true).default_size(140.0).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("tests_output_scroll").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                    for (line, err) in &self.output {
                        ui.label(egui::RichText::new(line).font(mono.clone()).color(if *err { theme.error } else { theme.text }));
                    }
                });
            });
        }
        egui::Panel::left("tests_tree").resizable(true).default_size(380.0).min_size(200.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("tests_tree_scroll").auto_shrink([false, false]).show(ui, |ui| {
                let tree = self.tree.clone();
                if tree.is_empty() {
                    ui.label(egui::RichText::new(if running { "Collecting tests…" } else { "No tests. Right-click a test file or use Run → Run All Tests." }).color(theme.text_dim));
                }
                for n in &tree {
                    self.node_ui(ui, theme, n, 0, &mut events);
                }
            });
        });
        // Details of the selected test.
        egui::ScrollArea::vertical().id_salt("tests_details").auto_shrink([false, false]).show(ui, |ui| {
            let Some(id) = self.selected.clone() else {
                ui.label(egui::RichText::new("Select a test to see its output").color(theme.text_dim));
                return;
            };
            ui.label(egui::RichText::new(&id).color(theme.text).strong());
            match self.results.get(&id).cloned() {
                Some(r) => {
                    let (label, color) = outcome_style(r.outcome, theme);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(label).color(color).strong());
                        ui.label(egui::RichText::new(format!("{:.3}s", r.duration)).color(theme.text_dim));
                        if r.xfail {
                            ui.label(egui::RichText::new("xfail").color(theme.text_dim));
                        }
                        let root = self.last.as_ref().map(|l| l.2.clone()).unwrap_or_default();
                        if let Some((p, l)) = parse_failure_location(&r.traceback, &root) {
                            if ui.small_button("Jump to failure").clicked() {
                                events.push(TestPanelEvent::Navigate(p, l));
                            }
                        }
                    });
                    if !r.message.is_empty() {
                        ui.label(egui::RichText::new(&r.message).font(mono.clone()).color(if r.outcome.is_problem() { theme.error } else { theme.text }));
                    }
                    if !r.traceback.is_empty() {
                        ui.separator();
                        let root = self.last.as_ref().map(|l| l.2.clone()).unwrap_or_default();
                        for line in r.traceback.lines() {
                            let trimmed = line.trim();
                            let link = trimmed.strip_prefix("File \"").and_then(|rest| rest.split_once("\", line ")).and_then(|(f, rest)| rest.split(',').next().and_then(|n| n.trim().parse::<usize>().ok()).map(|n| (f.to_string(), n)))
                                .or_else(|| trimmed.rsplit_once(':').and_then(|(f, n)| n.trim().parse::<usize>().ok().filter(|_| f.ends_with(".py")).map(|n| (f.to_string(), n))));
                            match link {
                                Some((f, n)) => {
                                    let text = egui::RichText::new(line).font(mono.clone()).color(theme.accent).underline();
                                    if ui.add(egui::Label::new(text).sense(Sense::click())).clicked() {
                                        let p = if Path::new(&f).is_absolute() { PathBuf::from(&f) } else { root.join(&f) };
                                        events.push(TestPanelEvent::Navigate(p, n));
                                    }
                                }
                                None => {
                                    ui.label(egui::RichText::new(line).font(mono.clone()).color(theme.text));
                                }
                            }
                        }
                    }
                    if !r.stdout.is_empty() {
                        ui.separator();
                        ui.label(egui::RichText::new("Captured stdout").color(theme.text_dim).small());
                        ui.label(egui::RichText::new(r.stdout.trim_end()).font(mono.clone()).color(theme.text));
                    }
                    if !r.stderr.is_empty() {
                        ui.separator();
                        ui.label(egui::RichText::new("Captured stderr").color(theme.text_dim).small());
                        ui.label(egui::RichText::new(r.stderr.trim_end()).font(mono.clone()).color(theme.error));
                    }
                }
                None => {
                    ui.label(egui::RichText::new(if running { "Running…" } else { "Not run" }).color(theme.text_dim));
                }
            }
        });
        events
    }

    fn node_ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, node: &Node, depth: usize, events: &mut Vec<TestPanelEvent>) {
        let status = self.status_of(node);
        if self.hide_passed && status == Status::Passed {
            return;
        }
        let (icon, color) = status.style(theme);
        let collapsed = self.collapsed.contains(&node.id);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
        let selected = self.selected.as_deref() == Some(node.id.as_str());
        if selected {
            ui.painter().rect_filled(rect, 2.0, theme.selection_bg);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
        }
        let x = rect.left() + 6.0 + depth as f32 * 16.0;
        let y = rect.center().y;
        if !node.children.is_empty() {
            ui.painter().text(egui::Pos2::new(x, y), egui::Align2::LEFT_CENTER, if collapsed { "▶" } else { "▼" }, egui::FontId::proportional(9.0), theme.text_dim);
        }
        ui.painter().text(egui::Pos2::new(x + 14.0, y), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(13.0), color);
        let name_color = if selected { Color32::WHITE } else if node.kind == TestKind::Module { theme.text_dim } else { theme.text };
        let galley = ui.fonts_mut(|f| f.layout_no_wrap(node.name.clone(), egui::FontId::proportional(13.0), name_color));
        ui.painter().galley(egui::Pos2::new(x + 32.0, y - galley.size().y / 2.0), galley.clone(), name_color);
        if node.children.is_empty() {
            if let Some(r) = self.results.get(&node.id) {
                ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, format!("{} ms", (r.duration * 1000.0).round() as u64), egui::FontId::proportional(11.0), theme.text_dim);
            }
        } else {
            let (p, total) = (count_status(self, node, Status::Passed), count_leaves(node));
            ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, format!("{p}/{total}"), egui::FontId::proportional(11.0), theme.text_dim);
        }
        if resp.clicked() {
            if !node.children.is_empty() && ui.input(|i| i.pointer.interact_pos().is_some_and(|p| p.x < x + 14.0)) {
                if collapsed {
                    self.collapsed.remove(&node.id);
                } else {
                    self.collapsed.insert(node.id.clone());
                }
            } else {
                self.selected = Some(node.id.clone());
            }
        }
        if resp.double_clicked() {
            if let (Some(p), Some(l)) = (&node.path, node.line) {
                events.push(TestPanelEvent::Navigate(p.clone(), l));
            } else if let Some(r) = self.results.get(&node.id) {
                let root = self.last.as_ref().map(|l| l.2.clone()).unwrap_or_default();
                if let Some((p, l)) = parse_failure_location(&r.traceback, &root) {
                    events.push(TestPanelEvent::Navigate(p, l));
                }
            }
        }
        if !collapsed {
            for c in &node.children {
                self.node_ui(ui, theme, c, depth + 1, events);
            }
        }
    }

    /// Whether the run so far failed: a failed test, a runner error, or a
    /// finished run that was not a success (one that ran no test included).
    fn has_problems(&self) -> bool {
        self.results.values().any(|r| r.outcome.is_problem()) || self.error.is_some() || self.summary.as_ref().is_some_and(|s| !s.is_success())
    }

    fn summary_text(&self, theme: &UiTheme) -> (String, Color32) {
        if let Some(s) = &self.summary {
            let color = if s.is_success() { theme.success } else { theme.error };
            return (s.label(), color);
        }
        if self.is_running() {
            let failed = self.results.values().filter(|r| r.outcome.is_problem()).count();
            let passed = self.results.values().filter(|r| r.outcome == Outcome::Passed).count();
            return (format!("Running… {passed} passed, {failed} failed"), if failed > 0 { theme.error } else { theme.text });
        }
        if self.error.is_some() {
            return ("Test run failed".into(), theme.error);
        }
        (String::new(), theme.text_dim)
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Status {
    NotRun,
    Running,
    Passed,
    Skipped,
    Failed,
    Error,
}

impl Status {
    fn rank(self) -> u8 {
        match self {
            Status::NotRun => 0,
            Status::Skipped => 1,
            Status::Passed => 2,
            Status::Running => 3,
            Status::Failed => 4,
            Status::Error => 5,
        }
    }
    fn merge(self, other: Status) -> Status {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }
    fn style(self, theme: &UiTheme) -> (&'static str, Color32) {
        match self {
            Status::NotRun => ("·", theme.text_dim),
            Status::Running => ("…", theme.warning),
            Status::Passed => ("✔", theme.success),
            Status::Skipped => ("–", theme.text_dim),
            Status::Failed => ("×", theme.error),
            Status::Error => ("!", theme.error),
        }
    }
}

fn outcome_style(o: Outcome, theme: &UiTheme) -> (&'static str, Color32) {
    match o {
        Outcome::Passed => ("Passed", theme.success),
        Outcome::Failed => ("Failed", theme.error),
        Outcome::Error => ("Error", theme.error),
        Outcome::Skipped => ("Skipped", theme.text_dim),
    }
}

fn count_leaves(n: &Node) -> usize {
    if n.children.is_empty() {
        1
    } else {
        n.children.iter().map(count_leaves).sum()
    }
}

fn count_status(panel: &TestPanel, n: &Node, st: Status) -> usize {
    if n.children.is_empty() {
        (panel.status_of(n) == st) as usize
    } else {
        n.children.iter().map(|c| count_status(panel, c, st)).sum()
    }
}

fn find_node<'a>(nodes: &'a [Node], id: &str) -> Option<&'a Node> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(f) = find_node(&n.children, id) {
            return Some(f);
        }
    }
    None
}

fn find_node_mut<'a>(nodes: &'a mut [Node], id: &str) -> Option<&'a mut Node> {
    for n in nodes.iter_mut() {
        if n.id == id {
            return Some(n);
        }
        if let Some(f) = find_node_mut(&mut n.children, id) {
            return Some(f);
        }
    }
    None
}

#[cfg(test)]
mod run_status_tests {
    use super::*;

    /// QA: a gutter run of `file::method` (pytest: "ERROR: not found") showed
    /// a green "no tests ran" and a green progress bar.
    #[test]
    fn a_run_that_found_no_test_is_red_and_shows_why() {
        let theme = UiTheme::dark();
        let mut panel = TestPanel::default();
        panel.apply(vec![TestEvent::Output("ERROR: not found: tests/test_main.py::test_passes".into(), true), TestEvent::Done(Summary { duration: 0.02, exit_code: Some(4), ..Default::default() }), TestEvent::Exited(4)]);
        assert!(panel.has_problems());
        assert_eq!(panel.summary_text(&theme), ("no tests ran in 0.02s".to_string(), theme.error));
        assert!(panel.show_output, "the output with pytest's error is shown");
        // A passing run stays green and keeps the output as it was.
        let mut panel = TestPanel::default();
        panel.apply(vec![TestEvent::Done(Summary { passed: 1, exit_code: Some(0), ..Default::default() })]);
        assert!(!panel.has_problems());
        assert_eq!(panel.summary_text(&theme).1, theme.success);
        assert!(!panel.show_output);
    }
}
