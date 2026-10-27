//! Regular-expression language injection for Python (roadmap §1 "Language
//! injections"): a tokenizer for `re` syntax (for highlighting), validation
//! (for inspections), discovery of injected pattern literals in a parsed
//! file, and a "Check RegExp" helper that runs a pattern through the
//! interpreter.

pub mod check;
#[cfg(feature = "python")]
pub mod inject;
pub mod injection;
pub mod inspection_checks;
pub mod test_match;
pub mod tokenizer;

pub use check::{check, first_error, RegexError};
#[cfg(feature = "python")]
pub use inject::injections;
pub use injection::Injection;
pub use rustphp_core::{TextRange, TextSize};
pub use test_match::{test_match, MatchResult};
pub use tokenizer::{tokenize, RegexToken, RegexTokenKind};
