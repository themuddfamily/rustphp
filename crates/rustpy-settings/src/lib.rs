//! RustPy IDE — settings schema and persistence (roadmap §5, §0.3).
//!
//! IDE-level settings live in the user's config directory; per-project state
//! lives in `<project>/.rustpy/workspace.json` (the `.idea` equivalent).

pub mod editorconfig;
pub mod tasks;
pub mod bundle;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const APP_DIR_NAME: &str = "rustpy";
pub const PROJECT_DIR_NAME: &str = ".rustpy";

/// Appearance & Behavior → Appearance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// UI theme name: "Dark", "Light", "High Contrast".
    pub theme: String,
    pub ui_font_size: f32,
    pub show_tool_window_bars: bool,
    pub show_status_bar: bool,
    pub show_navigation_bar: bool,
    pub show_main_toolbar: bool,
    pub compact_mode: bool,
    pub show_memory_indicator: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self { theme: "Dark".into(), ui_font_size: 13.0, show_tool_window_bars: true, show_status_bar: true, show_navigation_bar: true, show_main_toolbar: true, compact_mode: false, show_memory_indicator: false }
    }
}

/// AI Assistant (Anthropic Messages API). The key is better kept in the
/// `ANTHROPIC_API_KEY` environment variable: a key stored here is plain text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub api_key: String,
    /// Model id; empty = the default (Claude Opus 5.5).
    pub model: String,
    /// 0 = default.
    pub max_tokens: u32,
    /// Empty = https://api.anthropic.com.
    pub base_url: String,
    pub refusal_fallback: bool,
}

/// Editor → General / Appearance / Font / Code Style basics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub font_family: String,
    pub font_size: f32,
    pub line_spacing: f32,
    pub enable_ligatures: bool,
    pub color_scheme: String,
    pub tab_size: usize,
    pub indent_size: usize,
    pub use_tab_character: bool,
    pub show_line_numbers: bool,
    pub relative_line_numbers: bool,
    pub show_whitespaces: bool,
    pub show_indent_guides: bool,
    pub highlight_current_line: bool,
    pub right_margin: usize,
    pub show_right_margin: bool,
    pub visual_guides: Vec<usize>,
    pub soft_wrap: bool,
    pub inlay_parameter_hints: bool,
    pub inlay_type_hints: bool,
    pub caret_blinking: bool,
    pub caret_blink_period_ms: u64,
    pub block_caret: bool,
    pub smooth_scrolling: bool,
    pub scroll_beyond_end: bool,
    pub highlight_matching_brace: bool,
    pub highlight_usages_on_caret_move: bool,
    pub strip_trailing_spaces_on_save: StripTrailing,
    pub ensure_newline_at_eof: bool,
    pub auto_indent: bool,
    pub auto_close_brackets: bool,
    pub auto_close_quotes: bool,
    pub surround_selection_on_typing: bool,
    pub smart_home_end: bool,
    pub smart_backspace: bool,
    pub camel_humps_words: bool,
    /// Smart Keys › Reformat on paste.
    pub reformat_on_paste: ReformatOnPaste,
    /// Smart Keys › Python: insert `self` (or `cls`) when typing `(` of a method.
    pub insert_self_in_methods: bool,
    /// Smart Keys: Tab jumps past an auto-inserted closing bracket or quote.
    pub jump_outside_brackets_with_tab: bool,
    /// Smart Keys › Python: typing `"""` inserts the closing triple quotes.
    pub auto_close_triple_quotes: bool,
    /// Smart Keys › Enter: Enter inside `"""|"""` under a `def` inserts a docstring stub.
    pub insert_docstring_stub: bool,
    pub show_breadcrumbs: bool,
    pub show_sticky_lines: bool,
    pub sticky_lines_limit: usize,
    /// Color (), [] and {} by nesting depth.
    pub rainbow_brackets: bool,
    pub show_inlay_hints: bool,
    pub code_folding: bool,
    pub fold_imports_by_default: bool,
    pub fold_docstrings_by_default: bool,
    pub mouse_wheel_zoom: bool,
    pub tab_limit: usize,
    pub mark_modified_tabs_with_asterisk: bool,
    pub open_in_preview_tab: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StripTrailing {
    None,
    #[default]
    ModifiedLines,
    All,
}

/// What happens to the indentation of pasted code.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ReformatOnPaste {
    /// Insert the text unchanged.
    None,
    /// Shift the pasted block to the caret's indentation (Python files).
    #[default]
    IndentBlock,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            font_family: "rustphp Mono".into(),
            font_size: 13.0,
            line_spacing: 1.2,
            enable_ligatures: false,
            color_scheme: "Darcula".into(),
            tab_size: 4,
            indent_size: 4,
            use_tab_character: false,
            show_line_numbers: true,
            relative_line_numbers: false,
            show_whitespaces: false,
            show_indent_guides: true,
            highlight_current_line: true,
            right_margin: 120,
            show_right_margin: true,
            visual_guides: Vec::new(),
            soft_wrap: false,
            inlay_parameter_hints: true,
            inlay_type_hints: true,
            caret_blinking: true,
            caret_blink_period_ms: 500,
            block_caret: false,
            smooth_scrolling: true,
            scroll_beyond_end: true,
            highlight_matching_brace: true,
            highlight_usages_on_caret_move: true,
            strip_trailing_spaces_on_save: StripTrailing::ModifiedLines,
            ensure_newline_at_eof: true,
            auto_indent: true,
            auto_close_brackets: true,
            auto_close_quotes: true,
            surround_selection_on_typing: true,
            smart_home_end: true,
            smart_backspace: true,
            camel_humps_words: false,
            reformat_on_paste: ReformatOnPaste::IndentBlock,
            insert_self_in_methods: true,
            jump_outside_brackets_with_tab: true,
            auto_close_triple_quotes: true,
            insert_docstring_stub: true,
            show_breadcrumbs: true,
            show_sticky_lines: true,
            sticky_lines_limit: 5,
            rainbow_brackets: false,
            show_inlay_hints: true,
            code_folding: true,
            fold_imports_by_default: false,
            fold_docstrings_by_default: false,
            mouse_wheel_zoom: true,
            tab_limit: 10,
            mark_modified_tabs_with_asterisk: true,
            open_in_preview_tab: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectionSettings {
    pub pep8: bool,
    pub unused_imports: bool,
    pub unused_variables: bool,
    pub unresolved_references: bool,
    pub type_checker: bool,
    pub security: bool,
    pub compatibility: bool,
    pub code_smells: bool,
    pub naming: bool,
    pub missing_docstrings: bool,
    /// Grammar checks in comments, docstrings, Markdown and commit messages.
    pub grammar: bool,
    /// Spelling (typos in identifiers, comments, strings, Markdown, plain text).
    pub spelling: bool,
}

impl Default for InspectionSettings {
    fn default() -> Self {
        Self { pep8: true, unused_imports: true, unused_variables: true, unresolved_references: true, type_checker: true, security: true, compatibility: true, code_smells: true, naming: true, missing_docstrings: false, grammar: true, spelling: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodeStyleSettings {
    /// "preserve" | "double" | "single".
    pub quote_style: String,
    pub magic_trailing_comma: bool,
    pub blank_lines_top_level: usize,
    pub blank_lines_in_class: usize,
    /// "builtin" | "black" | "ruff" | "autopep8" | "yapf".
    pub formatter: String,
    pub format_on_save: bool,
    pub optimize_imports_on_save: bool,
    /// Extra arguments for the external formatter.
    pub formatter_args: String,
}

impl Default for CodeStyleSettings {
    fn default() -> Self {
        Self { quote_style: "preserve".into(), magic_trailing_comma: true, blank_lines_top_level: 2, blank_lines_in_class: 1, formatter: "builtin".into(), format_on_save: false, optimize_imports_on_save: false, formatter_args: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefactoringSettings {
    pub rename_in_place: bool,
    pub search_in_comments: bool,
    pub prefer_from_imports: bool,
}

impl Default for RefactoringSettings {
    fn default() -> Self {
        Self { rename_in_place: true, search_in_comments: true, prefer_from_imports: true }
    }
}

/// Settings › Tools › External Tools entry. Macros: `$FilePath$`, `$FileDir$`, `$FileName$`,
/// `$FileNameWithoutExtension$`, `$ProjectFileDir$`, `$LineNumber$`, `$PyInterpreterDirectory$`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalTool {
    pub name: String,
    pub group: String,
    pub program: String,
    pub arguments: String,
    pub working_dir: String,
    pub show_console: bool,
}

/// Settings › Tools › File Watchers entry: runs a program when a matching file is saved.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileWatcher {
    pub name: String,
    /// Glob on the file name, e.g. `*.py`.
    pub pattern: String,
    pub program: String,
    pub arguments: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompletionPrefs {
    pub show_as_you_type: bool,
    pub case_sensitive: bool,
    pub match_middle: bool,
    pub hide_used: bool,
    pub auto_popup_delay_ms: u64,
    pub insert_parentheses: bool,
}

impl Default for CompletionPrefs {
    fn default() -> Self {
        Self { show_as_you_type: true, case_sensitive: false, match_middle: true, hide_used: false, auto_popup_delay_ms: 0, insert_parentheses: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CopyrightSettings {
    pub enabled: bool,
    /// Template with `$today.year`, `$project`, `$user`, `$file` variables.
    pub text: String,
    pub add_to_new_files: bool,
}

impl Default for CopyrightSettings {
    fn default() -> Self {
        Self { enabled: false, text: "Copyright (c) $today.year $user. All rights reserved.".into(), add_to_new_files: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// Shell executable; empty = system default.
    pub shell: String,
    /// Put the project interpreter's virtualenv on `PATH` in new terminal tabs
    /// (on by default, as in PyCharm). Stored under a new key: earlier builds
    /// saved this option as an unused `activate_virtualenv: false`.
    #[serde(rename = "activate_venv")]
    pub activate_virtualenv: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self { shell: String::new(), activate_virtualenv: true }
    }
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VcsSettings {
    /// Path to the git executable; empty = `git` on PATH.
    pub git_executable: String,
    pub confirm_before_push: bool,
}

/// Top-level IDE settings (stored once per user).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub editor: EditorSettings,
    pub keymap: String,
    /// Keymap overrides: `(action id, shortcuts)`; an empty list unbinds the action.
    pub custom_shortcuts: Vec<(String, Vec<String>)>,
    pub inspections: InspectionSettings,
    pub terminal: TerminalSettings,
    pub vcs: VcsSettings,
    /// Recorded editor macros: `(name, steps)` where a step is `action:<id>` or `text:<text>`.
    pub macros: Vec<(String, Vec<String>)>,
    pub code_style: CodeStyleSettings,
    pub copyright: CopyrightSettings,
    pub completion: CompletionPrefs,
    pub disabled_intentions: Vec<String>,
    pub refactoring: RefactoringSettings,
    pub external_tools: Vec<ExternalTool>,
    pub file_watchers: Vec<FileWatcher>,
    /// Browser command for "Open in Browser" (empty = system default).
    pub browser: String,
    /// Semantic highlighting of local variables and parameters ("rainbow").
    pub semantic_highlighting: bool,
    /// Action ids shown by the Quick List popup.
    pub quick_list: Vec<String>,
    /// Completed Learn IDE Features lessons.
    pub learned_lessons: Vec<String>,
    /// Docker CLI used by the Services tool window (empty = `docker` on PATH).
    pub docker_path: String,
    /// Run Python scripts/modules under the type collector (feeds code insight).
    pub collect_runtime_types: bool,
    /// Settings › Tools › AI Assistant.
    pub ai: AiSettings,
    /// Docstring format: "auto" | "plain" | "rest" | "epytext" | "google" | "numpy".
    pub docstring_format: String,
    pub recent_projects: Vec<PathBuf>,
    pub reopen_last_project: bool,
    pub confirm_exit: bool,
    pub show_tips_on_startup: bool,
    pub trusted_projects: Vec<PathBuf>,
}

impl Settings {
    pub fn config_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("RUSTPY_CONFIG_DIR") {
            return PathBuf::from(dir);
        }
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_DIR_NAME)
    }

    pub fn settings_path() -> PathBuf {
        Self::config_dir().join("settings.json")
    }

    /// Loads settings, falling back to defaults (merging unknown/missing fields).
    pub fn load() -> Settings {
        let path = Self::settings_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Settings>(&text) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("invalid settings file {}: {e}; using defaults", path.display());
                    Settings::default_with_flags()
                }
            },
            Err(_) => Settings::default_with_flags(),
        }
    }

    fn default_with_flags() -> Settings {
        Settings { keymap: "Default".into(), reopen_last_project: true, confirm_exit: true, show_tips_on_startup: false, ..Default::default() }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::settings_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn add_recent_project(&mut self, path: &Path) {
        let path = path.to_path_buf();
        self.recent_projects.retain(|p| p != &path);
        self.recent_projects.insert(0, path);
        self.recent_projects.truncate(25);
    }
}

/// Per-project workspace state (`.rustpy/workspace.json`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub open_files: Vec<OpenFileState>,
    pub active_file: Option<PathBuf>,
    pub expanded_dirs: Vec<PathBuf>,
    pub tool_windows: ToolWindowLayout,
    pub interpreter: Option<PathBuf>,
    /// Line breakpoints per file (1-based lines).
    pub breakpoints: Vec<(PathBuf, Vec<usize>)>,
    pub watches: Vec<String>,
    pub bookmarks: Vec<BookmarkState>,
    pub recent_files: Vec<PathBuf>,
    /// Directories marked as Sources Root (added to PYTHONPATH and import resolution).
    pub source_roots: Vec<PathBuf>,
    /// Directories excluded from the project view, search and analysis.
    pub excluded_dirs: Vec<PathBuf>,
    /// Run configurations started when the project opens (Startup Tasks).
    pub startup_tasks: Vec<String>,
    pub trusted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BookmarkState {
    pub path: PathBuf,
    /// 1-based line.
    pub line: usize,
    pub mnemonic: Option<char>,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenFileState {
    pub path: PathBuf,
    pub caret_line: u32,
    pub caret_column: u32,
    pub scroll_line: u32,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolWindowLayout {
    pub project_visible: bool,
    pub project_width: f32,
    pub structure_visible: bool,
    pub bottom_visible: bool,
    pub bottom_height: f32,
    pub bottom_tab: String,
}

impl Default for ToolWindowLayout {
    fn default() -> Self {
        Self { project_visible: true, project_width: 260.0, structure_visible: false, bottom_visible: false, bottom_height: 220.0, bottom_tab: "Terminal".into() }
    }
}

impl Workspace {
    pub fn path_for(project: &Path) -> PathBuf {
        project.join(PROJECT_DIR_NAME).join("workspace.json")
    }

    pub fn load(project: &Path) -> Workspace {
        std::fs::read_to_string(Self::path_for(project)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> anyhow::Result<()> {
        let path = Self::path_for(project);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rustpy-settings-test-{}", std::process::id()));
        std::env::set_var("RUSTPY_CONFIG_DIR", &dir);
        let mut s = Settings::load();
        assert_eq!(s.editor.tab_size, 4);
        s.editor.tab_size = 2;
        s.add_recent_project(Path::new("/tmp/p"));
        s.save().unwrap();
        let loaded = Settings::load();
        assert_eq!(loaded.editor.tab_size, 2);
        assert_eq!(loaded.recent_projects, vec![PathBuf::from("/tmp/p")]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_defaulted() {
        let s: Settings = serde_json::from_str(r#"{"editor": {"font_size": 15, "bogus": 1}, "future": true}"#).unwrap();
        assert_eq!(s.editor.font_size, 15.0);
        assert_eq!(s.editor.tab_size, 4);
    }

    #[test]
    fn terminal_activates_virtualenv_by_default() {
        assert!(Settings::default().terminal.activate_virtualenv);
        // Older builds saved the (then unused) option as `false` under its old key.
        let s: Settings = serde_json::from_str(r#"{"terminal": {"shell": "/bin/zsh", "activate_virtualenv": false}}"#).unwrap();
        assert!(s.terminal.activate_virtualenv);
        assert_eq!(s.terminal.shell, "/bin/zsh");
        let s: Settings = serde_json::from_str(r#"{"terminal": {"activate_venv": false}}"#).unwrap();
        assert!(!s.terminal.activate_virtualenv);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""activate_venv":false"#), "{json}");
    }
}
