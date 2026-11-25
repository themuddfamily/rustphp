//! Native PHP code completion (roadmap "PHP basic completion", "PHP smart /
//! type-matching completion", "Second basic completion & auto-import
//! settings").
//!
//! The context comes from the CST of the text with a dummy identifier
//! inserted at the caret (so `$user->|` parses as a property fetch), the
//! types from the flow-sensitive analysis of the unit around it
//! ([`super::query::unit_at`]) and the candidates from the semantic database
//! (members through the hierarchy, `@property`/`@method`, `@mixin`, stubs)
//! and the project index (classes, functions and constants with automatic
//! `use` imports).
//!
//! The first invocation lists project, runtime (stub) and already imported
//! or same-namespace declarations; the second (or a first one that found no
//! such class) adds the libraries. Smart completion keeps the candidates
//! whose type matches the expected type at the caret.

use std::path::Path;
use std::sync::Arc;

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{
    tokenize, PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T,
};

use super::db::{MemberKind, MemberRef, PhpDb, SymbolEntry, SymbolKind, SymbolScope};
use super::model::{ClassInfo, ClassKind, Visibility};
use super::names::NameContext;
use super::query::{unit_at, Unit};
use super::signature::{
    active_param, call_at, callee_of, param_text, short_type, static_receiver, Callee,
};
use super::types::PhpType;
use crate::features::{matches_prefix, CompletionItem, CompletionKind};

/// Inserted at the caret before parsing (never shown).
pub const DUMMY: &str = "rustphpCompletionDummy";

/// How many index declarations one lookup considers.
const SYMBOL_LIMIT: usize = 20_000;
/// At most this many items are returned.
const ITEM_LIMIT: usize = 2_000;

/// Settings › Editor › General › Auto Import › PHP and the invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionOptions {
    /// Configured project PHP language level, independent of runtime stubs.
    pub php_version: (u8, u8),
    /// Ctrl+Space typed explicitly (an auto-popup needs a prefix or a
    /// member/variable trigger).
    pub explicit: bool,
    /// The second Ctrl+Space: library declarations too.
    pub second_press: bool,
    /// Ctrl+Shift+Space: type-matching candidates only.
    pub smart: bool,
    /// Add `use` imports for classes completed inside a namespace.
    pub import_in_namespace: bool,
    /// Add `use` imports in files without a namespace (else `\Fqn`).
    pub import_in_file: bool,
    /// Insert global functions and constants as `\strlen` inside a namespace.
    pub fqn_global_functions: bool,
    /// Namespaces and classes excluded from completion and import.
    pub excluded: Vec<String>,
}

impl Default for CompletionOptions {
    fn default() -> Self {
        Self {
            php_version: (8, 5),
            explicit: true,
            second_press: false,
            smart: false,
            import_in_namespace: true,
            import_in_file: false,
            fqn_global_functions: false,
            excluded: Vec::new(),
        }
    }
}

/// The lookup for one invocation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhpCompletion {
    /// Start of the text the chosen item replaces.
    pub prefix_start: TextSize,
    pub items: Vec<CompletionItem>,
    /// Per item: the `use` statement to add as `("use" | "use function" |
    /// "use const", fqn)`.
    pub imports: Vec<Option<(String, String)>>,
    /// Library declarations were left out (a second invocation adds them).
    pub more_on_second_press: bool,
    /// Where the caret is: `member`, `static`, `variable`, `expression`,
    /// `doc`, … (for plugin completion contributors).
    pub context: String,
    /// For `member`/`static`: the receiver's class names.
    pub receiver: Vec<String>,
    /// Hashes of the pushed items (duplicate check without a linear scan).
    seen: SeenItems,
}

/// Item hashes for [`PhpCompletion::push`]; never part of equality. A hash
/// hit is confirmed against the items (which callers may have filtered).
#[derive(Clone, Debug, Default)]
struct SeenItems(rustc_hash::FxHashSet<u64>);
impl PartialEq for SeenItems {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl PhpCompletion {
    fn push(&mut self, item: CompletionItem, import: Option<(String, String)>) {
        fn key(item: &CompletionItem) -> u64 {
            use std::hash::{Hash, Hasher};
            let mut hasher = rustc_hash::FxHasher::default();
            (&item.label, item.kind, &item.insert).hash(&mut hasher);
            hasher.finish()
        }
        // Items added to or removed from `items` directly: rehash them.
        if self.seen.0.len() != self.items.len() {
            self.seen.0 = self.items.iter().map(key).collect();
        }
        if !self.seen.0.insert(key(&item))
            && self
                .items
                .iter()
                .any(|i| i.label == item.label && i.kind == item.kind && i.insert == item.insert)
        {
            return;
        }
        self.items.push(item);
        self.imports.push(import);
    }
}

fn item(label: &str, kind: CompletionKind, detail: String, insert: String) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        kind,
        detail,
        insert,
        caret_offset: None,
        priority: 50,
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || !c.is_ascii()
}

/// What the dummy identifier at the caret is part of.
enum Ctx {
    /// `$a->|`, `$a?->|`.
    Member(PhpSyntaxNode),
    /// `A::|`, `A::$|`, `self::|`.
    Static(PhpSyntaxNode),
    Variable,
    /// `function f(User $|)`.
    ParamName(Option<PhpSyntaxNode>),
    /// `function |` in a class body: overrides and magic methods.
    Override(PhpSyntaxNode),
    Names(Names),
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Names {
    Expression {
        statement: bool,
    },
    New,
    Extends {
        interface: bool,
    },
    Implements,
    Instanceof,
    Type,
    /// After a modifier in a class body: a property type or more keywords.
    PropertyType,
    Attribute,
    Use(UseRole),
    TraitUse,
    Namespace,
    Catch,
    ClassBody {
        is_enum: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UseRole {
    Class,
    Function,
    Constant,
}

/// Completion at byte `offset` of `text` (the open editor's text of `path`).
pub fn complete(
    db: &PhpDb,
    path: &Path,
    text: &str,
    offset: usize,
    options: &CompletionOptions,
) -> PhpCompletion {
    let offset = offset.min(text.len());
    let mut out = complete_inner(db, path, text, offset, options);
    db.set_overlay(path, text);
    out.items.truncate(ITEM_LIMIT);
    out.imports.truncate(ITEM_LIMIT);
    out
}

struct Word<'t> {
    /// Start of the identifier (after any `$` / qualifier).
    start: usize,
    /// Start of the replaced text (`$` included for variables).
    replace: usize,
    ident: &'t str,
    /// The `A\B\` typed before the identifier (without the last `\`).
    qualifier: Option<&'t str>,
    dollar: bool,
}

fn word_at(text: &str, offset: usize) -> Word<'_> {
    let before = &text[..offset];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c))
        .last()
        .map_or(offset, |(i, _)| i);
    let dollar = before[..start].ends_with('$');
    let mut qualifier = None;
    if !dollar && before[..start].ends_with('\\') {
        let q_end = start - 1;
        let q_start = before[..q_end]
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_ident(*c) || *c == '\\')
            .last()
            .map_or(q_end, |(i, _)| i);
        qualifier = Some(&text[q_start..q_end]);
    }
    Word {
        start,
        replace: if dollar { start - 1 } else { start },
        ident: &text[start..offset],
        qualifier,
        dollar,
    }
}

fn complete_inner(
    db: &PhpDb,
    path: &Path,
    text: &str,
    offset: usize,
    options: &CompletionOptions,
) -> PhpCompletion {
    let word = word_at(text, offset);
    let mut out = PhpCompletion {
        prefix_start: TextSize::new(word.replace as u32),
        ..Default::default()
    };
    // Comments, strings and HTML: lexical contexts.
    let (tokens, _) = tokenize(text);
    let at = tokens
        .iter()
        .find(|t| usize::from(t.range.start()) < offset && offset <= usize::from(t.range.end()))
        .or_else(|| {
            tokens
                .last()
                .filter(|t| usize::from(t.range.end()) == offset)
        });
    if let Some(t) = at {
        let line_comment = t.kind == T::Comment && !text[t.range].starts_with("/*");
        let inside = offset < usize::from(t.range.end()) || line_comment || unterminated(text, t);
        match t.kind {
            T::DocComment if inside => {
                doc_completion(db, path, text, offset, t, options, &mut out);
                return out;
            }
            T::Comment if inside => return out,
            T::InlineHtml => return out,
            T::ConstantEncapsedString | T::EncapsedAndWhitespace if inside => {
                db.set_overlay(path, text);
                if let Some(parse) = db.parse(path) {
                    let root = parse.syntax_node();
                    if let Some(token) = significant_token_at(&root, TextSize::new(offset as u32)) {
                        let unit = unit_at(db, path, &root, TextSize::new(offset as u32));
                        let file = File {
                            db,
                            path,
                            root: &root,
                            unit: &unit,
                            offset,
                            options,
                        };
                        if array_shape_literal_completion(&file, &token, &word, &mut out) {
                            return out;
                        }
                        if t.kind == T::ConstantEncapsedString
                            && expected_literal_completion(&file, &token, t, text, &mut out)
                        {
                            return out;
                        }
                    }
                }
                array_key_completion(db, path, text, offset, t, &tokens, &mut out);
                return out;
            }
            _ => {}
        }
    }
    let dummy = format!("{}{DUMMY}{}", &text[..offset], &text[offset..]);
    db.set_overlay(path, &dummy);
    let Some(parse) = db.parse(path) else {
        return out;
    };
    let root = parse.syntax_node();
    let Some(token) = significant_token_at(&root, TextSize::new((offset + 1) as u32))
        .filter(|t| t.text().contains(DUMMY))
    else {
        return out;
    };
    let ctx = context(&token, text, word.start);
    let trigger = matches!(ctx, Ctx::Member(_) | Ctx::Static(_))
        || word.dollar
        || matches!(ctx, Ctx::Names(Names::Attribute) | Ctx::Override(_));
    if !options.explicit && !trigger && word.ident.is_empty() {
        return out;
    }
    let unit = unit_at(db, path, &root, TextSize::new(offset as u32));
    let file = File {
        db,
        path,
        root: &root,
        unit: &unit,
        offset,
        options,
    };
    if array_shape_literal_completion(&file, &token, &word, &mut out) {
        return out;
    }
    if options.smart {
        if let Some(expected) = expected_type(&file, &token) {
            smart_completion(&file, &expected, &word, &mut out);
            filter(&mut out, word.ident, word.dollar);
            return out;
        }
    }
    match &ctx {
        Ctx::Member(receiver) => {
            out.context = "member".into();
            if let Some(t) = unit.types.type_of(receiver) {
                out.receiver = t.class_names().into_iter().map(str::to_string).collect();
            } else if let Some(c) = unit.class.as_ref().filter(|_| receiver.text() == "$this") {
                out.receiver = vec![c.fqn.clone()];
            }
        }
        Ctx::Static(receiver) => {
            out.context = "static".into();
            if let Some(t) = static_receiver(&unit, receiver) {
                out.receiver = t.class_names().into_iter().map(str::to_string).collect();
            }
        }
        Ctx::Variable => out.context = "variable".into(),
        Ctx::Names(Names::Expression { .. }) => out.context = "expression".into(),
        _ => {}
    }
    match ctx {
        Ctx::Member(receiver) => member_completion(&file, &receiver, &mut out),
        Ctx::Static(receiver) => static_completion(&file, &receiver, word.dollar, &mut out),
        Ctx::Variable => variable_completion(&file, true, word.ident, &mut out),
        Ctx::ParamName(ty) => param_name_completion(&file, ty.as_ref(), &mut out),
        Ctx::Override(method) => override_completion(&file, &method, &mut out),
        Ctx::Names(role) => {
            if matches!(role, Names::Expression { .. }) {
                expected_argument_completion(&file, &mut out);
            }
            names_completion(&file, role, &word, &token, &mut out)
        }
        Ctx::Nothing => {}
    }
    filter(&mut out, word.ident, word.dollar);
    out
}

/// The `.reference-ide.meta.php` `expectedArguments()` values of the call
/// argument at the caret (listed first).
fn expected_argument_completion(file: &File, out: &mut PhpCompletion) {
    let meta = file.db.meta();
    let Some((call, index, _)) = call_at(file.root, TextSize::new(file.offset as u32)) else {
        return;
    };
    let Some(called) = super::meta::called(file.db, file.unit, &call) else {
        return;
    };
    if meta.expected_arguments.is_empty()
        && meta
            .expected_parameter_groups(file.db, &called, index)
            .is_empty()
    {
        return;
    }
    for value in meta.expected_arguments(file.db, &called, index) {
        let insert = value.insert();
        let mut it = item(
            insert.trim_start_matches('\\'),
            CompletionKind::Constant,
            "expected argument".into(),
            insert.clone(),
        );
        it.priority = 5;
        out.push(it, None);
    }
}

/// Complete only literal strings documented for this resolved parameter;
/// ordinary strings, nested array strings and dynamic metadata stay untouched.
fn expected_literal_completion(
    file: &File,
    token: &PhpSyntaxToken,
    string: &rustphp_syntax::php::PhpToken,
    text: &str,
    out: &mut PhpCompletion,
) -> bool {
    let Some(literal) = token
        .parent_ancestors()
        .find(|node| kind_of(node) == Some(N::Literal))
    else {
        return false;
    };
    if !literal
        .parent()
        .is_some_and(|parent| kind_of(&parent) == Some(N::Arg))
    {
        return false;
    }
    let start = usize::from(string.range.start());
    let end = usize::from(string.range.end());
    let Some(quote @ ('\'' | '"')) = text.get(start..).and_then(|slice| slice.chars().next())
    else {
        return false;
    };
    let Some(typed) = text.get(start + 1..file.offset) else {
        return false;
    };
    if typed
        .chars()
        .any(|ch| matches!(ch, '\\' | '$' | '\n' | '\r'))
    {
        return false;
    }
    let Some(suffix) = text.get(file.offset..end) else {
        return false;
    };
    if !suffix.is_empty() && suffix != quote.to_string() {
        return false;
    }
    let Some((call, index, named)) = call_at(file.root, TextSize::new(file.offset as u32)) else {
        return false;
    };
    let Some(callee) = callee_of(file.db, file.unit, &call) else {
        return false;
    };
    let Some(parameter) = active_param(&callee.params, index, named.as_deref()) else {
        return false;
    };
    let Some(called) = super::meta::called(file.db, file.unit, &call) else {
        return false;
    };
    let mut values = 0;
    for value in file
        .db
        .meta()
        .expected_arguments(file.db, &called, parameter)
    {
        let super::meta::MetaValue::String(value) = value else {
            continue;
        };
        if value.is_empty()
            || value.len() > 256
            || value
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\\' | '$' | '\'' | '"'))
            || !value.starts_with(typed)
        {
            continue;
        }
        let mut candidate = item(
            &value,
            CompletionKind::Constant,
            "documented argument value".into(),
            value.clone(),
        );
        candidate.priority = 5;
        out.push(candidate, None);
        values += 1;
        if values >= 64 {
            break;
        }
    }
    if values == 0 {
        return false;
    }
    out.prefix_start = TextSize::new((start + 1) as u32);
    true
}

/// A string or comment token running to the end of the text.
fn unterminated(text: &str, t: &rustphp_syntax::php::PhpToken) -> bool {
    usize::from(t.range.end()) == text.len() && {
        let s = &text[t.range];
        match t.kind {
            T::DocComment | T::Comment => s.starts_with("/*") && !s.ends_with("*/"),
            T::ConstantEncapsedString => s.len() < 2 || !s.ends_with(&s[..1]),
            _ => true,
        }
    }
}

/// Keeps the items matching the typed identifier.
fn filter(out: &mut PhpCompletion, ident: &str, dollar: bool) {
    if ident.is_empty() {
        return;
    }
    let lower = ident.to_lowercase();
    let keep: Vec<bool> = out
        .items
        .iter()
        .map(|i| {
            let label = i.label.as_str();
            let label = if dollar {
                label.trim_start_matches('$')
            } else {
                label
            };
            matches_prefix(label, &lower)
        })
        .collect();
    let mut k = keep.iter();
    out.items.retain(|_| *k.next().unwrap());
    let mut k = keep.iter();
    out.imports.retain(|_| *k.next().unwrap());
}

struct File<'a> {
    db: &'a PhpDb,
    path: &'a Path,
    root: &'a PhpSyntaxNode,
    unit: &'a Unit,
    offset: usize,
    options: &'a CompletionOptions,
}

fn kind_of(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn prev_significant(text: &str, before: usize) -> Option<(T, String)> {
    let (tokens, _) = tokenize(&text[..before]);
    tokens
        .iter()
        .rev()
        .find(|t| !t.kind.is_trivia())
        .map(|t| (t.kind, text[t.range].to_string()))
}

fn context(token: &PhpSyntaxToken, text: &str, word_start: usize) -> Ctx {
    let Some(parent) = token.parent() else {
        return Ctx::Nothing;
    };
    let grand = parent.parent();
    let gk = grand.as_ref().and_then(kind_of);
    if token.kind().token() == Some(T::Variable) {
        let param = if kind_of(&parent) == Some(N::Param) {
            Some(parent.clone())
        } else {
            grand.clone().filter(|g| kind_of(g) == Some(N::Param))
        };
        if let Some(param) = param {
            return Ctx::ParamName(param.children().find(|c| {
                matches!(
                    kind_of(c),
                    Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
                )
            }));
        }
        if gk == Some(N::StaticPropertyFetch) || kind_of(&parent) == Some(N::StaticPropertyFetch) {
            let fetch = if kind_of(&parent) == Some(N::StaticPropertyFetch) {
                parent.clone()
            } else {
                grand.clone().unwrap()
            };
            if let Some(receiver) = fetch.first_child() {
                return Ctx::Static(receiver);
            }
        }
        return Ctx::Variable;
    }
    let prev = prev_significant(text, word_start.saturating_sub(0));
    let prev_kind = prev.as_ref().map(|(k, _)| *k);
    match kind_of(&parent) {
        Some(N::Identifier) => match gk {
            Some(
                N::PropertyFetch | N::NullsafePropertyFetch | N::MethodCall | N::NullsafeMethodCall,
            ) => {
                if let Some(r) = grand.as_ref().and_then(|g| g.first_child()) {
                    return Ctx::Member(r);
                }
            }
            Some(N::ClassConstFetch | N::StaticCall) => {
                if let Some(r) = grand.as_ref().and_then(|g| g.first_child()) {
                    return Ctx::Static(r);
                }
            }
            Some(N::MethodDecl) => return Ctx::Override(grand.unwrap()),
            _ => {}
        },
        Some(N::Name) => {
            let role = match gk {
                Some(N::NewExpr) => Names::New,
                Some(N::ExtendsClause) => {
                    let interface = grand
                        .as_ref()
                        .and_then(|g| g.parent())
                        .is_some_and(|d| kind_of(&d) == Some(N::InterfaceDecl));
                    Names::Extends { interface }
                }
                Some(N::ImplementsClause) => Names::Implements,
                Some(N::NameList) => {
                    match grand
                        .as_ref()
                        .and_then(|g| g.parent())
                        .and_then(|g| kind_of(&g))
                    {
                        Some(N::ImplementsClause) => Names::Implements,
                        Some(N::ExtendsClause) => Names::Extends {
                            interface: grand
                                .as_ref()
                                .and_then(|g| g.parent())
                                .and_then(|e| e.parent())
                                .is_some_and(|d| kind_of(&d) == Some(N::InterfaceDecl)),
                        },
                        Some(N::TraitUse) => Names::TraitUse,
                        Some(N::CatchClause) => Names::Catch,
                        _ => Names::Expression { statement: false },
                    }
                }
                Some(N::InstanceofExpr) => Names::Instanceof,
                Some(N::NamedType) => {
                    let decl = grand.as_ref().and_then(|g| g.parent());
                    match decl.filter(|d| kind_of(d) == Some(N::PropertyDecl)) {
                        // `pub|` in a class body parses as a property type.
                        Some(d) if !d.children().any(|c| kind_of(&c) == Some(N::ModifierList)) => {
                            let is_enum = d.ancestors().any(|a| kind_of(&a) == Some(N::EnumDecl));
                            Names::ClassBody { is_enum }
                        }
                        Some(_) => Names::PropertyType,
                        None => Names::Type,
                    }
                }
                Some(N::Attribute) => Names::Attribute,
                Some(N::UseClause) | Some(N::GroupUse) => {
                    let decl = grand
                        .as_ref()
                        .unwrap()
                        .ancestors()
                        .find(|a| kind_of(a) == Some(N::UseDecl));
                    let kw = decl.as_ref().and_then(|d| {
                        rustphp_syntax::php::ast::significant_tokens(d)
                            .nth(1)
                            .map(|t| t.text().to_ascii_lowercase())
                    });
                    Names::Use(match kw.as_deref() {
                        Some("function") => UseRole::Function,
                        Some("const") => UseRole::Constant,
                        _ => UseRole::Class,
                    })
                }
                Some(N::TraitUse) => Names::TraitUse,
                Some(N::NamespaceDecl) => Names::Namespace,
                Some(N::CatchClause) => Names::Catch,
                _ => {
                    // Directly in a class body (a member being typed).
                    if in_class_body(&parent) {
                        let is_enum = parent
                            .ancestors()
                            .find(|a| {
                                matches!(
                                    kind_of(a),
                                    Some(
                                        N::ClassDecl
                                            | N::EnumDecl
                                            | N::TraitDecl
                                            | N::InterfaceDecl
                                    )
                                )
                            })
                            .is_some_and(|d| kind_of(&d) == Some(N::EnumDecl));
                        Names::ClassBody { is_enum }
                    } else {
                        Names::Expression {
                            statement: statement_start(prev_kind),
                        }
                    }
                }
            };
            // `catch (A|` and `A | B` in a catch: the parser may nest names.
            let role = if matches!(role, Names::Expression { .. })
                && parent
                    .ancestors()
                    .any(|a| kind_of(&a) == Some(N::CatchClause))
                && !parent.ancestors().any(|a| kind_of(&a) == Some(N::Block))
            {
                Names::Catch
            } else {
                role
            };
            return Ctx::Names(role);
        }
        _ => {}
    }
    if in_class_body(&parent) {
        let is_enum = parent.ancestors().any(|a| kind_of(&a) == Some(N::EnumDecl));
        if prev_kind == Some(T::Function) {
            return Ctx::Nothing;
        }
        return Ctx::Names(Names::ClassBody { is_enum });
    }
    Ctx::Names(Names::Expression {
        statement: statement_start(prev_kind),
    })
}

fn statement_start(prev: Option<T>) -> bool {
    matches!(
        prev,
        None | Some(T::Semicolon | T::LBrace | T::RBrace | T::OpenTag | T::Colon | T::CloseTag)
    )
}

/// Whether `node` is a member of a class body (not inside a method body or
/// an initializer).
fn in_class_body(node: &PhpSyntaxNode) -> bool {
    for a in node.ancestors() {
        match kind_of(&a) {
            Some(N::MemberList) => return true,
            Some(
                N::Block
                | N::ParamList
                | N::ArgList
                | N::PropertyItem
                | N::ConstItem
                | N::ClassConstDecl
                | N::AttributeGroup
                | N::ReturnType
                | N::SourceFile,
            ) => return false,
            _ => {}
        }
    }
    false
}

// ----- members -------------------------------------------------------------------

/// Whether code in `caller` may use `m`.
fn accessible(
    db: &PhpDb,
    member: &MemberRef,
    caller: Option<&Arc<ClassInfo>>,
    scope: Option<&super::db::FunctionScope>,
) -> bool {
    db.member_accessible(member, caller.map(Arc::as_ref), scope)
}

fn method_item(m: &MemberRef, names: &NameContext, priority: u8) -> CompletionItem {
    let method = m.method.as_ref();
    let params: Vec<String> = method
        .map(|x| x.params.iter().map(|p| param_text(p, names)).collect())
        .unwrap_or_default();
    let mut detail = format!("({})", params.join(", "));
    if m.ty.is_known() {
        detail.push_str(": ");
        detail.push_str(&short_type(&m.ty, names));
    }
    if method.is_some_and(|x| x.deprecated) {
        detail.push_str(" (deprecated)");
    }
    let mut it = item(
        &m.name,
        CompletionKind::Method,
        detail,
        format!("{}()", m.name),
    );
    if !params.is_empty() {
        it.caret_offset = Some(m.name.len() + 1);
    }
    it.priority = priority;
    it
}

fn member_priority(m: &MemberRef, receiver_class: Option<&str>) -> u8 {
    let own = receiver_class.is_some_and(|c| c.eq_ignore_ascii_case(&m.class.fqn));
    match (own, m.magic) {
        (true, false) => 8,
        (false, false) => 10,
        (_, true) => 12,
    }
}

fn receiver_class(ty: &PhpType) -> Option<String> {
    ty.class_names().first().map(|s| s.to_string())
}

fn member_completion(file: &File, receiver: &PhpSyntaxNode, out: &mut PhpCompletion) {
    let unit = file.unit;
    let ty = match unit.types.type_of(receiver) {
        Some(t) => t.without_null(),
        None => {
            let this = rustphp_syntax::php::ast::significant_tokens(receiver)
                .next()
                .is_some_and(|t| t.text() == "$this");
            match (&unit.class, this) {
                (Some(c), true) => c.self_type(),
                _ => return,
            }
        }
    };
    let own = receiver_class(&ty);
    let caller = unit.class.as_ref();
    let scope = super::query::bound_scope_at(
        file.db,
        file.path,
        file.root,
        TextSize::new(file.offset as u32),
    );
    for m in file.db.members(&ty) {
        if m.is_static {
            continue;
        }
        if matches!(m.kind, MemberKind::Constant | MemberKind::EnumCase)
            || !accessible(file.db, &m, caller, scope.as_ref())
        {
            continue;
        }
        let priority = member_priority(&m, own.as_deref());
        match m.kind {
            MemberKind::Method => {
                if m.name.starts_with("__") && m.name != "__invoke" {
                    continue;
                }
                out.push(method_item(&m, &unit.names, priority), None);
            }
            MemberKind::Property => {
                // Structural fields may have PHP string keys that cannot be
                // inserted as an ordinary ->identifier expression.
                if m.class.fqn == "{object-shape}"
                    && !m.name.chars().enumerate().all(|(i, c)| {
                        c == '_'
                            || c.is_alphabetic()
                            || !c.is_ascii()
                            || i > 0 && c.is_ascii_digit()
                    })
                {
                    continue;
                }
                let mut it = item(
                    &m.name,
                    CompletionKind::Property,
                    short_type(&m.ty, &unit.names),
                    m.name.clone(),
                );
                it.priority = priority.saturating_sub(1);
                out.push(it, None);
            }
            _ => {}
        }
    }
}

fn static_completion(file: &File, receiver: &PhpSyntaxNode, dollar: bool, out: &mut PhpCompletion) {
    let unit = file.unit;
    let Some(ty) = static_receiver(unit, receiver) else {
        return;
    };
    let keyword = (kind_of(receiver) == Some(N::Name))
        .then(|| {
            rustphp_syntax::php::ast::significant_tokens(receiver)
                .next()
                .map(|t| t.text().to_ascii_lowercase())
        })
        .flatten();
    // `parent::`/`self::`/`static::` in an instance method also call instance methods.
    let forwarding = matches!(keyword.as_deref(), Some("parent" | "self" | "static"))
        && unit.types.scopes.any_contains("this");
    let own = receiver_class(&ty);
    let caller = unit.class.as_ref();
    let scope = super::query::bound_scope_at(
        file.db,
        file.path,
        file.root,
        TextSize::new(file.offset as u32),
    );
    for m in file.db.members(&ty) {
        if !accessible(file.db, &m, caller, scope.as_ref()) {
            continue;
        }
        let priority = member_priority(&m, own.as_deref());
        match m.kind {
            MemberKind::Property if m.is_static => {
                let label = format!("${}", m.name);
                let mut it = item(
                    &label,
                    CompletionKind::Property,
                    short_type(&m.ty, &unit.names),
                    label.clone(),
                );
                it.priority = priority;
                out.push(it, None);
            }
            _ if dollar => {}
            MemberKind::Method if m.is_static || forwarding => {
                if m.name.starts_with("__")
                    && !(keyword.as_deref() == Some("parent") && m.name == "__construct")
                {
                    continue;
                }
                out.push(method_item(&m, &unit.names, priority), None);
            }
            MemberKind::Constant | MemberKind::EnumCase => {
                let mut it = item(
                    &m.name,
                    CompletionKind::Constant,
                    if m.kind == MemberKind::EnumCase {
                        format!("case of {}", m.class.name)
                    } else {
                        short_type(&m.ty, &unit.names)
                    },
                    m.name.clone(),
                );
                it.priority = if m.kind == MemberKind::EnumCase {
                    priority.saturating_sub(2)
                } else {
                    priority
                };
                out.push(it, None);
            }
            _ => {}
        }
    }
    if !dollar {
        let mut it = item(
            "class",
            CompletionKind::Keyword,
            "class name string".into(),
            "class".into(),
        );
        it.priority = 20;
        out.push(it, None);
    }
}

// ----- variables ---------------------------------------------------------------------

const SUPERGLOBALS: &[&str] = &[
    "GLOBALS", "_SERVER", "_GET", "_POST", "_FILES", "_COOKIE", "_SESSION", "_REQUEST", "_ENV",
];

/// The variables in scope at the caret with their types.
fn scope_variables(file: &File) -> Vec<(String, PhpType)> {
    let offset = TextSize::new(file.offset as u32);
    let env = file.unit.types.scopes.before(offset).unwrap_or_default();
    let mut vars: Vec<(String, PhpType)> = env
        .into_iter()
        .filter(|(k, _)| !k.contains("->") && !k.contains(DUMMY))
        .collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    vars
}

fn variable_completion(file: &File, dollar: bool, ident: &str, out: &mut PhpCompletion) {
    let names = &file.unit.names;
    for (name, ty) in scope_variables(file) {
        let label = if dollar {
            format!("${name}")
        } else {
            name.clone()
        };
        let mut it = item(
            &label,
            CompletionKind::Variable,
            short_type(&ty, names),
            format!("${name}"),
        );
        it.priority = if name == "this" { 6 } else { 5 };
        out.push(it, None);
    }
    if dollar && (ident.is_empty() || ident.starts_with(['_', 'G'])) {
        for g in SUPERGLOBALS {
            let label = format!("${g}");
            let mut it = item(
                &label,
                CompletionKind::Variable,
                "array".into(),
                label.clone(),
            );
            it.priority = 40;
            out.push(it, None);
        }
    }
}

/// `$userRepository`, `$repository` for `UserRepository`.
pub fn names_for_type(short: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = short.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let boundary = c.is_uppercase()
            && !current.is_empty()
            && (chars[i - 1].is_lowercase() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
        if boundary || *c == '_' {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            if *c == '_' {
                continue;
            }
        }
        current.push(*c);
    }
    if !current.is_empty() {
        words.push(current);
    }
    let mut out = Vec::new();
    for start in 0..words.len() {
        let mut name = String::new();
        for (i, w) in words[start..].iter().enumerate() {
            if i == 0 {
                name.push_str(&w.to_lowercase());
            } else {
                let mut cs = w.chars();
                if let Some(f) = cs.next() {
                    name.extend(f.to_uppercase());
                    name.push_str(&cs.as_str().to_lowercase());
                }
            }
        }
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn param_name_completion(file: &File, ty: Option<&PhpSyntaxNode>, out: &mut PhpCompletion) {
    let Some(ty) = ty else {
        return;
    };
    let text: String = ty
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| {
            matches!(
                t.kind().token(),
                Some(T::String | T::NameQualified | T::NameFullyQualified)
            )
        })
        .map(|t| t.text().to_string())
        .last()
        .unwrap_or_default();
    let short = text.rsplit('\\').next().unwrap_or(&text);
    if short.is_empty() || super::types::keyword_type(short).is_some() {
        return;
    }
    let _ = file;
    for (i, name) in names_for_type(short).into_iter().enumerate() {
        let label = format!("${name}");
        let mut it = item(
            &label,
            CompletionKind::Variable,
            short.to_string(),
            label.clone(),
        );
        it.priority = 5 + i as u8;
        out.push(it, None);
    }
}

// ----- overrides -----------------------------------------------------------------------

#[path = "completion_methods.rs"]
mod methods;

fn override_completion(file: &File, method: &PhpSyntaxNode, out: &mut PhpCompletion) {
    let names = &file.unit.names;
    // Replace the declaration prefix too: name-only insertion cannot preserve
    // staticness, visibility or a by-reference return contract.
    let Some(function) = method
        .children_with_tokens()
        .filter_map(|element| element.into_token())
        .find(|token| token.kind() == T::Function)
    else {
        return;
    };
    if method.children().any(|node| {
        kind_of(&node) == Some(N::ParamList)
            && node
                .descendants_with_tokens()
                .filter_map(|element| element.into_token())
                .any(|token| token.kind() == T::LParen)
    }) {
        return; // Existing signatures need an explicit Override/Implement action.
    }
    let modifiers = ast::MethodDecl::cast(method.clone()).and_then(|decl| decl.modifiers());
    let start = modifiers
        .as_ref()
        .and_then(|modifiers| {
            modifiers
                .syntax()
                .descendants_with_tokens()
                .filter_map(|element| element.into_token())
                .find(|token| !token.kind().is_trivia())
                .map(|token| token.text_range().start())
        })
        .unwrap_or(function.text_range().start());
    if method
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .any(|token| {
            token.text_range().start() >= start
                && usize::from(token.text_range().start()) < file.offset
                && matches!(token.kind().token(), Some(T::Comment | T::DocComment))
        })
    {
        return; // Do not discard comments embedded in an incomplete header.
    }
    out.prefix_start = start;
    let class = super::query::enclosing_class(file.db, file.path, method);
    let declared: Vec<String> = class
        .as_ref()
        .map(|c| {
            c.methods
                .iter()
                .filter(|m| !m.magic && !m.name.contains(DUMMY))
                .map(|m| m.name.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let mut inherited = std::collections::BTreeSet::new();
    if let Some(class) = &class {
        for (i, (h, _)) in file.db.hierarchy(&class.self_type()).iter().enumerate() {
            if i == 0 {
                continue;
            }
            for m in &h.methods {
                if m.magic || m.visibility == Visibility::Private && !m.is_final {
                    continue;
                }
                let lower = m.name.to_ascii_lowercase();
                if !inherited.insert(lower.clone()) || m.is_final || declared.contains(&lower) {
                    continue;
                }
                let Ok(native) = super::generate::native_method_signature(
                    file.db,
                    &h.fqn,
                    m,
                    names,
                    file.options.php_version,
                ) else {
                    continue;
                };
                let params: Vec<String> = native
                    .params
                    .iter()
                    .map(|parameter| parameter.render())
                    .collect();
                let visibility = match m.visibility {
                    Visibility::Protected => "protected",
                    Visibility::Private => "private",
                    Visibility::Public => "public",
                };
                let mut signature = format!(
                    "{visibility} {}function {}{}({})",
                    if m.is_static { "static " } else { "" },
                    if m.by_ref { "&" } else { "" },
                    m.name,
                    params.join(", ")
                );
                if let Some(ret) = &native.return_type {
                    signature.push_str(": ");
                    signature.push_str(ret);
                }
                let verb = if m.is_abstract || h.kind == ClassKind::Interface {
                    "implement"
                } else {
                    "override"
                };
                let mut it = item(
                    &m.name,
                    CompletionKind::Method,
                    format!("{verb} {}", h.name),
                    signature,
                );
                it.priority = if verb == "implement" { 5 } else { 8 };
                out.push(it, None);
            }
        }
    }
    for magic in methods::magic_signatures(file.options.php_version) {
        let name = magic.name;
        if class
            .as_ref()
            .is_some_and(|class| class.kind == ClassKind::Enum)
            && !matches!(name, "__call" | "__callStatic" | "__invoke")
        {
            continue;
        }
        if declared.contains(&name.to_ascii_lowercase())
            || inherited.contains(&name.to_ascii_lowercase())
            || out
                .items
                .iter()
                .any(|item| item.label.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let mut it = item(
            name,
            CompletionKind::Method,
            if magic.soft_deprecated {
                "magic method (soft-deprecated since PHP 8.5)".into()
            } else {
                "magic method".into()
            },
            format!(
                "public {}function {name}{}",
                if magic.is_static { "static " } else { "" },
                magic.tail
            ),
        );
        it.priority = if magic.soft_deprecated { 30 } else { 20 };
        out.push(it, None);
    }
}

// ----- names ------------------------------------------------------------------------

const STATEMENT_KEYWORDS: &[&str] = &[
    "abstract",
    "break",
    "class",
    "const",
    "continue",
    "declare",
    "do",
    "echo",
    "else",
    "elseif",
    "enum",
    "final",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "include",
    "include_once",
    "interface",
    "namespace",
    "readonly",
    "require",
    "require_once",
    "return",
    "static",
    "switch",
    "throw",
    "trait",
    "try",
    "unset",
    "use",
    "while",
    "yield",
];
const EXPRESSION_KEYWORDS: &[&str] = &[
    "array", "clone", "empty", "eval", "exit", "false", "fn", "function", "isset", "list", "match",
    "new", "null", "print", "static", "throw", "true", "yield",
];
const AFTER_EXPRESSION_KEYWORDS: &[&str] = &["instanceof", "and", "or", "xor", "as", "insteadof"];
const CLASS_BODY_KEYWORDS: &[&str] = &[
    "abstract",
    "const",
    "final",
    "function",
    "private",
    "protected",
    "public",
    "readonly",
    "static",
    "use",
    "var",
];
const TYPE_KEYWORDS: &[&str] = &[
    "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "never", "null",
    "object", "parent", "self", "static", "string", "true", "void",
];
const DECLARATION_KEYWORDS: &[&str] = &["extends", "implements"];

fn keyword_items(words: &[&str], out: &mut PhpCompletion, priority: u8) {
    for w in words {
        let mut it = item(w, CompletionKind::Keyword, String::new(), (*w).to_string());
        it.priority = priority;
        out.push(it, None);
    }
}

fn excluded(fqn: &str, options: &CompletionOptions) -> bool {
    is_excluded(fqn, &options.excluded)
}

/// Whether `fqn` (or a namespace containing it) is listed in Settings ›
/// Editor › General › Auto Import › PHP › Exclude from import and completion.
pub fn is_excluded(fqn: &str, excluded: &[String]) -> bool {
    excluded.iter().any(|e| {
        let e = e.trim().trim_start_matches('\\');
        !e.is_empty()
            && fqn.len() >= e.len()
            && fqn[..e.len()].eq_ignore_ascii_case(e)
            && (fqn.len() == e.len() || fqn.as_bytes()[e.len()] == b'\\')
    })
}

/// How a class `fqn` is written at the caret, and the import it needs.
fn class_reference(file: &File, fqn: &str) -> (String, Option<String>) {
    let names = &file.unit.names;
    let short = fqn.rsplit('\\').next().unwrap_or(fqn);
    if names.resolve_class_name(short).eq_ignore_ascii_case(fqn) {
        return (short.to_string(), None);
    }
    let qualified = format!("\\{fqn}");
    // The short name already means something else here.
    if names.classes.contains_key(&short.to_ascii_lowercase()) {
        return (qualified, None);
    }
    if names.namespace.is_empty() {
        if file.options.import_in_file {
            return (short.to_string(), Some(fqn.to_string()));
        }
        return (qualified, None);
    }
    let local = format!("{}\\{short}", names.namespace);
    if !file.db.class_declaration_files(&local).is_empty() || !file.options.import_in_namespace {
        return (qualified, None);
    }
    (short.to_string(), Some(fqn.to_string()))
}

/// How a function or constant `fqn` is written at the caret, and its import.
fn function_reference(file: &File, fqn: &str, constant: bool) -> (String, Option<String>) {
    let names = &file.unit.names;
    let (ns, short) = fqn.rsplit_once('\\').unwrap_or(("", fqn));
    let imports = if constant {
        names.constants.get(short).cloned()
    } else {
        names.functions.get(&short.to_ascii_lowercase()).cloned()
    };
    if imports
        .as_deref()
        .is_some_and(|i| i.eq_ignore_ascii_case(fqn))
    {
        return (short.to_string(), None);
    }
    if imports.is_some() {
        return (format!("\\{fqn}"), None);
    }
    if ns.is_empty() {
        if file.options.fqn_global_functions && !names.namespace.is_empty() {
            return (format!("\\{short}"), None);
        }
        return (short.to_string(), None);
    }
    if ns.eq_ignore_ascii_case(&names.namespace) {
        return (short.to_string(), None);
    }
    let import = if names.namespace.is_empty() {
        file.options.import_in_file
    } else {
        file.options.import_in_namespace
    };
    if import {
        (short.to_string(), Some(fqn.to_string()))
    } else {
        (format!("\\{fqn}"), None)
    }
}

fn class_kind_detail(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Interface => "interface",
        SymbolKind::Trait => "trait",
        SymbolKind::Enum => "enum",
        _ => "class",
    }
}

/// Global declarations for a name context: the current file's (possibly
/// unsaved) ones first, then the index.
fn declarations(file: &File, first: &str) -> Vec<SymbolEntry> {
    let mut out = Vec::new();
    if let Some(model) = file.db.file_model(file.path) {
        for c in &model.classes {
            if c.name.contains(DUMMY) {
                continue;
            }
            out.push(SymbolEntry {
                kind: match c.kind {
                    ClassKind::Class => SymbolKind::Class,
                    ClassKind::Interface => SymbolKind::Interface,
                    ClassKind::Trait => SymbolKind::Trait,
                    ClassKind::Enum => SymbolKind::Enum,
                },
                fqn: c.fqn.clone(),
                scope: SymbolScope::Project,
                deprecated: c.deprecated,
            });
        }
        for f in &model.functions {
            out.push(SymbolEntry {
                kind: SymbolKind::Function,
                fqn: f.fqn.clone(),
                scope: SymbolScope::Project,
                deprecated: f.deprecated,
            });
        }
        for c in &model.constants {
            out.push(SymbolEntry {
                kind: SymbolKind::Constant,
                fqn: c.fqn.clone(),
                scope: SymbolScope::Project,
                deprecated: false,
            });
        }
    }
    out.retain(|e| {
        first.is_empty()
            || e.name()
                .get(..first.len())
                .is_some_and(|h| h.eq_ignore_ascii_case(first))
    });
    // Declarations of this file first; index entries not already listed
    // (a set instead of a scan per entry: thousands of project symbols).
    let mut listed: rustc_hash::FxHashSet<(SymbolKind, String)> = out
        .iter()
        .map(|o| (o.kind, o.fqn.to_ascii_lowercase()))
        .collect();
    for e in file.db.source().symbols(first, SYMBOL_LIMIT) {
        if listed.insert((e.kind, e.fqn.to_ascii_lowercase())) {
            out.push(e);
        }
    }
    out.retain(|e| !excluded(&e.fqn, file.options));
    out
}

const ATTRIBUTE_CLASS: u64 = 1;
const ATTRIBUTE_FUNCTION: u64 = 2;
const ATTRIBUTE_METHOD: u64 = 4;
const ATTRIBUTE_PROPERTY: u64 = 8;
const ATTRIBUTE_CONSTANT: u64 = 16;
const ATTRIBUTE_PARAMETER: u64 = 32;
const ATTRIBUTE_ALL: u64 = 63;

fn attribute_site(file: &File) -> Option<u64> {
    let token = significant_token_at(file.root, TextSize::new((file.offset + 1) as u32))?;
    let group = token
        .parent_ancestors()
        .find(|node| kind_of(node) == Some(N::AttributeGroup))?;
    let target = group.parent()?;
    match kind_of(&target)? {
        N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass => {
            Some(ATTRIBUTE_CLASS)
        }
        N::FunctionDecl | N::Closure | N::ArrowFunction => Some(ATTRIBUTE_FUNCTION),
        N::MethodDecl => Some(ATTRIBUTE_METHOD),
        N::PropertyDecl => Some(ATTRIBUTE_PROPERTY),
        N::ConstDecl | N::ClassConstDecl | N::EnumCase => Some(ATTRIBUTE_CONSTANT),
        N::Param => Some(ATTRIBUTE_PARAMETER),
        _ => None,
    }
}

/// Only literal target masks and builtin `Attribute::TARGET_*` constants are
/// deterministic; unknown expressions leave the target unrestricted.
fn attribute_target_flags(text: &str, names: &NameContext) -> Option<u64> {
    let text = text.trim();
    if let Ok(mask) = text.parse::<u64>() {
        return (mask <= 127).then_some(mask);
    }
    let mut mask = 0;
    let parts: Vec<_> = text.split('|').collect();
    if parts.len() > 8 {
        return None;
    }
    for part in parts {
        let (owner, constant) = part.trim().split_once("::")?;
        if !names
            .resolve_class_name(owner.trim())
            .eq_ignore_ascii_case("Attribute")
        {
            return None;
        }
        mask |= match constant.trim() {
            "TARGET_CLASS" => ATTRIBUTE_CLASS,
            "TARGET_FUNCTION" => ATTRIBUTE_FUNCTION,
            "TARGET_METHOD" => ATTRIBUTE_METHOD,
            "TARGET_PROPERTY" => ATTRIBUTE_PROPERTY,
            "TARGET_CLASS_CONSTANT" => ATTRIBUTE_CONSTANT,
            "TARGET_PARAMETER" => ATTRIBUTE_PARAMETER,
            "TARGET_ALL" => ATTRIBUTE_ALL,
            "IS_REPEATABLE" => 64,
            _ => return None,
        };
    }
    Some(mask)
}

/// A known class is an attribute only if its declaration bears the builtin
/// `#[Attribute]` marker (possibly imported under an alias).
fn attribute_class(file: &File, fqn: &str, site: Option<u64>) -> bool {
    let Some(class) = file
        .db
        .class(fqn)
        .filter(|class| class.kind == ClassKind::Class)
    else {
        return false;
    };
    let Some(parse) = file.db.parse(&class.location.path) else {
        return false;
    };
    let root = parse.syntax_node();
    let Some(decl) = root
        .covering_element(class.location.range)
        .ancestors()
        .find_map(ast::ClassLike::cast)
    else {
        return false;
    };
    let names = NameContext::at(&root, decl.syntax().text_range().start());
    for marker in decl.attributes().flat_map(|group| group.attributes()) {
        let Some(name) = marker.name() else {
            continue;
        };
        if !names
            .resolve_class_name(&super::names::compact_text(name.syntax()))
            .eq_ignore_ascii_case("Attribute")
        {
            continue;
        }
        let flags = marker.args().and_then(|args| {
            args.args()
                .find(|arg| {
                    arg.name()
                        .is_none_or(|name| name.name().eq_ignore_ascii_case("flags"))
                })
                .and_then(|arg| arg.value())
                .and_then(|value| {
                    attribute_target_flags(&super::names::compact_text(value.syntax()), &names)
                })
        });
        // No arguments means PHP's default TARGET_ALL. An unrecognized mask
        // cannot safely exclude the class from this target.
        return site.is_none_or(|target| flags.unwrap_or(ATTRIBUTE_ALL) & target != 0);
    }
    false
}

fn attribute_aliases(file: &File, word: &Word, out: &mut PhpCompletion) {
    let site = attribute_site(file);
    let typed = word.ident.to_ascii_lowercase();
    for (alias, fqn) in &file.unit.names.classes {
        if !matches_prefix(alias, &typed)
            || excluded(fqn, file.options)
            || !attribute_class(file, fqn, site)
        {
            continue;
        }
        let mut candidate = item(alias, CompletionKind::Class, fqn.clone(), alias.clone());
        candidate.priority = 5;
        out.push(candidate, None);
    }
}

fn wants(role: Names, kind: SymbolKind) -> bool {
    use SymbolKind as S;
    match role {
        Names::Expression { .. } => true,
        Names::New => kind == S::Class,
        Names::Extends { interface: false } => kind == S::Class,
        Names::Extends { interface: true } | Names::Implements => kind == S::Interface,
        Names::Instanceof | Names::Type | Names::PropertyType => {
            kind.is_class_like() && kind != S::Trait
        }
        Names::Attribute | Names::Catch => kind == S::Class,
        Names::TraitUse => kind == S::Trait,
        Names::Use(UseRole::Class) => kind.is_class_like(),
        Names::Use(UseRole::Function) => kind == S::Function,
        Names::Use(UseRole::Constant) => kind == S::Constant,
        Names::Namespace | Names::ClassBody { .. } => false,
    }
}

fn scope_priority(scope: SymbolScope) -> u8 {
    match scope {
        SymbolScope::Project => 25,
        SymbolScope::Runtime => 32,
        SymbolScope::Library => 36,
    }
}

fn names_completion(
    file: &File,
    role: Names,
    word: &Word,
    token: &PhpSyntaxToken,
    out: &mut PhpCompletion,
) {
    let names = &file.unit.names;
    // Keywords.
    if word.qualifier.is_none() {
        match role {
            Names::Expression { statement } => {
                if statement {
                    keyword_items(STATEMENT_KEYWORDS, out, 45);
                }
                keyword_items(EXPRESSION_KEYWORDS, out, 46);
                if !statement {
                    let prev = prev_significant_tokens(token);
                    if prev.is_some_and(|k| {
                        matches!(k, T::Variable | T::RParen | T::RBracket | T::String)
                    }) {
                        keyword_items(AFTER_EXPRESSION_KEYWORDS, out, 44);
                    }
                }
                if file.unit.class.is_some() {
                    keyword_items(&["self", "static", "parent"], out, 44);
                }
                named_argument_items(file, out);
                variable_completion(file, false, word.ident, out);
            }
            Names::Type => keyword_items(TYPE_KEYWORDS, out, 20),
            Names::PropertyType => {
                keyword_items(TYPE_KEYWORDS, out, 22);
                keyword_items(
                    &[
                        "function", "static", "readonly", "const", "abstract", "final",
                    ],
                    out,
                    20,
                );
            }
            Names::ClassBody { is_enum } => {
                keyword_items(CLASS_BODY_KEYWORDS, out, 20);
                if is_enum {
                    keyword_items(&["case"], out, 19);
                }
                if let Some(prev) = prev_significant_tokens(token) {
                    if matches!(
                        prev,
                        T::Public | T::Protected | T::Private | T::Static | T::Readonly | T::Var
                    ) {
                        keyword_items(TYPE_KEYWORDS, out, 22);
                    } else {
                        return;
                    }
                } else {
                    return;
                }
            }
            Names::Use(UseRole::Class) => {
                if token
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|g| g.ancestors().all(|a| kind_of(&a) != Some(N::GroupUse)))
                {
                    keyword_items(&["function", "const"], out, 20);
                }
            }
            Names::New => keyword_items(&["class", "static", "self", "parent"], out, 40),
            _ => {}
        }
        if matches!(role, Names::Expression { statement: false })
            && token.parent_ancestors().any(|a| {
                matches!(
                    kind_of(&a),
                    Some(N::ClassDecl | N::InterfaceDecl | N::EnumDecl)
                )
            })
            && !in_body(token)
        {
            keyword_items(DECLARATION_KEYWORDS, out, 10);
        }
    }
    if matches!(role, Names::Namespace) || word.qualifier.is_some() {
        qualified_completion(file, role, word, out);
        return;
    }
    if matches!(role, Names::ClassBody { .. }) {
        types_for_class_body(file, word, out);
        return;
    }
    if matches!(role, Names::Use(_)) {
        // Unqualified in a `use`: top-level namespaces and global names.
        qualified_completion(file, role, word, out);
        return;
    }
    if role == Names::Attribute {
        attribute_aliases(file, word, out);
    }
    let first: String = word.ident.chars().take(1).collect();
    let decls = declarations(file, &first);
    let lower = word.ident.to_lowercase();
    let first_tier = |e: &SymbolEntry| {
        e.scope != SymbolScope::Library
            || e.namespace().eq_ignore_ascii_case(&names.namespace)
            || names
                .classes
                .values()
                .chain(names.functions.values())
                .chain(names.constants.values())
                .any(|v| v.eq_ignore_ascii_case(&e.fqn))
    };
    let wide = role == Names::Attribute
        || file.options.second_press
        || (!word.ident.is_empty()
            && !decls.iter().any(|e| {
                wants(role, e.kind)
                    && e.kind.is_class_like()
                    && first_tier(e)
                    && matches_prefix(e.name(), &lower)
            }));
    if !wide && decls.iter().any(|e| !first_tier(e)) {
        out.more_on_second_press = true;
    }
    let lookup_ctor = decls.iter().filter(|e| wants(role, e.kind)).count() <= 40;
    let site = (role == Names::Attribute)
        .then(|| attribute_site(file))
        .flatten();
    let mut attribute_candidates = 0;
    for e in &decls {
        if !wants(role, e.kind) || (!wide && !first_tier(e)) {
            continue;
        }
        if !word.ident.is_empty() && !matches_prefix(e.name(), &lower) {
            continue;
        }
        if role == Names::Attribute {
            attribute_candidates += 1;
            if attribute_candidates > 512 {
                break;
            }
            if e.kind != SymbolKind::Class || !attribute_class(file, &e.fqn, site) {
                continue;
            }
            if names.classes.iter().any(|(alias, fqn)| {
                alias != &e.name().to_ascii_lowercase() && fqn.eq_ignore_ascii_case(&e.fqn)
            }) {
                continue;
            }
        }
        let deprecated = if e.deprecated { " (deprecated)" } else { "" };
        match e.kind {
            SymbolKind::Function => {
                let (insert, import) = function_reference(file, &e.fqn, false);
                let mut it = item(
                    e.name(),
                    CompletionKind::Function,
                    format!("{}{deprecated}", e.namespace()),
                    format!("{insert}()"),
                );
                it.priority = scope_priority(e.scope) + 8;
                out.push(it, import.map(|i| ("use function".into(), i)));
            }
            SymbolKind::Constant => {
                let (insert, import) = function_reference(file, &e.fqn, true);
                let mut it = item(
                    e.name(),
                    CompletionKind::Constant,
                    format!("{}{deprecated}", e.namespace()),
                    insert,
                );
                it.priority = scope_priority(e.scope) + 10;
                out.push(it, import.map(|i| ("use const".into(), i)));
            }
            _ => {
                let (mut insert, import) = class_reference(file, &e.fqn);
                let mut caret = None;
                if role == Names::New {
                    let has_params = lookup_ctor
                        && file
                            .db
                            .class(&e.fqn)
                            .and_then(|c| {
                                file.db
                                    .member(&c.self_type(), MemberKind::Method, "__construct")
                            })
                            .and_then(|m| m.method)
                            .is_some_and(|m| !m.params.is_empty());
                    insert.push_str("()");
                    if has_params || !lookup_ctor {
                        caret = Some(insert.len() - 1);
                    }
                }
                let ns = e.namespace();
                let mut it = item(
                    e.name(),
                    CompletionKind::Class,
                    format!(
                        "{}{}{deprecated}",
                        if ns.is_empty() {
                            class_kind_detail(e.kind)
                        } else {
                            ns
                        },
                        ""
                    ),
                    insert,
                );
                it.caret_offset = caret;
                it.priority = scope_priority(e.scope);
                if role == Names::Catch
                    && (e.name().ends_with("Exception") || e.name().ends_with("Error"))
                {
                    it.priority -= 10;
                }
                out.push(it, import.map(|i| ("use".into(), i)));
            }
        }
    }
}

fn in_body(token: &PhpSyntaxToken) -> bool {
    token
        .parent_ancestors()
        .any(|a| matches!(kind_of(&a), Some(N::MemberList | N::Block)))
}

fn prev_significant_tokens(token: &PhpSyntaxToken) -> Option<T> {
    let mut t = token.prev_token();
    while let Some(x) = t {
        if !x.kind().is_trivia() {
            return x.kind().token();
        }
        t = x.prev_token();
    }
    None
}

/// Property types after a modifier in a class body.
fn types_for_class_body(file: &File, word: &Word, out: &mut PhpCompletion) {
    if out.items.iter().all(|i| i.label != "int") {
        return;
    }
    let first: String = word.ident.chars().take(1).collect();
    for e in declarations(file, &first) {
        if !wants(Names::Type, e.kind)
            || e.scope == SymbolScope::Library && !file.options.second_press
        {
            continue;
        }
        let (insert, import) = class_reference(file, &e.fqn);
        let mut it = item(
            e.name(),
            CompletionKind::Class,
            e.namespace().to_string(),
            insert,
        );
        it.priority = scope_priority(e.scope);
        out.push(it, import.map(|i| ("use".into(), i)));
    }
}

/// `A\B\|`, `\A|`, `namespace A\|`, `use A\B\|`: the declarations and
/// sub-namespaces of the typed namespace.
fn qualified_completion(file: &File, role: Names, word: &Word, out: &mut PhpCompletion) {
    let names = &file.unit.names;
    let absolute = matches!(role, Names::Use(_) | Names::Namespace);
    let namespace = match word.qualifier {
        None => String::new(),
        Some(q) if absolute || q.starts_with('\\') => q.trim_start_matches('\\').to_string(),
        Some(q) => {
            if let Some(rest) = q.strip_prefix("namespace\\") {
                format!("{}\\{rest}", names.namespace)
                    .trim_start_matches('\\')
                    .to_string()
            } else {
                names.resolve_class_name(q)
            }
        }
    };
    let lower_ns = namespace.to_ascii_lowercase();
    let site = (role == Names::Attribute)
        .then(|| attribute_site(file))
        .flatten();
    let mut subspaces: Vec<String> = Vec::new();
    let mut attribute_candidates = 0;
    let entries = if role == Names::Attribute {
        declarations(file, "")
    } else {
        file.db.source().symbols("", usize::MAX)
    };
    for e in entries {
        if excluded(&e.fqn, file.options) {
            continue;
        }
        if role == Names::Namespace && e.scope != SymbolScope::Project {
            continue;
        }
        let fqn_lower = e.fqn.to_ascii_lowercase();
        let inside = if lower_ns.is_empty() {
            true
        } else {
            fqn_lower.starts_with(&lower_ns) && fqn_lower[lower_ns.len()..].starts_with('\\')
        };
        if !inside {
            continue;
        }
        if role == Names::Attribute {
            if e.kind != SymbolKind::Class {
                continue;
            }
            attribute_candidates += 1;
            if attribute_candidates > 512 {
                break;
            }
            if !attribute_class(file, &e.fqn, site) {
                continue;
            }
        }
        let rest = if lower_ns.is_empty() {
            &e.fqn[..]
        } else {
            &e.fqn[lower_ns.len() + 1..]
        };
        if let Some((segment, _)) = rest.split_once('\\') {
            if !subspaces.iter().any(|s| s.eq_ignore_ascii_case(segment)) {
                subspaces.push(segment.to_string());
            }
            continue;
        }
        if role == Names::Namespace
            || !wants(role, e.kind) && !matches!(role, Names::Expression { .. })
        {
            continue;
        }
        if lower_ns.is_empty() && !matches!(role, Names::Use(_)) {
            continue;
        }
        let (kind, insert) = match e.kind {
            SymbolKind::Function => (CompletionKind::Function, format!("{rest}()")),
            SymbolKind::Constant => (CompletionKind::Constant, rest.to_string()),
            _ if role == Names::New => (CompletionKind::Class, format!("{rest}()")),
            _ => (CompletionKind::Class, rest.to_string()),
        };
        let insert = if matches!(role, Names::Use(_)) {
            rest.to_string()
        } else {
            insert
        };
        let mut it = item(rest, kind, e.namespace().to_string(), insert);
        it.priority = scope_priority(e.scope);
        out.push(it, None);
    }
    subspaces.sort();
    for s in subspaces {
        let mut it = item(&s, CompletionKind::Module, "namespace".into(), s.clone());
        it.priority = 20;
        out.push(it, None);
    }
}

// ----- named arguments ------------------------------------------------------------------

fn named_argument_items(file: &File, out: &mut PhpCompletion) {
    let offset = TextSize::new(file.offset as u32);
    let Some((call, _, _)) = call_at(file.root, offset) else {
        return;
    };
    // Only at an argument's start: `f(|`, `f($a, |`.
    let before = prev_significant_offset(file.root, offset);
    if !matches!(before, Some(T::LParen | T::Comma)) {
        return;
    }
    let Some(callee) = callee_of(file.db, file.unit, &call) else {
        return;
    };
    for p in &callee.params {
        if p.variadic || p.name.is_empty() {
            continue;
        }
        let label = format!("{}:", p.name);
        let mut it = item(
            &label,
            CompletionKind::Parameter,
            short_type(&p.ty, &file.unit.names),
            format!("{}: ", p.name),
        );
        it.priority = 4;
        out.push(it, None);
    }
}

fn prev_significant_offset(root: &PhpSyntaxNode, offset: TextSize) -> Option<T> {
    let token = significant_token_at(root, offset + TextSize::new(1))?;
    prev_significant_tokens(&token)
}

// ----- doc comments ------------------------------------------------------------------------

const DOC_TAGS: &[&str] = &[
    "param",
    "return",
    "var",
    "throws",
    "property",
    "property-read",
    "property-write",
    "method",
    "mixin",
    "template",
    "template-covariant",
    "template-contravariant",
    "extends",
    "implements",
    "use",
    "deprecated",
    "see",
    "link",
    "since",
    "author",
    "version",
    "inheritDoc",
    "internal",
    "api",
    "todo",
    "example",
    "noinspection",
    "psalm-param",
    "psalm-return",
    "psalm-var",
    "phpstan-param",
    "phpstan-return",
    "phpstan-var",
    "phpstan-type",
    "psalm-type",
    "final",
    "readonly",
    "pure",
    "immutable",
    "uses",
    "used-by",
    "global",
    "license",
    "copyright",
    "package",
    "subpackage",
    "category",
    "abstract",
    "static",
    "source",
    "filesource",
    "ignore",
    "generated",
    "experimental",
    // Psalm / PHPStan.
    "psalm-suppress",
    "psalm-assert",
    "psalm-assert-if-true",
    "psalm-assert-if-false",
    "psalm-template",
    "psalm-template-covariant",
    "psalm-import-type",
    "psalm-immutable",
    "psalm-pure",
    "psalm-mutation-free",
    "psalm-external-mutation-free",
    "psalm-readonly",
    "psalm-internal",
    "psalm-consistent-constructor",
    "psalm-param-out",
    "psalm-self-out",
    "psalm-this-out",
    "psalm-if-this-is",
    "psalm-require-extends",
    "psalm-require-implements",
    "psalm-seal-properties",
    "psalm-no-seal-properties",
    "psalm-method",
    "psalm-property",
    "psalm-property-read",
    "psalm-property-write",
    "psalm-trace",
    "psalm-ignore-nullable-return",
    "psalm-ignore-falsable-return",
    "phpstan-ignore",
    "phpstan-ignore-line",
    "phpstan-ignore-next-line",
    "phpstan-assert",
    "phpstan-assert-if-true",
    "phpstan-assert-if-false",
    "phpstan-template",
    "phpstan-template-covariant",
    "phpstan-template-contravariant",
    "phpstan-import-type",
    "phpstan-extends",
    "phpstan-implements",
    "phpstan-use",
    "phpstan-method",
    "phpstan-property",
    "phpstan-property-read",
    "phpstan-property-write",
    "phpstan-param-out",
    "phpstan-self-out",
    "phpstan-this-out",
    "phpstan-pure",
    "phpstan-impure",
    "phpstan-immutable",
    "phpstan-readonly",
    "phpstan-consistent-constructor",
    "phpstan-require-extends",
    "phpstan-require-implements",
    "phpstan-sealed",
    "phpstan-internal",
    // PHPUnit / testing frameworks.
    "test",
    "testdox",
    "testWith",
    "dataProvider",
    "depends",
    "group",
    "covers",
    "coversNothing",
    "coversDefaultClass",
    "before",
    "after",
    "beforeClass",
    "afterClass",
    "requires",
    "runInSeparateProcess",
    "runTestsInSeparateProcesses",
    "preserveGlobalState",
    "backupGlobals",
    "backupStaticAttributes",
    "doesNotPerformAssertions",
    "small",
    "medium",
    "large",
    "ticket",
    "codeCoverageIgnore",
    "codeCoverageIgnoreStart",
    "codeCoverageIgnoreEnd",
    // Tooling and frameworks.
    "SuppressWarnings",
    "phpcsSuppress",
    "no-named-arguments",
    "serial",
];
const TYPE_TAGS: &[&str] = &[
    "param",
    "return",
    "var",
    "throws",
    "property",
    "property-read",
    "property-write",
    "method",
    "mixin",
    "extends",
    "implements",
    "use",
    "see",
    "template",
    "psalm-param",
    "psalm-return",
    "psalm-var",
    "phpstan-param",
    "phpstan-return",
    "phpstan-var",
    "phpstan-param-out",
    "phpstan-assert",
    "phpstan-assert-if-true",
    "phpstan-assert-if-false",
    "phpstan-extends",
    "phpstan-implements",
    "phpstan-use",
    "phpstan-method",
    "phpstan-property",
    "phpstan-self-out",
    "psalm-param-out",
    "psalm-assert",
    "psalm-assert-if-true",
    "psalm-assert-if-false",
    "psalm-method",
    "psalm-property",
    "psalm-self-out",
    "psalm-require-extends",
    "psalm-require-implements",
    "phpstan-require-extends",
    "phpstan-require-implements",
    "uses",
];

fn doc_completion(
    db: &PhpDb,
    path: &Path,
    text: &str,
    offset: usize,
    doc: &rustphp_syntax::php::PhpToken,
    options: &CompletionOptions,
    out: &mut PhpCompletion,
) {
    let doc_start = usize::from(doc.range.start());
    let line_start = text[..offset]
        .rfind('\n')
        .map_or(0, |i| i + 1)
        .max(doc_start);
    let line = &text[line_start..offset];
    let word = word_at(text, offset);
    // `@ta|`, `@psalm-su|` (tag names may contain `-`).
    let tag_start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '-' || *c == '_')
        .last()
        .map_or(offset, |(i, _)| i);
    if text[..tag_start].ends_with('@') && !word.dollar {
        out.prefix_start = TextSize::new(tag_start as u32);
        for tag in DOC_TAGS {
            let mut it = item(
                tag,
                CompletionKind::Keyword,
                "PHPDoc tag".into(),
                (*tag).into(),
            );
            it.priority = 20;
            out.push(it, None);
        }
        filter(out, &text[tag_start..offset], false);
        return;
    }
    let trimmed = line.trim_start_matches(|c: char| c.is_whitespace() || c == '*' || c == '/');
    let Some(rest) = trimmed.strip_prefix('@') else {
        return;
    };
    let tag: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '-')
        .collect();
    if !TYPE_TAGS.contains(&tag.as_str()) {
        return;
    }
    let after = &rest[tag.len()..];
    // `@param Type $|`: the documented function's parameters.
    if word.dollar {
        let after_doc = &text[usize::from(doc.range.end()).min(text.len())..];
        let params = documented_params(after_doc);
        for p in params {
            let label = format!("${p}");
            let mut it = item(
                &label,
                CompletionKind::Parameter,
                "parameter".into(),
                label.clone(),
            );
            it.priority = 5;
            out.push(it, None);
        }
        filter(out, word.ident, true);
        return;
    }
    // Only the type part (the first word after the tag).
    let typed = after.trim_start();
    if typed.contains(char::is_whitespace)
        || after.is_empty()
        || !after.starts_with(char::is_whitespace)
    {
        return;
    }
    // Analyse the code (not the doc) for the name context.
    db.set_overlay(path, text);
    let Some(parse) = db.parse(path) else {
        return;
    };
    let root = parse.syntax_node();
    let unit = unit_at(db, path, &root, doc.range.end());
    let file = File {
        db,
        path,
        root: &root,
        unit: &unit,
        offset,
        options,
    };
    if word.qualifier.is_some() {
        qualified_completion(&file, Names::Type, &word, out);
    } else {
        keyword_items(TYPE_KEYWORDS, out, 20);
        keyword_items(
            &[
                "list",
                "non-empty-string",
                "positive-int",
                "class-string",
                "array-key",
                "scalar",
                "numeric",
                "resource",
            ],
            out,
            22,
        );
        let first: String = word.ident.chars().take(1).collect();
        let lower = word.ident.to_lowercase();
        for e in declarations(&file, &first) {
            if !e.kind.is_class_like()
                || (e.scope == SymbolScope::Library
                    && !options.second_press
                    && word.ident.len() < 2)
                || (!word.ident.is_empty() && !matches_prefix(e.name(), &lower))
            {
                continue;
            }
            let (insert, import) = class_reference(&file, &e.fqn);
            let mut it = item(
                e.name(),
                CompletionKind::Class,
                e.namespace().to_string(),
                insert,
            );
            it.priority = scope_priority(e.scope);
            out.push(it, import.map(|i| ("use".into(), i)));
        }
    }
    filter(out, word.ident, false);
}

/// `$names` of the first parameter list after a doc comment.
fn documented_params(after_doc: &str) -> Vec<String> {
    let Some(open) = after_doc.find('(') else {
        return Vec::new();
    };
    if after_doc[..open].contains(['{', ';']) {
        return Vec::new();
    }
    let mut depth = 0;
    let mut out = Vec::new();
    let bytes = after_doc.as_bytes();
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            b'$' if depth == 1 => {
                let name: String = after_doc[i + 1..]
                    .chars()
                    .take_while(|c| is_ident(*c))
                    .collect();
                if !name.is_empty() {
                    out.push(name);
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

// ----- array keys --------------------------------------------------------------------------

fn array_key_completion(
    db: &PhpDb,
    path: &Path,
    text: &str,
    offset: usize,
    string: &rustphp_syntax::php::PhpToken,
    tokens: &[rustphp_syntax::php::PhpToken],
    out: &mut PhpCompletion,
) {
    let start = usize::from(string.range.start());
    let quote = text[start..].chars().next();
    if !matches!(quote, Some('\'' | '"')) {
        return;
    }
    let index = tokens
        .iter()
        .position(|t| t.range.start() == string.range.start());
    let Some(bracket) = index.and_then(|i| tokens[..i].iter().rev().find(|t| !t.kind.is_trivia()))
    else {
        return;
    };
    if bracket.kind != T::LBracket {
        return;
    }
    let bracket_at = usize::from(bracket.range.start());
    let line_end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
    let probe = format!("{}[0];\n{}", &text[..bracket_at], &text[line_end..]);
    db.set_overlay(path, &probe);
    let Some(ty) =
        super::query::type_at(db, path, TextSize::new(bracket_at.saturating_sub(1) as u32))
    else {
        return;
    };
    out.prefix_start = TextSize::new((start + 1) as u32);
    let typed = &text[start + 1..offset];
    for t in ty.members() {
        let t = if let PhpType::Collection(facts) = t {
            facts.array.as_ref()
        } else {
            t
        };
        if let PhpType::Shape(fields) = t {
            for (key, value, optional) in fields {
                let mut it = item(
                    key,
                    CompletionKind::Property,
                    format!("{}{value}", if *optional { "optional " } else { "" }),
                    key.clone(),
                );
                it.priority = 5;
                out.push(it, None);
            }
        }
    }
    filter(out, typed, false);
}

fn static_shape_key(item: &ast::ArrayItem) -> Option<String> {
    let raw = item.key()?.syntax().text().to_string();
    let inner = raw
        .strip_prefix('\'')
        .and_then(|text| text.strip_suffix('\''))
        .or_else(|| {
            raw.strip_prefix('"')
                .and_then(|text| text.strip_suffix('"'))
        })?;
    (!inner.chars().any(|ch| matches!(ch, '\\' | '\n' | '\r'))).then(|| inner.to_string())
}

/// Only a directly supplied array literal can inherit a declaration's
/// `#[ArrayShape]`; an unresolved callee/attribute never contributes keys.
fn literal_attribute_shape(
    file: &File,
    array: &PhpSyntaxNode,
) -> Option<Vec<(String, PhpType, bool)>> {
    let parent = array.parent()?;
    let (declared, attribute) = match kind_of(&parent)? {
        N::Arg => {
            let (call, index, named) = call_at(file.root, TextSize::new(file.offset as u32))?;
            let callee = callee_of(file.db, file.unit, &call)?;
            let param = active_param(&callee.params, index, named.as_deref())?;
            let attribute = super::meta::array_shape_at(file.db, &callee.location?, Some(param))?;
            (callee.params[param].ty.clone(), attribute)
        }
        N::AssignExpr => {
            if parent.children().nth(1)?.text_range() != array.text_range() {
                return None;
            }
            let target = parent.first_child()?;
            if !matches!(
                kind_of(&target),
                Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch)
            ) {
                return None;
            }
            let receiver = target.first_child()?;
            let name = target
                .children()
                .filter(|child| matches!(kind_of(child), Some(N::Identifier | N::Variable)))
                .last()
                .and_then(|child| ast::significant_tokens(&child).next())?
                .text()
                .trim_start_matches('$')
                .to_string();
            let receiver_ty = if kind_of(&target) == Some(N::StaticPropertyFetch) {
                static_receiver(file.unit, &receiver)?
            } else {
                file.unit.types.type_of(&receiver)?.without_null()
            };
            let member = file.db.member(&receiver_ty, MemberKind::Property, &name)?;
            let attribute = super::meta::array_shape_at(file.db, &member.location, None)?;
            (member.ty, attribute)
        }
        _ => return None,
    };
    match super::meta::refine_array_shape(declared, Some(attribute)) {
        PhpType::Collection(facts) => match *facts.array {
            PhpType::Shape(fields) => Some(fields),
            _ => None,
        },
        PhpType::Shape(fields) => Some(fields),
        _ => None,
    }
}

/// Key proposals use the attribute's literal fields, excluding keys already
/// supplied; values reuse smart completion with that field's resolved type.
fn array_shape_literal_completion(
    file: &File,
    token: &PhpSyntaxToken,
    word: &Word,
    out: &mut PhpCompletion,
) -> bool {
    let Some(array_node) = token
        .parent_ancestors()
        .find(|node| kind_of(node) == Some(N::ArrayExpr))
    else {
        return false;
    };
    let Some(array) = ast::ArrayExpr::cast(array_node.clone()) else {
        return false;
    };
    let Some(current_item) = token
        .parent_ancestors()
        .find_map(ast::ArrayItem::cast)
        .filter(|item| item.syntax().parent().as_ref() == Some(&array_node))
    else {
        return false;
    };
    let Some(fields) = literal_attribute_shape(file, &array_node) else {
        return false;
    };
    if let Some(key) = current_item.key() {
        let key_range = key.syntax().text_range();
        if key_range.contains_inclusive(TextSize::new(file.offset as u32)) {
            let Some(quote) = key.syntax().text().to_string().chars().next() else {
                return false;
            };
            if !matches!(quote, '\'' | '"') {
                return false;
            }
            out.prefix_start = key_range.start() + TextSize::new(1);
            let mut already = Vec::new();
            for other in array
                .items()
                .filter(|other| other.syntax() != current_item.syntax())
            {
                let Some(existing) = static_shape_key(&other) else {
                    return false;
                };
                already.push(existing);
            }
            for (name, ty, optional) in &fields {
                if already.iter().any(|existing| existing == name) {
                    continue;
                }
                let mut candidate = item(
                    name,
                    CompletionKind::Property,
                    format!("{}{ty}", if *optional { "optional " } else { "" }),
                    name.clone(),
                );
                candidate.priority = 5;
                out.push(candidate, None);
            }
            let start = usize::from(out.prefix_start);
            let source = file.root.text().to_string();
            let typed = source.get(start..file.offset).unwrap_or("");
            filter(out, typed, false);
            return true;
        }
        if key.syntax().text_range().end() < TextSize::new(file.offset as u32)
            && current_item.value().is_some_and(|value| {
                value
                    .syntax()
                    .text_range()
                    .contains_inclusive(TextSize::new(file.offset as u32))
            })
        {
            if matches!(
                token.kind().token(),
                Some(T::ConstantEncapsedString | T::EncapsedAndWhitespace)
            ) {
                return false;
            }
            if let Some((_, ty, _)) = fields.iter().find(|(name, _, _)| {
                static_shape_key(&current_item).as_deref() == Some(name.as_str())
            }) {
                smart_completion(file, ty, word, out);
                filter(out, word.ident, word.dollar);
                return true;
            }
        }
        return false;
    }
    // An unquoted empty item (`[|]`) has no key yet; never treat an
    // existing positional value as a missing key.
    if !current_item.value().is_some_and(|value| {
        value
            .syntax()
            .text()
            .to_string()
            .trim_end()
            .ends_with(DUMMY)
    }) {
        return false;
    }
    let mut already = Vec::new();
    for other in array
        .items()
        .filter(|other| other.syntax() != current_item.syntax())
    {
        let Some(existing) = static_shape_key(&other) else {
            return false;
        };
        already.push(existing);
    }
    for (name, ty, optional) in fields {
        if already.iter().any(|existing| existing == &name)
            || !matches_prefix(&name, &word.ident.to_ascii_lowercase())
        {
            continue;
        }
        let label = format!("'{name}' =>");
        let mut candidate = item(
            &label,
            CompletionKind::Property,
            format!("{}{ty}", if optional { "optional " } else { "" }),
            format!("'{name}' => "),
        );
        candidate.priority = 5;
        out.push(candidate, None);
    }
    true
}

// ----- smart completion ----------------------------------------------------------------------

fn comparison_type(ty: &PhpType) -> PhpType {
    match ty {
        PhpType::IntLiteral(_) | PhpType::IntRange { .. } => PhpType::Int,
        PhpType::FloatLiteral(_) => PhpType::Float,
        PhpType::StringLiteral(_) | PhpType::NonEmptyString | PhpType::NonFalsyString => {
            PhpType::String
        }
        PhpType::True | PhpType::False => PhpType::Bool,
        PhpType::Union(items) => PhpType::union(items.iter().map(comparison_type)),
        _ => ty.clone(),
    }
}

/// The type expected at the caret: the parameter of the enclosing call
/// argument, a function return or typed-property assignment, or the known
/// type on the other side of a comparison.
fn expected_type(file: &File, token: &PhpSyntaxToken) -> Option<PhpType> {
    let offset = TextSize::new(file.offset as u32);
    let expr = token.parent()?;
    // The expression the dummy is the whole of.
    let mut node = expr.clone();
    while let Some(p) = node.parent() {
        if matches!(kind_of(&p), Some(N::ConstFetch | N::Name | N::Variable)) {
            node = p;
        } else {
            break;
        }
    }
    let parent = node.parent()?;
    match kind_of(&parent)? {
        N::Arg | N::ArgList => {
            let (call, index, named) = call_at(file.root, offset)?;
            let callee: Callee = callee_of(file.db, file.unit, &call)?;
            let i = active_param(&callee.params, index, named.as_deref())?;
            let p = &callee.params[i];
            let ty = if p.variadic {
                match &p.ty {
                    PhpType::Array { value, .. } => (**value).clone(),
                    t => t.clone(),
                }
            } else {
                p.ty.clone()
            };
            ty.is_known().then_some(ty)
        }
        N::ReturnStmt => {
            let func = parent
                .ancestors()
                .find_map(<rustphp_syntax::php::ast::FunctionLike as rustphp_syntax::php::ast::PhpAstNode>::cast)?;
            let rt = func.return_type()?;
            let ty = super::model::declared_type(&rt, &file.unit.names);
            let ty = match (ty, &file.unit.class) {
                (PhpType::Static | PhpType::SelfType, Some(c)) => c.self_type(),
                (t, _) => t,
            };
            (ty.is_known() && ty != PhpType::Void).then_some(ty)
        }
        N::BinaryExpr => {
            let comparison = parent
                .children_with_tokens()
                .filter_map(|part| part.into_token())
                .any(|part| {
                    matches!(
                        part.kind().token(),
                        Some(
                            T::IsEqual
                                | T::IsNotEqual
                                | T::IsIdentical
                                | T::IsNotIdentical
                                | T::Lt
                                | T::Gt
                                | T::IsSmallerOrEqual
                                | T::IsGreaterOrEqual
                                | T::Spaceship
                        )
                    )
                });
            if !comparison {
                return None;
            }
            let mut operands = parent.children();
            let lhs = operands.next()?;
            let rhs = operands.next()?;
            let inside = |operand: &PhpSyntaxNode| {
                operand.text_range().start() <= node.text_range().start()
                    && node.text_range().end() <= operand.text_range().end()
            };
            let opposite = if inside(&rhs) {
                lhs
            } else if inside(&lhs) {
                rhs
            } else {
                return None;
            };
            Some(
                file.unit
                    .types
                    .type_of(&opposite)
                    .filter(|ty| ty.is_known() && !matches!(ty, PhpType::Void | PhpType::Never))
                    .map(comparison_type)
                    .unwrap_or(PhpType::Mixed),
            )
        }
        N::AssignExpr => {
            let target = parent.first_child()?;
            if target.text_range() == node.text_range() {
                return None;
            }
            match kind_of(&target)? {
                N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch => {
                    let receiver = target.first_child()?;
                    let name = target
                        .children()
                        .filter(|c| matches!(kind_of(c), Some(N::Identifier | N::Variable)))
                        .last()
                        .and_then(|c| {
                            rustphp_syntax::php::ast::significant_tokens(&c)
                                .next()
                                .map(|t| t.text().trim_start_matches('$').to_string())
                        })?;
                    let rty = if kind_of(&target) == Some(N::StaticPropertyFetch) {
                        static_receiver(file.unit, &receiver)?
                    } else {
                        file.unit.types.type_of(&receiver)?.without_null()
                    };
                    let m = file.db.member(&rty, MemberKind::Property, &name)?;
                    m.ty.is_known().then_some(m.ty)
                }
                _ => file
                    .unit
                    .types
                    .type_of(&target)
                    .filter(|t| t.is_known())
                    .cloned(),
            }
        }
        _ => None,
    }
}

/// Whether a value of type `value` may be passed where `expected` is.
pub fn assignable(db: &PhpDb, value: &PhpType, expected: &PhpType) -> bool {
    use PhpType as P;
    if value.contains_dependent() || expected.contains_dependent() {
        let context = super::types::DependentContext::default();
        let resolved_value = db.evaluate_dependent_type(value, &context);
        let resolved_expected = db.evaluate_dependent_type(expected, &context);
        if &resolved_value != value || &resolved_expected != expected {
            return assignable(db, &resolved_value, &resolved_expected);
        }
        if matches!(value, P::Dependent(_)) || matches!(expected, P::Dependent(_)) {
            return false;
        }
    }
    if value.collection_view().is_some() && expected.collection_view().is_some() {
        return super::types::collection_compatible(value, expected, |v, t| {
            Some(assignable(db, v, t))
        }) == Some(true);
    }
    if let Some(relation) = db.enum_case_compatible(value, expected) {
        return relation;
    }
    if let Some(relation) = super::types::scalar_compatible(value, expected) {
        return relation;
    }
    if matches!(value, P::AnonymousClass(_)) || matches!(expected, P::AnonymousClass(_)) {
        return db.generic_compatible(value, expected) == Some(true);
    }
    if !value.is_known() || expected.is_mixed() {
        return false;
    }
    if let P::Union(items) = value {
        let non_null: Vec<&PhpType> = items.iter().filter(|t| **t != P::Null).collect();
        return !non_null.is_empty() && non_null.iter().all(|t| assignable(db, t, expected));
    }
    if let P::Union(items) = expected {
        return items.iter().any(|e| assignable(db, value, e));
    }
    if let P::Intersection(items) = expected {
        return items.iter().all(|e| assignable(db, value, e));
    }
    if let P::ObjectShape(required) = expected {
        let structural = value.object_fields();
        return required.iter().all(|(name, ty, optional)| {
            if !optional
                && structural
                    .iter()
                    .any(|(key, _, absent)| key == name && *absent)
            {
                return false;
            }
            match db.member(value, MemberKind::Property, name) {
                Some(field) => assignable(db, &field.ty, ty),
                None => *optional,
            }
        });
    }
    if let P::Intersection(items) = value {
        if items.iter().any(|item| matches!(item, P::ObjectShape(_))) {
            return items.iter().any(|item| assignable(db, item, expected));
        }
    }
    match (value, expected) {
        (P::CallableSignature(value), P::CallableSignature(expected)) => {
            super::types::callable_compatible(value, expected, |v, e| {
                if v.is_mixed() || matches!(v, P::Template(_)) || matches!(e, P::Template(_)) {
                    None
                } else {
                    Some(assignable(db, v, e))
                }
            }) == Some(true)
        }
        (P::CallableSignature(_), P::Callable) => true,
        (P::CallableSignature(signature), P::Named { fqn, .. }) => {
            signature.is_closure && fqn.eq_ignore_ascii_case("Closure")
        }
        (P::CallableSignature(signature), P::Object) => signature.is_closure,
        (_, P::CallableSignature(_)) => false,
        (P::ObjectShape(_), P::Object) => true,
        (P::Named { fqn: v, .. }, P::Named { fqn: e, .. }) => {
            v.eq_ignore_ascii_case(e) || db.is_subclass(v, e)
        }
        (P::Named { fqn, .. }, P::Callable) => {
            fqn.eq_ignore_ascii_case("Closure")
                || db.member(value, MemberKind::Method, "__invoke").is_some()
        }
        (P::Named { .. }, P::Object) => true,
        (P::Named { fqn, .. }, P::Iterable { .. }) => db.is_subclass(fqn, "Traversable"),
        (P::Int, P::Float) => true,
        (P::True | P::False, P::Bool) => true,
        (P::Shape(fields), P::Shape(required)) => required.iter().all(|(key, wanted, optional)| {
            match fields.iter().find(|(name, _, _)| name == key) {
                Some((_, actual, absent)) => {
                    (*optional || !*absent) && (wanted.is_mixed() || assignable(db, actual, wanted))
                }
                None => *optional,
            }
        }),
        (
            P::Array { .. } | P::Shape(_),
            P::Array {
                key: expected_key,
                value: expected_value,
            }
            | P::Iterable {
                key: expected_key,
                value: expected_value,
            },
        ) => {
            let (actual_key, actual_value) = value.iteration();
            (expected_key.is_mixed() || assignable(db, &actual_key, expected_key))
                && (expected_value.is_mixed() || assignable(db, &actual_value, expected_value))
        }
        (
            P::String | P::StringLiteral(_) | P::NonEmptyString | P::NonFalsyString,
            P::ClassString(_),
        )
        | (P::ClassString(_), P::String) => true,
        _ => std::mem::discriminant(value) == std::mem::discriminant(expected),
    }
}

fn smart_completion(file: &File, expected: &PhpType, word: &Word, out: &mut PhpCompletion) {
    let db = file.db;
    let names = &file.unit.names;
    out.prefix_start = TextSize::new(word.replace as u32);
    // Variables.
    for (name, ty) in scope_variables(file) {
        if assignable(db, &ty, expected) {
            let label = format!("${name}");
            let mut it = item(
                &label,
                CompletionKind::Variable,
                short_type(&ty, names),
                label.clone(),
            );
            it.priority = 5;
            out.push(it, None);
        }
    }
    // `$this->property` / `$this->method()`.
    if let Some(class) = &file.unit.class {
        if scope_variables(file).iter().any(|(n, _)| n == "this") {
            for m in db.members(&class.self_type()) {
                if m.is_static || !assignable(db, &m.ty, expected) {
                    continue;
                }
                match m.kind {
                    MemberKind::Property => {
                        let label = format!("$this->{}", m.name);
                        let mut it = item(
                            &label,
                            CompletionKind::Property,
                            short_type(&m.ty, names),
                            label.clone(),
                        );
                        it.priority = 8;
                        out.push(it, None);
                    }
                    MemberKind::Method if !m.name.starts_with("__") => {
                        let has_params = m.method.as_ref().is_some_and(|x| !x.params.is_empty());
                        let label = format!("$this->{}()", m.name);
                        let mut it = item(
                            &label,
                            CompletionKind::Method,
                            short_type(&m.ty, names),
                            label.clone(),
                        );
                        if has_params {
                            it.caret_offset = Some(label.len() - 1);
                        }
                        it.priority = 9;
                        out.push(it, None);
                    }
                    _ => {}
                }
            }
        }
    }
    // Global functions with a known return type compatible with this slot.
    smart_function_completion(file, expected, word, out);
    for t in expected.members() {
        match t {
            PhpType::Named { fqn, .. } => {
                // `new` for the class and its subclasses; enum cases.
                let mut queue = vec![fqn.clone()];
                let mut seen: Vec<String> = Vec::new();
                while let Some(c) = queue.pop() {
                    if seen.len() > 40 || seen.iter().any(|s| s.eq_ignore_ascii_case(&c)) {
                        continue;
                    }
                    seen.push(c.clone());
                    queue.extend(db.source().direct_subtypes(&c));
                }
                for c in seen {
                    let Some(info) = db.class(&c) else { continue };
                    let (reference, import) = class_reference(file, &info.fqn);
                    let import = import.map(|i| ("use".to_string(), i));
                    match info.kind {
                        ClassKind::Enum => {
                            for case in info.constants.iter().filter(|k| k.is_case) {
                                let label = format!("{}::{}", info.name, case.name);
                                let mut it = item(
                                    &label,
                                    CompletionKind::Constant,
                                    "enum case".into(),
                                    format!("{reference}::{}", case.name),
                                );
                                it.priority = 6;
                                out.push(it, import.clone());
                            }
                        }
                        ClassKind::Class if !info.is_abstract => {
                            let has_params = db
                                .member(&info.self_type(), MemberKind::Method, "__construct")
                                .and_then(|m| m.method)
                                .is_some_and(|m| !m.params.is_empty());
                            let label = format!("new {}", info.name);
                            let insert = format!("new {reference}()");
                            let mut it = item(
                                &label,
                                CompletionKind::Class,
                                info.fqn
                                    .rsplit_once('\\')
                                    .map_or("", |(n, _)| n)
                                    .to_string(),
                                insert.clone(),
                            );
                            if has_params {
                                it.caret_offset = Some(insert.len() - 1);
                            }
                            it.priority = 10;
                            out.push(it, import.clone());
                        }
                        _ => {}
                    }
                    // Class constants of the expected type.
                    for k in info.constants.iter().filter(|k| !k.is_case) {
                        if assignable(db, &k.ty, expected) {
                            let label = format!("{}::{}", info.name, k.name);
                            let mut it = item(
                                &label,
                                CompletionKind::Constant,
                                short_type(&k.ty, names),
                                format!("{reference}::{}", k.name),
                            );
                            it.priority = 12;
                            out.push(it, import.clone());
                        }
                    }
                }
                if fqn.eq_ignore_ascii_case("Closure") {
                    closure_items(out);
                }
            }
            PhpType::Callable | PhpType::CallableSignature(_) => closure_items(out),
            PhpType::Bool => keyword_items(&["true", "false"], out, 15),
            PhpType::True => keyword_items(&["true"], out, 15),
            PhpType::False => keyword_items(&["false"], out, 15),
            PhpType::Null => keyword_items(&["null"], out, 15),
            PhpType::Int => keyword_items(&["0"], out, 15),
            PhpType::IntLiteral(value) => {
                let literal = if *value == i64::MIN {
                    if file.options.php_version >= (7, 0) {
                        "\\PHP_INT_MIN".into()
                    } else {
                        "(-\\PHP_INT_MAX - 1)".into()
                    }
                } else {
                    value.to_string()
                };
                keyword_items(&[literal.as_str()], out, 15);
            }
            PhpType::IntRange { min, max } => {
                let value = min.or(*max).unwrap_or(0);
                let literal = if value == i64::MIN {
                    if file.options.php_version >= (7, 0) {
                        "\\PHP_INT_MIN".into()
                    } else {
                        "(-\\PHP_INT_MAX - 1)".into()
                    }
                } else {
                    value.to_string()
                };
                keyword_items(&[literal.as_str()], out, 15);
            }
            PhpType::StringLiteral(_) => {
                let literal = t.to_string();
                keyword_items(&[literal.as_str()], out, 15);
            }
            PhpType::NonEmptyString | PhpType::NonFalsyString => {
                keyword_items(&["'text'"], out, 15)
            }
            PhpType::EnumCase { fqn, case } => {
                let literal = format!("\\{fqn}::{case}");
                keyword_items(&[literal.as_str()], out, 15);
            }
            PhpType::Float => keyword_items(&["0.0"], out, 15),
            PhpType::String => keyword_items(&["''"], out, 15),
            PhpType::Collection(facts) if facts.min_len > 0 => {}
            PhpType::Collection(_)
            | PhpType::Array { .. }
            | PhpType::Shape(_)
            | PhpType::Iterable { .. } => {
                let mut it = item("[]", CompletionKind::Keyword, "array".into(), "[]".into());
                it.caret_offset = Some(1);
                it.priority = 15;
                out.push(it, None);
            }
            _ => {}
        }
    }
}

fn smart_function_completion(
    file: &File,
    expected: &PhpType,
    word: &Word,
    out: &mut PhpCompletion,
) {
    if word.dollar || word.qualifier.is_some() {
        return;
    }
    let names = &file.unit.names;
    let current_function = significant_token_at(file.root, TextSize::new(file.offset as u32))
        .and_then(|token| {
            token
                .parent_ancestors()
                .find(|node| kind_of(node) == Some(N::FunctionDecl))
        })
        .and_then(|declaration| {
            declaration
                .children()
                .find(|child| kind_of(child) == Some(N::Identifier))
        })
        .map(|name| name.text_range());
    let first: String = word.ident.chars().take(1).collect();
    let prefix = word.ident.to_ascii_lowercase();
    let mut candidates = 0;
    for symbol in declarations(file, &first) {
        if symbol.kind != SymbolKind::Function
            || !matches_prefix(symbol.name(), &prefix)
            || symbol.scope == SymbolScope::Library
                && !file.options.second_press
                && !symbol.namespace().eq_ignore_ascii_case(&names.namespace)
                && !names
                    .functions
                    .values()
                    .any(|fqn| fqn.eq_ignore_ascii_case(&symbol.fqn))
        {
            continue;
        }
        candidates += 1;
        if candidates > 512 {
            break;
        }
        let Some(function) = file.db.function(&symbol.fqn) else {
            continue;
        };
        if function.location.path.as_path() == file.path
            && current_function == Some(function.location.range)
        {
            continue;
        }
        if function.return_type.is_nullable() && !expected.is_nullable()
            || !assignable(file.db, &function.return_type, expected)
        {
            continue;
        }
        let imported_alias = names
            .functions
            .iter()
            .filter(|(_, fqn)| fqn.eq_ignore_ascii_case(&symbol.fqn))
            .map(|(alias, _)| alias.as_str())
            .min();
        let (mut reference, import) = imported_alias.map_or_else(
            || function_reference(file, &symbol.fqn, false),
            |alias| (alias.to_string(), None),
        );
        if symbol.namespace().is_empty()
            && !names.namespace.is_empty()
            && reference == symbol.name()
            && file
                .db
                .function(&format!("{}\\{}", names.namespace, symbol.name()))
                .is_some()
        {
            reference.insert(0, '\\');
        }
        let label = format!("{}()", imported_alias.unwrap_or(symbol.name()));
        let insert = format!("{reference}()");
        let mut it = item(
            &label,
            CompletionKind::Function,
            short_type(&function.return_type, names),
            insert.clone(),
        );
        if !function.params.is_empty() {
            it.caret_offset = Some(insert.len() - 1);
        }
        it.priority = scope_priority(symbol.scope).saturating_sub(18);
        out.push(it, import.map(|fqn| ("use function".into(), fqn)));
    }
}

fn closure_items(out: &mut PhpCompletion) {
    let mut it = item(
        "fn() =>",
        CompletionKind::Keyword,
        "arrow function".into(),
        "fn() => ".into(),
    );
    it.priority = 14;
    out.push(it, None);
    let mut it = item(
        "function () {}",
        CompletionKind::Keyword,
        "closure".into(),
        "function () {}".into(),
    );
    it.caret_offset = Some("function () {".len());
    it.priority = 14;
    out.push(it, None);
}

// ----- imports ----------------------------------------------------------------------------

/// The edit adding `use <fqn>;` (`kind`: `use`, `use function`, `use const`)
/// for the namespace at `offset` of `text`, sorted among the existing
/// imports; `None` when the name is already imported.
pub fn use_edit(text: &str, offset: usize, kind: &str, fqn: &str) -> Option<(TextRange, String)> {
    let parse = rustphp_syntax::php::parse(text);
    let root = parse.syntax_node();
    let offset = TextSize::new(offset.min(text.len()) as u32);
    let fqn = fqn.trim_start_matches('\\');
    // The statement list the import goes into: a braced namespace's block,
    // else the file (an unbraced namespace's statements follow it).
    let mut scope_start = TextSize::new(0);
    let mut scope_end = TextSize::of(text);
    let mut after: Option<TextSize> = None;
    let mut indent = String::new();
    let mut list = root.clone();
    for ns in root
        .children()
        .filter(|c| kind_of(c) == Some(N::NamespaceDecl))
    {
        let range = ns.text_range();
        let braced = ns.children().find(|c| kind_of(c) == Some(N::Block));
        match braced {
            Some(block) if range.contains_inclusive(offset) => {
                scope_start = block.text_range().start() + TextSize::new(1);
                scope_end = block.text_range().end();
                after = Some(scope_start);
                indent = "    ".into();
                list = block;
            }
            None if range.start() <= offset => {
                scope_start = range.end();
                after = Some(range.end());
            }
            _ => {}
        }
    }
    // Next namespace (unbraced) ends this one's scope.
    if after.is_some() && indent.is_empty() {
        if let Some(next) = root
            .children()
            .filter(|c| kind_of(c) == Some(N::NamespaceDecl))
            .map(|c| c.text_range().start())
            .find(|s| *s > scope_start)
        {
            scope_end = next;
        }
    }
    let mut uses: Vec<(TextRange, String, String)> = Vec::new();
    for u in list
        .children()
        .filter(|c| kind_of(c) == Some(N::UseDecl))
        .filter(|c| c.text_range().start() >= scope_start && c.text_range().end() <= scope_end)
    {
        let words: Vec<String> = rustphp_syntax::php::ast::significant_tokens(&u)
            .map(|t| t.text().to_string())
            .collect();
        let decl_kind = match words.get(1).map(|w| w.to_ascii_lowercase()).as_deref() {
            Some("function") => "use function",
            Some("const") => "use const",
            _ => "use",
        };
        for clause in u.descendants().filter(|c| kind_of(c) == Some(N::UseClause)) {
            let name = clause
                .children()
                .find(|c| kind_of(c) == Some(N::Name))
                .and_then(|n| {
                    rustphp_syntax::php::ast::significant_tokens(&n)
                        .next()
                        .map(|t| t.text().trim_start_matches('\\').to_string())
                })
                .unwrap_or_default();
            let full = match clause
                .parent()
                .and_then(|p| p.ancestors().find(|a| kind_of(a) == Some(N::GroupUse)))
            {
                Some(group) => {
                    let prefix = group
                        .children()
                        .find(|c| kind_of(c) == Some(N::Name))
                        .and_then(|n| {
                            rustphp_syntax::php::ast::significant_tokens(&n)
                                .next()
                                .map(|t| {
                                    t.text()
                                        .trim_start_matches('\\')
                                        .trim_end_matches('\\')
                                        .to_string()
                                })
                        })
                        .unwrap_or_default();
                    format!("{prefix}\\{name}")
                }
                None => name,
            };
            let same = if decl_kind == "use const" {
                full == fqn
            } else {
                full.eq_ignore_ascii_case(fqn)
            };
            if same && decl_kind == kind {
                return None;
            }
            uses.push((u.text_range(), decl_kind.to_string(), full));
        }
    }
    let statement = format!("{kind} {fqn};");
    let order = |k: &str| match k {
        "use" => 0,
        "use function" => 1,
        _ => 2,
    };
    if !uses.is_empty() {
        // Before the first import that sorts after the new one, else after the last.
        let key = (order(kind), fqn.to_ascii_lowercase());
        if let Some((range, ..)) = uses
            .iter()
            .find(|(_, k, name)| (order(k), name.to_ascii_lowercase()) > key)
        {
            return Some((
                TextRange::empty(range.start()),
                format!("{statement}\n{indent}"),
            ));
        }
        let last = uses.iter().map(|(r, ..)| r.end()).max().unwrap();
        return Some((TextRange::empty(last), format!("\n{indent}{statement}")));
    }
    if let Some(at) = after {
        if indent.is_empty() {
            return Some((TextRange::empty(at), format!("\n\n{statement}")));
        }
        return Some((TextRange::empty(at), format!("\n{indent}{statement}\n")));
    }
    // No namespace: after the opening tag and any `declare(...)`.
    let mut at: Option<TextSize> = None;
    let mut declared = false;
    for c in root.children_with_tokens() {
        if let Some(t) = c.as_token() {
            if t.kind().token() == Some(T::OpenTag) && at.is_none() {
                at = Some(t.text_range().end());
            }
            continue;
        }
        let Some(n) = c.as_node() else { continue };
        if kind_of(n) == Some(N::DeclareStmt) {
            at = Some(n.text_range().end());
            declared = true;
            continue;
        }
        if at.is_some() {
            break;
        }
    }
    let at = at.or_else(|| {
        text.find("<?php")
            .map(|i| TextSize::new((i + "<?php".len()) as u32))
    })?;
    let text_before = &text[..usize::from(at)];
    Some((
        TextRange::empty(at),
        if declared {
            format!("\n\n{statement}")
        } else if text_before.ends_with('\n') {
            format!("{statement}\n")
        } else {
            format!("\n{statement}\n")
        },
    ))
}

#[cfg(test)]
mod tests;
