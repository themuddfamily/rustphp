//! Bounded source-editor accessibility. The editor is an editable multiline
//! text control for assistive technology: it keeps the keyboard focus, owns
//! text runs for a window of lines around the viewport and the caret, and
//! carries the caret and selection as its text selection. A screen reader then
//! does what it does in every edit control: it echoes typed characters, reads
//! the line, word or character the caret moved to, reads selections, and offers
//! its review cursor (UIA Text pattern, AT-SPI Text, NSAccessibility text).
//! Only the window is exposed (never a whole large file); it moves in steps so
//! that scrolling and typing near its middle change nothing but the edited text.
//!
//! Because the screen reader reads caret moves itself, the live region no
//! longer repeats every move. It announces the position ("Line 12, column 4")
//! when the editor takes the focus, when the caret jumps more than one line,
//! and when a state the text control cannot express changes (several carets,
//! column selection mode, a virtual column).
//!
//! macOS keeps the earlier shape for now ([`native_text_control`]): the editor
//! is a group that announces every caret move with its line context, and the
//! text runs hang off a read-only Document child. On a hosted runner VoiceOver
//! read a focused editor text area's contents but not its caret moves, so the
//! text control would have taken the spoken caret away there. Native macOS
//! acceptance can opt in with `RUSTPHP_MACOS_NATIVE_EDITOR_TEXT=1`; this uses
//! the editable text shape, selection actions and native-only caret/typing
//! speech so the probes cannot pass through the group's live-region fallback.
use super::EditorState;
use egui::accesskit::{Node, Role, TextPosition, TextSelection};
use std::sync::Arc;

/// Lines exposed beyond the visible ones, before and after.
pub(crate) const TEXT_MARGIN_LINES: usize = 40;
/// Most lines exposed at once (large files stay cheap).
pub(crate) const TEXT_MAX_LINES: usize = 400;
/// Most characters of one line exposed; the caret line is windowed around the caret.
pub(crate) const LINE_MAX_CHARS: usize = 2000;
/// Characters per text run: AccessKit addresses word starts with `u8` indices.
pub(crate) const RUN_CHARS: usize = 200;

/// Where one laid-out document line is painted (egui points, like every
/// AccessKit bound egui sets; the root transform applies zoom and HiDPI).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineGeometry {
    /// Document line.
    pub line: usize,
    /// The painted line: all its visual rows, at the current scroll position.
    pub rect: egui::Rect,
    /// The screen x of each source column `0..=len` when the line is one plain
    /// row (no tabs, inlay hints, bidi reordering or wrapping): characters can
    /// then be placed exactly. `None` places runs on the whole line.
    pub columns: Option<Vec<f32>>,
}

/// Whether the editor is exposed as an editable text control (see the module
/// docs). Tests choose through the context so that both shapes are covered on
/// every platform.
pub(crate) fn native_text_control(ctx: &egui::Context) -> bool {
    #[cfg(test)]
    if let Some(native) = ctx.data(|d| d.get_temp::<bool>(egui::Id::new("a11y-editor-native"))) {
        return native;
    }
    let _ = ctx;
    #[cfg(target_os = "macos")]
    {
        // Explicit native acceptance mode: leave the proven group fallback as
        // the default until VoiceOver caret and typed-echo probes pass on a Mac.
        static NATIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *NATIVE.get_or_init(|| {
            std::env::var("RUSTPHP_MACOS_NATIVE_EDITOR_TEXT").is_ok_and(|value| value == "1")
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// The full caret announcement of the group-shaped editor: position, modes
/// and the text around the caret.
pub(crate) fn status(state: &EditorState) -> String {
    let caret = state.primary();
    let pos = state.doc.offset_to_position(caret.head());
    let line = state.doc.line_slice(pos.line as usize);
    let start = (pos.column as usize)
        .saturating_sub(80)
        .min(line.len_chars());
    let end = (start + 160).min(line.len_chars());
    let context: String = line.slice(start..end).chars().collect();
    let mut text = format!(
        "Line {}, column {}. {}. {} caret{}. Line context: {}",
        pos.line + 1,
        pos.column + 1,
        if state.doc.is_read_only() {
            "Read only"
        } else {
            "Editable"
        },
        state.carets.len(),
        if state.carets.len() == 1 { "" } else { "s" },
        context
    );
    if caret.sel.anchor != caret.sel.head {
        let anchor = state.doc.offset_to_position(caret.sel.anchor);
        text.push_str(&format!(
            ". Selection from line {}, column {}",
            anchor.line + 1,
            anchor.column + 1
        ));
    }
    if state.column_mode {
        text.push_str(". Column selection mode");
    }
    let virtual_head = state.virtual_caret(0).head;
    if virtual_head.column > pos.column {
        text.push_str(&format!(". Virtual column {}", virtual_head.column + 1));
    }
    text
}

/// The position announcement of a focused editor: what the text control
/// itself does not tell a screen reader.
pub(crate) fn position_status(state: &EditorState) -> String {
    let caret = state.primary();
    let pos = state.doc.offset_to_position(caret.head());
    let mut text = format!("Line {}, column {}", pos.line + 1, pos.column + 1);
    text.push_str(&mode_status(state));
    text
}

/// States with no text-control counterpart (empty for one ordinary caret).
fn mode_status(state: &EditorState) -> String {
    let mut text = String::new();
    if state.carets.len() != 1 {
        text.push_str(&format!(". {} carets", state.carets.len()));
    }
    if state.column_mode {
        text.push_str(". Column selection mode");
    }
    let pos = state.doc.offset_to_position(state.primary().head());
    let virtual_head = state.virtual_caret(0).head;
    if virtual_head.column > pos.column {
        text.push_str(&format!(". Virtual column {}", virtual_head.column + 1));
    }
    text
}

/// What the live region last said, and for which caret line and modes.
#[derive(Clone, Default)]
struct Announced {
    line: usize,
    modes: String,
    text: String,
}

/// The live-region text of a focused editor: the position when the focus
/// arrived, the caret jumped or a mode changed, otherwise unchanged (an
/// unchanged live region stays silent, so ordinary caret moves and typing
/// are left to the screen reader's own reading of the text control).
fn focused_announcement(ctx: &egui::Context, id: egui::Id, state: &EditorState) -> String {
    let memory = id.with("a11y-announced");
    let line = state.doc.offset_to_position(state.primary().head()).line as usize;
    let modes = mode_status(state);
    let previous = ctx.data(|d| d.get_temp::<Announced>(memory));
    if let Some(previous) = &previous {
        if previous.line.abs_diff(line) <= 1 && previous.modes == modes {
            let kept = Announced {
                line,
                ..previous.clone()
            };
            let text = kept.text.clone();
            ctx.data_mut(|d| d.insert_temp(memory, kept));
            return text;
        }
    }
    let text = position_status(state);
    ctx.data_mut(|d| {
        d.insert_temp(
            memory,
            Announced {
                line,
                modes,
                text: text.clone(),
            },
        );
    });
    text
}

pub(crate) fn editor(
    resp: &egui::Response,
    state: &EditorState,
    focused: bool,
    visible: Option<(usize, usize)>,
    geometry: &[LineGeometry],
) {
    let name = state
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|p| p.to_string_lossy())
        .unwrap_or_else(|| "Untitled".into());
    let name: String = name.chars().take(256).collect();
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Other,
            true,
            format!("Source editor: {name}"),
        )
    });
    let native = native_text_control(&resp.ctx);
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        if native {
            // No description: one that names the caret position changes when
            // the editor loses the focus, and Orca then speaks it over the
            // widget that took the focus. The text and the caret are the
            // control's own.
            node.set_role(Role::MultilineTextInput);
        } else {
            node.set_role(Role::Group);
            // While focused, the live region speaks every caret move; a
            // description changing in step would be spoken as well.
            if !focused {
                node.set_description(status(state));
            }
        }
        if state.doc.is_read_only() {
            node.set_read_only();
        }
    });
    text(resp, state, &name, native, visible, geometry);
    if !focused {
        resp.ctx
            .data_mut(|d| d.remove_temp::<Announced>(resp.id.with("a11y-announced")));
    } else if native {
        let text = focused_announcement(&resp.ctx, resp.id, state);
        crate::a11y::announce(&resp.ctx, resp.id, &text);
    } else {
        crate::a11y::announce(&resp.ctx, resp.id, &status(state));
    }
}

/// The inclusive line range exposed as text: the visible lines (or the caret's)
/// with a margin, always including the caret line, at most [`TEXT_MAX_LINES`].
pub(crate) fn text_window(state: &EditorState, visible: Option<(usize, usize)>) -> (usize, usize) {
    let count = state.doc.line_count().max(1);
    let caret = state.doc.offset_to_position(state.primary().head()).line as usize;
    let (first, last) = visible
        .map(|(a, b)| (a.min(b), a.max(b)))
        .unwrap_or((caret, caret));
    let first = first.min(caret).saturating_sub(TEXT_MARGIN_LINES);
    let last = (last.max(caret) + TEXT_MARGIN_LINES).min(count - 1);
    if last - first < TEXT_MAX_LINES {
        return (first, last);
    }
    // Too wide (the caret far from the viewport): centre on the caret.
    let first = caret
        .saturating_sub(TEXT_MAX_LINES / 2)
        .min(count.saturating_sub(TEXT_MAX_LINES));
    (first, (first + TEXT_MAX_LINES - 1).min(count - 1))
}

/// One exposed line: its first exposed column, its exposed character count
/// (without the newline) and its runs.
struct LineRuns {
    start: usize,
    len: usize,
    runs: Vec<egui::Id>,
    /// Characters of each run (the last may end with the newline).
    run_chars: Vec<usize>,
}

/// The text runs of one window, cached per document version and window.
struct TextCache {
    key: (u64, usize, usize, usize),
    lines: Vec<LineRuns>,
    nodes: Vec<(egui::Id, Node)>,
}

/// How a screen reader splits source text into words: identifiers (PHP
/// variables with their `$`) and numbers, operator runs (`=`, `->`, `===`, `<?`) and single punctuation
/// characters (`;`, `(`, `,`) are separate words; whitespace only separates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WordClass {
    Space,
    Word,
    Operator,
    Punctuation,
}

fn word_class(c: char) -> WordClass {
    if c.is_whitespace() {
        WordClass::Space
    } else if c.is_alphanumeric() || c == '_' || c == '$' {
        WordClass::Word
    } else if "=+-*/%<>!&|^~?:.@\\".contains(c) {
        WordClass::Operator
    } else {
        WordClass::Punctuation
    }
}

/// Whether a word starts at `c` after `before`.
fn starts_word(before: Option<char>, c: char) -> bool {
    let class = word_class(c);
    class != WordClass::Space
        && (class == WordClass::Punctuation || before.map(word_class) != Some(class))
}

/// The exposed columns `[start, end)` of `line`: all of it, or a window of
/// [`LINE_MAX_CHARS`] (around `caret_col` on the caret line).
fn line_span(len: usize, caret_col: Option<usize>) -> (usize, usize) {
    if len <= LINE_MAX_CHARS {
        return (0, len);
    }
    let start = caret_col
        .map(|c| {
            c.saturating_sub(LINE_MAX_CHARS / 2)
                .min(len - LINE_MAX_CHARS)
        })
        .unwrap_or(0);
    (start, start + LINE_MAX_CHARS)
}

fn build_runs(
    owner: egui::Id,
    state: &EditorState,
    first: usize,
    last: usize,
    caret: (usize, usize),
) -> (Vec<LineRuns>, Vec<(egui::Id, Node)>) {
    let count = state.doc.line_count().max(1);
    let mut lines = Vec::with_capacity(last + 1 - first);
    let mut nodes = Vec::new();
    for line in first..=last {
        let slice = state.doc.line_slice(line);
        let full = slice.len_chars();
        let (start, end) = line_span(full, (line == caret.0).then_some(caret.1));
        let mut chars: Vec<char> = slice.slice(start..end).chars().collect();
        let len = chars.len();
        if end == full && line + 1 < count {
            chars.push('\n');
        }
        let chunks: Vec<&[char]> = if chars.is_empty() {
            vec![&[][..]]
        } else {
            chars.chunks(RUN_CHARS).collect()
        };
        let ids: Vec<egui::Id> = (0..chunks.len())
            .map(|i| owner.with(("a11y-text-run", line, i)))
            .collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let mut node = Node::new(Role::TextRun);
            // Without a direction AccessKit computes no character boxes, so
            // AT-SPI range extents (Orca flat review) were invalid.
            node.set_text_direction(egui::accesskit::TextDirection::LeftToRight);
            node.set_value(chunk.iter().collect::<String>());
            node.set_character_lengths(
                chunk
                    .iter()
                    .map(|c| c.len_utf8() as u8)
                    .collect::<Vec<u8>>(),
            );
            let before = if i == 0 {
                start.checked_sub(1).and_then(|p| slice.get_char(p))
            } else {
                chunks[i - 1].last().copied()
            };
            let mut previous = before;
            let mut starts = Vec::new();
            for (k, c) in chunk.iter().enumerate() {
                if starts_word(previous, *c) {
                    starts.push(k as u8);
                }
                previous = Some(*c);
            }
            node.set_word_starts(starts);
            if i > 0 {
                node.set_previous_on_line(ids[i - 1].accesskit_id());
            }
            if i + 1 < ids.len() {
                node.set_next_on_line(ids[i + 1].accesskit_id());
            }
            nodes.push((ids[i], node));
        }
        lines.push(LineRuns {
            start,
            len,
            runs: ids,
            run_chars: chunks.iter().map(|c| c.len()).collect(),
        });
    }
    (lines, nodes)
}

/// The text position of document line/column `pos` inside the exposed
/// window, clamped to the window's start or end.
fn text_position(lines: &[LineRuns], first: usize, line: usize, col: usize) -> TextPosition {
    let (index, col) = if line < first {
        (0, 0)
    } else if line - first >= lines.len() {
        (lines.len() - 1, usize::MAX)
    } else {
        (line - first, col)
    };
    let l = &lines[index];
    let rel = col.saturating_sub(l.start).min(l.len);
    let chunk = (rel / RUN_CHARS).min(l.runs.len() - 1);
    TextPosition {
        node: l.runs[chunk].accesskit_id(),
        character_index: rel - chunk * RUN_CHARS,
    }
}

/// Character positions and widths of one text run.
type CharacterGeometry = (Vec<f32>, Vec<f32>);

/// The bounds of run `chunk` of exposed line `lines[index]` (document line
/// `line`), with its character positions and widths when they are known.
fn run_geometry(
    runs: &LineRuns,
    chunk: usize,
    geometry: &LineGeometry,
) -> (egui::Rect, Option<CharacterGeometry>) {
    let Some(columns) = geometry
        .columns
        .as_ref()
        .filter(|c| c.len() > runs.start + runs.len)
    else {
        return (geometry.rect, None);
    };
    let first = runs.start + chunk * RUN_CHARS;
    let count = runs.run_chars[chunk];
    // Column `first + k`; past the exposed text (the newline) it is the line end.
    let x = |k: usize| columns[(first + k).min(runs.start + runs.len)];
    let x0 = x(0);
    let x1 = x(count).max(x0);
    let positions = (0..count).map(|k| x(k) - x0).collect();
    let widths = (0..count).map(|k| (x(k + 1) - x(k)).max(0.0)).collect();
    let rect = egui::Rect::from_x_y_ranges(x0..=x1, geometry.rect.y_range());
    (rect, Some((positions, widths)))
}

/// The window kept from the last frame while it still serves: it holds the
/// caret and the visible lines, and the document has the lines it names. A
/// window recomputed every frame would follow each scrolled line, and every
/// shift reads to assistive technology as text removed and inserted.
fn held_window(
    ctx: &egui::Context,
    id: egui::Id,
    state: &EditorState,
    visible: Option<(usize, usize)>,
) -> (usize, usize) {
    let memory = id.with("a11y-text-window");
    let count = state.doc.line_count().max(1);
    let caret = state.doc.offset_to_position(state.primary().head()).line as usize;
    let (low, high) = visible
        .map(|(a, b)| (a.min(b).min(caret), a.max(b).max(caret)))
        .unwrap_or((caret, caret));
    let held = ctx
        .data(|d| d.get_temp::<(usize, usize, usize)>(memory))
        .and_then(|(first, last, lines)| {
            // Lines added or removed (typing Return, deleting a line) move
            // the window's end with the text below the edit.
            let last = (last + count).checked_sub(lines)?;
            let fresh = text_window(state, visible);
            let serves = first <= low
                && high <= last
                && last < count
                && last - first < TEXT_MAX_LINES
                // A window that reached an end of the document keeps reaching it.
                && (first == 0 || fresh.0 != 0)
                && (last == count - 1 || fresh.1 != count - 1);
            serves.then_some((first, last))
        });
    let window = held.unwrap_or_else(|| text_window(state, visible));
    ctx.data_mut(|d| d.insert_temp(memory, (window.0, window.1, count)));
    window
}

/// Applies a caret or selection set by assistive technology (a braille
/// routing key, a screen reader's "move caret to review cursor", VoiceOver
/// text navigation) to the editor. Positions name text runs of the window
/// last exposed; a request for a superseded document version is dropped.
pub(crate) fn apply_action_requests(resp: &egui::Response, state: &mut EditorState) {
    if !native_text_control(&resp.ctx) {
        return;
    }
    let requests: Vec<TextSelection> = resp.ctx.input(|i| {
        i.accesskit_action_requests(resp.id, egui::accesskit::Action::SetTextSelection)
            .filter_map(|request| match &request.data {
                Some(egui::accesskit::ActionData::SetTextSelection(selection)) => Some(*selection),
                _ => None,
            })
            .collect()
    });
    let Some(selection) = requests.last() else {
        return;
    };
    let Some(cache) = resp
        .ctx
        .data(|d| d.get_temp::<Arc<TextCache>>(resp.id.with("a11y-text-cache")))
        .filter(|c| c.key.0 == state.doc.version())
    else {
        return;
    };
    let offset = |position: &TextPosition| {
        let (line, column) = document_position(&cache.lines, cache.key.1, position)?;
        Some(
            state
                .doc
                .position_to_offset(rustphp_text::Position::new(line as u32, column as u32)),
        )
    };
    let (Some(anchor), Some(head)) = (offset(&selection.anchor), offset(&selection.focus)) else {
        return;
    };
    state.set_carets(vec![super::state::Caret {
        sel: rustphp_text::Selection::new(anchor, head),
        goal_column: None,
    }]);
    state.scroll_to_caret = true;
    resp.ctx.request_repaint();
}

/// The document line and column of a text position inside the exposed window.
fn document_position(
    lines: &[LineRuns],
    first: usize,
    position: &TextPosition,
) -> Option<(usize, usize)> {
    lines.iter().enumerate().find_map(|(index, line)| {
        let chunk = line
            .runs
            .iter()
            .position(|run| run.accesskit_id() == position.node)?;
        let column = (chunk * RUN_CHARS + position.character_index).min(line.len);
        Some((first + index, line.start + column))
    })
}

fn text(
    resp: &egui::Response,
    state: &EditorState,
    name: &str,
    native: bool,
    visible: Option<(usize, usize)>,
    geometry: &[LineGeometry],
) {
    let ctx = &resp.ctx;
    if ctx.accesskit_node_builder(resp.id, |_| ()).is_none() {
        return;
    }
    let (first, last) = held_window(ctx, resp.id, state, visible);
    let head = state.doc.offset_to_position(state.primary().head());
    let caret = (head.line as usize, head.column as usize);
    let long_caret_line = state.doc.line_slice(caret.0).len_chars() > LINE_MAX_CHARS;
    let key = (
        state.doc.version(),
        first,
        last,
        if long_caret_line { caret.1 } else { usize::MAX },
    );
    let cache_id = resp.id.with("a11y-text-cache");
    let cached = ctx
        .data(|d| d.get_temp::<Arc<TextCache>>(cache_id))
        .filter(|c| c.key == key);
    let cache = cached.unwrap_or_else(|| {
        let (lines, nodes) = build_runs(resp.id, state, first, last, caret);
        let cache = Arc::new(TextCache { key, lines, nodes });
        ctx.data_mut(|d| d.insert_temp(cache_id, cache.clone()));
        cache
    });
    let sel = state.primary().sel;
    let anchor = state.doc.offset_to_position(sel.anchor);
    let selection = TextSelection {
        anchor: text_position(
            &cache.lines,
            first,
            anchor.line as usize,
            anchor.column as usize,
        ),
        focus: text_position(&cache.lines, first, caret.0, caret.1),
    };
    let runs: Vec<egui::Id> = cache.nodes.iter().map(|(id, _)| *id).collect();
    // Bounds follow scrolling, so they are applied every frame on top of the
    // cached runs: lines not painted (scrolled away or folded) have none.
    let mut nodes = cache.nodes.iter();
    for (index, runs) in cache.lines.iter().enumerate() {
        let painted = geometry.iter().find(|g| g.line == first + index);
        for chunk in 0..runs.runs.len() {
            let Some((id, node)) = nodes.next() else {
                break;
            };
            let placed = painted.map(|g| run_geometry(runs, chunk, g));
            ctx.accesskit_node_builder(*id, |n| {
                *n = node.clone();
                if let Some((rect, characters)) = &placed {
                    n.set_bounds(egui::accesskit::Rect {
                        x0: rect.min.x as f64,
                        y0: rect.min.y as f64,
                        x1: rect.max.x as f64,
                        y1: rect.max.y as f64,
                    });
                    if let Some((positions, widths)) = characters {
                        n.set_character_positions(positions.clone());
                        n.set_character_widths(widths.clone());
                    }
                }
            });
        }
    }
    if native {
        ctx.accesskit_node_builder(resp.id, |node| {
            node.set_text_selection(selection);
            node.add_action(egui::accesskit::Action::SetTextSelection);
        });
        crate::a11y::adopt(ctx, resp.id, &runs);
        return;
    }
    // The group-shaped editor: a read-only Document child owns the runs. It
    // is never focused, so caret moves are not spoken twice.
    let doc_id = resp.id.with("a11y-text");
    let rect = resp.rect;
    ctx.accesskit_node_builder(doc_id, |node| {
        node.set_role(Role::Document);
        node.set_label(format!(
            "Text of {name}, lines {} to {} of {}",
            first + 1,
            last + 1,
            state.doc.line_count().max(1)
        ));
        node.set_read_only();
        node.set_text_selection(selection);
        node.set_bounds(egui::accesskit::Rect {
            x0: rect.min.x as f64,
            y0: rect.min.y as f64,
            x1: rect.max.x as f64,
            y1: rect.max.y as f64,
        });
    });
    crate::a11y::adopt(ctx, doc_id, &runs);
    crate::a11y::adopt(ctx, resp.id, &[doc_id]);
}
