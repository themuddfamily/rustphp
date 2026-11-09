//! PHP token kinds (PHP 5.6–8.5 token set), named after the `T_*`
//! constants of `token_get_all()` so that dumps can be compared with PHP.

use rustphp_core::{TextRange, TextSize};

macro_rules! php_token_kinds {
    ($($(#[$meta:meta])* $variant:ident => $name:literal,)*) => {
        /// A PHP token kind. [`PhpTokenKind::php_name`] gives the name PHP's
        /// `token_name()` uses (or the character itself for one-character
        /// tokens, which `token_get_all()` returns as plain strings).
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum PhpTokenKind {
            $($(#[$meta])* $variant,)*
        }

        impl PhpTokenKind {
            /// Every kind, in declaration order.
            pub const ALL: &'static [PhpTokenKind] = &[$(PhpTokenKind::$variant,)*];

            /// `T_*` name as printed by PHP's `token_name()`; one-character
            /// tokens return the character itself (e.g. `";"`).
            pub fn php_name(self) -> &'static str {
                match self {
                    $(PhpTokenKind::$variant => $name,)*
                }
            }
        }
    };
}

php_token_kinds! {
    // Markup and trivia.
    /// Text outside `<?php … ?>` (and everything after `__halt_compiler();`).
    InlineHtml => "T_INLINE_HTML",
    /// `<?php` plus one following whitespace character, or a short `<?`.
    OpenTag => "T_OPEN_TAG",
    OpenTagWithEcho => "T_OPEN_TAG_WITH_ECHO",
    /// `?>` plus one following newline.
    CloseTag => "T_CLOSE_TAG",
    Whitespace => "T_WHITESPACE",
    /// `//`, `#` and `/* */` comments.
    Comment => "T_COMMENT",
    /// `/** … */`.
    DocComment => "T_DOC_COMMENT",
    BadCharacter => "T_BAD_CHARACTER",

    // Names and literals.
    Variable => "T_VARIABLE",
    /// Identifier (also keywords used as identifiers after `->`).
    String => "T_STRING",
    NameQualified => "T_NAME_QUALIFIED",
    NameFullyQualified => "T_NAME_FULLY_QUALIFIED",
    NameRelative => "T_NAME_RELATIVE",
    LNumber => "T_LNUMBER",
    DNumber => "T_DNUMBER",
    ConstantEncapsedString => "T_CONSTANT_ENCAPSED_STRING",
    /// Literal text inside an interpolated string, heredoc or nowdoc.
    EncapsedAndWhitespace => "T_ENCAPSED_AND_WHITESPACE",
    StartHeredoc => "T_START_HEREDOC",
    EndHeredoc => "T_END_HEREDOC",
    /// `{` of `{$expr}` inside a string.
    CurlyOpen => "T_CURLY_OPEN",
    /// `${` inside a string.
    DollarOpenCurlyBraces => "T_DOLLAR_OPEN_CURLY_BRACES",
    /// `name` in `"${name}"` / `"${name[…]}"`.
    StringVarname => "T_STRING_VARNAME",
    /// `0` in `"$a[0]"`.
    NumString => "T_NUM_STRING",
    /// `#[`.
    Attribute => "T_ATTRIBUTE",

    // Casts.
    IntCast => "T_INT_CAST",
    DoubleCast => "T_DOUBLE_CAST",
    StringCast => "T_STRING_CAST",
    ArrayCast => "T_ARRAY_CAST",
    ObjectCast => "T_OBJECT_CAST",
    BoolCast => "T_BOOL_CAST",
    UnsetCast => "T_UNSET_CAST",
    /// `(void)` (PHP 8.5).
    VoidCast => "T_VOID_CAST",

    // Keywords.
    Abstract => "T_ABSTRACT",
    LogicalAnd => "T_LOGICAL_AND",
    Array => "T_ARRAY",
    As => "T_AS",
    Break => "T_BREAK",
    Callable => "T_CALLABLE",
    Case => "T_CASE",
    Catch => "T_CATCH",
    Class => "T_CLASS",
    Clone => "T_CLONE",
    Const => "T_CONST",
    Continue => "T_CONTINUE",
    Declare => "T_DECLARE",
    Default => "T_DEFAULT",
    Do => "T_DO",
    Echo => "T_ECHO",
    Else => "T_ELSE",
    ElseIf => "T_ELSEIF",
    Empty => "T_EMPTY",
    EndDeclare => "T_ENDDECLARE",
    EndFor => "T_ENDFOR",
    EndForeach => "T_ENDFOREACH",
    EndIf => "T_ENDIF",
    EndSwitch => "T_ENDSWITCH",
    EndWhile => "T_ENDWHILE",
    Enum => "T_ENUM",
    Eval => "T_EVAL",
    /// `exit` and `die`.
    Exit => "T_EXIT",
    Extends => "T_EXTENDS",
    Final => "T_FINAL",
    Finally => "T_FINALLY",
    Fn => "T_FN",
    For => "T_FOR",
    Foreach => "T_FOREACH",
    Function => "T_FUNCTION",
    Global => "T_GLOBAL",
    Goto => "T_GOTO",
    HaltCompiler => "T_HALT_COMPILER",
    If => "T_IF",
    Implements => "T_IMPLEMENTS",
    Include => "T_INCLUDE",
    IncludeOnce => "T_INCLUDE_ONCE",
    InstanceOf => "T_INSTANCEOF",
    InsteadOf => "T_INSTEADOF",
    Interface => "T_INTERFACE",
    Isset => "T_ISSET",
    List => "T_LIST",
    Match => "T_MATCH",
    Namespace => "T_NAMESPACE",
    New => "T_NEW",
    LogicalOr => "T_LOGICAL_OR",
    LogicalXor => "T_LOGICAL_XOR",
    Print => "T_PRINT",
    Private => "T_PRIVATE",
    Protected => "T_PROTECTED",
    Public => "T_PUBLIC",
    /// `private(set)` (PHP 8.4).
    PrivateSet => "T_PRIVATE_SET",
    ProtectedSet => "T_PROTECTED_SET",
    PublicSet => "T_PUBLIC_SET",
    Readonly => "T_READONLY",
    Require => "T_REQUIRE",
    RequireOnce => "T_REQUIRE_ONCE",
    Return => "T_RETURN",
    Static => "T_STATIC",
    Switch => "T_SWITCH",
    Throw => "T_THROW",
    Trait => "T_TRAIT",
    Try => "T_TRY",
    Unset => "T_UNSET",
    Use => "T_USE",
    Var => "T_VAR",
    While => "T_WHILE",
    Yield => "T_YIELD",
    /// `yield from`, including the whitespace/comments between the words.
    YieldFrom => "T_YIELD_FROM",

    // Magic constants.
    ClassC => "T_CLASS_C",
    TraitC => "T_TRAIT_C",
    FuncC => "T_FUNC_C",
    MethodC => "T_METHOD_C",
    Line => "T_LINE",
    File => "T_FILE",
    Dir => "T_DIR",
    NsC => "T_NS_C",
    PropertyC => "T_PROPERTY_C",

    // Multi-character operators.
    PlusEqual => "T_PLUS_EQUAL",
    MinusEqual => "T_MINUS_EQUAL",
    MulEqual => "T_MUL_EQUAL",
    DivEqual => "T_DIV_EQUAL",
    ConcatEqual => "T_CONCAT_EQUAL",
    ModEqual => "T_MOD_EQUAL",
    AndEqual => "T_AND_EQUAL",
    OrEqual => "T_OR_EQUAL",
    XorEqual => "T_XOR_EQUAL",
    SlEqual => "T_SL_EQUAL",
    SrEqual => "T_SR_EQUAL",
    PowEqual => "T_POW_EQUAL",
    CoalesceEqual => "T_COALESCE_EQUAL",
    BooleanOr => "T_BOOLEAN_OR",
    BooleanAnd => "T_BOOLEAN_AND",
    IsEqual => "T_IS_EQUAL",
    IsNotEqual => "T_IS_NOT_EQUAL",
    IsIdentical => "T_IS_IDENTICAL",
    IsNotIdentical => "T_IS_NOT_IDENTICAL",
    IsSmallerOrEqual => "T_IS_SMALLER_OR_EQUAL",
    IsGreaterOrEqual => "T_IS_GREATER_OR_EQUAL",
    Spaceship => "T_SPACESHIP",
    Inc => "T_INC",
    Dec => "T_DEC",
    ObjectOperator => "T_OBJECT_OPERATOR",
    NullsafeObjectOperator => "T_NULLSAFE_OBJECT_OPERATOR",
    DoubleArrow => "T_DOUBLE_ARROW",
    DoubleColon => "T_DOUBLE_COLON",
    NsSeparator => "T_NS_SEPARATOR",
    Ellipsis => "T_ELLIPSIS",
    Coalesce => "T_COALESCE",
    Pow => "T_POW",
    Sl => "T_SL",
    Sr => "T_SR",
    /// `|>` (PHP 8.5).
    Pipe => "T_PIPE",
    /// `&` followed by a variable or `...` (PHP 8.1 split of `&`).
    AmpersandFollowedByVarOrVararg => "T_AMPERSAND_FOLLOWED_BY_VAR_OR_VARARG",
    AmpersandNotFollowedByVarOrVararg => "T_AMPERSAND_NOT_FOLLOWED_BY_VAR_OR_VARARG",

    // One-character tokens.
    Semicolon => ";",
    Colon => ":",
    Comma => ",",
    Dot => ".",
    LBracket => "[",
    RBracket => "]",
    LParen => "(",
    RParen => ")",
    LBrace => "{",
    RBrace => "}",
    Bar => "|",
    Caret => "^",
    Plus => "+",
    Minus => "-",
    Slash => "/",
    Star => "*",
    Eq => "=",
    Percent => "%",
    Bang => "!",
    Tilde => "~",
    Dollar => "$",
    Lt => "<",
    Gt => ">",
    Question => "?",
    At => "@",
    /// `"` (or `b"`) delimiting an interpolated string.
    DoubleQuote => "\"",
    Backtick => "`",
}

use PhpTokenKind::*;

impl PhpTokenKind {
    /// Whitespace and comments.
    pub fn is_trivia(self) -> bool {
        matches!(self, Whitespace | Comment | DocComment)
    }

    pub fn is_comment(self) -> bool {
        matches!(self, Comment | DocComment)
    }

    /// Reserved words (including `yield from`, the PHP 8.4 `public(set)`
    /// family and the magic constants).
    pub fn is_keyword(self) -> bool {
        (Abstract as u16..=YieldFrom as u16).contains(&(self as u16)) || self.is_magic_constant()
    }

    pub fn is_magic_constant(self) -> bool {
        (ClassC as u16..=PropertyC as u16).contains(&(self as u16))
    }

    pub fn is_cast(self) -> bool {
        (IntCast as u16..=VoidCast as u16).contains(&(self as u16))
    }

    /// Operators and punctuation (everything from `+=` to `` ` ``).
    pub fn is_operator(self) -> bool {
        (PlusEqual as u16..=Tilde as u16).contains(&(self as u16))
            || matches!(self, Dollar | Lt | Gt | Question | At)
    }

    /// Parts of string literals (delimiters and literal text).
    pub fn is_string_part(self) -> bool {
        matches!(
            self,
            ConstantEncapsedString
                | EncapsedAndWhitespace
                | StartHeredoc
                | EndHeredoc
                | DoubleQuote
                | Backtick
        )
    }

    /// Names: identifiers and namespaced names.
    pub fn is_name(self) -> bool {
        matches!(
            self,
            String | NameQualified | NameFullyQualified | NameRelative
        )
    }
}

/// A token: its kind and byte range in the source.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PhpToken {
    pub kind: PhpTokenKind,
    pub range: TextRange,
}

impl PhpToken {
    pub fn len(&self) -> TextSize {
        self.range.len()
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// The token's text in `src`.
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.range]
    }
}

/// Reserved words that the scanner maps directly (lower-case spelling).
/// `enum`, `yield`, `__halt_compiler` and the `(set)` modifiers need
/// lookahead and are handled by the lexer itself.
pub(crate) fn keyword(lower: &str) -> Option<PhpTokenKind> {
    Some(match lower {
        "abstract" => Abstract,
        "and" => LogicalAnd,
        "array" => Array,
        "as" => As,
        "break" => Break,
        "callable" => Callable,
        "case" => Case,
        "catch" => Catch,
        "class" => Class,
        "clone" => Clone,
        "const" => Const,
        "continue" => Continue,
        "declare" => Declare,
        "default" => Default,
        "do" => Do,
        "echo" => Echo,
        "else" => Else,
        "elseif" => ElseIf,
        "empty" => Empty,
        "enddeclare" => EndDeclare,
        "endfor" => EndFor,
        "endforeach" => EndForeach,
        "endif" => EndIf,
        "endswitch" => EndSwitch,
        "endwhile" => EndWhile,
        "eval" => Eval,
        "exit" | "die" => Exit,
        "extends" => Extends,
        "final" => Final,
        "finally" => Finally,
        "fn" => Fn,
        "for" => For,
        "foreach" => Foreach,
        "function" => Function,
        "global" => Global,
        "goto" => Goto,
        "__halt_compiler" => HaltCompiler,
        "if" => If,
        "implements" => Implements,
        "include" => Include,
        "include_once" => IncludeOnce,
        "instanceof" => InstanceOf,
        "insteadof" => InsteadOf,
        "interface" => Interface,
        "isset" => Isset,
        "list" => List,
        "match" => Match,
        "namespace" => Namespace,
        "new" => New,
        "or" => LogicalOr,
        "xor" => LogicalXor,
        "print" => Print,
        "private" => Private,
        "protected" => Protected,
        "public" => Public,
        "readonly" => Readonly,
        "require" => Require,
        "require_once" => RequireOnce,
        "return" => Return,
        "static" => Static,
        "switch" => Switch,
        "throw" => Throw,
        "trait" => Trait,
        "try" => Try,
        "unset" => Unset,
        "use" => Use,
        "var" => Var,
        "while" => While,
        "yield" => Yield,
        "__class__" => ClassC,
        "__trait__" => TraitC,
        "__function__" => FuncC,
        "__method__" => MethodC,
        "__line__" => Line,
        "__file__" => File,
        "__dir__" => Dir,
        "__namespace__" => NsC,
        "__property__" => PropertyC,
        _ => return None,
    })
}

/// Cast type names inside `( … )`.
pub(crate) fn cast(lower: &str) -> Option<PhpTokenKind> {
    Some(match lower {
        "int" | "integer" => IntCast,
        "float" | "double" | "real" => DoubleCast,
        "string" | "binary" => StringCast,
        "array" => ArrayCast,
        "object" => ObjectCast,
        "bool" | "boolean" => BoolCast,
        "unset" => UnsetCast,
        "void" => VoidCast,
        _ => return None,
    })
}

/// The ranges of the string literals in `tokens` (from [`super::tokenize`]
/// of a text `len` long): single-quoted and plain double-quoted strings,
/// interpolated double-quoted and backtick strings and heredocs/nowdocs
/// from their opening to their closing token (an unterminated one runs to
/// the end of the text). Strings nested in an interpolation lie inside
/// their outer string's range and are not listed separately.
///
/// A lexical answer to "is this offset inside a string?" that needs no
/// parse: string-context features (language injections, ORM and framework
/// references) skip their whole-file analysis elsewhere.
pub fn string_literal_ranges(tokens: &[PhpToken], len: TextSize) -> Vec<TextRange> {
    #[derive(PartialEq)]
    enum Open {
        Quote,
        Backtick,
        Heredoc,
    }
    // Open strings, innermost last, with the `{` depth of the interpolation
    // in progress inside each.
    let mut stack: Vec<(TextSize, Open, usize)> = Vec::new();
    let mut out = Vec::new();
    for token in tokens {
        let Some((_, open, braces)) = stack.last_mut() else {
            match token.kind {
                PhpTokenKind::ConstantEncapsedString => out.push(token.range),
                PhpTokenKind::DoubleQuote => stack.push((token.range.start(), Open::Quote, 0)),
                PhpTokenKind::Backtick => stack.push((token.range.start(), Open::Backtick, 0)),
                PhpTokenKind::StartHeredoc => {
                    stack.push((token.range.start(), Open::Heredoc, 0))
                }
                _ => {}
            }
            continue;
        };
        let closes = *braces == 0
            && matches!(
                (token.kind, &*open),
                (PhpTokenKind::DoubleQuote, Open::Quote)
                    | (PhpTokenKind::Backtick, Open::Backtick)
                    | (PhpTokenKind::EndHeredoc, Open::Heredoc)
            );
        if closes {
            let (start, _, _) = stack.pop().unwrap();
            if stack.is_empty() {
                out.push(TextRange::new(start, token.range.end()));
            }
            continue;
        }
        match token.kind {
            PhpTokenKind::CurlyOpen | PhpTokenKind::DollarOpenCurlyBraces => *braces += 1,
            PhpTokenKind::LBrace if *braces > 0 => *braces += 1,
            PhpTokenKind::RBrace if *braces > 0 => *braces -= 1,
            // A string inside an interpolated expression.
            PhpTokenKind::DoubleQuote if *braces > 0 => {
                stack.push((token.range.start(), Open::Quote, 0))
            }
            PhpTokenKind::Backtick if *braces > 0 => {
                stack.push((token.range.start(), Open::Backtick, 0))
            }
            PhpTokenKind::StartHeredoc if *braces > 0 => {
                stack.push((token.range.start(), Open::Heredoc, 0))
            }
            _ => {}
        }
    }
    if let Some((start, _, _)) = stack.first() {
        out.push(TextRange::new(*start, len.max(*start)));
    }
    out
}
