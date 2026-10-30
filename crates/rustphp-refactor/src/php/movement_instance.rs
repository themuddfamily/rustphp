//! Transfer an instance implementation to an existing receiver's concrete
//! class. Receiver syntax is `parameter`, `$parameter`, `this->field`, or
//! `$this->field`. A compatibility forwarder is retained by default.
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::model::{ClassInfo, ClassKind, Visibility};
use rustphp_semantic::php::names::{compact_text, NameContext, NameRole};
use rustphp_semantic::php::{resolve_at, type_at, MemberKind, PhpType, Resolved};
use rustphp_syntax::php::ast::{self, FunctionLike, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use crate::php::members::{class_node, insert_member, member_text};
use crate::php::syntax::{
    indent_at, indent_unit, kind, sig_tokens, statement_deletion, trimmed_range,
};
use crate::php::{is_identifier, EditSet, PhpRefactoring, PhpWorkspace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveInstanceOptions {
    pub keep_forwarder: bool,
}
impl Default for MoveInstanceOptions {
    fn default() -> Self {
        Self {
            keep_forwarder: true,
        }
    }
}

#[derive(Clone, Debug)]
enum Receiver {
    Parameter { name: String, index: usize },
    Field { name: String, public: bool },
}
impl Receiver {
    fn name(&self) -> &str {
        match self {
            Self::Parameter { name, .. } | Self::Field { name, .. } => name,
        }
    }
    fn field(&self) -> bool {
        matches!(self, Self::Field { .. })
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn single_class(ty: &PhpType) -> Option<&str> {
    match ty {
        PhpType::Named { fqn, args } if args.is_empty() => Some(fqn),
        _ => None,
    }
}
fn variable(node: &PhpSyntaxNode) -> Option<String> {
    ast::Variable::cast(node.clone()).map(|v| v.name())
}
fn selected_field(node: &PhpSyntaxNode, name: &str) -> bool {
    ast::PropertyFetch::cast(node.clone()).is_some_and(|p| {
        p.name().is_some_and(|n| n.name() == name)
            && p.object()
                .is_some_and(|o| variable(o.syntax()).as_deref() == Some("this"))
    })
}
fn contains(r: TextRange, node: &PhpSyntaxNode) -> bool {
    r.contains_range(node.text_range())
}
fn apply_fragment(
    text: &str,
    range: TextRange,
    edits: &[(TextRange, String)],
) -> Result<String, String> {
    let edits = edits
        .iter()
        .filter(|(at, _)| range.contains_range(*at))
        .map(|(at, value)| {
            (
                TextRange::new(at.start() - range.start(), at.end() - range.start()),
                value.clone(),
            )
        })
        .collect::<Vec<_>>();
    rustphp_syntax::printer::apply_text_edits(&text[range], &edits)
        .map_err(|e| format!("Cannot construct moved method: {e:?}"))
}
fn strict(root: &PhpSyntaxNode) -> Result<bool, String> {
    let mut result = false;
    for item in root
        .descendants()
        .filter(|n| kind(n) == Some(N::DeclareItem))
    {
        let compact = sig_tokens(&item)
            .map(|t| t.text().to_string())
            .collect::<String>();
        if let Some(value) = compact.strip_prefix("strict_types=") {
            result = match value {
                "0" => false,
                "1" => true,
                _ => return Err("Cannot determine strict_types for a moved method".into()),
            };
        }
    }
    Ok(result)
}
fn fresh_source(method: &PhpSyntaxNode) -> String {
    let variables = sig_tokens(method)
        .filter(|t| t.kind() == T::Variable)
        .map(|t| t.text().trim_start_matches('$').to_string())
        .collect::<Vec<_>>();
    (0..)
        .map(|i| {
            if i == 0 {
                "source".into()
            } else {
                format!("source{i}")
            }
        })
        .find(|name| !variables.contains(name))
        .unwrap()
}

fn field_initialized(class: &PhpSyntaxNode, name: &str, target: &str, names: &NameContext) -> bool {
    let Some(constructor) = class
        .descendants()
        .filter_map(ast::MethodDecl::cast)
        .filter(|m| {
            m.syntax()
                .ancestors()
                .find_map(ast::ClassLike::cast)
                .is_some_and(|owner| owner.syntax() == class)
        })
        .find(|m| {
            m.name()
                .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct"))
        })
    else {
        return false;
    };
    let function = FunctionLike::MethodDecl(constructor.clone());
    let params = function.params().collect::<Vec<_>>();
    let known_param = |name: &str| {
        params.iter().any(|p| {
            p.name().as_deref() == Some(name)
                && !p.by_ref()
                && p.ty().is_some_and(|ty| {
                    let compact = compact_text(ty.syntax());
                    names
                        .resolve_class_name(&compact)
                        .eq_ignore_ascii_case(target)
                })
        })
    };
    if params
        .iter()
        .any(|p| p.name().as_deref() == Some(name) && p.is_promoted() && known_param(name))
    {
        return true;
    }
    let Some(statement) = constructor.body().and_then(|b| b.statements().next()) else {
        return false;
    };
    let Some(assign) = ast::ExprStmt::cast(statement.syntax().clone())
        .and_then(|s| s.expr())
        .and_then(|e| ast::AssignExpr::cast(e.syntax().clone()))
    else {
        return false;
    };
    !assign.by_ref()
        && assign.op().is_some_and(|op| op.kind() == T::Eq)
        && assign
            .target()
            .is_some_and(|t| selected_field(t.syntax(), name))
        && assign
            .value()
            .and_then(|e| variable(e.syntax()))
            .is_some_and(|name| known_param(&name))
}

fn initializes_parent_receiver(ws: &PhpWorkspace, descendant: &str, source: &str) -> bool {
    let mut current = descendant.to_string();
    for _ in 0..64 {
        let Some(constructor) =
            ws.db
                .member(&PhpType::named(&current), MemberKind::Method, "__construct")
        else {
            return false;
        };
        if constructor.class.fqn.eq_ignore_ascii_case(source) {
            return true;
        }
        let Some((_, node)) = class_node(ws, &constructor.class.fqn) else {
            return false;
        };
        let Some(method) = node
            .children()
            .find(|n| kind(n) == Some(N::MemberList))
            .into_iter()
            .flat_map(|n| n.children())
            .filter_map(ast::MethodDecl::cast)
            .find(|m| {
                m.name()
                    .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct"))
            })
        else {
            return false;
        };
        let Some(statement) = method.body().and_then(|body| body.statements().next()) else {
            return false;
        };
        let Some(call) = ast::ExprStmt::cast(statement.syntax().clone())
            .and_then(|s| s.expr())
            .and_then(|e| ast::StaticCall::cast(e.syntax().clone()))
        else {
            return false;
        };
        if call
            .class()
            .is_none_or(|class| !compact_text(&class).eq_ignore_ascii_case("parent"))
            || call
                .name()
                .is_none_or(|n| !n.name().eq_ignore_ascii_case("__construct"))
        {
            return false;
        }
        let Some(args) = call.args() else {
            return false;
        };
        if args.is_first_class_callable()
            || args.is_partial_application()
            || args.args().any(|arg| {
                arg.is_spread() || arg.value().is_none_or(|value| !stable(value.syntax()))
            })
        {
            return false;
        }
        let Some(parent) = constructor.class.parent.as_ref() else {
            return false;
        };
        current = parent.clone();
    }
    false
}

/// True only for expressions whose evaluation cannot mutate another argument
/// or invoke a property hook, method, constructor or user conversion.
fn stable(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::Variable) => true,
        Some(N::PrefixExpr) => ast::PrefixExpr::cast(node.clone()).is_some_and(|prefix| {
            prefix
                .op()
                .is_some_and(|op| matches!(op.kind().token(), Some(T::Plus | T::Minus)))
                && prefix.operand().is_some_and(|value| {
                    ast::Literal::cast(value.syntax().clone()).is_some_and(|literal| {
                        matches!(
                            literal.kind(),
                            Some(ast::LiteralKind::Int | ast::LiteralKind::Float)
                        )
                    })
                })
        }),
        Some(N::Literal) => ast::Literal::cast(node.clone()).is_some_and(|l| {
            matches!(
                l.kind(),
                Some(ast::LiteralKind::Int | ast::LiteralKind::Float | ast::LiteralKind::String)
            )
        }),
        Some(N::ConstFetch) => matches!(
            compact_text(node).to_ascii_lowercase().as_str(),
            "null" | "true" | "false"
        ),
        Some(N::ParenExpr) => node
            .children()
            .find_map(ast::Expr::cast)
            .is_some_and(|e| stable(e.syntax())),
        _ => false,
    }
}

fn unsafe_binding(node: &PhpSyntaxNode) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    if matches!(
        kind(&parent),
        Some(
            N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::MethodCall
                | N::NullsafeMethodCall
                | N::ArrayDimFetch
        )
    ) && parent.first_child().as_ref() == Some(node)
    {
        return false;
    }
    for ancestor in node
        .ancestors()
        .skip(1)
        .take_while(|n| !matches!(kind(n), Some(N::ExprStmt | N::ReturnStmt | N::Block)))
    {
        if let Some(assign) = ast::AssignExpr::cast(ancestor.clone()) {
            if assign.target().is_some_and(|target| {
                target
                    .syntax()
                    .text_range()
                    .contains_range(node.text_range())
            }) {
                return true;
            }
        }
        if kind(&ancestor) == Some(N::ForeachStmt)
            && ancestor
                .children()
                .filter(|n| ast::Expr::can_cast(n.kind()))
                .skip(1)
                .any(|target| target.text_range().contains_range(node.text_range()))
        {
            return true;
        }
    }
    if let Some(assign) = ast::AssignExpr::cast(parent.clone()) {
        return assign.by_ref() || assign.target().is_some_and(|t| t.syntax() == node);
    }
    parent
        .ancestors()
        .take_while(|n| !matches!(kind(n), Some(N::ExprStmt | N::ReturnStmt | N::Block)))
        .any(|n| {
            matches!(
                kind(&n),
                Some(
                    N::Arg
                        | N::UnsetStmt
                        | N::GlobalStmt
                        | N::StaticVar
                        | N::PrefixExpr
                        | N::PostfixExpr
                )
            )
        })
        || kind(&parent) == Some(N::ForeachStmt)
            && parent
                .children()
                .filter(|n| ast::Expr::can_cast(n.kind()))
                .skip(1)
                .any(|n| n == *node)
}

fn argument_by_value(ws: &PhpWorkspace, path: &Path, node: &PhpSyntaxNode) -> bool {
    let Some(argument) = node.ancestors().find_map(ast::Arg::cast) else {
        return false;
    };
    let Some(mut value) = argument.value().map(|value| value.syntax().clone()) else {
        return false;
    };
    while kind(&value) == Some(N::ParenExpr) {
        let Some(inner) = value.children().find_map(ast::Expr::cast) else {
            return false;
        };
        value = inner.syntax().clone();
    }
    if &value != node {
        return true;
    }
    let Some(list) = argument.syntax().parent().and_then(ast::ArgList::cast) else {
        return false;
    };
    let Some(call) = list.syntax().parent() else {
        return false;
    };
    let name = call
        .children()
        .filter(|n| matches!(kind(n), Some(N::Name | N::Identifier)))
        .last();
    let Some(resolved) = name.and_then(|name| resolve_at(ws.db, path, name.text_range().start()))
    else {
        return false;
    };
    let params = match resolved {
        Resolved::Function {
            function: Some(function),
            ..
        } => function.params.clone(),
        Resolved::Member(member) => match member.method {
            Some(method) => method.params,
            None => return false,
        },
        Resolved::Class { fqn, .. } => match ws
            .db
            .member(&PhpType::named(fqn), MemberKind::Method, "__construct")
            .and_then(|member| member.method)
        {
            Some(method) => method.params,
            None => return false,
        },
        Resolved::Function {
            fqn,
            function: None,
        } if matches!(
            fqn.trim_start_matches('\\'),
            "get_class"
                | "get_parent_class"
                | "get_object_vars"
                | "spl_object_id"
                | "spl_object_hash"
                | "is_a"
                | "is_subclass_of"
        ) =>
        {
            return true
        }
        _ => return false,
    };
    let index = argument
        .name()
        .and_then(|name| params.iter().position(|param| param.name == name.name()))
        .or_else(|| {
            list.args()
                .position(|arg| arg.syntax() == argument.syntax())
        });
    index
        .and_then(|index| {
            params
                .get(index)
                .or_else(|| params.last().filter(|param| param.variadic))
        })
        .is_some_and(|param| !param.by_ref)
}

fn qualify_name(
    ws: &PhpWorkspace,
    path: &Path,
    node: &PhpSyntaxNode,
    names: &NameContext,
    source: &str,
) -> Result<Option<String>, String> {
    let written = compact_text(node);
    let lower = written.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true"
            | "false"
            | "null"
            | "array"
            | "callable"
            | "bool"
            | "float"
            | "int"
            | "string"
            | "iterable"
            | "object"
            | "mixed"
            | "void"
            | "never"
    ) {
        return Ok(None);
    }
    if matches!(lower.as_str(), "self" | "static") {
        return Ok(Some(format!("\\{source}")));
    }
    if lower == "parent" {
        return Err("Parent binding cannot be transferred to another class".into());
    }
    let resolved = resolve_at(ws.db, path, node.text_range().start());
    let fqn = match resolved {
        Some(Resolved::Class { fqn, .. }) => fqn,
        Some(Resolved::Function { fqn, function }) => {
            if function.is_none() && !written.starts_with('\\') {
                let candidates = names.resolve_function_or_constant(&written, NameRole::Function);
                if candidates.len() > 1 {
                    return Err(format!(
                        "Cannot prove namespace fallback for function '{written}'"
                    ));
                }
            }
            fqn
        }
        Some(Resolved::Constant { fqn, constant }) => {
            if constant.is_none()
                && !written.starts_with('\\')
                && names
                    .resolve_function_or_constant(&written, NameRole::Constant)
                    .len()
                    > 1
            {
                return Err(format!(
                    "Cannot prove namespace fallback for constant '{written}'"
                ));
            }
            fqn
        }
        _ => names.resolve_class_name(&written),
    };
    Ok(Some(format!("\\{}", fqn.trim_start_matches('\\'))))
}

fn type_prefix(text: &str) -> usize {
    let mut depth = 0i32;
    let mut quoted = None;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if let Some(q) = quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quoted = None;
            }
            continue;
        }
        if matches!(c, '\'' | '"') {
            quoted = Some(c);
            continue;
        }
        if matches!(c, '<' | '(' | '{' | '[') {
            depth += 1;
        } else if matches!(c, '>' | ')' | '}' | ']') {
            depth -= 1;
        }
        if c.is_whitespace() && depth == 0 {
            let before = text[..i].trim_end().chars().last();
            let next = text[i..].trim_start().chars().next();
            if !matches!(before, Some('|' | '&' | ':')) && !matches!(next, Some('|' | '&')) {
                return i;
            }
        }
    }
    text.len()
}
fn qualify_doc_type(text: &str, names: &NameContext, source: &str) -> Result<String, String> {
    if text.contains(" is ") {
        return Err("Conditional PHPDoc types cannot be moved safely".into());
    }
    let mut result = String::new();
    let mut at = 0;
    while at < text.len() {
        let c = text[at..].chars().next().unwrap();
        if matches!(c, '\'' | '"') {
            let start = at;
            at += c.len_utf8();
            let mut escaped = false;
            while at < text.len() {
                let next = text[at..].chars().next().unwrap();
                at += next.len_utf8();
                if escaped {
                    escaped = false;
                } else if next == '\\' {
                    escaped = true;
                } else if next == c {
                    break;
                }
            }
            result.push_str(&text[start..at]);
            continue;
        }
        if c == '$' {
            let end = text[at + 1..]
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .map_or(text.len(), |i| at + 1 + i);
            let word = &text[at..end];
            if word == "$this" {
                result.push_str(&format!("\\{source}"));
            } else {
                result.push_str(word);
            }
            at = end;
            continue;
        }
        if c == '\\' || c == '_' || c.is_alphabetic() || !c.is_ascii() {
            let end = text[at..]
                .find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '\\' | '-'))
                .map_or(text.len(), |i| at + i);
            let word = &text[at..end];
            let tail = text[end..].trim_start();
            let keyword = rustphp_semantic::php::types::keyword_type(word).is_some()
                || matches!(word, "min" | "max" | "key-of" | "value-of");
            if matches!(word.to_ascii_lowercase().as_str(), "self" | "static") {
                result.push_str(&format!("\\{source}"));
            } else if word.eq_ignore_ascii_case("parent") {
                return Err("Parent PHPDoc binding cannot be moved".into());
            } else if keyword
                || tail.starts_with(':') && !tail.starts_with("::")
                || tail.starts_with("?:")
                || text[..at].ends_with("::")
            {
                result.push_str(word);
            } else {
                result.push('\\');
                result.push_str(names.resolve_class_name(word).trim_start_matches('\\'));
            }
            at = end;
            continue;
        }
        result.push(c);
        at += c.len_utf8();
    }
    Ok(result)
}

fn moved_doc(
    doc: &str,
    names: &NameContext,
    source: &str,
    receiver: &Receiver,
    source_name: Option<&str>,
) -> Result<String, String> {
    let mut lines = Vec::new();
    for line in doc.lines() {
        let Some(at) = line.find('@') else {
            lines.push(line.to_string());
            continue;
        };
        if line[at + 1..].contains('@') {
            return Err("Multiple PHPDoc tags on one line cannot be moved safely".into());
        }
        let tag_end = line[at..]
            .find(char::is_whitespace)
            .map_or(line.len(), |i| at + i);
        let tag = line[at + 1..tag_end]
            .trim_start_matches("phpstan-")
            .trim_start_matches("psalm-");
        if tag.starts_with("template") {
            return Err("Generic method PHPDoc cannot be moved safely".into());
        }
        if !matches!(tag, "param" | "return" | "throws" | "var") {
            lines.push(line.to_string());
            continue;
        }
        let start = tag_end + (line[tag_end..].len() - line[tag_end..].trim_start().len());
        let rest = &line[start..];
        let type_end = if tag == "param" {
            rest.find('$')
                .map(|i| rest[..i].trim_end().len())
                .unwrap_or_else(|| type_prefix(rest))
        } else {
            type_prefix(rest)
        };
        let mut updated = format!(
            "{}{}{}",
            &line[..start],
            qualify_doc_type(&rest[..type_end], names, source)?,
            &rest[type_end..]
        );
        if tag == "param" && !receiver.field() {
            let needle = format!("${}", receiver.name());
            if rest[type_end..].starts_with(char::is_whitespace)
                && rest[type_end..]
                    .trim_start()
                    .strip_prefix(&needle)
                    .is_some_and(|suffix| {
                        suffix
                            .chars()
                            .next()
                            .is_none_or(|c| !c.is_alphanumeric() && c != '_')
                    })
            {
                if let Some(source_name) = source_name {
                    updated = format!(
                        "{}\\{} ${}{}",
                        &line[..start],
                        source,
                        source_name,
                        rest[type_end..].trim_start().strip_prefix(&needle).unwrap()
                    );
                } else {
                    if line.contains("/**") {
                        lines.push("/** */".into());
                    }
                    continue;
                }
            }
        }
        lines.push(updated);
    }
    let mut result = lines.join("\n");
    if receiver.field() {
        if let Some(source_name) = source_name {
            if let Some(end) = result.rfind("*/") {
                result.insert_str(end, &format!("\n * @param \\{source} ${source_name}\n "));
            }
        }
    }
    Ok(result)
}

/// Default transfer: retain the source method as a compatibility forwarder.
pub fn move_instance_method(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target_receiver: &str,
) -> Result<PhpRefactoring, String> {
    move_instance_method_with_options(
        ws,
        path,
        offset,
        target_receiver,
        &MoveInstanceOptions::default(),
    )
}

/// Plan only; no project files or semantic overlays are changed. Removal mode
/// requires fixed source dispatch (private/final method or final class) and
/// safely rewritten known calls. Dynamic/callback/effectful uses require the
/// forwarder; unseen public API consumers are reported for review.
pub fn move_instance_method_with_options(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target_receiver: &str,
    options: &MoveInstanceOptions,
) -> Result<PhpRefactoring, String> {
    if !ws.files.iter().any(|p| p == path) {
        return Err("Library methods cannot be moved".into());
    }
    let text = ws.text(path).ok_or("Cannot read the source file")?;
    let parse = ws.db.parse(path).ok_or("Cannot parse the source file")?;
    if !parse.errors().is_empty() {
        return Err("Fix source syntax errors before moving a method".into());
    }
    let root = parse.syntax_node();
    let method = significant_token_at(&root, offset)
        .and_then(|token| token.parent_ancestors().find_map(ast::MethodDecl::cast))
        .ok_or("Place the caret inside an instance method")?;
    let function = FunctionLike::MethodDecl(method.clone());
    let body = function
        .body()
        .ok_or("An abstract method has no implementation to move")?;
    let name = function.name().ok_or("The method has no name")?.name();
    if name.starts_with("__") {
        return Err("Magic methods cannot be transferred to another receiver".into());
    }
    let source_node = match method
        .syntax()
        .ancestors()
        .take_while(|node| {
            node.kind().node() != Some(rustphp_syntax::php::PhpNodeKind::AnonymousClass)
        })
        .find_map(ast::ClassLike::cast)
    {
        Some(ast::ClassLike::ClassDecl(class)) => class,
        _ => return Err("Only concrete named class methods can be moved".into()),
    };
    let names = NameContext::at(&root, method.syntax().text_range().start());
    let source_name = ast::ClassLike::ClassDecl(source_node.clone())
        .name()
        .ok_or("Anonymous classes cannot be moved")?
        .name();
    let source_fqn = names.resolve_class_name(&source_name);
    let source = ws
        .db
        .class(&source_fqn)
        .ok_or("Cannot resolve the source class")?;
    let info = source
        .methods
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(&name))
        .ok_or("Cannot resolve the method declaration")?;
    if info.location.path != path
        || info.location.range != function.name().unwrap().syntax().text_range()
    {
        return Err("The selected method does not have a unique owned declaration".into());
    }
    if info.is_static || info.is_abstract || info.magic {
        return Err("Select an ordinary instance method implementation".into());
    }
    if !source.templates.is_empty() {
        return Err(
            "Specialize source class templates before transferring its lexical type context".into(),
        );
    }
    if !source.is_final
        && body
            .syntax()
            .descendants()
            .any(|n| kind(&n) == Some(N::Name) && compact_text(&n).eq_ignore_ascii_case("static"))
    {
        return Err(
            "Late-static body bindings cannot be transferred from a non-final source class".into(),
        );
    }
    if !info.templates.is_empty() {
        return Err("Generic methods must be specialized before moving".into());
    }
    if !options.keep_forwarder
        && !source.is_final
        && !info.is_final
        && info.visibility != Visibility::Private
    {
        return Err("Removing an overridable source method cannot preserve virtual dispatch; keep a forwarding method".into());
    }
    if !options.keep_forwarder && info.visibility != Visibility::Private {
        for ancestor in source
            .parent
            .iter()
            .chain(source.interfaces.iter())
            .chain(source.traits.iter())
        {
            if ws.db.class(ancestor).is_none()
                || ws
                    .db
                    .member(&PhpType::named(ancestor), MemberKind::Method, &name)
                    .is_some()
            {
                return Err("Removing this entry point would break or reveal an inherited/interface/trait method contract; keep a forwarding method".into());
            }
        }
    }
    if !options.keep_forwarder
        && !source.is_final
        && info
            .declared_return
            .as_ref()
            .is_some_and(|ty| matches!(ty, PhpType::Static))
    {
        return Err("A non-final source's static return contract requires the original forwarding entry point".into());
    }
    if method.syntax().descendants().any(|n| {
        matches!(
            kind(&n),
            Some(
                N::AttributeGroup
                    | N::Closure
                    | N::ArrowFunction
                    | N::FunctionDecl
                    | N::AnonymousClass
                    | N::YieldExpr
                    | N::YieldFromExpr
                    | N::IncludeExpr
                    | N::EvalExpr
                    | N::VariableVariable
            )
        )
    }) {
        return Err("Attributes, nested bindings, generators and dynamic local scopes need an explicit binding rewrite before transfer".into());
    }
    let params = function.params().collect::<Vec<_>>();
    if params.iter().any(|param| param.is_variadic()) {
        return Err("Variadic named keys can collide with the new source binding; specialize the variadic signature before moving".into());
    }

    let receiver_text = target_receiver.trim();
    let receiver_text = receiver_text.strip_prefix('$').unwrap_or(receiver_text);
    let (receiver, target_fqn) = if let Some(field) = receiver_text.strip_prefix("this->") {
        if !is_identifier(field) {
            return Err("Use this->field for an existing source field".into());
        }
        let property = source
            .properties
            .iter()
            .find(|p| p.name == field && !p.is_static && !p.magic)
            .ok_or("The receiver field must be a declared instance property")?;
        if source_node
            .syntax()
            .descendants()
            .filter_map(ast::PropertyDecl::cast)
            .any(|p| {
                p.items().any(|item| item.name().as_deref() == Some(field))
                    && p.hooks().next().is_some()
            })
        {
            return Err("Hooked receiver fields can change evaluation timing and cannot be used for this move".into());
        }
        if !(property.readonly || source.is_readonly) {
            return Err("The receiver field must be readonly so forwarding does not change which object is used".into());
        }
        let target = single_class(&property.ty)
            .ok_or("The receiver field must have one non-null concrete class type")?;
        if property
            .declared
            .as_ref()
            .and_then(single_class)
            .is_none_or(|declared| !declared.eq_ignore_ascii_case(target))
        {
            return Err(
                "The receiver field needs a matching non-null native class declaration".into(),
            );
        }
        if !field_initialized(source_node.syntax(), field, target, &names) {
            return Err("Prove receiver initialization with a promoted readonly field or the first constructor assignment from a non-null typed parameter".into());
        }
        (
            Receiver::Field {
                name: field.into(),
                public: property.visibility == Visibility::Public,
            },
            target.to_string(),
        )
    } else {
        if !is_identifier(receiver_text) {
            return Err("Use a parameter name or this->field as the target receiver".into());
        }
        let index = params
            .iter()
            .position(|p| p.name().as_deref() == Some(receiver_text))
            .ok_or("The target receiver is not an existing method parameter")?;
        let parameter = &params[index];
        if parameter.by_ref() || parameter.is_variadic() || parameter.default().is_some() {
            return Err(
                "The target parameter must be required, non-variadic and passed by value".into(),
            );
        }
        let ty = &info
            .params
            .get(index)
            .ok_or("Cannot infer the receiver parameter")?
            .ty;
        let inferred = single_class(ty)
            .ok_or("The receiver parameter must have one non-null concrete class type")?;
        if parameter.ty().is_none_or(|ty| {
            !names
                .resolve_class_name(&compact_text(ty.syntax()))
                .eq_ignore_ascii_case(inferred)
        }) {
            return Err("The receiver parameter needs a matching non-null native class declaration; PHPDoc alone does not guarantee its runtime receiver".into());
        }
        (
            Receiver::Parameter {
                name: receiver_text.into(),
                index,
            },
            inferred.to_string(),
        )
    };
    if receiver.field() {
        for file in ws.files {
            if let Some(model) = ws.db.file_model(file) {
                for descendant in &model.classes {
                    if !descendant.fqn.eq_ignore_ascii_case(&source.fqn)
                        && ws.db.is_subclass(&descendant.fqn, &source.fqn)
                        && !initializes_parent_receiver(ws, &descendant.fqn, &source.fqn)
                    {
                        return Err(format!("Subclass '{}' does not prove initialization of the inherited readonly receiver before use",descendant.fqn));
                    }
                }
            }
        }
    }
    if target_fqn.eq_ignore_ascii_case(&source.fqn) {
        return Err("The receiver already belongs to the source class".into());
    }
    let target = ws
        .db
        .class(&target_fqn)
        .ok_or("Cannot resolve the receiver class")?;
    if target.kind != ClassKind::Class || !target.templates.is_empty() {
        return Err("The target must be a class without unresolved class templates".into());
    }
    for file in ws.files {
        if let Some(model) = ws.db.file_model(file) {
            for descendant in &model.classes {
                if !descendant.fqn.eq_ignore_ascii_case(&target_fqn)
                    && ws.db.is_subclass(&descendant.fqn, &target_fqn)
                    && ws
                        .db
                        .member(&PhpType::named(&descendant.fqn), MemberKind::Method, &name)
                        .is_some()
                {
                    return Err(format!("Target descendant '{}' already provides method '{name}'; moving would change virtual dispatch",descendant.fqn));
                }
            }
        }
    }
    if ws
        .db
        .member(&PhpType::named(&target_fqn), MemberKind::Method, &name)
        .is_some()
    {
        return Err(format!(
            "{} already declares or inherits method '{name}'",
            target.fqn
        ));
    }
    let (target_path, target_node) =
        class_node(ws, &target_fqn).ok_or("Cannot find the target class body")?;
    if !ws.files.contains(&target_path) {
        return Err("The receiver class is outside the editable workspace".into());
    }
    let target_text = ws
        .text(&target_path)
        .ok_or("Cannot read the target class file")?;
    let target_parse = ws
        .db
        .parse(&target_path)
        .ok_or("Cannot parse the target class file")?;
    if !target_parse.errors().is_empty() {
        return Err("Fix target syntax errors before moving a method".into());
    }
    if strict(&root)? != strict(&target_parse.syntax_node())? {
        return Err("Source and target strict_types must match to preserve argument coercion inside the moved body".into());
    }
    for class in [&source, &target] {
        let count = ws
            .files
            .iter()
            .filter_map(|path| ws.db.file_model(path))
            .flat_map(|model| model.classes.clone())
            .filter(|c| c.fqn.eq_ignore_ascii_case(&class.fqn))
            .count();
        if count != 1 {
            return Err(format!(
                "Class '{}' does not have a unique owned declaration",
                class.fqn
            ));
        }
    }
    let parameter_list = method
        .syntax()
        .children()
        .find(|n| kind(n) == Some(N::ParamList))
        .ok_or("Cannot find the parameter list")?;
    if parameter_list
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| matches!(t.kind().token(), Some(T::Comment | T::DocComment)))
    {
        return Err(
            "Move parameter-list comments into PHPDoc before transferring the signature".into(),
        );
    }
    if !receiver.field()
        && body
            .syntax()
            .descendants()
            .filter(|n| matches!(kind(n), Some(N::CatchClause | N::StaticVar | N::GlobalStmt)))
            .any(|binding| {
                ast::significant_tokens(&binding).any(|token| {
                    token.kind() == T::Variable
                        && token.text().trim_start_matches('$') == receiver.name()
                })
            })
    {
        return Err(
            "The receiver parameter is rebound by catch, global or static declaration".into(),
        );
    }
    let mut local = Vec::<(TextRange, String)>::new();
    let mut covered = Vec::<TextRange>::new();
    let source_var = fresh_source(method.syntax());
    // Retain the original receiver for the entire invocation, even when the
    // implementation only mentions the target. Dropping its last temporary
    // reference could otherwise move destructor execution across the body.
    let needs_source = true;
    for node in body.syntax().descendants() {
        if receiver.field() && selected_field(&node, receiver.name()) {
            if unsafe_binding(&node) && !argument_by_value(ws, path, &node) {
                return Err("The receiver field is rebound or escapes by reference".into());
            }
            covered.push(node.text_range());
            local.push((node.text_range(), "$this".into()));
        }
    }
    for node in body.syntax().descendants() {
        if covered.iter().any(|r| contains(*r, &node)) {
            continue;
        }
        if node.parent().is_some_and(|p| {
            kind(&p) == Some(N::StaticPropertyFetch) && p.first_child().as_ref() != Some(&node)
        }) {
            continue;
        }
        if let Some(var) = variable(&node) {
            if !receiver.field() && var == receiver.name() {
                if unsafe_binding(&node) && !argument_by_value(ws, path, &node) {
                    return Err("The receiver parameter is rebound, referenced or passed as an argument; its binding cannot become this".into());
                }
                local.push((node.text_range(), "$this".into()));
            } else if var == "this" {
                if unsafe_binding(&node) && !argument_by_value(ws, path, &node) {
                    return Err("The source receiver may escape or be rebound by reference".into());
                }
                local.push((node.text_range(), format!("${source_var}")));
            }
        }
    }
    // Resolve member accesses before moving lexical class scope. Private or
    // protected source dependencies are never silently made public.
    for node in method.syntax().descendants() {
        if receiver.field() && selected_field(&node, receiver.name()) {
            continue;
        }
        let member_name = match kind(&node) {
            Some(N::MethodCall | N::NullsafeMethodCall) => {
                node.children().find_map(ast::Identifier::cast)
            }
            Some(
                N::StaticCall | N::PropertyFetch | N::NullsafePropertyFetch | N::ClassConstFetch,
            ) => node.children().filter_map(ast::Identifier::cast).last(),
            _ => continue,
        }
        .ok_or("Dynamic member names cannot be moved between class scopes")?;
        if kind(&node) == Some(N::ClassConstFetch)
            && member_name.name().eq_ignore_ascii_case("class")
        {
            continue;
        }
        let resolved = resolve_at(ws.db, path, member_name.syntax().text_range().start());
        let Some(Resolved::Member(member)) = resolved else {
            return Err(format!(
                "Cannot prove visibility of member '{}'",
                member_name.name()
            ));
        };
        if member.magic {
            return Err(
                "Magic or augmented members do not prove lexical visibility for this move".into(),
            );
        }
        if member.visibility != Visibility::Public {
            return Err(format!(
                "Moving would lose access to non-public member {}::{}",
                member.class.fqn, member.name
            ));
        }
        if member.class.fqn.eq_ignore_ascii_case(&source.fqn)
            && member.kind == MemberKind::Method
            && member.name.eq_ignore_ascii_case(&name)
        {
            return Err("Recursive methods require an explicit recursive-call transfer".into());
        }
        if kind(&node) == Some(N::StaticCall)
            && node.first_child().is_some_and(|c| {
                matches!(
                    compact_text(&c).to_ascii_lowercase().as_str(),
                    "self" | "static"
                )
            })
            && !source.is_final
        {
            return Err("Scoped calls from a non-final source have unresolved forwarding/late-static dispatch".into());
        }
        if kind(&node) == Some(N::StaticCall) && !member.is_static {
            let class = node.first_child().ok_or("Cannot resolve self call")?;
            if !matches!(
                compact_text(&class).to_ascii_lowercase().as_str(),
                "self" | "static"
            ) {
                return Err("A scoped instance call cannot be transferred safely".into());
            }
            let prefix = TextRange::new(
                class.text_range().start(),
                member_name.syntax().text_range().start(),
            );
            covered.push(prefix);
            local.push((prefix, format!("${source_var}->")));
        }
    }
    for fetch in method
        .syntax()
        .descendants()
        .filter(|n| kind(n) == Some(N::StaticPropertyFetch))
    {
        let token = sig_tokens(&fetch)
            .filter(|t| t.kind() == T::Variable)
            .last()
            .ok_or("Dynamic static properties cannot be moved")?;
        match resolve_at(ws.db, path, token.text_range().start()) {
            Some(Resolved::Member(member))
                if member.visibility == Visibility::Public && !member.magic => {}
            _ => {
                return Err(
                    "Cannot preserve non-public or unresolved static property access".into(),
                )
            }
        }
    }
    for new in method
        .syntax()
        .descendants()
        .filter(|n| kind(n) == Some(N::NewExpr))
    {
        let class = new
            .children()
            .find(|n| kind(n) == Some(N::Name))
            .ok_or("Dynamic class construction cannot preserve constructor visibility")?;
        if let Some(Resolved::Class { fqn, .. }) =
            resolve_at(ws.db, path, class.text_range().start())
        {
            if ws
                .db
                .member(&PhpType::named(fqn), MemberKind::Method, "__construct")
                .is_some_and(|m| m.visibility != Visibility::Public)
            {
                return Err(
                    "A non-public constructor is not accessible from the destination class".into(),
                );
            }
        }
    }
    for array in body
        .syntax()
        .descendants()
        .filter(|n| kind(n) == Some(N::ArrayExpr))
    {
        let items = array
            .children()
            .filter(|n| kind(n) == Some(N::ArrayItem))
            .collect::<Vec<_>>();
        if items.len() != 2
            || items.iter().enumerate().any(|(index, item)| {
                let expressions = item
                    .children()
                    .filter_map(ast::Expr::cast)
                    .collect::<Vec<_>>();
                expressions.len() > 1
                    && expressions[0]
                        .syntax()
                        .text()
                        .to_string()
                        .trim()
                        .trim_matches(['\'', '"'])
                        .parse::<usize>()
                        .ok()
                        != Some(index)
            })
        {
            continue;
        }
        let values = array
            .children()
            .filter(|n| kind(n) == Some(N::ArrayItem))
            .filter_map(|item| item.children().filter_map(ast::Expr::cast).last())
            .collect::<Vec<_>>();
        if values.len() != 2 {
            continue;
        }
        let first =
            type_at(ws.db, path, values[0].syntax().text_range().start()).unwrap_or(PhpType::Mixed);
        let class = match &first {
            PhpType::Named { fqn, .. } => Some(fqn.as_str()),
            PhpType::ClassString(Some(ty)) => single_class(ty),
            _ => None,
        };
        let second =
            type_at(ws.db, path, values[1].syntax().text_range().start()).unwrap_or(PhpType::Mixed);
        if !matches!(
            second,
            PhpType::String
                | PhpType::StringLiteral(_)
                | PhpType::NonEmptyString
                | PhpType::NonFalsyString
                | PhpType::Mixed
        ) {
            continue;
        }
        let written = values[1].syntax().text().to_string();
        let literal = ast::Literal::cast(values[1].syntax().clone())
            .filter(|l| l.kind() == Some(ast::LiteralKind::String))
            .and_then(|_| written.get(1..written.len().saturating_sub(1)))
            .filter(|name| is_identifier(name));
        let member = class.zip(literal).and_then(|(class, name)| {
            ws.db
                .member(&PhpType::named(class), MemberKind::Method, name)
        });
        if member
            .as_ref()
            .is_some_and(|member| member.visibility != Visibility::Public || member.magic)
        {
            return Err("A callable array depends on non-public source-scope access".into());
        }
        if member.is_none()
            && (class.is_some()
                || matches!(
                    first,
                    PhpType::Mixed | PhpType::String | PhpType::ClassString(_)
                ))
        {
            return Err(
                "An unresolved callable array cannot preserve lexical access checks".into(),
            );
        }
    }
    // Scope-sensitive local helpers depend on the old parameter table or
    // caller count. They cannot be emulated by simply swapping a receiver.
    for call in method
        .syntax()
        .descendants()
        .filter_map(ast::FuncCall::cast)
    {
        if call.name().is_none() {
            let ty = call
                .callee()
                .and_then(|callee| type_at(ws.db, path, callee.text_range().start()));
            if ty
                .as_ref()
                .and_then(single_class)
                .is_none_or(|class| !class.eq_ignore_ascii_case("Closure"))
            {
                return Err(
                    "Dynamic callable bindings cannot prove their original lexical access scope"
                        .into(),
                );
            }
        }
        if let Some(name_node) = call.name() {
            let called = names.resolve_function_or_constant(
                &compact_text(name_node.syntax()),
                NameRole::Function,
            );
            let name = ws
                .db
                .first_function(&called)
                .map(|f| f.fqn.clone())
                .unwrap_or_else(|| called.last().cloned().unwrap_or_default())
                .to_ascii_lowercase();
            if matches!(
                name.trim_start_matches('\\'),
                "compact"
                    | "extract"
                    | "get_defined_vars"
                    | "func_get_args"
                    | "func_get_arg"
                    | "func_num_args"
                    | "parse_str"
                    | "mb_parse_str"
                    | "forward_static_call"
                    | "forward_static_call_array"
            ) {
                return Err(format!(
                    "Local/call-frame helper '{name}' needs an explicit binding-preserving rewrite"
                ));
            }
            if !source.is_final
                && matches!(
                    name.trim_start_matches('\\'),
                    "get_class" | "get_called_class" | "get_parent_class"
                )
                && call.args().is_some_and(|args| args.args().next().is_none())
            {
                return Err("Scope-sensitive class reflection needs an explicit late-static rewrite for a non-final source".into());
            }
            if call.args().is_some_and(|args| args.args().next().is_none())
                && matches!(
                    name.trim_start_matches('\\'),
                    "get_class" | "get_called_class" | "get_parent_class"
                )
            {
                let replacement = if name.ends_with("get_parent_class") {
                    source
                        .parent
                        .as_ref()
                        .map(|parent| quote(parent))
                        .unwrap_or_else(|| "false".into())
                } else {
                    quote(&source.fqn)
                };
                covered.push(call.syntax().text_range());
                local.retain(|(r, _)| !call.syntax().text_range().contains_range(*r));
                local.push((call.syntax().text_range(), replacement));
            }
        }
    }
    // FQNs preserve both aliases and unqualified source-namespace names without
    // introducing imports that could collide with names in the destination.
    for node in method
        .syntax()
        .descendants()
        .filter(|n| kind(n) == Some(N::Name))
    {
        if covered.iter().any(|r| contains(*r, &node)) {
            continue;
        }
        if let Some(value) = qualify_name(ws, path, &node, &names, &source.fqn)? {
            local.push((node.text_range(), value));
        }
    }
    for token in sig_tokens(method.syntax()) {
        let value = match token.kind().token() {
            Some(T::ClassC) => Some(quote(&source.fqn)),
            Some(T::TraitC) => Some("''".into()),
            Some(T::MethodC) => Some(quote(&format!("{}::{name}", source.fqn))),
            Some(T::FuncC) => Some(quote(&name)),
            Some(T::File) => Some(quote(&path.to_string_lossy())),
            Some(T::Dir) => Some(quote(
                &path.parent().unwrap_or(Path::new("")).to_string_lossy(),
            )),
            Some(T::NsC) => Some(quote(&names.namespace)),
            Some(T::Line) => Some(
                (text[..usize::from(token.text_range().start())]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1)
                .to_string(),
            ),
            _ => None,
        };
        if let Some(value) = value {
            local.push((token.text_range(), value));
        }
    }
    if receiver.field()
        && !body
            .syntax()
            .descendants()
            .any(|n| selected_field(&n, receiver.name()))
    {
        return Err("The selected field is not used by this method implementation".into());
    }
    let source_param = needs_source.then_some(source_var.as_str());
    let mut moved_params = Vec::new();
    if receiver.field() && needs_source {
        moved_params.push(format!("\\{} ${source_var}", source.fqn));
    }
    for (index, param) in params.iter().enumerate() {
        if matches!(&receiver,Receiver::Parameter{index:selected,..} if *selected==index) {
            if needs_source {
                moved_params.push(format!("\\{} ${source_var}", source.fqn));
            }
        } else {
            moved_params.push(apply_fragment(&text, param.syntax().text_range(), &local)?);
        }
    }
    local.retain(|(r, _)| !parameter_list.text_range().contains_range(*r));
    local.push((
        parameter_list.text_range(),
        format!("({})", moved_params.join(", ")),
    ));
    if let Some(modifiers) = method.modifiers() {
        let written = text[modifiers.syntax().text_range()]
            .replace("private", "public")
            .replace("protected", "public");
        let written = if modifiers.modifiers().any(|m| {
            m == ast::Modifier::Public
                || m == ast::Modifier::Private
                || m == ast::Modifier::Protected
        }) {
            written
        } else {
            format!("public {written}")
        };
        local.push((modifiers.syntax().text_range(), written));
    } else {
        local.push((
            TextRange::empty(trimmed_range(method.syntax()).start()),
            "public ".into(),
        ));
    }
    let (member_range, _) = member_text(&text, method.syntax());
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == T::DocComment && member_range.contains_range(t.text_range()))
    {
        if token.text().contains("@inheritdoc") || token.text().contains("@inheritDoc") {
            return Err(
                "Expand inherited PHPDoc contracts before moving the implementation".into(),
            );
        }
        if contains(
            body.syntax().text_range(),
            &token.parent().unwrap_or_else(|| body.syntax().clone()),
        ) && token.text().contains("@var")
            && (token.text().contains("$this")
                || token.text().contains(&format!("${}", receiver.name())))
        {
            return Err(
                "Receiver-specific inline @var bindings need an explicit rewrite before moving"
                    .into(),
            );
        }
        local.push((
            token.text_range(),
            moved_doc(token.text(), &names, &source.fqn, &receiver, source_param)?,
        ));
    }
    let moved = apply_fragment(&text, member_range, &local)?;
    // Dedent using the original member's indentation before destination style
    // is applied; string literals/heredoc indentation is rejected below.
    if body
        .syntax()
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| {
            matches!(t.kind().token(), Some(T::StartHeredoc | T::InlineHtml))
                || t.text().contains('\n')
                    && matches!(
                        t.kind().token(),
                        Some(T::ConstantEncapsedString | T::EncapsedAndWhitespace)
                    )
        })
    {
        return Err(
            "Multiline strings and inline HTML cannot be reindented safely by this move".into(),
        );
    }
    let from = indent_at(&text, usize::from(member_range.start()));
    let moved = moved
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line.to_string()
            } else {
                line.strip_prefix(&from).unwrap_or(line).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut edits = EditSet::default();
    insert_member(&mut edits, &target_path, &target_text, &target_node, &moved)?;
    if options.keep_forwarder {
        let receiver_expr = match &receiver {
            Receiver::Parameter { name, .. } => format!("${name}"),
            Receiver::Field { name, .. } => format!("$this->{name}"),
        };
        let mut args = Vec::new();
        if receiver.field() && needs_source {
            args.push("$this".into());
        }
        for (index, param) in params.iter().enumerate() {
            if matches!(&receiver,Receiver::Parameter{index:selected,..} if *selected==index) {
                if needs_source {
                    args.push("$this".into());
                }
            } else {
                args.push(format!(
                    "{}${}",
                    if param.is_variadic() { "..." } else { "" },
                    param.name().ok_or("Unnamed parameter")?
                ));
            }
        }
        let return_type = function
            .return_type()
            .map(|t| compact_text(t.syntax()).to_ascii_lowercase())
            .unwrap_or_default();
        let prefix = if matches!(return_type.as_str(), "void" | "never") {
            ""
        } else {
            "return "
        };
        let indent = indent_at(&text, usize::from(trimmed_range(method.syntax()).start()));
        let unit = indent_unit(&text);
        edits.add(
            path,
            body.syntax().text_range(),
            format!(
                "{{\n{indent}{unit}{prefix}{receiver_expr}->{name}({});\n{indent}}}",
                args.join(", ")
            ),
        );
    } else {
        let start = statement_deletion(&text, method.syntax());
        edits.add(
            path,
            TextRange::new(
                member_range.start().min(start.start()),
                start.end().max(member_range.end()),
            ),
            "",
        );
    }
    let (rewritten, delegated) = rewrite_calls(
        ws,
        path,
        method.syntax().text_range(),
        &source,
        &receiver,
        &name,
        &params,
        source_param,
        &mut edits,
        options,
    )?;
    let mut warnings = vec![if options.keep_forwarder {
        format!("Rewrote {rewritten} proven calls; {delegated} effectful, nullable, callback or unresolved uses remain on the source entry point")
    } else {
        format!("Rewrote all {rewritten} proven calls; the source entry point is removed")
    }];
    if options.keep_forwarder {
        warnings.push(format!("{}::{name} remains a forwarding entry point for callers outside the editable workspace",source.fqn));
    }
    if !options.keep_forwarder && info.visibility != Visibility::Private {
        warnings.push(format!("{}::{name} is removed: update callers, subclasses and callable/reflective references outside this editable workspace before applying",source.fqn));
    }
    if info.visibility != Visibility::Public {
        warnings.push(format!("The transferred {}::{name} is public for calls from the source class and rewritten callers",target.fqn));
    }
    if !source.is_final
        && options.keep_forwarder
        && !info.is_final
        && info.visibility != Visibility::Private
    {
        warnings.push("Source virtual dispatch is preserved by retaining non-final public/protected calls on the forwarding entry point".into());
    }
    if !source.is_final && receiver.field() {
        warnings.push("Review external source subclass constructors: the readonly receiver must be initialized before invoking the forwarding method".into());
    }
    if !target.is_final {
        warnings.push(format!("Review external subclasses of {} for a method named '{name}'; project descendants were checked",target.fqn));
    }
    warnings.push("Reflection, call-stack inspection and framework annotations should be reviewed after transferring an implementation".into());
    Ok(PhpRefactoring {
        title: format!(
            "Move {}::{name} implementation to {}",
            source.fqn, target.fqn
        ),
        ops: edits.into_ops()?,
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
fn rewrite_calls(
    ws: &PhpWorkspace,
    source_path: &Path,
    original: TextRange,
    source: &ClassInfo,
    receiver: &Receiver,
    name: &str,
    params: &[ast::Param],
    source_param: Option<&str>,
    edits: &mut EditSet,
    options: &MoveInstanceOptions,
) -> Result<(usize, usize), String> {
    let mut rewritten = 0;
    let mut delegated = 0;
    for path in ws.files {
        let parse = ws
            .db
            .parse(path)
            .ok_or("Cannot read a workspace file while checking calls")?;
        let text = ws.text(path).ok_or("Cannot read workspace call sites")?;
        if !parse.errors().is_empty() && !options.keep_forwarder {
            return Err(format!(
                "Cannot prove all calls while {} has syntax errors",
                path.display()
            ));
        }
        let root = parse.syntax_node();
        for node in root.descendants() {
            if path == source_path && original.contains_range(node.text_range()) {
                if !options.keep_forwarder
                    && kind(&node) == Some(N::Literal)
                    && node
                        .text()
                        .to_string()
                        .trim_matches(['\'', '"'])
                        .eq_ignore_ascii_case(name)
                {
                    return Err("An implementation string may refer to the removed method; keep a source forwarder".into());
                }
                continue;
            }
            if matches!(
                kind(&node),
                Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
            ) {
                let identifier = node.children().filter_map(ast::Identifier::cast).last();
                let Some(identifier) = identifier else {
                    if options.keep_forwarder {
                        delegated += 1;
                        continue;
                    }
                    return Err(
                        "Dynamic method dispatch cannot be proven without a source forwarder"
                            .into(),
                    );
                };
                if !identifier.name().eq_ignore_ascii_case(name) {
                    continue;
                }
                match resolve_at(ws.db, path, identifier.syntax().text_range().start()) {
                    Some(Resolved::Member(member))
                        if !member.class.fqn.eq_ignore_ascii_case(&source.fqn) =>
                    {
                        continue
                    }
                    Some(Resolved::Member(_)) => {}
                    _ => {
                        if options.keep_forwarder {
                            delegated += 1;
                            continue;
                        }
                        return Err("An unresolved method usage requires a source forwarder".into());
                    }
                }
                let attempt = (|| -> Option<String> {
                    if kind(&node) != Some(N::MethodCall) {
                        return None;
                    }
                    let method = source
                        .methods
                        .iter()
                        .find(|method| method.name.eq_ignore_ascii_case(name))?;
                    if !source.is_final
                        && !method.is_final
                        && method.visibility != Visibility::Private
                    {
                        return None;
                    }
                    if !source.is_final
                        && method
                            .declared_return
                            .as_ref()
                            .is_some_and(|ty| matches!(ty, PhpType::Static))
                    {
                        return None;
                    }

                    let object = node.children().find_map(ast::Expr::cast)?;
                    let object_type = type_at(ws.db, path, object.syntax().text_range().start())?;
                    if single_class(&object_type).is_none_or(|class| {
                        !class.eq_ignore_ascii_case(&source.fqn)
                            && !ws.db.is_subclass(class, &source.fqn)
                    }) || !stable(object.syntax())
                    {
                        return None;
                    }
                    if let Receiver::Field { public: false, .. } = receiver {
                        let class = node.ancestors().find_map(ast::ClassDecl::cast)?;
                        let written = ast::ClassLike::ClassDecl(class.clone()).name()?.name();
                        let ctx = NameContext::at(&root, class.syntax().text_range().start());
                        if !ctx
                            .resolve_class_name(&written)
                            .eq_ignore_ascii_case(&source.fqn)
                        {
                            return None;
                        }
                    }
                    let args = node.children().find_map(ast::ArgList::cast)?;
                    if args.is_first_class_callable() || args.is_partial_application() {
                        return None;
                    }
                    if args
                        .syntax()
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                        .any(|t| matches!(t.kind().token(), Some(T::Comment | T::DocComment)))
                    {
                        return None;
                    }
                    let has_positional = args.args().any(|arg| arg.name().is_none());
                    let actual = args.args().collect::<Vec<_>>();
                    let mut bound = Vec::new();
                    let mut positional = 0;
                    let mut selected = None;
                    for arg in actual {
                        if arg.is_spread() {
                            return None;
                        }
                        let value = arg.value()?;
                        if !stable(value.syntax()) {
                            return None;
                        }
                        let index = if let Some(key) = arg.name() {
                            params
                                .iter()
                                .position(|p| p.name().as_deref() == Some(key.name().as_str()))
                                .or_else(|| {
                                    params
                                        .last()
                                        .filter(|p| p.is_variadic())
                                        .map(|_| params.len() - 1)
                                })?
                        } else {
                            let index = positional;
                            positional += 1;
                            if index < params.len() {
                                index
                            } else {
                                params
                                    .last()
                                    .filter(|p| p.is_variadic())
                                    .map(|_| params.len() - 1)?
                            }
                        };
                        let selected_arg = matches!(receiver,Receiver::Parameter{index:chosen,..} if *chosen==index);
                        if selected_arg {
                            if selected.is_some() {
                                return None;
                            }
                            let ty = type_at(ws.db, path, value.syntax().text_range().start())?;
                            let expected = ws
                                .db
                                .class(&source.fqn)?
                                .methods
                                .iter()
                                .find(|m| m.name.eq_ignore_ascii_case(name))?
                                .params
                                .get(index)?
                                .ty
                                .clone();
                            if single_class(&ty).zip(single_class(&expected)).is_none_or(
                                |(actual, expected)| !actual.eq_ignore_ascii_case(expected),
                            ) {
                                return None;
                            }
                            selected = Some(text[value.syntax().text_range()].to_string());
                            if let Some(source_param) = source_param {
                                let key = arg
                                    .name()
                                    .map(|_| format!("{source_param}: "))
                                    .unwrap_or_default();
                                bound.push(format!("{key}{}", &text[object.syntax().text_range()]));
                            }
                        } else {
                            bound.push(text[arg.syntax().text_range()].to_string());
                        }
                    }
                    let object = &text[object.syntax().text_range()];
                    let target = match receiver {
                        Receiver::Parameter { .. } => selected?,
                        Receiver::Field { name, .. } => {
                            if let Some(source_param) = source_param {
                                // All original arguments retain their written order;
                                // a leading named source argument is valid only when
                                // the following arguments are themselves named.
                                if has_positional {
                                    bound.insert(0, object.to_string());
                                } else {
                                    bound.insert(0, format!("{source_param}: {object}"));
                                }
                            }
                            format!("{object}->{name}")
                        }
                    };
                    Some(format!("{target}->{name}({})", bound.join(", ")))
                })();
                if let Some(value) = attempt {
                    edits.add(path, node.text_range(), value);
                    rewritten += 1;
                } else if options.keep_forwarder {
                    delegated += 1;
                } else {
                    return Err(format!("{}: an effectful, nullable, inaccessible or callback call requires a source forwarder",path.display()));
                }
            }
            if matches!(kind(&node), Some(N::Literal | N::InterpolatedString))
                && node
                    .text()
                    .to_string()
                    .trim_matches(['\'', '"'])
                    .to_ascii_lowercase()
                    .split("::")
                    .last()
                    .is_some_and(|part| part == name.to_ascii_lowercase())
            {
                if !options.keep_forwarder {
                    return Err(
                        "Potential string/callback method usages require a source forwarder".into(),
                    );
                }
                delegated += 1;
            }
        }
    }
    Ok((rewritten, delegated))
}

#[cfg(test)]
#[path = "movement_instance_tests.rs"]
mod tests;
