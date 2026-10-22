//! PHP lexing (roadmap §2.1): a native, lossless scanner for the PHP 5.6–8.5
//! token set with the same token boundaries as PHP's `token_get_all()`.

pub mod lexer;
pub mod token;

#[cfg(test)]
mod tests;

pub use lexer::{lex, tokenize, LexOptions, PhpLexed};
pub use token::{PhpToken, PhpTokenKind};

/// File extensions (lower case, without the dot) treated as PHP source.
pub const PHP_FILE_EXTENSIONS: &[&str] = &[
    "php", "phtml", "php3", "php4", "php5", "php7", "php8", "phps", "inc",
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
