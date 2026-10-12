//! General virtual positions, separate from byte-addressed source selections.
//! Columns are Unicode scalar columns, matching the existing column editor.
use super::{map_offset, Caret, EditorState, LastOp};
use rustpy_core::{Position, TextSize};
use rustpy_text::{DocumentId, Edit, EditGroup};

const MAX_VIRTUAL_COLUMN: u32 = 100_000;
type VirtualHistory = (
    DocumentId,
    rustpy_text::HistoryId,
    Vec<Caret>,
    Vec<VirtualCaret>,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualCaret {
    pub anchor: Position,
    pub head: Position,
}

#[derive(Debug)]
pub struct VirtualSpace {
    pub enabled: bool,
    pub allow_in_block: bool,
    stamp: Option<(DocumentId, u64, Vec<Caret>)>,
    positions: Vec<VirtualCaret>,
    history: std::collections::VecDeque<VirtualHistory>,
}

impl Default for VirtualSpace {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_in_block: true,
            stamp: None,
            positions: Vec::new(),
            history: Default::default(),
        }
    }
}

impl EditorState {
    pub fn set_virtual_space_policy(&mut self, general: bool, block: bool) {
        self.virtual_space.allow_in_block = block;
        self.set_virtual_space_enabled(general || (self.column_mode && block));
    }

    /// Root's view/settings bridge sets this before handling editor input.
    pub fn set_virtual_space_enabled(&mut self, enabled: bool) {
        if self.virtual_space.enabled != enabled {
            self.virtual_space.enabled = enabled;
            self.virtual_space.stamp = None;
            self.virtual_space.positions.clear();
            self.virtual_space.history.clear();
            if !enabled {
                for caret in &mut self.carets {
                    caret.goal_column = None;
                }
            }
        }
    }

    /// Actual source offset plus any authorized beyond-EOL scalar column.
    pub fn virtual_caret(&self, index: usize) -> VirtualCaret {
        let caret = &self.carets[index];
        if self.virtual_space.enabled
            && self
                .virtual_space
                .stamp
                .as_ref()
                .is_some_and(|(id, version, carets)| {
                    *id == self.doc.identity()
                        && *version == self.doc.version()
                        && carets.get(index) == Some(caret)
                })
        {
            return self.virtual_space.positions[index];
        }
        let anchor = self.doc.offset_to_position(caret.sel.anchor);
        let mut head = self.doc.offset_to_position(caret.head());
        if self.virtual_space.enabled
            && self.soft_wrap.is_none()
            && head.column == self.doc.line_text(head.line as usize).chars().count() as u32
        {
            head.column = head
                .column
                .max(caret.goal_column.unwrap_or(head.column))
                .min(MAX_VIRTUAL_COLUMN);
        }
        VirtualCaret {
            anchor: if caret.sel.is_empty() { head } else { anchor },
            head,
        }
    }

    /// Pointer/navigation bridge. Virtual positions are clipped only when disabled;
    /// neither navigation nor selection inserts whitespace into the document.
    pub fn set_virtual_carets(&mut self, positions: Vec<VirtualCaret>) {
        let last = self.doc.line_count().saturating_sub(1) as u32;
        let positions: Vec<_> = positions
            .into_iter()
            .map(|mut position| {
                for p in [&mut position.anchor, &mut position.head] {
                    p.line = p.line.min(last);
                    let end = self.doc.line_text(p.line as usize).chars().count() as u32;
                    p.column = p.column.min(if self.virtual_space.enabled {
                        MAX_VIRTUAL_COLUMN
                    } else {
                        end
                    });
                }
                position
            })
            .collect();
        let carets: Vec<_> = positions
            .iter()
            .map(|position| Caret {
                sel: rustpy_text::Selection::new(
                    self.doc.position_to_offset(position.anchor),
                    self.doc.position_to_offset(position.head),
                ),
                goal_column: self.virtual_space.enabled.then(|| {
                    if let Some(wrap) = self.soft_wrap {
                        let length = self
                            .doc
                            .line_text(position.head.line as usize)
                            .chars()
                            .count() as u32;
                        let layout = self.wrapped_line(position.head.line as usize, wrap);
                        layout.row_col(position.head.column.min(length) as usize).1 as u32
                            + position.head.column.saturating_sub(length)
                    } else {
                        position.head.column
                    }
                }),
            })
            .collect();
        self.set_carets(carets.clone());
        // Normalization can merge true overlaps; retain the surviving caret's
        // position authority, never attach an old index to another caret.
        self.virtual_space.positions = self
            .carets
            .iter()
            .map(|caret| {
                carets
                    .iter()
                    .position(|candidate| candidate == caret)
                    .map(|i| positions[i])
                    .unwrap_or_else(|| VirtualCaret {
                        anchor: self.doc.offset_to_position(caret.sel.anchor),
                        head: self.doc.offset_to_position(caret.head()),
                    })
            })
            .collect();
        self.virtual_space.stamp =
            Some((self.doc.identity(), self.doc.version(), self.carets.clone()));
    }

    pub(in crate::editor) fn move_virtual_horizontal(&mut self, delta: i32, select: bool) -> bool {
        if !self.virtual_space.enabled {
            return false;
        }
        let select = select || self.sticky_selection;
        let positions = (0..self.carets.len())
            .map(|i| {
                let p = self.virtual_caret(i);
                let mut head = p.head;
                if !select && p.anchor != p.head {
                    let key = |p: Position| (p.line, p.column);
                    head = if (delta < 0) == (key(p.anchor) < key(p.head)) {
                        p.anchor
                    } else {
                        p.head
                    };
                } else {
                    let length = self.doc.line_text(head.line as usize).chars().count() as u32;
                    if delta > 0 && head.column >= length {
                        head.column = head.column.saturating_add(1).min(MAX_VIRTUAL_COLUMN);
                    } else if delta < 0 && head.column > length {
                        head.column -= 1;
                    } else {
                        let offset = self.doc.position_to_offset(head);
                        head = self.doc.offset_to_position(if delta < 0 {
                            self.doc.prev_boundary(offset)
                        } else {
                            self.doc.next_boundary(offset)
                        });
                    }
                }
                VirtualCaret {
                    anchor: if select { p.anchor } else { head },
                    head,
                }
            })
            .collect();
        self.set_virtual_carets(positions);
        self.last_op = LastOp::Other;
        true
    }

    pub(in crate::editor) fn virtual_excess(&self, index: usize) -> u32 {
        let head = self.virtual_caret(index).head;
        head.column
            .saturating_sub(self.doc.line_text(head.line as usize).chars().count() as u32)
    }

    pub(in crate::editor) fn restore_virtual_gaps(&mut self, carets: &[Caret], gaps: &[u32]) {
        if !self.virtual_space.enabled {
            return;
        }
        let positions = carets
            .iter()
            .zip(gaps)
            .map(|(caret, gap)| {
                let mut head = self.doc.offset_to_position(self.doc.clamp(caret.head()));
                head.column = head.column.saturating_add(*gap);
                VirtualCaret { anchor: head, head }
            })
            .collect();
        self.set_virtual_carets(positions);
    }

    pub(in crate::editor) fn selected_caret_text(&self, index: usize) -> String {
        let position = self.virtual_caret(index);
        let (start, end) = if (position.anchor.line, position.anchor.column)
            <= (position.head.line, position.head.column)
        {
            (position.anchor, position.head)
        } else {
            (position.head, position.anchor)
        };
        let mut text = self.doc.slice(self.carets[index].range());
        let length = self.doc.line_text(end.line as usize).chars().count() as u32;
        let excess = if start.line == end.line {
            end.column.saturating_sub(length.max(start.column))
        } else {
            end.column.saturating_sub(length)
        };
        text.push_str(&" ".repeat(excess as usize));
        text
    }

    pub fn toggle_sticky_selection(&mut self) {
        self.sticky_selection = !self.sticky_selection;
    }

    /// Escape ends sticky mode and clears selection without changing the text.
    pub fn cancel_sticky_selection(&mut self) -> bool {
        if !self.sticky_selection {
            return false;
        }
        self.sticky_selection = false;
        let positions = (0..self.carets.len())
            .map(|i| {
                let head = self.virtual_caret(i).head;
                VirtualCaret { anchor: head, head }
            })
            .collect();
        self.set_virtual_carets(positions);
        true
    }

    pub(in crate::editor) fn restore_virtual_history(&mut self) {
        if !self.virtual_space.enabled {
            return;
        }
        let saved = self
            .virtual_space
            .history
            .iter()
            .rev()
            .find(|(id, history, carets, _)| {
                *id == self.doc.identity()
                    && *history == self.doc.current_history()
                    && carets
                        .iter()
                        .all(|saved| self.carets.iter().any(|current| current.sel == saved.sel))
                    && self
                        .carets
                        .iter()
                        .all(|current| carets.iter().any(|saved| current.sel == saved.sel))
            })
            .map(|entry| entry.3.clone());
        if let Some(positions) = saved {
            self.set_virtual_carets(positions);
        }
    }

    pub(in crate::editor) fn virtual_history_snapshot(&self) -> Option<VirtualHistory> {
        self.has_virtual_padding().then(|| {
            (
                self.doc.identity(),
                self.doc.current_history(),
                self.carets.clone(),
                (0..self.carets.len())
                    .map(|i| self.virtual_caret(i))
                    .collect(),
            )
        })
    }
    pub(in crate::editor) fn remember_virtual_history(&mut self, snapshot: Option<VirtualHistory>) {
        if let Some(snapshot) = snapshot {
            self.virtual_space.history.push_back(snapshot);
            while self.virtual_space.history.len() > 128 {
                self.virtual_space.history.pop_front();
            }
        }
    }

    pub(in crate::editor) fn clear_virtual_history(&mut self) {
        self.virtual_space.history.clear();
        self.virtual_space.stamp = None;
    }

    pub(in crate::editor) fn has_virtual_padding(&self) -> bool {
        self.virtual_space.enabled
            && (0..self.carets.len()).any(|i| {
                let p = self.virtual_caret(i);
                [p.anchor, p.head]
                    .iter()
                    .any(|p| p.column > self.doc.line_text(p.line as usize).chars().count() as u32)
            })
    }

    /// Materialize once per line, inside the same undo transaction as the actual
    /// command. Multiple carets on a short line share one padding insertion.
    pub(in crate::editor) fn edit_in_virtual_space(
        &mut self,
        label: &str,
        edit: impl FnOnce(&mut Self),
    ) -> bool {
        if !self.has_virtual_padding() {
            return false;
        }
        let positions: Vec<_> = (0..self.carets.len())
            .map(|i| self.virtual_caret(i))
            .collect();
        let before = (
            self.doc.identity(),
            self.doc.current_history(),
            self.carets.clone(),
            positions.clone(),
        );
        let token = match self.begin_transaction(label) {
            Ok(token) => token,
            Err(_) => {
                self.read_only_refused = true;
                return true;
            }
        };
        let mut columns = std::collections::BTreeMap::<u32, u32>::new();
        for position in &positions {
            for p in [position.anchor, position.head] {
                columns
                    .entry(p.line)
                    .and_modify(|column| *column = (*column).max(p.column))
                    .or_insert(p.column);
            }
        }
        let edits: Vec<_> = columns
            .into_iter()
            .filter_map(|(line, column)| {
                let text = self.doc.line_text(line as usize);
                let length = text.chars().count() as u32;
                (column > length).then(|| {
                    Edit::insert(
                        self.doc.line_range(line as usize).start()
                            + TextSize::new(text.len() as u32),
                        " ".repeat((column - length) as usize),
                    )
                })
            })
            .collect();
        let offset = |p: Position| {
            let actual = self.doc.position_to_offset(p);
            let length = self.doc.line_text(p.line as usize).chars().count() as u32;
            map_offset(&edits, actual, false) + TextSize::new(p.column.saturating_sub(length))
        };
        let carets = positions
            .iter()
            .map(|p| Caret::new(offset(p.anchor), offset(p.head)))
            .collect();
        if !self.apply(edits, carets, EditGroup::Open, Some(label)) {
            self.rollback_transaction(token)
                .expect("virtual edit owns transaction");
            return true;
        }
        edit(self);
        self.commit_transaction(token)
            .expect("virtual edit owns transaction");
        self.remember_virtual_history(Some(before));
        self.last_op = LastOp::Other;
        true
    }
}

#[cfg(test)]
#[path = "virtual_space_tests.rs"]
mod tests;
