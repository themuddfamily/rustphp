//! A regex literal discovered in source; independent of the Python parser.

use rustphp_core::TextRange;

/// A string literal that holds a regular expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection {
    /// Range of the whole string literal (prefix, quotes and content).
    pub string_range: TextRange,
    /// Range of the raw content between the quotes.
    pub value_range: TextRange,
    /// The pattern value: raw strings verbatim, normal strings with escapes decoded.
    pub pattern: String,
    /// `re.VERBOSE` / `re.X` was passed to the call.
    pub verbose: bool,
    /// The injecting call (`re.compile`, `re.sub`, …) or `# language=regex`.
    pub call: String,
}
