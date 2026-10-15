//! Static template render contexts. No application imports or rendering execute.
use crate::{
    db::{Analysis, FileInfo},
    scope::BindingKind,
};
use rustpy_syntax::{
    ast::{self, AstNode},
    SyntaxKind,
};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

fn text(expr: ast::Expr) -> Option<String> {
    match expr.unparen() {
        ast::Expr::String(s) => Some(s.value()),
        _ => None,
    }
}
fn imported(
    file: &FileInfo,
    at: rustpy_core::TextSize,
    expr: &ast::Expr,
) -> Option<(String, String, String)> {
    let mut parts = Vec::new();
    let mut e = expr.clone().unparen();
    while let ast::Expr::Attribute(a) = e {
        parts.push(a.attr_text().to_string());
        e = a.object()?.unparen();
    }
    let ast::Expr::Name(n) = e else { return None };
    let root = n.name_text();
    let ids = file.scopes.resolve(file.scopes.scope_at(at), &root)?;
    if ids.len() != 1 {
        return None;
    }
    let b = file.scopes.binding(ids[0]);
    if b.range.start() > at {
        return None;
    }
    let BindingKind::Import(i) = &b.kind else {
        return None;
    };
    if i.level != 0 {
        return None;
    }
    let mut path = i.name.clone().unwrap_or_default().to_string();
    for p in parts.into_iter().rev() {
        if !path.is_empty() {
            path.push('.')
        }
        path.push_str(&p)
    }
    Some((i.module.to_string(), path, root.to_string()))
}
fn trusted(db: &Analysis, module: &str) -> bool {
    db.module(module).is_none_or(|f| {
        f.path.starts_with("<typeshed>") || !db.resolver.roots.iter().any(|r| f.path.starts_with(r))
    })
}
fn retired(file: &FileInfo, root: &str) -> bool {
    for (count, node) in file.parse.syntax_node().descendants().enumerate() {
        if count > 16384 {
            return true;
        }
        if !matches!(
            node.kind(),
            SyntaxKind::ASSIGN_STMT
                | SyntaxKind::ANN_ASSIGN_STMT
                | SyntaxKind::AUG_ASSIGN_STMT
                | SyntaxKind::DEL_STMT
        ) {
            continue;
        }
        let targets: Vec<ast::Expr> = match node.kind() {
            SyntaxKind::ASSIGN_STMT => ast::AssignStmt::cast(node.clone()).unwrap().targets(),
            SyntaxKind::ANN_ASSIGN_STMT => ast::AnnAssignStmt::cast(node.clone())
                .unwrap()
                .target()
                .into_iter()
                .collect(),
            SyntaxKind::AUG_ASSIGN_STMT => ast::AugAssignStmt::cast(node.clone())
                .unwrap()
                .target()
                .into_iter()
                .collect(),
            _ => ast::DelStmt::cast(node.clone()).unwrap().targets(),
        };
        for target in targets {
            for (count, n) in target.syntax().descendants().take(4097).enumerate() {
                if count == 4096 {
                    return true;
                }
                if let Some(a) = ast::AttributeExpr::cast(n) {
                    if let Some(ast::Expr::Name(n)) = a.object().map(ast::Expr::unparen) {
                        if n.name_text() == root {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}
fn dictionary(
    file: &FileInfo,
    at: rustpy_core::TextSize,
    expr: ast::Expr,
    depth: usize,
    out: &mut BTreeSet<String>,
) {
    if depth > 8 {
        return;
    }
    match expr.unparen() {
        ast::Expr::Dict(d) => {
            for pair in d.items().take(256) {
                if let Some(name) = pair.key().and_then(text) {
                    if name.chars().next().is_some_and(rustpy_core::is_ident_start)
                        && name.chars().all(rustpy_core::is_ident_continue)
                    {
                        out.insert(name);
                    }
                }
            }
        }
        ast::Expr::Name(n) => {
            if let Some(ids) = file
                .scopes
                .resolve(file.scopes.scope_at(at), &n.name_text())
            {
                if ids.len() == 1 {
                    let b = file.scopes.binding(ids[0]);
                    if b.range.start() < at {
                        if let (BindingKind::Assignment, Some(range)) = (&b.kind, b.value) {
                            if let Some(expr) =
                                file.parse.syntax_node().descendants().find_map(|n| {
                                    ast::Expr::cast(n).filter(|e| e.text_range() == range)
                                })
                            {
                                dictionary(file, at, expr, depth + 1, out)
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
}
fn assigned(file: &FileInfo, at: rustpy_core::TextSize, expr: ast::Expr) -> Option<ast::Expr> {
    if let ast::Expr::Name(n) = expr.clone().unparen() {
        let ids = file
            .scopes
            .resolve(file.scopes.scope_at(at), &n.name_text())?;
        if ids.len() != 1 {
            return None;
        }
        let b = file.scopes.binding(ids[0]);
        if b.range.start() > at {
            return None;
        }
        let (BindingKind::Assignment, Some(range)) = (&b.kind, b.value) else {
            return None;
        };
        file.parse
            .syntax_node()
            .descendants()
            .find_map(|n| ast::Expr::cast(n).filter(|e| e.text_range() == range))
    } else {
        Some(expr)
    }
}
fn jinja_template(
    db: &Analysis,
    file: &FileInfo,
    at: rustpy_core::TextSize,
    expr: ast::Expr,
) -> Option<String> {
    let ast::Expr::Call(get) = assigned(file, at, expr)?.unparen() else {
        return None;
    };
    let ast::Expr::Attribute(member) = get.callee()?.unparen() else {
        return None;
    };
    if member.attr_text() != "get_template" {
        return None;
    }
    let object = member.object()?;
    let root = match object.clone().unparen() {
        ast::Expr::Name(n) => Some(n.name_text()),
        _ => None,
    };
    if root.as_ref().is_some_and(|r| retired(file, r)) {
        return None;
    }
    let ast::Expr::Call(environment) = assigned(file, at, object)?.unparen() else {
        return None;
    };
    let (module, name, root) = imported(file, at, &environment.callee()?)?;
    if module != "jinja2" || name != "Environment" || !trusted(db, &module) || retired(file, &root)
    {
        return None;
    }
    get.arg_list()?.positional().next().and_then(text)
}
/// Names from actual render calls whose literal template resolves to this file.
pub fn names(db: &Analysis, files: &[std::path::PathBuf], template: &Path) -> Vec<String> {
    let mut result = BTreeSet::new();
    let mut bytes = 0usize;
    for path in files.iter().take(256) {
        let Some(file) = db.file_for_path(path) else {
            continue;
        };
        bytes += file.text.len();
        if bytes > 8 * 1024 * 1024 {
            break;
        }
        let mut retired_roots = HashMap::new();
        for node in file.parse.syntax_node().descendants().take(16384) {
            let Some(call) = ast::CallExpr::cast(node) else {
                continue;
            };
            let Some(callee) = call.callee() else {
                continue;
            };
            let at = call.text_range().start();
            if let ast::Expr::Attribute(member) = callee.clone().unparen() {
                if member.attr_text() == "render" {
                    if let Some(name) = member
                        .object()
                        .and_then(|object| jinja_template(db, &file, at, object))
                    {
                        if template.ends_with(Path::new(&name)) {
                            if let Some(args) = call.arg_list() {
                                for value in args.positional().take(32) {
                                    dictionary(&file, at, value, 0, &mut result)
                                }
                                for keyword in args.keywords().take(256) {
                                    if let Some(name) = keyword.name() {
                                        result.insert(name.text().to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let Some((module, name, root)) = imported(&file, at, &callee) else {
                continue;
            };
            if !trusted(db, &module)
                || *retired_roots
                    .entry(root.clone())
                    .or_insert_with(|| retired(&file, &root))
            {
                continue;
            }
            let request_render = module == "django.shortcuts" && name == "render";
            let django =
                request_render || module == "django.template.loader" && name == "render_to_string";
            let flask = matches!(module.as_str(), "flask" | "flask.templating")
                && name == "render_template";
            let jinja = module == "jinja2" && name == "Environment";
            if !django && !flask && !jinja {
                continue;
            }
            let Some(args) = call.arg_list() else {
                continue;
            };
            let positional: Vec<_> = args.positional().take(33).collect();
            if positional.len() > 32 {
                continue;
            }
            if jinja {
                continue;
            } // Environment.get_template is resolved separately below.
            let index = usize::from(request_render);
            let template_name = positional.get(index).cloned().and_then(text).or_else(|| {
                args.keywords()
                    .find(|k| {
                        k.name().is_some_and(|n| {
                            matches!(n.text(), "template_name" | "template_name_or_list")
                        })
                    })
                    .and_then(|k| k.value())
                    .and_then(text)
            });
            let Some(name) = template_name else { continue };
            if !template.ends_with(Path::new(&name)) {
                continue;
            }
            if django {
                if let Some(context) = positional.get(index + 1) {
                    dictionary(&file, at, context.clone(), 0, &mut result)
                }
            }
            for keyword in args.keywords().take(256) {
                let Some(key) = keyword.name() else { continue };
                if django {
                    if key.text() == "context" {
                        if let Some(v) = keyword.value() {
                            dictionary(&file, at, v, 0, &mut result)
                        }
                    }
                } else if !matches!(key.text(), "template_name_or_list") {
                    result.insert(key.text().to_string());
                }
            }
            if flask {
                for arg in args.args().take(256) {
                    if let ast::AnyArg::StarStar(star) = arg {
                        if let Some(value) = ast::AnyArg::StarStar(star).value() {
                            dictionary(&file, at, value, 0, &mut result)
                        }
                    }
                }
            }
        }
    }
    result.into_iter().collect()
}
