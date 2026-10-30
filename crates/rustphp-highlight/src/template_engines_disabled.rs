//! Shared UI compatibility boundary with Python-template engines disabled.
//! The selected host data language remains usable; no delimiter, expression,
//! statement, builtin-tag or alternate-template parser is linked here.
use crate::Span;
pub fn highlight(source: &str, _extension: &str, _engine: &str, data: &str) -> Vec<Span> {
    match data {
        "Plain text" => Vec::new(),
        "XML" => crate::highlight_html(source),
        "CSS" => crate::highlight_css(source),
        "JavaScript" => crate::highlight_javascript(source),
        _ => crate::highlight_html(source),
    }
}
