//! IDE result types shared with the PHP frontend when Python queries are off.
//!
//! Python navigation, inference and completion live in `features.rs` and are
//! intentionally not compiled in the PHP-only build.

use rustphp_core::TextSize;
use smol_str::SmolStr;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CompletionKind {
    Keyword,
    Variable,
    Parameter,
    Function,
    Method,
    Class,
    Module,
    Attribute,
    Property,
    Constant,
    Template,
    Postfix,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: SmolStr,
    pub kind: CompletionKind,
    pub detail: String,
    pub insert: String,
    pub caret_offset: Option<usize>,
    pub priority: u8,
}

/// Prefix, camel-hump and subsequence matching, as in the Python feature set.
pub fn matches_prefix(label: &str, lower_prefix: &str) -> bool {
    if lower_prefix.is_empty() {
        return true;
    }
    let ll = label.to_lowercase();
    if ll.starts_with(lower_prefix) || ll.contains(lower_prefix) {
        return true;
    }
    let mut it = lower_prefix.chars().peekable();
    let mut prev = '_';
    for c in label.chars() {
        let is_start = prev == '_' || (c.is_uppercase() && !prev.is_uppercase());
        if let Some(&want) = it.peek() {
            if c.to_lowercase().next() == Some(want)
                && (is_start
                    || prev.to_lowercase().next() == it.clone().next().and(None).or(Some(prev)))
            {
                it.next();
            }
        }
        prev = c;
    }
    if it.peek().is_none() {
        return true;
    }
    let mut wanted = lower_prefix.chars();
    let mut next = wanted.next();
    for ch in ll.chars() {
        if next == Some(ch) {
            next = wanted.next();
        }
    }
    next.is_none()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureHelp {
    pub label: String,
    pub params: Vec<(usize, usize)>,
    pub active: Option<usize>,
    pub docstring: Option<String>,
    pub overloads: usize,
    pub signatures: Vec<SignatureLabel>,
    pub active_signature: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureLabel {
    pub label: String,
    pub params: Vec<(usize, usize)>,
    pub active: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlayKind {
    Parameter,
    Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlayHint {
    pub offset: TextSize,
    pub label: String,
    pub kind: InlayKind,
}
