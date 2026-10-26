//! Language-independent secret-name filtering shared by PHP and Python inspections.

const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "private_key",
    "access_key",
    "auth_key",
    "client_secret",
];
const NOT_SECRET_SUFFIXES: &[&str] = &[
    "_name",
    "_header",
    "_field",
    "_param",
    "_file",
    "_path",
    "_url",
    "_env",
    "_prefix",
    "_type",
    "_label",
    "_key_name",
    "_var",
    "_option",
    "_arg",
    "_help",
    "_prompt",
    "_title",
    "_message",
    "_msg",
    "_text",
    "_format",
    "_pattern",
    "_regex",
    "_re",
];

pub(crate) fn is_secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
        && !NOT_SECRET_SUFFIXES
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

pub(crate) fn is_placeholder_secret(value: &str) -> bool {
    value.trim().is_empty()
        || value.starts_with('<')
        || value.starts_with('{')
        || value.starts_with('$')
        || value.starts_with('%')
        || value
            .chars()
            .all(|c| c == '*' || c == 'x' || c == 'X' || c == '.')
        || value.eq_ignore_ascii_case("changeme")
        || value.eq_ignore_ascii_case("none")
}
