//! PHP inlay hints, Copy Reference and the imports of pasted code (roadmap
//! "PHP inlay hints", "PHP Copy Reference", "PHP smart paste").

use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::PhpAstNode;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{parse, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use rustphp_syntax::rowan::NodeOrToken;

use super::db::{PhpDb, SymbolKind};
use super::names::{NameContext, NameRole};
use super::query::{resolve_at, unit_at, Resolved, Unit};
use super::signature::{active_param, callee_of, short_type};
use super::types::PhpType;
use crate::features::{InlayHint, InlayKind};

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn tokens(node: &PhpSyntaxNode) -> impl Iterator<Item = rustphp_syntax::php::PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
}

fn named_function(node: &PhpSyntaxNode) -> bool {
    matches!(kind(node), Some(N::FunctionDecl | N::MethodDecl))
}

/// Which hints to compute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HintOptions {
    pub parameters: bool,
    pub types: bool,
}

/// Inlay hints for the file `path` (its current text in the database):
/// parameter names at call sites (not for named arguments, spreads or a
/// variable/property of the parameter's name), the inferred return types
/// of closures and arrow functions without a declared one, the types of
/// variables assigned from calls, and the types along multi-line method
/// chains.
pub fn inlay_hints(db: &PhpDb, path: &Path, options: HintOptions) -> Vec<InlayHint> {
    let Some(parse) = db.parse(path) else {
        return Vec::new();
    };
    let root = parse.syntax_node();
    let text = root.text().to_string();
    // One analysis per named function and one for the top-level code.
    let mut units: Vec<(TextRange, Unit)> = Vec::new();
    for f in root.descendants().filter(named_function) {
        let at = f
            .children()
            .find(|c| kind(c) == Some(N::Identifier))
            .map_or(f.text_range().start(), |i| i.text_range().start());
        units.push((f.text_range(), unit_at(db, path, &root, at)));
    }
    let top = unit_at(db, path, &root, TextSize::of(text.as_str()));
    let unit_of = |node: &PhpSyntaxNode| -> &Unit {
        node.ancestors()
            .find(named_function)
            .and_then(|f| units.iter().find(|(r, _)| *r == f.text_range()))
            .map_or(&top, |(_, u)| u)
    };
    let mut out = Vec::new();
    for node in root.descendants() {
        let k = kind(&node);
        if options.parameters
            && matches!(
                k,
                Some(
                    N::FuncCall
                        | N::MethodCall
                        | N::NullsafeMethodCall
                        | N::StaticCall
                        | N::NewExpr
                )
            )
        {
            parameter_hints(db, unit_of(&node), &node, &mut out);
        }
        if !options.types {
            continue;
        }
        match k {
            Some(N::Closure | N::ArrowFunction) => closure_hint(unit_of(&node), &node, &mut out),
            Some(N::AssignExpr) => assignment_hint(unit_of(&node), &node, &mut out),
            _ => {}
        }
        if matches!(
            k,
            Some(
                N::MethodCall
                    | N::NullsafeMethodCall
                    | N::StaticCall
                    | N::FuncCall
                    | N::PropertyFetch
                    | N::NullsafePropertyFetch
            )
        ) {
            chain_hint(&text, unit_of(&node), &node, &mut out);
        }
    }
    out.sort_by_key(|h| h.offset);
    out.dedup_by(|a, b| a.offset == b.offset && a.label == b.label);
    out
}

fn parameter_hints(db: &PhpDb, unit: &Unit, call: &PhpSyntaxNode, out: &mut Vec<InlayHint>) {
    let Some(args) = call.children().find(|c| kind(c) == Some(N::ArgList)) else {
        return;
    };
    let list: Vec<PhpSyntaxNode> = args
        .children()
        .filter(|c| kind(c) == Some(N::Arg))
        .collect();
    if list.is_empty() {
        return;
    }
    let Some(callee) = callee_of(db, unit, call) else {
        return;
    };
    let mut variadic_shown = false;
    for (i, arg) in list.iter().enumerate() {
        let mut toks = tokens(arg);
        let Some(first) = toks.next() else { continue };
        let second = toks.next();
        if first.kind().token() == Some(T::Ellipsis)
            || second
                .as_ref()
                .is_some_and(|s| s.kind().token() == Some(T::Colon))
                && matches!(first.kind().token(), Some(T::String))
        {
            continue;
        }
        let Some(p) = active_param(&callee.params, i, None).map(|i| &callee.params[i]) else {
            continue;
        };
        if p.variadic {
            if variadic_shown {
                continue;
            }
            variadic_shown = true;
        }
        // `$name`, `$this->name`, `$x->name` for parameter `name`.
        let expr_text: String = tokens(arg).map(|t| t.text().to_string()).collect();
        let last_name = expr_text
            .rsplit(['$', '>', ':'])
            .next()
            .unwrap_or_default()
            .trim_end_matches("()");
        if last_name.eq_ignore_ascii_case(&p.name) {
            continue;
        }
        out.push(InlayHint {
            offset: first.text_range().start(),
            label: format!("{}{}:", if p.variadic { "..." } else { "" }, p.name),
            kind: InlayKind::Parameter,
        });
    }
}

fn closure_hint(unit: &Unit, func: &PhpSyntaxNode, out: &mut Vec<InlayHint>) {
    if func.children().any(|c| kind(&c) == Some(N::ReturnType)) {
        return;
    }
    let ty = if kind(func) == Some(N::ArrowFunction) {
        func.children()
            .filter(|c| rustphp_syntax::php::ast::Expr::can_cast(c.kind()))
            .last()
            .and_then(|body| unit.types.type_of(&body).cloned())
    } else {
        let mut returns: Vec<PhpType> = Vec::new();
        let mut stack: Vec<PhpSyntaxNode> = func.children().collect();
        let mut has_return = false;
        while let Some(n) = stack.pop() {
            if matches!(
                kind(&n),
                Some(N::Closure | N::ArrowFunction | N::FunctionDecl | N::AnonymousClass)
            ) {
                continue;
            }
            if kind(&n) == Some(N::ReturnStmt) {
                has_return = true;
                match n
                    .children()
                    .find(|c| rustphp_syntax::php::ast::Expr::can_cast(c.kind()))
                {
                    Some(e) => {
                        returns.push(unit.types.type_of(&e).cloned().unwrap_or(PhpType::Mixed))
                    }
                    None => returns.push(PhpType::Void),
                }
            }
            stack.extend(n.children());
        }
        if !has_return {
            Some(PhpType::Void)
        } else {
            Some(PhpType::union(returns))
        }
    };
    let Some(ty) = ty.filter(|t| t.is_known()) else {
        return;
    };
    // After the parameter list (and a closure's `use (…)`).
    let anchor = func
        .children()
        .filter(|c| matches!(kind(c), Some(N::ParamList | N::ClosureUseList)))
        .last();
    if let Some(anchor) = anchor {
        out.push(InlayHint {
            offset: anchor.text_range().end(),
            label: format!(": {}", short_type(&ty, &unit.names)),
            kind: InlayKind::Type,
        });
    }
}

fn non_obvious(value: &PhpSyntaxNode) -> bool {
    matches!(
        kind(value),
        Some(
            N::FuncCall
                | N::MethodCall
                | N::NullsafeMethodCall
                | N::StaticCall
                | N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::StaticPropertyFetch
                | N::ArrayDimFetch
                | N::TernaryExpr
                | N::MatchExpr
        )
    )
}

fn assignment_hint(unit: &Unit, assign: &PhpSyntaxNode, out: &mut Vec<InlayHint>) {
    let mut children = assign.children();
    let (Some(target), Some(value)) = (children.next(), children.last()) else {
        return;
    };
    if kind(&target) != Some(N::Variable) || !non_obvious(&value) {
        return;
    }
    // Only `$x = …` (not `$x += …`).
    if !assign
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .any(|t| t.kind().token() == Some(T::Eq))
    {
        return;
    }
    let Some(ty) = unit
        .types
        .type_of(&value)
        .or_else(|| unit.types.type_of(&target))
        .filter(|t| t.is_known())
    else {
        return;
    };
    out.push(InlayHint {
        offset: target.text_range().end(),
        label: format!(": {}", short_type(ty, &unit.names)),
        kind: InlayKind::Type,
    });
}

/// `$q->where(…)⏎ ->orderBy(…)`, `Factory::make()⏎ ->run()`:
/// the resolved type of the receiver at each continued method-chain line.
fn chain_hint(text: &str, unit: &Unit, node: &PhpSyntaxNode, out: &mut Vec<InlayHint>) {
    let Some(parent) = node.parent() else { return };
    if !matches!(
        kind(&parent),
        Some(N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch)
    ) || parent.first_child().as_ref() != Some(node)
    {
        return;
    }
    let end = usize::from(node.text_range().end());
    let rest = &text[end..];
    let ws = rest.len() - rest.trim_start().len();
    if !rest[..ws].contains('\n')
        || !(rest[ws..].starts_with("->") || rest[ws..].starts_with("?->"))
    {
        return;
    }
    let Some(ty) = unit.types.type_of(node).filter(|t| t.is_known()) else {
        return;
    };
    out.push(InlayHint {
        offset: node.text_range().end(),
        label: format!(" {}", short_type(ty, &unit.names)),
        kind: InlayKind::Type,
    });
}

// ----- Copy Reference -----------------------------------------------------------------

/// Ctrl+Alt+Shift+C at `offset`: `\App\User`, `\App\User::store()`,
/// `\App\User::$fillable`, `\App\User::FOO`, `\App\helper()`, `\App\FOO` for
/// the declaration or reference at the caret, else the enclosing member or
/// class.
pub fn copy_reference(db: &PhpDb, path: &Path, offset: TextSize) -> Option<String> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    if let Some(resolved) = resolve_at(db, path, offset) {
        match &resolved {
            Resolved::Member(member) if member.class.anonymous_id().is_some() => return None,
            Resolved::Class {
                class: Some(class), ..
            } if class.anonymous_id().is_some() => return None,
            _ => {
                if let Some(reference) = reference_of(&resolved) {
                    return Some(reference);
                }
            }
        }
    }
    let anonymous_scope = token
        .parent_ancestors()
        .find_map(|node| {
            if kind(&node) == Some(N::AnonymousClass) {
                if node
                    .children()
                    .find(|child| kind(child) == Some(N::MemberList))
                    .is_some_and(|body| body.text_range().contains_range(token.text_range()))
                {
                    return Some(true);
                }
                return None;
            }
            matches!(
                kind(&node),
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
            )
            .then_some(false)
        })
        .unwrap_or(false);
    if anonymous_scope {
        return None;
    }
    // A declaration's name (or a member's) at the caret, else the enclosing one.
    for node in token.parent_ancestors() {
        if let Some(r) = declaration_reference(db, path, &node, &token) {
            return Some(r);
        }
    }
    resolve_at(db, path, offset).and_then(|r| reference_of(&r))
}

fn reference_of(r: &Resolved) -> Option<String> {
    Some(match r {
        Resolved::Class { fqn, class } => {
            if class
                .as_ref()
                .is_some_and(|class| class.anonymous_id().is_some())
            {
                return None;
            }
            format!("\\{fqn}")
        }
        Resolved::Function { fqn, .. } => format!("\\{fqn}()"),
        Resolved::Constant { fqn, .. } => format!("\\{fqn}"),
        Resolved::Member(m) => {
            if m.class.anonymous_id().is_some() {
                return None;
            }
            match m.kind {
                super::db::MemberKind::Method => format!("\\{}::{}()", m.class.fqn, m.name),
                super::db::MemberKind::Property => format!("\\{}::${}", m.class.fqn, m.name),
                _ => format!("\\{}::{}", m.class.fqn, m.name),
            }
        }
        Resolved::Variable { .. } => return None,
    })
}

fn declaration_reference(
    db: &PhpDb,
    path: &Path,
    node: &PhpSyntaxNode,
    token: &rustphp_syntax::php::PhpSyntaxToken,
) -> Option<String> {
    let model = db.file_model(path)?;
    let class_of = |n: &PhpSyntaxNode| {
        let decl = n.ancestors().find(|a| {
            matches!(
                kind(a),
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
            )
        })?;
        let name = decl.children().find(|c| kind(c) == Some(N::Identifier))?;
        model
            .classes
            .iter()
            .find(|c| c.location.range == name.text_range())
            .cloned()
    };
    // A reference (not a declaration name) resolves first.
    let on_name = token
        .parent()
        .is_some_and(|p| kind(&p) == Some(N::Identifier) && p.parent().as_ref() == Some(node))
        || token.parent().as_ref() == Some(node);
    match kind(node)? {
        N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl => {
            let c = class_of(node)?;
            Some(format!("\\{}", c.fqn))
        }
        N::MethodDecl => {
            let c = class_of(node)?;
            let name = node.children().find(|c| kind(c) == Some(N::Identifier))?;
            let name = tokens(&name).next()?.text().to_string();
            Some(format!("\\{}::{name}()", c.fqn))
        }
        N::PropertyItem | N::PropertyDecl if on_name || kind(node) == Some(N::PropertyItem) => {
            let c = class_of(node)?;
            let var = tokens(node).find(|t| t.kind().token() == Some(T::Variable))?;
            Some(format!("\\{}::{}", c.fqn, var.text()))
        }
        N::ConstItem => {
            let name = node.children().find(|c| kind(c) == Some(N::Identifier))?;
            let name = tokens(&name).next()?.text().to_string();
            match class_of(node) {
                Some(c) => Some(format!("\\{}::{name}", c.fqn)),
                None => {
                    let ns = NameContext::at(&node.ancestors().last()?, node.text_range().start())
                        .namespace;
                    Some(if ns.is_empty() {
                        format!("\\{name}")
                    } else {
                        format!("\\{ns}\\{name}")
                    })
                }
            }
        }
        N::EnumCase => {
            let c = class_of(node)?;
            let name = node.children().find(|c| kind(c) == Some(N::Identifier))?;
            Some(format!("\\{}::{}", c.fqn, tokens(&name).next()?.text()))
        }
        N::FunctionDecl => {
            let name = node.children().find(|c| kind(c) == Some(N::Identifier))?;
            let name_range = name.text_range();
            let f = model
                .functions
                .iter()
                .find(|f| f.location.range == name_range)?;
            // Inside the body a reference at the caret wins.
            if !name_range.contains_inclusive(token.text_range().start())
                && resolve_at(db, path, token.text_range().start()).is_some()
            {
                return None;
            }
            Some(format!("\\{}()", f.fqn))
        }
        // References inside a body: let the resolver answer.
        N::MethodCall
        | N::NullsafeMethodCall
        | N::StaticCall
        | N::FuncCall
        | N::PropertyFetch
        | N::NullsafePropertyFetch
        | N::StaticPropertyFetch
        | N::ClassConstFetch
        | N::NewExpr
        | N::ConstFetch
        | N::NamedType => {
            resolve_at(db, path, token.text_range().start()).and_then(|r| reference_of(&r))
        }
        _ => None,
    }
}

/// Pasting a copied reference into code: the text to insert (`User::store()`)
/// and the `use` to add (`("use", "App\User")`).
pub fn reference_paste(db: &PhpDb, reference: &str) -> Option<(String, String, String)> {
    let r = reference.trim();
    let fq = r.strip_prefix('\\')?;
    if !fq
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\' | ':' | '$' | '(' | ')'))
    {
        return None;
    }
    if let Some((class, member)) = fq.split_once("::") {
        let short = class.rsplit('\\').next()?;
        return Some((
            format!("{short}::{member}"),
            "use".into(),
            class.to_string(),
        ));
    }
    let (name, ns) = (
        fq.rsplit('\\').next()?,
        fq.rsplit_once('\\').map(|(n, _)| n),
    );
    if let Some(func) = fq.strip_suffix("()") {
        let short = func.rsplit('\\').next()?;
        return ns.map(|_| {
            (
                format!("{short}()"),
                "use function".into(),
                func.to_string(),
            )
        });
    }
    ns?;
    if db.class(fq).is_some()
        || name.starts_with(char::is_uppercase)
            && !name
                .chars()
                .all(|c| c.is_uppercase() || c == '_' || c.is_numeric())
    {
        Some((name.to_string(), "use".into(), fq.to_string()))
    } else {
        Some((name.to_string(), "use const".into(), fq.to_string()))
    }
}

// ----- imports of pasted code ---------------------------------------------------------------

/// One name of pasted code that the paste target does not resolve yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteImport {
    pub role: NameRole,
    /// Without a leading `\`.
    pub fqn: String,
    /// Offsets in the pasted text of unqualified global function/constant
    /// references that are written `\name` instead of imported (Prefer FQN
    /// for global functions and constants); empty when a `use` is inserted.
    pub qualify: Vec<usize>,
}

impl PasteImport {
    /// The `use` statement kind the import needs (`use` / `use function` / `use const`).
    pub fn use_kind(&self) -> &'static str {
        match self.role {
            NameRole::Class => "use",
            NameRole::Function => "use function",
            NameRole::Constant => "use const",
        }
    }

    /// The row shown in the Ask dialog.
    pub fn label(&self) -> String {
        if self.qualify.is_empty() {
            format!("{} {};", self.use_kind(), self.fqn)
        } else {
            let what = match self.role {
                NameRole::Function => "function",
                _ => "constant",
            };
            format!("\\{} (global {what}, fully qualified)", self.fqn)
        }
    }
}

/// Settings › Editor › General › Auto Import › PHP that apply to a paste.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PasteImportOptions {
    /// Global functions and constants are qualified with `\` inside a namespace.
    pub fqn_global_functions: bool,
    /// Namespaces and classes excluded from import.
    pub excluded: Vec<String>,
}

/// The names referenced by pasted PHP code that need a `use` at the paste
/// position (classes, functions and constants): resolved in the copied
/// code's context (`source`) when it is known, else by a unique declaration
/// of that short name in the index; names the target already resolves the
/// same way, excluded namespaces and conflicting aliases are skipped.
pub fn paste_imports(
    db: &PhpDb,
    source: Option<&NameContext>,
    pasted: &str,
    target_text: &str,
    target_offset: usize,
    options: &PasteImportOptions,
) -> Vec<PasteImport> {
    let target_root = parse(target_text).syntax_node();
    let target = NameContext::at(&target_root, TextSize::new(target_offset as u32));
    let (code, prefix) = if pasted.trim_start().starts_with("<?") {
        (pasted.to_string(), 0)
    } else {
        (format!("<?php {pasted}"), "<?php ".len())
    };
    let root = parse(&code).syntax_node();
    let mut out: Vec<PasteImport> = Vec::new();
    let mut push = |role: NameRole, fqn: String, qualify: Option<usize>| {
        if super::completion::is_excluded(&fqn, &options.excluded) {
            return;
        }
        match out
            .iter_mut()
            .find(|o| o.role == role && o.fqn.eq_ignore_ascii_case(&fqn))
        {
            Some(existing) => existing.qualify.extend(qualify),
            None => out.push(PasteImport {
                role,
                fqn,
                qualify: qualify.into_iter().collect(),
            }),
        }
    };
    for name in root.descendants().filter(|n| kind(n) == Some(N::Name)) {
        let Some(parent) = name.parent() else {
            continue;
        };
        let role = match kind(&parent) {
            Some(
                N::NewExpr
                | N::NamedType
                | N::InstanceofExpr
                | N::ClassConstFetch
                | N::StaticCall
                | N::StaticPropertyFetch
                | N::Attribute
                | N::ExtendsClause
                | N::ImplementsClause
                | N::TraitUse
                | N::CatchClause
                | N::NameList,
            ) => NameRole::Class,
            Some(N::FuncCall) if parent.first_child().as_ref() == Some(&name) => NameRole::Function,
            Some(N::ConstFetch) => NameRole::Constant,
            _ => continue,
        };
        let Some(token) = name.first_token() else {
            continue;
        };
        let written = token.text();
        if written.starts_with('\\')
            || matches!(
                written.to_ascii_lowercase().as_str(),
                "self" | "static" | "parent" | "true" | "false" | "null"
            )
            || role == NameRole::Class && super::types::keyword_type(written).is_some()
        {
            continue;
        }
        let offset = usize::from(token.text_range().start()).saturating_sub(prefix);
        // Qualified names (`Sub\Thing`, `Sub\f()`) import their first segment
        // like a class; unqualified functions and constants are looked up by
        // their own rules below.
        if role != NameRole::Class && !written.contains('\\') {
            if let Some((fqn, qualify)) =
                paste_function_or_constant(db, source, &target, written, role, offset, options)
            {
                push(role, fqn, qualify);
            }
            continue;
        }
        let first = written.split('\\').next().unwrap_or(written);
        let fqn = match source {
            Some(ctx) => {
                let f = ctx.resolve_class_name(first);
                // Only names the copied file imported or declared elsewhere.
                if !ctx.classes.contains_key(&first.to_ascii_lowercase())
                    && ctx.namespace.eq_ignore_ascii_case(&target.namespace)
                {
                    continue;
                }
                f
            }
            None => {
                let hits: Vec<String> = db
                    .source()
                    .symbols(first, 200)
                    .into_iter()
                    .filter(|e| e.kind.is_class_like() && e.name().eq_ignore_ascii_case(first))
                    .map(|e| e.fqn)
                    .collect();
                if hits.len() != 1 {
                    continue;
                }
                hits.into_iter().next().unwrap()
            }
        };
        if !fqn.contains('\\') && target.namespace.is_empty() {
            continue;
        }
        if target.resolve_class_name(first).eq_ignore_ascii_case(&fqn)
            || target.classes.contains_key(&first.to_ascii_lowercase())
        {
            continue;
        }
        push(NameRole::Class, fqn, None);
    }
    out
}

/// An unqualified function call / constant fetch of pasted code: the
/// declaration it meant and, for a global one under "prefer FQN", the offset
/// to qualify. `None` when nothing is needed or the name is unknown/ambiguous.
fn paste_function_or_constant(
    db: &PhpDb,
    source: Option<&NameContext>,
    target: &NameContext,
    name: &str,
    role: NameRole,
    offset: usize,
    options: &PasteImportOptions,
) -> Option<(String, Option<usize>)> {
    let exists = |fqn: &str| match role {
        NameRole::Function => db.function(fqn).is_some(),
        _ => db.constant(fqn).is_some(),
    };
    let same = |a: &str, b: &str| match role {
        NameRole::Function => a.eq_ignore_ascii_case(b),
        _ => a == b,
    };
    let fqn = match source {
        Some(ctx) => ctx
            .resolve_function_or_constant(name, role)
            .into_iter()
            .find(|candidate| exists(candidate))?,
        None => {
            let hits: Vec<String> = db
                .source()
                .symbols(name, 200)
                .into_iter()
                .filter(|e| {
                    matches!(
                        (role, e.kind),
                        (NameRole::Function, SymbolKind::Function)
                            | (NameRole::Constant, SymbolKind::Constant)
                    ) && same(e.name(), name)
                })
                .map(|e| e.fqn)
                .collect();
            if hits.len() != 1 {
                return None;
            }
            hits.into_iter().next().unwrap()
        }
    };
    let imported = match role {
        NameRole::Function => target.functions.get(&name.to_ascii_lowercase()),
        _ => target.constants.get(name),
    };
    if imported.is_some() {
        // Already imported (the same way or as something else): leave it.
        return None;
    }
    let (ns, _) = fqn.rsplit_once('\\').unwrap_or(("", fqn.as_str()));
    if ns.is_empty() {
        // A global name resolves through PHP's fallback; "prefer FQN" writes it explicitly.
        return (options.fqn_global_functions && !target.namespace.is_empty())
            .then(|| (fqn.clone(), Some(offset)));
    }
    if ns.eq_ignore_ascii_case(&target.namespace) {
        return None;
    }
    Some((fqn, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    fn db(files: &[(&str, &str)]) -> PhpDb {
        let source = MemorySource::new();
        for (p, t) in files {
            source.insert(*p, t);
        }
        PhpDb::new(Arc::new(source))
    }

    const LIB: &str = "<?php namespace App;\nclass User {\n public string $name = '';\n public const ADMIN = 1;\n public function rename(string $name, bool $notify = false): static { return $this; }\n public function posts(): Posts { }\n public static function find(int $id, string ...$with): ?User {}\n}\nclass Posts { public function first(): Post {} public function latest(): Posts {} }\nclass Post {}\nfunction helper(int $count) {}\nconst LIMIT = 3;\n";

    #[test]
    fn parameter_type_and_chain_hints() {
        let db = db(&[("/p/User.php", LIB)]);
        let code = "<?php namespace App;\nfunction t(User $u, string $name) {\n    $u->rename('x', true);\n    $u->rename($name);\n    $u->rename(name: 'y');\n    $found = User::find(1, 'a', 'b');\n    $f = fn(int $x) => $x > 1;\n    $g = function () { return new Post(); };\n    $p = $u->posts()\n        ->latest()\n        ->first();\n    helper(3);\n}\n";
        db.set_overlay("/p/t.php", code);
        let hints = inlay_hints(
            &db,
            Path::new("/p/t.php"),
            HintOptions {
                parameters: true,
                types: true,
            },
        );
        let at = |h: &InlayHint| {
            let o = usize::from(h.offset);
            let line_start = code[..o].rfind('\n').unwrap() + 1;
            let line_end = code[o..].find('\n').unwrap() + o;
            format!(
                "{}⟨{}⟩{}",
                code[line_start..o].trim_start(),
                h.label,
                &code[o..line_end]
            )
        };
        let shown: Vec<String> = hints.iter().map(at).collect();
        let want = [
            "$u->rename(⟨name:⟩'x', true);",
            "$u->rename('x', ⟨notify:⟩true);",
            "$found⟨: ?User⟩ = User::find(1, 'a', 'b');",
            "$found = User::find(⟨id:⟩1, 'a', 'b');",
            "$found = User::find(1, ⟨...with:⟩'a', 'b');",
            "$f = fn(int $x)⟨: bool⟩ => $x > 1;",
            "$g = function ()⟨: Post⟩ { return new Post(); };",
            "$p⟨: Post⟩ = $u->posts()",
            "->latest()⟨ Posts⟩",
            "helper(⟨count:⟩3);",
        ];
        for w in want {
            assert!(shown.iter().any(|s| s == w), "missing {w}\n{shown:#?}");
        }
        assert!(
            !shown.iter().any(|s| s.contains("rename(⟨name:⟩$name")),
            "{shown:#?}"
        );
        assert!(
            !shown.iter().any(|s| s.contains("⟨name:⟩'y'")),
            "{shown:#?}"
        );
        let none = inlay_hints(
            &db,
            Path::new("/p/t.php"),
            HintOptions {
                parameters: false,
                types: false,
            },
        );
        assert!(none.is_empty());
    }

    #[test]
    fn factory_method_chains_show_only_resolved_result_types() {
        let library = "<?php namespace App; class Chain { public static function start(): Chain {} public function next(): Chain {} } function make(): Chain {}";
        let db = db(&[("/p/Chain.php", library)]);
        let code = "<?php namespace App; function run() {\n    $a = Chain::start()\n        ->next();\n    $b = make()\n        ->next();\n    $c = missingFactory()\n        ->next();\n}\n";
        db.set_overlay("/p/chain.php", code);
        let hints = inlay_hints(
            &db,
            Path::new("/p/chain.php"),
            HintOptions {
                parameters: true,
                types: true,
            },
        );
        let type_at = |needle: &str| {
            let at = code.find(needle).unwrap() + needle.len();
            hints
                .iter()
                .find(|hint| usize::from(hint.offset) == at && hint.kind == InlayKind::Type)
                .map(|hint| hint.label.as_str())
        };
        assert_eq!(type_at("Chain::start()"), Some(" Chain"));
        assert_eq!(type_at("make()"), Some(" Chain"));
        assert_eq!(type_at("missingFactory()"), None);
        assert!(hints.iter().all(|hint| !hint.label.contains("mixed")));
    }

    #[test]
    fn copy_reference_and_reference_paste() {
        let db = db(&[("/p/User.php", LIB)]);
        db.set_overlay("/p/User.php", LIB);
        let path = Path::new("/p/User.php");
        let at = |s: &str| TextSize::new(LIB.find(s).unwrap() as u32 + 1);
        assert_eq!(
            copy_reference(&db, path, at("User {")).as_deref(),
            Some("\\App\\User")
        );
        assert_eq!(
            copy_reference(&db, path, at("rename")).as_deref(),
            Some("\\App\\User::rename()")
        );
        assert_eq!(
            copy_reference(&db, path, at("return $this")).as_deref(),
            Some("\\App\\User::rename()")
        );
        assert_eq!(
            copy_reference(&db, path, at("$name = ''")).as_deref(),
            Some("\\App\\User::$name")
        );
        assert_eq!(
            copy_reference(&db, path, at("ADMIN")).as_deref(),
            Some("\\App\\User::ADMIN")
        );
        assert_eq!(
            copy_reference(&db, path, at("helper")).as_deref(),
            Some("\\App\\helper()")
        );
        assert_eq!(
            copy_reference(&db, path, at("LIMIT")).as_deref(),
            Some("\\App\\LIMIT")
        );
        let code = "<?php namespace App\\Http;\nuse App\\User;\nUser::find(1)->posts();\n";
        db.set_overlay("/p/c.php", code);
        let c = Path::new("/p/c.php");
        assert_eq!(
            copy_reference(
                &db,
                c,
                TextSize::new(code.find("posts").unwrap() as u32 + 1)
            )
            .as_deref(),
            Some("\\App\\User::posts()")
        );
        assert_eq!(
            reference_paste(&db, "\\App\\User::rename()"),
            Some(("User::rename()".into(), "use".into(), "App\\User".into()))
        );
        assert_eq!(
            reference_paste(&db, "\\App\\helper()"),
            Some((
                "helper()".into(),
                "use function".into(),
                "App\\helper".into()
            ))
        );
        assert_eq!(
            reference_paste(&db, "\\App\\LIMIT"),
            Some(("LIMIT".into(), "use const".into(), "App\\LIMIT".into()))
        );
        assert_eq!(
            reference_paste(&db, "\\App\\User"),
            Some(("User".into(), "use".into(), "App\\User".into()))
        );
        assert_eq!(reference_paste(&db, "not a reference"), None);
    }

    #[test]
    fn imports_for_pasted_code() {
        let db = db(&[
            ("/p/User.php", LIB),
            (
                "/p/Other.php",
                "<?php namespace Lib;\nclass Mailer {}\nclass Post {}\n",
            ),
        ]);
        let source_text = "<?php namespace App\\Jobs;\nuse App\\User;\nuse Lib\\Mailer;\n";
        let source = NameContext::at(&parse(source_text).syntax_node(), TextSize::of(source_text));
        let pasted =
            "$u = new User();\n$m = Mailer::create();\nif ($x instanceof \\Throwable) {}\n";
        let target = "<?php namespace App\\Http;\nuse Lib\\Mailer;\n\n";
        let options = PasteImportOptions::default();
        let fqns = |imports: Vec<PasteImport>| -> Vec<String> {
            imports.into_iter().map(|i| i.fqn).collect()
        };
        assert_eq!(
            fqns(paste_imports(
                &db,
                Some(&source),
                pasted,
                target,
                target.len(),
                &options
            )),
            vec!["App\\User".to_string()]
        );
        // Without the copied context: unique short names from the index.
        assert_eq!(
            fqns(paste_imports(
                &db,
                None,
                "new Posts(); new Post(); new Mailer();",
                "<?php namespace X;\n",
                20,
                &options
            )),
            vec!["App\\Posts".to_string(), "Lib\\Mailer".to_string()]
        );
        // The exclusion list hides whole namespaces.
        let excluded = PasteImportOptions {
            excluded: vec!["\\Lib".into()],
            ..PasteImportOptions::default()
        };
        assert_eq!(
            fqns(paste_imports(
                &db,
                None,
                "new Posts(); new Mailer();",
                "<?php namespace X;\n",
                20,
                &excluded
            )),
            vec!["App\\Posts".to_string()]
        );
    }

    #[test]
    fn imports_for_pasted_functions_and_constants() {
        let db = db(&[
            ("/p/User.php", LIB),
            (
                "/p/stubs/standard.php",
                "<?php\nfunction strlen(string $s): int {}\nconst PHP_EOL = \"\\n\";\nfunction helper() {}\n",
            ),
        ]);
        let pasted = "$n = strlen($x) . PHP_EOL;\nhelper(LIMIT);\necho \\strlen('a');\n";
        let target = "<?php namespace App\\Http;\n\n";
        // Without "prefer FQN": global names fall back at runtime, `helper`
        // is ambiguous (global and App\helper) and LIMIT is unique.
        let imports = paste_imports(&db, None, pasted, target, target.len(), &Default::default());
        assert_eq!(
            imports,
            vec![PasteImport {
                role: NameRole::Constant,
                fqn: "App\\LIMIT".into(),
                qualify: vec![],
            }]
        );
        assert_eq!(imports[0].use_kind(), "use const");
        assert_eq!(imports[0].label(), "use const App\\LIMIT;");
        // With the copied context the source namespace decides `helper`.
        let source_text = "<?php namespace App;\n";
        let source = NameContext::at(&parse(source_text).syntax_node(), TextSize::of(source_text));
        let imports = paste_imports(
            &db,
            Some(&source),
            pasted,
            target,
            target.len(),
            &PasteImportOptions {
                fqn_global_functions: true,
                excluded: vec![],
            },
        );
        let rows: Vec<(NameRole, &str, &[usize])> = imports
            .iter()
            .map(|i| (i.role, i.fqn.as_str(), i.qualify.as_slice()))
            .collect();
        let strlen = pasted.find("strlen").unwrap();
        let eol = pasted.find("PHP_EOL").unwrap();
        assert_eq!(
            rows,
            vec![
                (NameRole::Function, "strlen", &[strlen][..]),
                (NameRole::Constant, "PHP_EOL", &[eol][..]),
                (NameRole::Function, "App\\helper", &[][..]),
                (NameRole::Constant, "App\\LIMIT", &[][..]),
            ]
        );
        assert_eq!(
            imports[0].label(),
            "\\strlen (global function, fully qualified)"
        );
        assert_eq!(imports[2].use_kind(), "use function");
        // Same namespace, an existing import and a file without namespace need nothing.
        let same = "<?php namespace App;\nuse function strlen;\n";
        assert!(paste_imports(
            &db,
            Some(&source),
            pasted,
            same,
            same.len(),
            &Default::default()
        )
        .is_empty());
        let global = "<?php\n";
        assert_eq!(
            paste_imports(
                &db,
                Some(&source),
                pasted,
                global,
                global.len(),
                &Default::default()
            )
            .iter()
            .map(|i| i.fqn.as_str())
            .collect::<Vec<_>>(),
            vec!["App\\helper", "App\\LIMIT"]
        );
    }
}
