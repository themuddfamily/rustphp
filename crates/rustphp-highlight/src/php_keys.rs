//! rustphp's PHP text attribute keys (`PHP_*`, as they appear in exported
//! `.icls` color schemes) with the display names of Settings › Editor ›
//! Color Scheme › PHP / PHPDoc.
use crate::HighlightTag as T;

/// `(external key, tag, display name)`. Display names use rustphp's
/// `Group//Attribute` grouping.
pub const PHP_ATTRIBUTE_KEYS: &[(&str, T, &str)] = &[
    ("PHP_BAD_CHARACTER", T::PhpBadCharacter, "Bad character"),
    ("PHP_BRACES", T::PhpBraces, "Braces and Operators//Braces"),
    (
        "PHP_BRACKETS",
        T::PhpBrackets,
        "Braces and Operators//Brackets",
    ),
    ("PHP_COMMA", T::PhpComma, "Braces and Operators//Comma"),
    (
        "PHP_CONCATENATION",
        T::PhpConcatenation,
        "Braces and Operators//Concatenation",
    ),
    (
        "PHP_OPERATION_SIGN",
        T::PhpOperator,
        "Braces and Operators//Operators",
    ),
    (
        "PHP_PARENTHESES",
        T::PhpParentheses,
        "Braces and Operators//Parentheses",
    ),
    (
        "PHP_SEMICOLON",
        T::PhpSemicolon,
        "Braces and Operators//Semicolon",
    ),
    ("PHP_COMMENT", T::PhpComment, "Comments//Comment"),
    ("PHP_ATTRIBUTE", T::PhpAttribute, "Attribute"),
    ("PHP_CLASS", T::PhpClass, "Classes and Interfaces//Class"),
    (
        "PHP_INTERFACE",
        T::PhpInterface,
        "Classes and Interfaces//Interface",
    ),
    ("PHP_CONSTANT", T::PhpConstant, "Constant"),
    (
        "PHP_FUNCTION",
        T::PhpFunction,
        "Functions//Function declaration",
    ),
    (
        "PHP_FUNCTION_CALL",
        T::PhpFunctionCall,
        "Functions//Function call",
    ),
    (
        "PHP_INSTANCE_METHOD",
        T::PhpMethodCall,
        "Functions//Instance method call",
    ),
    (
        "PHP_STATIC_METHOD",
        T::PhpStaticMethodCall,
        "Functions//Static method call",
    ),
    ("PHP_NAMED_ARGUMENT", T::PhpNamedArgument, "Named argument"),
    ("PHP_IDENTIFIER", T::PhpIdentifier, "Identifier"),
    ("PHP_INSTANCE_FIELD", T::PhpField, "Fields//Instance field"),
    (
        "PHP_STATIC_FIELD",
        T::PhpStaticField,
        "Fields//Static field",
    ),
    ("PHP_KEYWORD", T::PhpKeyword, "Keyword"),
    (
        "PHP_PRIMITIVE_TYPE_HINT",
        T::PhpPrimitiveType,
        "Primitive type hint",
    ),
    ("PHP_NUMBER", T::PhpNumber, "Number"),
    ("PHP_TAG", T::PhpTag, "PHP tag"),
    (
        "PHP_PREDEFINED SYMBOL",
        T::PhpPredefined,
        "Predefined symbol (superglobals, magic constants)",
    ),
    ("PHP_STRING", T::PhpString, "Strings//String"),
    (
        "PHP_ESCAPE_SEQUENCE",
        T::PhpEscape,
        "Strings//Escape sequence",
    ),
    (
        "PHP_HEREDOC_CONTENT",
        T::PhpHeredocContent,
        "Strings//Heredoc / nowdoc content",
    ),
    (
        "PHP_HEREDOC_ID",
        T::PhpHeredocId,
        "Strings//Heredoc / nowdoc ID",
    ),
    (
        "PHP_EXEC_COMMAND_ID",
        T::PhpExecCommand,
        "Strings//Shell command (backticks)",
    ),
    ("PHP_VAR", T::PhpVar, "Variables//Variable"),
    ("PHP_THIS_VAR", T::PhpThis, "Variables//$this"),
    ("PHP_VAR_VAR", T::PhpVarVar, "Variables//Variable variable"),
    ("PHP_PARAMETER", T::PhpParameter, "Variables//Parameter"),
    ("PHP_DOC_COMMENT_ID", T::PhpDocComment, "PHPDoc//Comment"),
    ("PHP_DOC_TAG", T::PhpDocTag, "PHPDoc//Tag"),
    (
        "PHP_DOC_IDENTIFIER",
        T::PhpDocIdentifier,
        "PHPDoc//Type / variable",
    ),
    ("BLADE_DIRECTIVE", T::BladeDirective, "Directive"),
    (
        "BLADE_TEMPLATE_BRACES",
        T::BladeEchoBraces,
        "Echo braces ({{ }}, {!! !!})",
    ),
    ("BLADE_COMMENT", T::BladeComment, "Comment"),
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
    ("TWIG_KEYWORD", T::TwigKeyword, "Keyword"),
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
    ("TWIG_STRING", T::TwigString, "String"),
    ("TWIG_NUMBER", T::TwigNumber, "Number"),
    ("TWIG_OPERATOR", T::TwigOperator, "Operator"),
    ("TWIG_COMMENT", T::TwigComment, "Comment"),
];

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
        T::PhpDocComment | T::PhpDocTag | T::PhpDocIdentifier => Some(PhpSchemePage::PhpDoc),
        T::BladeDirective | T::BladeEchoBraces | T::BladeComment => Some(PhpSchemePage::Blade),
        T::TwigTagBraces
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
        T::PhpIdentifier => (T::Default, false),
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
        T::PhpBadCharacter => (T::Error, false),
        // Template delimiters read like PHP tags; directives and tag names
        // like keywords.
        T::BladeDirective | T::TwigTagName | T::TwigKeyword => (T::PhpKeyword, false),
        T::BladeEchoBraces | T::TwigTagBraces | T::TwigVarBraces => (T::PhpTag, false),
        T::BladeComment | T::TwigComment => (T::Comment, false),
        T::TwigVariable => (T::PhpVar, false),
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
