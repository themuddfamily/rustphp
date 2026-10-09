//! egui rendering and input handling for the editor (roadmap §1.1, §1.2).

use std::sync::Arc;

use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Align2, Color32, EventFilter, FontId, Galley, Pos2, Rect, Sense, Stroke, Vec2};
use rustpy_core::{Position, TextRange, TextSize};
use rustpy_highlight::{ColorScheme, HighlightTag};
use rustpy_settings::EditorSettings;
use rustpy_text::util::char_width;

use super::state::{Caret, EditOptions, EditorState};
use crate::actions::{Action, KeyChord, Keymap};
use crate::theme::{mono_family, rgb, UiTheme};

/// Per-tab view state that is not part of the document model.
pub struct EditorView {
    pub id: egui::Id,
    blink_anchor: f64,
    drag_anchor: Option<TextSize>,
    pub zoom_delta: f32,
    last_click_time: f64,
    click_count: u32,
}

impl EditorView {
    pub fn new(id: egui::Id) -> Self {
        Self { id, blink_anchor: 0.0, drag_anchor: None, zoom_delta: 0.0, last_click_time: -10.0, click_count: 0 }
    }
}

pub struct ViewConfig<'a> {
    pub scheme: &'a ColorScheme,
    pub theme: &'a UiTheme,
    pub settings: &'a EditorSettings,
    pub opts: &'a EditOptions,
    pub keymap: &'a Keymap,
    pub font_size: f32,
    pub search_highlights: &'a [TextRange],
    pub request_focus: bool,
}

/// Things the editor cannot handle itself and hands to the application.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewEvent {
    Action(Action),
    Zoom(f32),
}

struct LineLayout {
    line: usize,
    galley: Arc<Galley>,
    origin: Pos2,
    /// Display char index → source char index (only when the line has tabs).
    map: Option<Vec<usize>>,
}

/// Lays out and paints the editor; processes input. Returns app-level events.
pub fn show(ui: &mut egui::Ui, state: &mut EditorState, view: &mut EditorView, cfg: &ViewConfig) -> Vec<ViewEvent> {
    let mut events = Vec::new();
    let font_size = cfg.font_size;
    let font_id = FontId::new(font_size, mono_family(false, false));
    let (char_w, row_h) = ui.fonts_mut(|f| (f.glyph_width(&font_id, 'M'), f.row_height(&font_id)));
    let line_h = (row_h * cfg.settings.line_spacing).max(font_size + 2.0);
    let line_count = state.doc.line_count();
    let digits = line_count.max(1).to_string().len().max(2);
    let gutter_w = if cfg.settings.show_line_numbers { digits as f32 * char_w + 28.0 } else { 18.0 };
    let tab_size = cfg.opts.tab_size;

    let bg = rgb(cfg.scheme.editor.background);
    let avail = ui.available_rect_before_wrap();
    ui.painter().rect_filled(avail, 0.0, bg);

    // Approximate content width from the longest *visible-ish* line later; use
    // a generous estimate so horizontal scrolling works.
    let max_cols = estimate_max_columns(state, tab_size);
    let content_w = gutter_w + max_cols as f32 * char_w + 200.0;
    let extra_bottom = if cfg.settings.scroll_beyond_end { (avail.height() - line_h).max(0.0) } else { 0.0 };
    let content_h = line_count as f32 * line_h + extra_bottom + 4.0;

    let scroll = egui::ScrollArea::both().id_salt(view.id.with("scroll")).auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    scroll.show_viewport(ui, |ui, viewport| {
        ui.set_min_size(Vec2::new(content_w, content_h));
        let content_rect = ui.max_rect();
        let text_origin = Pos2::new(content_rect.left() + gutter_w, content_rect.top() + 2.0);
        let clip = ui.clip_rect();
        let painter = ui.painter().with_clip_rect(clip);
        let first_line = ((viewport.min.y - 2.0) / line_h).floor().max(0.0) as usize;
        let last_line = (((viewport.max.y - 2.0) / line_h).ceil() as usize + 1).min(line_count);

        // Interaction surface covering the whole content.
        let resp = ui.interact(content_rect, view.id, Sense::click_and_drag());
        if resp.hovered() {
            ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::Text);
        }
        if cfg.request_focus || resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        let focused = resp.has_focus();
        if focused {
            ui.memory_mut(|m| m.set_focus_lock_filter(view.id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
        }

        // ---- current line & selection backgrounds -----------------------
        let primary_line = state.doc.line_of(state.primary().head());
        if cfg.settings.highlight_current_line && !state.has_selection() {
            let y = text_origin.y + primary_line as f32 * line_h;
            painter.rect_filled(Rect::from_min_max(Pos2::new(clip.left(), y), Pos2::new(clip.right(), y + line_h)), 0.0, rgb(cfg.scheme.editor.caret_row));
        }

        // ---- layout visible lines ---------------------------------------
        let spans = state.highlight_spans().to_vec();
        let mut span_idx = spans.partition_point(|s| s.range.end() <= state.doc.line_range(first_line).start());
        let mut layouts: Vec<LineLayout> = Vec::with_capacity(last_line.saturating_sub(first_line));
        let default_color = rgb(cfg.scheme.editor.foreground);
        for line in first_line..last_line {
            let lr = state.doc.line_range(line);
            let text = state.doc.line_text(line);
            let (display, map) = expand_tabs(&text, tab_size);
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            // Build sections from spans intersecting this line.
            let mut pos = 0usize; // byte offset within source line
            let line_start = u32::from(lr.start()) as usize;
            let line_len = text.len();
            let mut local_spans = Vec::new();
            while span_idx < spans.len() && (u32::from(spans[span_idx].range.start()) as usize) < line_start + line_len {
                let s = spans[span_idx];
                let s_start = (u32::from(s.range.start()) as usize).max(line_start) - line_start;
                let s_end = (u32::from(s.range.end()) as usize).min(line_start + line_len) - line_start;
                if s_start < s_end {
                    local_spans.push((s_start, s_end, s.tag));
                }
                if u32::from(s.range.end()) as usize > line_start + line_len {
                    break; // span continues on the next line
                }
                span_idx += 1;
            }
            let push = |job: &mut LayoutJob, seg: &str, tag: Option<HighlightTag>| {
                if seg.is_empty() {
                    return;
                }
                let style = tag.map(|t| cfg.scheme.style(t)).unwrap_or_default();
                let color = style.fg.map(rgb).unwrap_or(default_color);
                let fmt = TextFormat { font_id: FontId::new(font_size, mono_family(style.bold, false)), color, italics: style.italic, underline: if style.underline { Stroke::new(1.0, color) } else { Stroke::NONE }, ..Default::default() };
                job.append(&expand_tabs_simple(seg, tab_size), 0.0, fmt);
            };
            for (s, e, tag) in local_spans {
                if pos < s {
                    push(&mut job, &text[pos..s], None);
                }
                push(&mut job, &text[s..e], Some(tag));
                pos = e;
            }
            if pos < line_len {
                push(&mut job, &text[pos..], None);
            }
            if job.sections.is_empty() {
                job.append("", 0.0, TextFormat { font_id: font_id.clone(), color: default_color, ..Default::default() });
            }
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let origin = Pos2::new(text_origin.x, text_origin.y + line as f32 * line_h);
            let _ = display;
            layouts.push(LineLayout { line, galley, origin, map });
        }

        // ---- selection ----------------------------------------------------
        let sel_color = if focused { rgb(cfg.scheme.editor.selection) } else { rgb(cfg.scheme.editor.selection_inactive) };
        for caret in &state.carets {
            if !caret.has_selection() {
                continue;
            }
            let r = caret.range();
            let start = state.doc.offset_to_position(r.start());
            let end = state.doc.offset_to_position(r.end());
            for line in (start.line as usize).max(first_line)..=(end.line as usize).min(last_line.saturating_sub(1)) {
                let Some(ll) = layouts.iter().find(|l| l.line == line) else { continue };
                let text = state.doc.line_text(line);
                let x0 = if line == start.line as usize { x_of_col(ll, &text, start.column as usize, tab_size) } else { 0.0 };
                let x1 = if line == end.line as usize { x_of_col(ll, &text, end.column as usize, tab_size) } else { ll.galley.size().x + char_w * 0.5 };
                let rect = Rect::from_min_max(Pos2::new(ll.origin.x + x0, ll.origin.y), Pos2::new(ll.origin.x + x1.max(x0 + 1.0), ll.origin.y + line_h));
                painter.rect_filled(rect, 0.0, sel_color);
            }
        }

        // ---- search highlights -------------------------------------------
        for r in cfg.search_highlights {
            let s = state.doc.offset_to_position(r.start());
            let e = state.doc.offset_to_position(r.end());
            if s.line != e.line {
                continue;
            }
            if let Some(ll) = layouts.iter().find(|l| l.line == s.line as usize) {
                let text = state.doc.line_text(s.line as usize);
                let x0 = x_of_col(ll, &text, s.column as usize, tab_size);
                let x1 = x_of_col(ll, &text, e.column as usize, tab_size);
                painter.rect_filled(Rect::from_min_max(Pos2::new(ll.origin.x + x0, ll.origin.y), Pos2::new(ll.origin.x + x1, ll.origin.y + line_h)), 2.0, rgb(cfg.scheme.editor.search_result_bg));
            }
        }

        // ---- matching brace ---------------------------------------------
        if cfg.settings.highlight_matching_brace && !state.has_selection() {
            if let Some((a, b)) = matching_brace(state, state.primary().head()) {
                for off in [a, b] {
                    let p = state.doc.offset_to_position(off);
                    if let Some(ll) = layouts.iter().find(|l| l.line == p.line as usize) {
                        let text = state.doc.line_text(p.line as usize);
                        let x0 = x_of_col(ll, &text, p.column as usize, tab_size);
                        let x1 = x_of_col(ll, &text, p.column as usize + 1, tab_size);
                        painter.rect_filled(Rect::from_min_max(Pos2::new(ll.origin.x + x0, ll.origin.y), Pos2::new(ll.origin.x + x1, ll.origin.y + line_h)), 2.0, rgb(cfg.scheme.editor.matched_brace_bg));
                    }
                }
            }
        }

        // ---- indent guides & right margin ----------------------------------
        if cfg.settings.show_right_margin {
            let x = text_origin.x + cfg.settings.right_margin as f32 * char_w;
            painter.line_segment([Pos2::new(x, clip.top()), Pos2::new(x, clip.bottom())], Stroke::new(1.0, rgb(cfg.scheme.editor.right_margin)));
        }
        if cfg.settings.show_indent_guides {
            let guide = Stroke::new(1.0, rgb(cfg.scheme.editor.indent_guide));
            for ll in &layouts {
                let levels = indent_levels(state, ll.line, cfg.opts.indent_size, tab_size);
                for lvl in 1..=levels {
                    let x = ll.origin.x + (lvl * cfg.opts.indent_size) as f32 * char_w - (cfg.opts.indent_size as f32 * char_w) + 0.5;
                    painter.line_segment([Pos2::new(x, ll.origin.y), Pos2::new(x, ll.origin.y + line_h)], guide);
                }
            }
        }

        // ---- text -----------------------------------------------------------
        for ll in &layouts {
            painter.galley(Pos2::new(ll.origin.x, ll.origin.y + (line_h - ll.galley.size().y) / 2.0), ll.galley.clone(), default_color);
            if cfg.settings.show_whitespaces {
                let text = state.doc.line_text(ll.line);
                let mut col = 0usize;
                let ws = rgb(cfg.scheme.editor.whitespace);
                for c in text.chars() {
                    let w = char_width(c, tab_size, col);
                    let x = ll.origin.x + col as f32 * char_w;
                    let cy = ll.origin.y + line_h / 2.0;
                    if c == ' ' {
                        painter.circle_filled(Pos2::new(x + char_w / 2.0, cy), 1.0, ws);
                    } else if c == '\t' {
                        painter.line_segment([Pos2::new(x + 2.0, cy), Pos2::new(x + w as f32 * char_w - 2.0, cy)], Stroke::new(1.0, ws));
                    }
                    col += w;
                }
            }
        }

        // ---- carets -----------------------------------------------------------
        let time = ui.input(|i| i.time);
        let blink_on = !cfg.settings.caret_blinking || ((time - view.blink_anchor) * 1000.0 / cfg.settings.caret_blink_period_ms as f64) as u64 % 2 == 0;
        let mut primary_caret_rect = None;
        for (i, caret) in state.carets.iter().enumerate() {
            let p = state.doc.offset_to_position(caret.head());
            let line = p.line as usize;
            let y = text_origin.y + line as f32 * line_h;
            let x = match layouts.iter().find(|l| l.line == line) {
                Some(ll) => ll.origin.x + x_of_col(ll, &state.doc.line_text(line), p.column as usize, tab_size),
                None => text_origin.x + p.column as f32 * char_w,
            };
            let rect = if cfg.settings.block_caret || state.overwrite_mode { Rect::from_min_size(Pos2::new(x, y), Vec2::new(char_w, line_h)) } else { Rect::from_min_size(Pos2::new(x - 1.0, y), Vec2::new(2.0, line_h)) };
            if i == 0 {
                primary_caret_rect = Some(rect);
            }
            if focused && blink_on {
                painter.rect_filled(rect, 0.0, rgb(cfg.scheme.editor.caret));
            }
        }
        if focused && cfg.settings.caret_blinking {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(cfg.settings.caret_blink_period_ms));
        }
        if let Some(rect) = primary_caret_rect {
            if state.scroll_to_caret {
                ui.scroll_to_rect(rect.expand2(Vec2::new(char_w * 2.0, line_h)), None);
                state.scroll_to_caret = false;
            }
            if focused {
                ui.ctx().output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: egui::IMEPurpose::Normal, rect: content_rect, cursor_rect: rect, should_interrupt_composition: false }));
            }
        }

        // ---- gutter (painted last so it covers horizontally scrolled text) ----
        let gutter_rect = Rect::from_min_max(Pos2::new(clip.left(), clip.top()), Pos2::new(clip.left() + gutter_w - 6.0, clip.bottom()));
        painter.rect_filled(gutter_rect, 0.0, rgb(cfg.scheme.editor.gutter_background));
        painter.line_segment([Pos2::new(gutter_rect.right(), clip.top()), Pos2::new(gutter_rect.right(), clip.bottom())], Stroke::new(1.0, rgb(cfg.scheme.editor.gutter_separator)));
        if cfg.settings.show_line_numbers {
            let num_font = FontId::new(font_size * 0.95, mono_family(false, false));
            for line in first_line..last_line {
                let y = text_origin.y + line as f32 * line_h + line_h / 2.0;
                let is_current = line == primary_line;
                let n = if cfg.settings.relative_line_numbers && !is_current { (line as i64 - primary_line as i64).unsigned_abs() as usize } else { line + 1 };
                let color = if is_current { rgb(cfg.scheme.editor.line_number_current) } else { rgb(cfg.scheme.editor.line_number) };
                painter.text(Pos2::new(gutter_rect.right() - 12.0, y), Align2::RIGHT_CENTER, n.to_string(), num_font.clone(), color);
            }
        }

        // ---- input ------------------------------------------------------------
        let pos_from_pointer = |pointer: Pos2| -> Position {
            let line = (((pointer.y - text_origin.y) / line_h).floor().max(0.0) as usize).min(line_count.saturating_sub(1));
            let col = match layouts.iter().find(|l| l.line == line) {
                Some(ll) => {
                    let rel = Vec2::new(pointer.x - ll.origin.x, (line_h / 2.0).max(0.0));
                    let display_col = ll.galley.cursor_from_pos(rel).index.0;
                    match &ll.map {
                        Some(map) => map.get(display_col).copied().unwrap_or(*map.last().unwrap_or(&0)),
                        None => display_col,
                    }
                }
                None => ((pointer.x - text_origin.x) / char_w).round().max(0.0) as usize,
            };
            Position::new(line as u32, col as u32)
        };

        let mods = ui.input(|i| i.modifiers);
        if resp.clicked_by(egui::PointerButton::Primary) || resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pointer) = resp.interact_pointer_pos() {
                let pos = pos_from_pointer(pointer);
                let off = state.doc.position_to_offset(pos);
                view.blink_anchor = time;
                if resp.clicked() {
                    if time - view.last_click_time < 0.4 {
                        view.click_count += 1;
                    } else {
                        view.click_count = 1;
                    }
                    view.last_click_time = time;
                } else {
                    view.click_count = 1;
                }
                match view.click_count {
                    2 => {
                        state.set_carets(vec![Caret::at(off)]);
                        state.select_word_at_carets();
                    }
                    n if n >= 3 => {
                        let lr = state.doc.line_range_with_newline(pos.line as usize);
                        state.set_carets(vec![Caret::new(lr.start(), lr.end())]);
                    }
                    _ => {
                        if mods.shift {
                            let mut p = state.primary();
                            p.sel.head = off;
                            p.goal_column = None;
                            let mut carets = state.carets.clone();
                            carets[0] = p;
                            state.set_carets(carets);
                        } else if mods.alt {
                            let mut carets = state.carets.clone();
                            carets.push(Caret::at(off));
                            state.set_carets(carets);
                        } else {
                            state.set_carets(vec![Caret::at(off)]);
                        }
                    }
                }
                view.drag_anchor = Some(if mods.shift { state.primary().sel.anchor } else { off });
                state.last_op = super::state::LastOp::Other;
                state.scroll_to_caret = false;
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) && view.click_count <= 1 {
            if let (Some(anchor), Some(pointer)) = (view.drag_anchor, ui.input(|i| i.pointer.interact_pos())) {
                let off = state.doc.position_to_offset(pos_from_pointer(pointer));
                let mut carets = state.carets.clone();
                carets[0] = Caret::new(anchor, off);
                state.set_carets(carets);
                state.scroll_to_caret = true;
            }
        }
        if resp.drag_stopped() {
            view.drag_anchor = None;
        }

        if focused {
            let zoom = ui.input(|i| i.zoom_delta()) - 1.0;
            if zoom != 0.0 && cfg.settings.mouse_wheel_zoom {
                events.push(ViewEvent::Zoom(zoom.signum()));
            }
            let evs = ui.input(|i| i.events.clone());
            for ev in evs {
                match ev {
                    egui::Event::Text(t) => {
                        if !mods.ctrl && !mods.alt {
                            state.insert_text(&t, cfg.opts);
                            view.blink_anchor = time;
                        }
                    }
                    egui::Event::Ime(egui::ImeEvent::Commit(t)) => {
                        state.insert_text(&t, cfg.opts);
                    }
                    egui::Event::Paste(t) => state.paste(&t, cfg.opts),
                    egui::Event::Copy => ui.ctx().copy_text(state.copy_text()),
                    egui::Event::Cut => {
                        let t = state.cut();
                        ui.ctx().copy_text(t);
                    }
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        let chord = KeyChord::new(key, modifiers);
                        if let Some(action) = cfg.keymap.lookup(chord) {
                            view.blink_anchor = time;
                            if !handle_editor_action(action, state, cfg.opts) {
                                events.push(ViewEvent::Action(action));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    events
}

/// Whether an action is handled inside the editor (as opposed to the app).
pub fn is_editor_action(action: Action) -> bool {
    use Action::*;
    matches!(
        action,
        CaretLeft | CaretRight | CaretUp | CaretDown | SelectLeft | SelectRight | SelectUp | SelectDown | CaretWordLeft | CaretWordRight | SelectWordLeft | SelectWordRight | CaretLineStart | CaretLineEnd | SelectLineStart | SelectLineEnd | CaretPageUp | CaretPageDown | SelectPageUp | SelectPageDown | CaretTextStart | CaretTextEnd | SelectTextStart | SelectTextEnd | Backspace | Delete | Enter | StartNewLine | StartNewLineBefore | IndentSelection | UnindentSelection | Escape | SelectAll | ExtendSelection | ShrinkSelection | AddSelectionForNextOccurrence | UnselectOccurrence | SelectAllOccurrences | AddCaretAbove | AddCaretBelow | DuplicateLine | DeleteLine | JoinLines | MoveLineUp | MoveStatementUp | MoveLineDown | MoveStatementDown | CommentLine | ToggleCase | DeleteToWordStart | DeleteToWordEnd | DeleteToLineStart | DeleteToLineEnd | ToggleInsertState | ToggleColumnSelectionMode | Undo | Redo
    )
}

/// Executes editor-local actions. Returns false if the action is not editor-local.
pub fn handle_editor_action(action: Action, state: &mut EditorState, opts: &EditOptions) -> bool {
    use Action::*;
    match action {
        CaretLeft => state.move_left(false),
        CaretRight => state.move_right(false),
        CaretUp => state.move_vertical(-1, false),
        CaretDown => state.move_vertical(1, false),
        SelectLeft => state.move_left(true),
        SelectRight => state.move_right(true),
        SelectUp => state.move_vertical(-1, true),
        SelectDown => state.move_vertical(1, true),
        CaretWordLeft => state.move_word_left(false, opts),
        CaretWordRight => state.move_word_right(false, opts),
        SelectWordLeft => state.move_word_left(true, opts),
        SelectWordRight => state.move_word_right(true, opts),
        CaretLineStart => state.move_line_start(false, opts),
        CaretLineEnd => state.move_line_end(false),
        SelectLineStart => state.move_line_start(true, opts),
        SelectLineEnd => state.move_line_end(true),
        CaretPageUp => state.page(false, false, opts),
        CaretPageDown => state.page(true, false, opts),
        SelectPageUp => state.page(false, true, opts),
        SelectPageDown => state.page(true, true, opts),
        CaretTextStart => state.move_doc_start(false),
        CaretTextEnd => state.move_doc_end(false),
        SelectTextStart => state.move_doc_start(true),
        SelectTextEnd => state.move_doc_end(true),
        Backspace => state.backspace(opts),
        Delete => state.delete_forward(),
        Enter => state.newline(opts),
        StartNewLine => state.start_new_line(opts),
        StartNewLineBefore => state.start_new_line_before(opts),
        IndentSelection => state.tab(opts),
        UnindentSelection => state.unindent_lines(opts),
        Escape => state.collapse_to_primary(),
        SelectAll => state.select_all(),
        ExtendSelection => state.extend_selection(),
        ShrinkSelection => state.shrink_selection(),
        AddSelectionForNextOccurrence => state.add_selection_for_next_occurrence(),
        UnselectOccurrence => state.unselect_occurrence(),
        SelectAllOccurrences => state.select_all_occurrences(),
        AddCaretAbove => state.clone_caret(false),
        AddCaretBelow => state.clone_caret(true),
        DuplicateLine => state.duplicate(),
        DeleteLine => state.delete_lines(),
        JoinLines => state.join_lines(),
        MoveLineUp | MoveStatementUp => state.move_lines(false),
        MoveLineDown | MoveStatementDown => state.move_lines(true),
        CommentLine => state.toggle_line_comment(),
        ToggleCase => state.toggle_case(),
        DeleteToWordStart => state.delete_to_word_start(opts),
        DeleteToWordEnd => state.delete_to_word_end(opts),
        DeleteToLineStart => state.delete_to_line_start(),
        DeleteToLineEnd => state.delete_to_line_end(),
        ToggleInsertState => state.overwrite_mode = !state.overwrite_mode,
        ToggleColumnSelectionMode => state.column_mode = !state.column_mode,
        Undo => {
            state.undo();
        }
        Redo => {
            state.redo();
        }
        _ => return false,
    }
    true
}

fn expand_tabs(text: &str, tab_size: usize) -> (String, Option<Vec<usize>>) {
    if !text.contains('\t') {
        return (text.to_string(), None);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut map = Vec::with_capacity(text.len() + 8);
    let mut col = 0usize;
    for (ci, c) in text.chars().enumerate() {
        if c == '\t' {
            let w = tab_size - (col % tab_size);
            for _ in 0..w {
                out.push(' ');
                map.push(ci);
            }
            col += w;
        } else {
            out.push(c);
            map.push(ci);
            col += char_width(c, tab_size, col);
        }
    }
    map.push(text.chars().count());
    (out, Some(map))
}

fn expand_tabs_simple(seg: &str, tab_size: usize) -> String {
    if !seg.contains('\t') {
        return seg.to_string();
    }
    seg.replace('\t', &" ".repeat(tab_size))
}

/// X offset (pixels) of a source character column within a laid-out line.
fn x_of_col(ll: &LineLayout, text: &str, col: usize, tab_size: usize) -> f32 {
    let mut display_col = 0usize;
    let mut vis = 0usize;
    for c in text.chars().take(col) {
        let w = char_width(c, tab_size, vis);
        vis += w;
        display_col += if c == '\t' { w } else { 1 };
    }
    ll.galley.pos_from_cursor(CCursor::new(display_col)).min.x
}

fn estimate_max_columns(state: &EditorState, tab_size: usize) -> usize {
    let doc = &state.doc;
    let n = doc.line_count();
    // Sample for large files; exact for small ones.
    let step = (n / 2000).max(1);
    let mut max = 0;
    let mut i = 0;
    while i < n {
        let t = doc.line_text(i);
        let w = t.chars().fold(0, |c, ch| c + char_width(ch, tab_size, c));
        max = max.max(w);
        i += step;
    }
    max.max(80)
}

fn indent_levels(state: &EditorState, line: usize, indent_size: usize, tab_size: usize) -> usize {
    let text = state.doc.line_text(line);
    let width = if text.trim().is_empty() {
        // Blank line: inherit the indent of the next non-blank line.
        let mut w = 0;
        for l in line + 1..(line + 50).min(state.doc.line_count()) {
            let t = state.doc.line_text(l);
            if !t.trim().is_empty() {
                w = rustpy_text::util::indent_width(&t, tab_size);
                break;
            }
        }
        w
    } else {
        rustpy_text::util::indent_width(&text, tab_size)
    };
    if indent_size == 0 {
        0
    } else {
        width / indent_size
    }
}

/// Finds the bracket pair at/before the caret: returns (open, close) offsets.
fn matching_brace(state: &EditorState, caret: TextSize) -> Option<(TextSize, TextSize)> {
    let doc = &state.doc;
    let candidates = [caret, doc.prev_boundary(caret)];
    for at in candidates {
        let Some(c) = doc.char_at(at) else { continue };
        let (open, close, forward) = match c {
            '(' => ('(', ')', true),
            '[' => ('[', ']', true),
            '{' => ('{', '}', true),
            ')' => ('(', ')', false),
            ']' => ('[', ']', false),
            '}' => ('{', '}', false),
            _ => continue,
        };
        let text = doc.text();
        let start = u32::from(at) as usize;
        let mut depth = 0i32;
        if forward {
            for (i, ch) in text[start..].char_indices() {
                if ch == open {
                    depth += 1;
                } else if ch == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((at, TextSize::new((start + i) as u32)));
                    }
                }
            }
        } else {
            for (i, ch) in text[..=start].char_indices().rev() {
                if ch == close {
                    depth += 1;
                } else if ch == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((TextSize::new(i as u32), at));
                    }
                }
            }
        }
    }
    None
}

#[allow(dead_code)]
fn _unused(_: Color32) {}
