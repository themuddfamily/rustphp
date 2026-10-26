//! PHP-only adapter: Python incremental parsing is unavailable without the
//! `python` feature. Preserve the public API and lossless unsupported parse.

use std::sync::atomic::{AtomicU64, Ordering};

use rustphp_core::TextRange;

use crate::parser::{parse, Parse};

pub use crate::reparse_diff::diff_edit;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReparseKind {
    Token,
    Block,
    Full,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ReparseStats {
    pub token: u64,
    pub block: u64,
    pub full: u64,
}

static FULL_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn reparse_stats() -> ReparseStats {
    ReparseStats {
        full: FULL_COUNT.load(Ordering::Relaxed),
        ..ReparseStats::default()
    }
}

pub fn reparse(
    old: &Parse,
    old_text: &str,
    edit_range: TextRange,
    inserted: &str,
    new_text: &str,
) -> Parse {
    reparse_with_kind(old, old_text, edit_range, inserted, new_text).0
}

pub fn reparse_with_kind(
    _old: &Parse,
    _old_text: &str,
    _edit_range: TextRange,
    _inserted: &str,
    new_text: &str,
) -> (Parse, ReparseKind) {
    FULL_COUNT.fetch_add(1, Ordering::Relaxed);
    (parse(new_text), ReparseKind::Full)
}

pub fn reparse_text(old: &Parse, old_text: &str, new_text: &str) -> (Parse, ReparseKind) {
    let (range, inserted) = diff_edit(old_text, new_text);
    reparse_with_kind(old, old_text, range, inserted, new_text)
}
