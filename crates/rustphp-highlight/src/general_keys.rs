//! IntelliJ platform "General › Errors and Warnings" attribute keys that
//! inspections drive (rustphp reuses them for PHP: unused symbols are
//! grayed, deprecated ones struck through, unresolved ones colored red and
//! `@internal` usages carry the warning background).
use crate::HighlightTag as T;

/// `(scheme key, tag, settings label)` for the inspection-driven attributes.
pub const GENERAL_ATTRIBUTE_KEYS: &[(&str, T, &str)] = &[
    (
        "NOT_USED_ELEMENT_ATTRIBUTES",
        T::Unused,
        "Errors and Warnings//Unused symbol",
    ),
    (
        "DEPRECATED_ATTRIBUTES",
        T::Deprecated,
        "Errors and Warnings//Deprecated symbol",
    ),
    (
        "WRONG_REFERENCES_ATTRIBUTES",
        T::UnknownSymbol,
        "Errors and Warnings//Unknown symbol",
    ),
    (
        "WARNING_ATTRIBUTES",
        T::Warning,
        "Errors and Warnings//Warning",
    ),
];

/// The tag of a general attribute key (`None` for other keys).
pub fn general_attribute_tag(key: &str) -> Option<T> {
    GENERAL_ATTRIBUTE_KEYS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, tag, _)| *tag)
}

/// The scheme key of an inspection-driven tag (`None` for lexical tags).
pub fn general_attribute_key(tag: T) -> Option<&'static str> {
    GENERAL_ATTRIBUTE_KEYS
        .iter()
        .find(|(_, t, _)| *t == tag)
        .map(|(key, _, _)| *key)
}
