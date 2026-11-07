//! Statically proven PHP producers; never execute a loader or extension.
use super::*;
use crate::php::{names::NameContext, query};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};

pub(super) fn literal(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let q = raw.as_bytes().first().copied()?;
    if !matches!(q, b'\'' | b'"') || raw.as_bytes().last() != Some(&q) || raw.len() < 2 {
        return None;
    }
    let inside = &raw[1..raw.len() - 1];
    if q == b'"' && (inside.contains('$') || inside.contains('\\')) {
        return None;
    }
    let mut out = String::new();
    let mut chars = inside.chars().peekable();
    while let Some(c) = chars.next() {
        if c == q as char {
            return None;
        }
        if c == '\\' && chars.peek().is_some_and(|c| *c == '\\' || *c == '\'') {
            out.push(chars.next()?)
        } else {
            out.push(c)
        }
    }
    Some(out)
}
fn expression_type(
    p: &TwigProject<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> PhpType {
    query::unit_at(p.db, path, root, node.text_range().start())
        .types
        .type_of(node)
        .cloned()
        .unwrap_or(PhpType::Mixed)
}
fn receiver_matches(p: &TwigProject<'_>, ty: &PhpType, base: &str) -> bool {
    match ty {
        PhpType::Named { fqn, .. } if p.db.class_declaration_files(fqn).len() <= 1 => {
            fqn.eq_ignore_ascii_case(base) || p.db.is_subclass(fqn, base)
        }
        _ => false,
    }
}
fn args_named(list: Option<ast::ArgList>, names: &[&str]) -> Option<Vec<ast::Expr>> {
    let mut values = arg_slots(list, names)?;
    while values.last().is_some_and(Option::is_none) {
        values.pop();
    }
    values.into_iter().collect()
}
/// Positional/named arguments by parameter slot; skipped named parameters stay `None`.
fn arg_slots(list: Option<ast::ArgList>, names: &[&str]) -> Option<Vec<Option<ast::Expr>>> {
    let mut values: Vec<Option<ast::Expr>> = vec![None; names.len()];
    let mut next = 0;
    for arg in list?.args() {
        if arg.is_spread() {
            return None;
        }
        let slot = if let Some(name) = arg.name() {
            names.iter().position(|n| name.syntax().text() == *n)?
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
    Some(values)
}

fn context_array(
    p: &TwigProject<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Context {
    let mut out = Context::new();
    if let Some(array) = ast::ArrayExpr::cast(node.clone()) {
        for item in array.items() {
            if item.is_spread() {
                return Context::new();
            }
            let (Some(key), Some(value)) = (item.key(), item.value()) else {
                continue;
            };
            let Some(name) = literal(&key.syntax().text().to_string()) else {
                return Context::new();
            };
            out.insert(
                name.clone(),
                TwigSymbol::value(
                    &name,
                    expression_type(p, path, root, value.syntax()),
                    Some(Location {
                        path: path.into(),
                        range: key.syntax().text_range(),
                    }),
                ),
            );
        }
    } else if let Some(fields) = expression_type(p, path, root, node).shape_fields() {
        for (name, ty, optional) in fields {
            if !optional {
                out.insert(name.clone(), TwigSymbol::value(name, ty.clone(), None));
            }
        }
    }
    out
}
/// Merge render sites by intersection: a context key absent from one caller is
/// not promised, and a dynamic context contributes no promised keys.
pub(super) fn render_contexts(p: &TwigProject<'_>) -> BTreeMap<PathBuf, Context> {
    render_data(p).0
}
pub(super) fn render_data(p: &TwigProject<'_>) -> (BTreeMap<PathBuf, Context>, Vec<RenderSite>) {
    let mut evidence = Vec::new();
    let mut sites: BTreeMap<PathBuf, Vec<Context>> = BTreeMap::new();
    let mut budget = 16 * 1024 * 1024usize;
    for path in p.php_files.iter().take(2048) {
        if p.cancelled() {
            return (BTreeMap::new(), Vec::new());
        }
        let Some(text) = p.db.text(path) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024
            || !text.contains("render") && !text.contains("stream") && !text.contains("#[")
        {
            continue;
        }
        if text.len() > budget {
            break;
        }
        budget -= text.len();
        let Some(parse) = p.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for node in root.descendants() {
            if p.cancelled() {
                return (BTreeMap::new(), Vec::new());
            }
            if let Some(call) = ast::MethodCall::cast(node.clone()) {
                let Some(name) = call.name().map(|n| n.syntax().text().to_string()) else {
                    continue;
                };
                if !matches!(name.as_str(), "render" | "renderView" | "stream") {
                    continue;
                }
                let Some(object) = call.object() else {
                    continue;
                };
                let ty = expression_type(p, path, &root, object.syntax());
                if !receiver_matches(p, &ty, "Twig\\Environment")
                    && !receiver_matches(
                        p,
                        &ty,
                        "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
                    )
                {
                    continue;
                }
                let Some(args) = args_named(
                    call.args(),
                    if receiver_matches(p, &ty, "Twig\\Environment") {
                        &["name", "context"]
                    } else {
                        &["view", "parameters", "response"]
                    },
                ) else {
                    continue;
                };
                let Some(template) = args
                    .first()
                    .and_then(|v| literal(&v.syntax().text().to_string()))
                else {
                    continue;
                };
                let Some((target, _)) = p.template(&template, path) else {
                    continue;
                };
                evidence.push(render_site(path, &node, target));
                sites.entry(target.clone()).or_default().push(
                    args.get(1)
                        .map(|v| context_array(p, path, &root, v.syntax()))
                        .unwrap_or_default(),
                );
            }
            // #[Template('page.html.twig')] on a controller returning an array.
            if node.kind() == N::MethodDecl {
                let Some(method) = ast::MethodDecl::cast(node.clone()) else {
                    continue;
                };
                let _ = method;
                let matching = node
                    .children()
                    .filter(|n| n.kind() == N::AttributeGroup)
                    .flat_map(|group| group.children().collect::<Vec<_>>())
                    .filter(|n| n.kind() == N::Attribute)
                    .find_map(|attr| {
                        let name = attr.children().find(|n| n.kind() == N::Name)?;
                        if !NameContext::at(&root, name.text_range().start())
                            .resolve_class_name(&crate::php::names::compact_text(&name))
                            .eq_ignore_ascii_case("Symfony\\Bridge\\Twig\\Attribute\\Template")
                        {
                            return None;
                        }
                        let list = attr.children().find_map(ast::ArgList::cast);
                        let args = args_named(list, &["template", "vars", "isStreamable"])?;
                        args.first()
                            .and_then(|a| literal(&a.syntax().text().to_string()))
                            .and_then(|name| p.template(&name, path).map(|(file, _)| file.clone()))
                    });
                if let Some(target) = matching {
                    evidence.push(render_site(path, &node, &target));
                    for ret in node.descendants().filter(|n| n.kind() == N::ReturnStmt) {
                        if ret.ancestors().find(|n| n.kind() == N::MethodDecl).as_ref()
                            != Some(&node)
                        {
                            continue;
                        }
                        if let Some(expr) = ret.children().find_map(ast::Expr::cast) {
                            sites.entry(target.clone()).or_default().push(context_array(
                                p,
                                path,
                                &root,
                                expr.syntax(),
                            ));
                        }
                    }
                }
            }
        }
    }
    let contexts = sites
        .into_iter()
        .map(|(path, mut sites)| {
            let mut result = sites.pop().unwrap_or_default();
            for site in sites {
                result.retain(|name, s| {
                    if let Some(other) = site.get(name) {
                        s.ty = PhpType::union([s.ty.clone(), other.ty.clone()]);
                        s.detail = format!("{name}: {}", s.ty);
                        s.locations.extend(other.locations.clone());
                        true
                    } else {
                        false
                    }
                })
            }
            (path, result)
        })
        .collect();
    (contexts, evidence)
}

fn render_site(path: &Path, node: &PhpSyntaxNode, template: &Path) -> RenderSite {
    let owner = node.ancestors().find_map(ast::FunctionLike::cast);
    let caller = owner
        .as_ref()
        .and_then(|f| f.name())
        .map(|name| name.syntax().text_range())
        .unwrap_or(node.text_range());
    RenderSite {
        caller: Location {
            path: path.into(),
            range: caller,
        },
        scope: owner.map_or(node.text_range(), |f| f.syntax().text_range()),
        evidence: node.text_range(),
        template: template.into(),
    }
}

fn callable(
    p: &TwigProject<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    expr: &ast::Expr,
    name: &str,
) -> Option<TwigSymbol> {
    let ty = expression_type(p, path, root, expr.syntax());
    if let Some(signature) = ty.callable_signature().filter(|_| {
        ast::ArrayExpr::cast(expr.syntax().clone()).is_none()
            && literal(&expr.syntax().text().to_string()).is_none()
    }) {
        let mut symbol = TwigSymbol::value(
            name,
            PhpType::CallableSignature(Box::new(signature.clone())),
            Some(Location {
                path: path.into(),
                range: expr.syntax().text_range(),
            }),
        );
        symbol.callable = true;
        let reference = ast::MethodCall::cast(expr.syntax().clone())
            .and_then(|c| c.name().map(|n| n.syntax().clone()))
            .or_else(|| {
                ast::StaticCall::cast(expr.syntax().clone())
                    .and_then(|c| c.name().map(|n| n.syntax().clone()))
            })
            .or_else(|| ast::FuncCall::cast(expr.syntax().clone()).and_then(|c| c.callee()));
        let resolved =
            reference.and_then(|n| query::resolve_at(p.db, path, n.text_range().start()));
        if let Some(resolved) = resolved {
            if let Some(location) = resolved.location() {
                symbol.locations = vec![location]
            };
            match resolved {
                query::Resolved::Function {
                    function: Some(f), ..
                } => symbol.documentation = f.description.clone(),
                query::Resolved::Member(m) => {
                    symbol.documentation = m.method.map(|m| m.description).unwrap_or_default()
                }
                _ => {}
            }
        }
        return Some(symbol);
    }
    // RuntimeLoader class::class method arrays are valid Twig callables even
    // when the runtime method is not static. Resolve the actual declaration.
    if let Some(array) = ast::ArrayExpr::cast(expr.syntax().clone()) {
        let items: Vec<_> = array.items().collect();
        if items.len() != 2 || items.iter().any(|i| i.key().is_some() || i.is_spread()) {
            return None;
        }
        let first = items[0].value()?;
        let method = literal(&items[1].value()?.syntax().text().to_string())?;
        let ty = if let Some(fetch) = ast::ClassConstFetch::cast(first.syntax().clone()) {
            if fetch
                .name()?
                .syntax()
                .text()
                .to_string()
                .eq_ignore_ascii_case("class")
            {
                let class = fetch.class()?;
                PhpType::named(
                    NameContext::at(root, class.text_range().start())
                        .resolve_class_name(&class.text().to_string()),
                )
            } else {
                return None;
            }
        } else if let Some(class) = literal(&first.syntax().text().to_string()) {
            PhpType::named(class)
        } else {
            expression_type(p, path, root, first.syntax())
        };
        let member = p.db.member(&ty, MemberKind::Method, &method)?;
        let info = member.method?;
        if member.visibility != Visibility::Public {
            return None;
        }
        return Some(signature_symbol(
            name,
            member.ty,
            &info.params,
            info.description,
            member.location,
        ));
    }
    if let Some(target) = literal(&expr.syntax().text().to_string()) {
        if let Some((class, method)) = target.split_once("::") {
            let member =
                p.db.member(&PhpType::named(class), MemberKind::Method, method)?;
            let info = member.method?;
            if !member.is_static || member.visibility != Visibility::Public {
                return None;
            }
            return Some(signature_symbol(
                name,
                member.ty,
                &info.params,
                info.description,
                member.location,
            ));
        }
        // PHP callable strings are runtime FQNs, not names relative to imports.
        let f = p.db.function(target.trim_start_matches('\\'))?;
        return Some(signature_symbol(
            name,
            f.return_type.clone(),
            &f.params,
            f.description.clone(),
            f.location.clone(),
        ));
    }
    None
}
fn signature_symbol(
    name: &str,
    ret: PhpType,
    params: &[crate::php::model::ParamInfo],
    doc: String,
    location: Location,
) -> TwigSymbol {
    use crate::php::types::{CallableParameter, CallableSignature};
    let signature = CallableSignature {
        params: params
            .iter()
            .map(|p| CallableParameter {
                name: Some(p.name.clone()),
                ty: p.ty.clone(),
                optional: p.has_default || p.variadic,
                variadic: p.variadic,
                by_ref: p.by_ref,
            })
            .collect(),
        return_type: Box::new(ret),
        is_closure: false,
        by_ref: false,
        templates: vec![],
        defaults: vec![],
        native_params: vec![],
    };
    let mut s = TwigSymbol::value(
        name,
        PhpType::CallableSignature(Box::new(signature)),
        Some(location),
    );
    s.callable = true;
    s.documentation = doc;
    s
}
pub(super) fn extensions(p: &TwigProject<'_>) -> Extensions {
    let mut budget = 16 * 1024 * 1024usize;
    let mut result = Extensions::default();
    let mut conflicting = std::collections::BTreeSet::new();
    for path in p.php_files.iter().take(2048) {
        if p.cancelled() {
            return Extensions::default();
        }
        let Some(text) = p.db.text(path) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024
            || !text.contains("TwigFunction") && !text.contains("TwigFilter")
        {
            continue;
        }
        if text.len() > budget {
            break;
        }
        budget -= text.len();
        let Some(parse) = p.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for node in root.descendants() {
            if p.cancelled() {
                return Extensions::default();
            }
            let Some(new) = ast::NewExpr::cast(node.clone()) else {
                continue;
            };
            let Some(class) = new.class() else { continue };
            let fqn = NameContext::at(&root, class.text_range().start())
                .resolve_class_name(&class.text().to_string());
            let filter = match fqn.to_ascii_lowercase().as_str() {
                "twig\\twigfunction" => false,
                "twig\\twigfilter" => true,
                _ => continue,
            };
            let Some(arguments) = args_named(new.args(), &["name", "callable", "options"]) else {
                continue;
            };
            if arguments.len() < 2 || arguments.len() > 3 {
                continue;
            }
            let Some(name) =
                literal(&arguments[0].syntax().text().to_string()).filter(|n| !n.contains('*'))
            else {
                continue;
            };
            let registered = node.ancestors().any(|ancestor| {
                if let Some(call) = ast::MethodCall::cast(ancestor.clone()) {
                    let wanted = if filter { "addFilter" } else { "addFunction" };
                    return args_named(call.args(), &[if filter { "filter" } else { "function" }])
                        .is_some_and(|a| a.first().is_some_and(|a| a.syntax() == &node))
                        && call.name().is_some_and(|n| n.syntax().text() == wanted)
                        && call.object().is_some_and(|o| {
                            receiver_matches(
                                p,
                                &expression_type(p, path, &root, o.syntax()),
                                "Twig\\Environment",
                            )
                        });
                }
                if let Some(method) = ast::MethodDecl::cast(ancestor.clone()) {
                    let wanted = if filter { "getFilters" } else { "getFunctions" };
                    let returned = node
                        .ancestors()
                        .take_while(|a| a != &ancestor)
                        .find(|a| a.kind() == N::ReturnStmt);
                    let direct = returned
                        .and_then(|r| r.children().find_map(ast::ArrayExpr::cast))
                        .is_some_and(|a| {
                            a.items()
                                .any(|item| item.value().is_some_and(|v| v.syntax() == &node))
                        });
                    if !direct {
                        return false;
                    }
                    if !method.name().is_some_and(|n| n.syntax().text() == wanted) {
                        return false;
                    }
                    let unit = query::unit_at(p.db, path, &root, node.text_range().start());
                    return unit.class.is_some_and(|c| {
                        p.db.is_subclass(&c.fqn, "Twig\\Extension\\ExtensionInterface")
                            || p.db
                                .is_subclass(&c.fqn, "Twig\\Extension\\AbstractExtension")
                    });
                }
                false
            });
            if !registered {
                continue;
            }
            let Some(mut symbol) = callable(p, path, &root, &arguments[1], &name) else {
                continue;
            };
            let mut injected = 0;
            let mut valid = true;
            let mut variadic = false;
            if let Some(options) = arguments.get(2) {
                if let Some(array) = ast::ArrayExpr::cast(options.syntax().clone()) {
                    for item in array.items() {
                        let Some(key) = item
                            .key()
                            .and_then(|e| literal(&e.syntax().text().to_string()))
                        else {
                            valid = false;
                            break;
                        };
                        let value = item.value().map(|v| v.syntax().text().to_string());
                        if matches!(
                            key.as_str(),
                            "needs_environment" | "needs_context" | "needs_charset" | "is_variadic"
                        ) {
                            match value.as_deref().map(str::trim) {
                                Some("true") => {
                                    if key == "is_variadic" {
                                        variadic = true
                                    } else {
                                        injected += 1
                                    }
                                }
                                Some("false") => {}
                                _ => valid = false,
                            }
                        }
                    }
                } else {
                    valid = false
                }
            }
            if !valid {
                continue;
            }
            if !shape_signature(&mut symbol, filter, injected, variadic, &name) {
                continue;
            }
            register(&mut result, &mut conflicting, filter, name, symbol);
        }
    }
    attribute_extensions(p, &mut result, &mut conflicting, budget);
    result
}
/// Registration order across services is not known: never pick an
/// arbitrary conflicting extension implementation.
fn register(
    result: &mut Extensions,
    conflicting: &mut std::collections::BTreeSet<(bool, String)>,
    filter: bool,
    name: String,
    symbol: TwigSymbol,
) {
    let key = (filter, name.clone());
    let map = if filter {
        &mut result.filters
    } else {
        &mut result.functions
    };
    if conflicting.contains(&key) {
        return;
    }
    if let Some(old) = map.get(&name) {
        if old.ty != symbol.ty || old.locations != symbol.locations {
            map.remove(&name);
            conflicting.insert(key);
        }
    } else {
        map.insert(name, symbol);
    }
}
/// Drops injected environment/context/charset parameters and the filter
/// value, marks the variadic tail and describes the Twig-visible signature.
fn shape_signature(
    symbol: &mut TwigSymbol,
    filter: bool,
    injected: usize,
    variadic: bool,
    name: &str,
) -> bool {
    if let PhpType::CallableSignature(signature) = &mut symbol.ty {
        if signature.params.len() < injected {
            return false;
        }
        signature.params.drain(..injected);
        if filter {
            if signature.params.is_empty() {
                return false;
            }
            signature.params.remove(0);
        }
        if variadic {
            if let Some(last) = signature.params.last_mut() {
                last.variadic = true;
                last.optional = true;
            }
        }
        symbol.detail = format!(
            "{} {}({}) → {}",
            if filter { "filter" } else { "function" },
            name,
            signature
                .params
                .iter()
                .map(|p| format!(
                    "{}: {}{}",
                    p.name.as_deref().unwrap_or("arg"),
                    p.ty,
                    if p.optional { " = …" } else { "" }
                ))
                .collect::<Vec<_>>()
                .join(", "),
            signature.return_type
        );
    }
    true
}
/// Twig 3.21 `#[AsTwigFilter]`/`#[AsTwigFunction]` methods on project classes
/// (autoconfigured as `twig.attribute_extension` services by Symfony).
fn attribute_extensions(
    p: &TwigProject<'_>,
    result: &mut Extensions,
    conflicting: &mut std::collections::BTreeSet<(bool, String)>,
    mut budget: usize,
) {
    for path in p.php_files.iter().take(2048) {
        if p.cancelled() {
            return;
        }
        let Some(text) = p.db.text(path) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024
            || !text.contains("AsTwigFilter") && !text.contains("AsTwigFunction")
        {
            continue;
        }
        if text.len() > budget {
            break;
        }
        budget -= text.len();
        let Some(parse) = p.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for method in root.descendants().filter_map(ast::MethodDecl::cast) {
            if p.cancelled() {
                return;
            }
            let Some(method_name) = method.name().map(|n| n.name()) else {
                continue;
            };
            let names = NameContext::at(&root, method.syntax().text_range().start());
            for attribute in method
                .syntax()
                .children()
                .filter_map(ast::AttributeGroup::cast)
                .flat_map(|g| g.attributes().collect::<Vec<_>>())
            {
                let Some(attribute_name) = attribute.name() else {
                    continue;
                };
                let filter = match names
                    .resolve_class_name(&attribute_name.text_name())
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "twig\\attribute\\astwigfilter" => true,
                    "twig\\attribute\\astwigfunction" => false,
                    _ => continue,
                };
                let Some(arguments) = arg_slots(
                    attribute.args(),
                    &[
                        "name",
                        "needsCharset",
                        "needsEnvironment",
                        "needsContext",
                        "needsIsSandboxed",
                        "isSafe",
                        "isSafeCallback",
                        "preEscape",
                        "preservesSafety",
                        "deprecationInfo",
                        "isVariadic",
                    ],
                ) else {
                    continue;
                };
                let Some(name) = arguments
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(|e| literal(&e.syntax().text().to_string()))
                    .filter(|n| !n.is_empty() && !n.contains('*'))
                else {
                    continue;
                };
                let flag = |index: usize| -> Option<bool> {
                    match arguments
                        .get(index)
                        .and_then(Option::as_ref)
                        .map(|e| e.syntax().text().to_string())
                    {
                        None => Some(false),
                        Some(value) => match value.trim() {
                            "true" => Some(true),
                            "false" | "null" => Some(false),
                            _ => None,
                        },
                    }
                };
                let (Some(charset), Some(environment), Some(context), Some(variadic)) =
                    (flag(1), flag(2), flag(3), flag(10))
                else {
                    continue;
                };
                let unit = query::unit_at(p.db, path, &root, method.syntax().text_range().start());
                let Some(class) = unit.class else { continue };
                let Some(member) = p.db.member(
                    &PhpType::named(&class.fqn),
                    MemberKind::Method,
                    &method_name,
                ) else {
                    continue;
                };
                let Some(info) = member.method else { continue };
                if member.visibility != Visibility::Public {
                    continue;
                }
                let mut symbol = signature_symbol(
                    &name,
                    member.ty,
                    &info.params,
                    info.description,
                    member.location,
                );
                let injected = [charset, environment, context]
                    .iter()
                    .filter(|flag| **flag)
                    .count();
                if !shape_signature(&mut symbol, filter, injected, variadic, &name) {
                    continue;
                }
                register(result, conflicting, filter, name, symbol);
            }
        }
    }
}
