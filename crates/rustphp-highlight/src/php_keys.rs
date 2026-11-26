//! Canonical reference-IDE 2026.3 RC (263.7307.117) PHP, Twig and Blade keys.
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
    ("BLADE_DIRECTIVE", T::BladeDirective, "Directive"),
    ("BLADE_COMMENT", T::BladeComment, "Comment"),
    (
        "BLADE_TEXT_BLOCK_BOUNDARY",
        T::BladeEchoBraces,
        "Text block delimiter",
    ),
    (
        "BLADE_BAD_CHARACTER",
        T::BladeBadCharacter,
        "Illegal character",
    ),
    ("BLADE_BACKGROUND", T::BladeBackground, "Background"),
    (
        "BLADE_NO_HIGHLIGHTING",
        T::BladeNoHighlighting,
        "No highlighting",
    ),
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
    ("DIRECTIVE", T::BladeDirective),
    ("COMMENT", T::BladeComment),
    ("TEXT_BLOCK_BOUNDARY", T::BladeEchoBraces),
    ("BAD_CHARACTER", T::BladeBadCharacter),
    ("BACKGROUND", T::BladeBackground),
    ("NO_HIGHLIGHTING", T::BladeNoHighlighting),
    ("BLADE_TEMPLATE_BRACES", T::BladeEchoBraces),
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
/// style (the reference IDE's `baseAttributes`), plus whether the inherited style is
/// made italic (static members, constants).
pub(crate) fn php_fallback(tag: T) -> Option<(T, bool)> {
    Some(match tag {
        T::PhpKeyword | T::PhpTag | T::PhpPrimitiveType | T::PhpHeredocId => (T::Keyword, false),
        T::PhpVar | T::PhpField => (T::Variable, false),
        T::PhpThis | T::PhpParameter => (T::PhpVar, false),
        T::PhpVarVar => (T::PhpEscape, false),
        T::PhpConstant | T::PhpStaticField => (T::Variable, true),
        T::PhpPredefined => (T::PhpFunctionCall, false),
        T::PhpIdentifier | T::PhpGotoLabel => (T::Default, false),
        T::PhpAliasReference => (T::PhpClass, true),
        T::PhpProtectedMethodCall | T::PhpPrivateMethodCall => (T::PhpMethodCall, false),
        T::PhpProtectedField | T::PhpPrivateField => (T::PhpField, false),
        T::PhpMagicMemberAccess => (T::PhpEscape, false),
        T::PhpDqlPlaceholder => (T::PhpParameter, false),
        T::PhpClass => (T::Default, false),
        T::PhpInterface => (T::PhpClass, false),
        T::PhpFunction => (T::FunctionDefinition, false),
        T::PhpFunctionCall => (T::PhpMethodCall, false),
        T::PhpMethodCall => (T::PhpFunction, false),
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
        T::PhpDocIdentifier => (T::PhpIdentifier, false),
        T::PhpDocMarkup => (T::PhpDocComment, false),
        T::PhpDocParameter => (T::PhpParameter, false),
        T::PhpDocVar => (T::PhpVar, false),
        T::PhpDocProperty => (T::PhpField, false),
        T::PhpDocTemplateParameter => (T::PhpClass, false),
        T::PhpDocMethod => (T::PhpFunction, false),
        T::PhpBadCharacter => (T::Error, false),
        // Template delimiters read like PHP tags; directives and tag names
        // like keywords.
        T::BladeDirective | T::TwigKeyword => (T::PhpKeyword, false),
        T::TwigTagName => (T::TwigKeyword, false),
        T::BladeEchoBraces => (T::Brace, false),
        T::TwigTagBraces | T::TwigVarBraces => (T::TwigBrackets, false),
        T::TwigBrackets => (T::Brace, false),
        T::TwigBadCharacter | T::BladeBadCharacter => (T::Error, false),
        T::BladeNoHighlighting => (T::String, false),
        T::TwigIdentifier => (T::Default, false),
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

/// Pinned PS-263.7307.117 defaults, resolved from the matching platform schemes,
/// language overlays and registered fallback graph. Derived native keys keep
/// their actual language-parent relationship instead of copying a style.
/// Backgrounds are composed by ColorScheme::style, never as foreground paint.
pub(crate) fn apply_defaults(scheme: &mut crate::ColorScheme, profile: &str) {
    let rows = match profile {
        "Darcula" => DARCULA,
        "IntelliJ Light" => LIGHT,
        "High Contrast" => HIGH_CONTRAST,
        _ => return,
    };
    for &(key, fg, bg, font, effects, effect_color) in rows {
        if let Some(tag) = php_attribute_tag(key) {
            scheme.styles.insert(
                tag,
                crate::TextStyle {
                    fg: fg.map(crate::Rgb::hex),
                    bg: bg.map(crate::Rgb::hex),
                    bold: font & 1 != 0,
                    italic: font & 2 != 0,
                    underline: effects & 1 != 0,
                    wave: effects & 2 != 0,
                    bold_underline: effects & 4 != 0,
                    strikeout: effects & 8 != 0,
                    border: effects & 16 != 0,
                    effect_color: effect_color.map(crate::Rgb::hex),
                },
            );
        }
    }
}
type DefaultRow = (&'static str, Option<u32>, Option<u32>, u8, u8, Option<u32>);
const DARCULA: &[DefaultRow] = &[
    ("PHP_SCRIPTING_BACKGROUND", None, Some(0x232525), 0, 0, None),
    ("PHP_TAG", Some(0xCC7832), None, 0, 0, None),
    ("PHP_KEYWORD", Some(0xCC7832), None, 0, 0, None),
    ("PHP_COMMENT", Some(0x808080), None, 0, 0, None),
    ("PHP_NUMBER", Some(0x6897BB), None, 0, 0, None),
    ("PHP_STRING", Some(0x6A8759), None, 0, 0, None),
    (
        "PHP_EXEC_COMMAND_ID",
        Some(0xA5C25C),
        Some(0x5E6465),
        0,
        0,
        None,
    ),
    ("PHP_CONCATENATION", None, None, 0, 0, None),
    ("PHP_ESCAPE_SEQUENCE", Some(0xCC7832), None, 0, 0, None),
    ("PHP_OPERATION_SIGN", None, None, 0, 0, None),
    ("PHP_BRACKETS", None, None, 0, 0, None),
    ("PHP_BRACES", None, None, 0, 0, None),
    ("PHP_PARENTHESES", None, None, 0, 0, None),
    ("PHP_BAD_CHARACTER", None, None, 0, 2, Some(0xFF0000)),
    ("PHP_COMMA", Some(0xCC7832), None, 0, 0, None),
    ("PHP_SEMICOLON", Some(0xCC7832), None, 0, 0, None),
    ("PHP_HEREDOC_ID", None, None, 1, 1, Some(0x808080)),
    ("PHP_HEREDOC_CONTENT", Some(0x6A8759), None, 0, 0, None),
    ("PHP_IDENTIFIER", Some(0xA9B7C6), None, 0, 0, None),
    ("PHP_VAR", Some(0x9876AA), None, 0, 0, None),
    ("PHP_VAR_VAR", Some(0xCC7832), None, 0, 0, None),
    ("PHP_CONSTANT", Some(0x9876AA), None, 2, 0, None),
    ("PHP_FUNCTION", Some(0xFFC66D), None, 0, 0, None),
    ("PHP_PARAMETER", Some(0x9876AA), None, 0, 0, None),
    ("PHP_INSTANCE_METHOD", Some(0xFFC66D), None, 0, 0, None),
    ("PHP_STATIC_METHOD", Some(0xFFC66D), None, 2, 0, None),
    ("MAGIC_MEMBER_ACCESS", Some(0xCC7832), None, 0, 0, None),
    ("PHP_CLASS", Some(0xA9B7C6), None, 0, 0, None),
    ("PHP_INTERFACE", Some(0xA9B7C6), None, 0, 0, None),
    ("PHP_INSTANCE_FIELD", Some(0x9876AA), None, 0, 0, None),
    ("PHP_STATIC_FIELD", Some(0x9876AA), None, 2, 0, None),
    ("PHP_DOC_COMMENT_ID", Some(0x629755), None, 2, 0, None),
    ("PHP_DOC_TAG", Some(0x629755), None, 3, 1, Some(0x629755)),
    ("PHP_MARKUP_ID", Some(0x77B767), None, 0, 0, None),
    ("DOC_TEMPLATE_PARAMETER", Some(0x16BAAC), None, 0, 0, None),
    ("PHP_ALIAS_REFERENCE", None, None, 2, 0, None),
    ("PHP_PRIMITIVE_TYPE_HINT", Some(0xCC7832), None, 0, 0, None),
    ("PHP_NAMED_ARGUMENT", Some(0x467CDA), None, 0, 0, None),
    ("PHP_ATTRIBUTE", Some(0xBBB529), None, 0, 0, None),
    ("GOTO_LABEL", None, None, 1, 1, Some(0x808080)),
    ("DQL_EXPR", None, Some(0x262E26), 0, 0, None),
    (
        "DQL_PLACEHOLDER",
        Some(0xA9B7C6),
        None,
        0,
        1,
        Some(0x7A848F),
    ),
    ("TWIG_BAD_CHARACTER", None, None, 0, 2, Some(0xFF0000)),
    ("TWIG_BRACKETS", None, None, 0, 0, None),
    ("TWIG_COMMENT", Some(0x808080), None, 0, 0, None),
    ("TWIG_IDENTIFIER", Some(0xA9B7C6), None, 0, 0, None),
    ("TWIG_KEYWORD", Some(0xCC7832), None, 0, 0, None),
    ("TWIG_NUMBER", Some(0x6897BB), None, 0, 0, None),
    ("TWIG_OPERATION_SIGN", None, None, 0, 0, None),
    ("TWIG_BACKGROUND", None, Some(0x232525), 0, 0, None),
    ("TWIG_STRING", Some(0x6A8759), None, 0, 0, None),
    ("BLADE_DIRECTIVE", Some(0xCC7832), None, 0, 0, None),
    ("BLADE_COMMENT", Some(0x808080), None, 0, 0, None),
    ("BLADE_TEXT_BLOCK_BOUNDARY", None, None, 0, 0, None),
    ("BLADE_BAD_CHARACTER", None, None, 0, 2, Some(0xFF0000)),
    ("BLADE_BACKGROUND", None, Some(0x232525), 0, 0, None),
    ("BLADE_NO_HIGHLIGHTING", Some(0x6A8759), None, 0, 0, None),
];
const LIGHT: &[DefaultRow] = &[
    ("PHP_SCRIPTING_BACKGROUND", None, Some(0xF7FAFF), 0, 0, None),
    ("PHP_TAG", Some(0x0033B3), None, 0, 0, None),
    ("PHP_KEYWORD", Some(0x0033B3), None, 0, 0, None),
    ("PHP_COMMENT", Some(0x8C8C8C), None, 2, 0, None),
    ("PHP_NUMBER", Some(0x1750EB), None, 0, 0, None),
    ("PHP_STRING", Some(0x067D17), None, 0, 0, None),
    (
        "PHP_EXEC_COMMAND_ID",
        Some(0x008000),
        Some(0xE3FCFF),
        1,
        0,
        None,
    ),
    ("PHP_CONCATENATION", None, None, 0, 0, None),
    ("PHP_ESCAPE_SEQUENCE", Some(0x0037A6), None, 0, 0, None),
    ("PHP_OPERATION_SIGN", None, None, 0, 0, None),
    ("PHP_BRACKETS", None, None, 0, 0, None),
    ("PHP_BRACES", None, None, 0, 0, None),
    ("PHP_PARENTHESES", None, None, 0, 0, None),
    ("PHP_BAD_CHARACTER", None, Some(0xFFCCCC), 0, 0, None),
    ("PHP_COMMA", None, None, 0, 0, None),
    ("PHP_SEMICOLON", None, None, 0, 0, None),
    ("PHP_HEREDOC_ID", None, None, 0, 1, Some(0x808080)),
    ("PHP_HEREDOC_CONTENT", Some(0x067D17), None, 0, 0, None),
    ("PHP_IDENTIFIER", Some(0x000000), None, 0, 0, None),
    ("PHP_VAR", Some(0x660000), None, 0, 0, None),
    ("PHP_VAR_VAR", Some(0x0037A6), None, 0, 0, None),
    ("PHP_CONSTANT", Some(0x871094), None, 2, 0, None),
    ("PHP_FUNCTION", Some(0x00627A), None, 0, 0, None),
    ("PHP_PARAMETER", Some(0x660000), None, 0, 0, None),
    ("PHP_INSTANCE_METHOD", Some(0x00627A), None, 0, 0, None),
    ("PHP_STATIC_METHOD", Some(0x00627A), None, 2, 0, None),
    ("MAGIC_MEMBER_ACCESS", Some(0x0037A6), None, 0, 0, None),
    ("PHP_CLASS", Some(0x000000), None, 0, 0, None),
    ("PHP_INTERFACE", Some(0x000000), None, 0, 0, None),
    ("PHP_INSTANCE_FIELD", Some(0x871094), None, 0, 0, None),
    ("PHP_STATIC_FIELD", Some(0x871094), None, 2, 0, None),
    ("PHP_DOC_COMMENT_ID", Some(0x8C8C8C), None, 2, 0, None),
    ("PHP_DOC_TAG", None, None, 0, 1, Some(0x999999)),
    ("PHP_MARKUP_ID", None, Some(0xE2FFE2), 0, 0, None),
    ("DOC_TEMPLATE_PARAMETER", Some(0x007E8A), None, 0, 0, None),
    ("PHP_ALIAS_REFERENCE", None, None, 2, 0, None),
    ("PHP_PRIMITIVE_TYPE_HINT", Some(0x0033B3), None, 0, 0, None),
    ("PHP_NAMED_ARGUMENT", Some(0x4A86E8), None, 0, 0, None),
    ("PHP_ATTRIBUTE", Some(0x9E880D), None, 0, 0, None),
    ("GOTO_LABEL", None, None, 0, 1, Some(0x808080)),
    ("DQL_EXPR", None, Some(0xF2FFF0), 0, 0, None),
    (
        "DQL_PLACEHOLDER",
        Some(0x000000),
        None,
        0,
        1,
        Some(0x000000),
    ),
    ("TWIG_BAD_CHARACTER", None, Some(0xFFCCCC), 0, 0, None),
    ("TWIG_BRACKETS", None, None, 0, 0, None),
    ("TWIG_COMMENT", Some(0x8C8C8C), None, 2, 0, None),
    ("TWIG_IDENTIFIER", Some(0x000000), None, 0, 0, None),
    ("TWIG_KEYWORD", Some(0x0033B3), None, 0, 0, None),
    ("TWIG_NUMBER", Some(0x1750EB), None, 0, 0, None),
    ("TWIG_OPERATION_SIGN", None, None, 0, 0, None),
    ("TWIG_BACKGROUND", None, Some(0xF7FAFF), 0, 0, None),
    ("TWIG_STRING", Some(0x067D17), None, 0, 0, None),
    ("BLADE_DIRECTIVE", Some(0x0033B3), None, 0, 0, None),
    ("BLADE_COMMENT", Some(0x8C8C8C), None, 2, 0, None),
    ("BLADE_TEXT_BLOCK_BOUNDARY", None, None, 0, 0, None),
    ("BLADE_BAD_CHARACTER", None, Some(0xFFCCCC), 0, 0, None),
    ("BLADE_BACKGROUND", None, Some(0xF7FAFF), 0, 0, None),
    ("BLADE_NO_HIGHLIGHTING", Some(0x067D17), None, 0, 0, None),
];
const HIGH_CONTRAST: &[DefaultRow] = &[
    (
        "PHP_SCRIPTING_BACKGROUND",
        Some(0xEBEBEB),
        Some(0x131314),
        0,
        0,
        None,
    ),
    ("PHP_TAG", Some(0xED864A), None, 0, 0, None),
    ("PHP_KEYWORD", Some(0xED864A), None, 0, 0, None),
    ("PHP_COMMENT", Some(0x7EC3E6), None, 0, 0, None),
    ("PHP_NUMBER", Some(0x33CCFF), None, 1, 0, None),
    ("PHP_STRING", Some(0x54B33E), None, 0, 0, None),
    (
        "PHP_EXEC_COMMAND_ID",
        Some(0xA5C25C),
        Some(0x5E6465),
        0,
        0,
        None,
    ),
    ("PHP_CONCATENATION", None, None, 0, 0, None),
    ("PHP_ESCAPE_SEQUENCE", Some(0xED864A), None, 0, 0, None),
    ("PHP_OPERATION_SIGN", None, None, 0, 0, None),
    ("PHP_BRACKETS", None, None, 0, 0, None),
    ("PHP_BRACES", None, None, 0, 0, None),
    ("PHP_PARENTHESES", None, None, 0, 0, None),
    ("PHP_BAD_CHARACTER", None, None, 0, 4, Some(0xFF0D25)),
    ("PHP_COMMA", Some(0xED864A), None, 1, 0, None),
    ("PHP_SEMICOLON", Some(0xED864A), None, 1, 0, None),
    ("PHP_HEREDOC_ID", None, None, 1, 1, Some(0x808080)),
    ("PHP_HEREDOC_CONTENT", Some(0x54B33E), None, 0, 0, None),
    ("PHP_IDENTIFIER", Some(0xFFFFFF), None, 0, 0, None),
    ("PHP_VAR", Some(0x9876AA), None, 0, 0, None),
    ("PHP_VAR_VAR", Some(0xED864A), None, 0, 0, None),
    ("PHP_CONSTANT", Some(0x9876AA), None, 2, 0, None),
    ("PHP_FUNCTION", Some(0xFFCF40), None, 0, 0, None),
    ("PHP_PARAMETER", Some(0x9876AA), None, 0, 0, None),
    ("PHP_INSTANCE_METHOD", Some(0xFFCF40), None, 0, 0, None),
    ("PHP_STATIC_METHOD", Some(0xFFC66D), None, 2, 0, None),
    ("MAGIC_MEMBER_ACCESS", Some(0xED864A), None, 0, 0, None),
    ("PHP_CLASS", Some(0xFFFFFF), None, 0, 0, None),
    ("PHP_INTERFACE", Some(0xFFFFFF), None, 0, 0, None),
    ("PHP_INSTANCE_FIELD", Some(0xED94FF), None, 0, 0, None),
    ("PHP_STATIC_FIELD", Some(0xED94FF), None, 2, 0, None),
    ("PHP_DOC_COMMENT_ID", Some(0x499936), None, 2, 0, None),
    ("PHP_DOC_TAG", Some(0x499936), None, 3, 1, Some(0x629755)),
    ("PHP_MARKUP_ID", Some(0x499936), None, 0, 0, None),
    ("DOC_TEMPLATE_PARAMETER", Some(0x16BAAC), None, 0, 0, None),
    ("PHP_ALIAS_REFERENCE", None, None, 2, 0, None),
    ("PHP_PRIMITIVE_TYPE_HINT", Some(0xED864A), None, 0, 0, None),
    ("PHP_NAMED_ARGUMENT", Some(0x467CDA), None, 0, 0, None),
    ("PHP_ATTRIBUTE", Some(0xA9B837), None, 0, 0, None),
    ("GOTO_LABEL", None, None, 1, 1, Some(0x808080)),
    ("DQL_EXPR", None, Some(0x262E26), 0, 0, None),
    (
        "DQL_PLACEHOLDER",
        Some(0xA9B7C6),
        None,
        0,
        1,
        Some(0x7A848F),
    ),
    ("TWIG_BAD_CHARACTER", None, None, 0, 4, Some(0xFF0D25)),
    ("TWIG_BRACKETS", None, None, 0, 0, None),
    ("TWIG_COMMENT", Some(0x7EC3E6), None, 0, 0, None),
    ("TWIG_IDENTIFIER", Some(0xFFFFFF), None, 0, 0, None),
    ("TWIG_KEYWORD", Some(0xED864A), None, 0, 0, None),
    ("TWIG_NUMBER", Some(0x33CCFF), None, 1, 0, None),
    ("TWIG_OPERATION_SIGN", None, None, 0, 0, None),
    (
        "TWIG_BACKGROUND",
        Some(0xEBEBEB),
        Some(0x131314),
        0,
        0,
        None,
    ),
    ("TWIG_STRING", Some(0x54B33E), None, 0, 0, None),
    ("BLADE_DIRECTIVE", Some(0xED864A), None, 0, 0, None),
    ("BLADE_COMMENT", Some(0x7EC3E6), None, 0, 0, None),
    ("BLADE_TEXT_BLOCK_BOUNDARY", None, None, 0, 0, None),
    ("BLADE_BAD_CHARACTER", None, None, 0, 4, Some(0xFF0D25)),
    (
        "BLADE_BACKGROUND",
        Some(0xEBEBEB),
        Some(0x131314),
        0,
        0,
        None,
    ),
    ("BLADE_NO_HIGHLIGHTING", Some(0x54B33E), None, 0, 0, None),
];
