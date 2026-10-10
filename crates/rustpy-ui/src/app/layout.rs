//! Tool-window layout and view modes (roadmap §5.1 "Tool windows framework",
//! "Appearance"). The layout (left and bottom tool windows, sizes, floating or
//! maximized, the last one used) is saved per project in `workspace.json` and
//! restored when the project opens. Alt+1 & co. show or hide the left tool
//! window of this project only; Hide All Tool Windows restores the previous
//! layout on the next press; Jump to Last Tool Window (F12), Commit (Alt+0),
//! Distraction-Free and Presentation modes; a confirmation before exiting
//! while processes run; and the memory indicator in the status bar.

use super::*;
use rustpy_settings::ToolWindowLayout;

/// A tool window, for Jump to Last Tool Window.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ToolRef {
    Left(LeftTool),
    Bottom(BottomTool),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum ViewMode {
    #[default]
    Normal,
    /// Only the editor (centered at the right margin) and the menu bar.
    DistractionFree,
    /// Distraction-free, full screen, without the menu bar, with larger editor text.
    Presentation,
}

/// Editor text size in Presentation mode (unless the zoom is already larger).
pub(super) const PRESENTATION_FONT_SIZE: f32 = 24.0;

/// Tool windows that are shown (stashed by Hide All Tool Windows and the view modes).
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    left: bool,
    bottom: Option<BottomTool>,
    ai: bool,
    learn: bool,
}

impl Shown {
    fn any(&self) -> bool {
        self.left || self.bottom.is_some() || self.ai || self.learn
    }
}

#[derive(Clone, Debug)]
struct ModeStash {
    shown: Shown,
    fullscreen: bool,
    zoom: f32,
}

/// The "Exit RustPy" question.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ExitPrompt {
    /// Processes that would be terminated ("Run 'main'", "2 terminal sessions", …).
    pub processes: Vec<String>,
    pub dont_ask: bool,
}

pub(super) struct LayoutState {
    /// The left tool window (Project, Structure or Bookmarks) is shown.
    pub left_visible: bool,
    /// Sizes saved with the project; applied as the panels' sizes when it opens.
    pub left_width: f32,
    pub bottom_height: f32,
    /// What Hide All Tool Windows hid (the next press brings it back).
    hidden_all: Option<Shown>,
    pub last_tool: Option<ToolRef>,
    /// Tool windows shown last frame (to notice which one opened).
    seen: Option<(bool, LeftTool, Option<BottomTool>)>,
    pub view_mode: ViewMode,
    mode_stash: Option<ModeStash>,
    pub exit_prompt: Option<ExitPrompt>,
    /// Restored sizes replace egui's remembered panel sizes on the next frame.
    resize_panels: bool,
    /// Memory indicator: (sample time, resident bytes).
    memory: Option<(f64, Option<u64>)>,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self { left_visible: true, left_width: 260.0, bottom_height: 300.0, hidden_all: None, last_tool: None, seen: None, view_mode: ViewMode::Normal, mode_stash: None, exit_prompt: None, resize_panels: false, memory: None }
    }
}

/// Bottom tool windows a saved layout can name (by title).
const BOTTOM_TOOLS: &[BottomTool] = &[
    BottomTool::Terminal,
    BottomTool::Run,
    BottomTool::Debug,
    BottomTool::Tests,
    BottomTool::Packages,
    BottomTool::Hierarchy,
    BottomTool::Services,
    BottomTool::Coverage,
    BottomTool::Profiler,
    BottomTool::HttpClient,
    BottomTool::Database,
    BottomTool::Diagram,
    BottomTool::Endpoints,
    BottomTool::Problems,
    BottomTool::Todo,
    BottomTool::PythonConsole,
    BottomTool::Git,
    BottomTool::Find,
    BottomTool::Notifications,
];

const LEFT_TOOLS: [(LeftTool, &str); 3] = [(LeftTool::Project, "Project"), (LeftTool::Structure, "Structure"), (LeftTool::Bookmarks, "Bookmarks")];

pub(super) fn bottom_tool_by_title(title: &str) -> Option<BottomTool> {
    BOTTOM_TOOLS.iter().copied().find(|t| t.title() == title)
}

fn left_tool_name(tool: LeftTool) -> &'static str {
    LEFT_TOOLS.iter().find(|(t, _)| *t == tool).map(|(_, n)| *n).unwrap_or("Project")
}

fn left_tool_by_name(name: &str) -> Option<LeftTool> {
    LEFT_TOOLS.iter().find(|(_, n)| *n == name).map(|(t, _)| *t)
}

fn tool_ref_id(t: ToolRef) -> String {
    match t {
        ToolRef::Left(l) => format!("left:{}", left_tool_name(l)),
        ToolRef::Bottom(b) => format!("bottom:{}", b.title()),
    }
}

fn tool_ref_by_id(id: &str) -> Option<ToolRef> {
    if let Some(name) = id.strip_prefix("left:") {
        return left_tool_by_name(name).map(ToolRef::Left);
    }
    id.strip_prefix("bottom:").and_then(bottom_tool_by_title).map(ToolRef::Bottom)
}

/// Zoom for Presentation mode: editor text of at least [`PRESENTATION_FONT_SIZE`]
/// and at least 4 points larger than now.
pub(super) fn presentation_zoom(base_font: f32, zoom: f32) -> f32 {
    (PRESENTATION_FONT_SIZE - base_font).max(zoom + 4.0)
}

/// Resident memory of this process in bytes.
pub(super) fn resident_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        parse_vm_rss(&std::fs::read_to_string("/proc/self/status").ok()?)
    }
    #[cfg(windows)]
    {
        windows_working_set()
    }
    #[cfg(target_os = "macos")]
    {
        macos_resident_size()
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        None
    }
}

/// `VmRSS` of a `/proc/<pid>/status` text, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_vm_rss(status: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.trim_start_matches("VmRSS:").trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

#[cfg(windows)]
fn windows_working_set() -> Option<u64> {
    /// `PROCESS_MEMORY_COUNTERS` (psapi.h).
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
    // SAFETY: the pseudo handle of the current process and a correctly sized struct.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (ok != 0).then_some(c.working_set_size as u64)
}

#[cfg(target_os = "macos")]
fn macos_resident_size() -> Option<u64> {
    /// `struct proc_taskinfo` (sys/proc_info.h).
    #[repr(C)]
    #[derive(Default)]
    struct TaskInfo {
        virtual_size: u64,
        resident_size: u64,
        total_user: u64,
        total_system: u64,
        threads_user: u64,
        threads_system: u64,
        policy: i32,
        faults: i32,
        pageins: i32,
        cow_faults: i32,
        messages_sent: i32,
        messages_received: i32,
        syscalls_mach: i32,
        syscalls_unix: i32,
        csw: i32,
        threadnum: i32,
        numrunning: i32,
        priority: i32,
    }
    const PROC_PIDTASKINFO: i32 = 4;
    extern "C" {
        fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut std::ffi::c_void, size: i32) -> i32;
    }
    let mut info = TaskInfo::default();
    let size = std::mem::size_of::<TaskInfo>() as i32;
    // SAFETY: the buffer is a correctly sized `proc_taskinfo`.
    let n = unsafe { proc_pidinfo(std::process::id() as i32, PROC_PIDTASKINFO, 0, (&mut info as *mut TaskInfo).cast(), size) };
    (n == size).then_some(info.resident_size)
}

/// "312 MB" / "1.4 GB".
pub(super) fn format_memory(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

impl IdeApp {
    fn shown_tool_windows(&self) -> Shown {
        Shown { left: self.layout.left_visible, bottom: self.bottom, ai: self.ai_panel.visible, learn: self.learn.visible }
    }

    fn show_tool_windows(&mut self, s: &Shown) {
        self.layout.left_visible = s.left;
        self.bottom = s.bottom;
        self.ai_panel.visible = s.ai;
        self.learn.visible = s.learn;
    }

    fn hide_tool_windows(&mut self) {
        self.show_tool_windows(&Shown { left: false, bottom: None, ai: false, learn: false });
        self.focus_editor = true;
    }

    /// The layout to save: what Hide All Tool Windows or a view mode hid counts as shown.
    pub(super) fn tool_window_layout(&self) -> ToolWindowLayout {
        let shown = self.layout.mode_stash.as_ref().map(|m| m.shown.clone()).or_else(|| self.layout.hidden_all.clone()).unwrap_or_else(|| self.shown_tool_windows());
        let bottom_tab = shown.bottom.or(match self.layout.last_tool {
            Some(ToolRef::Bottom(t)) => Some(t),
            _ => None,
        });
        ToolWindowLayout {
            project_visible: shown.left,
            project_width: self.layout.left_width,
            structure_visible: self.left_tool == LeftTool::Structure,
            bottom_visible: shown.bottom.is_some(),
            bottom_height: self.layout.bottom_height,
            bottom_tab: bottom_tab.unwrap_or(BottomTool::Terminal).title().to_string(),
            left_tool: left_tool_name(self.left_tool).to_string(),
            bottom_floating: self.floating_bottom,
            bottom_maximized: self.bottom_maximized,
            last_tool: self.layout.last_tool.map(tool_ref_id).unwrap_or_default(),
        }
    }

    /// Applies a project's saved layout (when the project opens).
    pub(super) fn restore_tool_window_layout(&mut self, l: &ToolWindowLayout) {
        self.layout.view_mode = ViewMode::Normal;
        self.layout.mode_stash = None;
        self.layout.hidden_all = None;
        self.layout.left_visible = l.project_visible;
        self.left_tool = left_tool_by_name(&l.left_tool).unwrap_or(if l.structure_visible { LeftTool::Structure } else { LeftTool::Project });
        self.bottom = if l.bottom_visible { bottom_tool_by_title(&l.bottom_tab) } else { None };
        self.floating_bottom = l.bottom_floating && self.bottom.is_some();
        self.bottom_maximized = l.bottom_maximized;
        self.layout.left_width = if l.project_width.is_finite() { l.project_width.clamp(140.0, 1200.0) } else { 260.0 };
        self.layout.bottom_height = if l.bottom_height.is_finite() { l.bottom_height.clamp(80.0, 1600.0) } else { 300.0 };
        self.layout.last_tool = tool_ref_by_id(&l.last_tool);
        self.layout.seen = None;
        self.layout.resize_panels = true;
    }

    /// Alt+1 / Alt+2 / Alt+7: shows `tool` on the left, or hides the left tool
    /// window when `tool` is already shown there.
    pub(super) fn toggle_left_tool(&mut self, tool: LeftTool) {
        if self.layout.left_visible && self.left_tool == tool {
            self.layout.left_visible = false;
            self.focus_editor = true;
        } else {
            self.left_tool = tool;
            self.layout.left_visible = true;
        }
    }

    /// Ctrl+Shift+F12: hides every tool window; the next press restores them.
    pub(super) fn hide_all_tool_windows(&mut self) {
        let shown = self.shown_tool_windows();
        if shown.any() {
            self.layout.hidden_all = Some(shown);
            self.hide_tool_windows();
        } else if let Some(s) = self.layout.hidden_all.take() {
            self.show_tool_windows(&s);
        }
    }

    /// F12: opens and focuses the tool window used last (Project when none was).
    pub(super) fn jump_to_last_tool_window(&mut self) {
        match self.layout.last_tool.unwrap_or(ToolRef::Left(LeftTool::Project)) {
            ToolRef::Left(t) => {
                self.left_tool = t;
                self.layout.left_visible = true;
            }
            ToolRef::Bottom(t) => {
                self.bottom = Some(t);
                match t {
                    BottomTool::Terminal => self.terminal_panel.request_focus(),
                    BottomTool::PythonConsole => self.py_console.request_focus(),
                    _ => {}
                }
            }
        }
        self.focus_editor = false;
    }

    /// Alt+0: the Commit view (Git › Local Changes); hides it when it is shown.
    pub(super) fn toggle_commit_view(&mut self) {
        if self.bottom == Some(BottomTool::Git) && self.git_panel.tab == crate::git_panel::GitTab::LocalChanges {
            self.bottom = None;
            self.focus_editor = true;
            return;
        }
        self.bottom = Some(BottomTool::Git);
        self.git_panel.tab = crate::git_panel::GitTab::LocalChanges;
        self.git_panel.focus_message = true;
        if let Some(p) = &self.project {
            if let Some(g) = &p.git {
                self.git_panel.refresh(g, 0.0);
            }
        }
    }

    /// View › Appearance › Enter/Exit Distraction Free or Presentation Mode.
    pub(super) fn toggle_view_mode(&mut self, mode: ViewMode, ctx: &egui::Context) {
        if self.layout.view_mode == mode {
            self.exit_view_mode(ctx);
            return;
        }
        if self.layout.view_mode != ViewMode::Normal {
            self.exit_view_mode(ctx);
        }
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        self.layout.mode_stash = Some(ModeStash { shown: self.shown_tool_windows(), fullscreen, zoom: self.zoom });
        self.hide_tool_windows();
        if mode == ViewMode::Presentation {
            if !fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
            self.zoom = presentation_zoom(self.settings.editor.font_size, self.zoom);
        }
        self.layout.view_mode = mode;
        let name = if mode == ViewMode::Presentation { "Presentation mode" } else { "Distraction-free mode" };
        self.set_status(format!("{name}: press Esc or use View › Appearance to exit"));
    }

    /// Leaves Distraction-Free or Presentation mode, restoring the previous layout.
    pub(super) fn exit_view_mode(&mut self, ctx: &egui::Context) {
        let mode = std::mem::take(&mut self.layout.view_mode);
        let Some(st) = self.layout.mode_stash.take() else { return };
        if mode == ViewMode::Presentation {
            if !st.fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            self.zoom = st.zoom;
        }
        self.show_tool_windows(&st.shown);
    }

    /// Menu text for the view-mode actions ("Exit …" while the mode is on).
    pub(super) fn view_mode_menu_text(&self, action: Action) -> &'static str {
        match (action, self.layout.view_mode) {
            (Action::ToggleDistractionFree, ViewMode::DistractionFree) => "Exit Distraction Free Mode",
            (Action::TogglePresentationMode, ViewMode::Presentation) => "Exit Presentation Mode",
            _ => action.text(),
        }
    }

    /// The menu bar is hidden in Presentation mode; toolbars, status bar and tool-window bars in both modes.
    pub(super) fn shows_menu_bar(&self) -> bool {
        self.layout.view_mode != ViewMode::Presentation
    }

    pub(super) fn shows_chrome(&self) -> bool {
        self.layout.view_mode == ViewMode::Normal
    }

    /// Nothing else would take an Escape press (popups, dialogs, selections, a focused terminal).
    fn escape_is_free(&self, ctx: &egui::Context) -> bool {
        let popups_closed = matches!(self.dialog, Dialog::None) && !self.completion.visible && !self.find.visible && self.choice.is_none() && self.quick_doc.is_none() && self.param_info.is_none() && self.intentions.is_none() && !self.everywhere.visible && !self.find_in_files.visible && self.template_session.is_none() && self.inplace_rename.is_none() && self.layout.exit_prompt.is_none();
        let terminal_focused = (self.bottom == Some(BottomTool::Terminal) && self.terminal_panel.focused) || (self.bottom == Some(BottomTool::PythonConsole) && self.py_console.focused);
        let editor_plain = self.active.and_then(|i| self.tabs.get(i)).is_none_or(|t| t.state.carets.len() == 1 && !t.state.has_selection());
        let text_field = ctx.memory(|m| m.focused()).is_some_and(|id| self.active.and_then(|i| self.tabs.get(i)).is_none_or(|t| t.view.id != id));
        popups_closed && !terminal_focused && editor_plain && !text_field
    }

    /// Start of a frame: Escape leaves a view mode, and restored panel sizes take effect.
    pub(super) fn layout_frame_start(&mut self, ctx: &egui::Context) {
        if self.layout.resize_panels {
            self.layout.resize_panels = false;
            ctx.data_mut(|d| {
                d.remove::<egui::containers::panel::PanelState>(egui::Id::new("project_panel"));
                d.remove::<egui::containers::panel::PanelState>(egui::Id::new("bottom_tools"));
            });
        }
        if self.layout.view_mode != ViewMode::Normal && ctx.input(|i| i.key_pressed(egui::Key::Escape) && i.modifiers.is_none()) && self.escape_is_free(ctx) {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            self.exit_view_mode(ctx);
        }
    }

    /// End of a frame: notes which tool window opened or was clicked (Jump to Last
    /// Tool Window) and the panel sizes to save.
    pub(super) fn layout_frame_end(&mut self, ctx: &egui::Context) {
        let now = (self.layout.left_visible, self.left_tool, self.bottom);
        if let Some((was_left, was_tool, was_bottom)) = self.layout.seen {
            if let Some(b) = self.bottom.filter(|b| Some(*b) != was_bottom) {
                self.layout.last_tool = Some(ToolRef::Bottom(b));
            } else if self.layout.left_visible && (!was_left || was_tool != self.left_tool) {
                self.layout.last_tool = Some(ToolRef::Left(self.left_tool));
            }
        }
        self.layout.seen = Some(now);
        if self.layout.view_mode != ViewMode::Normal || self.project.is_none() {
            return;
        }
        let left = egui::containers::panel::PanelState::load(ctx, egui::Id::new("project_panel")).map(|s| s.outer_rect);
        let bottom = egui::containers::panel::PanelState::load(ctx, egui::Id::new("bottom_tools")).map(|s| s.outer_rect);
        if let Some(r) = left.filter(|_| self.layout.left_visible) {
            self.layout.left_width = r.width().round();
        }
        let docked_bottom = self.bottom.is_some() && !self.floating_bottom && !self.bottom_maximized;
        if let Some(r) = bottom.filter(|_| docked_bottom) {
            self.layout.bottom_height = r.height().round();
        }
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if let (Some(b), Some(r)) = (self.bottom, bottom.filter(|_| self.bottom.is_some() && !self.floating_bottom)) {
                    if r.contains(pos) {
                        self.layout.last_tool = Some(ToolRef::Bottom(b));
                    }
                }
                if let Some(r) = left.filter(|_| self.layout.left_visible) {
                    if r.contains(pos) {
                        self.layout.last_tool = Some(ToolRef::Left(self.left_tool));
                    }
                }
            }
        }
    }

    /// The central editor area: centered at the right margin in the view modes.
    pub(super) fn editor_area_for_view_mode(&mut self, ui: &mut egui::Ui) {
        if self.layout.view_mode == ViewMode::Normal {
            self.editor_area(ui);
            return;
        }
        let font = egui::FontId::new(self.font_size(), crate::theme::mono_family(false, false));
        let char_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'm'));
        let columns = self.settings.editor.right_margin.clamp(40, 400) as f32;
        let avail = ui.available_rect_before_wrap();
        let width = (columns * char_w + 8.0 * char_w + 32.0).min(avail.width());
        let rect = egui::Rect::from_center_size(avail.center(), egui::vec2(width, avail.height()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.editor_area(ui));
    }

    /// Tool-window bar on the left while the left tool window is hidden
    /// (Appearance › Show tool window bars): buttons that bring it back.
    pub(super) fn tool_window_stripe(&mut self, ui: &mut egui::Ui) {
        if self.layout.left_visible || self.project.is_none() || !self.settings.appearance.show_tool_window_bars || !self.shows_chrome() {
            return;
        }
        let theme = self.theme.clone();
        let mut open: Option<LeftTool> = None;
        egui::Panel::left("tool_window_stripe").resizable(false).exact_size(22.0).frame(egui::Frame::new().fill(theme.panel_bg)).show(ui, |ui| {
            let mut y = ui.max_rect().top() + 6.0;
            let x = ui.max_rect().center().x;
            for (tool, name) in LEFT_TOOLS {
                let galley = ui.painter().layout_no_wrap(name.to_string(), egui::FontId::proportional(12.0), theme.text);
                let h = galley.size().x + 12.0;
                let rect = egui::Rect::from_min_size(Pos2::new(ui.max_rect().left(), y), Vec2::new(22.0, h));
                let resp = ui.interact(rect, ui.id().with(name), Sense::click()).on_hover_text(format!("Show {name}"));
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                }
                // Text rotated a quarter turn, read bottom-up like PyCharm's stripes.
                let pos = Pos2::new(x - galley.size().y / 2.0, y + h - 6.0);
                ui.painter().add(egui::epaint::TextShape::new(pos, galley, theme.text).with_angle(-std::f32::consts::FRAC_PI_2));
                if resp.clicked() {
                    open = Some(tool);
                }
                y += h + 4.0;
            }
        });
        if let Some(t) = open {
            self.left_tool = t;
            self.layout.left_visible = true;
        }
    }

    // ----- exit confirmation -------------------------------------------------

    /// Processes that exiting would terminate.
    fn running_processes(&mut self) -> Vec<String> {
        let mut out: Vec<String> = self.run_panel.sessions.iter().filter(|s| s.is_running()).map(|s| format!("Run '{}'", s.name)).collect();
        if self.debug.as_ref().is_some_and(|d| d.is_active()) {
            out.push("Debug session".into());
        }
        if self.test_panel.is_running() {
            out.push("Tests".into());
        }
        if self.coverage_panel.is_running() {
            out.push("Coverage run".into());
        }
        if self.profiler_panel.is_running() {
            out.push("Profiler run".into());
        }
        if self.py_console.is_running() {
            out.push("Python Console".into());
        }
        let terminals = self.terminal_panel.tabs.iter_mut().map(|t| t.terminal.is_alive()).filter(|alive| *alive).count();
        if terminals > 0 {
            out.push(if terminals == 1 { "Terminal session".to_string() } else { format!("{terminals} terminal sessions") });
        }
        out
    }

    /// The question to ask before exiting, if any (Confirm before exiting, or processes running).
    fn exit_prompt_needed(&mut self) -> Option<ExitPrompt> {
        let processes = self.running_processes();
        (self.settings.confirm_exit || !processes.is_empty()).then_some(ExitPrompt { processes, dont_ask: false })
    }

    /// The window is closing (title bar, Alt+F4): asks first when needed. True
    /// when the close was cancelled for the question.
    pub(super) fn intercept_close(&mut self, ctx: &egui::Context) -> bool {
        if self.exit_requested {
            return false;
        }
        if self.layout.exit_prompt.is_none() {
            let Some(prompt) = self.exit_prompt_needed() else { return false };
            self.layout.exit_prompt = Some(prompt);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        true
    }

    /// File › Exit: the same questions as closing the window.
    pub(super) fn request_exit(&mut self) {
        match self.exit_prompt_needed() {
            Some(p) => self.layout.exit_prompt = Some(p),
            None => self.continue_exit(),
        }
    }

    /// Exits, asking about unsaved editors first.
    fn continue_exit(&mut self) {
        match self.tabs.iter().position(|t| t.state.doc.is_modified()) {
            Some(i) => self.dialog = Dialog::ConfirmClose { tab: i, then_exit: true },
            None => self.exit_requested = true,
        }
    }

    fn terminate_processes(&mut self) {
        for s in self.run_panel.sessions.iter_mut().filter(|s| s.is_running()) {
            s.stop();
        }
        if let Some(d) = &mut self.debug {
            if d.is_active() {
                d.stop();
            }
        }
        if self.test_panel.is_running() {
            self.test_panel.stop();
        }
        if let Some(run) = self.coverage_panel.run.as_mut().filter(|r| r.is_running()) {
            run.stop();
        }
        if let Some(run) = self.profiler_panel.run.as_mut().filter(|r| r.is_running()) {
            run.stop();
        }
        if self.py_console.is_running() {
            self.py_console.stop();
        }
        for t in &mut self.terminal_panel.tabs {
            t.terminal.kill();
        }
    }

    /// "Exit RustPy?" with the processes that would be terminated.
    pub(super) fn draw_exit_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.layout.exit_prompt.take() else { return };
        let theme = self.theme.clone();
        let mut decision: Option<bool> = None;
        egui::Window::new("Exit RustPy").collapsible(false).resizable(false).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            if prompt.processes.is_empty() {
                ui.label("Are you sure you want to exit RustPy?");
                ui.checkbox(&mut prompt.dont_ask, "Do not ask again");
            } else {
                ui.label(format!("{} still running:", if prompt.processes.len() == 1 { "A process is".to_string() } else { format!("{} processes are", prompt.processes.len()) }));
                for p in &prompt.processes {
                    ui.label(egui::RichText::new(format!("  • {p}")).color(theme.text));
                }
                ui.label("Terminate and exit?");
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = if prompt.processes.is_empty() { "Exit" } else { "Terminate and Exit" };
                if ui.button(label).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    decision = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(true) => {
                if prompt.dont_ask {
                    self.change_setting_now(|s| s.confirm_exit = false);
                }
                self.terminate_processes();
                self.continue_exit();
            }
            Some(false) => self.focus_editor = true,
            None => self.layout.exit_prompt = Some(prompt),
        }
    }

    // ----- status bar ----------------------------------------------------------

    /// Right end of the status bar: the notifications bell and the memory indicator.
    pub(super) fn status_bar_widgets(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let unread = self.notifications.unread();
        let color = if self.notifications.unread_errors() > 0 { theme.error } else if unread > 0 { theme.accent } else { theme.text_dim };
        let text = if unread > 0 { format!("🔔 {unread}") } else { "🔔".to_string() };
        if ui.add(egui::Label::new(egui::RichText::new(text).color(color)).sense(Sense::click())).on_hover_text(if unread > 0 { format!("{unread} unread notification(s): click to show them") } else { "Notifications".to_string() }).clicked() {
            self.toggle_bottom(BottomTool::Notifications);
        }
        if !self.settings.appearance.show_memory_indicator {
            self.layout.memory = None;
            return;
        }
        let now = ui.input(|i| i.time);
        if self.layout.memory.is_none_or(|(at, _)| now - at >= 2.0) {
            self.layout.memory = Some((now, resident_memory_bytes()));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
        if let Some((_, Some(bytes))) = self.layout.memory {
            ui.label(egui::RichText::new(format_memory(bytes)).color(theme.text_dim)).on_hover_text("Memory used by RustPy (resident set size)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_ids_round_trip() {
        for t in BOTTOM_TOOLS {
            assert_eq!(bottom_tool_by_title(t.title()), Some(*t));
            assert_eq!(tool_ref_by_id(&tool_ref_id(ToolRef::Bottom(*t))), Some(ToolRef::Bottom(*t)));
        }
        for (t, _) in LEFT_TOOLS {
            assert_eq!(tool_ref_by_id(&tool_ref_id(ToolRef::Left(t))), Some(ToolRef::Left(t)));
        }
        assert_eq!(bottom_tool_by_title("No Such Tool"), None);
        assert_eq!(tool_ref_by_id(""), None);
    }

    #[test]
    fn presentation_zoom_makes_text_large() {
        assert_eq!(presentation_zoom(13.0, 0.0), 11.0);
        assert_eq!(presentation_zoom(13.0, 10.0), 14.0, "at least 4 points more than the current zoom");
        assert_eq!(presentation_zoom(30.0, 0.0), 4.0);
    }

    #[test]
    fn memory_is_read_and_formatted() {
        assert_eq!(parse_vm_rss("Name:\trustpy\nVmRSS:\t  20480 kB\nVmSwap: 0 kB\n"), Some(20480 * 1024));
        assert_eq!(parse_vm_rss("Name: x\n"), None);
        assert_eq!(format_memory(312 * 1024 * 1024), "312 MB");
        assert_eq!(format_memory(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        assert!(resident_memory_bytes().is_some_and(|b| b > 1024 * 1024), "this test process uses more than 1 MB");
    }
}
