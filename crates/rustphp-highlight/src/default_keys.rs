//! IntelliJ platform language-default attribute keys
//! (`DefaultLanguageHighlighterColors`, stored as `DEFAULT_*` in `.icls`
//! schemes). Language keys such as `PHP_KEYWORD` inherit them unless a scheme
//! sets the language key itself, so an imported reference-IDE scheme that changes
//! only `DEFAULT_KEYWORD` recolors PHP, Twig and Python keywords.
use crate::HighlightTag as T;

/// `(scheme key, generic tag, language tags based on it)`.
///
/// The generic tag is the language-neutral attribute RustPHP paints for the
/// key (`None` when RustPHP has none); the dependents are the PHP, PHPDoc and
/// Twig attributes the reference IDE registers with this key as `baseAttributes`.
pub const DEFAULT_ATTRIBUTE_KEYS: &[(&str, Option<T>, &[T])] = &[
    (
        "DEFAULT_IDENTIFIER",
        Some(T::Default),
        &[T::PhpIdentifier, T::TwigIdentifier],
    ),
    (
        "DEFAULT_KEYWORD",
        Some(T::Keyword),
        &[T::PhpKeyword, T::TwigKeyword],
    ),
    (
        "DEFAULT_STRING",
        Some(T::String),
        &[T::PhpString, T::TwigString],
    ),
    (
        "DEFAULT_NUMBER",
        Some(T::Number),
        &[T::PhpNumber, T::TwigNumber],
    ),
    ("DEFAULT_LINE_COMMENT", Some(T::Comment), &[T::PhpComment]),
    (
        "DEFAULT_BLOCK_COMMENT",
        None,
        &[T::BladeComment, T::TwigComment],
    ),
    (
        "DEFAULT_DOC_COMMENT",
        Some(T::Docstring),
        &[T::PhpDocComment],
    ),
    (
        "DEFAULT_DOC_COMMENT_TAG",
        Some(T::DocCommentTag),
        &[T::PhpDocTag],
    ),
    ("DEFAULT_DOC_MARKUP", None, &[T::PhpDocMarkup]),
    ("DEFAULT_DOC_COMMENT_TAG_VALUE", None, &[T::PhpDocParameter]),
    (
        "DEFAULT_OPERATION_SIGN",
        Some(T::Operator),
        &[T::PhpOperator, T::TwigOperator],
    ),
    ("DEFAULT_BRACES", Some(T::Brace), &[T::PhpBraces]),
    (
        "DEFAULT_BRACKETS",
        Some(T::Bracket),
        &[T::PhpBrackets, T::TwigBrackets],
    ),
    (
        "DEFAULT_PARENTHESES",
        Some(T::Parenthesis),
        &[T::PhpParentheses],
    ),
    ("DEFAULT_COMMA", Some(T::Comma), &[T::PhpComma]),
    (
        "DEFAULT_SEMICOLON",
        Some(T::Punctuation),
        &[T::PhpSemicolon],
    ),
    ("DEFAULT_DOT", Some(T::Dot), &[]),
    (
        "DEFAULT_VALID_STRING_ESCAPE",
        Some(T::EscapeSequence),
        &[T::PhpEscape],
    ),
    (
        "DEFAULT_INVALID_STRING_ESCAPE",
        Some(T::InvalidEscapeSequence),
        &[],
    ),
    ("DEFAULT_CONSTANT", None, &[T::PhpConstant]),
    ("DEFAULT_LOCAL_VARIABLE", Some(T::LocalVariable), &[]),
    ("DEFAULT_GLOBAL_VARIABLE", Some(T::Variable), &[]),
    (
        "DEFAULT_FUNCTION_DECLARATION",
        Some(T::FunctionDefinition),
        &[T::PhpFunction],
    ),
    (
        "DEFAULT_FUNCTION_CALL",
        Some(T::FunctionCall),
        &[T::PhpFunctionCall],
    ),
    (
        "DEFAULT_INSTANCE_METHOD",
        Some(T::MethodCall),
        &[T::PhpMethodCall],
    ),
    ("DEFAULT_STATIC_METHOD", None, &[T::PhpStaticMethodCall]),
    ("DEFAULT_INSTANCE_FIELD", None, &[T::PhpField]),
    ("DEFAULT_STATIC_FIELD", None, &[T::PhpStaticField]),
    ("DEFAULT_PARAMETER", Some(T::Parameter), &[T::PhpParameter]),
    (
        "DEFAULT_CLASS_NAME",
        Some(T::ClassDefinition),
        &[T::PhpClass],
    ),
    ("DEFAULT_INTERFACE_NAME", None, &[T::PhpInterface]),
    ("DEFAULT_LABEL", None, &[T::PhpGotoLabel]),
    ("DEFAULT_METADATA", Some(T::Decorator), &[T::PhpAttribute]),
    (
        "DEFAULT_PREDEFINED_SYMBOL",
        Some(T::Builtin),
        &[T::PhpPredefined],
    ),
    ("DEFAULT_MARKUP_TAG", Some(T::Tag), &[]),
];

/// The generic tag and dependents of a `DEFAULT_*` key (`None` for other keys).
pub fn default_attribute_key(key: &str) -> Option<(Option<T>, &'static [T])> {
    DEFAULT_ATTRIBUTE_KEYS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, tag, dependents)| (*tag, *dependents))
}

/// The generic tag a `DEFAULT_*` key paints, when RustPHP has one.
pub fn default_attribute_tag(key: &str) -> Option<T> {
    default_attribute_key(key).and_then(|(tag, _)| tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_generic_tags_are_unique_and_dependents_are_php_attributes() {
        let mut keys: Vec<_> = DEFAULT_ATTRIBUTE_KEYS.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), DEFAULT_ATTRIBUTE_KEYS.len());
        let mut tags: Vec<_> = DEFAULT_ATTRIBUTE_KEYS
            .iter()
            .filter_map(|(_, tag, _)| *tag)
            .collect();
        let count = tags.len();
        tags.sort();
        tags.dedup();
        assert_eq!(tags.len(), count, "two DEFAULT_* keys share a generic tag");
        let mut dependents: Vec<_> = DEFAULT_ATTRIBUTE_KEYS
            .iter()
            .flat_map(|(_, _, dependents)| dependents.iter().copied())
            .collect();
        let count = dependents.len();
        dependents.sort();
        dependents.dedup();
        assert_eq!(dependents.len(), count, "a PHP key has two DEFAULT_* bases");
        for tag in dependents {
            assert!(crate::php_attribute_page(tag).is_some(), "{tag:?}");
            assert!(!crate::php_background_only(tag), "{tag:?}");
        }
        assert_eq!(default_attribute_tag("DEFAULT_KEYWORD"), Some(T::Keyword));
        assert_eq!(default_attribute_tag("DEFAULT_CONSTANT"), None);
        assert!(default_attribute_key("DEFAULT_CONSTANT").is_some());
        assert!(default_attribute_key("PHP_KEYWORD").is_none());
    }
}
