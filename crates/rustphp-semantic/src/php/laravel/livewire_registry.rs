//! Literal registrations in statically registered application providers. Merely
//! finding a component() call in an arbitrary PHP file does not run/register it.
use super::*;
use crate::php::names::NameContext;
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N,
};
#[derive(Default)]
pub(super) struct Registry {
    pub names: BTreeMap<String, Option<String>>,
    pub uncertain: bool,
}
// A captured explicit parent edge remains evidence even when the external
// framework declaration is absent from the admitted source snapshot.
fn is_provider(p: &LivewireProject<'_>, name: &str) -> bool {
    let mut current = name.to_owned();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..32 {
        if current.eq_ignore_ascii_case("Illuminate\\Support\\ServiceProvider") {
            return true;
        }
        if p.cancelled() || !seen.insert(current.to_ascii_lowercase()) {
            return false;
        }
        let Some(parent) = p.db.class(&current).and_then(|class| class.parent.clone()) else {
            return false;
        };
        current = parent;
    }
    false
}
pub(super) fn discover(p: &LivewireProject<'_>) -> Registry {
    let mut registry = Registry::default();
    let mut providers = Vec::new();
    // Laravel 11+ application provider list. Older explicit app.providers lists
    // are handled by their literal array too, without assuming every app class runs.
    for file in ["bootstrap/providers.php", "config/app.php"] {
        let path = p.root.join(file);
        let Some(root) = p.db.parse(&path).map(|p| p.syntax_node()) else {
            continue;
        };
        for node in root
            .descendants()
            .filter(|n| n.kind() == N::ClassConstFetch)
        {
            if node.ancestors().any(|n| {
                matches!(
                    n.kind().node(),
                    Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::IfStmt | N::TernaryExpr)
                )
            }) {
                continue;
            }
            if file == "config/app.php"
                && !node.ancestors().filter_map(ast::ArrayItem::cast).any(|a| {
                    a.key()
                        .and_then(|k| {
                            crate::php::types::decode_string(&k.syntax().text().to_string())
                        })
                        .as_deref()
                        == Some("providers")
                })
            {
                continue;
            }
            let Some(fetch) = ast::ClassConstFetch::cast(node.clone()) else {
                continue;
            };
            if !fetch
                .name()
                .is_some_and(|n| n.name().eq_ignore_ascii_case("class"))
            {
                continue;
            }
            let Some(class) = fetch.class() else { continue };
            let name = NameContext::at(&root, node.text_range().start())
                .resolve_class_name(&class.text().to_string());
            if is_provider(p, &name) {
                providers.push(name)
            }
        }
    }
    providers.sort();
    providers.dedup();
    for name in providers.into_iter().take(256) {
        if p.cancelled() {
            registry.uncertain = true;
            break;
        }
        let Some(class) = p.db.class(&name) else {
            continue;
        };
        let Some(root) = p.db.parse(&class.location.path).map(|p| p.syntax_node()) else {
            continue;
        };
        for node in root.descendants().filter(|n| n.kind() == N::StaticCall) {
            let Some(call) = ast::StaticCall::cast(node.clone()) else {
                continue;
            };
            if !call
                .name()
                .is_some_and(|n| n.name().eq_ignore_ascii_case("component"))
            {
                continue;
            }
            let Some(target) = call.class() else { continue };
            let resolved = NameContext::at(&root, node.text_range().start())
                .resolve_class_name(&target.text().to_string());
            if !resolved.eq_ignore_ascii_case("Livewire\\Livewire") {
                continue;
            }
            // Registration order/branches cannot be simulated safely.
            if node.ancestors().any(|n| {
                matches!(
                    n.kind().node(),
                    Some(
                        N::IfStmt
                            | N::SwitchStmt
                            | N::ForStmt
                            | N::ForeachStmt
                            | N::WhileStmt
                            | N::DoWhileStmt
                            | N::TryStmt
                            | N::Closure
                            | N::ArrowFunction
                    )
                )
            }) {
                registry.uncertain = true;
                continue;
            }
            if !node.ancestors().any(|n| {
                n.kind() == N::ClassDecl && n.text_range().contains_range(class.location.range)
            }) {
                continue;
            }
            let method = node.ancestors().find_map(ast::MethodDecl::cast);
            if !method.is_some_and(|m| {
                m.name()
                    .is_some_and(|n| matches!(n.name().as_str(), "boot" | "register"))
            }) {
                continue;
            }
            let args: Vec<_> = call.args().map(|a| a.args().collect()).unwrap_or_default();
            if args.len() != 2 || args.iter().any(|a| a.is_spread() || a.name().is_some()) {
                registry.uncertain = true;
                continue;
            }
            let alias = args[0]
                .value()
                .and_then(|e| crate::php::types::decode_string(&e.syntax().text().to_string()));
            let target = args[1]
                .value()
                .and_then(|e| ast::ClassConstFetch::cast(e.syntax().clone()))
                .filter(|e| {
                    e.name()
                        .is_some_and(|n| n.name().eq_ignore_ascii_case("class"))
                })
                .and_then(|e| e.class())
                .map(|c| {
                    NameContext::at(&root, c.text_range().start())
                        .resolve_class_name(&c.text().to_string())
                });
            let Some(target) = target else {
                registry.uncertain = true;
                continue;
            };
            let key = target.to_ascii_lowercase();
            let name = alias.filter(|s| {
                !s.is_empty()
                    && s.split('.').all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    })
            });
            if let Some(old) = registry.names.get_mut(&key) {
                if *old != name {
                    *old = None
                }
            } else {
                registry.names.insert(key, name);
            }
        }
    }
    registry
}
