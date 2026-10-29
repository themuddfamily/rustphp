//! Shared hierarchy policy for unchecked exceptions in inspections and PHPDoc.
use super::PhpDb;

pub const DEFAULT_UNCHECKED: &[&str] = &["Error", "LogicException", "RuntimeException"];

/// Configuration names are absolute FQNs, independent of the source namespace.
/// A leading backslash and ASCII case differences are immaterial in PHP.
pub fn is_unchecked<'a>(db: &PhpDb, fqn: &str, classes: impl IntoIterator<Item = &'a str>) -> bool {
    let fqn = fqn.trim_start_matches('\\');
    classes.into_iter().any(|class| {
        let class = class.trim().trim_start_matches('\\');
        !class.is_empty() && (fqn.eq_ignore_ascii_case(class) || db.is_subclass(fqn, class))
    })
}
