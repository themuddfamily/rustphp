//! Literal FilesystemLoader state, isolated by object and lexical scope. This
//! intentionally never combines unrelated loader objects by source-file order.
use super::*;
use crate::php::names::NameContext;
use crate::php::query;

fn args(list: Option<ast::ArgList>, names: &[&str]) -> Option<Vec<ast::Expr>> {
    let mut values: Vec<Option<ast::Expr>> = vec![None; names.len()];
    let mut next = 0;
    for arg in list?.args() {
        if arg.is_spread() {
            return None;
        }
        let slot = if let Some(name) = arg.name() {
            names
                .iter()
                .position(|n| *n == name.syntax().text().to_string())?
        } else {
            let slot = next;
            next += 1;
            slot
        };
        if slot >= values.len() || values[slot].is_some() {
            return None;
        }
        values[slot] = Some(arg.value()?);
    }
    while values.last().is_some_and(Option::is_none) {
        values.pop();
    }
    values.into_iter().collect()
}
fn constant(
    p: &LoaderProject<'_>,
    expr: &PhpSyntaxNode,
    file: &Path,
    depth: usize,
) -> Option<String> {
    if depth >= 16 {
        return None;
    }
    let raw = expr.text().to_string();
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("__DIR__") {
        return Some(file.parent()?.to_string_lossy().into());
    }
    if raw.eq_ignore_ascii_case("__FILE__") {
        return Some(file.to_string_lossy().into());
    }
    if let Some(value) = super::super::php::literal(raw) {
        return Some(value);
    }
    if let Some(binary) = ast::BinaryExpr::cast(expr.clone()) {
        if binary.op()?.text() == "." {
            return Some(format!(
                "{}{}",
                constant(p, binary.lhs()?.syntax(), file, depth + 1)?,
                constant(p, binary.rhs()?.syntax(), file, depth + 1)?
            ));
        }
    }
    if let Some(call) = ast::FuncCall::cast(expr.clone()) {
        if call
            .name()?
            .syntax()
            .text()
            .to_string()
            .trim_start_matches('\\')
            .eq_ignore_ascii_case("dirname")
        {
            let root = expr.ancestors().last()?;
            let context = NameContext::at(&root, expr.text_range().start());
            let candidates = context.resolve_function_or_constant(
                &call.name()?.syntax().text().to_string(),
                crate::php::names::NameRole::Function,
            );
            if p.db
                .first_function(&candidates)
                .is_some_and(|f| !f.fqn.eq_ignore_ascii_case("dirname"))
            {
                return None;
            }
            let args = args(call.args(), &["path", "levels"])?;
            let mut path = PathBuf::from(constant(p, args.first()?.syntax(), file, depth + 1)?);
            let levels = args
                .get(1)
                .map(|e| e.syntax().text().to_string().parse::<usize>().ok())
                .unwrap_or(Some(1))?;
            if levels > 16 {
                return None;
            }
            for _ in 0..levels {
                path = path.parent()?.into();
            }
            return Some(path.to_string_lossy().into());
        }
    }
    None
}
fn namespace_arg(args: &[ast::Expr], position: usize) -> Option<String> {
    let Some(expr) = args.get(position) else {
        return Some("__main__".into());
    };
    if let Some(fetch) = ast::ClassConstFetch::cast(expr.syntax().clone()) {
        if fetch.name()?.syntax().text().to_string() == "MAIN_NAMESPACE" {
            let class = fetch.class()?;
            let root = class.ancestors().last()?;
            if NameContext::at(&root, class.text_range().start())
                .resolve_class_name(&class.text().to_string())
                .eq_ignore_ascii_case("Twig\\Loader\\FilesystemLoader")
            {
                return Some("__main__".into());
            }
        }
    }
    super::super::php::literal(&expr.syntax().text().to_string())
        .and_then(|n| namespace(&n).map(str::to_string))
}

fn paths(
    p: &LoaderProject<'_>,
    file: &Path,
    node: &PhpSyntaxNode,
    base: Option<&Path>,
) -> Option<Vec<Option<PathBuf>>> {
    let items = if let Some(array) = ast::ArrayExpr::cast(node.clone()) {
        array
            .items()
            .map(|i| {
                if i.key().is_none() && !i.is_spread() {
                    i.value().map(|v| v.syntax().clone())
                } else {
                    None
                }
            })
            .collect::<Option<Vec<_>>>()?
    } else {
        vec![node.clone()]
    };
    Some(
        items
            .into_iter()
            .map(|n| {
                constant(p, &n, file, 0).and_then(|v| {
                    if Path::new(&v).is_absolute() {
                        safe_path(p.root, p.root, &v)
                    } else {
                        safe_path(p.root, base?, &v)
                    }
                })
            })
            .collect(),
    )
}
#[derive(Clone)]
struct Instance {
    loader: TwigLoader,
    base: Option<PathBuf>,
    active: bool,
}
fn constructor(
    p: &LoaderProject<'_>,
    file: &Path,
    root: &PhpSyntaxNode,
    new: &ast::NewExpr,
) -> Option<Instance> {
    let class = new.class()?;
    if !NameContext::at(root, class.text_range().start())
        .resolve_class_name(&class.text().to_string())
        .eq_ignore_ascii_case("Twig\\Loader\\FilesystemLoader")
    {
        return None;
    }
    let mut instance = Instance {
        loader: TwigLoader {
            configured: true,
            ..TwigLoader::default()
        },
        base: None,
        active: false,
    };
    instance
        .loader
        .namespaces
        .entry("__main__".into())
        .or_default();
    let mut constructor_args: Vec<Option<ast::Expr>> = vec![None, None];
    let mut next = 0;
    if let Some(list) = new.args() {
        for arg in list.args() {
            let slot = if let Some(name) = arg.name() {
                match name.syntax().text().to_string().as_str() {
                    "paths" => 0,
                    "rootPath" => 1,
                    _ => {
                        instance.loader.unknown = true;
                        return Some(instance);
                    }
                }
            } else {
                let slot = next;
                next += 1;
                slot
            };
            if arg.is_spread() || slot >= 2 || constructor_args[slot].is_some() {
                instance.loader.unknown = true;
                return Some(instance);
            }
            constructor_args[slot] = arg.value();
        }
    }
    let args = constructor_args;
    instance.base = args
        .get(1)
        .and_then(Option::as_ref)
        .and_then(|e| constant(p, e.syntax(), file, 0))
        .and_then(|v| {
            if Path::new(&v).is_absolute() {
                safe_path(p.root, p.root, &v)
            } else {
                None
            }
        });
    if let Some(value) = args.first().and_then(Option::as_ref) {
        match paths(p, file, value.syntax(), instance.base.as_deref()) {
            Some(paths) => {
                for path in paths {
                    instance.loader.add("__main__", path, false)
                }
            }
            None => instance.loader.add("__main__", None, false),
        }
    } else {
        instance
            .loader
            .namespaces
            .entry("__main__".into())
            .or_default();
    }
    Some(instance)
}
fn variable(node: &PhpSyntaxNode) -> Option<String> {
    ast::Variable::cast(node.clone()).map(|v| v.syntax().text().to_string())
}
fn conditional(node: &PhpSyntaxNode, scope: &PhpSyntaxNode) -> bool {
    node.ancestors().take_while(|n| n != scope).any(|n| {
        matches!(
            n.kind().node(),
            Some(
                N::IfStmt
                    | N::WhileStmt
                    | N::DoWhileStmt
                    | N::ForStmt
                    | N::ForeachStmt
                    | N::SwitchStmt
                    | N::TryStmt
                    | N::TernaryExpr
            )
        )
    })
}
fn apply(p: &LoaderProject<'_>, file: &Path, call: &ast::MethodCall, instance: &mut Instance) {
    let Some(name) = call
        .name()
        .map(|n| n.syntax().text().to_string().to_ascii_lowercase())
    else {
        instance.loader.unknown = true;
        return;
    };
    if !matches!(name.as_str(), "addpath" | "prependpath" | "setpaths") {
        return;
    }
    let Some(args) = args(
        call.args(),
        if name == "setpaths" {
            &["paths", "namespace"]
        } else {
            &["path", "namespace", "check"]
        },
    ) else {
        instance.loader.unknown = true;
        return;
    };
    let Some(ns) = namespace_arg(&args, 1) else {
        instance.loader.unknown = true;
        return;
    };
    if name == "setpaths" {
        instance
            .loader
            .namespaces
            .insert(ns.clone(), Roots::default());
    }
    let Some(value) = args.first() else {
        instance.loader.add(&ns, None, false);
        return;
    };
    if name != "setpaths" && ast::ArrayExpr::cast(value.syntax().clone()).is_some() {
        instance.loader.add(&ns, None, false);
        return;
    }
    match paths(p, file, value.syntax(), instance.base.as_deref()) {
        Some(paths) => {
            for path in paths {
                instance.loader.add(&ns, path, name == "prependpath")
            }
        }
        None => instance.loader.add(&ns, None, false),
    }
}
fn is_filesystem(
    p: &LoaderProject<'_>,
    file: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> bool {
    let ty = query::unit_at(p.db, file, root, node.text_range().start())
        .types
        .type_of(node)
        .cloned();
    matches!(ty,Some(PhpType::Named{fqn,..})if fqn.eq_ignore_ascii_case("Twig\\Loader\\FilesystemLoader")||p.db.is_subclass(&fqn,"Twig\\Loader\\FilesystemLoader"))
}
pub(super) fn php_loaders(p: &LoaderProject<'_>) -> Vec<TwigLoader> {
    let mut out = Vec::new();
    let mut budget = 8 * 1024 * 1024usize;
    for file in p.php_files.iter().take(2048) {
        if p.cancelled() {
            break;
        }
        let Some(text) = p.db.text(file) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024 {
            continue;
        }
        if text.len() > budget {
            break;
        }
        budget -= text.len();
        // Imports may alias FilesystemLoader, so inspect every captured PHP AST.
        let Some(parse) = p.db.parse(file) else {
            continue;
        };
        let root = parse.syntax_node();
        let mut states: BTreeMap<(usize, String), usize> = BTreeMap::new();
        let mut instances: Vec<Instance> = Vec::new();
        let mut constructors = BTreeSet::new();
        for node in root.descendants() {
            if p.cancelled() {
                return Vec::new();
            }
            let scope = node
                .ancestors()
                .find(|n| {
                    matches!(
                        n.kind().node(),
                        Some(
                            N::FunctionDecl
                                | N::MethodDecl
                                | N::Closure
                                | N::ArrowFunction
                                | N::SourceFile
                        )
                    )
                })
                .unwrap_or_else(|| root.clone());
            let scope_id = usize::from(scope.text_range().start());
            if let Some(assign) = ast::AssignExpr::cast(node.clone()) {
                let Some(target) = assign.target().and_then(|e| variable(e.syntax())) else {
                    continue;
                };
                let key = (scope_id, target.clone());
                if let Some(value) = assign.value() {
                    if let Some(new) = ast::NewExpr::cast(value.syntax().clone()) {
                        if let Some(mut instance) = constructor(p, file, &root, &new) {
                            if conditional(&node, &scope) {
                                instance.loader.unknown = true
                            }
                            constructors.insert(new.syntax().text_range().start());
                            let id = instances.len();
                            instances.push(instance);
                            states.insert(key, id);
                            continue;
                        }
                    }
                    if let Some(source) = variable(value.syntax()) {
                        if let Some(id) = states.get(&(scope_id, source)).copied() {
                            states.insert(key, id);
                            continue;
                        }
                    }
                }
                // Reassignment cannot keep the previous object's binding.
                states.remove(&key);
            }
            if let Some(call) = ast::MethodCall::cast(node.clone()) {
                let Some(object) = call.object() else {
                    continue;
                };
                let Some(name) = variable(object.syntax()) else {
                    continue;
                };
                let key = (scope_id, name);
                let method = call
                    .name()
                    .map(|n| n.syntax().text().to_string().to_ascii_lowercase());
                if method.is_none() {
                    if let Some(id) = states.get(&key) {
                        instances[*id].loader.unknown = true;
                    }
                    continue;
                }
                if !method.as_deref().is_some_and(|m| {
                    matches!(
                        m,
                        "addpath"
                            | "prependpath"
                            | "setpaths"
                            | "getpaths"
                            | "getnamespaces"
                            | "exists"
                            | "getsourcecontext"
                            | "getcachekey"
                            | "isfresh"
                    )
                }) {
                    if let Some(id) = states.get(&key) {
                        instances[*id].loader.unknown = true;
                    }
                    continue;
                }
                if !method
                    .as_deref()
                    .is_some_and(|m| matches!(m, "addpath" | "prependpath" | "setpaths"))
                {
                    continue;
                }
                if !states.contains_key(&key) {
                    if !is_filesystem(p, file, &root, object.syntax()) {
                        continue;
                    }
                    let id = instances.len();
                    instances.push(Instance {
                        loader: TwigLoader {
                            configured: true,
                            ..TwigLoader::default()
                        },
                        base: None,
                        active: false,
                    });
                    states.insert(key.clone(), id);
                }
                let instance = &mut instances[states[&key]];
                apply(p, file, &call, instance);
                instance.active = true;
                if conditional(&node, &scope) {
                    instance.loader.unknown = true
                }
            }
            if let Some(new) = ast::NewExpr::cast(node.clone()) {
                if constructors.insert(new.syntax().text_range().start()) {
                    if let Some(mut instance) = constructor(p, file, &root, &new) {
                        if conditional(&node, &scope) {
                            instance.loader.unknown = true
                        }
                        instances.push(instance);
                    }
                }
            }
        }
        out.extend(
            instances
                .into_iter()
                .filter(|i| i.active || !i.loader.namespaces.is_empty())
                .map(|i| i.loader),
        );
    }
    out
}
