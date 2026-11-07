//! Other PHP refactorings: Safe Delete, Make Static, Introduce Constructor
//! Property Promotion, Copy Class, Introduce Parameter, Extract Interface /
//! Superclass / Trait, Inline Field, and multi-member Pull Up.

#[path = "other_file_sync.rs"]
mod file_sync;
pub use file_sync::rename_file_with_class;
#[path = "other_closure.rs"]
mod closure_conversion;
pub use closure_conversion::closure_to_method;
#[path = "other_encapsulate.rs"]
mod encapsulate;
pub use encapsulate::{encapsulate_field, EncapsulateFieldOptions};

#[path = "other_interface.rs"]
mod interface_context;
pub use interface_context::ExtractTypeOptions;

use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::members::{class_node, dedent, insert_member, member_at, member_name, member_text};
use super::occurrences::{call_sites, occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{
    child_token, decl_name, enclosing_class, indent_at, indent_unit, kind, scope_of, sig_tokens,
    statement_deletion, tkind, trimmed_range,
};
use super::{is_identifier, is_reserved_class_name, EditSet, FileOp, PhpRefactoring, PhpWorkspace};

fn class_fqn(root: &PhpSyntaxNode, class: &PhpSyntaxNode) -> Option<String> {
    let name = decl_name(class)?;
    let ctx = NameContext::at(root, class.text_range().start());
    Some(if ctx.namespace.is_empty() {
        name.text().to_string()
    } else {
        format!("{}\\{}", ctx.namespace, name.text())
    })
}

fn modifiers_have(node: &PhpSyntaxNode, k: T) -> bool {
    node.children()
        .find(|c| kind(c) == Some(N::ModifierList))
        .is_some_and(|m| sig_tokens(&m).any(|t| tkind(&t) == k))
}

// ----- Safe Delete ---------------------------------------------------------------

/// Safe Delete: removes a class (its file when it declares only that
/// class), function, constant, member or parameter when nothing uses it.
/// With usages it fails unless `force` (the usages are then listed as
/// warnings and left as they are).
pub fn safe_delete(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    force: bool,
) -> Result<PhpRefactoring, String> {
    let symbol = symbol_at(ws, path, offset, false).ok_or("Nothing to delete here")?;
    // Parameters: remove them from the declaration and every call.
    if let Symbol::Variable {
        param_of: Some(callable),
        name,
        ..
    } = &symbol
    {
        let decl = callable_declaration(ws, callable).ok_or("The declaration was not found")?;
        let sig =
            super::change_signature::signature_at(ws, &decl.0, decl.1).ok_or("No signature")?;
        let uses = occurrences(ws, &symbol, Search::default())
            .into_iter()
            .filter(|o| o.kind == OccurrenceKind::Reference)
            .count();
        if uses > 0 && !force {
            return Err(format!("${name} is used {uses} time(s) in the body"));
        }
        let params: Vec<_> = sig
            .params
            .iter()
            .filter(|p| p.name != *name)
            .cloned()
            .collect();
        let mut r = super::change_signature::change_signature(
            ws,
            &decl.0,
            decl.1,
            "",
            &params,
            &sig.return_type,
        )?;
        r.title = format!("Safe delete parameter ${name}");
        return Ok(r);
    }
    if matches!(symbol, Symbol::Variable { .. } | Symbol::Namespace { .. }) {
        return Err(
            "Only classes, functions, constants, members and parameters can be safely deleted"
                .into(),
        );
    }
    let found = occurrences(
        ws,
        &symbol,
        Search {
            docs: true,
            strings: true,
            text: false,
        },
    );
    let usages: Vec<_> = found
        .iter()
        .filter(|o| !matches!(o.kind, OccurrenceKind::Declaration | OccurrenceKind::Import))
        .collect();
    let mut warnings = Vec::new();
    if !usages.is_empty() {
        let list: Vec<String> = usages
            .iter()
            .take(10)
            .map(|o| format!("{}@{}", o.path.display(), u32::from(o.range.start())))
            .collect();
        if !force {
            return Err(format!(
                "{} usage(s) found: {}",
                usages.len(),
                list.join(", ")
            ));
        }
        warnings.push(format!(
            "{} usage(s) remain: {}",
            usages.len(),
            list.join(", ")
        ));
    }
    let mut edits = EditSet::default();
    let mut extra = Vec::new();
    for o in found
        .iter()
        .filter(|o| matches!(o.kind, OccurrenceKind::Declaration | OccurrenceKind::Import))
    {
        let Some(text) = ws.text(&o.path) else {
            continue;
        };
        let Some(parse) = ws.db.parse(&o.path) else {
            continue;
        };
        let root = parse.syntax_node();
        let Some(token) = significant_token_at(&root, o.range.start()) else {
            continue;
        };
        let node = match o.kind {
            OccurrenceKind::Import => token
                .parent_ancestors()
                .find(|a| kind(a) == Some(N::UseDecl)),
            _ => token.parent_ancestors().find(|a| {
                matches!(
                    kind(a),
                    Some(
                        N::ClassDecl
                            | N::InterfaceDecl
                            | N::TraitDecl
                            | N::EnumDecl
                            | N::FunctionDecl
                            | N::MethodDecl
                            | N::PropertyDecl
                            | N::ClassConstDecl
                            | N::ConstDecl
                            | N::EnumCase
                    )
                )
            }),
        };
        let Some(node) = node else { continue };
        if o.kind == OccurrenceKind::Import
            && node
                .descendants()
                .filter(|d| kind(d) == Some(N::UseClause))
                .count()
                > 1
        {
            warnings.push(format!(
                "{}: a combined import must be edited by hand",
                o.path.display()
            ));
            continue;
        }
        let is_class = matches!(
            kind(&node),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
        );
        let single = ws.db.file_model(&o.path).is_some_and(|m| {
            m.classes.len() == 1 && m.functions.is_empty() && m.constants.is_empty()
        });
        if is_class && single {
            extra.push(FileOp::Delete(o.path.clone()));
            continue;
        }
        let (range, _) = member_text(&text, &node);
        let whole = statement_deletion(&text, &node);
        edits.add(
            &o.path,
            TextRange::new(range.start().min(whole.start()), whole.end()),
            "",
        );
    }
    let mut ops = edits.into_ops()?;
    // Edits to a deleted file are dropped.
    ops.retain(|op| !matches!(op, FileOp::Edit(p, _) if extra.iter().any(|d| matches!(d, FileOp::Delete(q) if q == p))));
    ops.extend(extra);
    Ok(PhpRefactoring {
        title: format!("Safe delete {} {}", symbol.describe(), symbol.name()),
        ops,
        warnings,
    })
}

/// The declaration (path, name offset) of a function or method symbol.
fn callable_declaration(
    ws: &PhpWorkspace,
    callable: &Symbol,
) -> Option<(std::path::PathBuf, TextSize)> {
    occurrences(ws, callable, Search::default())
        .into_iter()
        .find(|o| o.kind == OccurrenceKind::Declaration)
        .map(|o| (o.path, o.range.start()))
}

// ----- Make Static ------------------------------------------------------------------

/// Make Static: adds `static` to a method; `$this` becomes a parameter
/// (`$name`, typed with the class) and calls `$x->m(…)` become
/// `Class::m(…)` (`Class::m($x, …)` when the method used `$this`).
pub fn make_static(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    this_param: &str,
) -> Result<PhpRefactoring, String> {
    let this_param = this_param.trim_start_matches('$');
    if !is_identifier(this_param) || this_param == "this" {
        return Err(format!("'{this_param}' is not a valid parameter name"));
    }
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let root = ws.db.parse(path).ok_or("Cannot parse")?.syntax_node();
    let method = significant_token_at(&root, offset)
        .and_then(|t| {
            t.parent_ancestors()
                .find(|a| kind(a) == Some(N::MethodDecl))
        })
        .ok_or("Place the caret in a method")?;
    if modifiers_have(&method, T::Static) {
        return Err("The method is already static".into());
    }
    if decl_name(&method).is_some_and(|n| n.text().starts_with("__")) {
        return Err("Magic methods cannot be made static".into());
    }
    if modifiers_have(&method, T::Abstract) || method.children().all(|c| kind(&c) != Some(N::Block))
    {
        return Err("Abstract methods cannot be made static".into());
    }
    let name_token = decl_name(&method).ok_or("No method name")?;
    let class = enclosing_class(&method).ok_or("Not in a class")?;
    let fqn = class_fqn(&root, &class).ok_or("Anonymous classes are not supported")?;
    let short = fqn.rsplit('\\').next().unwrap_or(&fqn).to_string();
    let symbol = symbol_at(ws, path, name_token.text_range().start(), true)
        .ok_or("The method was not found")?;
    if let Symbol::Member { family, .. } = &symbol {
        if family.len() > 1 {
            return Err("The method overrides or is overridden; it cannot be made static".into());
        }
    }
    let uses_this: Vec<_> = method
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| tkind(t) == T::Variable && t.text() == "$this")
        .filter(|t| {
            t.parent().is_some_and(|p| {
                let s = scope_of(&p);
                s == method || kind(&s) == Some(N::Closure) && !modifiers_have(&s, T::Static)
            })
        })
        .collect();
    let mut edits = EditSet::default();
    // `static` after the visibility.
    let modifiers = method.children().find(|c| kind(c) == Some(N::ModifierList));
    match modifiers {
        Some(m) => edits.add(path, TextRange::empty(trimmed_range(&m).end()), " static"),
        None => edits.add(
            path,
            TextRange::empty(trimmed_range(&method).start()),
            "public static ",
        ),
    }
    if !uses_this.is_empty() {
        for t in &uses_this {
            edits.add(path, t.text_range(), format!("${this_param}"));
        }
        let list = method
            .children()
            .find(|c| kind(c) == Some(N::ParamList))
            .ok_or("No parameter list")?;
        let open = child_token(&list, T::LParen).ok_or("No parameter list")?;
        let has_params = list.children().any(|c| kind(&c) == Some(N::Param));
        edits.add(
            path,
            TextRange::empty(open.text_range().end()),
            format!(
                "{short} ${this_param}{}",
                if has_params { ", " } else { "" }
            ),
        );
    }
    let mut warnings = Vec::new();
    for (site_path, call) in call_sites(ws, &symbol) {
        let Some(site_text) = ws.text(&site_path) else {
            continue;
        };
        let Some(receiver) = call.first_child() else {
            continue;
        };
        let receiver_text = site_text[trimmed_range(&receiver)].to_string();
        let qualifier = if enclosing_class(&call)
            .and_then(|c| decl_name(&c))
            .is_some_and(|n| n.text().eq_ignore_ascii_case(&short))
        {
            "self".to_string()
        } else {
            format!("\\{fqn}")
        };
        match kind(&call) {
            Some(N::MethodCall | N::NullsafeMethodCall) => {
                let Some(id) = call.children().find(|c| kind(c) == Some(N::Identifier)) else {
                    continue;
                };
                // `$x->m(` → `Class::m(`
                edits.add(
                    &site_path,
                    TextRange::new(trimmed_range(&receiver).start(), trimmed_range(&id).start()),
                    format!("{qualifier}::"),
                );
                if !uses_this.is_empty() {
                    let Some(list) = call.children().find(|c| kind(c) == Some(N::ArgList)) else {
                        continue;
                    };
                    let Some(open) = child_token(&list, T::LParen) else {
                        continue;
                    };
                    let has_args = list.children().any(|c| kind(&c) == Some(N::Arg));
                    edits.add(
                        &site_path,
                        TextRange::empty(open.text_range().end()),
                        format!("{receiver_text}{}", if has_args { ", " } else { "" }),
                    );
                } else if !matches!(kind(&receiver), Some(N::Variable)) {
                    warnings.push(format!(
                        "{}: the receiver `{receiver_text}` is no longer evaluated",
                        site_path.display()
                    ));
                }
            }
            Some(N::StaticCall) if !uses_this.is_empty() => {
                warnings.push(format!(
                    "{}: a static-style call needs an object argument",
                    site_path.display()
                ));
            }
            _ => {}
        }
    }
    let _ = &text;
    Ok(PhpRefactoring {
        title: format!("Make {}() static", name_token.text()),
        ops: edits.into_ops()?,
        warnings,
    })
}

// ----- Constructor property promotion -------------------------------------------------

/// Introduce Constructor Property Promotion: properties assigned from a
/// constructor parameter (`$this->x = $x;`) become promoted parameters.
pub fn promote_constructor_properties(
    path: &Path,
    text: &str,
    offset: TextSize,
) -> Result<PhpRefactoring, String> {
    let parsed = rustphp_syntax::php::parse(text);
    if !parsed.ok() {
        return Err("The file has syntax errors".into());
    }
    let root = parsed.syntax_node();
    let class = significant_token_at(&root, offset)
        .and_then(|t| {
            t.parent_ancestors()
                .find(|a| matches!(kind(a), Some(N::ClassDecl | N::TraitDecl | N::EnumDecl)))
        })
        .ok_or("Place the caret in a class")?;
    let ctor = class
        .descendants()
        .filter(|d| kind(d) == Some(N::MethodDecl))
        .find(|m| decl_name(m).is_some_and(|n| n.text().eq_ignore_ascii_case("__construct")))
        .ok_or("The class has no constructor")?;
    let body = ctor
        .children()
        .find(|c| kind(c) == Some(N::Block))
        .ok_or("The constructor has no body")?;
    let params: Vec<PhpSyntaxNode> = ctor
        .children()
        .find(|c| kind(c) == Some(N::ParamList))
        .map(|l| l.children().filter(|p| kind(p) == Some(N::Param)).collect())
        .unwrap_or_default();
    let mut edits = EditSet::default();
    let mut promoted = Vec::new();
    let mut deleted: Vec<TextRange> = Vec::new();
    for param in &params {
        if param.children().any(|c| kind(&c) == Some(N::ModifierList))
            || sig_tokens(param).any(|t| tkind(&t) == T::Ellipsis)
        {
            continue;
        }
        let Some(var) = sig_tokens(param).find(|t| tkind(t) == T::Variable) else {
            continue;
        };
        let pname = &var.text()[1..];
        // `$this->name = $name;` directly in the body.
        let assignment = body.children().find(|s| {
            kind(s) == Some(N::ExprStmt)
                && s.children().next().is_some_and(|a| {
                    kind(&a) == Some(N::AssignExpr)
                        && sig_tokens(&a)
                            .map(|t| t.text().to_string())
                            .collect::<Vec<_>>()
                            .join("")
                            == format!("$this->{pname}=${pname}")
                })
        });
        let Some(assignment) = assignment else {
            continue;
        };
        // The property: declared alone, without a default.
        let property = class
            .descendants()
            .filter(|d| kind(d) == Some(N::PropertyDecl))
            .find(|p| {
                p.descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .any(|t| tkind(&t) == T::Variable && &t.text()[1..] == pname)
            });
        let Some(property) = property else { continue };
        let items = property
            .children()
            .filter(|c| kind(c) == Some(N::PropertyItem))
            .count();
        let has_default = property.descendants().any(|d| {
            kind(&d) == Some(N::PropertyItem) && d.children().any(|c| super::syntax::is_expr(&c))
        });
        if items != 1 || has_default || modifiers_have(&property, T::Static) {
            continue;
        }
        // Other writes to the parameter variable before the assignment would change the meaning.
        let written = body
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .any(|t| {
                t.text() == var.text()
                    && t.text_range().end() <= assignment.text_range().start()
                    && t.parent().and_then(|p| p.parent()).is_some_and(|g| {
                        kind(&g) == Some(N::AssignExpr)
                            && g.first_child().as_ref() == t.parent().as_ref()
                    })
            });
        if written {
            continue;
        }
        let modifiers = property
            .children()
            .find(|c| kind(c) == Some(N::ModifierList))
            .map(|m| {
                sig_tokens(&m)
                    .filter(|t| tkind(t) != T::Var)
                    .map(|t| t.text().to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "public".into());
        let prop_type = property
            .children()
            .find(|c| {
                matches!(
                    kind(c),
                    Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
                )
            })
            .map(|t| text[trimmed_range(&t)].to_string());
        let callable_type = |t: &str| {
            t.to_ascii_lowercase()
                .split(['|', '?', ' ', '(', ')'])
                .any(|p| p == "callable")
        };
        let param_type_text = param
            .children()
            .find(|c| {
                matches!(
                    kind(c),
                    Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
                )
            })
            .map(|t| text[trimmed_range(&t)].to_string())
            .unwrap_or_default();
        if callable_type(&param_type_text) || prop_type.as_deref().is_some_and(callable_type) {
            continue;
        }
        let param_has_type = param.children().any(|c| {
            matches!(
                kind(&c),
                Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
            )
        });
        let insertion = match (&prop_type, param_has_type) {
            (Some(ty), false) => format!("{modifiers} {ty} "),
            _ => format!("{modifiers} "),
        };
        edits.add(
            path,
            TextRange::empty(trimmed_range(param).start()),
            insertion,
        );
        edits.add(path, statement_deletion(text, &assignment), "");
        let (range, _) = member_text(text, &property);
        let whole = statement_deletion(text, &property);
        deleted.push(TextRange::new(
            range.start().min(whole.start()),
            whole.end(),
        ));
        promoted.push(format!("${pname}"));
    }
    if promoted.is_empty() {
        return Err("No property is assigned from a constructor parameter".into());
    }
    // Adjacent property deletions merge; a block emptied right after `{`
    // also takes the blank line that followed it.
    deleted.sort_by_key(|r| r.start());
    let mut merged: Vec<TextRange> = Vec::new();
    for r in deleted {
        match merged.last_mut() {
            Some(last) if last.end() == r.start() => *last = TextRange::new(last.start(), r.end()),
            _ => merged.push(r),
        }
    }
    for r in merged {
        let start = usize::from(r.start());
        let mut end = usize::from(r.end());
        let after_brace = text[..start].trim_end().ends_with('{');
        let rest = &text[end..];
        if after_brace {
            if let Some(nl) = rest.find('\n') {
                if rest[..nl].trim().is_empty() {
                    end += nl + 1;
                }
            }
        }
        edits.add(path, super::syntax::range(start, end), "");
    }
    Ok(PhpRefactoring {
        title: format!("Promote {} to constructor properties", promoted.join(", ")),
        ops: edits.into_ops()?,
        warnings: Vec::new(),
    })
}

// ----- Copy Class ---------------------------------------------------------------------

/// Copy Class: a copy of the class declaration file under a new name (and
/// optionally another namespace), placed per PSR-4 (else next to it).
pub fn copy_class(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    new_name: &str,
    target_namespace: Option<&str>,
) -> Result<PhpRefactoring, String> {
    if super::occurrences::anonymous_at(ws, path, offset) {
        return Err("Anonymous classes cannot be copied as named declarations".into());
    }
    if !is_identifier(new_name) || is_reserved_class_name(new_name) {
        return Err(format!("'{new_name}' is not a valid class name"));
    }
    let symbol = symbol_at(ws, path, offset, false)
        .filter(|s| matches!(s, Symbol::Class { .. }))
        .or_else(|| {
            ws.db.file_model(path).and_then(|m| {
                m.classes
                    .first()
                    .map(|c| Symbol::Class { fqn: c.fqn.clone() })
            })
        })
        .ok_or("Place the caret on a class")?;
    let Symbol::Class { fqn } = &symbol else {
        unreachable!()
    };
    let info = ws.db.class(fqn).ok_or("The class was not found")?;
    let file = info.location.path.clone();
    let text = ws.text(&file).ok_or("Cannot read the class")?;
    let root = ws.db.parse(&file).ok_or("Cannot parse")?.syntax_node();
    let model = ws.db.file_model(&file).ok_or("Cannot read the class")?;
    if model.classes.len() > 1 {
        return Err("The file declares several classes; copy it as a file instead".into());
    }
    let old_ns = fqn.rsplit_once('\\').map_or("", |(ns, _)| ns).to_string();
    let new_ns = target_namespace
        .map(|n| n.trim().trim_matches('\\').to_string())
        .unwrap_or(old_ns.clone());
    let new_fqn = if new_ns.is_empty() {
        new_name.to_string()
    } else {
        format!("{new_ns}\\{new_name}")
    };
    if ws.db.class(&new_fqn).is_some() {
        return Err(format!("Class {new_fqn} already exists"));
    }
    // Rewrite the declaration name, self-references by short name and the namespace.
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    for t in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&t) == T::String && t.text().eq_ignore_ascii_case(&info.name) {
            let parent = t.parent().and_then(|p| kind(&p));
            let decl = parent == Some(N::Identifier)
                && t.parent().and_then(|p| p.parent()).is_some_and(|d| {
                    matches!(
                        kind(&d),
                        Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
                    )
                });
            let reference = parent == Some(N::Name)
                && t.parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| !matches!(kind(&p), Some(N::UseClause | N::NamespaceDecl)));
            if decl || reference {
                edits.push((t.text_range(), new_name.to_string()));
            }
        }
    }
    if new_ns != old_ns {
        match super::syntax::file_namespace(&root)
            .and_then(|ns| ns.children().find(|c| kind(c) == Some(N::Name)))
        {
            Some(name) if !new_ns.is_empty() => edits.push((trimmed_range(&name), new_ns.clone())),
            Some(_) => return Err("Copying into the global namespace is not supported".into()),
            None => {
                let open = text.find("<?php").map_or(0, |i| i + 5);
                let after = text[open..].find('\n').map_or(text.len(), |i| open + i + 1);
                edits.push((
                    super::syntax::range(after, after),
                    format!("\nnamespace {new_ns};\n"),
                ));
            }
        }
    }
    let copied = super::apply_edits(&text, &edits);
    let target = ws
        .psr4_path(&new_fqn)
        .unwrap_or_else(|| file.with_file_name(format!("{new_name}.php")));
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    Ok(PhpRefactoring {
        title: format!("Copy {} to {new_fqn}", info.name),
        ops: vec![FileOp::Create(target, copied)],
        warnings: if new_ns != old_ns {
            vec![
                "Classes of the old namespace used without imports may need `use` statements"
                    .into(),
            ]
        } else {
            Vec::new()
        },
    })
}

// ----- Introduce Parameter ----------------------------------------------------------------

/// Introduce Parameter: the selected expression (without local variables)
/// becomes a new last parameter. With `optional` it gets the expression as
/// default value; otherwise every call passes the expression.
pub fn introduce_parameter(
    ws: &PhpWorkspace,
    path: &Path,
    selection: TextRange,
    name: &str,
    optional: bool,
) -> Result<PhpRefactoring, String> {
    let name = name.trim_start_matches('$');
    if !is_identifier(name) || name == "this" {
        return Err(format!("'{name}' is not a valid parameter name"));
    }
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let root = ws.db.parse(path).ok_or("Cannot parse")?.syntax_node();
    let expr = super::extract::selected_expression(&root, &text, selection)
        .ok_or("Select an expression")?;
    if sig_tokens(&expr).any(|t| tkind(&t) == T::Variable) {
        return Err("The expression uses variables; only expressions without variables can become a parameter".into());
    }
    let func = expr
        .ancestors()
        .find(|a| matches!(kind(a), Some(N::FunctionDecl | N::MethodDecl)))
        .ok_or("Select an expression inside a function or method")?;
    let name_token = decl_name(&func).ok_or("No function name")?;
    let sig = super::change_signature::signature_at(ws, path, name_token.text_range().start())
        .ok_or("No signature")?;
    if sig.params.iter().any(|p| p.name == name) {
        return Err(format!("${name} already exists"));
    }
    if sig.params.last().is_some_and(|p| p.variadic) {
        return Err("A parameter cannot follow a variadic parameter".into());
    }
    let value = text[trimmed_range(&expr)].to_string();
    let mut params = sig.params.clone();
    params.push(super::change_signature::ParamSpec {
        old_index: None,
        name: name.to_string(),
        default: if optional {
            value.clone()
        } else {
            String::new()
        },
        call_value: if optional {
            String::new()
        } else {
            value.clone()
        },
        ..Default::default()
    });
    let mut r = super::change_signature::change_signature(
        ws,
        path,
        name_token.text_range().start(),
        "",
        &params,
        &sig.return_type,
    )?;
    // Replace the expression in the body.
    let mut edits = EditSet::default();
    for op in std::mem::take(&mut r.ops) {
        if let FileOp::Edit(p, list) = op {
            for (range, t) in list {
                edits.add(&p, range, t);
            }
        }
    }
    edits.add(path, trimmed_range(&expr), format!("${name}"));
    r.ops = edits.into_ops()?;
    r.title = format!("Introduce parameter ${name}");
    Ok(r)
}

// ----- Extract Interface / Superclass / Trait ---------------------------------------------------

/// What Extract Interface / Superclass / Trait creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractKind {
    /// Public method signatures; the class `implements` it.
    Interface,
    /// An abstract class receiving the members; the class `extends` it.
    Superclass,
    /// A trait receiving the members; the class `use`s it.
    Trait,
}

/// Extracts the members named in `members` (all public methods when empty
/// for interfaces) of the class at `offset` into a new interface,
/// superclass or trait `name` in the class's namespace.
pub fn extract_type(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    name: &str,
    what: ExtractKind,
    members: &[String],
) -> Result<PhpRefactoring, String> {
    extract_type_with_options(
        ws,
        path,
        offset,
        name,
        what,
        members,
        &ExtractTypeOptions::default(),
    )
}

/// Extracts a type and optionally generalizes proven interface consumers.
pub fn extract_type_with_options(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    name: &str,
    what: ExtractKind,
    members: &[String],
    options: &ExtractTypeOptions,
) -> Result<PhpRefactoring, String> {
    if !is_identifier(name) || is_reserved_class_name(name) {
        return Err(format!("'{name}' is not a valid name"));
    }
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let parse = ws.db.parse(path).ok_or("Cannot parse")?;
    if what == ExtractKind::Interface && !parse.ok() {
        return Err("Fix source syntax errors before interface extraction".into());
    }
    let root = parse.syntax_node();
    if root.text() != text.as_ref() {
        return Err("The source changed while planning extraction".into());
    }
    let class = significant_token_at(&root, offset)
        .and_then(|t| {
            t.parent_ancestors()
                .find(|a| matches!(kind(a), Some(N::ClassDecl)))
        })
        .ok_or("Place the caret in a class")?;
    let fqn = class_fqn(&root, &class).ok_or("Anonymous classes are not supported")?;
    let ns = fqn
        .rsplit_once('\\')
        .map_or(String::new(), |(ns, _)| ns.to_string());
    let new_fqn = if ns.is_empty() {
        name.to_string()
    } else {
        format!("{ns}\\{name}")
    };
    if ws.db.class(&new_fqn).is_some() {
        return Err(format!("{new_fqn} already exists"));
    }
    let list = class
        .children()
        .find(|c| kind(c) == Some(N::MemberList))
        .ok_or("No class body")?;
    let chosen: Vec<PhpSyntaxNode> = list
        .children()
        .filter(|m| {
            matches!(
                kind(m),
                Some(N::MethodDecl | N::PropertyDecl | N::ClassConstDecl)
            )
        })
        .filter(|m| {
            if members.is_empty() {
                what == ExtractKind::Interface
                    && kind(m) == Some(N::MethodDecl)
                    && !modifiers_have(m, T::Private)
                    && !modifiers_have(m, T::Protected)
                    && !member_name(m).starts_with("__")
            } else {
                members
                    .iter()
                    .any(|n| n.trim_start_matches('$') == member_name(m))
            }
        })
        .collect();
    if chosen.is_empty() {
        return Err("No members selected".into());
    }
    let unit = indent_unit(&text);
    let mut body = Vec::new();
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    for m in &chosen {
        let (range, _) = member_text(&text, m);
        match what {
            ExtractKind::Interface => {
                if kind(m) == Some(N::PropertyDecl) {
                    return Err("Interfaces cannot declare properties".into());
                }
                if kind(m) == Some(N::MethodDecl) {
                    if modifiers_have(m, T::Private) || modifiers_have(m, T::Protected) {
                        return Err(format!("{}() is not public", member_name(m)));
                    }
                    let sig = interface_context::signature(ws, path, &root, m, range, &fqn)?;
                    body.push(format!("{sig};"));
                } else {
                    if modifiers_have(m, T::Private) || modifiers_have(m, T::Protected) {
                        return Err(
                            "Only public constants can be extracted into an interface".into()
                        );
                    }
                    body.push(format!(
                        "{};",
                        interface_context::signature(ws, path, &root, m, range, &fqn)?
                    ));
                    edits.add(path, statement_deletion(&text, m), "");
                }
            }
            ExtractKind::Superclass | ExtractKind::Trait => {
                let (moved, _) = dedent(&text, range);
                let moved = if moved.contains("private ") && what == ExtractKind::Superclass {
                    warnings.push(format!(
                        "{} was private; it becomes protected",
                        member_name(m)
                    ));
                    moved.replacen("private ", "protected ", 1)
                } else {
                    moved
                };
                body.push(moved);
                let whole = statement_deletion(&text, m);
                edits.add(
                    path,
                    TextRange::new(range.start().min(whole.start()), whole.end()),
                    "",
                );
            }
        }
    }
    let keyword = match what {
        ExtractKind::Interface => "interface",
        ExtractKind::Superclass if options.concrete_superclass => {
            if body.iter().any(|m| {
                m.lines()
                    .any(|l| l.trim_start().starts_with("abstract ") && l.contains("function"))
            }) {
                return Err(
                    "A concrete superclass cannot receive abstract methods; extract an abstract class"
                        .into(),
                );
            }
            "class"
        }
        ExtractKind::Superclass => "abstract class",
        ExtractKind::Trait => "trait",
    };
    let header = match what {
        ExtractKind::Superclass => class
            .children()
            .find(|c| kind(c) == Some(N::ExtendsClause))
            .map(|e| format!(" {}", &text[trimmed_range(&e)]))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let members_text = body
        .iter()
        .map(|b| {
            b.lines()
                .map(|l| {
                    if l.trim().is_empty() {
                        String::new()
                    } else {
                        format!("{unit}{l}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let uses: String = if what == ExtractKind::Interface {
        interface_context::scoped_imports(&root, class.text_range().start(), name)?
    } else {
        root.children()
            .chain(
                super::syntax::file_namespace(&root)
                    .and_then(|n| n.children().find(|c| kind(c) == Some(N::Block)))
                    .into_iter()
                    .flat_map(|b| b.children().collect::<Vec<_>>()),
            )
            .filter(|c| kind(c) == Some(N::UseDecl))
            .map(|u| format!("{}\n", &text[trimmed_range(&u)]))
            .collect()
    };
    let ns_line = if ns.is_empty() {
        String::new()
    } else {
        format!("namespace {ns};\n\n")
    };
    let uses_block = if uses.is_empty() {
        String::new()
    } else {
        format!("{uses}\n")
    };
    let file_text =
        format!("<?php\n\n{ns_line}{uses_block}{keyword} {name}{header}\n{{\n{members_text}\n}}\n");
    let target = ws
        .psr4_path(&new_fqn)
        .unwrap_or_else(|| path.with_file_name(format!("{name}.php")));
    if target.exists() || ws.text(&target).is_some() {
        return Err(format!("{} already exists", target.display()));
    }
    // Link the class to the new type.
    let name_token = decl_name(&class).ok_or("No class name")?;
    match what {
        ExtractKind::Interface => match class
            .children()
            .find(|c| kind(c) == Some(N::ImplementsClause))
        {
            Some(clause) => edits.add(
                path,
                TextRange::empty(trimmed_range(&clause).end()),
                format!(", {name}"),
            ),
            None => {
                let after = class
                    .children()
                    .find(|c| kind(c) == Some(N::ExtendsClause))
                    .map_or(name_token.text_range().end(), |e| trimmed_range(&e).end());
                edits.add(path, TextRange::empty(after), format!(" implements {name}"));
            }
        },
        ExtractKind::Superclass => {
            match class.children().find(|c| kind(c) == Some(N::ExtendsClause)) {
                Some(clause) => edits.add(path, trimmed_range(&clause), format!("extends {name}")),
                None => edits.add(
                    path,
                    TextRange::empty(name_token.text_range().end()),
                    format!(" extends {name}"),
                ),
            }
        }
        ExtractKind::Trait => {
            let open = child_token(&list, T::LBrace).ok_or("No class body")?;
            let indent = format!(
                "{}{unit}",
                indent_at(&text, usize::from(trimmed_range(&class).start()))
            );
            edits.add(
                path,
                TextRange::empty(open.text_range().end()),
                format!("\n{indent}use {name};\n"),
            );
        }
    }
    if what == ExtractKind::Interface && options.use_interface_where_possible {
        interface_context::generalize_consumers(
            ws,
            &fqn,
            &new_fqn,
            &chosen,
            &mut edits,
            &mut warnings,
        )?;
    }
    if ws.text(path).as_deref() != Some(text.as_ref()) {
        return Err("The source changed while planning extraction".into());
    }
    let mut ops = edits.into_ops()?;
    ops.push(FileOp::Create(target, file_text));
    let _ = MemberKind::Method;
    Ok(PhpRefactoring {
        title: format!(
            "Extract {} {name} from {}",
            keyword.trim_start_matches("abstract "),
            name_token.text()
        ),
        ops,
        warnings,
    })
}

// ----- Inline Field ---------------------------------------------------------------------------

/// Inline Field: a private property that is only read and has a constant
/// default value is replaced by that value everywhere in its class, and
/// removed.
pub fn inline_field(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
) -> Result<PhpRefactoring, String> {
    let symbol = symbol_at(ws, path, offset, false).ok_or("Place the caret on a property")?;
    let Symbol::Member {
        kind: MemberKind::Property,
        name,
        ..
    } = &symbol
    else {
        return Err("Place the caret on a property".into());
    };
    let found = occurrences(ws, &symbol, Search::default());
    let decl = found
        .iter()
        .find(|o| o.kind == OccurrenceKind::Declaration)
        .ok_or("The declaration was not found")?;
    let text = ws.text(&decl.path).ok_or("Cannot read the file")?;
    let root = ws.db.parse(&decl.path).ok_or("Cannot parse")?.syntax_node();
    let token = significant_token_at(&root, decl.range.start()).ok_or("No declaration")?;
    let item = token
        .parent()
        .filter(|p| kind(p) == Some(N::PropertyItem))
        .ok_or("Promoted properties cannot be inlined")?;
    let property = item.parent().ok_or("No declaration")?;
    let value = item
        .children()
        .find(super::syntax::is_expr)
        .ok_or("The property has no default value")?;
    if sig_tokens(&value).any(|t| tkind(&t) == T::Variable) {
        return Err("The default value is not constant".into());
    }
    if property
        .children()
        .filter(|c| kind(c) == Some(N::PropertyItem))
        .count()
        > 1
    {
        return Err("Split the property declaration first".into());
    }
    let value_text = text[trimmed_range(&value)].to_string();
    let mut edits = EditSet::default();
    for o in found.iter().filter(|o| o.kind == OccurrenceKind::Reference) {
        let Some(parse) = ws.db.parse(&o.path) else {
            continue;
        };
        let r = parse.syntax_node();
        let Some(t) = significant_token_at(&r, o.range.start()) else {
            continue;
        };
        let fetch = t
            .parent_ancestors()
            .find(|a| {
                matches!(
                    kind(a),
                    Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch)
                )
            })
            .ok_or("Unexpected property reference")?;
        let written = fetch.parent().is_some_and(|p| {
            kind(&p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(&fetch)
                || matches!(
                    kind(&p),
                    Some(N::PrefixExpr | N::PostfixExpr | N::ArrayDimFetch | N::UnsetStmt)
                )
        });
        if written {
            return Err(format!("${name} is written; it cannot be inlined"));
        }
        let wrapped = if super::syntax::needs_parens_at(&value, &fetch) {
            format!("({value_text})")
        } else {
            value_text.clone()
        };
        edits.add(&o.path, trimmed_range(&fetch), wrapped);
    }
    let (range, _) = member_text(&text, &property);
    let whole = statement_deletion(&text, &property);
    edits.add(
        &decl.path,
        TextRange::new(range.start().min(whole.start()), whole.end()),
        "",
    );
    Ok(PhpRefactoring {
        title: format!("Inline field ${name}"),
        ops: edits.into_ops()?,
        warnings: Vec::new(),
    })
}

// ----- Multi-member Pull Up ---------------------------------------------------------------------

/// Pull Up of several members at once (by name), into one target.
pub fn pull_up_members(
    ws: &PhpWorkspace,
    path: &Path,
    names: &[String],
    target: &str,
    make_abstract: bool,
) -> Result<PhpRefactoring, String> {
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let root = ws.db.parse(path).ok_or("Cannot parse")?.syntax_node();
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    let mut titles = Vec::new();
    // Each member is planned against the original texts; the target insertions
    // share one position and are concatenated.
    for name in names {
        let bare = name.trim_start_matches('$');
        let member = root
            .descendants()
            .filter(|d| {
                matches!(
                    kind(d),
                    Some(N::MethodDecl | N::PropertyDecl | N::ClassConstDecl)
                )
            })
            .find(|m| member_name(m) == bare)
            .ok_or_else(|| format!("Member {name} was not found"))?;
        let at = decl_name(&member)
            .map(|t| t.text_range().start())
            .unwrap_or_else(|| trimmed_range(&member).start());
        let r = super::members::pull_up_with_members(ws, path, at, target, make_abstract, names)?;
        warnings.extend(r.warnings);
        titles.push(bare.to_string());
        for op in r.ops {
            if let FileOp::Edit(p, list) = op {
                for (range, t) in list {
                    edits.add(&p, range, t);
                }
            }
        }
    }
    let _ = (&text, member_at, class_node, insert_member);
    Ok(PhpRefactoring {
        title: format!("Pull {} up to {target}", titles.join(", ")),
        ops: edits.into_ops()?,
        warnings,
    })
}
