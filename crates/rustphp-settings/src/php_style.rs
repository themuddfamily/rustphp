//! PHP code-style options (Settings › Editor › Code Style › PHP), shared by
//! code-style schemes, `.editorconfig` (`ij_php_*`), IntelliJ code-style XML
//! and the PHP formatter.
//!
//! Every option is described once in [`OPTIONS`]: its IntelliJ name (also
//! the key the formatter reads through [`PhpStyle::flag`], [`PhpStyle::number`]
//! and [`PhpStyle::choice`]), the section it is exported under, the
//! settings tab and group that show it, its label and its default. Values
//! are stored by name, so schemes saved before an option existed read its
//! default.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The settings tabs of the PHP code-style page.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    TabsAndIndents,
    Spaces,
    WrappingAndBraces,
    BlankLines,
    PhpDoc,
    CodeConversion,
    Arrangement,
    Other,
}

impl Tab {
    pub const ALL: &'static [Tab] = &[
        Tab::TabsAndIndents,
        Tab::Spaces,
        Tab::WrappingAndBraces,
        Tab::BlankLines,
        Tab::PhpDoc,
        Tab::CodeConversion,
        Tab::Arrangement,
        Tab::Other,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Tab::TabsAndIndents => "Tabs and Indents",
            Tab::Spaces => "Spaces",
            Tab::WrappingAndBraces => "Wrapping and Braces",
            Tab::BlankLines => "Blank Lines",
            Tab::PhpDoc => "PHPDoc",
            Tab::CodeConversion => "Code Conversion",
            Tab::Arrangement => "Arrangement",
            Tab::Other => "Other",
        }
    }
}

/// Where an option lives in IntelliJ code-style XML.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Section {
    /// `<indentOptions>` inside `<codeStyleSettings language="PHP">`.
    Indent,
    /// `<codeStyleSettings language="PHP">` (IntelliJ common options).
    Common,
    /// `<PHPCodeStyleSettings>` (PHP-specific options).
    Php,
}

/// The kind and default of an option.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Flag(bool),
    Number {
        default: usize,
        max: usize,
    },
    /// Named choices with their IntelliJ XML integer; the first entry of
    /// `choices` matching `default` is the default.
    Choice {
        default: &'static str,
        choices: &'static [(&'static str, i32)],
    },
}

/// One code-style option.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PhpOption {
    /// IntelliJ option name (`SPACE_BEFORE_IF_PARENTHESES`).
    pub name: &'static str,
    pub section: Section,
    pub tab: Tab,
    pub group: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

impl PhpOption {
    /// The `.editorconfig` key as the reference IDE exports it
    /// (`ij_php_space_before_if_parentheses`; common options whose
    /// rustphp key differs from their option name are mapped in
    /// [`EDITORCONFIG_KEYS`]; generic IDE options use `ij_*`).
    pub fn editorconfig_key(&self) -> String {
        if let Some((_, key)) = EDITORCONFIG_KEYS
            .iter()
            .find(|(name, _)| *name == self.name)
        {
            return key.to_string();
        }
        format!("ij_php_{}", self.name.to_ascii_lowercase())
    }

    /// The legacy key RustPHP exported before matching the reference IDE's names
    /// (`ij_php_` + the lower-cased option name); still accepted on import.
    pub fn legacy_editorconfig_key(&self) -> String {
        format!("ij_php_{}", self.name.to_ascii_lowercase())
    }

    /// The value of this option as the `.editorconfig` key stores it
    /// (rustphp stores the blank-line-before-return flag as a count).
    pub fn editorconfig_value(&self, value: &str) -> String {
        match (self.name, value) {
            ("BLANK_LINE_BEFORE_RETURN_STATEMENT", "true") => "1".into(),
            ("BLANK_LINE_BEFORE_RETURN_STATEMENT", "false") => "0".into(),
            _ => value.to_string(),
        }
    }

    pub fn default_value(&self) -> String {
        match self.kind {
            Kind::Flag(b) => b.to_string(),
            Kind::Number { default, .. } => default.to_string(),
            Kind::Choice { default, .. } => default.to_string(),
        }
    }

    /// `value` checked against the option's kind (choices also accept
    /// their IntelliJ integer).
    pub fn normalize(&self, value: &str) -> Option<String> {
        let value = value.trim();
        match self.kind {
            Kind::Flag(_) => match value.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Some("true".into()),
                "false" | "0" | "no" => Some("false".into()),
                _ => None,
            },
            Kind::Number { max, .. } => value
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= max)
                .map(|n| n.to_string()),
            Kind::Choice { choices, .. } => {
                let lower = match value.to_ascii_lowercase().as_str() {
                    // Older schemes and exports.
                    "alphabetical" => "alphabetic".to_string(),
                    lower => lower.to_string(),
                };
                choices
                    .iter()
                    .find(|(name, number)| *name == lower || number.to_string() == value)
                    .map(|(name, _)| name.to_string())
            }
        }
    }
}

/// Options whose rustphp `.editorconfig` key is not `ij_php_` + the
/// lower-cased option name (from a reference-IDE 2024 export).
pub const EDITORCONFIG_KEYS: &[(&str, &str)] = &[
    ("USE_TAB_CHARACTER", "indent_style"),
    ("INDENT_SIZE", "indent_size"),
    ("TAB_SIZE", "tab_width"),
    ("RIGHT_MARGIN", "max_line_length"),
    ("CONTINUATION_INDENT_SIZE", "ij_continuation_indent_size"),
    ("SMART_TABS", "ij_smart_tabs"),
    ("WRAP_ON_TYPING", "ij_wrap_on_typing"),
    ("FORMATTER_TAGS_ENABLED", "ij_formatter_tags_enabled"),
    (
        "SPACE_AROUND_ASSIGNMENT_OPERATORS",
        "ij_php_spaces_around_assignment_operators",
    ),
    (
        "SPACE_AROUND_LOGICAL_OPERATORS",
        "ij_php_spaces_around_logical_operators",
    ),
    (
        "SPACE_AROUND_EQUALITY_OPERATORS",
        "ij_php_spaces_around_equality_operators",
    ),
    (
        "SPACE_AROUND_RELATIONAL_OPERATORS",
        "ij_php_spaces_around_relational_operators",
    ),
    (
        "SPACE_AROUND_BITWISE_OPERATORS",
        "ij_php_spaces_around_bitwise_operators",
    ),
    (
        "SPACE_AROUND_ADDITIVE_OPERATORS",
        "ij_php_spaces_around_additive_operators",
    ),
    (
        "SPACE_AROUND_MULTIPLICATIVE_OPERATORS",
        "ij_php_spaces_around_multiplicative_operators",
    ),
    (
        "SPACE_AROUND_SHIFT_OPERATORS",
        "ij_php_spaces_around_shift_operators",
    ),
    (
        "SPACE_AROUND_UNARY_OPERATOR",
        "ij_php_spaces_around_unary_operator",
    ),
    (
        "SPACE_AROUND_NULL_COALESCE_OPERATOR",
        "ij_php_spaces_around_null_coalesce_operator",
    ),
    ("SPACE_AROUND_ARROW", "ij_php_spaces_around_arrow"),
    (
        "SPACE_AROUND_PIPE_IN_UNION_TYPE",
        "ij_php_spaces_around_pipe_in_union_type",
    ),
    (
        "SPACE_BEFORE_CLASS_LBRACE",
        "ij_php_space_before_class_left_brace",
    ),
    (
        "SPACE_BEFORE_METHOD_LBRACE",
        "ij_php_space_before_method_left_brace",
    ),
    (
        "SPACE_BEFORE_IF_LBRACE",
        "ij_php_space_before_if_left_brace",
    ),
    (
        "SPACE_BEFORE_ELSE_LBRACE",
        "ij_php_space_before_else_left_brace",
    ),
    (
        "SPACE_BEFORE_FOR_LBRACE",
        "ij_php_space_before_for_left_brace",
    ),
    (
        "SPACE_BEFORE_SWITCH_LBRACE",
        "ij_php_space_before_switch_left_brace",
    ),
    (
        "SPACE_BEFORE_TRY_LBRACE",
        "ij_php_space_before_try_left_brace",
    ),
    (
        "SPACE_WITHIN_PARENTHESES",
        "ij_php_spaces_within_parentheses",
    ),
    ("SPACE_WITHIN_BRACKETS", "ij_php_spaces_within_brackets"),
    (
        "SPACE_WITHIN_ARRAY_INITIALIZER_BRACES",
        "ij_php_spaces_within_array_initializer_braces",
    ),
    ("BRACE_STYLE", "ij_php_block_brace_style"),
    (
        "CALL_PARAMETERS_LPAREN_ON_NEXT_LINE",
        "ij_php_call_parameters_new_line_after_left_paren",
    ),
    (
        "CALL_PARAMETERS_RPAREN_ON_NEXT_LINE",
        "ij_php_call_parameters_right_paren_on_new_line",
    ),
    (
        "METHOD_PARAMETERS_LPAREN_ON_NEXT_LINE",
        "ij_php_method_parameters_new_line_after_left_paren",
    ),
    (
        "METHOD_PARAMETERS_RPAREN_ON_NEXT_LINE",
        "ij_php_method_parameters_right_paren_on_new_line",
    ),
    (
        "PLACE_SEMICOLON_ON_NEW_LINE_FOR_CHAIN",
        "ij_php_multiline_chained_calls_semicolon_on_new_line",
    ),
    (
        "ARRAY_INITIALIZER_LBRACE_ON_NEXT_LINE",
        "ij_php_array_initializer_new_line_after_left_brace",
    ),
    (
        "ARRAY_INITIALIZER_RBRACE_ON_NEXT_LINE",
        "ij_php_array_initializer_right_brace_on_new_line",
    ),
    ("DOWHILE_BRACE_FORCE", "ij_php_do_while_brace_force"),
    ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "ij_php_align_assignments"),
    (
        "KEEP_BLANK_LINES_BEFORE_RBRACE",
        "ij_php_keep_blank_lines_before_right_brace",
    ),
    (
        "BLANK_LINE_BEFORE_RETURN_STATEMENT",
        "ij_php_blank_lines_before_return_statement",
    ),
    ("IMPORTS_SORT_ALGORITHM", "ij_php_import_sorting"),
];

const BRACES: &[(&str, i32)] = &[
    ("end_of_line", 1),
    ("next_line", 2),
    ("next_line_shifted", 3),
    ("next_line_shifted2", 4),
    ("next_line_if_wrapped", 5),
];
const WRAP: &[(&str, i32)] = &[
    ("off", 0),
    ("normal", 1),
    ("on_every_item", 2),
    ("split_into_lines", 4),
];
const FORCE: &[(&str, i32)] = &[("never", 0), ("if_multiline", 1), ("always", 3)];

macro_rules! options {
    ($($name:literal, $section:ident, $tab:ident, $group:literal, $label:literal, $kind:expr;)*) => {
        /// Every PHP code-style option.
        pub const OPTIONS: &[PhpOption] = &[
            $(PhpOption {
                name: $name,
                section: Section::$section,
                tab: Tab::$tab,
                group: $group,
                label: $label,
                kind: $kind,
            },)*
        ];
    };
}

const fn flag(b: bool) -> Kind {
    Kind::Flag(b)
}
const fn number(default: usize) -> Kind {
    Kind::Number { default, max: 1000 }
}
const fn braces(default: &'static str) -> Kind {
    Kind::Choice {
        default,
        choices: BRACES,
    }
}
const fn wrap(default: &'static str) -> Kind {
    Kind::Choice {
        default,
        choices: WRAP,
    }
}
const fn force(default: &'static str) -> Kind {
    Kind::Choice {
        default,
        choices: FORCE,
    }
}

options! {
    // ----- Tabs and Indents ----------------------------------------------
    "USE_TAB_CHARACTER", Indent, TabsAndIndents, "", "Use tab character", flag(false);
    "SMART_TABS", Indent, TabsAndIndents, "", "Smart tabs", flag(false);
    "TAB_SIZE", Indent, TabsAndIndents, "", "Tab size", number(4);
    "INDENT_SIZE", Indent, TabsAndIndents, "", "Indent", number(4);
    "CONTINUATION_INDENT_SIZE", Indent, TabsAndIndents, "", "Continuation indent", number(4);
    "KEEP_INDENTS_ON_EMPTY_LINES", Indent, TabsAndIndents, "", "Keep indents on empty lines", flag(false);
    "INDENT_CODE_IN_PHP_TAGS", Php, TabsAndIndents, "", "Indent code in PHP tags", flag(false);
    "INDENT_BREAK_FROM_CASE", Php, TabsAndIndents, "", "Indent 'break' from 'case'", flag(true);
    "NAMESPACE_INDENT", Php, TabsAndIndents, "", "Indent namespace contents (braced namespaces)", flag(true);
    // ----- Spaces ----------------------------------------------------------
    "SPACE_BEFORE_METHOD_CALL_PARENTHESES", Common, Spaces, "Before Parentheses", "Function/method call parentheses", flag(false);
    "SPACE_BEFORE_ANONYMOUS_CLASS_PARENTHESES", Php, Spaces, "Before Parentheses", "Anonymous class constructor arguments", flag(true);
    "SPACE_BEFORE_METHOD_PARENTHESES", Common, Spaces, "Before Parentheses", "Function/method declaration parentheses", flag(false);
    "SPACE_BEFORE_IF_PARENTHESES", Common, Spaces, "Before Parentheses", "'if' parentheses", flag(true);
    "SPACE_BEFORE_WHILE_PARENTHESES", Common, Spaces, "Before Parentheses", "'while' parentheses", flag(true);
    "SPACE_BEFORE_FOR_PARENTHESES", Common, Spaces, "Before Parentheses", "'for' parentheses", flag(true);
    "SPACE_BEFORE_SWITCH_PARENTHESES", Common, Spaces, "Before Parentheses", "'switch' parentheses", flag(true);
    "SPACE_BEFORE_CATCH_PARENTHESES", Common, Spaces, "Before Parentheses", "'catch' parentheses", flag(true);
    "SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS", Php, Spaces, "Before Parentheses", "Arrow function 'fn' parentheses", flag(false);
    "SPACE_BEFORE_CLOSURE_LEFT_PARENTHESIS", Php, Spaces, "Before Parentheses", "Anonymous function 'function' parentheses", flag(true);
    "SPACE_AROUND_ASSIGNMENT_OPERATORS", Common, Spaces, "Around Operators", "Assignment operators (=, +=, …)", flag(true);
    "SPACE_AROUND_LOGICAL_OPERATORS", Common, Spaces, "Around Operators", "Logical operators (&&, ||)", flag(true);
    "SPACE_AROUND_EQUALITY_OPERATORS", Common, Spaces, "Around Operators", "Equality operators (==, ===, !=)", flag(true);
    "SPACE_AROUND_RELATIONAL_OPERATORS", Common, Spaces, "Around Operators", "Relational operators (<, >, <=, >=, <=>)", flag(true);
    "SPACE_AROUND_BITWISE_OPERATORS", Common, Spaces, "Around Operators", "Bitwise operators (&, |, ^)", flag(true);
    "SPACE_AROUND_ADDITIVE_OPERATORS", Common, Spaces, "Around Operators", "Additive operators (+, -)", flag(true);
    "SPACE_AROUND_MULTIPLICATIVE_OPERATORS", Common, Spaces, "Around Operators", "Multiplicative operators (*, /, %)", flag(true);
    "SPACE_AROUND_SHIFT_OPERATORS", Common, Spaces, "Around Operators", "Shift operators (<<, >>)", flag(true);
    "SPACE_AROUND_UNARY_OPERATOR", Common, Spaces, "Around Operators", "Unary operators (!, -, +, ++, --)", flag(false);
    "CONCAT_SPACES", Php, Spaces, "Around Operators", "Concatenation (.)", flag(true);
    "SPACE_AROUND_NULL_COALESCE_OPERATOR", Php, Spaces, "Around Operators", "Null coalescing (??)", flag(true);
    "SPACE_AROUND_ARROW", Php, Spaces, "Around Operators", "Object access (->)", flag(false);
    "SPACE_AROUND_PIPE_IN_UNION_TYPE", Php, Spaces, "Around Operators", "'|' in union types", flag(false);
    "SPACE_BEFORE_CLASS_LBRACE", Common, Spaces, "Before Left Brace", "Class left brace", flag(true);
    "SPACE_BEFORE_METHOD_LBRACE", Common, Spaces, "Before Left Brace", "Function left brace", flag(true);
    "SPACE_BEFORE_IF_LBRACE", Common, Spaces, "Before Left Brace", "'if' left brace", flag(true);
    "SPACE_BEFORE_ELSE_LBRACE", Common, Spaces, "Before Left Brace", "'else' left brace", flag(true);
    "SPACE_BEFORE_FOR_LBRACE", Common, Spaces, "Before Left Brace", "'for' left brace", flag(true);
    "SPACE_BEFORE_SWITCH_LBRACE", Common, Spaces, "Before Left Brace", "'switch' left brace", flag(true);
    "SPACE_BEFORE_TRY_LBRACE", Common, Spaces, "Before Left Brace", "'try' left brace", flag(true);
    "SPACE_WITHIN_PARENTHESES", Common, Spaces, "Within", "Parentheses", flag(false);
    "SPACE_WITHIN_BRACKETS", Common, Spaces, "Within", "Brackets", flag(false);
    "SPACE_WITHIN_ARRAY_INITIALIZER_BRACES", Common, Spaces, "Within", "Array initializer brackets", flag(false);
    "SPACES_AROUND_VAR_WITHIN_BRACKETS", Php, Spaces, "Within", "Variable within brackets ($a[ $i ])", flag(false);
    "SPACE_AFTER_COMMA", Common, Spaces, "Other", "After comma", flag(true);
    "SPACE_BEFORE_COMMA", Common, Spaces, "Other", "Before comma", flag(false);
    "SPACE_AFTER_TYPE_CAST", Common, Spaces, "Other", "After type cast", flag(true);
    "SPACE_AFTER_UNARY_NOT", Php, Spaces, "Other", "After unary not (!)", flag(false);
    "SPACE_BEFORE_COLON_IN_RETURN_TYPE", Php, Spaces, "Other", "Before colon in return type", flag(false);
    "SPACE_AFTER_COLON_IN_RETURN_TYPE", Php, Spaces, "Other", "After colon in return type", flag(true);
    "SPACE_AFTER_QUEST", Common, Spaces, "Other", "Around '?' and ':' in ternary", flag(true);
    // ----- Wrapping and Braces ---------------------------------------------
    "RIGHT_MARGIN", Common, WrappingAndBraces, "", "Hard wrap at", number(120);
    "WRAP_ON_TYPING", Common, WrappingAndBraces, "", "Wrap on typing", flag(false);
    "REFORMAT_ON_TYPING", Php, WrappingAndBraces, "", "Reformat PHP line after typing '}'", flag(false);
    "KEEP_LINE_BREAKS", Common, WrappingAndBraces, "Keep when reformatting", "Line breaks", flag(true);
    "KEEP_FIRST_COLUMN_COMMENT", Common, WrappingAndBraces, "Keep when reformatting", "Comment at first column", flag(true);
    "KEEP_CONTROL_STATEMENT_IN_ONE_LINE", Common, WrappingAndBraces, "Keep when reformatting", "Control statement in one line", flag(true);
    "KEEP_SIMPLE_METHODS_IN_ONE_LINE", Common, WrappingAndBraces, "Keep when reformatting", "Simple methods in one line", flag(false);
    "KEEP_SIMPLE_CLASSES_IN_ONE_LINE", Common, WrappingAndBraces, "Keep when reformatting", "Simple classes in one line", flag(false);
    "KEEP_SIMPLE_BLOCKS_IN_ONE_LINE", Common, WrappingAndBraces, "Keep when reformatting", "Simple blocks in one line", flag(false);
    "CLASS_BRACE_STYLE", Common, WrappingAndBraces, "Braces placement", "In class declaration", braces("next_line");
    "METHOD_BRACE_STYLE", Common, WrappingAndBraces, "Braces placement", "In function declaration", braces("next_line");
    "LAMBDA_BRACE_STYLE", Common, WrappingAndBraces, "Braces placement", "In closure declaration", braces("end_of_line");
    "BRACE_STYLE", Common, WrappingAndBraces, "Braces placement", "Other", braces("end_of_line");
    "NAMESPACE_BRACE_STYLE", Php, WrappingAndBraces, "Braces placement", "In namespace declaration", braces("next_line");
    "ANONYMOUS_CLASS_BRACE_STYLE", Php, WrappingAndBraces, "Braces placement", "In anonymous class", braces("end_of_line");
    "CALL_PARAMETERS_WRAP", Common, WrappingAndBraces, "Function call arguments", "Wrap", wrap("off");
    "ALIGN_MULTILINE_PARAMETERS_IN_CALLS", Common, WrappingAndBraces, "Function call arguments", "Align when multiline", flag(false);
    "CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", Common, WrappingAndBraces, "Function call arguments", "New line after '('", flag(false);
    "CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", Common, WrappingAndBraces, "Function call arguments", "Place ')' on new line", flag(false);
    "METHOD_PARAMETERS_WRAP", Common, WrappingAndBraces, "Function declaration parameters", "Wrap", wrap("off");
    "ALIGN_MULTILINE_PARAMETERS", Common, WrappingAndBraces, "Function declaration parameters", "Align when multiline", flag(true);
    "METHOD_PARAMETERS_LPAREN_ON_NEXT_LINE", Common, WrappingAndBraces, "Function declaration parameters", "New line after '('", flag(false);
    "METHOD_PARAMETERS_RPAREN_ON_NEXT_LINE", Common, WrappingAndBraces, "Function declaration parameters", "Place ')' on new line", flag(false);
    "METHOD_CALL_CHAIN_WRAP", Common, WrappingAndBraces, "Chained method calls", "Wrap", wrap("off");
    "ALIGN_MULTILINE_CHAINED_METHODS", Common, WrappingAndBraces, "Chained method calls", "Align when multiline", flag(false);
    "PLACE_SEMICOLON_ON_NEW_LINE_FOR_CHAIN", Php, WrappingAndBraces, "Chained method calls", "Place ';' on new line", flag(false);
    "ARRAY_INITIALIZER_WRAP", Common, WrappingAndBraces, "Array initializer", "Wrap", wrap("off");
    "ALIGN_MULTILINE_ARRAY_INITIALIZER_EXPRESSION", Common, WrappingAndBraces, "Array initializer", "Align when multiline", flag(false);
    "ALIGN_KEY_VALUE_PAIRS", Php, WrappingAndBraces, "Array initializer", "Align key-value pairs", flag(false);
    "ARRAY_INITIALIZER_LBRACE_ON_NEXT_LINE", Common, WrappingAndBraces, "Array initializer", "New line after '['", flag(false);
    "ARRAY_INITIALIZER_RBRACE_ON_NEXT_LINE", Common, WrappingAndBraces, "Array initializer", "Place ']' on new line", flag(false);
    "IF_BRACE_FORCE", Common, WrappingAndBraces, "'if()' statement", "Force braces", force("always");
    "ELSE_ON_NEW_LINE", Common, WrappingAndBraces, "'if()' statement", "'else' on new line", flag(false);
    "SPECIAL_ELSE_IF_TREATMENT", Common, WrappingAndBraces, "'if()' statement", "Special 'else if' treatment", flag(true);
    "FOR_BRACE_FORCE", Common, WrappingAndBraces, "'for()'/'foreach()' statements", "Force braces", force("always");
    "WHILE_BRACE_FORCE", Common, WrappingAndBraces, "'while()' statement", "Force braces", force("always");
    "DOWHILE_BRACE_FORCE", Common, WrappingAndBraces, "'do ... while()' statement", "Force braces", force("always");
    "WHILE_ON_NEW_LINE", Common, WrappingAndBraces, "'do ... while()' statement", "'while' on new line", flag(false);
    "CATCH_ON_NEW_LINE", Common, WrappingAndBraces, "'try' statement", "'catch' on new line", flag(false);
    "FINALLY_ON_NEW_LINE", Common, WrappingAndBraces, "'try' statement", "'finally' on new line", flag(false);
    "ALIGN_GROUP_FIELD_DECLARATIONS", Common, WrappingAndBraces, "Assignments", "Align consecutive property declarations", flag(false);
    "ALIGN_CONSECUTIVE_ASSIGNMENTS", Common, WrappingAndBraces, "Assignments", "Align consecutive assignments", flag(false);
    "ALIGN_CLASS_CONSTANTS", Php, WrappingAndBraces, "Assignments", "Align class constants", flag(false);
    "ATTRIBUTES_WRAP", Php, WrappingAndBraces, "Attributes", "Wrap", wrap("normal");
    "MATCH_ARMS_WRAP", Php, WrappingAndBraces, "'match' expression", "Wrap", wrap("on_every_item");
    // ----- Blank Lines -----------------------------------------------------
    "KEEP_BLANK_LINES_IN_DECLARATIONS", Common, BlankLines, "Keep maximum blank lines", "In declarations", number(2);
    "KEEP_BLANK_LINES_IN_CODE", Common, BlankLines, "Keep maximum blank lines", "In code", number(2);
    "KEEP_BLANK_LINES_BEFORE_RBRACE", Common, BlankLines, "Keep maximum blank lines", "Before '}'", number(2);
    "BLANK_LINES_AFTER_OPENING_TAG", Php, BlankLines, "Minimum blank lines", "After opening tag", number(0);
    "BLANK_LINES_BEFORE_PACKAGE", Common, BlankLines, "Minimum blank lines", "Before namespace", number(1);
    "BLANK_LINES_AFTER_PACKAGE", Common, BlankLines, "Minimum blank lines", "After namespace", number(1);
    "BLANK_LINES_BEFORE_IMPORTS", Common, BlankLines, "Minimum blank lines", "Before 'use' statements", number(1);
    "BLANK_LINES_AFTER_IMPORTS", Common, BlankLines, "Minimum blank lines", "After 'use' statements", number(1);
    "BLANK_LINES_AROUND_CLASS", Common, BlankLines, "Minimum blank lines", "Around class", number(1);
    "BLANK_LINES_AROUND_FIELD", Common, BlankLines, "Minimum blank lines", "Around field", number(0);
    "BLANK_LINES_AROUND_CONSTANTS", Php, BlankLines, "Minimum blank lines", "Around class constants", number(0);
    "BLANK_LINES_AROUND_METHOD", Common, BlankLines, "Minimum blank lines", "Around method", number(1);
    "BLANK_LINES_BEFORE_METHOD_BODY", Common, BlankLines, "Minimum blank lines", "Before method body", number(0);
    "BLANK_LINES_BETWEEN_IMPORTS", Php, BlankLines, "Minimum blank lines", "Between 'use' groups (classes, functions, constants)", number(1);
    "BLANK_LINE_BEFORE_RETURN_STATEMENT", Php, BlankLines, "Minimum blank lines", "Before 'return' statement", flag(false);
    // ----- PHPDoc ----------------------------------------------------------
    "ALIGN_PHPDOC_PARAM_NAMES", Php, PhpDoc, "", "Align parameter/property names", flag(false);
    "ALIGN_PHPDOC_COMMENTS", Php, PhpDoc, "", "Align text in tags", flag(false);
    "PHPDOC_BLANK_LINE_BEFORE_TAGS", Php, PhpDoc, "", "Blank line before the first tag", flag(false);
    "PHPDOC_BLANK_LINES_AROUND_PARAMETERS", Php, PhpDoc, "", "Blank lines around parameters", flag(false);
    "PHPDOC_KEEP_BLANK_LINES", Php, PhpDoc, "", "Keep blank lines", flag(true);
    "PHPDOC_WRAP_LONG_LINES", Php, PhpDoc, "", "Wrap long lines", flag(false);
    "PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE", Php, PhpDoc, "Spaces", "Between tag and type", number(1);
    "PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME", Php, PhpDoc, "Spaces", "Between type and name", number(1);
    "PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION", Php, PhpDoc, "Spaces", "Between name and description", number(1);
    "PHPDOC_USE_FQCN", Php, PhpDoc, "Generated PHPDoc", "Use fully-qualified class names", flag(false);
    "PHPDOC_GENERATE_RETURN_VOID", Php, PhpDoc, "Generated PHPDoc", "Add '@return void'", flag(false);
    // ----- Code Conversion -------------------------------------------------
    "LOWER_CASE_BOOLEAN_CONST", Php, CodeConversion, "Constants", "true/false in lower case", flag(true);
    "UPPER_CASE_BOOLEAN_CONST", Php, CodeConversion, "Constants", "TRUE/FALSE in upper case", flag(false);
    "LOWER_CASE_NULL_CONST", Php, CodeConversion, "Constants", "null in lower case", flag(true);
    "UPPER_CASE_NULL_CONST", Php, CodeConversion, "Constants", "NULL in upper case", flag(false);
    "LOWER_CASE_KEYWORDS", Php, CodeConversion, "Constants", "Keywords in lower case", flag(true);
    "FORCE_SHORT_DECLARATION_ARRAY_STYLE", Php, CodeConversion, "Arrays", "Force short declaration style ([])", flag(false);
    "COMMA_AFTER_LAST_ARRAY_ELEMENT", Php, CodeConversion, "Trailing comma", "Multiline arrays", flag(false);
    "COMMA_AFTER_LAST_PARAMETER", Php, CodeConversion, "Trailing comma", "Multiline parameter lists", flag(false);
    "COMMA_AFTER_LAST_ARGUMENT", Php, CodeConversion, "Trailing comma", "Multiline argument lists", flag(false);
    "COMMA_AFTER_LAST_CLOSURE_USE_VAR", Php, CodeConversion, "Trailing comma", "Multiline closure 'use' lists", flag(false);
    "COMMA_AFTER_LAST_MATCH_ARM", Php, CodeConversion, "Trailing comma", "Multiline 'match' arms", flag(false);
    "ELSE_IF_STYLE", Php, CodeConversion, "Control statements", "'else if' / 'elseif'", Kind::Choice { default: "combine", choices: &[("as_is", 0), ("combine", 1), ("separate", 2)] };
    "VARIABLE_NAMING_STYLE", Php, CodeConversion, "Naming", "Variable names", Kind::Choice { default: "mixed", choices: &[("mixed", 0), ("camel_case", 1), ("snake_case", 2)] };
    "STATIC_BEFORE_VISIBILITY", Php, CodeConversion, "Modifiers", "'static' before visibility", flag(false);
    "CLASS_CONSTANT_VISIBILITY", Php, CodeConversion, "Modifiers", "Add 'public' to class constants without visibility", flag(false);
    "TRAIT_USE_ONE_PER_STATEMENT", Php, CodeConversion, "Traits", "One 'use' statement per trait", flag(false);
    "NEW_WITH_PARENTHESES", Php, CodeConversion, "Instantiation", "Add '()' to 'new' without arguments", flag(false);
    "INDENT_HEREDOC_BODY", Php, CodeConversion, "Heredoc / nowdoc", "Indent body and closing marker (PHP 7.3+)", flag(false);
    // ----- Other -----------------------------------------------------------
    "NEW_LINE_AFTER_PHP_OPENING_TAG", Php, Other, "", "New line after PHP opening tag", flag(false);
    "KEEP_RPAREN_AND_LBRACE_ON_ONE_LINE", Php, Other, "", "Keep ') {' on one line in multiline declarations", flag(true);
    "FORCE_EMPTY_METHODS_IN_ONE_LINE", Php, Other, "", "Force empty methods/functions into one line", flag(false);
    "FORCE_EMPTY_CLASSES_IN_ONE_LINE", Php, Other, "", "Force empty classes into one line", flag(false);
    "PLACE_ASSIGNMENT_SIGN_ON_NEXT_LINE", Php, Other, "", "Place assignment sign on next line when wrapping", flag(false);
    "FORMATTER_TAGS_ENABLED", Common, Other, "Formatter control", "Enable @formatter:off / @formatter:on markers", flag(false);
    "IMPORTS_SORT_ALGORITHM", Php, Other, "Imports", "Sort 'use' statements", Kind::Choice { default: "alphabetic", choices: &[("alphabetic", 0), ("length", 1), ("none", 2)] };
    "IMPORTS_GROUP_BY_TYPE", Php, Other, "Imports", "Group by type (classes, functions, constants)", flag(true);
    "IMPORTS_BLANK_LINE_BETWEEN_GROUPS", Php, Other, "Imports", "Blank lines between import groups (count: Blank Lines › Between 'use' groups)", flag(true);
    "IMPORTS_REMOVE_LEADING_SLASH", Php, Other, "Imports", "Remove leading '\\' from imported names", flag(true);
    "IMPORTS_ADD_LEADING_SLASH", Php, Other, "Imports", "Add leading '\\' to imported names (overrides removal)", flag(false);
    "IMPORTS_REMOVE_UNUSED", Php, Other, "Imports", "Remove unused 'use' statements", flag(true);
}

/// The option named `name`.
pub fn option(name: &str) -> Option<&'static PhpOption> {
    OPTIONS.iter().find(|o| o.name == name)
}

/// What an arrangement rule matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    Constant,
    Property,
    Constructor,
    Method,
    /// Trait `use` statements.
    TraitUse,
    EnumCase,
}

/// One arrangement rule: members matching it are placed in rule order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArrangementRule {
    pub kind: Option<MemberKind>,
    /// `public` / `protected` / `private`; `None` matches any.
    pub visibility: Option<String>,
    /// `Some(true)`: static only; `Some(false)`: instance only.
    pub is_static: Option<bool>,
    /// Name regex (empty: any).
    pub name: String,
    /// Sort matches by name instead of keeping their order.
    pub sort_by_name: bool,
}

impl ArrangementRule {
    pub fn new(kind: MemberKind, visibility: Option<&str>, is_static: Option<bool>) -> Self {
        ArrangementRule {
            kind: Some(kind),
            visibility: visibility.map(str::to_string),
            is_static,
            ..Default::default()
        }
    }

    /// Whether a member with these properties matches.
    pub fn matches(&self, kind: MemberKind, visibility: &str, is_static: bool, name: &str) -> bool {
        self.kind.is_none_or(|k| k == kind)
            && self.visibility.as_deref().is_none_or(|v| v == visibility)
            && self.is_static.is_none_or(|s| s == is_static)
            && (self.name.is_empty() || name.contains(self.name.as_str()))
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = self.is_static {
            parts.push(if s { "static" } else { "instance" }.to_string());
        }
        if let Some(v) = &self.visibility {
            parts.push(v.clone());
        }
        parts.push(match self.kind {
            Some(MemberKind::Constant) => "constants".into(),
            Some(MemberKind::Property) => "properties".into(),
            Some(MemberKind::Constructor) => "constructor".into(),
            Some(MemberKind::Method) => "methods".into(),
            Some(MemberKind::TraitUse) => "trait uses".into(),
            Some(MemberKind::EnumCase) => "enum cases".into(),
            None => "members".into(),
        });
        if !self.name.is_empty() {
            parts.push(format!("named *{}*", self.name));
        }
        if self.sort_by_name {
            parts.push("(by name)".into());
        }
        parts.join(" ")
    }
}

/// Settings › Code Style › PHP › Arrangement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    pub rules: Vec<ArrangementRule>,
    /// Keep a getter and its setter next to each other.
    pub group_getters_setters: bool,
    /// Keep overridden methods together, in the parent's order.
    pub keep_overridden_together: bool,
    /// Keep trait `use` statements first.
    pub trait_uses_first: bool,
}

impl Default for Arrangement {
    /// The PSR-style default order: trait uses, constants, enum cases, static
    /// then instance properties by visibility, the constructor, static then
    /// instance methods by visibility.
    fn default() -> Self {
        use MemberKind::*;
        let visibilities = ["public", "protected", "private"];
        let mut rules = vec![ArrangementRule::new(TraitUse, None, None)];
        rules.extend(
            visibilities
                .iter()
                .map(|v| ArrangementRule::new(Constant, Some(v), None)),
        );
        rules.push(ArrangementRule::new(EnumCase, None, None));
        for is_static in [true, false] {
            rules.extend(
                visibilities
                    .iter()
                    .map(|v| ArrangementRule::new(Property, Some(v), Some(is_static))),
            );
        }
        rules.push(ArrangementRule::new(Constructor, None, None));
        for is_static in [true, false] {
            rules.extend(
                visibilities
                    .iter()
                    .map(|v| ArrangementRule::new(Method, Some(v), Some(is_static))),
            );
        }
        Arrangement {
            rules,
            group_getters_setters: true,
            keep_overridden_together: true,
            trait_uses_first: true,
        }
    }
}

impl Arrangement {
    /// Index of the first rule matching a member (rules past the end for
    /// members no rule matches: they keep their place after the others).
    pub fn rank(&self, kind: MemberKind, visibility: &str, is_static: bool, name: &str) -> usize {
        self.rules
            .iter()
            .position(|rule| rule.matches(kind, visibility, is_static, name))
            .unwrap_or(self.rules.len())
    }
}

/// The PHP code style: option values by IntelliJ name plus arrangement.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpStyle {
    /// Values differing from or equal to the default, by option name;
    /// missing options read their default.
    pub values: BTreeMap<String, String>,
    pub arrangement: Arrangement,
}

/// "Set from…" presets.
pub const PRESETS: &[&str] = &[
    "PSR-12",
    "PER Coding Style 2.0",
    "PSR-1/PSR-2",
    "Symfony2",
    "Laravel",
    "Drupal",
    "WordPress",
    "Joomla",
    "Magento2",
    "Zend",
    "CakePHP",
    "PEAR",
];

impl PhpStyle {
    /// The value of `name` (its default when unset or invalid).
    pub fn get(&self, name: &str) -> String {
        let Some(option) = option(name) else {
            return String::new();
        };
        self.values
            .get(name)
            .and_then(|v| option.normalize(v))
            .unwrap_or_else(|| option.default_value())
    }

    /// Sets `name`; false when the option or value is unknown.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        let Some(option) = option(name) else {
            return false;
        };
        match option.normalize(value) {
            Some(value) => {
                if value == option.default_value() {
                    self.values.remove(name);
                } else {
                    self.values.insert(name.to_string(), value);
                }
                true
            }
            None => false,
        }
    }

    pub fn flag(&self, name: &str) -> bool {
        self.get(name) == "true"
    }

    pub fn number(&self, name: &str) -> usize {
        self.get(name).parse().unwrap_or(0)
    }

    pub fn choice(&self, name: &str) -> String {
        self.get(name)
    }

    /// A "Set from…" preset (see [`PRESETS`]).
    ///
    /// Values follow the published standards (PSR-12, PER-CS 2.0, PSR-2,
    /// the php-cs-fixer `@Symfony` rule set, Laravel Pint's `laravel`
    /// preset, the Drupal / WordPress / Joomla / Magento 2 / Zend / CakePHP
    /// / PEAR coding standards). Where a standard is silent the value stays
    /// at RustPHP's default; the reference IDE's bundled presets are not available
    /// for comparison, so some of those remaining values are informed
    /// guesses (marked below).
    pub fn preset(name: &str) -> Option<PhpStyle> {
        let mut style = PhpStyle::default();
        let set = |style: &mut PhpStyle, pairs: &[(&str, &str)]| {
            for (key, value) in pairs {
                assert!(style.set(key, value), "preset {key}={value}");
            }
        };
        // PSR-12 is the base of most presets (and of the defaults).
        let psr12: &[(&str, &str)] = &[
            ("INDENT_SIZE", "4"),
            ("TAB_SIZE", "4"),
            ("CONTINUATION_INDENT_SIZE", "4"),
            ("USE_TAB_CHARACTER", "false"),
            ("CLASS_BRACE_STYLE", "next_line"),
            ("METHOD_BRACE_STYLE", "next_line"),
            ("BRACE_STYLE", "end_of_line"),
            ("LAMBDA_BRACE_STYLE", "end_of_line"),
            ("SPACE_AFTER_TYPE_CAST", "true"),
            ("SPACE_BEFORE_CLOSURE_LEFT_PARENTHESIS", "true"),
            // PSR-12 does not cover arrow functions; the reference IDE writes `fn (`
            // (guess).
            ("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS", "true"),
            ("SPACE_AROUND_UNARY_OPERATOR", "false"),
            ("SPACE_AFTER_UNARY_NOT", "false"),
            ("BLANK_LINES_AFTER_OPENING_TAG", "1"),
            ("BLANK_LINES_BEFORE_PACKAGE", "1"),
            ("BLANK_LINES_AFTER_PACKAGE", "1"),
            ("BLANK_LINES_AFTER_IMPORTS", "1"),
            ("BLANK_LINES_AROUND_METHOD", "1"),
            ("ALIGN_MULTILINE_PARAMETERS", "false"),
            ("CALL_PARAMETERS_WRAP", "on_every_item"),
            ("CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", "true"),
            ("CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", "true"),
            ("METHOD_PARAMETERS_WRAP", "on_every_item"),
            ("METHOD_PARAMETERS_LPAREN_ON_NEXT_LINE", "true"),
            ("METHOD_PARAMETERS_RPAREN_ON_NEXT_LINE", "true"),
            ("KEEP_RPAREN_AND_LBRACE_ON_ONE_LINE", "true"),
            ("IF_BRACE_FORCE", "always"),
            ("FOR_BRACE_FORCE", "always"),
            ("WHILE_BRACE_FORCE", "always"),
            ("DOWHILE_BRACE_FORCE", "always"),
            ("ELSE_ON_NEW_LINE", "false"),
            ("CATCH_ON_NEW_LINE", "false"),
            ("FINALLY_ON_NEW_LINE", "false"),
            ("WHILE_ON_NEW_LINE", "false"),
            ("NEW_LINE_AFTER_PHP_OPENING_TAG", "true"),
            ("LOWER_CASE_BOOLEAN_CONST", "true"),
            ("UPPER_CASE_BOOLEAN_CONST", "false"),
            ("LOWER_CASE_NULL_CONST", "true"),
            ("UPPER_CASE_NULL_CONST", "false"),
            ("LOWER_CASE_KEYWORDS", "true"),
            ("ELSE_IF_STYLE", "combine"),
            ("STATIC_BEFORE_VISIBILITY", "false"),
            // PSR-12 s4: "parentheses MUST always be present" on `new`.
            ("NEW_WITH_PARENTHESES", "true"),
            // PSR-12 s4.2: each trait on its own `use` statement.
            ("TRAIT_USE_ONE_PER_STATEMENT", "true"),
            // PSR-12 s4.3: visibility on all constants (PHP 7.1+).
            ("CLASS_CONSTANT_VISIBILITY", "true"),
            ("IMPORTS_SORT_ALGORITHM", "alphabetic"),
            ("IMPORTS_REMOVE_LEADING_SLASH", "true"),
            ("RIGHT_MARGIN", "120"),
        ];
        match name {
            "PSR-12" => set(&mut style, psr12),
            "PER Coding Style 2.0" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // PER-CS 2.0: short arrays, trailing commas in every
                        // multiline list, `fn(` without a space (as
                        // php-cs-fixer's @PER-CS2.0 applies it).
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                        ("COMMA_AFTER_LAST_PARAMETER", "true"),
                        ("COMMA_AFTER_LAST_ARGUMENT", "true"),
                        ("COMMA_AFTER_LAST_CLOSURE_USE_VAR", "true"),
                        ("COMMA_AFTER_LAST_MATCH_ARM", "true"),
                        ("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS", "false"),
                        ("CONCAT_SPACES", "true"),
                        // s10: heredoc/nowdoc body and closing marker one
                        // level deeper than the opening line.
                        ("INDENT_HEREDOC_BODY", "true"),
                        // s4.4/s8 allow an empty body as `{}` on the
                        // declaration line (php-cs-fixer @PER-CS2.0
                        // `single_line_empty_body`).
                        ("FORCE_EMPTY_METHODS_IN_ONE_LINE", "true"),
                        ("FORCE_EMPTY_CLASSES_IN_ONE_LINE", "true"),
                    ],
                );
            }
            "PSR-1/PSR-2" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // PSR-2 predates the blank line after `<?php`, the
                        // cast spacing and the closing-paren rules.
                        ("BLANK_LINES_AFTER_OPENING_TAG", "0"),
                        ("NEW_LINE_AFTER_PHP_OPENING_TAG", "false"),
                        ("CALL_PARAMETERS_WRAP", "normal"),
                        ("CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", "false"),
                        ("CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", "false"),
                        ("NEW_WITH_PARENTHESES", "false"),
                        ("TRAIT_USE_ONE_PER_STATEMENT", "false"),
                        ("CLASS_CONSTANT_VISIBILITY", "false"),
                    ],
                );
            }
            "Symfony2" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // php-cs-fixer @Symfony: `concat_space: none`,
                        // `cast_spaces: single`, trailing commas in multiline
                        // arrays, `phpdoc_align` (vertical), a blank line
                        // before `return`, `return` type `: void`.
                        ("CONCAT_SPACES", "false"),
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                        ("PHPDOC_BLANK_LINE_BEFORE_TAGS", "true"),
                        ("PHPDOC_BLANK_LINES_AROUND_PARAMETERS", "false"),
                        ("BLANK_LINE_BEFORE_RETURN_STATEMENT", "true"),
                        ("ALIGN_PHPDOC_PARAM_NAMES", "true"),
                        ("ALIGN_PHPDOC_COMMENTS", "true"),
                        ("PHPDOC_GENERATE_RETURN_VOID", "true"),
                        ("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS", "true"),
                    ],
                );
            }
            "Laravel" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // Laravel Pint `laravel` preset: `concat_space:
                        // none`, `not_operator_with_successor_space`,
                        // trailing commas in multiline arrays, short arrays,
                        // a blank line before `return`, `fn (`, and two
                        // spaces between PHPDoc tag, type and name.
                        ("CONCAT_SPACES", "false"),
                        ("SPACE_AFTER_UNARY_NOT", "true"),
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                        ("BLANK_LINE_BEFORE_RETURN_STATEMENT", "true"),
                        ("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS", "true"),
                        ("PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE", "2"),
                        ("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME", "2"),
                        ("PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION", "2"),
                        ("ALIGN_PHPDOC_PARAM_NAMES", "false"),
                        // Pint `braces_position`: anonymous class braces on
                        // the next line (`new class extends Migration` / `{`).
                        ("ANONYMOUS_CLASS_BRACE_STYLE", "next_line"),
                        // Pint keeps `new Foo` / `new static` as written
                        // (`new_with_parentheses` named_class: false) and has
                        // no line-length limit: long lists are not chopped,
                        // multiline lists keep their line breaks.
                        ("NEW_WITH_PARENTHESES", "false"),
                        ("SPACE_BEFORE_ANONYMOUS_CLASS_PARENTHESES", "false"),
                        ("TRAIT_USE_ONE_PER_STATEMENT", "false"),
                        ("CLASS_CONSTANT_VISIBILITY", "false"),
                        ("CALL_PARAMETERS_WRAP", "off"),
                        ("METHOD_PARAMETERS_WRAP", "off"),
                    ],
                );
            }
            "Drupal" => set(
                &mut style,
                &[
                    // Drupal coding standards: 2-space indent, K&R braces
                    // with `else`/`catch` on a new line, upper-case
                    // TRUE/FALSE/NULL, `$a . $b`, trailing commas in
                    // multiline arrays, 80-column soft limit.
                    ("INDENT_SIZE", "2"),
                    ("TAB_SIZE", "2"),
                    ("CONTINUATION_INDENT_SIZE", "2"),
                    ("CLASS_BRACE_STYLE", "end_of_line"),
                    ("METHOD_BRACE_STYLE", "end_of_line"),
                    ("BRACE_STYLE", "end_of_line"),
                    ("LAMBDA_BRACE_STYLE", "end_of_line"),
                    ("ELSE_ON_NEW_LINE", "true"),
                    ("CATCH_ON_NEW_LINE", "true"),
                    ("FINALLY_ON_NEW_LINE", "true"),
                    ("CONCAT_SPACES", "true"),
                    ("SPACE_AFTER_TYPE_CAST", "true"),
                    ("LOWER_CASE_BOOLEAN_CONST", "false"),
                    ("UPPER_CASE_BOOLEAN_CONST", "true"),
                    ("LOWER_CASE_NULL_CONST", "false"),
                    ("UPPER_CASE_NULL_CONST", "true"),
                    ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                    ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                    ("ELSE_IF_STYLE", "combine"),
                    ("BLANK_LINES_AFTER_OPENING_TAG", "1"),
                    ("RIGHT_MARGIN", "80"),
                ],
            ),
            "WordPress" => set(
                &mut style,
                &[
                    // WordPress PHP coding standards: tabs, K&R braces,
                    // spaces inside parentheses and brackets, `! $x`,
                    // `array()`, aligned `=>` and `=`, `elseif`, snake_case.
                    ("USE_TAB_CHARACTER", "true"),
                    ("CLASS_BRACE_STYLE", "end_of_line"),
                    ("METHOD_BRACE_STYLE", "end_of_line"),
                    ("BRACE_STYLE", "end_of_line"),
                    ("LAMBDA_BRACE_STYLE", "end_of_line"),
                    ("SPACE_WITHIN_PARENTHESES", "true"),
                    ("SPACE_WITHIN_ARRAY_INITIALIZER_BRACES", "true"),
                    ("SPACES_AROUND_VAR_WITHIN_BRACKETS", "true"),
                    ("SPACE_AFTER_UNARY_NOT", "true"),
                    ("SPACE_AFTER_TYPE_CAST", "true"),
                    ("CONCAT_SPACES", "true"),
                    ("ALIGN_KEY_VALUE_PAIRS", "true"),
                    ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
                    ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "false"),
                    ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                    ("ELSE_IF_STYLE", "combine"),
                    ("VARIABLE_NAMING_STYLE", "snake_case"),
                    ("LOWER_CASE_BOOLEAN_CONST", "true"),
                    ("LOWER_CASE_NULL_CONST", "true"),
                    // WordPress sets no hard limit; the reference IDE keeps 120
                    // (guess).
                    ("RIGHT_MARGIN", "120"),
                ],
            ),
            "Joomla" => set(
                &mut style,
                &[
                    // Joomla coding standards: tabs, Allman braces
                    // everywhere, `else`/`catch` on a new line, a blank
                    // line before `return`, 150 columns.
                    ("USE_TAB_CHARACTER", "true"),
                    ("CLASS_BRACE_STYLE", "next_line"),
                    ("METHOD_BRACE_STYLE", "next_line"),
                    ("BRACE_STYLE", "next_line"),
                    ("LAMBDA_BRACE_STYLE", "next_line"),
                    ("ANONYMOUS_CLASS_BRACE_STYLE", "next_line"),
                    ("ELSE_ON_NEW_LINE", "true"),
                    ("CATCH_ON_NEW_LINE", "true"),
                    ("FINALLY_ON_NEW_LINE", "true"),
                    ("WHILE_ON_NEW_LINE", "true"),
                    ("BLANK_LINE_BEFORE_RETURN_STATEMENT", "true"),
                    ("CONCAT_SPACES", "true"),
                    ("SPACE_AFTER_TYPE_CAST", "true"),
                    ("RIGHT_MARGIN", "150"),
                ],
            ),
            "Magento2" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // Magento 2 (PSR-12 based): `(int)$x` without a
                        // space, short arrays, trailing commas in multiline
                        // arrays, `$a . $b`.
                        ("SPACE_AFTER_TYPE_CAST", "false"),
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                        ("CONCAT_SPACES", "true"),
                    ],
                );
            }
            "Zend" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // Zend Framework / Laminas (PSR-12 based): `$a . $b`,
                        // short arrays, 120-column hard limit.
                        ("CONCAT_SPACES", "true"),
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("RIGHT_MARGIN", "120"),
                    ],
                );
            }
            "CakePHP" => {
                set(&mut style, psr12);
                set(
                    &mut style,
                    &[
                        // CakePHP (PSR-12 based): `$a . $b`, `(int)$x`
                        // without a space, short arrays, trailing commas.
                        ("CONCAT_SPACES", "true"),
                        ("SPACE_AFTER_TYPE_CAST", "false"),
                        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
                        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
                    ],
                );
            }
            "PEAR" => set(
                &mut style,
                &[
                    // PEAR coding standards: class and function braces on
                    // the next line, control braces on the same line,
                    // `$a . $b`, `array()`, 75–85 columns.
                    ("CLASS_BRACE_STYLE", "next_line"),
                    ("METHOD_BRACE_STYLE", "next_line"),
                    ("BRACE_STYLE", "end_of_line"),
                    ("LAMBDA_BRACE_STYLE", "end_of_line"),
                    ("CONCAT_SPACES", "true"),
                    ("SPACE_AFTER_TYPE_CAST", "true"),
                    ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "false"),
                    ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
                    ("RIGHT_MARGIN", "85"),
                ],
            ),
            _ => return None,
        }
        Some(style)
    }

    /// The `[*.php]` EditorConfig section (standard keys + `ij_php_*`).
    pub fn editorconfig(&self) -> String {
        let mut out = String::from("[*.{php,phtml,inc}]\n");
        out.push_str(&format!(
            "indent_style = {}\nindent_size = {}\ntab_width = {}\nmax_line_length = {}\n",
            if self.flag("USE_TAB_CHARACTER") {
                "tab"
            } else {
                "space"
            },
            self.number("INDENT_SIZE"),
            self.number("TAB_SIZE"),
            self.number("RIGHT_MARGIN"),
        ));
        for option in OPTIONS {
            let key = option.editorconfig_key();
            if !key.starts_with("ij_") {
                // Standard keys were written above.
                continue;
            }
            out.push_str(&format!(
                "{key} = {}\n",
                option.editorconfig_value(&self.get(option.name))
            ));
        }
        out
    }

    /// Applies one EditorConfig property of a PHP section; false when it
    /// is not a PHP code-style property.
    pub fn import_editorconfig_property(&mut self, key: &str, value: &str) -> bool {
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "indent_style" => self.set(
                "USE_TAB_CHARACTER",
                if value == "tab" { "true" } else { "false" },
            ),
            "indent_size" => self.set("INDENT_SIZE", value),
            "tab_width" => self.set("TAB_SIZE", value),
            "max_line_length" => self.set("RIGHT_MARGIN", value),
            _ => {
                if let Some((name, _)) = EDITORCONFIG_KEYS.iter().find(|(_, k)| *k == key) {
                    return self.set(name, value);
                }
                let Some(name) = key.strip_prefix("ij_php_") else {
                    return false;
                };
                let name = name.to_ascii_uppercase();
                self.set(&name, value)
            }
        }
    }

    /// Imports the PHP sections (`[*.php]`, `[*.{php,…}]`, `[*]`) of an
    /// `.editorconfig`; returns the number of properties applied.
    pub fn import_editorconfig(&mut self, text: &str) -> usize {
        let mut applies = false;
        let mut count = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if line.starts_with('[') {
                applies = line == "[*]" || line.contains("php");
                continue;
            }
            if !applies {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                if self.import_editorconfig_property(key, value) {
                    count += 1;
                }
            }
        }
        count
    }

    /// IntelliJ code-style XML (`<code_scheme>` with `PHPCodeStyleSettings`
    /// and `codeStyleSettings language="PHP"`), as the reference IDE exports it.
    pub fn to_intellij_xml(&self, scheme_name: &str) -> String {
        let value = |option: &PhpOption| -> String {
            let v = self.get(option.name);
            match option.kind {
                // IntelliJ stores choices of common options as integers.
                Kind::Choice { choices, .. } if option.section != Section::Php => choices
                    .iter()
                    .find(|(name, _)| *name == v)
                    .map(|(_, n)| n.to_string())
                    .unwrap_or(v),
                Kind::Choice { .. } => v.to_ascii_uppercase(),
                _ => v,
            }
        };
        let section = |which: Section, indent: &str| -> String {
            OPTIONS
                .iter()
                .filter(|o| o.section == which)
                .map(|o| {
                    format!(
                        "{indent}<option name=\"{}\" value=\"{}\" />\n",
                        o.name,
                        xml_escape(&value(o))
                    )
                })
                .collect()
        };
        format!(
            "<code_scheme name=\"{}\" version=\"173\">\n  <PHPCodeStyleSettings>\n{}  </PHPCodeStyleSettings>\n  <codeStyleSettings language=\"PHP\">\n{}    <indentOptions>\n{}    </indentOptions>\n  </codeStyleSettings>\n</code_scheme>\n",
            xml_escape(scheme_name),
            section(Section::Php, "    "),
            section(Section::Common, "    "),
            section(Section::Indent, "      "),
        )
    }

    /// Reads the PHP options of an IntelliJ code-style XML (a `<code_scheme>`
    /// file or a project `codeStyleConfig`); returns the number applied.
    pub fn import_intellij_xml(&mut self, text: &str) -> Result<usize, String> {
        if text.len() > 4 * 1024 * 1024 {
            return Err("Code style XML exceeds 4 MiB".into());
        }
        let document = roxmltree::Document::parse_with_options(
            text,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 200_000,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        let mut count = 0;
        for node in document.descendants().filter(|n| n.has_tag_name("option")) {
            let in_php = node.ancestors().any(|a| {
                a.has_tag_name("PHPCodeStyleSettings")
                    || (a.has_tag_name("codeStyleSettings")
                        && a.attribute("language") == Some("PHP"))
            });
            if !in_php {
                continue;
            }
            let (Some(name), Some(value)) = (node.attribute("name"), node.attribute("value"))
            else {
                continue;
            };
            if self.set(name, &value.to_ascii_lowercase()) {
                count += 1;
            }
        }
        Ok(count)
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_unique_and_defaults_valid() {
        let mut names: Vec<&str> = OPTIONS.iter().map(|o| o.name).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "duplicate option names");
        for o in OPTIONS {
            assert_eq!(
                o.normalize(&o.default_value()).as_deref(),
                Some(o.default_value().as_str()),
                "{}",
                o.name
            );
        }
        for tab in Tab::ALL {
            if *tab != Tab::Arrangement {
                assert!(OPTIONS.iter().any(|o| o.tab == *tab), "{tab:?} has options");
            }
        }
        assert!(OPTIONS.len() > 100);
    }

    #[test]
    fn values_default_set_and_validate() {
        let mut style = PhpStyle::default();
        assert!(style.flag("SPACE_BEFORE_IF_PARENTHESES"));
        assert_eq!(style.choice("CLASS_BRACE_STYLE"), "next_line");
        assert!(style.set("CLASS_BRACE_STYLE", "END_OF_LINE"));
        assert_eq!(style.choice("CLASS_BRACE_STYLE"), "end_of_line");
        assert!(style.set("CLASS_BRACE_STYLE", "2"), "IntelliJ integer");
        assert_eq!(style.choice("CLASS_BRACE_STYLE"), "next_line");
        assert!(style.values.is_empty(), "defaults are not stored");
        assert!(!style.set("INDENT_SIZE", "lots"));
        assert!(!style.set("NO_SUCH_OPTION", "true"));
        assert!(style.set("INDENT_SIZE", "2"));
        assert_eq!(style.number("INDENT_SIZE"), 2);
        let json = serde_json::to_string(&style).unwrap();
        assert_eq!(serde_json::from_str::<PhpStyle>(&json).unwrap(), style);
        // Older schemes without the PHP section read the defaults.
        assert_eq!(
            serde_json::from_str::<PhpStyle>("{}").unwrap(),
            PhpStyle::default()
        );
    }

    #[test]
    fn every_preset_exists_and_differs_where_expected() {
        for name in PRESETS {
            assert!(PhpStyle::preset(name).is_some(), "{name}");
        }
        assert!(PhpStyle::preset("Nonsense").is_none());
        let wp = PhpStyle::preset("WordPress").unwrap();
        assert!(wp.flag("USE_TAB_CHARACTER") && wp.flag("SPACE_WITHIN_PARENTHESES"));
        assert_eq!(wp.choice("CLASS_BRACE_STYLE"), "end_of_line");
        let drupal = PhpStyle::preset("Drupal").unwrap();
        assert_eq!(drupal.number("INDENT_SIZE"), 2);
        assert!(drupal.flag("UPPER_CASE_BOOLEAN_CONST"));
        let per = PhpStyle::preset("PER Coding Style 2.0").unwrap();
        assert!(per.flag("COMMA_AFTER_LAST_PARAMETER"));
        let joomla = PhpStyle::preset("Joomla").unwrap();
        assert_eq!(joomla.choice("BRACE_STYLE"), "next_line");
        assert_ne!(
            PhpStyle::preset("PSR-1/PSR-2").unwrap(),
            PhpStyle::preset("PSR-12").unwrap()
        );
    }

    #[test]
    fn editorconfig_round_trips_every_option() {
        let style = PhpStyle::preset("WordPress").unwrap();
        let text = format!(
            "root = true\n\n[*.py]\nindent_size = 7\n\n{}",
            style.editorconfig()
        );
        assert!(
            text.contains("ij_php_spaces_within_parentheses = true"),
            "{text}"
        );
        assert!(text.contains("indent_style = tab"));
        assert!(
            !text.contains("ij_php_use_tab_character"),
            "standard key only"
        );
        assert!(text.contains("ij_php_block_brace_style = end_of_line"));
        let mut back = PhpStyle::default();
        assert_eq!(back.import_editorconfig(&text), OPTIONS.len());
        assert_eq!(back.values, style.values, "Python section ignored");
        // Every option has exactly one key and the key reads back.
        let mut keys: Vec<String> = OPTIONS.iter().map(|o| o.editorconfig_key()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), OPTIONS.len());
        for option in OPTIONS {
            let mut one = PhpStyle::default();
            let value = option.editorconfig_value(&option.default_value());
            assert!(
                one.import_editorconfig_property(&option.editorconfig_key(), &value),
                "{}",
                option.name
            );
            assert!(
                one.import_editorconfig_property(&option.legacy_editorconfig_key(), &value),
                "legacy {}",
                option.name
            );
        }
        let mut partial = PhpStyle::default();
        assert_eq!(
            partial
                .import_editorconfig("[*.php]\nij_php_concat_spaces = false\nij_php_unknown = 1\n"),
            1
        );
        assert!(!partial.flag("CONCAT_SPACES"));
    }

    #[test]
    fn editorconfig_reads_rustphp_exports() {
        // Keys as reference-IDE 2024 writes them (a Laravel-Lang/lang export).
        let export = "[*.php]\nij_php_align_assignments = true\nij_php_blank_lines_before_return_statement = 1\nij_php_block_brace_style = end_of_line\nij_php_call_parameters_new_line_after_left_paren = true\nij_php_do_while_brace_force = always\nij_php_import_sorting = alphabetic\nij_php_keep_blank_lines_before_right_brace = 0\nij_php_namespace_brace_style = 2\nij_php_space_before_class_left_brace = true\nij_php_spaces_around_null_coalesce_operator = true\nij_php_spaces_within_parentheses = true\nij_php_multiline_chained_calls_semicolon_on_new_line = true\nij_php_blank_lines_between_imports = 2\nij_php_see_weight = 6\nij_continuation_indent_size = 8\n";
        let mut style = PhpStyle::default();
        assert_eq!(style.import_editorconfig(export), 14);
        assert!(style.flag("ALIGN_CONSECUTIVE_ASSIGNMENTS"));
        assert!(style.flag("BLANK_LINE_BEFORE_RETURN_STATEMENT"));
        assert!(style.flag("SPACE_WITHIN_PARENTHESES"));
        assert!(style.flag("PLACE_SEMICOLON_ON_NEW_LINE_FOR_CHAIN"));
        assert_eq!(style.choice("NAMESPACE_BRACE_STYLE"), "next_line");
        assert_eq!(style.number("KEEP_BLANK_LINES_BEFORE_RBRACE"), 0);
        assert_eq!(style.number("BLANK_LINES_BETWEEN_IMPORTS"), 2);
        assert_eq!(style.number("CONTINUATION_INDENT_SIZE"), 8);
        let text = style.editorconfig();
        assert!(
            text.contains("ij_php_blank_lines_before_return_statement = 1"),
            "{text}"
        );
        assert!(text.contains("ij_php_import_sorting = alphabetic"));
        assert!(text.contains("ij_continuation_indent_size = 8"));
        // The pre-rustphp-named key and the old sort value still import.
        let mut legacy = PhpStyle::default();
        assert_eq!(
            legacy.import_editorconfig("[*.php]\nij_php_space_within_brackets = true\nij_php_imports_sort_algorithm = alphabetical\n"),
            2
        );
        assert!(legacy.flag("SPACE_WITHIN_BRACKETS"));
        assert_eq!(legacy.choice("IMPORTS_SORT_ALGORITHM"), "alphabetic");
    }

    #[test]
    fn presets_follow_their_standards() {
        let laravel = PhpStyle::preset("Laravel").unwrap();
        assert!(!laravel.flag("CONCAT_SPACES") && laravel.flag("SPACE_AFTER_UNARY_NOT"));
        assert_eq!(
            laravel.number("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME"),
            2
        );
        assert!(laravel.flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE"));
        let symfony = PhpStyle::preset("Symfony2").unwrap();
        assert!(
            !symfony.flag("CONCAT_SPACES") && symfony.flag("BLANK_LINE_BEFORE_RETURN_STATEMENT")
        );
        let per = PhpStyle::preset("PER Coding Style 2.0").unwrap();
        assert!(
            per.flag("COMMA_AFTER_LAST_CLOSURE_USE_VAR")
                && !per.flag("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS")
        );
        let psr2 = PhpStyle::preset("PSR-1/PSR-2").unwrap();
        assert_eq!(psr2.number("BLANK_LINES_AFTER_OPENING_TAG"), 0);
        assert!(!PhpStyle::preset("Magento2")
            .unwrap()
            .flag("SPACE_AFTER_TYPE_CAST"));
        assert_eq!(
            PhpStyle::preset("Joomla").unwrap().number("RIGHT_MARGIN"),
            150
        );
        assert!(PhpStyle::preset("Joomla")
            .unwrap()
            .flag("WHILE_ON_NEW_LINE"));
        assert!(PhpStyle::preset("PEAR")
            .unwrap()
            .flag("ALIGN_CONSECUTIVE_ASSIGNMENTS"));
        assert!(PhpStyle::preset("Zend")
            .unwrap()
            .flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE"));
        assert!(!PhpStyle::preset("CakePHP")
            .unwrap()
            .flag("SPACE_AFTER_TYPE_CAST"));
        assert!(PhpStyle::preset("WordPress")
            .unwrap()
            .flag("ALIGN_KEY_VALUE_PAIRS"));
        assert!(PhpStyle::preset("Drupal").unwrap().flag("ELSE_ON_NEW_LINE"));
        // Presets never touch the arrangement rules.
        for name in PRESETS {
            assert_eq!(
                PhpStyle::preset(name).unwrap().arrangement,
                Arrangement::default()
            );
        }
    }

    #[test]
    fn intellij_xml_round_trips_and_reads_rustphp_exports() {
        let style = PhpStyle::preset("Drupal").unwrap();
        let xml = style.to_intellij_xml("Drupal");
        assert!(
            xml.contains("<option name=\"CLASS_BRACE_STYLE\" value=\"1\" />"),
            "{xml}"
        );
        assert!(xml.contains("<option name=\"UPPER_CASE_BOOLEAN_CONST\" value=\"true\" />"));
        let mut back = PhpStyle::default();
        assert_eq!(back.import_intellij_xml(&xml).unwrap(), OPTIONS.len());
        assert_eq!(back.values, style.values);
        // A rustphp project code style (only some options, other languages present).
        let rustphp = r#"<component name="ProjectCodeStyleConfiguration">
  <code_scheme name="Project" version="173">
    <JSCodeStyleSettings><option name="CONCAT_SPACES" value="false" /></JSCodeStyleSettings>
    <PHPCodeStyleSettings>
      <option name="ALIGN_KEY_VALUE_PAIRS" value="true" />
      <option name="ELSE_IF_STYLE" value="AS_IS" />
    </PHPCodeStyleSettings>
    <codeStyleSettings language="PHP">
      <option name="BRACE_STYLE" value="2" />
      <indentOptions><option name="INDENT_SIZE" value="2" /></indentOptions>
    </codeStyleSettings>
  </code_scheme>
</component>"#;
        let mut imported = PhpStyle::default();
        assert_eq!(imported.import_intellij_xml(rustphp).unwrap(), 4);
        assert!(imported.flag("ALIGN_KEY_VALUE_PAIRS"));
        assert!(
            imported.flag("CONCAT_SPACES"),
            "the JavaScript option is not PHP's"
        );
        assert_eq!(imported.choice("ELSE_IF_STYLE"), "as_is");
        assert_eq!(imported.choice("BRACE_STYLE"), "next_line");
        assert_eq!(imported.number("INDENT_SIZE"), 2);
        assert!(imported.import_intellij_xml("<oops").is_err());
    }

    #[test]
    fn default_arrangement_orders_members_psr_style() {
        let a = Arrangement::default();
        use MemberKind::*;
        let rank = |k, v, s| a.rank(k, v, s, "x");
        assert!(rank(TraitUse, "public", false) < rank(Constant, "public", false));
        assert!(rank(Constant, "private", false) < rank(Property, "public", true));
        assert!(rank(Property, "public", true) < rank(Property, "public", false));
        assert!(rank(Property, "private", false) < rank(Constructor, "public", false));
        assert!(rank(Constructor, "public", false) < rank(Method, "public", true));
        assert!(rank(Method, "public", false) < rank(Method, "private", false));
        assert!(a.group_getters_setters && a.keep_overridden_together);
        assert_eq!(a.rules[0].describe(), "trait uses");
        assert_eq!(
            a.rules.last().unwrap().describe(),
            "instance private methods"
        );
    }
}
