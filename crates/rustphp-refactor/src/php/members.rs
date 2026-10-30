//! Pull Members Up / Push Members Down for PHP: methods, properties and
//! constants between a class and its parent class, interfaces (method
//! signatures) and traits / subclasses.

use std::path::{Path, PathBuf};

use rustphp_core::TextSize;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::syntax::{
    child_token, decl_name, indent_at, indent_unit, kind, sig_tokens, statement_deletion, tkind,
    trimmed_range,
};
use super::{EditSet, PhpRefactoring, PhpWorkspace};

/// The class member declaration at `offset` (with its PHPDoc).
pub(crate) fn member_at(root: &PhpSyntaxNode, offset: TextSize) -> Option<PhpSyntaxNode> {
    let token = significant_token_at(root, offset)?;
    token.parent_ancestors().find(|a| {
        matches!(
            kind(a),
            Some(N::MethodDecl | N::PropertyDecl | N::ClassConstDecl)
        )
    })
}

pub fn member_name(member: &PhpSyntaxNode) -> String {
    match kind(member) {
        Some(N::PropertyDecl) => member
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| tkind(t) == T::Variable)
            .map(|t| t.text()[1..].to_string())
            .unwrap_or_default(),
        Some(N::ClassConstDecl) => member
            .descendants()
            .find(|d| kind(d) == Some(N::ConstItem))
            .and_then(|c| decl_name(&c))
            .map(|t| t.text().to_string())
            .unwrap_or_default(),
        _ => decl_name(member)
            .map(|t| t.text().to_string())
            .unwrap_or_default(),
    }
}

/// The member text including the PHPDoc right before it.
pub(crate) fn member_text(text: &str, member: &PhpSyntaxNode) -> (rustphp_core::TextRange, String) {
    let mut start = trimmed_range(member).start();
    let mut prev = member.prev_sibling_or_token();
    while let Some(p) = prev {
        match p.kind().token() {
            Some(T::Whitespace)
                if p.as_token()
                    .is_some_and(|t| t.text().matches('\n').count() <= 1) => {}
            Some(T::DocComment | T::Comment) => start = p.text_range().start(),
            _ => break,
        }
        prev = p.prev_sibling_or_token();
    }
    let range = rustphp_core::TextRange::new(start, trimmed_range(member).end());
    (range, text[range].to_string())
}

fn reindent_member(member_text: &str, from: &str, to: &str) -> String {
    member_text
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                format!("{to}{line}")
            } else if let Some(rest) = line.strip_prefix(from) {
                format!("{to}{rest}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Inserts member text at the end of a class body.
pub(crate) fn insert_member(
    edits: &mut EditSet,
    path: &Path,
    text: &str,
    class: &PhpSyntaxNode,
    member: &str,
) -> Result<(), String> {
    let list = class
        .children()
        .find(|c| kind(c) == Some(N::MemberList))
        .ok_or("No class body")?;
    let close = child_token(&list, T::RBrace).ok_or("No class body")?;
    let class_indent = indent_at(text, usize::from(trimmed_range(class).start()));
    let indent = format!("{class_indent}{}", indent_unit(text));
    let at = usize::from(close.text_range().start());
    let ls = super::syntax::line_start(text, at);
    let empty_body = list.children().next().is_none();
    let body = reindent_member(member, "", &indent);
    if text[ls..at].trim().is_empty() {
        let sep = if empty_body { "" } else { "\n" };
        edits.add(path, super::syntax::range(ls, ls), format!("{sep}{body}\n"));
    } else {
        edits.add(
            path,
            super::syntax::range(at, at),
            format!("\n{body}\n{class_indent}"),
        );
    }
    Ok(())
}

pub(crate) fn class_node(ws: &PhpWorkspace, fqn: &str) -> Option<(PathBuf, PhpSyntaxNode)> {
    let class = ws.db.class(fqn)?;
    let path = class.location.path.clone();
    let root = ws.db.parse(&path)?.syntax_node();
    let token = significant_token_at(&root, class.location.range.start())?;
    let node = token.parent_ancestors().find(|a| {
        matches!(
            kind(a),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
        )
    })?;
    Some((path, node))
}

/// Strips the indentation of the member's first line from all its lines.
pub(crate) fn dedent(text: &str, range: rustphp_core::TextRange) -> (String, String) {
    let indent = indent_at(text, usize::from(range.start()));
    let body = text[range].to_string();
    let lines: Vec<String> = body
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            if i == 0 {
                l.to_string()
            } else {
                l.strip_prefix(indent.as_str()).unwrap_or(l).to_string()
            }
        })
        .collect();
    (lines.join("\n"), indent)
}

/// Pull Up: moves the member at `offset` into `target` (the parent class,
/// an implemented interface or a used trait). Interfaces get an abstract
/// signature and the method stays; `make_abstract` leaves an abstract
/// declaration in an abstract parent and keeps the implementation.
pub fn pull_up(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target: &str,
    make_abstract: bool,
) -> Result<PhpRefactoring, String> {
    pull_up_with_members(ws, path, offset, target, make_abstract, &[])
}

/// Pull Up with the complete explicitly selected dependency group.
pub fn pull_up_with_members(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target: &str,
    make_abstract: bool,
    selected: &[String],
) -> Result<PhpRefactoring, String> {
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let root = ws
        .db
        .parse(path)
        .ok_or("Cannot parse the file")?
        .syntax_node();
    let member =
        member_at(&root, offset).ok_or("Place the caret on a method, property or constant")?;
    let class = super::syntax::enclosing_class(&member).ok_or("Not in a class")?;
    let source_fqn = {
        let ctx = rustphp_semantic::php::names::NameContext::at(&root, class.text_range().start());
        let name = decl_name(&class).ok_or("Anonymous classes are not supported")?;
        if ctx.namespace.is_empty() {
            name.text().to_string()
        } else {
            format!("{}\\{}", ctx.namespace, name.text())
        }
    };
    let info = ws.db.class(&source_fqn).ok_or("The class was not found")?;
    let is_super = info
        .parent
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case(target))
        || info
            .interfaces
            .iter()
            .any(|i| i.eq_ignore_ascii_case(target))
        || info.traits.iter().any(|t| t.eq_ignore_ascii_case(target));
    if !is_super {
        return Err(format!(
            "{target} is not a direct supertype of {source_fqn}"
        ));
    }
    let (target_path, target_node) =
        class_node(ws, target).ok_or("The target class was not found")?;
    if !ws.files.contains(&target_path) {
        return Err("Library classes cannot be changed".into());
    }
    let target_text = ws.text(&target_path).ok_or("Cannot read the target")?;
    let name = member_name(&member);
    let mut warnings = Vec::new();
    let (range, member_src) = member_text(&text, &member);
    let target_is_interface = kind(&target_node) == Some(N::InterfaceDecl);
    let mut selected = selected.to_vec();
    if !selected
        .iter()
        .any(|selected| selected.trim_start_matches('$') == name)
    {
        selected.push(name.clone());
    }
    if kind(&member) == Some(N::MethodDecl) && (target_is_interface || make_abstract) {
        let modifiers = member
            .children()
            .find(|node| kind(node) == Some(N::ModifierList));
        if modifiers.as_ref().is_some_and(|node| {
            sig_tokens(node).any(|token| {
                tkind(&token) == T::Private || target_is_interface && tkind(&token) == T::Protected
            })
        }) {
            return Err(
                "Abstract/interface contracts require a compatible non-private implementation"
                    .into(),
            );
        }
        if make_abstract && ws.db.class(target).is_some_and(|class| class.is_final) {
            return Err("A final target cannot acquire an abstract contract".into());
        }
    }
    relocation::check_target_collision(ws, target, &member)?;
    let relocated = relocation::relocate(
        ws,
        path,
        &text,
        &member,
        relocation::RelocationClasses {
            source: &source_fqn,
            target,
        },
        &selected,
        !(kind(&member) == Some(N::MethodDecl) && (target_is_interface || make_abstract)),
    )?;
    let body = relocation::dedent_relocated(&text, range, &relocated);
    let mut edits = EditSet::default();
    if target_is_interface {
        if kind(&member) != Some(N::MethodDecl) {
            if kind(&member) == Some(N::ClassConstDecl) {
                insert_member(&mut edits, &target_path, &target_text, &target_node, &body)?;
                edits.add(path, statement_deletion(&text, &member), "");
            } else {
                return Err("Interfaces cannot declare properties".into());
            }
        } else {
            insert_member(
                &mut edits,
                &target_path,
                &target_text,
                &target_node,
                &format!("{};", relocation::signature(&relocated, false)?),
            )?;
        }
    } else if make_abstract && kind(&member) == Some(N::MethodDecl) {
        let abstract_parent = target_node
            .children()
            .find(|c| kind(c) == Some(N::ModifierList))
            .is_some_and(|m| sig_tokens(&m).any(|t| tkind(&t) == T::Abstract));
        if !abstract_parent {
            warnings.push(format!("{target} is not abstract; it is made abstract"));
            let at = trimmed_range(&target_node).start();
            edits.add(
                &target_path,
                rustphp_core::TextRange::empty(at),
                "abstract ",
            );
        }
        insert_member(
            &mut edits,
            &target_path,
            &target_text,
            &target_node,
            &format!("{};", relocation::signature(&relocated, true)?),
        )?;
    } else {
        insert_member(&mut edits, &target_path, &target_text, &target_node, &body)?;
        edits.add(path, statement_deletion(&text, &member), "");
        // Private members become protected so the source still sees them.
        if body.contains("private ") {
            warnings.push(format!(
                "{name} was private; it becomes protected in {target}"
            ));
        }
    }
    let _ = member_src;
    let mut ops = edits.into_ops()?;
    for op in &mut ops {
        if let super::FileOp::Edit(p, list) = op {
            if p == &target_path {
                for (_, t) in list.iter_mut() {
                    *t = t.replacen("private ", "protected ", 1);
                }
            }
        }
    }
    Ok(PhpRefactoring {
        title: format!("Pull {name} up to {target}"),
        ops,
        warnings,
    })
}

/// The member's declaration up to its body (`public function f(int $a): int`),
/// optionally made `abstract`.
pub(crate) fn signature_text(
    text: &str,
    member: &PhpSyntaxNode,
    range: rustphp_core::TextRange,
    make_abstract: bool,
) -> String {
    let body = member.children().find(|c| kind(c) == Some(N::Block));
    let end = body.map_or(trimmed_range(member).end(), |b| b.text_range().start());
    let start = range.start();
    let (dedented, _) = dedent(text, rustphp_core::TextRange::new(start, end));
    let sig = dedented
        .trim_end()
        .trim_end_matches(';')
        .trim_end()
        .to_string();
    if make_abstract && !sig.contains("abstract ") {
        // Insert `abstract` before the visibility / `function`.
        let decl_start = usize::from(trimmed_range(member).start()) - usize::from(start);
        let mut s = sig.clone();
        s.insert_str(decl_start.min(s.len()), "abstract ");
        s
    } else {
        sig
    }
}

/// Push Down: moves the member at `offset` into every direct subclass in
/// the project (keeping an abstract declaration when `keep_abstract`).
pub fn push_down(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    keep_abstract: bool,
) -> Result<PhpRefactoring, String> {
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let root = ws
        .db
        .parse(path)
        .ok_or("Cannot parse the file")?
        .syntax_node();
    let member =
        member_at(&root, offset).ok_or("Place the caret on a method, property or constant")?;
    let class = super::syntax::enclosing_class(&member).ok_or("Not in a class")?;
    let ctx = rustphp_semantic::php::names::NameContext::at(&root, class.text_range().start());
    let class_name = decl_name(&class).ok_or("Anonymous classes are not supported")?;
    let fqn = if ctx.namespace.is_empty() {
        class_name.text().to_string()
    } else {
        format!("{}\\{}", ctx.namespace, class_name.text())
    };
    let name = member_name(&member);
    let mut subclasses = Vec::new();
    for path in ws.files {
        if let Some(model) = ws.db.file_model(path) {
            for c in &model.classes {
                let direct = c
                    .parent
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(&fqn))
                    || c.interfaces.iter().any(|i| i.eq_ignore_ascii_case(&fqn))
                    || c.traits.iter().any(|t| t.eq_ignore_ascii_case(&fqn));
                if direct {
                    subclasses.push(c.fqn.clone());
                }
            }
        }
    }
    if subclasses.is_empty() {
        return Err(format!("{fqn} has no subclasses in the project"));
    }
    let (range, _) = member_text(&text, &member);
    if !keep_abstract {
        relocation::retained_callers(ws, path, &member, &fqn)?;
    }
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    for sub in &subclasses {
        let Some((sub_path, node)) = class_node(ws, sub) else {
            continue;
        };
        let Some(info) = ws.db.class(sub) else {
            continue;
        };
        let exists = match kind(&member) {
            Some(N::MethodDecl) => info
                .methods
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(&name)),
            Some(N::PropertyDecl) => info.properties.iter().any(|p| p.name == name),
            _ => info.constants.iter().any(|c| c.name == name),
        };
        if exists {
            warnings.push(format!("{sub} already declares {name}; it was left alone"));
            continue;
        }
        let Some(sub_text) = ws.text(&sub_path) else {
            continue;
        };
        let relocated = relocation::relocate(
            ws,
            path,
            &text,
            &member,
            relocation::RelocationClasses {
                source: &fqn,
                target: sub,
            },
            std::slice::from_ref(&name),
            true,
        )?;
        let body = relocation::dedent_relocated(&text, range, &relocated);
        insert_member(&mut edits, &sub_path, &sub_text, &node, &body)?;
    }
    if keep_abstract && kind(&member) == Some(N::MethodDecl) {
        let modifiers = member
            .children()
            .find(|node| kind(node) == Some(N::ModifierList));
        if modifiers.as_ref().is_some_and(|node| {
            sig_tokens(node).any(|token| matches!(tkind(&token), T::Private | T::Final))
        }) {
            return Err(
                "Keeping an abstract declaration requires a non-private, non-final method".into(),
            );
        }
        let class_modifiers = class
            .children()
            .find(|node| kind(node) == Some(N::ModifierList));
        if !class_modifiers
            .as_ref()
            .is_some_and(|node| sig_tokens(node).any(|token| tkind(&token) == T::Abstract))
        {
            return Err(
                "Make the source class abstract before keeping an abstract declaration".into(),
            );
        }
        let sig = signature_text(&text, &member, range, true);
        let indent = indent_at(&text, usize::from(range.start()));
        edits.add(
            path,
            range,
            format!("{sig};").replace('\n', &format!("\n{indent}")),
        );
    } else {
        edits.add(path, statement_deletion(&text, &member), "");
    }
    Ok(PhpRefactoring {
        title: format!("Push {name} down from {fqn}"),
        ops: edits.into_ops()?,
        warnings,
    })
}

#[path = "member_relocation.rs"]
mod relocation;
