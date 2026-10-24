//! Typed AST over the lossless PHP syntax tree (roadmap §2.1).
//!
//! Every wrapper is a newtype around a [`PhpSyntaxNode`] and its accessors
//! walk the children lazily, so the AST always agrees with the CST and the
//! tree stays the single source of truth (as in the Python layer,
//! `crate::ast`). Accessors return `Option`s: a tree with syntax errors
//! simply lacks the missing parts.

use rowan::NodeOrToken;
use rustphp_core::TextRange;

use super::syntax_kind::{PhpNodeKind as N, PhpSyntaxKind, PhpSyntaxNode, PhpSyntaxToken};
use super::token::PhpTokenKind as T;

/// Implemented by every typed PHP node.
pub trait PhpAstNode: Sized {
    fn can_cast(kind: PhpSyntaxKind) -> bool;
    fn cast(node: PhpSyntaxNode) -> Option<Self>;
    fn syntax(&self) -> &PhpSyntaxNode;

    fn text_range(&self) -> TextRange {
        self.syntax().text_range()
    }
    fn text(&self) -> String {
        self.syntax().text().to_string()
    }
}

macro_rules! ast_node {
    ($($(#[$meta:meta])* $name:ident),* $(,)?) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name(PhpSyntaxNode);
        impl PhpAstNode for $name {
            fn can_cast(kind: PhpSyntaxKind) -> bool {
                kind == N::$name
            }
            fn cast(node: PhpSyntaxNode) -> Option<Self> {
                (node.kind() == N::$name).then(|| Self(node))
            }
            fn syntax(&self) -> &PhpSyntaxNode {
                &self.0
            }
        }
    )*};
}

macro_rules! ast_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant($variant)),* }
        impl PhpAstNode for $name {
            fn can_cast(kind: PhpSyntaxKind) -> bool {
                $( kind == N::$variant )||*
            }
            fn cast(node: PhpSyntaxNode) -> Option<Self> {
                let kind = node.kind().node()?;
                Some(match kind {
                    $( N::$variant => $name::$variant($variant(node)), )*
                    _ => return None,
                })
            }
            fn syntax(&self) -> &PhpSyntaxNode {
                match self { $( $name::$variant(n) => n.syntax() ),* }
            }
        }
    };
}

// ----- generic helpers --------------------------------------------------------

/// The first child node of type `T`.
pub fn child<A: PhpAstNode>(parent: &PhpSyntaxNode) -> Option<A> {
    parent.children().find_map(A::cast)
}

/// All child nodes of type `T`.
pub fn children<A: PhpAstNode>(parent: &PhpSyntaxNode) -> impl Iterator<Item = A> {
    parent.children().filter_map(A::cast)
}

/// The first direct child token of `kind`.
pub fn token(parent: &PhpSyntaxNode, kind: crate::php::PhpTokenKind) -> Option<PhpSyntaxToken> {
    parent
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| t.kind() == kind)
}

/// Direct child tokens that are not trivia.
pub fn significant_tokens(parent: &PhpSyntaxNode) -> impl Iterator<Item = PhpSyntaxToken> {
    parent
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
}

fn first_node_of(parent: &PhpSyntaxNode, kind: N) -> Option<PhpSyntaxNode> {
    parent.children().find(|c| c.kind() == kind)
}

// ----- nodes ------------------------------------------------------------------

ast_node!(
    SourceFile,
    Name,
    Identifier,
    NameList,
    ExprStmt,
    EchoStmt,
    InlineHtml,
    NamespaceDecl,
    UseDecl,
    UseClause,
    GroupUse,
    UseAlias,
    ConstDecl,
    ConstItem,
    FunctionDecl,
    ClassDecl,
    InterfaceDecl,
    TraitDecl,
    EnumDecl,
    ExtendsClause,
    ImplementsClause,
    EnumBackingType,
    ModifierList,
    MemberList,
    MethodDecl,
    PropertyDecl,
    PropertyItem,
    ClassConstDecl,
    EnumCase,
    TraitUse,
    TraitAdaptationList,
    TraitPrecedence,
    TraitAlias,
    TraitMethodRef,
    PropertyHookList,
    PropertyHook,
    IfStmt,
    ElseIfClause,
    ElseClause,
    WhileStmt,
    DoWhileStmt,
    ForStmt,
    ForExprList,
    ForeachStmt,
    SwitchStmt,
    CaseList,
    CaseClause,
    BreakStmt,
    ContinueStmt,
    ReturnStmt,
    GlobalStmt,
    StaticVarStmt,
    StaticVar,
    UnsetStmt,
    DeclareStmt,
    DeclareItem,
    TryStmt,
    CatchClause,
    FinallyClause,
    GotoStmt,
    LabelStmt,
    HaltCompilerStmt,
    EmptyStmt,
    Block,
    AltBlock,
    AttributeGroup,
    Attribute,
    ParamList,
    Param,
    ClosureUseList,
    ClosureUse,
    ReturnType,
    NamedType,
    NullableType,
    UnionType,
    IntersectionType,
    Variable,
    VariableVariable,
    ParenExpr,
    Literal,
    InterpolatedString,
    Heredoc,
    ShellExec,
    StringInterpolation,
    ConstFetch,
    ArrayExpr,
    ArrayItem,
    ListExpr,
    ArrayDimFetch,
    PropertyFetch,
    NullsafePropertyFetch,
    StaticPropertyFetch,
    ClassConstFetch,
    FuncCall,
    MethodCall,
    NullsafeMethodCall,
    StaticCall,
    ArgList,
    Arg,
    VariadicPlaceholder,
    ArgPlaceholder,
    NewExpr,
    AnonymousClass,
    CloneExpr,
    InstanceofExpr,
    TernaryExpr,
    BinaryExpr,
    PrefixExpr,
    PostfixExpr,
    CastExpr,
    AssignExpr,
    Closure,
    ArrowFunction,
    MatchExpr,
    MatchArmList,
    MatchArm,
    ThrowExpr,
    YieldExpr,
    YieldFromExpr,
    PrintExpr,
    IssetExpr,
    EmptyExpr,
    IncludeExpr,
    EvalExpr,
    ExitExpr,
);

ast_enum!(
    /// A statement (top-level or inside a block).
    Stmt {
        ExprStmt, EchoStmt, InlineHtml, NamespaceDecl, UseDecl, ConstDecl, FunctionDecl,
        ClassDecl, InterfaceDecl, TraitDecl, EnumDecl, IfStmt, WhileStmt, DoWhileStmt, ForStmt,
        ForeachStmt, SwitchStmt, BreakStmt, ContinueStmt, ReturnStmt, GlobalStmt,
        StaticVarStmt, UnsetStmt, DeclareStmt, TryStmt, GotoStmt, LabelStmt, HaltCompilerStmt,
        EmptyStmt, Block,
    }
);

ast_enum!(
    /// An expression.
    Expr {
        Variable, VariableVariable, ParenExpr, Literal, InterpolatedString, Heredoc, ShellExec,
        ConstFetch, ArrayExpr, ListExpr, ArrayDimFetch, PropertyFetch, NullsafePropertyFetch,
        StaticPropertyFetch, ClassConstFetch, FuncCall, MethodCall, NullsafeMethodCall,
        StaticCall, NewExpr, CloneExpr, InstanceofExpr, TernaryExpr, BinaryExpr, PrefixExpr,
        PostfixExpr, CastExpr, AssignExpr, Closure, ArrowFunction, MatchExpr, ThrowExpr,
        YieldExpr, YieldFromExpr, PrintExpr, IssetExpr, EmptyExpr, IncludeExpr, EvalExpr,
        ExitExpr,
    }
);

ast_enum!(
    /// A class, interface, trait or enum declaration.
    ClassLike { ClassDecl, InterfaceDecl, TraitDecl, EnumDecl }
);

ast_enum!(
    /// A member of a class-like body.
    Member { MethodDecl, PropertyDecl, ClassConstDecl, EnumCase, TraitUse }
);

ast_enum!(
    /// A type declaration.
    Type { NamedType, NullableType, UnionType, IntersectionType }
);

ast_enum!(
    /// A function-like node: declarations, methods, closures, hooks.
    FunctionLike { FunctionDecl, MethodDecl, Closure, ArrowFunction, PropertyHook }
);

// ----- names --------------------------------------------------------------------

/// How a name is written.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NameKind {
    /// `Foo`
    Unqualified,
    /// `A\Foo`
    Qualified,
    /// `\A\Foo`
    FullyQualified,
    /// `namespace\Foo`
    Relative,
    /// `static`, `array`, `callable` (as class or type names).
    Special,
}

impl Name {
    pub fn token(&self) -> Option<PhpSyntaxToken> {
        significant_tokens(&self.0).next()
    }

    /// The name as written (`\A\B`).
    pub fn text_name(&self) -> String {
        self.token()
            .map(|t| t.text().to_string())
            .unwrap_or_default()
    }

    pub fn kind(&self) -> NameKind {
        match self.token().and_then(|t| t.kind().token()) {
            Some(T::NameQualified) => NameKind::Qualified,
            Some(T::NameFullyQualified) => NameKind::FullyQualified,
            Some(T::NameRelative) => NameKind::Relative,
            Some(T::String) => NameKind::Unqualified,
            _ => NameKind::Special,
        }
    }
}

impl Identifier {
    pub fn token(&self) -> Option<PhpSyntaxToken> {
        significant_tokens(&self.0).next()
    }

    pub fn name(&self) -> String {
        self.token()
            .map(|t| t.text().to_string())
            .unwrap_or_default()
    }
}

impl NameList {
    pub fn names(&self) -> impl Iterator<Item = Name> {
        children(&self.0)
    }
}

impl Variable {
    /// The variable name without `$`.
    pub fn name(&self) -> String {
        significant_tokens(&self.0)
            .next()
            .map(|t| t.text().trim_start_matches('$').to_string())
            .unwrap_or_default()
    }
}

// ----- files, namespaces, imports ---------------------------------------------------

impl SourceFile {
    pub fn statements(&self) -> impl Iterator<Item = Stmt> {
        children(&self.0)
    }
}

impl NamespaceDecl {
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
    /// The `{ … }` body of a braced namespace.
    pub fn body(&self) -> Option<Block> {
        child(&self.0)
    }
    /// Whether this is `namespace A;` (its statements follow it as siblings).
    pub fn is_unbraced(&self) -> bool {
        self.body().is_none()
    }
    /// The statements of the namespace: its block, or the siblings up to the
    /// next namespace declaration for the unbraced form.
    pub fn statements(&self) -> Vec<Stmt> {
        if let Some(body) = self.body() {
            return body.statements().collect();
        }
        let mut out = Vec::new();
        let mut next = self.0.next_sibling();
        while let Some(node) = next {
            if node.kind() == N::NamespaceDecl {
                break;
            }
            out.extend(Stmt::cast(node.clone()));
            next = node.next_sibling();
        }
        out
    }
}

/// What a `use` imports.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UseKind {
    Class,
    Function,
    Const,
}

fn use_kind_of(node: &PhpSyntaxNode) -> UseKind {
    match significant_tokens(node).find(|t| t.kind() == T::Function || t.kind() == T::Const) {
        Some(t) if t.kind() == T::Function => UseKind::Function,
        Some(_) => UseKind::Const,
        None => UseKind::Class,
    }
}

impl UseDecl {
    pub fn kind(&self) -> UseKind {
        use_kind_of(&self.0)
    }
    pub fn clauses(&self) -> impl Iterator<Item = UseClause> {
        children(&self.0)
    }
    pub fn groups(&self) -> impl Iterator<Item = GroupUse> {
        children(&self.0)
    }
}

impl UseClause {
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
    pub fn alias(&self) -> Option<Identifier> {
        child::<UseAlias>(&self.0).and_then(|a| child(&a.0))
    }
    /// `function`/`const` inside a group use (otherwise the statement's kind).
    pub fn own_kind(&self) -> Option<UseKind> {
        significant_tokens(&self.0)
            .any(|t| t.kind() == T::Function || t.kind() == T::Const)
            .then(|| use_kind_of(&self.0))
    }
}

impl GroupUse {
    pub fn prefix(&self) -> Option<Name> {
        child(&self.0)
    }
    pub fn clauses(&self) -> impl Iterator<Item = UseClause> {
        first_node_of(&self.0, N::UseClauseList)
            .into_iter()
            .flat_map(|l| children::<UseClause>(&l).collect::<Vec<_>>())
    }
}

impl ConstDecl {
    pub fn items(&self) -> impl Iterator<Item = ConstItem> {
        children(&self.0)
    }
}

impl ConstItem {
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn value(&self) -> Option<Expr> {
        child(&self.0)
    }
}

// ----- functions ---------------------------------------------------------------------

impl FunctionLike {
    pub fn params(&self) -> impl Iterator<Item = Param> {
        child::<ParamList>(self.syntax())
            .into_iter()
            .flat_map(|l| l.params().collect::<Vec<_>>())
    }
    pub fn return_type(&self) -> Option<Type> {
        child::<ReturnType>(self.syntax()).and_then(|r| r.ty())
    }
    pub fn body(&self) -> Option<Block> {
        child(self.syntax())
    }
    /// `function &f()`: returns by reference.
    pub fn by_ref(&self) -> bool {
        significant_tokens(self.syntax()).any(|t| {
            matches!(
                t.kind().token(),
                Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
            )
        })
    }
    /// The declared name (functions, methods, hooks).
    pub fn name(&self) -> Option<Identifier> {
        child(self.syntax())
    }
}

impl FunctionDecl {
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn attributes(&self) -> impl Iterator<Item = AttributeGroup> {
        children(&self.0)
    }
    pub fn params(&self) -> impl Iterator<Item = Param> {
        FunctionLike::FunctionDecl(self.clone())
            .params()
            .collect::<Vec<_>>()
            .into_iter()
    }
    pub fn return_type(&self) -> Option<Type> {
        child::<ReturnType>(&self.0).and_then(|r| r.ty())
    }
    pub fn body(&self) -> Option<Block> {
        child(&self.0)
    }
}

impl ParamList {
    pub fn params(&self) -> impl Iterator<Item = Param> {
        children(&self.0)
    }
}

impl Param {
    pub fn attributes(&self) -> impl Iterator<Item = AttributeGroup> {
        children(&self.0)
    }
    pub fn modifiers(&self) -> Option<ModifierList> {
        child(&self.0)
    }
    pub fn ty(&self) -> Option<Type> {
        child(&self.0)
    }
    /// The variable token (`$x`).
    pub fn variable(&self) -> Option<PhpSyntaxToken> {
        token(&self.0, T::Variable)
    }
    /// The name without `$`.
    pub fn name(&self) -> Option<String> {
        self.variable()
            .map(|t| t.text().trim_start_matches('$').to_string())
    }
    pub fn default(&self) -> Option<Expr> {
        child(&self.0)
    }
    pub fn is_variadic(&self) -> bool {
        token(&self.0, T::Ellipsis).is_some()
    }
    pub fn by_ref(&self) -> bool {
        token(&self.0, T::AmpersandFollowedByVarOrVararg).is_some()
            || token(&self.0, T::AmpersandNotFollowedByVarOrVararg).is_some()
    }
    /// A constructor-promoted property (has visibility/readonly modifiers).
    pub fn is_promoted(&self) -> bool {
        self.modifiers().is_some()
    }
    pub fn hooks(&self) -> impl Iterator<Item = PropertyHook> {
        child::<PropertyHookList>(&self.0)
            .into_iter()
            .flat_map(|l| children::<PropertyHook>(&l.0).collect::<Vec<_>>())
    }
}

impl ReturnType {
    pub fn ty(&self) -> Option<Type> {
        child(&self.0)
    }
}

impl NamedType {
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
}

impl NullableType {
    pub fn inner(&self) -> Option<Type> {
        child(&self.0)
    }
}

impl UnionType {
    pub fn types(&self) -> impl Iterator<Item = Type> {
        children(&self.0)
    }
}

impl IntersectionType {
    pub fn types(&self) -> impl Iterator<Item = Type> {
        children(&self.0)
    }
}

// ----- classes -------------------------------------------------------------------------

/// A declaration modifier.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    Public,
    Protected,
    Private,
    PublicSet,
    ProtectedSet,
    PrivateSet,
    Static,
    Abstract,
    Final,
    Readonly,
    Var,
}

impl ModifierList {
    pub fn modifiers(&self) -> impl Iterator<Item = Modifier> {
        significant_tokens(&self.0).filter_map(|t| {
            Some(match t.kind().token()? {
                T::Public => Modifier::Public,
                T::Protected => Modifier::Protected,
                T::Private => Modifier::Private,
                T::PublicSet => Modifier::PublicSet,
                T::ProtectedSet => Modifier::ProtectedSet,
                T::PrivateSet => Modifier::PrivateSet,
                T::Static => Modifier::Static,
                T::Abstract => Modifier::Abstract,
                T::Final => Modifier::Final,
                T::Readonly => Modifier::Readonly,
                T::Var => Modifier::Var,
                _ => return None,
            })
        })
    }

    pub fn has(&self, modifier: Modifier) -> bool {
        self.modifiers().any(|m| m == modifier)
    }
}

impl ClassLike {
    pub fn name(&self) -> Option<Identifier> {
        child(self.syntax())
    }
    pub fn modifiers(&self) -> Option<ModifierList> {
        child(self.syntax())
    }
    pub fn attributes(&self) -> impl Iterator<Item = AttributeGroup> {
        children(self.syntax())
    }
    /// `extends` names (one for classes, any number for interfaces).
    pub fn extends(&self) -> Vec<Name> {
        child::<ExtendsClause>(self.syntax())
            .and_then(|e| child::<NameList>(&e.0))
            .map(|l| l.names().collect())
            .unwrap_or_default()
    }
    pub fn implements(&self) -> Vec<Name> {
        child::<ImplementsClause>(self.syntax())
            .and_then(|e| child::<NameList>(&e.0))
            .map(|l| l.names().collect())
            .unwrap_or_default()
    }
    pub fn members(&self) -> impl Iterator<Item = Member> {
        child::<MemberList>(self.syntax())
            .into_iter()
            .flat_map(|l| l.members().collect::<Vec<_>>())
    }
}

impl MemberList {
    pub fn members(&self) -> impl Iterator<Item = Member> {
        children(&self.0)
    }
}

impl AnonymousClass {
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
    pub fn members(&self) -> impl Iterator<Item = Member> {
        child::<MemberList>(&self.0)
            .into_iter()
            .flat_map(|l| l.members().collect::<Vec<_>>())
    }
}

impl MethodDecl {
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn modifiers(&self) -> Option<ModifierList> {
        child(&self.0)
    }
    pub fn params(&self) -> impl Iterator<Item = Param> {
        FunctionLike::MethodDecl(self.clone())
            .params()
            .collect::<Vec<_>>()
            .into_iter()
    }
    pub fn return_type(&self) -> Option<Type> {
        child::<ReturnType>(&self.0).and_then(|r| r.ty())
    }
    /// `None` for abstract/interface methods (`;` body).
    pub fn body(&self) -> Option<Block> {
        child(&self.0)
    }
}

impl PropertyDecl {
    pub fn modifiers(&self) -> Option<ModifierList> {
        child(&self.0)
    }
    pub fn ty(&self) -> Option<Type> {
        child(&self.0)
    }
    pub fn items(&self) -> impl Iterator<Item = PropertyItem> {
        children(&self.0)
    }
    pub fn hooks(&self) -> impl Iterator<Item = PropertyHook> {
        child::<PropertyHookList>(&self.0)
            .into_iter()
            .flat_map(|l| children::<PropertyHook>(&l.0).collect::<Vec<_>>())
    }
}

impl PropertyItem {
    pub fn variable(&self) -> Option<PhpSyntaxToken> {
        token(&self.0, T::Variable)
    }
    pub fn name(&self) -> Option<String> {
        self.variable()
            .map(|t| t.text().trim_start_matches('$').to_string())
    }
    pub fn default(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl ClassConstDecl {
    pub fn modifiers(&self) -> Option<ModifierList> {
        child(&self.0)
    }
    pub fn ty(&self) -> Option<Type> {
        child(&self.0)
    }
    pub fn items(&self) -> impl Iterator<Item = ConstItem> {
        children(&self.0)
    }
}

impl EnumCase {
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn value(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl TraitUse {
    pub fn traits(&self) -> Vec<Name> {
        child::<NameList>(&self.0)
            .map(|l| l.names().collect())
            .unwrap_or_default()
    }
}

impl AttributeGroup {
    pub fn attributes(&self) -> impl Iterator<Item = Attribute> {
        children(&self.0)
    }
}

impl Attribute {
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
}

// ----- statements ------------------------------------------------------------------------

impl Block {
    pub fn statements(&self) -> impl Iterator<Item = Stmt> {
        children(&self.0)
    }
}

impl AltBlock {
    pub fn statements(&self) -> impl Iterator<Item = Stmt> {
        children(&self.0)
    }
}

impl IfStmt {
    pub fn condition(&self) -> Option<Expr> {
        child(&self.0)
    }
    /// Whether the `: … endif;` form is used.
    pub fn is_alternative(&self) -> bool {
        token(&self.0, T::EndIf).is_some()
    }
    pub fn else_ifs(&self) -> impl Iterator<Item = ElseIfClause> {
        children(&self.0)
    }
    pub fn else_clause(&self) -> Option<ElseClause> {
        child(&self.0)
    }
}

impl ExprStmt {
    pub fn expr(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl ReturnStmt {
    pub fn expr(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl EchoStmt {
    pub fn exprs(&self) -> impl Iterator<Item = Expr> {
        children(&self.0)
    }
}

impl ForeachStmt {
    /// The iterated expression, then the key (if any) and the value targets.
    pub fn exprs(&self) -> impl Iterator<Item = Expr> {
        children(&self.0)
    }
}

impl TryStmt {
    pub fn body(&self) -> Option<Block> {
        child(&self.0)
    }
    pub fn catches(&self) -> impl Iterator<Item = CatchClause> {
        children(&self.0)
    }
    pub fn finally(&self) -> Option<FinallyClause> {
        child(&self.0)
    }
}

impl CatchClause {
    pub fn types(&self) -> Vec<Name> {
        child::<NameList>(&self.0)
            .map(|l| l.names().collect())
            .unwrap_or_default()
    }
    pub fn variable(&self) -> Option<PhpSyntaxToken> {
        token(&self.0, T::Variable)
    }
}

// ----- expressions -----------------------------------------------------------------------

/// The operator token of a binary, prefix, postfix, cast or assignment node.
fn operator(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    significant_tokens(node).next()
}

impl BinaryExpr {
    pub fn lhs(&self) -> Option<Expr> {
        children(&self.0).next()
    }
    pub fn rhs(&self) -> Option<Expr> {
        children(&self.0).nth(1)
    }
    pub fn op(&self) -> Option<PhpSyntaxToken> {
        operator(&self.0)
    }
}

impl AssignExpr {
    pub fn target(&self) -> Option<Expr> {
        children(&self.0).next()
    }
    pub fn value(&self) -> Option<Expr> {
        children(&self.0).nth(1)
    }
    pub fn op(&self) -> Option<PhpSyntaxToken> {
        operator(&self.0)
    }
    /// `$a = &$b`.
    pub fn by_ref(&self) -> bool {
        significant_tokens(&self.0).nth(1).is_some_and(|t| {
            matches!(
                t.kind().token(),
                Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
            )
        })
    }
}

impl PrefixExpr {
    pub fn op(&self) -> Option<PhpSyntaxToken> {
        operator(&self.0)
    }
    pub fn operand(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl PostfixExpr {
    pub fn op(&self) -> Option<PhpSyntaxToken> {
        operator(&self.0)
    }
    pub fn operand(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl CastExpr {
    pub fn op(&self) -> Option<PhpSyntaxToken> {
        operator(&self.0)
    }
    pub fn operand(&self) -> Option<Expr> {
        child(&self.0)
    }
}

impl TernaryExpr {
    /// Condition, then (when present) the middle, then the else branch.
    pub fn parts(&self) -> Vec<Expr> {
        children(&self.0).collect()
    }
    /// `a ?: b`
    pub fn is_short(&self) -> bool {
        self.parts().len() == 2
    }
}

impl FuncCall {
    pub fn callee(&self) -> Option<PhpSyntaxNode> {
        self.0.first_child()
    }
    /// The called function name for `f(…)`.
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
}

impl MethodCall {
    pub fn object(&self) -> Option<Expr> {
        child(&self.0)
    }
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
}

impl StaticCall {
    pub fn class(&self) -> Option<PhpSyntaxNode> {
        self.0.first_child()
    }
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
}

impl PropertyFetch {
    pub fn object(&self) -> Option<Expr> {
        child(&self.0)
    }
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
}

impl ClassConstFetch {
    pub fn class(&self) -> Option<PhpSyntaxNode> {
        self.0.first_child()
    }
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
}

impl ConstFetch {
    pub fn name(&self) -> Option<Name> {
        child(&self.0)
    }
}

impl NewExpr {
    pub fn class(&self) -> Option<PhpSyntaxNode> {
        self.0.first_child()
    }
    pub fn anonymous_class(&self) -> Option<AnonymousClass> {
        child(&self.0)
    }
    pub fn args(&self) -> Option<ArgList> {
        child(&self.0)
    }
}

impl ArgList {
    pub fn args(&self) -> impl Iterator<Item = Arg> {
        children(&self.0)
    }
    /// `f(...)`
    pub fn is_first_class_callable(&self) -> bool {
        child::<VariadicPlaceholder>(&self.0).is_some()
            && self.args().next().is_none()
            && child::<ArgPlaceholder>(&self.0).is_none()
    }

    /// A partial application (PHP 8.6): `f(1, ?, ...)`.
    pub fn is_partial_application(&self) -> bool {
        child::<ArgPlaceholder>(&self.0).is_some()
            || (child::<VariadicPlaceholder>(&self.0).is_some() && self.args().next().is_some())
    }
}

impl Arg {
    /// `name:` of a named argument.
    pub fn name(&self) -> Option<Identifier> {
        child(&self.0)
    }
    pub fn value(&self) -> Option<Expr> {
        child(&self.0)
    }
    pub fn is_spread(&self) -> bool {
        token(&self.0, T::Ellipsis).is_some()
    }
}

impl ArrayExpr {
    pub fn items(&self) -> impl Iterator<Item = ArrayItem> {
        children(&self.0)
    }
}

impl ArrayItem {
    /// `k` of `k => v`.
    pub fn key(&self) -> Option<Expr> {
        token(&self.0, T::DoubleArrow).and_then(|_| children(&self.0).next())
    }
    pub fn value(&self) -> Option<Expr> {
        let mut exprs = children::<Expr>(&self.0);
        if token(&self.0, T::DoubleArrow).is_some() {
            exprs.nth(1)
        } else {
            exprs.next()
        }
    }
    pub fn by_ref(&self) -> bool {
        token(&self.0, T::AmpersandFollowedByVarOrVararg).is_some()
            || token(&self.0, T::AmpersandNotFollowedByVarOrVararg).is_some()
    }
    pub fn is_spread(&self) -> bool {
        token(&self.0, T::Ellipsis).is_some()
    }
}

/// The kind of a [`Literal`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LiteralKind {
    Int,
    Float,
    /// A quoted string without interpolation.
    String,
    /// `__LINE__`, `__CLASS__`, …
    MagicConstant,
}

impl Literal {
    pub fn token(&self) -> Option<PhpSyntaxToken> {
        significant_tokens(&self.0).next()
    }

    pub fn kind(&self) -> Option<LiteralKind> {
        Some(match self.token()?.kind().token()? {
            T::LNumber => LiteralKind::Int,
            T::DNumber => LiteralKind::Float,
            T::ConstantEncapsedString | T::NumString | T::String | T::Minus => LiteralKind::String,
            k if k.is_magic_constant() => LiteralKind::MagicConstant,
            _ => return None,
        })
    }
}

impl MatchExpr {
    pub fn subject(&self) -> Option<Expr> {
        child(&self.0)
    }
    pub fn arms(&self) -> impl Iterator<Item = MatchArm> {
        child::<MatchArmList>(&self.0)
            .into_iter()
            .flat_map(|l| children::<MatchArm>(&l.0).collect::<Vec<_>>())
    }
}

impl MatchArm {
    pub fn is_default(&self) -> bool {
        token(&self.0, T::Default).is_some()
    }
    /// Conditions, then the result as the last expression.
    pub fn exprs(&self) -> Vec<Expr> {
        children(&self.0).collect()
    }
}

impl Closure {
    pub fn is_static(&self) -> bool {
        token(&self.0, T::Static).is_some()
    }
    pub fn uses(&self) -> impl Iterator<Item = ClosureUse> {
        child::<ClosureUseList>(&self.0)
            .into_iter()
            .flat_map(|l| children::<ClosureUse>(&l.0).collect::<Vec<_>>())
    }
}

impl ArrowFunction {
    pub fn is_static(&self) -> bool {
        token(&self.0, T::Static).is_some()
    }
    pub fn body(&self) -> Option<Expr> {
        child(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::parse;

    fn file(src: &str) -> SourceFile {
        let parse = parse(src);
        assert!(parse.errors().is_empty(), "{:?}", parse.errors());
        SourceFile::cast(parse.syntax_node()).unwrap()
    }

    #[test]
    fn classes_methods_and_params() {
        let f = file(
            "<?php\nnamespace App;\nuse A\\B as C;\n#[Attr]\nfinal readonly class User extends Model implements I, J {\n    public function __construct(private int $id = 0, string ...$tags) {}\n    abstract protected static function &make(): ?static;\n    public ?string $name = null { get => $this->name; }\n    const int MAX = 3;\n    use T;\n}\n",
        );
        let stmts: Vec<_> = f.statements().collect();
        let Stmt::NamespaceDecl(ns) = &stmts[0] else {
            panic!()
        };
        assert_eq!(ns.name().unwrap().text_name(), "App");
        assert!(ns.is_unbraced());
        assert_eq!(ns.statements().len(), 2);
        let Stmt::UseDecl(u) = &stmts[1] else {
            panic!()
        };
        let clause = u.clauses().next().unwrap();
        assert_eq!(clause.name().unwrap().kind(), NameKind::Qualified);
        assert_eq!(clause.alias().unwrap().name(), "C");
        let Stmt::ClassDecl(class) = &stmts[2] else {
            panic!()
        };
        let class = ClassLike::ClassDecl(class.clone());
        assert_eq!(class.name().unwrap().name(), "User");
        assert!(class.modifiers().unwrap().has(Modifier::Readonly));
        assert_eq!(class.attributes().count(), 1);
        assert_eq!(class.extends()[0].text_name(), "Model");
        assert_eq!(class.implements().len(), 2);
        let members: Vec<_> = class.members().collect();
        assert_eq!(members.len(), 5);
        let Member::MethodDecl(ctor) = &members[0] else {
            panic!()
        };
        let params: Vec<_> = ctor.params().collect();
        assert!(params[0].is_promoted());
        assert_eq!(params[0].name().as_deref(), Some("id"));
        assert!(params[0].default().is_some());
        assert!(params[1].is_variadic());
        let Member::MethodDecl(make) = &members[1] else {
            panic!()
        };
        assert!(make.body().is_none());
        assert!(matches!(make.return_type(), Some(Type::NullableType(_))));
        assert!(FunctionLike::MethodDecl(make.clone()).by_ref());
        let Member::PropertyDecl(prop) = &members[2] else {
            panic!()
        };
        assert_eq!(prop.items().next().unwrap().name().as_deref(), Some("name"));
        assert_eq!(prop.hooks().count(), 1);
        let Member::ClassConstDecl(c) = &members[3] else {
            panic!()
        };
        assert!(c.ty().is_some());
        let Member::TraitUse(t) = &members[4] else {
            panic!()
        };
        assert_eq!(t.traits()[0].text_name(), "T");
    }

    #[test]
    fn expressions() {
        let f = file("<?php\n$a = [1, 'k' => &$b, ...$c];\n$x?->y(name: 1, ...$rest);\nmatch ($v) { 1, 2 => 'a', default => 'b' };\nstrlen(...);\n");
        let exprs: Vec<Expr> = f
            .statements()
            .filter_map(|s| match s {
                Stmt::ExprStmt(e) => e.expr(),
                _ => None,
            })
            .collect();
        let Expr::AssignExpr(assign) = &exprs[0] else {
            panic!()
        };
        let Some(Expr::ArrayExpr(array)) = assign.value() else {
            panic!()
        };
        let items: Vec<_> = array.items().collect();
        assert!(items[1].by_ref());
        assert!(matches!(items[1].key(), Some(Expr::Literal(_))));
        assert!(items[2].is_spread());
        let Expr::NullsafeMethodCall(call) = &exprs[1] else {
            panic!()
        };
        let args: Vec<_> = ArgList::cast(call.syntax().last_child().unwrap())
            .unwrap()
            .args()
            .collect();
        assert_eq!(args[0].name().unwrap().name(), "name");
        assert!(args[1].is_spread());
        let Expr::MatchExpr(m) = &exprs[2] else {
            panic!()
        };
        let arms: Vec<_> = m.arms().collect();
        assert_eq!(arms[0].exprs().len(), 3);
        assert!(arms[1].is_default());
        let Expr::FuncCall(fcc) = &exprs[3] else {
            panic!()
        };
        assert!(fcc.args().unwrap().is_first_class_callable());
    }
}
