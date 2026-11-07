//! Move (F6) for PHP: a class / interface / trait / enum to another
//! namespace. The declaration's `namespace` changes, the file moves to its
//! PSR-4 location, references are rewritten (imports, fully qualified and
//! relative names; `use` imports are added where unqualified names relied
//! on the old namespace) and the moved file imports the classes of its old
//! namespace it used without qualification.

use std::path::Path;

use rustphp_core::TextSize;
use rustphp_semantic::php::names::NameContext;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpTokenKind as T};

use super::occurrences::{occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{kind, range, trimmed_range};
#[path = "movement_namespace.rs"]
mod namespace;
pub use namespace::move_namespace;
#[path = "movement_globals.rs"]
mod globals;
pub use globals::{move_global_symbol, move_global_symbol_checked, MoveGlobalPlan};
#[path = "movement_instance.rs"]
mod instance_members;
pub use instance_members::{
    move_instance_method, move_instance_method_with_options, MoveInstanceOptions,
};
#[path = "movement_static.rs"]
mod static_members;
pub use static_members::move_static_member;

use super::{is_namespace_name, EditSet, FileOp, PhpRefactoring, PhpWorkspace};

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
    if super::occurrences::anonymous_at(ws, path, offset) {
        return Err("Anonymous classes have no namespace or class name to move".into());
    }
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
        return Err(format!("Class {new_fqn} already exists"));
    }
    let text = ws.text(&file).ok_or("Cannot read the class file")?;
    let root = ws
        .db
        .parse(&file)
        .ok_or("Cannot parse the class file")?
        .syntax_node();
    let declaration = root
        .descendants()
        .find(|n| {
            matches!(
                kind(n),
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
            ) && n.text_range().contains_range(class.location.range)
        })
        .ok_or("Cannot locate the class declaration")?;
    if declaration.ancestors().skip(1).any(|n| {
        matches!(
            kind(&n),
            Some(N::FunctionDecl | N::MethodDecl | N::IfStmt | N::Closure)
        )
    }) {
        return Err("Conditional or nested class declarations cannot be moved safely".into());
    }
    let isolated = namespace::requires_extraction(&root, &declaration);
    let selected = namespace::declaration_range(&text, &declaration);
    let target = ws.psr4_path(&new_fqn);
    if let Some(target) = &target {
        if *target != file
            && (target.exists() || ws.files.contains(target) || ws.db.text(target).is_some())
        {
            return Err(format!("{} already exists", target.display()));
        }
    }
    if isolated && target.as_ref().is_none_or(|p| *p == file) {
        return Err("Moving one declaration requires an unused PSR-4 destination".into());
    }
    let mut edits = EditSet::default();
    let found = occurrences(
        ws,
        &symbol,
        Search {
            docs: true,
            strings: true,
            text: false,
        },
    );

    for occurrence in &found {
        if occurrence.kind == OccurrenceKind::Declaration {
            continue;
        }
        if occurrence.kind == OccurrenceKind::Doc {
            let source = ws
                .text(&occurrence.path)
                .ok_or("Cannot read PHPDoc source")?;
            let mut start = usize::from(occurrence.range.start());
            while start > 0
                && (source.as_bytes()[start - 1].is_ascii_alphanumeric()
                    || matches!(source.as_bytes()[start - 1], b'_' | b'\\'))
            {
                start -= 1;
            }
            edits.add(
                &occurrence.path,
                range(start, usize::from(occurrence.range.end())),
                format!("\\{new_fqn}"),
            );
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
                if let Some(group) = token
                    .parent_ancestors()
                    .find(|a| kind(a) == Some(N::GroupUse))
                {
                    let replacement = namespace::rewrite_group(&group, fqn, &new_fqn)?;
                    edits.add(&occurrence.path, group.text_range(), replacement);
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
                let file_is_moved = occurrence.path == file
                    && (!isolated || selected.contains_range(occurrence.range));
                if written.starts_with('\\') || written.contains('\\') {
                    edits.add(&occurrence.path, token_range, format!("\\{new_fqn}"));
                } else if ctx.classes.contains_key(&written.to_ascii_lowercase()) {
                    // Imported: the import is rewritten.
                } else if file_is_moved {
                    // Same file: the new namespace makes it resolve.
                } else if ctx.namespace.eq_ignore_ascii_case(&target_ns) {
                    // The new namespace is this file's.
                } else {
                    edits.add(&occurrence.path, token_range, format!("\\{new_fqn}"));
                }
            }
        }
    }
    if !isolated {
        namespace::change_namespace(&text, &root, &target_ns, &file, &mut edits)?;
    }
    if namespace::preserve_bindings(
        ws,
        &file,
        &root,
        if isolated {
            selected
        } else {
            root.text_range()
        },
        fqn,
        &mut edits,
    ) {
        warnings.push("Unresolved function or constant calls may depend on runtime namespace fallback; review these bindings in the preview".into());
    }
    let mut ops = edits.into_ops()?;
    if isolated {
        let destination = target.expect("checked destination");
        ops = namespace::extract_class(ws, &file, &root, selected, &target_ns, destination, ops)?;
    } else {
        match target {
            Some(target) if target != file => ops.push(FileOp::Move(file.clone(), target)),
            Some(_) => {}
            None => warnings.push(
                "No PSR-4 root covers the target namespace; the file stays where it is".into(),
            ),
        }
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

#[cfg(test)]
#[path = "movement_namespace_tests.rs"]
mod namespace_tests;
