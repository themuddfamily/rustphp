//! Symbols and their occurrences across the workspace: the base of Rename,
//! Inline, Move and Change Signature. Candidates are found textually and
//! confirmed through the semantic model (`resolve_at`), so only references
//! to the same declaration are returned.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{resolve_at, MemberKind, PhpType, Resolved};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::syntax::{kind, parent_kind, scope_of, sig_tokens, tkind};
use super::PhpWorkspace;
#[path = "potential_references.rs"]
mod potential;
#[cfg(test)]
#[path = "potential_references_tests.rs"]
mod potential_tests;
pub use potential::{
    potential_references, PotentialOccurrence, PotentialReason, PotentialReferences,
};

/// What a refactoring operates on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Symbol {
    /// A local variable or parameter: its file, the scope nodes sharing it
    /// (the function plus closures capturing it with `use`) and its name
    /// without `$`. `param_of` is the callable when it is a parameter.
    Variable {
        path: PathBuf,
        scopes: Vec<TextRange>,
        name: String,
        param_of: Option<Box<Symbol>>,
    },
    Class {
        fqn: String,
    },
    Function {
        fqn: String,
    },
    Constant {
        fqn: String,
    },
    /// A method, property or class constant / enum case, in the classes of
    /// `family` (lower-case FQNs: the declaring class and, for hierarchy
    /// renames, the classes overriding or overridden by it).
    Member {
        kind: MemberKind,
        name: String,
        declaring: String,
        family: BTreeSet<String>,
    },
    Namespace {
        name: String,
    },
}

impl Symbol {
    /// The name as declared (without `$` / namespace).
    pub fn name(&self) -> String {
        match self {
            Symbol::Variable { name, .. } => name.clone(),
            Symbol::Class { fqn } | Symbol::Function { fqn } | Symbol::Constant { fqn } => {
                fqn.rsplit('\\').next().unwrap_or(fqn).to_string()
            }
            Symbol::Member { name, .. } => name.clone(),
            Symbol::Namespace { name } => name.clone(),
        }
    }

    /// "class", "method", … for dialogs.
    pub fn describe(&self) -> &'static str {
        match self {
            Symbol::Variable {
                param_of: Some(_), ..
            } => "parameter",
            Symbol::Variable { .. } => "variable",
            Symbol::Class { .. } => "class",
            Symbol::Function { .. } => "function",
            Symbol::Constant { .. } => "constant",
            Symbol::Member {
                kind: MemberKind::Method,
                ..
            } => "method",
            Symbol::Member {
                kind: MemberKind::Property,
                ..
            } => "property",
            Symbol::Member {
                kind: MemberKind::Constant,
                ..
            } => "class constant",
            Symbol::Member {
                kind: MemberKind::EnumCase,
                ..
            } => "enum case",
            Symbol::Namespace { .. } => "namespace",
        }
    }
}

/// How an occurrence is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OccurrenceKind {
    /// The declaration's name.
    Declaration,
    /// A code reference (the range covers only the name part to replace).
    Reference,
    /// A `use` import clause.
    Import,
    /// A named argument `name:` (parameters).
    NamedArgument,
    /// In a PHPDoc comment.
    Doc,
    /// In a string literal.
    String,
    /// A whole-word match in a plain (non-PHPDoc) comment: the "Search for
    /// text occurrences" option.
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub path: PathBuf,
    /// The text to replace (the name only; `$` included for variables and
    /// property declarations / static properties).
    pub range: TextRange,
    pub kind: OccurrenceKind,
}

fn class_like(n: &PhpSyntaxNode) -> bool {
    matches!(
        kind(n),
        Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
    )
}

/// The fully qualified name of the class declared by `decl`.
fn declared_fqn(root: &PhpSyntaxNode, decl: &PhpSyntaxNode) -> Option<String> {
    let name = super::syntax::decl_name(decl)?;
    let ctx = NameContext::at(root, decl.text_range().start());
    Some(if ctx.namespace.is_empty() {
        name.text().to_string()
    } else {
        format!("{}\\{}", ctx.namespace, name.text())
    })
}

/// The scopes sharing variable `name` declared in `scope`: closures with
/// `use ($name)` inside it (recursively), after walking out of closures that
/// capture it.
fn variable_scopes(scope: &PhpSyntaxNode, name: &str) -> Vec<TextRange> {
    let dollar = format!("${name}");
    let captures = |closure: &PhpSyntaxNode| {
        closure
            .children()
            .filter(|c| kind(c) == Some(N::ClosureUseList))
            .flat_map(|l| l.children())
            .any(|u| sig_tokens(&u).any(|t| t.text() == dollar))
    };
    let mut top = scope.clone();
    while kind(&top) == Some(N::Closure) && captures(&top) {
        match top.parent().map(|p| scope_of(&p)) {
            Some(outer) => top = outer,
            None => break,
        }
    }
    let mut out = vec![top.text_range()];
    let mut stack = vec![top];
    while let Some(s) = stack.pop() {
        for closure in s.descendants().filter(|d| kind(d) == Some(N::Closure)) {
            let Some(parent) = closure.parent() else {
                continue;
            };
            if scope_of(&parent) == s && captures(&closure) {
                out.push(closure.text_range());
                stack.push(closure);
            }
        }
    }
    out
}

/// The callable a parameter belongs to.
fn param_callable(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    param: &PhpSyntaxNode,
    hierarchy: bool,
) -> Option<Symbol> {
    let callable = param.parent()?.parent()?;
    match kind(&callable)? {
        N::FunctionDecl => {
            let name = super::syntax::decl_name(&callable)?;
            symbol_at(ws, path, name.text_range().start(), hierarchy)
                .filter(|s| matches!(s, Symbol::Function { .. }))
        }
        N::MethodDecl => {
            let name = super::syntax::decl_name(&callable)?;
            let _ = root;
            symbol_at(ws, path, name.text_range().start(), hierarchy)
        }
        _ => None,
    }
}

/// The symbol at `offset` of `path`. `hierarchy`: members include the
/// classes that override or are overridden by the declaration.
pub fn symbol_at(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    hierarchy: bool,
) -> Option<Symbol> {
    let parse = ws.db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    let parent = token.parent()?;
    // Namespace names.
    if kind(&parent) == Some(N::Name)
        && parent
            .parent()
            .is_some_and(|p| kind(&p) == Some(N::NamespaceDecl))
    {
        return Some(Symbol::Namespace {
            name: token.text().trim_start_matches('\\').to_string(),
        });
    }
    // Group-use clause names: prefix + name.
    if let Some(fqn) = group_use_fqn(&token) {
        return Some(Symbol::Class { fqn });
    }
    // Global constants `const X = 1;`.
    if kind(&parent) == Some(N::Identifier)
        && parent
            .parent()
            .is_some_and(|p| kind(&p) == Some(N::ConstItem))
        && parent
            .parent()
            .and_then(|p| p.parent())
            .is_some_and(|d| kind(&d) == Some(N::ConstDecl))
    {
        let ctx = NameContext::at(&root, offset);
        let fqn = if ctx.namespace.is_empty() {
            token.text().to_string()
        } else {
            format!("{}\\{}", ctx.namespace, token.text())
        };
        return Some(Symbol::Constant { fqn });
    }
    // Variables (including parameters, catch / closure-use variables).
    if tkind(&token) == T::Variable
        && !matches!(kind(&parent), Some(N::PropertyItem))
        && !(kind(&parent) == Some(N::Param) && is_promoted(&parent))
        && super::syntax::is_variable_use(&token)
        && token.text() != "$this"
    {
        let name = token.text().trim_start_matches('$').to_string();
        let scope = scope_of(&parent);
        let param = scope
            .children()
            .filter(|c| kind(c) == Some(N::ParamList))
            .flat_map(|l| l.children())
            .find(|p| sig_tokens(p).any(|t| tkind(&t) == T::Variable && t.text() == token.text()));
        let param_of = param
            .and_then(|p| param_callable(ws, path, &root, &p, hierarchy))
            .map(Box::new);
        return Some(Symbol::Variable {
            path: path.to_path_buf(),
            scopes: variable_scopes(&scope, &name),
            name,
            param_of,
        });
    }
    let resolved = resolve_at(ws.db, path, offset)?;
    Some(match resolved {
        Resolved::Class { fqn, class } => {
            if class
                .as_ref()
                .is_some_and(|class| class.anonymous_id().is_some())
            {
                return None;
            }
            Symbol::Class { fqn }
        }
        Resolved::Function { fqn, .. } => Symbol::Function { fqn },
        Resolved::Constant { fqn, .. } => Symbol::Constant { fqn },
        Resolved::Member(m) => {
            let declaring = m.class.fqn.clone();
            let family = if hierarchy {
                member_family(ws, &declaring, m.kind, &m.name)
            } else {
                BTreeSet::from([declaring.to_ascii_lowercase()])
            };
            Symbol::Member {
                kind: m.kind,
                name: m.name.clone(),
                declaring,
                family,
            }
        }
        Resolved::Variable { .. } => return None,
    })
}

fn is_promoted(param: &PhpSyntaxNode) -> bool {
    param.children().any(|c| kind(&c) == Some(N::ModifierList))
}

fn group_use_fqn(token: &PhpSyntaxToken) -> Option<String> {
    let name = token.parent().filter(|p| kind(p) == Some(N::Name))?;
    let clause = name.parent().filter(|p| kind(p) == Some(N::UseClause))?;
    let group = clause
        .parent()
        .filter(|p| kind(p) == Some(N::UseClauseList))?
        .parent()
        .filter(|p| kind(p) == Some(N::GroupUse))?;
    let prefix = group.children().find(|c| kind(c) == Some(N::Name))?;
    let prefix: String = sig_tokens(&prefix).map(|t| t.text().to_string()).collect();
    Some(format!(
        "{}\\{}",
        prefix.trim_start_matches('\\'),
        token.text().trim_start_matches('\\')
    ))
}

/// Every project class (lower-case FQN → declared FQN).
pub(crate) fn project_classes(ws: &PhpWorkspace) -> Vec<String> {
    let mut out = Vec::new();
    for path in ws.files {
        if let Some(model) = ws.db.file_model(path) {
            out.extend(
                model
                    .classes
                    .iter()
                    .chain(&model.anonymous_classes)
                    .map(|c| c.fqn.clone()),
            );
        }
    }
    out
}

/// The classes sharing a member through inheritance: the top-most
/// declarations above `declaring` and every project class below them.
pub(crate) fn member_family(
    ws: &PhpWorkspace,
    declaring: &str,
    kind: MemberKind,
    name: &str,
) -> BTreeSet<String> {
    let declares = |fqn: &str| {
        ws.db.class(fqn).is_some_and(|c| match kind {
            MemberKind::Method => c.methods.iter().any(|m| m.name.eq_ignore_ascii_case(name)),
            MemberKind::Property => c.properties.iter().any(|p| p.name == name),
            MemberKind::Constant | MemberKind::EnumCase => {
                c.constants.iter().any(|k| k.name == name)
            }
        })
    };
    let mut roots: Vec<String> = ws
        .db
        .hierarchy(&PhpType::named(declaring))
        .iter()
        .map(|(c, _)| c.fqn.clone())
        .filter(|f| declares(f))
        .collect();
    if roots.is_empty() {
        roots.push(declaring.to_string());
    }
    let mut family: BTreeSet<String> = roots.iter().map(|r| r.to_ascii_lowercase()).collect();
    for class in project_classes(ws) {
        if roots.iter().any(|r| ws.db.is_subclass(&class, r)) {
            family.insert(class.to_ascii_lowercase());
        }
    }
    family.insert(declaring.to_ascii_lowercase());
    family
}

/// Options for [`occurrences`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Search {
    /// PHPDoc references to classes.
    pub docs: bool,
    /// String literals holding an FQN or a callable method name.
    pub strings: bool,
    /// Whole-word occurrences in plain `//`, `#` and `/* */` comments.
    pub text: bool,
}

/// Every occurrence of a symbol in the workspace.
pub fn occurrences(ws: &PhpWorkspace, symbol: &Symbol, search: Search) -> Vec<Occurrence> {
    let mut out = Vec::new();
    let files: Vec<PathBuf> = match symbol {
        Symbol::Variable { path, .. } => vec![path.clone()],
        _ => ws.files.to_vec(),
    };
    for path in files {
        let Some(text) = ws.text(&path) else { continue };
        let needle = match symbol {
            Symbol::Namespace { name } => name
                .rsplit('\\')
                .next()
                .unwrap_or(name)
                .to_ascii_lowercase(),
            _ => symbol.name().to_ascii_lowercase(),
        };
        if !text.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        let Some(parse) = ws.db.parse(&path) else {
            continue;
        };
        let root = parse.syntax_node();
        file_occurrences(ws, &path, &text, &root, symbol, search, &mut out);
    }
    if let Symbol::Variable {
        param_of: Some(callable),
        name,
        ..
    } = symbol
    {
        named_arguments(ws, callable, name, &mut out);
    }
    out.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
    out.dedup();
    out
}

#[allow(clippy::too_many_arguments)]
fn file_occurrences(
    ws: &PhpWorkspace,
    path: &Path,
    text: &str,
    root: &PhpSyntaxNode,
    symbol: &Symbol,
    search: Search,
    out: &mut Vec<Occurrence>,
) {
    let mut queries = potential::Queries::new(ws.db, path, root);
    let push = |out: &mut Vec<Occurrence>, range: TextRange, kind: OccurrenceKind| {
        out.push(Occurrence {
            path: path.to_path_buf(),
            range,
            kind,
        })
    };
    match symbol {
        Symbol::Variable { scopes, name, .. } => {
            let dollar = format!("${name}");
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                if tkind(&token) != T::Variable
                    || token.text() != dollar
                    || !super::syntax::is_variable_use(&token)
                {
                    continue;
                }
                let Some(parent) = token.parent() else {
                    continue;
                };
                if kind(&parent) == Some(N::Param) && is_promoted(&parent) {
                    // A promoted parameter is also a property: the variable
                    // part is still renamed with the parameter.
                }
                let scope = scope_of(&parent);
                // Closure-use variables belong to the closure's parent scope too.
                let in_scope = scopes.contains(&scope.text_range())
                    || parent_kind(&token) == Some(N::ClosureUse)
                        && scope
                            .parent()
                            .is_some_and(|p| scopes.contains(&scope_of(&p).text_range()));
                if in_scope {
                    let kind = if kind(&parent) == Some(N::Param) {
                        OccurrenceKind::Declaration
                    } else {
                        OccurrenceKind::Reference
                    };
                    push(out, token.text_range(), kind);
                }
            }
            // `compact('name')`.
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                if tkind(&token) == T::ConstantEncapsedString
                    && &token.text()[1..token.text().len().saturating_sub(1)] == name
                    && in_compact(&token)
                    && scopes.contains(&scope_of(&token.parent().unwrap()).text_range())
                {
                    let r = token.text_range();
                    push(
                        out,
                        TextRange::new(r.start() + TextSize::from(1), r.end() - TextSize::from(1)),
                        OccurrenceKind::String,
                    );
                }
            }
        }
        Symbol::Class { fqn } => {
            let short = fqn.rsplit('\\').next().unwrap_or(fqn);
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                let k = tkind(&token);
                if !matches!(k, T::String | T::NameQualified | T::NameFullyQualified) {
                    continue;
                }
                let last = token.text().rsplit('\\').next().unwrap_or("");
                if !last.eq_ignore_ascii_case(short) {
                    continue;
                }
                let Some(parent) = token.parent() else {
                    continue;
                };
                let tr = token.text_range();
                let name_range = TextRange::new(tr.end() - TextSize::of(last), tr.end());
                match kind(&parent) {
                    Some(N::Identifier) => {
                        let Some(decl) = parent.parent() else {
                            continue;
                        };
                        if class_like(&decl)
                            && declared_fqn(root, &decl)
                                .is_some_and(|f| f.eq_ignore_ascii_case(fqn))
                        {
                            push(out, name_range, OccurrenceKind::Declaration);
                        }
                    }
                    Some(N::Name) => {
                        let in_namespace_decl = parent
                            .parent()
                            .is_some_and(|p| kind(&p) == Some(N::NamespaceDecl));
                        if in_namespace_decl {
                            continue;
                        }
                        let resolved = group_use_fqn(&token).or_else(|| {
                            match resolve_at(ws.db, path, tr.start()) {
                                Some(Resolved::Class { fqn, .. }) => Some(fqn),
                                _ => None,
                            }
                        });
                        if resolved.is_some_and(|r| r.eq_ignore_ascii_case(fqn)) {
                            let import = parent
                                .parent()
                                .is_some_and(|p| kind(&p) == Some(N::UseClause));
                            push(
                                out,
                                name_range,
                                if import {
                                    OccurrenceKind::Import
                                } else {
                                    OccurrenceKind::Reference
                                },
                            );
                        }
                    }
                    _ => {}
                }
            }
            if search.docs {
                doc_class_occurrences(path, text, root, fqn, out);
            }
            if search.strings {
                string_occurrences(path, root, fqn, out);
            }
        }
        Symbol::Function { fqn } | Symbol::Constant { fqn } => {
            let is_function = matches!(symbol, Symbol::Function { .. });
            let short = fqn.rsplit('\\').next().unwrap_or(fqn);
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                if !matches!(
                    tkind(&token),
                    T::String | T::NameQualified | T::NameFullyQualified
                ) {
                    continue;
                }
                let last = token.text().rsplit('\\').next().unwrap_or("");
                let same = if is_function {
                    last.eq_ignore_ascii_case(short)
                } else {
                    last == short
                };
                if !same {
                    continue;
                }
                let Some(parent) = token.parent() else {
                    continue;
                };
                let tr = token.text_range();
                let name_range = TextRange::new(tr.end() - TextSize::of(last), tr.end());
                match kind(&parent) {
                    Some(N::Identifier) => {
                        let Some(decl) = parent.parent() else {
                            continue;
                        };
                        let declared = match kind(&decl) {
                            Some(N::FunctionDecl) if is_function => true,
                            Some(N::ConstItem) if !is_function => decl
                                .parent()
                                .is_some_and(|d| kind(&d) == Some(N::ConstDecl)),
                            _ => false,
                        };
                        if declared {
                            let ctx = NameContext::at(root, tr.start());
                            let declared_fqn = if ctx.namespace.is_empty() {
                                short.to_string()
                            } else {
                                format!("{}\\{short}", ctx.namespace)
                            };
                            if declared_fqn.eq_ignore_ascii_case(fqn) {
                                push(out, name_range, OccurrenceKind::Declaration);
                            }
                        }
                    }
                    Some(N::Name) => {
                        let clause = parent.parent().filter(|p| kind(p) == Some(N::UseClause));
                        if let Some(clause) = clause {
                            // `use function A\f;` / `use const A\X;`
                            let decl = clause.ancestors().find(|a| kind(a) == Some(N::UseDecl));
                            let keyword = if is_function { T::Function } else { T::Const };
                            let typed = decl
                                .iter()
                                .chain(std::iter::once(&clause))
                                .any(|d| super::syntax::child_token(d, keyword).is_some());
                            let full = group_use_fqn(&token).unwrap_or_else(|| {
                                token.text().trim_start_matches('\\').to_string()
                            });
                            if typed && full.eq_ignore_ascii_case(fqn) {
                                push(out, name_range, OccurrenceKind::Import);
                            }
                            continue;
                        }
                        let matches = match resolve_at(ws.db, path, tr.start()) {
                            Some(Resolved::Function { fqn: f, .. }) if is_function => {
                                f.eq_ignore_ascii_case(fqn)
                            }
                            Some(Resolved::Constant { fqn: f, .. }) if !is_function => f == *fqn,
                            _ => false,
                        };
                        if matches {
                            push(out, name_range, OccurrenceKind::Reference);
                        }
                    }
                    _ => {}
                }
            }
            if search.strings && is_function {
                string_occurrences(path, root, fqn, out);
            }
        }
        Symbol::Member {
            kind: member_kind,
            name,
            family,
            ..
        } => {
            let property = *member_kind == MemberKind::Property;
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                let k = tkind(&token);
                let text = token.text();
                let same = match k {
                    T::Variable if property => &text[1..] == name,
                    _ if k == T::Variable => false,
                    _ if *member_kind == MemberKind::Method => text.eq_ignore_ascii_case(name),
                    _ => text == name,
                };
                if !same {
                    continue;
                }
                let Some(parent) = token.parent() else {
                    continue;
                };
                let pk = kind(&parent);
                let candidate = match pk {
                    Some(N::Identifier) => {
                        let gp = parent.parent().and_then(|g| kind(&g));
                        match member_kind {
                            MemberKind::Method => matches!(
                                gp,
                                Some(
                                    N::MethodCall
                                        | N::NullsafeMethodCall
                                        | N::StaticCall
                                        | N::MethodDecl
                                )
                            ),
                            MemberKind::Property => {
                                matches!(gp, Some(N::PropertyFetch | N::NullsafePropertyFetch))
                            }
                            MemberKind::Constant | MemberKind::EnumCase => {
                                matches!(gp, Some(N::ClassConstFetch | N::EnumCase))
                                    || gp == Some(N::ConstItem)
                                        && parent
                                            .parent()
                                            .and_then(|c| c.parent())
                                            .is_some_and(|d| kind(&d) == Some(N::ClassConstDecl))
                            }
                        }
                    }
                    Some(N::PropertyItem) => property,
                    Some(N::Param) => property && is_promoted(&parent),
                    Some(N::Variable) => {
                        property
                            && parent.parent().is_some_and(|p| {
                                kind(&p) == Some(N::StaticPropertyFetch)
                                    && p.first_child().as_ref() != Some(&parent)
                            })
                    }
                    _ => false,
                };
                if !candidate {
                    continue;
                }
                let declaration = matches!(pk, Some(N::PropertyItem | N::Param))
                    || parent.parent().is_some_and(|g| {
                        matches!(kind(&g), Some(N::MethodDecl | N::EnumCase | N::ConstItem))
                    });
                let resolved = match resolve_at(ws.db, path, token.text_range().start()) {
                    Some(Resolved::Member(m)) => Some(m),
                    _ => None,
                };
                let ok = resolved.is_some_and(|m| {
                    (m.kind == *member_kind
                        || matches!(
                            (m.kind, member_kind),
                            (MemberKind::Constant, MemberKind::EnumCase)
                                | (MemberKind::EnumCase, MemberKind::Constant)
                        ))
                        && family.contains(&m.class.fqn.to_ascii_lowercase())
                });
                let consensus = declaration
                    || parent.parent().is_none_or(|owner| {
                        queries.node_certainty(&owner, *member_kind, name, family)
                            == potential::Certainty::Confirmed
                    });
                if ok && consensus {
                    push(
                        out,
                        token.text_range(),
                        if declaration {
                            OccurrenceKind::Declaration
                        } else {
                            OccurrenceKind::Reference
                        },
                    );
                }
            }
            if *member_kind == MemberKind::Method && search.strings {
                callable_method_strings(ws, path, root, name, family, out);
            }
        }
        Symbol::Namespace { name } => {
            let lower = name.to_ascii_lowercase();
            for token in root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                if !matches!(
                    tkind(&token),
                    T::String | T::NameQualified | T::NameFullyQualified
                ) {
                    continue;
                }
                let Some(parent) = token.parent() else {
                    continue;
                };
                if kind(&parent) != Some(N::Name) {
                    continue;
                }
                let raw = token.text();
                let lead = usize::from(raw.starts_with('\\'));
                let body = &raw[lead..];
                let body_lower = body.to_ascii_lowercase();
                let in_ns_decl = parent
                    .parent()
                    .is_some_and(|p| kind(&p) == Some(N::NamespaceDecl));
                let in_import = parent
                    .parent()
                    .is_some_and(|p| matches!(kind(&p), Some(N::UseClause | N::GroupUse)))
                    && group_use_fqn(&token).is_none();
                let absolute = lead == 1 || in_ns_decl || in_import;
                let hit = absolute
                    && (body_lower == lower || body_lower.starts_with(&format!("{lower}\\")));
                if hit {
                    let start = token.text_range().start() + TextSize::from(lead as u32);
                    push(
                        out,
                        TextRange::new(start, start + TextSize::of(&body[..name.len()])),
                        OccurrenceKind::Reference,
                    );
                }
            }
            let _ = text;
        }
    }
    if search.text {
        text_occurrences(path, root, symbol, out);
    }
}

/// Whole-word occurrences of the symbol's name in plain comments (not
/// PHPDoc): `$name` for variables and properties, `->name` / `::name` /
/// `name(` for members, and the (last segment of a) qualified name for
/// classes, functions and constants. Namespaces are not searched in text.
fn text_occurrences(path: &Path, root: &PhpSyntaxNode, symbol: &Symbol, out: &mut Vec<Occurrence>) {
    // Text occurrences are textual: the name must match exactly (case too).
    let name = match symbol {
        Symbol::Namespace { .. } => return,
        Symbol::Variable { name, .. } | Symbol::Member { name, .. } => name.clone(),
        Symbol::Constant { fqn } | Symbol::Class { fqn } | Symbol::Function { fqn } => {
            fqn.rsplit('\\').next().unwrap_or(fqn).to_string()
        }
    };
    let matches = |word: &str| word == name;
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&token) != T::Comment {
            continue;
        }
        // A variable's comments are the ones of its own scope.
        if let Symbol::Variable { scopes, .. } = symbol {
            if !scopes
                .iter()
                .any(|scope| scope.contains_range(token.text_range()))
            {
                continue;
            }
        }
        let comment = token.text();
        let base = usize::from(token.text_range().start());
        let bytes = comment.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if !(c == b'\\' || c.is_ascii_alphabetic() || c == b'_' || c == b'$') {
                i += 1;
                continue;
            }
            let start = i;
            if bytes[i] == b'$' {
                i += 1;
            }
            while i < bytes.len()
                && (bytes[i] == b'\\' || bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
            {
                i += 1;
            }
            let word = &comment[start..i];
            let dollar = word.starts_with('$');
            let bare = word.trim_start_matches('$');
            let last = bare.rsplit('\\').next().unwrap_or("");
            if last.is_empty() || !matches(last) {
                continue;
            }
            let before = &comment[..start];
            let after = &comment[i..];
            let member_context = before.ends_with("->") || before.ends_with("::");
            let hit = match symbol {
                Symbol::Variable { .. } => dollar && bare == last,
                Symbol::Member {
                    kind: MemberKind::Property,
                    ..
                } => (dollar && bare == last) || (!dollar && member_context),
                Symbol::Member { .. } => !dollar && (member_context || after.starts_with('(')),
                _ => !dollar && !member_context,
            };
            if !hit {
                continue;
            }
            let range_start = if dollar { start } else { i - last.len() };
            out.push(Occurrence {
                path: path.to_path_buf(),
                range: super::syntax::range(base + range_start, base + i),
                kind: OccurrenceKind::Text,
            });
        }
    }
}

fn in_compact(token: &PhpSyntaxToken) -> bool {
    token
        .parent_ancestors()
        .find(|a| kind(a) == Some(N::FuncCall))
        .and_then(|call| call.first_child())
        .is_some_and(|name| {
            name.text()
                .to_string()
                .trim()
                .eq_ignore_ascii_case("compact")
        })
}

/// Class names in PHPDoc comments that resolve to `fqn`.
fn doc_class_occurrences(
    path: &Path,
    _text: &str,
    root: &PhpSyntaxNode,
    fqn: &str,
    out: &mut Vec<Occurrence>,
) {
    let short = fqn.rsplit('\\').next().unwrap_or(fqn);
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&token) != T::DocComment {
            continue;
        }
        let doc = token.text();
        let base = usize::from(token.text_range().start());
        let ctx = NameContext::at(root, token.text_range().start());
        let bytes = doc.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if c == b'\\' || c.is_ascii_alphabetic() || c == b'_' {
                let start = i;
                while i < bytes.len()
                    && (bytes[i] == b'\\' || bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                let word = &doc[start..i];
                let prev = start.checked_sub(1).map(|p| bytes[p]);
                let last = word.rsplit('\\').next().unwrap_or("");
                if last.eq_ignore_ascii_case(short)
                    && prev != Some(b'$')
                    && prev != Some(b'@')
                    && ctx.resolve_class_name(word).eq_ignore_ascii_case(fqn)
                {
                    let end = base + i;
                    out.push(Occurrence {
                        path: path.to_path_buf(),
                        range: super::syntax::range(end - last.len(), end),
                        kind: OccurrenceKind::Doc,
                    });
                }
            } else {
                i += 1;
            }
        }
    }
}

/// String literals equal to the FQN (`'App\Models\User'` or with doubled
/// backslashes); the range covers the last segment.
fn string_occurrences(path: &Path, root: &PhpSyntaxNode, fqn: &str, out: &mut Vec<Occurrence>) {
    let short = fqn.rsplit('\\').next().unwrap_or(fqn);
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&token) != T::ConstantEncapsedString {
            continue;
        }
        let t = token.text();
        if t.len() < 2 {
            continue;
        }
        let inner = &t[1..t.len() - 1];
        let normalized = inner.replace("\\\\", "\\");
        if normalized
            .trim_start_matches('\\')
            .eq_ignore_ascii_case(fqn)
            && inner.ends_with(short)
        {
            let end = usize::from(token.text_range().end()) - 1;
            out.push(Occurrence {
                path: path.to_path_buf(),
                range: super::syntax::range(end - short.len(), end),
                kind: OccurrenceKind::String,
            });
        }
    }
}

/// Method names in resolvable callable strings (`'App\\User::save'`,
/// `[$user, 'save']` or `[User::class, 'save']`). Dynamic receivers stay
/// potential usages rather than being renamed as confirmed references.
fn callable_method_strings(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    name: &str,
    family: &BTreeSet<String>,
    out: &mut Vec<Occurrence>,
) {
    let mut queries = potential::Queries::new(ws.db, path, root);
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&token) != T::ConstantEncapsedString {
            continue;
        }
        let raw = token.text();
        let Some(decoded) = rustphp_semantic::php::types::decode_string(raw) else {
            continue;
        };
        let target = if let Some((class, method)) = decoded.rsplit_once("::") {
            if !method.eq_ignore_ascii_case(name) {
                continue;
            }
            let class = class.trim_start_matches('\\');
            if class.is_empty() || !class.split('\\').all(super::is_identifier) {
                continue;
            }
            let Some(method_at) = raw.rfind("::").map(|at| at + 2) else {
                continue;
            };
            if !raw
                .get(method_at..raw.len().saturating_sub(1))
                .is_some_and(|written| written.eq_ignore_ascii_case(method))
            {
                continue;
            }
            (
                PhpType::named(class),
                token.text_range().start() + TextSize::from(method_at as u32),
            )
        } else {
            if !decoded.eq_ignore_ascii_case(name)
                || !raw
                    .get(1..raw.len().saturating_sub(1))
                    .is_some_and(|written| written.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let Some(item) = token
                .parent()
                .and_then(|p| p.parent())
                .filter(|n| kind(n) == Some(N::ArrayItem))
            else {
                continue;
            };
            let Some(array) = item.parent() else { continue };
            let items: Vec<_> = array
                .children()
                .filter(|n| kind(n) == Some(N::ArrayItem))
                .collect();
            if items.len() != 2 || items[1] != item {
                continue;
            }
            let Some(receiver) = items[0].first_child() else {
                continue;
            };
            let ty = queries.expression_type(&receiver).map(|ty| match ty {
                PhpType::StringLiteral(class)
                    if !class.trim_start_matches('\\').is_empty()
                        && class
                            .trim_start_matches('\\')
                            .split('\\')
                            .all(super::is_identifier) =>
                {
                    PhpType::named(class.trim_start_matches('\\'))
                }
                other => other,
            });
            let Some(ty) = ty else { continue };
            (ty, token.text_range().start() + TextSize::from(1))
        };
        let (ty, start) = target;
        if potential::member_certainty(ws.db, Some(&ty), MemberKind::Method, name, family)
            != potential::Certainty::Confirmed
        {
            continue;
        }
        let end = start + TextSize::of(name);
        if end <= token.text_range().end() - TextSize::from(1) {
            out.push(Occurrence {
                path: path.to_path_buf(),
                range: TextRange::new(start, end),
                kind: OccurrenceKind::String,
            });
        }
    }
}

/// Named arguments `name:` at the call sites of `callable`.
pub(crate) fn named_arguments(
    ws: &PhpWorkspace,
    callable: &Symbol,
    name: &str,
    out: &mut Vec<Occurrence>,
) {
    let needle = format!("{name}:");
    for path in ws.files {
        let Some(text) = ws.text(path) else { continue };
        if !text.contains(&needle) && !text.contains(&format!("{name} :")) {
            continue;
        }
        let Some(parse) = ws.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for arg in root.descendants().filter(|n| kind(n) == Some(N::Arg)) {
            let Some(id) = arg.children().find(|c| kind(c) == Some(N::Identifier)) else {
                continue;
            };
            if super::syntax::child_token(&arg, T::Colon).is_none() {
                continue;
            }
            let Some(token) = sig_tokens(&id).next() else {
                continue;
            };
            if token.text() != name {
                continue;
            }
            let Some(call) = arg.parent().and_then(|l| l.parent()) else {
                continue;
            };
            if calls(ws, path, &call, callable) {
                out.push(Occurrence {
                    path: path.clone(),
                    range: token.text_range(),
                    kind: OccurrenceKind::NamedArgument,
                });
            }
        }
    }
}

/// Whether a call node invokes `callable`.
pub(crate) fn calls(
    ws: &PhpWorkspace,
    path: &Path,
    call: &PhpSyntaxNode,
    callable: &Symbol,
) -> bool {
    let target_at = |node: &PhpSyntaxNode| -> Option<Symbol> {
        let token = sig_tokens(node).last()?;
        symbol_at(ws, path, token.text_range().start(), false)
    };
    match (kind(call), callable) {
        (Some(N::FuncCall), Symbol::Function { fqn }) => {
            let Some(name) = call.first_child().filter(|c| kind(c) == Some(N::Name)) else {
                return false;
            };
            matches!(target_at(&name), Some(Symbol::Function { fqn: f }) if f.eq_ignore_ascii_case(fqn))
        }
        (
            Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall),
            Symbol::Member {
                kind: MemberKind::Method,
                name,
                family,
                ..
            },
        ) => {
            let Some(id) = call.children().find(|c| kind(c) == Some(N::Identifier)) else {
                return false;
            };
            let Some(root) = call.ancestors().last() else {
                return false;
            };
            let mut queries = potential::Queries::new(ws.db, path, &root);
            // The receiver certainty does not compare the member name: the
            // resolved member must be this method, not a sibling.
            queries.node_certainty(call, MemberKind::Method, name, family)
                == potential::Certainty::Confirmed
                && matches!(
                    target_at(&id),
                    Some(Symbol::Member {
                        kind: MemberKind::Method,
                        name: resolved,
                        declaring,
                        ..
                    }) if resolved.eq_ignore_ascii_case(name)
                        && family.contains(&declaring.to_ascii_lowercase())
                )
        }
        (
            Some(N::NewExpr),
            Symbol::Member {
                kind: MemberKind::Method,
                name,
                family,
                ..
            },
        ) if name.eq_ignore_ascii_case("__construct") => {
            let Some(class) = call.children().find(|c| kind(c) == Some(N::Name)) else {
                return false;
            };
            match target_at(&class) {
                Some(Symbol::Class { fqn }) => {
                    family.contains(&fqn.to_ascii_lowercase())
                        || ws
                            .db
                            .member(
                                &PhpType::named(fqn.clone()),
                                MemberKind::Method,
                                "__construct",
                            )
                            .is_some_and(|m| family.contains(&m.class.fqn.to_ascii_lowercase()))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Call sites (`FuncCall` / `MethodCall` / `StaticCall` / `NewExpr` nodes) of
/// a function or method, per file.
pub(crate) fn call_sites(ws: &PhpWorkspace, callable: &Symbol) -> Vec<(PathBuf, PhpSyntaxNode)> {
    let name = callable.name().to_ascii_lowercase();
    let constructor = name == "__construct";
    let mut out = Vec::new();
    for path in ws.files {
        let Some(text) = ws.text(path) else { continue };
        let lower = text.to_ascii_lowercase();
        if !constructor && !lower.contains(&name) || constructor && !lower.contains("new") {
            continue;
        }
        let Some(parse) = ws.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for call in root.descendants().filter(|n| {
            matches!(
                kind(n),
                Some(
                    N::FuncCall
                        | N::MethodCall
                        | N::NullsafeMethodCall
                        | N::StaticCall
                        | N::NewExpr
                )
            )
        }) {
            if calls(ws, path, &call, callable) {
                out.push((path.clone(), call));
            }
        }
    }
    out
}

/// A physical anonymous declaration has no renameable/movable class name.
pub(crate) fn anonymous_at(ws: &PhpWorkspace, path: &Path, offset: TextSize) -> bool {
    let Some(parse) = ws.db.parse(path) else {
        return false;
    };
    let root = parse.syntax_node();
    let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, offset) else {
        return false;
    };
    token
        .parent_ancestors()
        .find_map(|node| {
            if kind(&node) == Some(N::NewExpr)
                && node.children().any(|n| kind(&n) == Some(N::AnonymousClass))
            {
                return Some(true);
            }
            match kind(&node) {
                Some(N::AnonymousClass) => Some(true),
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => Some(false),
                _ => None,
            }
        })
        .unwrap_or(false)
}

#[cfg(test)]
#[path = "anonymous_refactor_tests.rs"]
mod anonymous_tests;
