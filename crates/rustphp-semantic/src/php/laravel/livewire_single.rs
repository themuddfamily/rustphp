//! Livewire 4 source-local class components. Anonymous identities remain
//! physical declarations; no invented runtime FQN enters the semantic DB.
use super::*;
use crate::php::{model, names::NameContext};
use rustphp_syntax::php::{
    ast::{self, Modifier, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
fn attr(root: &PhpSyntaxNode, node: &PhpSyntaxNode, fqn: &str) -> bool {
    let names = NameContext::at(root, node.text_range().start());
    ast::children::<ast::AttributeGroup>(node)
        .flat_map(|g| g.attributes().collect::<Vec<_>>())
        .any(|a| {
            a.name().is_some_and(|n| {
                names
                    .resolve_class_name(&n.text_name())
                    .eq_ignore_ascii_case(fqn)
            })
        })
}
pub(super) fn component(p: &LivewireProject<'_>, view: &Path) -> Option<ComponentContext> {
    let text = p.db.text(view)?;
    if text.len() > 2 * 1024 * 1024 {
        return None;
    }
    let root = p.db.parse(view)?.syntax_node();
    let mut matches = Vec::new();
    for anon in root.descendants().filter_map(ast::AnonymousClass::cast) {
        if p.cancelled() {
            return None;
        }
        if anon.syntax().ancestors().skip(1).any(|n| {
            matches!(
                n.kind().node(),
                Some(
                    N::MethodDecl
                        | N::FunctionDecl
                        | N::Closure
                        | N::ArrowFunction
                        | N::ClassDecl
                        | N::AnonymousClass
                )
            )
        }) {
            continue;
        }
        let Some(parent) = anon
            .syntax()
            .children()
            .find(|n| n.kind() == N::ExtendsClause)
            .and_then(|n| n.children().find_map(ast::NameList::cast))
            .and_then(|names| names.names().next())
        else {
            continue;
        };
        let names = NameContext::at(&root, anon.syntax().text_range().start());
        let parent = names.resolve_class_name(&parent.text_name());
        if !parent.eq_ignore_ascii_case("Livewire\\Component")
            && !p.db.is_subclass(&parent, "Livewire\\Component")
        {
            continue;
        }
        let mut ctx = ComponentContext {
            class: String::new(),
            location: Location {
                path: view.into(),
                range: anon.syntax().text_range(),
            },
            properties: BTreeMap::new(),
            actions: BTreeMap::new(),
            computed: BTreeMap::new(),
            view_bindings: BTreeMap::new(),
            sources: BTreeMap::from([(view.into(), text.to_string())]),
        };
        if !parent.eq_ignore_ascii_case("Livewire\\Component") {
            let base = p.db.class(&parent)?;
            let chain = context::class_chain(p, &base)?;
            context::populate(p, &parent, &chain, &mut ctx);
        }
        for member in anon.members() {
            match member {
                ast::Member::PropertyDecl(prop) => {
                    let mods = prop.modifiers();
                    if mods.as_ref().is_some_and(|m| {
                        m.has(Modifier::Private)
                            || m.has(Modifier::Protected)
                            || m.has(Modifier::Static)
                    }) {
                        continue;
                    }
                    let writable =
                        !mods.as_ref().is_some_and(|m| {
                            m.has(Modifier::Readonly)
                                || m.has(Modifier::PrivateSet)
                                || m.has(Modifier::ProtectedSet)
                        }) && !attr(&root, prop.syntax(), "Livewire\\Attributes\\Locked")
                            && prop.hooks().next().is_none();
                    for item in prop.items() {
                        let Some(name) = item.name() else { continue };
                        let ty = prop
                            .ty()
                            .map(|t| model::declared_type(&t, &names))
                            .or_else(|| item.default().map(|v| model::literal_type(&v)))
                            .unwrap_or(PhpType::Mixed);
                        ctx.properties.insert(
                            name.clone(),
                            LivewireSymbol {
                                name: name.clone(),
                                ty: ty.clone(),
                                location: Location {
                                    path: view.into(),
                                    range: item.variable()?.text_range(),
                                },
                                detail: format!("{name}: {ty}"),
                                documentation: String::new(),
                                callable: false,
                                writable,
                            },
                        );
                    }
                }
                ast::Member::MethodDecl(method) => {
                    let mods = method.modifiers();
                    if mods.as_ref().is_some_and(|m| {
                        m.has(Modifier::Private)
                            || m.has(Modifier::Protected)
                            || m.has(Modifier::Static)
                    }) {
                        continue;
                    }
                    let name = method.name()?.name();
                    let ty = method
                        .return_type()
                        .map(|t| model::declared_type(&t, &names))
                        .unwrap_or(PhpType::Mixed);
                    let mut s = LivewireSymbol {
                        name: name.clone(),
                        ty: ty.clone(),
                        location: Location {
                            path: view.into(),
                            range: method.name()?.syntax().text_range(),
                        },
                        detail: format!("{name}(): {ty}"),
                        documentation: String::new(),
                        callable: true,
                        writable: false,
                    };
                    if attr(&root, method.syntax(), "Livewire\\Attributes\\Computed") {
                        s.callable = false;
                        ctx.computed.insert(name, s);
                    } else if action_allowed(&name) {
                        ctx.actions.insert(name, s);
                    }
                }
                _ => {}
            }
        }
        matches.push(ctx);
    }
    (matches.len() == 1).then(|| matches.remove(0))
}
