//! RustPy IDE — syntax highlighting and color schemes (roadmap §1.1, §2.3).
//!
//! The first layer is purely token based (fast, works on broken code); a
//! semantic layer refines it once the resolver exists.

pub mod python;
pub mod scheme;

pub use python::highlight_python;
pub use rustpy_core::TextRange;
pub use scheme::{ColorScheme, Rgb, TextStyle};

/// Semantic category of a highlighted span, mirroring PyCharm's color scheme
/// attribute keys for Python.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum HighlightTag {
    Default,
    Keyword,
    SoftKeyword,
    Builtin,
    SelfParameter,
    Decorator,
    FunctionDefinition,
    ClassDefinition,
    FunctionCall,
    Number,
    String,
    Bytes,
    FString,
    /// `{` / `}` delimiting an f-string replacement field.
    FStringBrace,
    EscapeSequence,
    Docstring,
    Comment,
    TodoComment,
    Operator,
    Punctuation,
    Brace,
    Bracket,
    Parenthesis,
    Comma,
    Dot,
    Dunder,
    KeywordArgument,
    Parameter,
    TypeAnnotation,
    LocalVariable,
    Error,
}

/// A highlighted byte range.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: TextRange,
    pub tag: HighlightTag,
}
