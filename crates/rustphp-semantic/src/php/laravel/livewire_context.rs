use super::*;
use crate::php::{model::ClassInfo, names::NameContext, query};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};

fn literal(node: &PhpSyntaxNode) -> Option<String> {
    (node.kind() == N::Literal)
        .then(|| crate::php::types::decode_string(&node.text().to_string()))
        .flatten()
}
fn declaration(
    p: &LivewireProject<'_>,
    location: &Location,
) -> Option<(PhpSyntaxNode, PhpSyntaxNode)> {
    let root = p.db.parse(&location.path)?.syntax_node();
    let node = root
        .descendants()
        .filter(|n| n.text_range().contains_range(location.range))
        .filter(|n| matches!(n.kind().node(), Some(N::PropertyDecl | N::MethodDecl)))
        .min_by_key(|n| n.text_range().len())?;
    Some((root, node))
}
pub(super) fn attribute(p: &LivewireProject<'_>, location: &Location, fqn: &str) -> bool {
    let Some((root, node)) = declaration(p, location) else {
        return false;
    };
    let names = NameContext::at(&root, node.text_range().start());
    ast::children::<ast::AttributeGroup>(&node)
        .flat_map(|g| g.attributes().collect::<Vec<_>>())
        .any(|a| {
            a.name().is_some_and(|n| {
                names
                    .resolve_class_name(&n.syntax().text().to_string())
                    .eq_ignore_ascii_case(fqn)
            })
        })
}
pub(super) fn class_chain(
    p: &LivewireProject<'_>,
    class: &ClassInfo,
) -> Option<Vec<std::sync::Arc<ClassInfo>>> {
    let mut next = Some(class.fqn.clone());
    let mut out: Vec<std::sync::Arc<ClassInfo>> = Vec::new();
    while let Some(name) = next {
        if name.eq_ignore_ascii_case("Livewire\\Component")
            || name.eq_ignore_ascii_case("Livewire\\Volt\\Component")
        {
            let mut i = 0;
            while i < out.len() {
                if out.len() > 64 {
                    return None;
                }
                let traits = out[i].traits.clone();
                for name in traits {
                    if !out.iter().any(|c| c.fqn.eq_ignore_ascii_case(&name)) {
                        out.push(p.db.class(&name)?);
                    }
                }
                i += 1;
            }
            return Some(out);
        }
        if out.len() >= 32
            || out
                .iter()
                .any(|c: &std::sync::Arc<ClassInfo>| c.fqn.eq_ignore_ascii_case(&name))
        {
            return None;
        }
        let c = p.db.class(&name)?;
        next = c.parent.clone();
        out.push(c);
    }
    None
}
fn config_value(
    p: &LivewireProject<'_>,
    file: &str,
    key: &str,
) -> Option<Option<super::super::arrays::Value>> {
    let path = p.root.join(file);
    let Some(text) = p.db.text(&path) else {
        return Some(None);
    };
    let root = p.db.parse(&path)?.syntax_node();
    if root
        .children()
        .filter(|n| n.kind() == N::ReturnStmt)
        .count()
        != 1
        || root.children().any(|n| {
            matches!(
                n.kind().node(),
                Some(N::IfStmt | N::SwitchStmt | N::ExprStmt | N::FunctionDecl)
            )
        })
    {
        return None;
    }
    let array = super::super::arrays::returned_array(&text)?;
    if array.entries.iter().any(|e| e.key.is_none()) {
        return None;
    }
    Some(
        array
            .entries
            .into_iter()
            .rev()
            .find(|e| e.key.as_ref().is_some_and(|(k, _)| k == key))
            .map(|e| e.value),
    )
}
fn configured_path(
    p: &LivewireProject<'_>,
    value: &super::super::arrays::Value,
) -> Option<PathBuf> {
    if let Some(path) = value.as_str() {
        return Some(if Path::new(&path).is_absolute() {
            path.into()
        } else {
            p.root.join(path)
        });
    }
    let super::super::arrays::Value::Scalar(source) = value else {
        return None;
    };
    let source = format!("<?php {source};");
    let t = super::super::Toks::new(&source);
    let helper =
        (0..t.len()).find(|&i| t.is_name(i, "resource_path") || t.is_name(i, "base_path"))?;
    if helper != 1 || t.close_of(helper + 1)? + 2 != t.len() {
        return None;
    }
    let args = t.args(helper + 1);
    if args.len() != 1 || args[0].1 != args[0].0 + 1 {
        return None;
    }
    let (path, _) = t.string(args[0].0)?;
    let base = if t.is_name(helper, "resource_path") {
        p.root.join("resources")
    } else {
        p.root.into()
    };
    Some(base.join(path))
}
fn view_path(p: &LivewireProject<'_>, name: &str) -> Option<PathBuf> {
    if name.contains("::")
        || name.split('.').any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return None;
    }
    let roots = match config_value(p, "config/view.php", "paths")? {
        None => vec![p.root.join("resources/views")],
        Some(super::super::arrays::Value::Array(paths)) => paths
            .entries
            .iter()
            .map(|e| configured_path(p, &e.value))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    // Captured overlays count as existing views. A lower precedence root must
    // not be guessed while an earlier dynamic root is unknown.
    roots
        .into_iter()
        .map(|r| r.join(name.replace('.', "/")).with_extension("blade.php"))
        .find(|path| p.db.text(path).is_some())
}
fn conventional(
    p: &LivewireProject<'_>,
    class: &ClassInfo,
    registry: &registry::Registry,
) -> Option<PathBuf> {
    if registry.uncertain {
        return None;
    }
    if let Some(alias) = registry.names.get(&class.fqn.to_ascii_lowercase()) {
        let name = alias.as_ref()?;
        let root = match config_value(p, "config/livewire.php", "view_path")? {
            None => p.root.join("resources/views/livewire"),
            Some(v) => configured_path(p, &v)?,
        };
        return Some(
            root.join(name.replace('.', "/"))
                .with_extension("blade.php"),
        );
    }
    let namespace = match config_value(p, "config/livewire.php", "class_namespace")? {
        None => None,
        Some(v) => Some(v.as_str()?),
    };
    let relative = if let Some(ns) = namespace {
        PathBuf::from(
            class
                .fqn
                .strip_prefix(&format!("{}\\", ns.trim_matches('\\')))?
                .replace('\\', "/"),
        )
    } else {
        [
            p.root.join("app/Livewire"),
            p.root.join("app/Http/Livewire"),
        ]
        .iter()
        .find_map(|r| {
            class
                .location
                .path
                .strip_prefix(r)
                .ok()
                .map(|p| p.with_extension(""))
        })?
    };
    let mut path = match config_value(p, "config/livewire.php", "view_path")? {
        None => p.root.join("resources/views/livewire"),
        Some(v) => configured_path(p, &v)?,
    };
    for part in relative.components() {
        path.push(kebab(&part.as_os_str().to_string_lossy()));
    }
    Some(path.with_extension("blade.php"))
}

fn render_sites(
    p: &LivewireProject<'_>,
    c: &ClassInfo,
) -> Option<Vec<(PathBuf, BTreeMap<String, LivewireSymbol>)>> {
    let Some(method) = c.method("render") else {
        return None;
    };
    let result = (|| {
        let (root, node) = declaration(p, &method.location)?;
        let mut out = Vec::new();
        for ret in node.descendants().filter(|n| n.kind() == N::ReturnStmt) {
            if ret.ancestors().find(|n| n.kind() == N::MethodDecl).as_ref() != Some(&node) {
                continue;
            }
            // Only a literal, direct view helper return establishes ownership.
            let call = ret.children().find_map(ast::FuncCall::cast)?;
            let name = call.name()?.text_name();
            let names = NameContext::at(&root, call.syntax().text_range().start());
            let candidates =
                names.resolve_function_or_constant(&name, crate::php::names::NameRole::Function);
            let resolved = candidates
                .iter()
                .find(|n| p.db.function(n).is_some())
                .or_else(|| candidates.last());
            if !resolved.is_some_and(|n| n.eq_ignore_ascii_case("view")) {
                return Some(Vec::new());
            }
            let mut values: Vec<Option<ast::Expr>> = vec![None, None, None];
            let mut next = 0;
            for arg in call.args()?.args() {
                if arg.is_spread() {
                    return Some(Vec::new());
                }
                let index = if let Some(name) = arg.name() {
                    match name.name().as_str() {
                        "view" => 0,
                        "data" => 1,
                        "mergeData" => 2,
                        _ => return Some(Vec::new()),
                    }
                } else {
                    let n = next;
                    next += 1;
                    n
                };
                if index >= values.len() || values[index].is_some() {
                    return Some(Vec::new());
                }
                values[index] = Some(arg.value()?);
            }
            let template = literal(values[0].as_ref()?.syntax())?;
            let file = view_path(p, &template)?;
            let mut bindings = BTreeMap::new();
            if let Some(expr) = values[1].as_ref() {
                if let Some(array) = ast::ArrayExpr::cast(expr.syntax().clone()) {
                    for item in array.items() {
                        if item.is_spread() {
                            bindings.clear();
                            break;
                        }
                        let (Some(key), Some(value)) = (item.key(), item.value()) else {
                            continue;
                        };
                        let Some(name) = literal(key.syntax()).filter(|n| identifier(n)) else {
                            continue;
                        };
                        let ty = query::unit_at(
                            p.db,
                            &method.location.path,
                            &root,
                            value.syntax().text_range().start(),
                        )
                        .types
                        .type_of(value.syntax())
                        .cloned()
                        .unwrap_or(PhpType::Mixed);
                        bindings.insert(
                            name.clone(),
                            LivewireSymbol {
                                name: name.clone(),
                                ty: ty.clone(),
                                location: Location {
                                    path: method.location.path.clone(),
                                    range: key.syntax().text_range(),
                                },
                                detail: format!("{name}: {ty}"),
                                documentation: String::new(),
                                callable: false,
                                writable: false,
                            },
                        );
                    }
                }
            }
            out.push((file, bindings));
        }
        Some(out)
    })();
    Some(result.unwrap_or_default())
}
pub(super) fn component(p: &LivewireProject<'_>, view: &Path) -> Option<ComponentContext> {
    if p.php_files.len() > 2048 || p.cancelled() {
        return None;
    }
    let registry = registry::discover(p);
    let mut matches: Vec<_> = super::single::component(p, view).into_iter().collect();
    let mut budget = 16 * 1024 * 1024usize;
    for path in p.php_files.iter().take(2048) {
        if p.cancelled() {
            return None;
        }
        let Some(text) = p.db.text(path) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024 || text.len() > budget {
            return None;
        };
        budget -= text.len();
        let Some(model) = p.db.file_model(path) else {
            continue;
        };
        for c in &model.classes {
            if c.is_abstract
                || !p
                    .db
                    .class(&c.fqn)
                    .is_some_and(|resolved| resolved.location == c.location)
            {
                continue;
            }
            let Some(chain) = class_chain(p, c) else {
                continue;
            };
            let render = chain.iter().find_map(|c| render_sites(p, c));
            let sites = render.unwrap_or_else(|| {
                conventional(p, c, &registry)
                    .into_iter()
                    .map(|f| (f, BTreeMap::new()))
                    .collect()
            });
            let relevant: Vec<_> = sites.into_iter().filter(|(f, _)| f == view).collect();
            if relevant.is_empty() {
                continue;
            }
            let mut bindings = relevant[0].1.clone();
            for (_, site) in &relevant[1..] {
                bindings.retain(|n, s| {
                    site.get(n)
                        .is_some_and(|t| t.ty == s.ty && t.location == s.location)
                });
            }
            let mut ctx = ComponentContext {
                class: c.fqn.clone(),
                location: c.location.clone(),
                properties: BTreeMap::new(),
                actions: BTreeMap::new(),
                computed: BTreeMap::new(),
                view_bindings: bindings,
                sources: BTreeMap::new(),
            };
            populate(p, &c.fqn, &chain, &mut ctx);
            for name in [
                "config/view.php",
                "config/livewire.php",
                "bootstrap/providers.php",
                "config/app.php",
            ] {
                let path = p.root.join(name);
                if let Some(text) = p.db.text(&path) {
                    ctx.sources.insert(path, text.to_string());
                }
            }
            if let Some(text) = p.db.text(view) {
                ctx.sources.insert(view.into(), text.to_string());
            }
            matches.push(ctx);
        }
    }
    matches.sort_by(|a, b| a.class.cmp(&b.class));
    matches.dedup_by(|a, b| !a.class.is_empty() && a.class.eq_ignore_ascii_case(&b.class));
    (matches.len() == 1).then(|| matches.remove(0))
}

fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('-')
            }
            out.extend(c.to_lowercase())
        } else {
            out.push(c)
        }
    }
    out
}
pub(super) fn locked(p: &LivewireProject<'_>, location: &Location) -> bool {
    attribute(p, location, "Livewire\\Attributes\\Locked")
}

pub(super) fn writable(p: &LivewireProject<'_>, location: &Location) -> bool {
    if locked(p, location) {
        return false;
    }
    let Some((_, node)) = declaration(p, location) else {
        return false;
    };
    let Some(prop) = ast::PropertyDecl::cast(node) else {
        return false;
    };
    prop.hooks().next().is_none()
        && !prop
            .modifiers()
            .is_some_and(|m| m.has(ast::Modifier::PrivateSet) || m.has(ast::Modifier::ProtectedSet))
}

pub(super) fn populate(
    p: &LivewireProject<'_>,
    class_fqn: &str,
    chain: &[std::sync::Arc<ClassInfo>],
    ctx: &mut ComponentContext,
) {
    for class in chain {
        if let Some(text) = p.db.text(&class.location.path) {
            ctx.sources
                .insert(class.location.path.clone(), text.to_string());
        }
        for prop in &class.properties {
            if prop.magic {
                continue;
            }
            if let Some(mut symbol) = member_symbol(p, class_fqn, &prop.name, MemberKind::Property)
            {
                symbol.writable = !prop.readonly && !prop.read_only && writable(p, &prop.location);
                ctx.properties.entry(prop.name.clone()).or_insert(symbol);
            }
        }
        for method in &class.methods {
            if method.magic {
                continue;
            }
            let Some(mut symbol) = member_symbol(p, class_fqn, &method.name, MemberKind::Method)
            else {
                continue;
            };
            if attribute(p, &method.location, "Livewire\\Attributes\\Computed") {
                symbol.callable = false;
                symbol.writable = false;
                ctx.computed.entry(method.name.clone()).or_insert(symbol);
                continue;
            }
            // v2 computed property convention: getFooProperty().
            if method.name.starts_with("get")
                && method.name.ends_with("Property")
                && method.name.len() > 11
                && method.params.is_empty()
            {
                let name = &method.name[3..method.name.len() - 8];
                let mut chars = name.chars();
                symbol.name = chars
                    .next()
                    .into_iter()
                    .flat_map(char::to_lowercase)
                    .chain(chars)
                    .collect();
                symbol.callable = false;
                symbol.writable = false;
                ctx.computed.entry(symbol.name.clone()).or_insert(symbol);
                continue;
            }
            if action_allowed(&method.name) {
                ctx.actions.entry(method.name.clone()).or_insert(symbol);
            }
        }
    }
}
