//! Canonical rustphp 2026.3 RC (263.7307.117) PHP, Twig and Blade keys.
//! Legacy RustPHP controls and import aliases remain independent of the reference list.
use crate::HighlightTag as T;

/// Ordered descriptor lists: PHP 54 (including PHPDoc 9), Twig 9, Blade 6.
pub const PHP_REFERENCE_ATTRIBUTE_KEYS: &[(&str, T, &str)] = &[
    (
        "PHP_SCRIPTING_BACKGROUND",
        T::PhpScriptingBackground,
        "PHP Code//Background",
    ),
    ("PHP_TAG", T::PhpTag, "PHP Code//Tags"),
    ("PHP_KEYWORD", T::PhpKeyword, "Keywords"),
    ("PHP_COMMENT", T::PhpComment, "Comments"),
    ("PHP_NUMBER", T::PhpNumber, "Numbers"),
    ("PHP_STRING", T::PhpString, "Strings//Characters"),
    ("PHP_EXEC_COMMAND_ID", T::PhpExecCommand, "Shell command"),
    (
        "PHP_CONCATENATION",
        T::PhpConcatenation,
        "Strings//Concatenation",
    ),
    (
        "PHP_ESCAPE_SEQUENCE",
        T::PhpEscape,
        "Strings//Escape sequences",
    ),
    (
        "PHP_OPERATION_SIGN",
        T::PhpOperator,
        "Braces and Operators//Operators",
    ),
    (
        "PHP_BRACKETS",
        T::PhpBrackets,
        "Braces and Operators//Brackets",
    ),
    ("PHP_BRACES", T::PhpBraces, "Braces and Operators//Braces"),
    (
        "PHP_PARENTHESES",
        T::PhpParentheses,
        "Braces and Operators//Parentheses",
    ),
    (
        "PHP_PREDEFINED SYMBOL",
        T::PhpPredefined,
        "Identifiers//Predefined symbols",
    ),
    ("PHP_BAD_CHARACTER", T::PhpBadCharacter, "Unknown character"),
    ("PHP_COMMA", T::PhpComma, "Braces and Operators//Comma"),
    (
        "PHP_SEMICOLON",
        T::PhpSemicolon,
        "Braces and Operators//Semicolon",
    ),
    ("PHP_HEREDOC_ID", T::PhpHeredocId, "Heredoc//Heredoc ID"),
    (
        "PHP_HEREDOC_CONTENT",
        T::PhpHeredocContent,
        "Heredoc//Heredoc content",
    ),
    ("PHP_IDENTIFIER", T::PhpIdentifier, "Identifiers//Default"),
    ("PHP_VAR", T::PhpVar, "Identifiers//Variable"),
    (
        "PHP_VAR_VAR",
        T::PhpVarVar,
        "Identifiers//Variable variable",
    ),
    ("PHP_THIS_VAR", T::PhpThis, "Identifiers//'$this' variable"),
    ("PHP_CONSTANT", T::PhpConstant, "Identifiers//Constant"),
    (
        "PHP_FUNCTION",
        T::PhpFunction,
        "Functions and Methods//Declaration",
    ),
    (
        "PHP_PARAMETER",
        T::PhpParameter,
        "Functions and Methods//Parameter",
    ),
    (
        "PHP_FUNCTION_CALL",
        T::PhpFunctionCall,
        "Functions and Methods//Function Call",
    ),
    (
        "PHP_INSTANCE_METHOD",
        T::PhpMethodCall,
        "Functions and Methods//Instance Method Call",
    ),
    (
        "PHP_PROTECTED_INSTANCE_METHOD",
        T::PhpProtectedMethodCall,
        "Functions and Methods//Protected Instance Method Call",
    ),
    (
        "PHP_PRIVATE_INSTANCE_METHOD",
        T::PhpPrivateMethodCall,
        "Functions and Methods//Private Instance Method Call",
    ),
    (
        "PHP_STATIC_METHOD",
        T::PhpStaticMethodCall,
        "Functions and Methods//Static Method Call",
    ),
    (
        "MAGIC_MEMBER_ACCESS",
        T::PhpMagicMemberAccess,
        "Identifiers//Magic Member Access",
    ),
    ("PHP_CLASS", T::PhpClass, "Classes and Properties//Class"),
    (
        "PHP_INTERFACE",
        T::PhpInterface,
        "Classes and Properties//Interface",
    ),
    (
        "PHP_INSTANCE_FIELD",
        T::PhpField,
        "Classes and Properties//Instance Property",
    ),
    (
        "PHP_PROTECTED_INSTANCE_FIELD",
        T::PhpProtectedField,
        "Classes and Properties//Protected Instance Property",
    ),
    (
        "PHP_PRIVATE_INSTANCE_FIELD",
        T::PhpPrivateField,
        "Classes and Properties//Private Instance Property",
    ),
    (
        "PHP_STATIC_FIELD",
        T::PhpStaticField,
        "Classes and Properties//Static Property",
    ),
    ("PHP_DOC_COMMENT_ID", T::PhpDocComment, "PHPDoc//Text"),
    ("PHP_DOC_TAG", T::PhpDocTag, "PHPDoc//Tag"),
    ("PHP_MARKUP_ID", T::PhpDocMarkup, "PHPDoc//Markup"),
    (
        "PHP_DOC_IDENTIFIER",
        T::PhpDocIdentifier,
        "PHPDoc//Identifier",
    ),
    ("PHP_DOC_PARAMETER", T::PhpDocParameter, "PHPDoc//Parameter"),
    ("PHP_DOC_VAR", T::PhpDocVar, "PHPDoc//Variable"),
    (
        "PHP_DOC_PROPERTY_IDENTIFIER",
        T::PhpDocProperty,
        "PHPDoc//Property",
    ),
    (
        "DOC_TEMPLATE_PARAMETER",
        T::PhpDocTemplateParameter,
        "PHPDoc//Template Type",
    ),
    (
        "DOC_METHOD_IDENTIFIER",
        T::PhpDocMethod,
        "PHPDoc//Method Declaration",
    ),
    (
        "PHP_ALIAS_REFERENCE",
        T::PhpAliasReference,
        "Identifiers//Alias reference",
    ),
    (
        "PHP_PRIMITIVE_TYPE_HINT",
        T::PhpPrimitiveType,
        "Identifiers//Primitive Type Hint",
    ),
    ("PHP_NAMED_ARGUMENT", T::PhpNamedArgument, "Named Arguments"),
    ("PHP_ATTRIBUTE", T::PhpAttribute, "Attributes"),
    ("GOTO_LABEL", T::PhpGotoLabel, "Identifiers//Goto label"),
    ("DQL_EXPR", T::PhpDqlExpression, "DQL Builder//Expression"),
    (
        "DQL_PLACEHOLDER",
        T::PhpDqlPlaceholder,
        "DQL Builder//Placeholder",
    ),
    ("TWIG_BAD_CHARACTER", T::TwigBadCharacter, "Bad character"),
    ("TWIG_BRACKETS", T::TwigBrackets, "Brackets"),
    ("TWIG_COMMENT", T::TwigComment, "Comment"),
    ("TWIG_IDENTIFIER", T::TwigIdentifier, "Identifier"),
    ("TWIG_KEYWORD", T::TwigKeyword, "Keyword"),
    ("TWIG_NUMBER", T::TwigNumber, "Number"),
    ("TWIG_OPERATION_SIGN", T::TwigOperator, "Operator"),
    ("TWIG_BACKGROUND", T::TwigBackground, "Twig code"),
    ("TWIG_STRING", T::TwigString, "String"),
    ("DIRECTIVE", T::BladeDirective, "Directive"),
    ("COMMENT", T::BladeComment, "Comment"),
    (
        "TEXT_BLOCK_BOUNDARY",
        T::BladeEchoBraces,
        "Text block delimiter",
    ),
    ("BAD_CHARACTER", T::BladeBadCharacter, "Illegal character"),
    ("BACKGROUND", T::BladeBackground, "Background"),
    ("NO_HIGHLIGHTING", T::BladeNoHighlighting, "No highlighting"),
];

const SUPPLEMENTAL_ATTRIBUTES: &[(&str, T, &str)] = &[
    (
        "TWIG_STATEMENT_BRACES",
        T::TwigTagBraces,
        "Braces//Tag braces ({% %})",
    ),
    (
        "TWIG_PRINT_BRACES",
        T::TwigVarBraces,
        "Braces//Output braces ({{ }})",
    ),
    ("TWIG_TAG_NAME", T::TwigTagName, "Tag name"),
    ("TWIG_VARIABLE", T::TwigVariable, "Variables//Variable"),
    ("TWIG_PROPERTY", T::TwigProperty, "Variables//Property"),
    (
        "TWIG_FILTER",
        T::TwigFilter,
        "Filters, functions, tests//Filter",
    ),
    (
        "TWIG_FUNCTION",
        T::TwigFunction,
        "Filters, functions, tests//Function",
    ),
    ("TWIG_TEST", T::TwigTest, "Filters, functions, tests//Test"),
];

/// Canonical attributes plus pre-existing, non-reference RustPHP controls.
pub const PHP_ATTRIBUTE_KEYS: &[(&str, T, &str)] = &attribute_catalog();
const fn attribute_catalog() -> [(&'static str, T, &'static str); 77] {
    let mut entries = [("", T::Default, ""); 77];
    let mut i = 0;
    while i < PHP_REFERENCE_ATTRIBUTE_KEYS.len() {
        entries[i] = PHP_REFERENCE_ATTRIBUTE_KEYS[i];
        i += 1;
    }
    let mut j = 0;
    while j < SUPPLEMENTAL_ATTRIBUTES.len() {
        entries[i + j] = SUPPLEMENTAL_ATTRIBUTES[j];
        j += 1;
    }
    entries
}

/// Names emitted by earlier RustPHP schemes; exports use canonical names.
pub const PHP_ATTRIBUTE_ALIASES: &[(&str, T)] = &[
    ("BLADE_DIRECTIVE", T::BladeDirective),
    ("BLADE_TEMPLATE_BRACES", T::BladeEchoBraces),
    ("BLADE_COMMENT", T::BladeComment),
    ("TWIG_OPERATOR", T::TwigOperator),
];

/// Alias-aware lookup shared by scheme editing and external scheme import.
pub fn php_attribute_tag(key: &str) -> Option<T> {
    PHP_ATTRIBUTE_KEYS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, tag, _)| *tag)
        .or_else(|| {
            PHP_ATTRIBUTE_ALIASES
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, tag)| *tag)
        })
}

/// These attributes form a background layer; never replace inner foregrounds.
pub fn php_background_only(tag: T) -> bool {
    matches!(
        tag,
        T::PhpScriptingBackground | T::PhpDqlExpression | T::TwigBackground | T::BladeBackground
    )
}

/// Color-scheme settings pages for PHP attributes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PhpSchemePage {
    Php,
    PhpDoc,
    Blade,
    Twig,
}

/// The page (PHP or PHPDoc) listing a PHP attribute; `None` for other tags.
pub fn php_attribute_page(tag: T) -> Option<PhpSchemePage> {
    match tag {
        T::PhpDocComment
        | T::PhpDocTag
        | T::PhpDocIdentifier
        | T::PhpDocMarkup
        | T::PhpDocParameter
        | T::PhpDocVar
        | T::PhpDocProperty
        | T::PhpDocTemplateParameter
        | T::PhpDocMethod => Some(PhpSchemePage::PhpDoc),
        T::BladeDirective
        | T::BladeEchoBraces
        | T::BladeComment
        | T::BladeBadCharacter
        | T::BladeBackground
        | T::BladeNoHighlighting => Some(PhpSchemePage::Blade),
        T::TwigBadCharacter
        | T::TwigBrackets
        | T::TwigIdentifier
        | T::TwigBackground
        | T::TwigTagBraces
        | T::TwigVarBraces
        | T::TwigTagName
        | T::TwigKeyword
        | T::TwigVariable
        | T::TwigProperty
        | T::TwigFilter
        | T::TwigFunction
        | T::TwigTest
        | T::TwigString
        | T::TwigNumber
        | T::TwigOperator
        | T::TwigComment => Some(PhpSchemePage::Twig),
        _ if PHP_ATTRIBUTE_KEYS.iter().any(|(_, t, _)| *t == tag) => Some(PhpSchemePage::Php),
        _ => None,
    }
}

/// Generic tag a PHP attribute inherits when the scheme has no explicit
/// style (rustphp's `baseAttributes`), plus whether the inherited style is
/// made italic (static members, constants).
pub(crate) fn php_fallback(tag: T) -> Option<(T, bool)> {
    Some(match tag {
        T::PhpKeyword | T::PhpTag | T::PhpPrimitiveType | T::PhpHeredocId => (T::Keyword, false),
        T::PhpVar | T::PhpField => (T::Variable, false),
        T::PhpThis | T::PhpVarVar | T::PhpParameter => (T::PhpVar, false),
        T::PhpPredefined | T::PhpConstant | T::PhpStaticField => (T::Variable, true),
        T::PhpIdentifier | T::PhpAliasReference | T::PhpGotoLabel => (T::Default, false),
        T::PhpProtectedMethodCall | T::PhpPrivateMethodCall => (T::PhpMethodCall, false),
        T::PhpMagicMemberAccess | T::PhpProtectedField | T::PhpPrivateField => (T::PhpField, false),
        T::PhpDqlPlaceholder => (T::PhpParameter, false),
        T::PhpClass => (T::Default, false),
        T::PhpInterface => (T::PhpClass, false),
        T::PhpFunction => (T::FunctionDefinition, false),
        T::PhpFunctionCall => (T::FunctionCall, false),
        T::PhpMethodCall => (T::PhpFunctionCall, false),
        T::PhpStaticMethodCall => (T::PhpMethodCall, true),
        T::PhpNamedArgument => (T::KeywordArgument, false),
        T::PhpAttribute => (T::Decorator, false),
        T::PhpString => (T::String, false),
        T::PhpHeredocContent | T::PhpExecCommand => (T::PhpString, false),
        T::PhpEscape => (T::EscapeSequence, false),
        T::PhpNumber => (T::Number, false),
        T::PhpOperator => (T::Operator, false),
        T::PhpConcatenation => (T::PhpOperator, false),
        T::PhpBraces => (T::Brace, false),
        T::PhpBrackets => (T::Bracket, false),
        T::PhpParentheses => (T::Parenthesis, false),
        T::PhpComma => (T::Comma, false),
        T::PhpSemicolon => (T::Comma, false),
        T::PhpComment => (T::Comment, false),
        T::PhpDocComment => (T::Docstring, false),
        T::PhpDocTag => (T::DocCommentTag, false),
        T::PhpDocIdentifier => (T::DocCommentTag, false),
        T::PhpDocMarkup => (T::PhpDocTag, false),
        T::PhpDocParameter
        | T::PhpDocVar
        | T::PhpDocProperty
        | T::PhpDocTemplateParameter
        | T::PhpDocMethod => (T::PhpDocIdentifier, false),
        T::PhpBadCharacter => (T::Error, false),
        // Template delimiters read like PHP tags; directives and tag names
        // like keywords.
        T::BladeDirective | T::TwigKeyword => (T::PhpKeyword, false),
        T::TwigTagName => (T::TwigKeyword, false),
        T::BladeEchoBraces => (T::PhpTag, false),
        T::TwigTagBraces | T::TwigVarBraces => (T::TwigBrackets, false),
        T::TwigBrackets => (T::PhpBrackets, false),
        T::TwigBadCharacter | T::BladeBadCharacter => (T::Error, false),
        T::BladeNoHighlighting => (T::Default, false),
        T::TwigIdentifier => (T::PhpVar, false),
        T::BladeComment | T::TwigComment => (T::Comment, false),
        T::TwigVariable => (T::TwigIdentifier, false),
        T::TwigProperty => (T::PhpField, false),
        T::TwigFilter | T::TwigFunction | T::TwigTest => (T::PhpFunctionCall, false),
        T::TwigString => (T::PhpString, false),
        T::TwigNumber => (T::PhpNumber, false),
        T::TwigOperator => (T::PhpOperator, false),
        _ => return None,
    })
}

/// rustphp defaults that differ from the inherited generic attributes.
pub(crate) fn apply_defaults(scheme: &mut crate::ColorScheme, profile: &str) {
    use crate::{Rgb, TextStyle};
    let doc_identifier = match profile {
        // DEFAULT_DOC_COMMENT_TAG_VALUE.
        "Darcula" => TextStyle::fg(0x8A653B),
        "IntelliJ Light" => TextStyle::fg(0x3D3D3D).bold(),
        _ => TextStyle::fg(0xFFC66D),
    };
    scheme.styles.insert(T::PhpDocIdentifier, doc_identifier);
    if profile == "IntelliJ Light" {
        // DEFAULT_CONSTANT is bold italic in IntelliJ Light.
        let constant = TextStyle {
            fg: Some(Rgb::hex(0x871094)),
            bold: true,
            italic: true,
            ..Default::default()
        };
        scheme.styles.insert(T::PhpConstant, constant);
    }
    // `<?php` / `?>` stand out like keywords, in bold on light backgrounds.
    if profile == "IntelliJ Light" {
        scheme
            .styles
            .insert(T::PhpTag, TextStyle::fg(0x0033B3).bold());
    }
}
