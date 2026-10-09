//! Settings dialog (PyCharm "Settings" / Ctrl+Alt+S): page tree on the left,
//! page content on the right. Pages: Appearance, Keymap, Editor (General,
//! Font, Color Scheme, Code Style, Inlay Hints, Inspections, Live Templates),
//! Project (Python Interpreter), Tools (Terminal), Version Control, Plugins.

use super::*;
use egui::FontId;
use rustpy_highlight::{highlight_python, HighlightTag, TextStyle};
use rustpy_templates::{LiveTemplate, TemplateContext};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum SettingsPage {
    #[default]
    Appearance,
    Keymap,
    EditorGeneral,
    EditorFont,
    ColorScheme,
    CodeStyle,
    InlayHints,
    Inspections,
    CodeCompletion,
    PythonTools,
    Intentions,
    Refactoring,
    ExternalTools,
    FileWatchers,
    StartupTasks,
    WebBrowsers,
    AiAssistant,
    LiveTemplates,
    Interpreter,
    Terminal,
    VersionControl,
    Plugins,
}

impl SettingsPage {
    fn title(self) -> &'static str {
        match self {
            SettingsPage::Appearance => "Appearance & Behavior › Appearance",
            SettingsPage::Keymap => "Keymap",
            SettingsPage::EditorGeneral => "Editor › General",
            SettingsPage::EditorFont => "Editor › Font",
            SettingsPage::ColorScheme => "Editor › Color Scheme › Python",
            SettingsPage::CodeStyle => "Editor › Code Style › Python",
            SettingsPage::InlayHints => "Editor › Inlay Hints",
            SettingsPage::CodeCompletion => "Editor › General › Code Completion",
            SettingsPage::Intentions => "Editor › Intentions",
            SettingsPage::Refactoring => "Editor › Refactoring",
            SettingsPage::ExternalTools => "Tools › External Tools",
            SettingsPage::FileWatchers => "Tools › File Watchers",
            SettingsPage::StartupTasks => "Tools › Startup Tasks",
            SettingsPage::WebBrowsers => "Tools › Web Browsers and Preview",
            SettingsPage::PythonTools => "Tools › Python Integrated Tools",
            SettingsPage::AiAssistant => "Tools › AI Assistant",
            SettingsPage::Inspections => "Editor › Inspections",
            SettingsPage::LiveTemplates => "Editor › Live Templates",
            SettingsPage::Interpreter => "Project › Python Interpreter",
            SettingsPage::Terminal => "Tools › Terminal",
            SettingsPage::VersionControl => "Version Control › Git",
            SettingsPage::Plugins => "Plugins",
        }
    }
}

const TREE: &[(&str, &[(&str, SettingsPage)])] = &[
    ("Appearance & Behavior", &[("Appearance", SettingsPage::Appearance)]),
    ("Keymap", &[("Keymap", SettingsPage::Keymap)]),
    ("Editor", &[("General", SettingsPage::EditorGeneral), ("Font", SettingsPage::EditorFont), ("Color Scheme", SettingsPage::ColorScheme), ("Code Style", SettingsPage::CodeStyle), ("Inlay Hints", SettingsPage::InlayHints), ("Code Completion", SettingsPage::CodeCompletion), ("Intentions", SettingsPage::Intentions), ("Refactoring", SettingsPage::Refactoring), ("Inspections", SettingsPage::Inspections), ("Live Templates", SettingsPage::LiveTemplates)]),
    ("Project", &[("Python Interpreter", SettingsPage::Interpreter)]),
    ("Version Control", &[("Git", SettingsPage::VersionControl)]),
    ("Tools", &[("Terminal", SettingsPage::Terminal), ("Python Integrated Tools", SettingsPage::PythonTools), ("External Tools", SettingsPage::ExternalTools), ("File Watchers", SettingsPage::FileWatchers), ("Startup Tasks", SettingsPage::StartupTasks), ("Web Browsers", SettingsPage::WebBrowsers), ("AI Assistant", SettingsPage::AiAssistant)]),
    ("Plugins", &[("Plugins", SettingsPage::Plugins)]),
];

#[derive(Default)]
pub(super) struct SettingsUi {
    pub page: SettingsPage,
    pub search: String,
    pub keymap_filter: String,
    /// Action whose shortcut is being recorded.
    pub recording: Option<Action>,
    pub scheme_tag: Option<HighlightTag>,
    pub scheme_save_name: String,
    pub template_selected: Option<String>,
    pub template_draft: Option<LiveTemplate>,
    pub interpreter_input: String,
    pub venv_status: Option<String>,
    pub venv_rx: Option<crossbeam_channel::Receiver<Result<(), String>>>,
    pub message: Option<String>,
    /// A recorded shortcut already used by another action: (action, chord, current owner).
    pub keymap_conflict: Option<(Action, KeyChord, Action)>,
    /// "Find by shortcut": the next pressed chord becomes the filter.
    pub find_by_shortcut: bool,
}

/// Builtin scheme or a user scheme saved under `<config>/colors/<name>.json`.
pub(super) fn scheme_by_name(name: &str) -> Option<ColorScheme> {
    if let Some(s) = ColorScheme::by_name(name) {
        return Some(s);
    }
    let path = Settings::config_dir().join("colors").join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn user_scheme_names() -> Vec<String> {
    let dir = Settings::config_dir().join("colors");
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    out.push(stem.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

fn tag_label(tag: HighlightTag) -> String {
    let s = format!("{tag:?}");
    // CamelCase → words
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

const KNOWN_INTENTIONS: &[&str] = &["Insert documentation string stub", "Optimize imports", "Invert 'if' condition", "Split 'if'", "Merge nested 'if's", "Flip '=='", "Negate comparison", "Remove redundant parentheses", "Convert to f-string", "Convert to single quotes", "Convert to double quotes", "Convert to triple-quoted string", "Convert dict() call to dict literal", "Convert to list comprehension", "Convert comprehension to for loop", "Convert lambda to function", "Convert method to property", "Make method static", "Add 'self' parameter", "Convert to 'return expr'", "Convert to conditional expression", "Convert to 'import'", "Convert to 'from import'", "Move import to top"];

const PREVIEW: &str = r#"import os
from dataclasses import dataclass


@dataclass
class Point:
    """A point."""
    x: float = 0.0

    def norm(self) -> float:
        return abs(self.x)  # comment


def main(name: str = "world") -> None:
    total = sum(range(10)) + 0x1F
    print(f"Hello, {name}! {total}")
"#;

impl IdeApp {
    /// Applies `settings.custom_shortcuts` on top of the default keymap.
    pub(super) fn apply_custom_shortcuts(&mut self) {
        for (id, chords) in &self.settings.custom_shortcuts {
            if let Some(action) = Keymap::action_by_id(id) {
                self.keymap.clear_action(action);
                for c in chords {
                    if let Some(chord) = KeyChord::parse(c) {
                        self.keymap.bind(chord, action);
                    }
                }
            }
        }
    }

    fn store_custom_shortcuts(&mut self) {
        self.settings.custom_shortcuts = Action::ALL
            .iter()
            .copied()
            .filter(|a| !self.keymap.is_default(*a))
            .map(|a| (a.id().to_string(), self.keymap.shortcuts(a).iter().map(|c| c.to_string()).collect()))
            .collect();
        let _ = self.settings.save();
    }

    pub(super) fn apply_ui_font_size(&mut self, ctx: &egui::Context) {
        self.theme.apply(ctx);
        let scale = (self.settings.appearance.ui_font_size / 13.0).clamp(0.6, 2.0);
        if (scale - 1.0).abs() > 0.01 {
            ctx.all_styles_mut(|s| {
                for f in s.text_styles.values_mut() {
                    f.size *= scale;
                }
            });
        }
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let theme = self.theme.clone();
        let mut close = false;
        egui::Window::new("Settings").collapsible(false).resizable(true).default_size([900.0, 600.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.settings_ui.search).hint_text("🔍 Search settings").desired_width(220.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(self.settings_ui.page.title()).strong());
                });
            });
            ui.separator();
            egui::Panel::left("settings_tree").resizable(true).default_size(230.0).min_size(160.0).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("settings_tree_scroll").show(ui, |ui| {
                    let filter = self.settings_ui.search.trim().to_lowercase();
                    for (group, pages) in TREE {
                        let visible: Vec<&(&str, SettingsPage)> = pages.iter().filter(|(name, _)| filter.is_empty() || name.to_lowercase().contains(&filter) || group.to_lowercase().contains(&filter)).collect();
                        if visible.is_empty() {
                            continue;
                        }
                        if pages.len() == 1 && pages[0].0 == *group {
                            if ui.selectable_label(self.settings_ui.page == pages[0].1, egui::RichText::new(*group).strong()).clicked() {
                                self.settings_ui.page = pages[0].1;
                            }
                            continue;
                        }
                        ui.label(egui::RichText::new(*group).strong().color(theme.text));
                        for (name, page) in visible {
                            ui.horizontal(|ui| {
                                ui.add_space(14.0);
                                if ui.selectable_label(self.settings_ui.page == *page, *name).clicked() {
                                    self.settings_ui.page = *page;
                                }
                            });
                        }
                    }
                });
            });
            egui::Panel::bottom("settings_buttons").show_separator_line(true).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(m) = &self.settings_ui.message {
                        ui.label(egui::RichText::new(m).color(theme.text_dim));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("OK").clicked() {
                            let _ = self.settings.save();
                            close = true;
                        }
                        if ui.button("Apply").clicked() {
                            let _ = self.settings.save();
                            self.settings_ui.message = Some("Settings saved".into());
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });
            egui::ScrollArea::vertical().id_salt("settings_page_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(4.0);
                match self.settings_ui.page {
                    SettingsPage::Appearance => self.page_appearance(ui, ctx),
                    SettingsPage::Keymap => self.page_keymap(ui),
                    SettingsPage::EditorGeneral => self.page_editor_general(ui),
                    SettingsPage::EditorFont => self.page_editor_font(ui, ctx),
                    SettingsPage::ColorScheme => self.page_color_scheme(ui),
                    SettingsPage::CodeStyle => self.page_code_style(ui),
                    SettingsPage::InlayHints => self.page_inlay_hints(ui),
                    SettingsPage::CodeCompletion => {
                        let c = &mut self.settings.completion;
                        ui.heading("Code Completion");
                        ui.checkbox(&mut c.show_as_you_type, "Show suggestions as you type");
                        ui.checkbox(&mut c.case_sensitive, "Match case");
                        ui.checkbox(&mut c.match_middle, "Match middle of words and CamelHumps (aT → assertTrue)");
                        ui.checkbox(&mut c.hide_used, "Hide suggestions already typed");
                        ui.checkbox(&mut c.insert_parentheses, "Insert parentheses when completing callables");
                        ui.label(egui::RichText::new("Ctrl+Space: basic completion (press twice for names from other modules with auto-import). Ctrl+Shift+Space: smart type completion.").color(self.theme.text_dim).small());
                    }
                    SettingsPage::Intentions => {
                        ui.heading("Intention Actions");
                        ui.label(egui::RichText::new("Uncheck an intention to hide it from the Alt+Enter popup.").color(self.theme.text_dim).small());
                        let known: Vec<String> = KNOWN_INTENTIONS.iter().map(|s| s.to_string()).chain(self.settings.disabled_intentions.iter().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
                        for name in known {
                            let mut on = !self.settings.disabled_intentions.contains(&name);
                            if ui.checkbox(&mut on, &name).changed() {
                                if on {
                                    self.settings.disabled_intentions.retain(|d| d != &name);
                                } else {
                                    self.settings.disabled_intentions.push(name.clone());
                                }
                            }
                        }
                    }
                    SettingsPage::Refactoring => {
                        let r = &mut self.settings.refactoring;
                        ui.heading("Refactorings");
                        ui.checkbox(&mut r.rename_in_place, "Enable in-place mode for Rename (multi-caret editing when all usages are in the current file)");
                        ui.checkbox(&mut r.search_in_comments, "Search in comments and strings when renaming");
                        ui.checkbox(&mut r.prefer_from_imports, "Prefer `from module import name` when adding imports");
                    }
                    SettingsPage::ExternalTools => {
                        ui.heading("External Tools");
                        ui.label(egui::RichText::new("Macros: $FilePath$ $FileDir$ $FileName$ $FileNameWithoutExtension$ $ProjectFileDir$ $LineNumber$ $PyInterpreterDirectory$").color(self.theme.text_dim).small());
                        if ui.button("+ Add tool").clicked() {
                            self.settings.external_tools.push(rustpy_settings::ExternalTool { name: format!("Tool {}", self.settings.external_tools.len() + 1), group: "External Tools".into(), program: "echo".into(), arguments: "$FilePath$".into(), working_dir: "$ProjectFileDir$".into(), show_console: true });
                        }
                        let mut remove: Option<usize> = None;
                        for (i, t) in self.settings.external_tools.iter_mut().enumerate() {
                            egui::Frame::new().fill(self.theme.hover_bg).inner_margin(egui::Margin::same(6)).corner_radius(4).show(ui, |ui| {
                                egui::Grid::new(("ext_tool", i)).num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                                    ui.label("Name");
                                    ui.text_edit_singleline(&mut t.name);
                                    ui.end_row();
                                    ui.label("Program");
                                    ui.text_edit_singleline(&mut t.program);
                                    ui.end_row();
                                    ui.label("Arguments");
                                    ui.text_edit_singleline(&mut t.arguments);
                                    ui.end_row();
                                    ui.label("Working directory");
                                    ui.text_edit_singleline(&mut t.working_dir);
                                    ui.end_row();
                                });
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut t.show_console, "Open console");
                                    if ui.button("Remove").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            });
                        }
                        if let Some(i) = remove {
                            self.settings.external_tools.remove(i);
                        }
                    }
                    SettingsPage::FileWatchers => {
                        ui.heading("File Watchers");
                        ui.label(egui::RichText::new("Run a program when a file matching the pattern is saved (e.g. `black $FilePath$`).").color(self.theme.text_dim).small());
                        if ui.button("+ Add watcher").clicked() {
                            self.settings.file_watchers.push(rustpy_settings::FileWatcher { name: "Black".into(), pattern: "*.py".into(), program: "python3".into(), arguments: "-m black -q $FilePath$".into(), enabled: true });
                        }
                        let mut remove: Option<usize> = None;
                        for (i, w) in self.settings.file_watchers.iter_mut().enumerate() {
                            egui::Frame::new().fill(self.theme.hover_bg).inner_margin(egui::Margin::same(6)).corner_radius(4).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut w.enabled, "");
                                    ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(120.0).hint_text("Name"));
                                    ui.add(egui::TextEdit::singleline(&mut w.pattern).desired_width(80.0).hint_text("*.py"));
                                    ui.add(egui::TextEdit::singleline(&mut w.program).desired_width(120.0).hint_text("program"));
                                    ui.add(egui::TextEdit::singleline(&mut w.arguments).desired_width(220.0).hint_text("arguments"));
                                    if ui.button("Remove").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            });
                        }
                        if let Some(i) = remove {
                            self.settings.file_watchers.remove(i);
                        }
                    }
                    SettingsPage::StartupTasks => {
                        ui.heading("Startup Tasks");
                        ui.label(egui::RichText::new("Run configurations started when this project opens.").color(self.theme.text_dim).small());
                        if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                            let mut ws = Workspace::load(&root);
                            let names: Vec<String> = self.project.as_ref().map(|p| p.run_configs.configs.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
                            let mut changed = false;
                            for n in names {
                                let mut on = ws.startup_tasks.contains(&n);
                                if ui.checkbox(&mut on, &n).changed() {
                                    if on {
                                        ws.startup_tasks.push(n.clone());
                                    } else {
                                        ws.startup_tasks.retain(|t| t != &n);
                                    }
                                    changed = true;
                                }
                            }
                            if changed {
                                let _ = ws.save(&root);
                            }
                        } else {
                            ui.label("Open a project first.");
                        }
                    }
                    SettingsPage::AiAssistant => {
                        let theme = self.theme.clone();
                        let ai = &mut self.settings.ai;
                        ui.label(egui::RichText::new("Anthropic Messages API. Prefer the ANTHROPIC_API_KEY environment variable: a key entered here is stored in plain text in settings.json.").color(theme.text_dim));
                        ui.horizontal(|ui| {
                            ui.label("API key:");
                            ui.add(egui::TextEdit::singleline(&mut ai.api_key).password(true).hint_text(if std::env::var("ANTHROPIC_API_KEY").is_ok() { "using ANTHROPIC_API_KEY" } else { "sk-ant-…" }).desired_width(320.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Model:");
                            let current = if ai.model.is_empty() { rustpy_ai::DEFAULT_MODEL.to_string() } else { ai.model.clone() };
                            egui::ComboBox::from_id_salt("ai_model").selected_text(rustpy_ai::model_label(&current).to_string()).show_ui(ui, |ui| {
                                for m in rustpy_ai::KNOWN_MODELS {
                                    if ui.selectable_label(current == m.id, format!("{} ({})", m.label, m.id)).clicked() {
                                        ai.model = m.id.to_string();
                                    }
                                }
                            });
                            ui.add(egui::TextEdit::singleline(&mut ai.model).hint_text("or a custom model id").desired_width(200.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Max output tokens (0 = default):");
                            ui.add(egui::DragValue::new(&mut ai.max_tokens).range(0..=128_000).speed(256));
                        });
                        ui.horizontal(|ui| {
                            ui.label("API base URL:");
                            ui.add(egui::TextEdit::singleline(&mut ai.base_url).hint_text(rustpy_ai::DEFAULT_BASE_URL).desired_width(320.0));
                        });
                        ui.checkbox(&mut ai.refusal_fallback, "Server-side refusal fallback (beta header; retries a declined request on a fallback model)");
                    }
                    SettingsPage::WebBrowsers => {
                        ui.heading("Web Browsers and Preview");
                        ui.horizontal(|ui| {
                            ui.label("Browser command");
                            ui.add(egui::TextEdit::singleline(&mut self.settings.browser).hint_text("system default (xdg-open / open)").desired_width(300.0));
                        });
                        ui.label(egui::RichText::new("Tools → Open in Browser (Alt+F2) opens the current file with this command.").color(self.theme.text_dim).small());
                    }
                    SettingsPage::PythonTools => {
                        ui.heading("Debugger and code insight");
                        ui.checkbox(&mut self.settings.collect_runtime_types, "Collect run-time types information for code insight").on_hover_text("Runs Python scripts and modules under a profiler hook that records argument and return types into .rustpy/runtime_types.json; unannotated code then gets those types in completion, hints and inspections. Slows the program down while enabled.");
                        ui.add_space(8.0);
                        ui.heading("Docstrings");
                        ui.horizontal(|ui| {
                            ui.label("Docstring format");
                            for (label, v) in [("Auto-detect", "auto"), ("Plain", "plain"), ("reStructuredText", "rest"), ("Epytext", "epytext"), ("Google", "google"), ("NumPy", "numpy")] {
                                let cur = if self.settings.docstring_format.is_empty() { "auto" } else { self.settings.docstring_format.as_str() };
                                if ui.selectable_label(cur == v, label).clicked() {
                                    self.settings.docstring_format = v.into();
                                }
                            }
                        });
                        ui.label(egui::RichText::new("Used by Generate Docstring, the `\"\"\"` + Enter stub and docstring inspections.").color(self.theme.text_dim).small());
                        ui.add_space(8.0);
                        ui.heading("Testing");
                        ui.label(egui::RichText::new("Default test runner: pytest when installed in the interpreter, otherwise unittest.").color(self.theme.text_dim));
                    }
                    SettingsPage::Inspections => self.page_inspections(ui),
                    SettingsPage::LiveTemplates => self.page_live_templates(ui),
                    SettingsPage::Interpreter => self.page_interpreter(ui),
                    SettingsPage::Terminal => self.page_terminal(ui),
                    SettingsPage::VersionControl => self.page_vcs(ui),
                    SettingsPage::Plugins => self.page_plugins(ui),
                }
            });
        });
        if let Some(d) = self.pending_dialog.take() {
            self.dialog = d;
        } else if open && !close {
            self.dialog = Dialog::Settings;
        } else {
            self.settings_ui.recording = None;
            self.focus_editor = true;
        }
    }

    fn page_appearance(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Theme");
        ui.horizontal(|ui| {
            let dark = self.theme.dark;
            if ui.selectable_label(dark, "Dark (Darcula)").clicked() && !dark {
                self.toggle_theme(ctx);
            }
            if ui.selectable_label(!dark, "IntelliJ Light").clicked() && dark {
                self.toggle_theme(ctx);
            }
        });
        ui.add_space(8.0);
        ui.heading("UI Options");
        let before = self.settings.appearance.ui_font_size;
        ui.horizontal(|ui| {
            ui.label("UI font size");
            ui.add(egui::Slider::new(&mut self.settings.appearance.ui_font_size, 10.0..=20.0));
        });
        if (before - self.settings.appearance.ui_font_size).abs() > 0.01 {
            self.apply_ui_font_size(ctx);
        }
        let a = &mut self.settings.appearance;
        ui.checkbox(&mut a.show_tool_window_bars, "Show tool window bars");
        ui.checkbox(&mut a.show_status_bar, "Show status bar");
        ui.checkbox(&mut a.show_navigation_bar, "Show navigation bar");
        ui.checkbox(&mut a.show_main_toolbar, "Show main toolbar");
        ui.checkbox(&mut a.compact_mode, "Compact mode");
        ui.checkbox(&mut a.show_memory_indicator, "Show memory indicator");
        ui.add_space(8.0);
        ui.heading("System Settings");
        ui.checkbox(&mut self.settings.reopen_last_project, "Reopen projects on startup");
        ui.checkbox(&mut self.settings.confirm_exit, "Confirm before exiting the IDE");
        ui.checkbox(&mut self.settings.show_tips_on_startup, "Show tips on startup");
    }

    fn page_keymap(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            ui.label("Keymap:");
            let current = if self.settings.keymap.is_empty() { "Default".to_string() } else { self.settings.keymap.clone() };
            let mut pick: Option<&'static str> = None;
            egui::ComboBox::from_id_salt("keymap_preset").selected_text(&current).show_ui(ui, |ui| {
                for n in Keymap::preset_names() {
                    if ui.selectable_label(current == n, n).clicked() {
                        pick = Some(n);
                    }
                }
            });
            if let Some(n) = pick {
                self.settings.keymap = n.to_string();
                self.keymap = Keymap::preset(n);
                self.apply_custom_shortcuts();
                let _ = self.settings.save();
            }
            ui.add(egui::TextEdit::singleline(&mut self.settings_ui.keymap_filter).hint_text("Filter actions").desired_width(200.0));
            if ui.selectable_label(self.settings_ui.find_by_shortcut, "Find by shortcut").on_hover_text("Press a shortcut to list the actions bound to it").clicked() {
                self.settings_ui.find_by_shortcut = !self.settings_ui.find_by_shortcut;
            }
            if ui.button("Reset to preset").on_hover_text("Drop your own shortcut changes").clicked() {
                self.keymap = Keymap::preset(&self.settings.keymap);
                self.settings.custom_shortcuts.clear();
                let _ = self.settings.save();
            }
        });
        if self.settings_ui.find_by_shortcut {
            ui.colored_label(theme.accent, "Press the shortcut to look up…");
            let pressed = ui.input(|i| i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } if !matches!(key, egui::Key::Escape) => Some(KeyChord::new(*key, *modifiers)),
                _ => None,
            }));
            if let Some(chord) = pressed {
                self.settings_ui.keymap_filter = chord.to_string();
                self.settings_ui.find_by_shortcut = false;
            }
        }
        if let Some((action, chord, owner)) = self.settings_ui.keymap_conflict {
            ui.horizontal(|ui| {
                ui.colored_label(theme.warning, format!("{chord} is already assigned to \"{}\".", owner.text()));
                if ui.button(format!("Move it to \"{}\"", action.text())).clicked() {
                    self.keymap.bind(chord, action);
                    self.settings_ui.keymap_conflict = None;
                    self.store_custom_shortcuts();
                }
                if ui.button("Keep both (shortcut stays with the other action)").clicked() {
                    self.settings_ui.keymap_conflict = None;
                }
            });
        }
        if let Some(rec) = self.settings_ui.recording {
            ui.colored_label(theme.warning, format!("Press the new shortcut for \"{}\" (Esc cancels, Backspace removes)…", rec.text()));
            let mut done = false;
            ui.input(|i| {
                for ev in &i.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                        if matches!(key, egui::Key::Escape) {
                            done = true;
                        } else if matches!(key, egui::Key::Backspace) && modifiers.is_none() {
                            self.keymap.clear_action(rec);
                            done = true;
                        } else {
                            let chord = KeyChord::new(*key, *modifiers);
                            match self.keymap.lookup(chord) {
                                Some(owner) if owner != rec => self.settings_ui.keymap_conflict = Some((rec, chord, owner)),
                                _ => {
                                    self.keymap.clear_action(rec);
                                    self.keymap.bind(chord, rec);
                                }
                            }
                            done = true;
                        }
                    }
                }
            });
            if done {
                self.settings_ui.recording = None;
                self.store_custom_shortcuts();
            }
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Quick List (Ctrl+Alt+Shift+Q):").strong());
            let mut text = self.settings.quick_list.join(", ");
            if ui.add(egui::TextEdit::singleline(&mut text).hint_text("action ids, comma separated, e.g. ReformatCode, OptimizeImports").desired_width(420.0)).changed() {
                self.settings.quick_list = text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
        });
        ui.separator();
        let filter = self.settings_ui.keymap_filter.trim().to_lowercase();
        let mut change: Option<Action> = None;
        let mut reset: Option<Action> = None;
        egui::Grid::new("keymap_grid").num_columns(4).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
            ui.label(egui::RichText::new("Action").strong());
            ui.label(egui::RichText::new("Shortcut").strong());
            ui.label(egui::RichText::new("Id").strong());
            ui.label("");
            ui.end_row();
            for &a in Action::ALL {
                let text = a.text();
                if !filter.is_empty() && !text.to_lowercase().contains(&filter) && !a.id().to_lowercase().contains(&filter) && !self.keymap.shortcut_text(a).to_lowercase().contains(&filter) {
                    continue;
                }
                ui.label(text);
                let shortcuts = self.keymap.shortcuts(a).iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ");
                let custom = !self.keymap.is_default(a);
                ui.label(egui::RichText::new(shortcuts).color(if custom { theme.accent } else { theme.text }));
                ui.label(egui::RichText::new(a.id()).color(theme.text_dim).small());
                ui.horizontal(|ui| {
                    if ui.small_button("Change…").clicked() {
                        change = Some(a);
                    }
                    if custom && ui.small_button("Reset").clicked() {
                        reset = Some(a);
                    }
                });
                ui.end_row();
            }
        });
        if let Some(a) = change {
            self.settings_ui.recording = Some(a);
        }
        if let Some(a) = reset {
            self.keymap.clear_action(a);
            for s in a.default_shortcuts() {
                if let Some(c) = KeyChord::parse(s) {
                    self.keymap.bind(c, a);
                }
            }
            self.store_custom_shortcuts();
        }
    }

    fn page_editor_general(&mut self, ui: &mut egui::Ui) {
        let e = &mut self.settings.editor;
        ui.heading("Mouse Control");
        ui.checkbox(&mut e.mouse_wheel_zoom, "Change font size with Ctrl+Mouse Wheel");
        ui.heading("Soft Wraps");
        ui.checkbox(&mut e.soft_wrap, "Soft-wrap these files (not implemented yet in the renderer)");
        ui.heading("Caret");
        ui.checkbox(&mut e.caret_blinking, "Caret blinking");
        ui.horizontal(|ui| {
            ui.label("Blink period (ms)");
            ui.add(egui::Slider::new(&mut e.caret_blink_period_ms, 100..=2000));
        });
        ui.checkbox(&mut e.block_caret, "Use block caret");
        ui.heading("Scrolling");
        ui.checkbox(&mut e.smooth_scrolling, "Smooth scrolling");
        ui.checkbox(&mut e.scroll_beyond_end, "Scroll beyond the end of the file");
        ui.heading("Appearance");
        ui.checkbox(&mut e.show_line_numbers, "Show line numbers");
        ui.checkbox(&mut e.relative_line_numbers, "Relative line numbers");
        ui.checkbox(&mut e.show_whitespaces, "Show whitespaces");
        ui.checkbox(&mut e.show_indent_guides, "Show indent guides");
        ui.checkbox(&mut e.highlight_current_line, "Highlight current line");
        ui.checkbox(&mut e.show_right_margin, "Show right margin");
        ui.checkbox(&mut e.show_breadcrumbs, "Show breadcrumbs");
        ui.checkbox(&mut e.show_sticky_lines, "Show sticky lines");
        ui.heading("Smart Keys");
        ui.checkbox(&mut e.auto_indent, "Auto-indent on Enter");
        ui.checkbox(&mut e.auto_close_brackets, "Insert pair bracket");
        ui.checkbox(&mut e.auto_close_quotes, "Insert pair quote");
        ui.checkbox(&mut e.surround_selection_on_typing, "Surround selection on typing quote or brace");
        ui.checkbox(&mut e.smart_home_end, "Smart Home/End");
        ui.checkbox(&mut e.smart_backspace, "Smart Backspace (unindent)");
        ui.checkbox(&mut e.camel_humps_words, "Use CamelHumps words");
        ui.checkbox(&mut e.jump_outside_brackets_with_tab, "Jump outside closing bracket/quote with Tab");
        ui.horizontal(|ui| {
            ui.label("Reformat on paste");
            for (label, v) in [("Do not reformat", rustpy_settings::ReformatOnPaste::None), ("Indent block", rustpy_settings::ReformatOnPaste::IndentBlock)] {
                if ui.selectable_label(e.reformat_on_paste == v, label).clicked() {
                    e.reformat_on_paste = v;
                }
            }
        });
        ui.label(egui::RichText::new("Python").strong());
        ui.checkbox(&mut e.auto_close_triple_quotes, "Insert closing triple quotes");
        ui.checkbox(&mut e.insert_docstring_stub, "Insert documentation comment stub on Enter after \"\"\"");
        ui.checkbox(&mut e.insert_self_in_methods, "Insert 'self' when defining a method");
        ui.heading("Code Folding");
        ui.checkbox(&mut e.code_folding, "Enable code folding");
        ui.checkbox(&mut e.fold_imports_by_default, "Collapse imports by default");
        ui.checkbox(&mut e.fold_docstrings_by_default, "Collapse docstrings by default");
        ui.heading("Highlighting");
        ui.checkbox(&mut e.highlight_matching_brace, "Highlight matching brace");
        ui.checkbox(&mut e.highlight_usages_on_caret_move, "Highlight usages of element at caret");
        ui.heading("Editor Tabs");
        ui.horizontal(|ui| {
            ui.label("Tab limit");
            ui.add(egui::Slider::new(&mut e.tab_limit, 1..=50));
        });
        ui.checkbox(&mut e.mark_modified_tabs_with_asterisk, "Mark modified tabs with asterisk");
        ui.checkbox(&mut e.open_in_preview_tab, "Open declaration source in preview tab");
        ui.heading("On Save");
        ui.horizontal(|ui| {
            ui.label("Strip trailing spaces");
            for (label, v) in [("None", rustpy_settings::StripTrailing::None), ("Modified lines", rustpy_settings::StripTrailing::ModifiedLines), ("All", rustpy_settings::StripTrailing::All)] {
                if ui.selectable_label(e.strip_trailing_spaces_on_save == v, label).clicked() {
                    e.strip_trailing_spaces_on_save = v;
                }
            }
        });
        ui.checkbox(&mut e.ensure_newline_at_eof, "Ensure every saved file ends with a line break");
    }

    fn page_editor_font(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let e = &mut self.settings.editor;
        egui::Grid::new("font_grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Font");
            ui.add(egui::TextEdit::singleline(&mut e.font_family).desired_width(240.0));
            ui.end_row();
            ui.label("Size");
            ui.add(egui::Slider::new(&mut e.font_size, 8.0..=32.0));
            ui.end_row();
            ui.label("Line height");
            ui.add(egui::Slider::new(&mut e.line_spacing, 1.0..=2.0));
            ui.end_row();
            ui.label("Enable ligatures");
            ui.checkbox(&mut e.enable_ligatures, "");
            ui.end_row();
        });
        ui.label(egui::RichText::new("Bundled font: rustphp Mono (Regular, Bold, Italic, Bold Italic). Other families fall back to the bundled font.").color(self.theme.text_dim).small());
        ui.add_space(8.0);
        self.scheme_preview(ui);
    }

    fn scheme_preview(&self, ui: &mut egui::Ui) {
        let scheme = &self.scheme;
        let font_size = self.settings.editor.font_size.max(8.0);
        let spans = highlight_python(PREVIEW);
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        let fg = rgb(scheme.editor.foreground);
        let mut pos = 0usize;
        for s in spans {
            let (a, b) = (usize::from(s.range.start()), usize::from(s.range.end()));
            if a > pos {
                job.append(&PREVIEW[pos..a], 0.0, egui::TextFormat { font_id: FontId::new(font_size, crate::theme::mono_family(false, false)), color: fg, ..Default::default() });
            }
            let st = scheme.style(s.tag);
            let color = st.fg.map(rgb).unwrap_or(fg);
            job.append(&PREVIEW[a..b], 0.0, egui::TextFormat { font_id: FontId::new(font_size, crate::theme::mono_family(st.bold, false)), color, italics: st.italic, underline: if st.underline { Stroke::new(1.0, color) } else { Stroke::NONE }, background: st.bg.map(rgb).unwrap_or(Color32::TRANSPARENT), ..Default::default() });
            pos = b;
        }
        if pos < PREVIEW.len() {
            job.append(&PREVIEW[pos..], 0.0, egui::TextFormat { font_id: FontId::new(font_size, crate::theme::mono_family(false, false)), color: fg, ..Default::default() });
        }
        egui::Frame::new().fill(rgb(scheme.editor.background)).inner_margin(egui::Margin::same(8)).corner_radius(4).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(job);
        });
    }

    fn page_color_scheme(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.settings.semantic_highlighting, "Semantic highlighting (rainbow locals)");
            ui.checkbox(&mut self.settings.editor.rainbow_brackets, "Rainbow brackets");
        });
        ui.horizontal(|ui| {
            ui.label("Scheme:");
            let mut names: Vec<String> = ColorScheme::builtin_names().iter().map(|s| s.to_string()).collect();
            names.extend(user_scheme_names());
            let current = self.scheme.name.clone();
            egui::ComboBox::from_id_salt("scheme_combo").selected_text(&current).show_ui(ui, |ui| {
                for n in &names {
                    if ui.selectable_label(*n == current, n).clicked() {
                        if let Some(s) = scheme_by_name(n) {
                            self.scheme = s;
                            self.settings.editor.color_scheme = n.clone();
                            let _ = self.settings.save();
                        }
                    }
                }
            });
            ui.add(egui::TextEdit::singleline(&mut self.settings_ui.scheme_save_name).hint_text("New scheme name").desired_width(160.0));
            if ui.button("Save As…").clicked() && !self.settings_ui.scheme_save_name.trim().is_empty() {
                let name = self.settings_ui.scheme_save_name.trim().to_string();
                let mut s = self.scheme.clone();
                s.name = name.clone();
                let dir = Settings::config_dir().join("colors");
                let _ = std::fs::create_dir_all(&dir);
                match serde_json::to_string_pretty(&s).map_err(|e| e.to_string()).and_then(|t| std::fs::write(dir.join(format!("{name}.json")), t).map_err(|e| e.to_string())) {
                    Ok(()) => {
                        self.scheme = s;
                        self.settings.editor.color_scheme = name;
                        let _ = self.settings.save();
                        self.settings_ui.message = Some("Scheme saved".into());
                    }
                    Err(e) => self.settings_ui.message = Some(format!("Cannot save scheme: {e}")),
                }
            }
            if ui.button("Reset").clicked() {
                if let Some(s) = ColorScheme::by_name(&self.scheme.name).or_else(|| scheme_by_name(&self.scheme.name)) {
                    self.scheme = s;
                }
            }
        });
        ui.separator();
        self.scheme_preview(ui);
        ui.separator();
        ui.columns(2, |cols| {
            let tags: Vec<HighlightTag> = self.scheme.styles.keys().copied().collect();
            egui::ScrollArea::vertical().id_salt("scheme_tags").max_height(260.0).show(&mut cols[0], |ui| {
                for t in &tags {
                    let st = self.scheme.style(*t);
                    let color = st.fg.map(rgb).unwrap_or(theme.text);
                    if ui.selectable_label(self.settings_ui.scheme_tag == Some(*t), egui::RichText::new(tag_label(*t)).color(color)).clicked() {
                        self.settings_ui.scheme_tag = Some(*t);
                    }
                }
            });
            let ui = &mut cols[1];
            if let Some(tag) = self.settings_ui.scheme_tag {
                let mut st: TextStyle = self.scheme.style(tag);
                ui.label(egui::RichText::new(tag_label(tag)).strong());
                let mut changed = false;
                ui.horizontal(|ui| {
                    let mut has_fg = st.fg.is_some();
                    if ui.checkbox(&mut has_fg, "Foreground").changed() {
                        st.fg = if has_fg { Some(self.scheme.editor.foreground) } else { None };
                        changed = true;
                    }
                    if let Some(c) = st.fg {
                        let mut rgbv = [c.0, c.1, c.2];
                        if ui.color_edit_button_srgb(&mut rgbv).changed() {
                            st.fg = Some(rustpy_highlight::Rgb(rgbv[0], rgbv[1], rgbv[2]));
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let mut has_bg = st.bg.is_some();
                    if ui.checkbox(&mut has_bg, "Background").changed() {
                        st.bg = if has_bg { Some(self.scheme.editor.background) } else { None };
                        changed = true;
                    }
                    if let Some(c) = st.bg {
                        let mut rgbv = [c.0, c.1, c.2];
                        if ui.color_edit_button_srgb(&mut rgbv).changed() {
                            st.bg = Some(rustpy_highlight::Rgb(rgbv[0], rgbv[1], rgbv[2]));
                            changed = true;
                        }
                    }
                });
                changed |= ui.checkbox(&mut st.bold, "Bold").changed();
                changed |= ui.checkbox(&mut st.italic, "Italic").changed();
                changed |= ui.checkbox(&mut st.underline, "Underline").changed();
                if changed {
                    self.scheme.styles.insert(tag, st);
                }
                ui.label(egui::RichText::new("Changes apply immediately; use Save As… to keep them as a custom scheme.").color(theme.text_dim).small());
            } else {
                ui.label(egui::RichText::new("Select an attribute to edit its colors").color(theme.text_dim));
            }
            ui.separator();
            ui.label(egui::RichText::new("Editor colors").strong());
            let ed = &mut self.scheme.editor;
            for (label, c) in [("Background", &mut ed.background), ("Foreground", &mut ed.foreground), ("Caret row", &mut ed.caret_row), ("Selection", &mut ed.selection), ("Line numbers", &mut ed.line_number), ("Gutter", &mut ed.gutter_background)] {
                ui.horizontal(|ui| {
                    let mut v = [c.0, c.1, c.2];
                    if ui.color_edit_button_srgb(&mut v).changed() {
                        *c = rustpy_highlight::Rgb(v[0], v[1], v[2]);
                    }
                    ui.label(label);
                });
            }
        });
    }

    fn page_code_style(&mut self, ui: &mut egui::Ui) {
        let e = &mut self.settings.editor;
        ui.heading("Tabs and Indents");
        ui.checkbox(&mut e.use_tab_character, "Use tab character");
        ui.horizontal(|ui| {
            ui.label("Tab size");
            ui.add(egui::Slider::new(&mut e.tab_size, 1..=8));
        });
        ui.horizontal(|ui| {
            ui.label("Indent");
            ui.add(egui::Slider::new(&mut e.indent_size, 1..=8));
        });
        ui.heading("Wrapping and Braces");
        ui.horizontal(|ui| {
            ui.label("Hard wrap at (columns)");
            ui.add(egui::Slider::new(&mut e.right_margin, 40..=200));
        });
        ui.horizontal(|ui| {
            ui.label("Visual guides (comma separated)");
            let mut text = e.visual_guides.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(", ");
            if ui.text_edit_singleline(&mut text).changed() {
                e.visual_guides = text.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            }
        });
        ui.heading("Formatter");
        let cs = &mut self.settings.code_style;
        ui.horizontal(|ui| {
            ui.label("Quote style");
            for (label, v) in [("Preserve", "preserve"), ("Double", "double"), ("Single", "single")] {
                if ui.selectable_label(cs.quote_style == v, label).clicked() {
                    cs.quote_style = v.into();
                }
            }
        });
        ui.checkbox(&mut cs.magic_trailing_comma, "Magic trailing comma (one element per line when a trailing comma is present)");
        ui.horizontal(|ui| {
            ui.label("Blank lines around top-level definitions");
            ui.add(egui::Slider::new(&mut cs.blank_lines_top_level, 0..=3));
        });
        ui.horizontal(|ui| {
            ui.label("Blank lines around methods");
            ui.add(egui::Slider::new(&mut cs.blank_lines_in_class, 0..=2));
        });
        ui.horizontal(|ui| {
            ui.label("Engine");
            for (label, v) in [("Built-in", "builtin"), ("Black", "black"), ("Ruff", "ruff"), ("autopep8", "autopep8"), ("yapf", "yapf")] {
                if ui.selectable_label(cs.formatter == v, label).clicked() {
                    cs.formatter = v.into();
                }
            }
        });
        if cs.formatter != "builtin" {
            ui.horizontal(|ui| {
                ui.label("Extra arguments");
                ui.add(egui::TextEdit::singleline(&mut cs.formatter_args).desired_width(300.0));
            });
            ui.label(egui::RichText::new(format!("Runs `python -m {}` from the project interpreter on the file text (install it in the interpreter).", cs.formatter)).color(self.theme.text_dim).small());
        }
        ui.checkbox(&mut cs.format_on_save, "Reformat code on save");
        ui.checkbox(&mut cs.optimize_imports_on_save, "Optimize imports on save");
        ui.add_space(8.0);
        ui.heading("Copyright");
        let cp = &mut self.settings.copyright;
        ui.checkbox(&mut cp.enabled, "Enable copyright notice (Code › Update Copyright)");
        ui.checkbox(&mut cp.add_to_new_files, "Add to new Python files");
        ui.add(egui::TextEdit::multiline(&mut cp.text).desired_rows(3).desired_width(f32::INFINITY));
        ui.label(egui::RichText::new("Variables: $today.year, $today.date, $project, $user, $file").color(self.theme.text_dim).small());
    }

    fn page_inlay_hints(&mut self, ui: &mut egui::Ui) {
        let before = (self.settings.editor.inlay_parameter_hints, self.settings.editor.inlay_type_hints);
        ui.heading("Python");
        ui.checkbox(&mut self.settings.editor.inlay_parameter_hints, "Parameter names at call sites");
        ui.checkbox(&mut self.settings.editor.inlay_type_hints, "Inferred types of local variables");
        if before != (self.settings.editor.inlay_parameter_hints, self.settings.editor.inlay_type_hints) {
            for t in &mut self.tabs {
                t.state.semantic_version = None;
            }
        }
    }

    fn page_inspections(&mut self, ui: &mut egui::Ui) {
        let before = self.settings.inspections.clone();
        let i = &mut self.settings.inspections;
        ui.heading("Python");
        ui.checkbox(&mut i.unresolved_references, "Unresolved references (always on)");
        ui.checkbox(&mut i.type_checker, "Type checker: incompatible types, wrong argument counts (always on)");
        ui.checkbox(&mut i.unused_imports, "Unused import statement");
        ui.checkbox(&mut i.unused_variables, "Unused local variable");
        ui.checkbox(&mut i.pep8, "PEP 8 coding style violation (line length, whitespace)");
        ui.checkbox(&mut i.naming, "PEP 8 naming convention violation");
        ui.checkbox(&mut i.code_smells, "Code smells: unreachable code, redeclarations, mutable defaults, shadowed builtins, statement has no effect, …");
        ui.checkbox(&mut i.security, "Security: eval/exec, shell=True, unsafe deserialization, hardcoded secrets, os.system, mktemp");
        ui.checkbox(&mut i.compatibility, "Python version compatibility (uses the project interpreter version)");
        ui.checkbox(&mut i.missing_docstrings, "Missing or empty docstring (off by default)");
        ui.checkbox(&mut i.grammar, "Grammar (comments, docstrings, Markdown, commit messages)");
        ui.checkbox(&mut i.spelling, "Spelling (typos in identifiers, comments, strings and text files)");
        if before != self.settings.inspections {
            for t in &mut self.tabs {
                t.state.semantic_version = None;
            }
        }
    }

    fn page_live_templates(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let path = Settings::config_dir().join("live_templates.json");
        ui.horizontal(|ui| {
            if ui.button("+ Add").clicked() {
                self.settings_ui.template_draft = Some(LiveTemplate { abbreviation: "abbr".into(), description: "New template".into(), template: "$END$".into(), contexts: vec![TemplateContext::Any], group: "user".into(), ..Default::default() });
                self.settings_ui.template_selected = None;
            }
            if let Some(sel) = self.settings_ui.template_selected.clone() {
                if ui.button("Edit").clicked() {
                    self.settings_ui.template_draft = self.templates.iter().find(|t| t.abbreviation == sel).cloned();
                }
                if ui.button("Remove / Restore builtin").clicked() {
                    let mut user = rustpy_templates::load_user_templates(&path);
                    user.retain(|t| t.abbreviation != sel);
                    let _ = rustpy_templates::save_user_templates(&path, &user);
                    self.templates = super::load_templates();
                    self.settings_ui.template_selected = None;
                }
            }
            ui.label(egui::RichText::new(path.display().to_string()).color(theme.text_dim).small());
        });
        ui.separator();
        if let Some(mut draft) = self.settings_ui.template_draft.take() {
            egui::Grid::new("tpl_edit").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Abbreviation");
                ui.text_edit_singleline(&mut draft.abbreviation);
                ui.end_row();
                ui.label("Description");
                ui.text_edit_singleline(&mut draft.description);
                ui.end_row();
                ui.label("Template text");
                ui.add(egui::TextEdit::multiline(&mut draft.template).font(egui::TextStyle::Monospace).desired_rows(6).desired_width(420.0));
                ui.end_row();
                ui.label("Applicable in");
                ui.horizontal(|ui| {
                    for (label, c) in [("Any", TemplateContext::Any), ("Statement", TemplateContext::Statement), ("Expression", TemplateContext::Expression), ("Class body", TemplateContext::ClassBody)] {
                        let mut on = draft.contexts.contains(&c);
                        if ui.checkbox(&mut on, label).changed() {
                            if on {
                                draft.contexts.push(c);
                            } else {
                                draft.contexts.retain(|x| *x != c);
                            }
                        }
                    }
                });
                ui.end_row();
            });
            ui.label(egui::RichText::new("Variables: $NAME$, $END$ (caret), $SELECTION$ (surround). Functions: date(), time(), user(), fileName(), className(), functionName(), clipboard().").color(theme.text_dim).small());
            let mut keep = true;
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() && !draft.abbreviation.trim().is_empty() {
                    let mut user = rustpy_templates::load_user_templates(&path);
                    user.retain(|t| t.abbreviation != draft.abbreviation);
                    draft.group = "user".into();
                    user.push(draft.clone());
                    match rustpy_templates::save_user_templates(&path, &user) {
                        Ok(()) => {
                            self.templates = super::load_templates();
                            self.settings_ui.template_selected = Some(draft.abbreviation.clone());
                            keep = false;
                        }
                        Err(e) => self.settings_ui.message = Some(format!("Cannot save templates: {e}")),
                    }
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
            if keep {
                self.settings_ui.template_draft = Some(draft);
            }
            ui.separator();
        }
        egui::Grid::new("tpl_grid").num_columns(3).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
            ui.label(egui::RichText::new("Abbreviation").strong());
            ui.label(egui::RichText::new("Description").strong());
            ui.label(egui::RichText::new("Group").strong());
            ui.end_row();
            let mut list: Vec<(String, String, String)> = self.templates.iter().map(|t| (t.abbreviation.clone(), t.description.clone(), t.group.clone())).collect();
            list.sort();
            for (abbr, desc, group) in list {
                let selected = self.settings_ui.template_selected.as_deref() == Some(abbr.as_str());
                if ui.selectable_label(selected, egui::RichText::new(&abbr).monospace()).clicked() {
                    self.settings_ui.template_selected = Some(abbr.clone());
                }
                ui.label(desc);
                ui.label(egui::RichText::new(group).color(theme.text_dim));
                ui.end_row();
            }
        });
    }

    fn page_interpreter(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let Some(p) = &self.project else {
            ui.label("Open a project to configure its interpreter.");
            return;
        };
        let root = p.root.clone();
        let interpreters = p.interpreters.clone();
        let current = p.interpreter.as_ref().map(|i| i.path.clone());
        ui.heading("Python Interpreter");
        let mut select: Option<Interpreter> = None;
        egui::Grid::new("interp_grid").num_columns(3).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
            for i in &interpreters {
                let is_cur = current.as_deref() == Some(i.path.as_path());
                if ui.radio(is_cur, format!("Python {}", i.version)).clicked() && !is_cur {
                    select = Some(i.clone());
                }
                ui.label(egui::RichText::new(&i.kind).color(theme.text_dim));
                ui.label(egui::RichText::new(i.path.display().to_string()).color(theme.text_dim).small());
                ui.end_row();
            }
        });
        if interpreters.is_empty() {
            ui.label(egui::RichText::new("No interpreters found yet (discovery runs in the background).").color(theme.text_dim));
        }
        if let Some(i) = select {
            self.select_interpreter(i);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Add interpreter:");
            ui.add(egui::TextEdit::singleline(&mut self.settings_ui.interpreter_input).hint_text("/path/to/python").desired_width(320.0));
            if ui.button("Add").clicked() {
                let path = PathBuf::from(self.settings_ui.interpreter_input.trim());
                match rustpy_run::interpreter::probe(&path, "custom") {
                    Some(i) => {
                        if let Some(p) = &mut self.project {
                            p.interpreters.retain(|x| x.path != i.path);
                            p.interpreters.insert(0, i.clone());
                        }
                        self.select_interpreter(i);
                        self.settings_ui.message = Some("Interpreter added".into());
                    }
                    None => self.settings_ui.message = Some("Not a working Python interpreter".into()),
                }
            }
        });
        if ui.button("Add remote interpreter (SSH / Docker / WSL)…").clicked() {
            self.pending_dialog = Some(Dialog::RemoteInterpreter { kind: "ssh".into(), target: String::new(), python: "python3".into(), error: None });
        }
        ui.horizontal(|ui| {
            let venv = root.join(".venv");
            let running = self.settings_ui.venv_rx.is_some();
            if ui.add_enabled(!running && !venv.exists(), egui::Button::new("Create virtual environment (.venv)")).clicked() {
                let base = current.clone().unwrap_or_else(|| PathBuf::from("python3"));
                let (tx, rx) = crossbeam_channel::unbounded();
                let target = venv.clone();
                std::thread::spawn(move || {
                    let out = std::process::Command::new(&base).args(["-m", "venv"]).arg(&target).output();
                    let res = match out {
                        Ok(o) if o.status.success() => Ok(()),
                        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx.send(res);
                });
                self.settings_ui.venv_rx = Some(rx);
                self.settings_ui.venv_status = Some("Creating .venv…".into());
            }
            if venv.exists() {
                ui.label(egui::RichText::new(format!("{} exists", venv.display())).color(theme.text_dim));
            }
            if let Some(st) = &self.settings_ui.venv_status {
                ui.label(st);
            }
        });
        if let Some(rx) = &self.settings_ui.venv_rx {
            if let Ok(res) = rx.try_recv() {
                self.settings_ui.venv_rx = None;
                match res {
                    Ok(()) => {
                        self.settings_ui.venv_status = Some("Virtual environment created".into());
                        let py = root.join(".venv").join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
                        if let Some(i) = rustpy_run::interpreter::probe(&py, "venv") {
                            if let Some(p) = &mut self.project {
                                p.interpreters.insert(0, i.clone());
                            }
                            self.select_interpreter(i);
                        }
                    }
                    Err(e) => self.settings_ui.venv_status = Some(format!("venv failed: {e}")),
                }
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
    }

    fn page_terminal(&mut self, ui: &mut egui::Ui) {
        ui.heading("Application Settings");
        ui.horizontal(|ui| {
            ui.label("Shell path");
            if ui.add(egui::TextEdit::singleline(&mut self.settings.terminal.shell).hint_text("default: $SHELL").desired_width(320.0)).changed() {
                let sh = Some(self.settings.terminal.shell.clone()).filter(|s| !s.trim().is_empty());
                self.terminal_panel.shell = sh.clone();
            }
        });
        ui.checkbox(&mut self.settings.terminal.activate_virtualenv, "Activate virtualenv in new terminals");
        ui.label(egui::RichText::new("New terminal tabs use the configured shell; existing tabs keep running.").color(self.theme.text_dim).small());
    }

    fn page_vcs(&mut self, ui: &mut egui::Ui) {
        ui.heading("Git");
        ui.horizontal(|ui| {
            ui.label("Path to Git executable");
            ui.add(egui::TextEdit::singleline(&mut self.settings.vcs.git_executable).hint_text("git").desired_width(320.0));
            if ui.button("Test").clicked() {
                let exe = if self.settings.vcs.git_executable.trim().is_empty() { "git".to_string() } else { self.settings.vcs.git_executable.clone() };
                let out = std::process::Command::new(&exe).arg("--version").output();
                self.settings_ui.message = Some(match out {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
                    Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_string(),
                    Err(e) => e.to_string(),
                });
            }
        });
        ui.checkbox(&mut self.settings.vcs.confirm_before_push, "Confirm before push");
        if let Some(p) = &self.project {
            ui.label(egui::RichText::new(match &p.git { Some(_) => format!("Repository: {}", p.root.display()), None => "No Git repository in this project (Git › Enable Version Control Integration)".into() }).color(self.theme.text_dim).small());
        }
    }

    fn page_plugins(&mut self, ui: &mut egui::Ui) {
        ui.heading("Bundled");
        for (name, desc) in [("Python", "Language support: parser, type inference, inspections, refactorings"), ("Git", "Version control integration (libgit2)"), ("Terminal", "Embedded terminal emulator"), ("Debugger", "debugpy / DAP client"), ("Test Runner", "pytest and unittest"), ("Live Templates", "Live, surround and postfix templates"), ("Markdown", "Markdown preview (planned)"), ("Database Tools", "Pro feature (planned)"), ("HTTP Client", "Pro feature (planned)")] {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(name).strong());
                ui.label(egui::RichText::new(desc).color(self.theme.text_dim));
            });
        }
        ui.label(egui::RichText::new("Third-party plugins are not supported yet (roadmap §7).").color(self.theme.text_dim).small());
    }
}
