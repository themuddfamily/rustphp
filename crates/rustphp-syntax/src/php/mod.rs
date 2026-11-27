//! PHP lexing and parsing (roadmap §2.1): a native, lossless scanner for the
//! PHP 5.6–8.5 token set with the same token boundaries as PHP's
//! `token_get_all()`, and a recursive-descent parser building a lossless
//! `rowan` CST ([`parser`]) with a typed AST layer ([`ast`]), incremental
//! re-parsing ([`reparse`]) and query helpers ([`query`]).

// `ast_enum!` variant lists are laid out by hand; rustfmt releases disagree on
// macro arguments, so keep them out of formatting.
#[rustfmt::skip::macros(ast_enum)]
pub mod ast;
pub mod lexer;
pub mod parser;
pub mod phpdoc;
pub mod query;
pub mod reparse;
pub mod syntax_kind;
pub mod token;

#[cfg(test)]
mod tests;

pub use lexer::{lex, tokenize, LexOptions, PhpLexed};
pub use parser::{parse, parse_expression, parse_with, PhpParse};
pub use syntax_kind::{
    PhpLanguage, PhpNodeExt, PhpNodeKind, PhpSyntaxElement, PhpSyntaxKind, PhpSyntaxNode,
    PhpSyntaxToken, PhpTokenExt,
};
pub use token::{string_literal_ranges, PhpToken, PhpTokenKind};

/// File extensions (lower case, without the dot) treated as PHP source
/// (with Drupal's `.module` / `.install` / `.theme` / `.profile` / `.engine`).
pub const PHP_FILE_EXTENSIONS: &[&str] = &[
    "php", "phtml", "php3", "php4", "php5", "php7", "php8", "phps", "inc", "module", "install",
    "theme", "profile", "engine",
];

/// Whether a file name or extension denotes PHP source (case-insensitive):
/// accepts `"php"`, `".php"` or `"src/Foo.php"`.
pub fn is_php_file(name: &str) -> bool {
    let ext = match name.rsplit_once('.') {
        Some((_, ext)) => ext,
        None => name,
    };
    PHP_FILE_EXTENSIONS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(ext))
}
