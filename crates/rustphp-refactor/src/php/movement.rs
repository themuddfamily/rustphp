//! Move (F6) for PHP: a class / interface / trait / enum to another
//! namespace. The declaration's `namespace` changes, the file moves to its
//! PSR-4 location, references are rewritten (imports, fully qualified and
//! relative names; `use` imports are added where unqualified names relied
//! on the old namespace) and the moved file imports the classes of its old
//! namespace it used without qualification.

use std::collections::BTreeSet;
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{resolve_at, Resolved};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::occurrences::{occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{file_namespace, kind, range, tkind, trimmed_range};
use super::{is_namespace_name, EditSet, FileOp, PhpRefactoring, PhpWorkspace};

/// The edit adding `use <fqn>;` to a file (after the last top-level import
/// of the first namespace, else after the namespace / opening tag).
pub(crate) fn add_import(text: &str, root: &PhpSyntaxNode, fqn: &str) -> (TextRange, String) {
    let line = format!("use {};", fqn.trim_start_matches('\\'));
    let container = file_namespace(root)
        .and_then(|ns| ns.children().find(|c| kind(c) == Some(N::Block)))
        .unwrap_or_else(|| root.clone());
    let last_use = container
        .children()
        .filter(|c| kind(c) == Some(N::UseDecl))
        .last();
    if let Some(u) = last_use {
        let end = usize::from(trimmed_range(&u).end());
        let indent = super::syntax::indent_at(text, usize::from(trimmed_range(&u).start()));
        return (range(end, end), format!("\n{indent}{line}"));
    }
    if let Some(ns) = file_namespace(root) {
        if let Some(block) = ns.children().find(|c| kind(c) == Some(N::Block)) {
            let open = super::syntax::child_token(&block, T::LBrace)
                .map_or(0, |t| usize::from(t.text_range().end()));
            let indent = super::syntax::indent_unit(text);
            return (range(open, open), format!("\n{indent}{line}\n"));
        }
        let end = usize::from(trimmed_range(&ns).end());
        return (range(end, end), format!("\n\n{line}"));
    }
    let open = text.find("<?php").map_or(0, |i| i + 5);
    let after = text[open..].find('\n').map_or(text.len(), |i| open + i + 1);
    (range(after, after), format!("\n{line}\n"))
}

fn namespace_of(fqn: &str) -> &str {
    fqn.rsplit_once('\\').map_or("", |(ns, _)| ns)
}

/// Plans moving the class at `offset` (or declared in `path`) to
/// `target_namespace`.
pub fn move_class(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target_namespace: &str,
) -> Result<PhpRefactoring, String> {
    let target_ns = target_namespace.trim().trim_matches('\\').to_string();
    if !target_ns.is_empty() && !is_namespace_name(&target_ns) {
        return Err(format!("'{target_namespace}' is not a valid namespace"));
    }
    let symbol = symbol_at(ws, path, offset, false)
        .filter(|s| matches!(s, Symbol::Class { .. }))
        .or_else(|| {
            // Anywhere in a single-class file.
            let model = ws.db.file_model(path)?;
            (model.classes.len() == 1).then(|| Symbol::Class {
                fqn: model.classes[0].fqn.clone(),
            })
        })
        .ok_or("Place the caret on a class")?;
    let Symbol::Class { fqn } = &symbol else {
        unreachable!()
    };
    let class = ws
        .db
        .class(fqn)
        .ok_or("The class declaration was not found")?;
    let file = class.location.path.clone();
    if !ws.files.contains(&file) {
        return Err("Library classes cannot be moved".into());
    }
    let short = class.name.clone();
    let old_ns = namespace_of(fqn).to_string();
    if old_ns.eq_ignore_ascii_case(&target_ns) {
        return Err("The class is already in that namespace".into());
    }
    let new_fqn = if target_ns.is_empty() {
        short.clone()
    } else {
        format!("{target_ns}\\{short}")
    };
    let mut warnings = Vec::new();
    if ws.db.class(&new_fqn).is_some() {
        warnings.push(format!("Class {new_fqn} already exists"));
    }
    let file_model = ws
        .db
        .file_model(&file)
        .ok_or("Cannot read the class file")?;
    if file_model.classes.len() > 1 || !file_model.functions.is_empty() {
        warnings.push("The file declares other symbols; they move with it".into());
    }
    let mut edits = EditSet::default();
    let found = occurrences(
        ws,
        &symbol,
        Search {
            docs: false,
            strings: true,
        },
    );
    let mut needs_import: BTreeSet<std::path::PathBuf> = BTreeSet::new();
    for occurrence in &found {
        if occurrence.kind == OccurrenceKind::Declaration {
            continue;
        }
        let Some(parse) = ws.db.parse(&occurrence.path) else {
            continue;
        };
        let root = parse.syntax_node();
        let Some(token) = significant_token_at(&root, occurrence.range.start()) else {
            continue;
        };
        let token_range = token.text_range();
        let written = token.text();
        match occurrence.kind {
            OccurrenceKind::Import => {
                // `use Old\Ns\C;` (or a group-use member: rewrite as its own import).
                let in_group = token
                    .parent_ancestors()
                    .any(|a| kind(&a) == Some(N::GroupUse));
                if in_group {
                    warnings.push(format!(
                        "{}: a group import of {short} must be updated by hand",
                        occurrence.path.display()
                    ));
                } else {
                    let lead = if written.starts_with('\\') { "\\" } else { "" };
                    edits.add(&occurrence.path, token_range, format!("{lead}{new_fqn}"));
                }
            }
            OccurrenceKind::String => {
                let t = token.text();
                let doubled = t.contains("\\\\");
                let replacement = if doubled {
                    new_fqn.replace('\\', "\\\\")
                } else {
                    new_fqn.clone()
                };
                let quote = &t[..1];
                edits.add(
                    &occurrence.path,
                    token_range,
                    format!("{quote}{replacement}{quote}"),
                );
            }
            _ => {
                let ctx = NameContext::at(&root, token_range.start());
                let file_is_moved = occurrence.path == file;
                if written.starts_with('\\') || written.contains('\\') {
                    edits.add(&occurrence.path, token_range, format!("\\{new_fqn}"));
                } else if ctx.classes.contains_key(&written.to_ascii_lowercase()) {
                    // Imported: the import is rewritten.
                } else if file_is_moved {
                    // Same file: the new namespace makes it resolve.
                } else if ctx.namespace.eq_ignore_ascii_case(&target_ns) {
                    // The new namespace is this file's.
                } else {
                    needs_import.insert(occurrence.path.clone());
                }
            }
        }
    }
    for path in &needs_import {
        let Some(text) = ws.text(path) else { continue };
        let Some(parse) = ws.db.parse(path) else {
            continue;
        };
        let (r, t) = add_import(&text, &parse.syntax_node(), &new_fqn);
        edits.add(path, r, t);
    }
    // The moved file: namespace declaration and implicit old-namespace references.
    let text = ws.text(&file).ok_or("Cannot read the class file")?;
    let root = ws
        .db
        .parse(&file)
        .ok_or("Cannot parse the class file")?
        .syntax_node();
    match file_namespace(&root) {
        Some(ns) => {
            let name = ns.children().find(|c| kind(c) == Some(N::Name));
            match (name, target_ns.is_empty()) {
                (Some(name), false) => edits.add(&file, trimmed_range(&name), target_ns.clone()),
                (Some(_), true) => {
                    if ns.children().any(|c| kind(&c) == Some(N::Block)) {
                        return Err("Moving out of a braced namespace to the global namespace is not supported".into());
                    }
                    edits.add(&file, super::syntax::statement_deletion(&text, &ns), "");
                }
                (None, _) => return Err("Braced global namespaces are not supported".into()),
            }
        }
        None if !target_ns.is_empty() => {
            let open = text.find("<?php").map_or(0, |i| i + 5);
            let after = text[open..].find('\n').map_or(text.len(), |i| open + i + 1);
            edits.add(
                &file,
                range(after, after),
                format!("\nnamespace {target_ns};\n"),
            );
        }
        None => {}
    }
    // Classes of the old namespace used without qualification need imports.
    let mut imports = BTreeSet::new();
    if !old_ns.is_empty() {
        for token in root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
        {
            if tkind(&token) != T::String || token.parent().and_then(|p| kind(&p)) != Some(N::Name)
            {
                continue;
            }
            let name_node = token.parent().unwrap();
            let parent_kind = name_node.parent().and_then(|p| kind(&p));
            if matches!(
                parent_kind,
                Some(N::NamespaceDecl | N::UseClause | N::GroupUse | N::FuncCall | N::ConstFetch)
            ) {
                continue;
            }
            let lower = token.text().to_ascii_lowercase();
            if matches!(lower.as_str(), "self" | "static" | "parent") {
                continue;
            }
            let ctx = NameContext::at(&root, token.text_range().start());
            if ctx.classes.contains_key(&lower) {
                continue;
            }
            if let Some(Resolved::Class {
                fqn: resolved,
                class,
            }) = resolve_at(ws.db, &file, token.text_range().start())
            {
                if namespace_of(&resolved).eq_ignore_ascii_case(&old_ns)
                    && !resolved.eq_ignore_ascii_case(fqn)
                    && class.is_some()
                {
                    imports.insert(resolved);
                }
            }
        }
    }
    if !imports.is_empty() {
        let lines: String = imports.iter().map(|i| format!("\nuse {i};")).collect();
        let anchor = file_namespace(&root)
            .map(|ns| usize::from(trimmed_range(&ns).end()))
            .or_else(|| text.find("<?php").map(|i| i + 5));
        let last_use = root
            .descendants()
            .filter(|c| kind(c) == Some(N::UseDecl))
            .last();
        let at = last_use
            .as_ref()
            .map_or(anchor.unwrap_or(0), |u| usize::from(trimmed_range(u).end()));
        let prefix = if last_use.is_none() { "\n" } else { "" };
        edits.add(&file, range(at, at), format!("{prefix}{lines}"));
    }
    let mut ops = edits.into_ops()?;
    match ws.psr4_path(&new_fqn) {
        Some(target) if target != file => {
            if target.exists() {
                warnings.push(format!(
                    "{} exists; the file was not moved",
                    target.display()
                ));
            } else {
                ops.push(FileOp::Move(file.clone(), target));
            }
        }
        Some(_) => {}
        None => warnings
            .push("No PSR-4 root covers the target namespace; the file stays where it is".into()),
    }
    Ok(PhpRefactoring {
        title: format!(
            "Move {short} to {}",
            if target_ns.is_empty() {
                "the global namespace".to_string()
            } else {
                target_ns.clone()
            }
        ),
        ops,
        warnings,
    })
}
