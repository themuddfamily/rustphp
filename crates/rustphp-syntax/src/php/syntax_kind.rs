//! Kinds of the PHP syntax tree: every lexer token kind ([`PhpTokenKind`])
//! plus the node kinds the parser builds ([`PhpNodeKind`]), packed into one
//! `u16` ([`PhpSyntaxKind`]) for the `rowan` tree.
//!
//! The node kinds follow the vocabulary of `nikic/php-parser` (and Zend's
//! grammar) so that the typed AST, golden tests and later semantic passes
//! map onto familiar names: `ClassDecl` ≈ `Stmt_Class`, `MethodCall` ≈
//! `Expr_MethodCall`, … Operators share one node kind per shape
//! (`BinaryExpr`, `PrefixExpr`, `AssignExpr`, …); the operator token tells
//! them apart.

use super::token::PhpTokenKind;

macro_rules! php_node_kinds {
    ($($(#[$meta:meta])* $variant:ident,)*) => {
        /// A node kind of the PHP syntax tree.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum PhpNodeKind {
            $($(#[$meta])* $variant,)*
        }

        impl PhpNodeKind {
            /// Every kind, in declaration order.
            pub const ALL: &'static [PhpNodeKind] = &[$(PhpNodeKind::$variant,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(PhpNodeKind::$variant => stringify!($variant),)*
                }
            }
        }
    };
}

php_node_kinds! {
    /// The whole file.
    SourceFile,
    /// Tokens the parser could not place (with a diagnostic).
    Error,

    // ----- names --------------------------------------------------------------
    /// A reference to a class, function or constant: `Foo`, `A\B`, `\A\B`,
    /// `namespace\A` (one name token), or `static` / `array` / `callable`
    /// where a class or type name is expected.
    Name,
    /// A declared name or a member name (`function foo`, `->bar`, `::BAZ`,
    /// labels, named arguments): a `T_STRING` or a semi-reserved keyword.
    Identifier,
    /// A list of names (`implements A, B`, catch types, trait `use`).
    NameList,

    // ----- statements ---------------------------------------------------------
    /// `expr;`
    ExprStmt,
    /// `echo a, b;` or `<?= a ?>`.
    EchoStmt,
    /// Text outside PHP tags (with the `?>` that precedes it, if any).
    InlineHtml,
    /// `namespace A;` or `namespace A { … }`.
    NamespaceDecl,
    /// `use A\B as C, D;` / `use function …;` / `use A\{B, C};`
    UseDecl,
    /// One `A\B as C` of a `use` statement.
    UseClause,
    /// `A\{B, function c}` of a group `use`.
    GroupUse,
    /// The `{ … }` list of a group `use`.
    UseClauseList,
    /// `as C` of a use clause or trait alias.
    UseAlias,
    /// `const A = 1, B = 2;` at the top level.
    ConstDecl,
    /// `A = 1` in a `const` list (also class constants).
    ConstItem,
    /// `function name(...) { … }`
    FunctionDecl,
    /// `class C extends B implements I { … }`
    ClassDecl,
    InterfaceDecl,
    TraitDecl,
    EnumDecl,
    /// `extends B` (classes) / `extends I, J` (interfaces).
    ExtendsClause,
    /// `implements I, J`.
    ImplementsClause,
    /// `: string` of a backed enum.
    EnumBackingType,
    /// Modifiers of a class or member: `abstract final readonly public …`.
    ModifierList,
    /// `{ … }` body of a class-like declaration.
    MemberList,
    /// A method of a class-like declaration.
    MethodDecl,
    /// `public int $a = 1, $b;` (or a hooked property).
    PropertyDecl,
    /// One `$a = 1` of a property declaration.
    PropertyItem,
    /// `const A = 1;` in a class (`const int A = 1;` from PHP 8.3).
    ClassConstDecl,
    /// `case A = 'a';` of an enum.
    EnumCase,
    /// `use T1, T2 { … }` inside a class.
    TraitUse,
    /// `{ … }` adaptations of a trait use.
    TraitAdaptationList,
    /// `T1::foo insteadof T2;`
    TraitPrecedence,
    /// `foo as protected bar;`
    TraitAlias,
    /// `T::foo` in a trait adaptation.
    TraitMethodRef,
    /// `{ get { … } set($v) { … } }` of a property (PHP 8.4).
    PropertyHookList,
    /// `get => expr;` / `set($v) { … }`
    PropertyHook,
    /// `if (…) …` with its `elseif` / `else` clauses (also the `: … endif;` form).
    IfStmt,
    ElseIfClause,
    ElseClause,
    WhileStmt,
    DoWhileStmt,
    ForStmt,
    /// `init; cond; step` parts of a `for` are `ForExprList`s.
    ForExprList,
    ForeachStmt,
    SwitchStmt,
    /// The `{ case …: … }` (or `: … endswitch`) body of a switch.
    CaseList,
    /// `case expr:` / `default:` with its statements.
    CaseClause,
    BreakStmt,
    ContinueStmt,
    ReturnStmt,
    GlobalStmt,
    /// `static $a = 1, $b;` inside a function.
    StaticVarStmt,
    StaticVar,
    UnsetStmt,
    /// `declare(strict_types=1);` (with an optional body).
    DeclareStmt,
    DeclareItem,
    TryStmt,
    CatchClause,
    FinallyClause,
    GotoStmt,
    /// `label:`
    LabelStmt,
    /// `__halt_compiler();` and the data after it.
    HaltCompilerStmt,
    /// A lone `;` (or `?>` acting as one).
    EmptyStmt,
    /// `{ … }`: a nested statement block or a function/loop body.
    Block,
    /// `: … endif;` / `: … endwhile;` statements of the alternative syntax.
    AltBlock,

    // ----- attributes, parameters, types ----------------------------------------
    /// `#[A, B(1)]`
    AttributeGroup,
    /// `A(1)` inside an attribute group.
    Attribute,
    /// `(T $a, …)` of a function, method, closure or hook.
    ParamList,
    /// `public readonly int &...$a = 1`
    Param,
    /// `use ($a, &$b)` of a closure.
    ClosureUseList,
    ClosureUse,
    /// `: T` of a function.
    ReturnType,
    /// A single type: a name, `static`, `array`, `callable`, `int`, …
    NamedType,
    /// `?T`
    NullableType,
    /// `A|B|(C&D)`
    UnionType,
    /// `A&B` (and `(A&B)` inside a DNF union).
    IntersectionType,

    // ----- expressions --------------------------------------------------------
    /// `$a`
    Variable,
    /// `$$a`, `${expr}`
    VariableVariable,
    /// `(expr)`
    ParenExpr,
    /// An integer, float, single-quoted or plain double-quoted string, or a
    /// magic constant (`__LINE__`, …).
    Literal,
    /// `"a $b {$c->d}"` with interpolated parts.
    InterpolatedString,
    /// `<<<EOT … EOT` (heredoc/nowdoc, with or without interpolation).
    Heredoc,
    /// `` `ls $dir` ``
    ShellExec,
    /// An interpolated `$var`, `{$expr}` or `${…}` part of a string.
    StringInterpolation,
    /// `FOO`, `\A\B`, `true`: a constant name used as a value.
    ConstFetch,
    /// `[1, 'a' => 2]` / `array(…)`.
    ArrayExpr,
    /// One element of an array or list: `k => &$v`, `...$a`.
    ArrayItem,
    /// `list($a, $b)` (also `[$a, $b] = …` targets keep `ArrayExpr`).
    ListExpr,
    /// `$a[0]`, `$a{0}` (legacy), `$a[]`.
    ArrayDimFetch,
    /// `$a->b`
    PropertyFetch,
    /// `$a?->b`
    NullsafePropertyFetch,
    /// `A::$b`
    StaticPropertyFetch,
    /// `A::B`, `A::class`, `$a::{expr}`.
    ClassConstFetch,
    /// `f(…)`, `$f(…)`, `(expr)(…)`.
    FuncCall,
    /// `$a->b(…)`
    MethodCall,
    /// `$a?->b(…)`
    NullsafeMethodCall,
    /// `A::b(…)`
    StaticCall,
    /// `(…)` arguments of a call, `new`, attribute or `exit`.
    ArgList,
    /// One argument (`name: value`, `...$spread`).
    Arg,
    /// `f(...)` first-class callable syntax (also `...` in a partial
    /// application, PHP 8.6).
    VariadicPlaceholder,
    /// `?` / `name: ?` argument placeholder of a partial application (PHP 8.6).
    ArgPlaceholder,
    /// `new A(…)`, `new (expr)`, `new class(…) { … }`.
    NewExpr,
    /// `class (…) extends B { … }` after `new`.
    AnonymousClass,
    /// `clone $a` / `clone($a, ['x' => 1])` (PHP 8.5).
    CloneExpr,
    /// `$a instanceof B`
    InstanceofExpr,
    /// `a ? b : c`, `a ?: c`
    TernaryExpr,
    /// `a + b`, `a ?? b`, `a and b`, `a |> f(...)`, …
    BinaryExpr,
    /// `!a`, `-a`, `+a`, `~a`, `@a`, `++a`, `--a`, `&$a` (in arrays).
    PrefixExpr,
    /// `a++`, `a--`.
    PostfixExpr,
    /// `(int) a`, …
    CastExpr,
    /// `a = b`, `a += b`, `a =& b`, `[$a, $b] = c`.
    AssignExpr,
    /// `function () use (…) { … }`
    Closure,
    /// `fn ($x) => $x`
    ArrowFunction,
    /// `match (x) { … }`
    MatchExpr,
    /// The `{ … }` arm list of a match.
    MatchArmList,
    /// `a, b => c` / `default => c`
    MatchArm,
    ThrowExpr,
    /// `yield`, `yield v`, `yield k => v`.
    YieldExpr,
    YieldFromExpr,
    PrintExpr,
    /// `isset(…)`
    IssetExpr,
    /// `empty(…)`
    EmptyExpr,
    /// `include`/`require` (`_once`) expressions.
    IncludeExpr,
    /// `eval(…)`
    EvalExpr,
    /// `exit`/`die` with optional arguments.
    ExitExpr,
}

/// A kind of the PHP syntax tree: a token kind or a node kind.
#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PhpSyntaxKind(u16);

/// Raw values of node kinds start here (token kinds use their discriminant).
const NODE_BASE: u16 = 1024;

impl PhpSyntaxKind {
    pub fn token(self) -> Option<PhpTokenKind> {
        PhpTokenKind::ALL.get(usize::from(self.0)).copied()
    }

    pub fn node(self) -> Option<PhpNodeKind> {
        self.0
            .checked_sub(NODE_BASE)
            .and_then(|i| PhpNodeKind::ALL.get(usize::from(i)).copied())
    }

    pub fn is_token(self) -> bool {
        self.0 < NODE_BASE
    }

    pub fn is(self, kind: impl Into<PhpSyntaxKind>) -> bool {
        self == kind.into()
    }

    /// Trivia: whitespace, comments, PHPDoc and the `<?php` open tag.
    pub fn is_trivia(self) -> bool {
        self.token().is_some_and(is_trivia)
    }

    pub fn raw(self) -> u16 {
        self.0
    }

    pub fn from_raw(raw: u16) -> PhpSyntaxKind {
        PhpSyntaxKind(raw)
    }
}

/// Tokens the parser skips (they still belong to the tree).
pub fn is_trivia(kind: PhpTokenKind) -> bool {
    kind.is_trivia() || kind == PhpTokenKind::OpenTag
}

impl std::fmt::Debug for PhpSyntaxKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.token(), self.node()) {
            (Some(t), _) => write!(f, "{t:?}"),
            (_, Some(n)) => write!(f, "{n:?}"),
            _ => write!(f, "PhpSyntaxKind({})", self.0),
        }
    }
}

impl From<PhpTokenKind> for PhpSyntaxKind {
    fn from(kind: PhpTokenKind) -> Self {
        PhpSyntaxKind(kind as u16)
    }
}

impl From<PhpNodeKind> for PhpSyntaxKind {
    fn from(kind: PhpNodeKind) -> Self {
        PhpSyntaxKind(NODE_BASE + kind as u16)
    }
}

impl PartialEq<PhpNodeKind> for PhpSyntaxKind {
    fn eq(&self, other: &PhpNodeKind) -> bool {
        *self == PhpSyntaxKind::from(*other)
    }
}

impl PartialEq<PhpTokenKind> for PhpSyntaxKind {
    fn eq(&self, other: &PhpTokenKind) -> bool {
        *self == PhpSyntaxKind::from(*other)
    }
}

impl From<PhpSyntaxKind> for rowan::SyntaxKind {
    fn from(kind: PhpSyntaxKind) -> Self {
        rowan::SyntaxKind(kind.0)
    }
}

/// The `rowan` language of PHP trees.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhpLanguage {}

impl rowan::Language for PhpLanguage {
    type Kind = PhpSyntaxKind;
    fn kind_from_raw(raw: rowan::SyntaxKind) -> Self::Kind {
        PhpSyntaxKind(raw.0)
    }
    fn kind_to_raw(kind: Self::Kind) -> rowan::SyntaxKind {
        kind.into()
    }
}

pub type PhpSyntaxNode = rowan::SyntaxNode<PhpLanguage>;
pub type PhpSyntaxToken = rowan::SyntaxToken<PhpLanguage>;
pub type PhpSyntaxElement = rowan::SyntaxElement<PhpLanguage>;

/// Extension helpers on PHP syntax nodes.
pub trait PhpNodeExt {
    /// The node kind (every PHP node has one).
    fn node_kind(&self) -> PhpNodeKind;
}

impl PhpNodeExt for PhpSyntaxNode {
    fn node_kind(&self) -> PhpNodeKind {
        self.kind().node().unwrap_or(PhpNodeKind::Error)
    }
}

/// Extension helpers on PHP syntax tokens.
pub trait PhpTokenExt {
    fn token_kind(&self) -> PhpTokenKind;
}

impl PhpTokenExt for PhpSyntaxToken {
    fn token_kind(&self) -> PhpTokenKind {
        self.kind().token().unwrap_or(PhpTokenKind::BadCharacter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip_through_raw() {
        for &t in PhpTokenKind::ALL {
            let k = PhpSyntaxKind::from(t);
            assert_eq!(k.token(), Some(t));
            assert_eq!(k.node(), None);
            assert!(k.is_token());
        }
        assert!(PhpTokenKind::ALL.len() < usize::from(NODE_BASE));
        for &n in PhpNodeKind::ALL {
            let k = PhpSyntaxKind::from(n);
            assert_eq!(k.node(), Some(n));
            assert_eq!(k.token(), None);
            assert_eq!(PhpSyntaxKind::from_raw(k.raw()), k);
        }
    }
}
