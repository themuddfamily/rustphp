//! Namespace and source-file ownership helpers for Move Class.
use super::super::syntax::{file_namespace, sig_tokens, tkind};
use super::super::{
    apply_edits,
    rename::{rename_symbol, RenameOptions},
};
use super::*;
use rustphp_core::TextRange;
use rustphp_semantic::php::{resolve_at, Resolved};
use rustphp_syntax::php::ast::{GroupUse, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;
use std::path::PathBuf;

/// Moves the namespace containing the caret, including its descendants and
/// configured PSR-4 directories, using the same semantic plan as Rename.
pub fn move_namespace(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target_namespace: &str,
) -> Result<PhpRefactoring, String> {
    if !ws.files.iter().any(|p| p == path) {
        return Err("Library namespaces cannot be moved".into());
    }
    let target = target_namespace.trim().trim_matches('\\');
    if !is_namespace_name(target) {
        return Err("A namespace move requires a nonempty valid target namespace".into());
    }
    let root = ws
        .db
        .parse(path)
        .ok_or("Cannot parse namespace file")?
        .syntax_node();
    let name = NameContext::at(&root, offset).namespace;
    if name.is_empty() {
        return Err("The global namespace cannot be moved as a project namespace".into());
    }
    let mut plan = rename_symbol(
        ws,
        &Symbol::Namespace { name },
        target,
        RenameOptions {
            in_strings: true,
            ..Default::default()
        },
    )?;
    // A partial directory move would publish renamed bindings at old paths.
    if plan.warnings.iter().any(|w| w.contains("exists")) {
        return Err(plan.warnings.join("\n"));
    }
    plan.title = format!("Move namespace to {target}");
    Ok(plan)
}

pub(super) fn requires_extraction(root: &PhpSyntaxNode, declaration: &PhpSyntaxNode) -> bool {
    let namespace = declaration
        .ancestors()
        .find(|n| kind(n) == Some(N::NamespaceDecl));
    if root
        .children()
        .filter(|n| kind(n) == Some(N::NamespaceDecl))
        .count()
        > 1
    {
        return true;
    }
    let container = namespace
        .as_ref()
        .and_then(|n| n.children().find(|n| kind(n) == Some(N::Block)))
        .unwrap_or_else(|| root.clone());
    container.children().any(|n| {
        n != *declaration
            && !matches!(
                kind(&n),
                Some(N::NamespaceDecl | N::UseDecl | N::DeclareStmt)
            )
    })
}

pub(super) fn declaration_range(text: &str, declaration: &PhpSyntaxNode) -> TextRange {
    let r = declaration.text_range();
    // CST trivia may belong to the preceding statement. Only claim immediately
    // attached PHPDoc; never detach unrelated comments or executable statements.
    let mut start = usize::from(r.start());
    let prefix = &text[..start];
    let trimmed = prefix.trim_end();
    if trimmed.ends_with("*/") {
        if let Some(doc) = trimmed.rfind("/**") {
            start = doc;
        }
    }
    TextRange::new(TextSize::from(start as u32), r.end())
}

pub(super) fn change_namespace(
    text: &str,
    root: &PhpSyntaxNode,
    target: &str,
    file: &Path,
    edits: &mut EditSet,
) -> Result<(), String> {
    if let Some(ns) = file_namespace(root) {
        let name = ns.children().find(|n| kind(n) == Some(N::Name));
        let braced = ns.children().any(|n| kind(&n) == Some(N::Block));
        match (name, target.is_empty(), braced) {
            (Some(name), false, _) => edits.add(file, trimmed_range(&name), target),
            (Some(name), true, true) => edits.add(file, trimmed_range(&name), ""),
            (Some(_), true, false) => edits.add(
                file,
                super::super::syntax::statement_deletion(text, &ns),
                "",
            ),
            (None, false, true) => {
                let keyword = sig_tokens(&ns)
                    .find(|t| tkind(t) == T::Namespace)
                    .ok_or("Missing namespace keyword")?;
                edits.add(
                    file,
                    range(
                        usize::from(keyword.text_range().end()),
                        usize::from(keyword.text_range().end()),
                    ),
                    format!(" {target}"),
                );
            }
            _ => {}
        }
    } else if !target.is_empty() {
        // Namespace must follow declare directives (not precede strict_types).
        let at = root
            .children()
            .filter(|n| kind(n) == Some(N::DeclareStmt))
            .last()
            .map(|n| usize::from(trimmed_range(&n).end()))
            .unwrap_or_else(|| text.find("<?php").map_or(0, |i| i + 5));
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        edits.add(file, range(at, at), format!("{nl}namespace {target};{nl}"));
    }
    Ok(())
}

pub(super) fn rewrite_group(group: &PhpSyntaxNode, old: &str, new: &str) -> Result<String, String> {
    let ast = GroupUse::cast(group.clone()).ok_or("Invalid group import")?;
    let prefix = ast
        .prefix()
        .ok_or("Missing group prefix")?
        .syntax()
        .text()
        .to_string();
    let mut rendered = group.text().to_string();
    let base = usize::from(group.text_range().start());
    let mut edits = Vec::new();
    for clause in ast.clauses() {
        let name = clause.name().ok_or("Missing group member")?;
        let old_name = name.syntax().text().to_string();
        let full = format!(
            "{}\\{}",
            prefix.trim_matches('\\'),
            old_name.trim_matches('\\')
        );
        let full = if full.eq_ignore_ascii_case(old) && clause.own_kind().is_none() {
            new.to_string()
        } else {
            full
        };
        let r = name.syntax().text_range();
        edits.push((
            range(usize::from(r.start()) - base, usize::from(r.end()) - base),
            full,
        ));
    }
    // Split into independent declarations: flat use lists cannot contain
    // mixed per-member function/const qualifiers. Keep intervening trivia.
    let tokens: Vec<_> = sig_tokens(group).collect();
    let open = tokens
        .iter()
        .find(|t| tkind(t) == T::LBrace)
        .ok_or("Missing group brace")?;
    let close = tokens
        .iter()
        .rfind(|t| tkind(t) == T::RBrace)
        .ok_or("Missing group brace")?;
    let prefix_comments: String = group
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| {
            t.text_range().end() <= open.text_range().start()
                && t.kind().is_trivia()
                && !t.text().trim().is_empty()
        })
        .map(|t| format!("{} ", t.text()))
        .collect();
    edits.push((
        range(0, usize::from(open.text_range().end()) - base),
        prefix_comments,
    ));
    let close_start = usize::from(close.text_range().start()) - base;
    let clause_count = ast.clauses().count();
    for comma in tokens
        .iter()
        .filter(|t| tkind(t) == T::Comma)
        .take(clause_count.saturating_sub(1))
    {
        edits.push((
            range(
                usize::from(comma.text_range().start()) - base,
                usize::from(comma.text_range().end()) - base,
            ),
            "; use ".into(),
        ));
    }

    // A trailing comma is legal in group use, but not a flat import list.
    if let Some(comma) = tokens
        .iter()
        .rev()
        .skip(1)
        .find(|t| tkind(t) != T::RBrace)
        .filter(|t| tkind(t) == T::Comma)
    {
        edits.push((
            range(
                usize::from(comma.text_range().start()) - base,
                usize::from(comma.text_range().end()) - base,
            ),
            String::new(),
        ));
    }
    edits.push((range(close_start, rendered.len()), String::new()));
    rendered = apply_edits(&rendered, &edits);
    Ok(rendered)
}

pub(super) fn preserve_bindings(
    ws: &PhpWorkspace,
    file: &Path,
    root: &PhpSyntaxNode,
    scope: TextRange,
    moved: &str,
    edits: &mut EditSet,
) -> bool {
    let mut unresolved_fallback = false;
    // Doc names use lexical class resolution; builtin scalar/pseudo types and
    // unknown names are retained. This covers aliases and same-namespace types.
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| tkind(t) == T::DocComment && scope.contains_range(t.text_range()))
    {
        let doc = token.text();
        let bytes = doc.as_bytes();
        let mut at = 0;
        let ctx = NameContext::at(root, token.text_range().start());
        while at < bytes.len() {
            if bytes[at] == b'\\' || bytes[at].is_ascii_alphabetic() || bytes[at] == b'_' {
                let start = at;
                while at < bytes.len()
                    && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'_' | b'\\'))
                {
                    at += 1;
                }
                if start > 0 && matches!(bytes[start - 1], b'$' | b'@') {
                    continue;
                }
                let resolved = ctx.resolve_class_name(&doc[start..at]);
                if !resolved.eq_ignore_ascii_case(moved) && ws.db.class(&resolved).is_some() {
                    let base = usize::from(token.text_range().start());
                    edits.add(
                        file,
                        range(base + start, base + at),
                        format!("\\{resolved}"),
                    );
                }
            } else {
                at += 1;
            }
        }
    }
    for name in root
        .descendants()
        .filter(|n| kind(n) == Some(N::Name) && scope.contains_range(n.text_range()))
    {
        if name.ancestors().any(|n| kind(&n) == Some(N::UseDecl))
            || matches!(name.parent().and_then(|n| kind(&n)), Some(N::NamespaceDecl))
        {
            continue;
        }
        let written = name.text().to_string();
        if matches!(
            written.to_ascii_lowercase().as_str(),
            "self"
                | "parent"
                | "static"
                | "int"
                | "float"
                | "string"
                | "bool"
                | "array"
                | "callable"
                | "iterable"
                | "object"
                | "mixed"
                | "void"
                | "never"
                | "null"
                | "false"
                | "true"
        ) {
            continue;
        }
        let replacement = match resolve_at(ws.db, file, trimmed_range(&name).start()) {
            Some(Resolved::Class { fqn, .. }) if !fqn.eq_ignore_ascii_case(moved) => Some(fqn),
            Some(Resolved::Function {
                fqn,
                function: Some(_),
            }) => Some(fqn),
            Some(Resolved::Constant {
                fqn,
                constant: Some(_),
            }) => Some(fqn),
            Some(Resolved::Function {
                fqn,
                function: None,
            })
            | Some(Resolved::Constant {
                fqn,
                constant: None,
            }) => {
                let context = NameContext::at(root, name.text_range().start());
                if written.contains('\\')
                    || context
                        .functions
                        .contains_key(&written.to_ascii_lowercase())
                    || context.constants.contains_key(&written)
                {
                    Some(fqn)
                } else {
                    unresolved_fallback = true;
                    None
                }
            }
            _ => None,
        };
        if let Some(fqn) = replacement {
            edits.add(file, trimmed_range(&name), format!("\\{fqn}"));
        }
    }
    unresolved_fallback
}

// Extracting a declaration changes which file the autoloader executes. Do not
// silently detach bootstrap statements, even when they live in another braced
// namespace. Declaration bodies are deliberately not traversed: method bodies
// and property/default expressions are not source-file bootstrap statements.
fn has_source_bootstrap(container: &PhpSyntaxNode) -> bool {
    container.children().any(|node| match kind(&node) {
        Some(N::NamespaceDecl) => node
            .children()
            .filter(|n| kind(n) == Some(N::Block))
            .any(|block| has_source_bootstrap(&block)),
        Some(
            N::ClassDecl
            | N::InterfaceDecl
            | N::TraitDecl
            | N::EnumDecl
            | N::FunctionDecl
            | N::ConstDecl
            | N::UseDecl
            | N::EmptyStmt,
        ) => false,
        Some(N::DeclareStmt) => node.children().any(|n| kind(&n) == Some(N::Block)),
        _ => true,
    })
}

pub(super) fn extract_class(
    ws: &PhpWorkspace,
    file: &Path,
    root: &PhpSyntaxNode,
    selected: TextRange,
    target: &str,
    destination: PathBuf,
    ops: Vec<FileOp>,
) -> Result<Vec<FileOp>, String> {
    if has_source_bootstrap(root) {
        return Err(format!("Cannot extract the class from {}: top-level executable statements, initializers or inline HTML would remain in the original file and no longer run when the new PSR-4 class file is autoloaded; separate the source bootstrap explicitly first", file.display()));
    }
    let source = ws.text(file).ok_or("Missing source text")?;
    let nl = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let namespace_key = |offset: TextSize| {
        root.children()
            .filter(|n| {
                kind(n) == Some(N::NamespaceDecl)
                    && n.text_range().start() <= offset
                    && (n.children().all(|c| kind(&c) != Some(N::Block))
                        || n.text_range().contains_inclusive(offset))
            })
            .map(|n| n.text_range().start())
            .last()
    };
    let selected_namespace = namespace_key(selected.end() - TextSize::from(1));
    let mut header = format!("<?php{nl}");
    for declare in root.children().filter(|n| kind(n) == Some(N::DeclareStmt)) {
        // Block declare directives have execution scope and cannot be copied.
        if declare.children().any(|n| kind(&n) == Some(N::Block)) {
            return Err("Cannot split a scoped declare directive".into());
        }
        header.push_str(&declare.text().to_string());
        header.push_str(nl);
    }
    if !target.is_empty() {
        header.push_str(&format!("namespace {target};{nl}{nl}"));
    }
    // Copy all three import spaces, including aliases used only by PHPDoc/defaults.
    let mut import_text = String::new();
    for import in root.descendants().filter(|n| {
        kind(n) == Some(N::UseDecl) && namespace_key(n.text_range().start()) == selected_namespace
    }) {
        let import_range = import.text_range();
        let changes: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                FileOp::Edit(path, changes) if path == file => Some(changes),
                _ => None,
            })
            .flatten()
            .filter(|(r, _)| import_range.contains_range(*r))
            .map(|(r, value)| {
                (
                    TextRange::new(
                        r.start() - import_range.start(),
                        r.end() - import_range.start(),
                    ),
                    value.clone(),
                )
            })
            .collect();
        import_text.push_str(&apply_edits(&import.text().to_string(), &changes));
        import_text.push_str(nl);
    }
    let mut class_edits = Vec::new();
    let mut out = Vec::new();
    for op in ops {
        match op {
            FileOp::Edit(path, changes) if path == file => {
                let mut remaining = Vec::new();
                for (r, value) in changes {
                    if selected.contains_range(r) {
                        class_edits.push((
                            TextRange::new(
                                r.start() - selected.start(),
                                r.end() - selected.start(),
                            ),
                            value,
                        ));
                    } else {
                        remaining.push((r, value));
                    }
                }
                remaining.push((selected, String::new()));
                out.push(FileOp::Edit(path, remaining));
            }
            other => out.push(other),
        }
    }
    if !out
        .iter()
        .any(|op| matches!(op, FileOp::Edit(path, _) if path == file))
    {
        out.push(FileOp::Edit(
            file.to_path_buf(),
            vec![(selected, String::new())],
        ));
    }
    header.push_str(&import_text);
    header.push_str(&apply_edits(&source[selected], &class_edits));
    header.push_str(nl);
    out.push(FileOp::Create(destination, header));
    Ok(out)
}
