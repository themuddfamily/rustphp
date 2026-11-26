//! Bounded source-editor accessibility. The editor itself is a navigable group,
//! not an editable AT text input (unsupported SetValue/selection actions are not
//! advertised): it keeps the keyboard focus and announces caret moves through a
//! live region. Beside the announcements it owns a read-only Document whose text
//! runs carry a window of lines around the viewport and the caret, with the
//! caret and selection as its text selection, so a screen reader can read by
//! character, word and line beyond the current line (review cursor, AT-SPI
//! Text). The Document is never focused, so caret moves are not spoken twice.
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
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_role(egui::accesskit::Role::Group);
        // While focused, the live region below speaks every caret move; a
        // description changing in step made Orca speak each move twice
        // (description-change of the focus plus the announcement).
        if !focused {
            node.set_description(status(state));
        }
        if state.doc.is_read_only() {
            node.set_read_only();
        }
    });
    text(resp, state, &name, visible, geometry);
    if focused {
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

/// Exposes the document text around the viewport as a read-only Document of
/// text runs owned by the editor (see the module docs).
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

fn text(
    resp: &egui::Response,
    state: &EditorState,
    name: &str,
    visible: Option<(usize, usize)>,
    geometry: &[LineGeometry],
) {
    let ctx = &resp.ctx;
    if ctx.accesskit_node_builder(resp.id, |_| ()).is_none() {
        return;
    }
    let (first, last) = text_window(state, visible);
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
    let doc_id = resp.id.with("a11y-text");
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
