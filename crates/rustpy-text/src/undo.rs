//! Undo/redo history (roadmap §0.2: undo tree with caret restore and grouping).

use crate::document::{Edit, Selection};

/// One atomic batch of edits applied to a document, plus its inverse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Forward edits in coordinates of the text *before* the step.
    pub edits: Vec<Edit>,
    /// Edits that revert the step, in coordinates of the text *after* the step.
    pub inverse: Vec<Edit>,
}

/// A user-visible undo unit. Several [`Step`]s may be merged into one
/// transaction (e.g. consecutive typing), and are undone together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub steps: Vec<Step>,
    /// Selections to restore after undoing this transaction.
    pub before: Vec<Selection>,
    /// Selections to restore after redoing this transaction.
    pub after: Vec<Selection>,
    /// Whether a following mergeable edit may be appended to this transaction.
    pub mergeable: bool,
    /// Optional label such as `"Rename"` shown in *Edit → Undo Rename*.
    pub label: Option<String>,
    /// Content identities before/after, used for modified-state tracking.
    pub content_before: u64,
    pub content_after: u64,
}

#[derive(Debug, Default)]
pub(crate) struct UndoHistory {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    limit: usize,
}

impl UndoHistory {
    pub fn new(limit: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), limit }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().and_then(|t| t.label.as_deref())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().and_then(|t| t.label.as_deref())
    }

    /// Records a new step, either merging into the last transaction or starting a new one.
    #[allow(clippy::too_many_arguments)]
    pub fn push(&mut self, step: Step, before: Vec<Selection>, after: Vec<Selection>, merge: bool, mergeable: bool, label: Option<String>, content_before: u64, content_after: u64) {
        self.redo.clear();
        if merge {
            if let Some(last) = self.undo.last_mut() {
                if last.mergeable {
                    last.steps.push(step);
                    last.after = after;
                    last.mergeable = mergeable;
                    last.content_after = content_after;
                    return;
                }
            }
        }
        self.undo.push(Transaction { steps: vec![step], before, after, mergeable, label, content_before, content_after });
        if self.undo.len() > self.limit {
            let excess = self.undo.len() - self.limit;
            self.undo.drain(..excess);
        }
    }

    pub fn pop_undo(&mut self) -> Option<Transaction> {
        self.undo.pop()
    }

    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.redo.pop()
    }

    pub fn push_redo(&mut self, t: Transaction) {
        self.redo.push(t);
    }

    pub fn push_undo_from_redo(&mut self, t: Transaction) {
        self.undo.push(t);
    }

    /// Content identities may alias when a session restores identical text.
    /// Update both history directions without changing edits or selections.
    pub fn restore_content_identity(&mut self, current: u64, restored: u64) {
        for t in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if t.content_before == current {
                t.content_before = restored;
            }
            if t.content_after == current {
                t.content_after = restored;
            }
        }
    }

    /// Closes the current merge group so the next edit starts a new transaction.
    pub fn break_merge(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.mergeable = false;
        }
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
