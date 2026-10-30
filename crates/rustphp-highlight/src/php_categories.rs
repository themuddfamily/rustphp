//! Local syntax proofs for declaration-only aliases, labels and member visibility.
//! No cross-file/runtime receiver or magic-dispatch guesses enter lexical coloring.
use crate::{HighlightTag as T, Span};
use rustphp_core::TextRange;
use rustphp_syntax::php::{
    self,
    ast::{self, FunctionLike, Modifier, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
use std::collections::HashMap;
fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}
fn physical_class(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.ancestors().find(|owner| {
        matches!(
            kind(owner),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass)
        ) && owner
            .children()
            .find(|child| kind(child) == Some(N::MemberList))
            .is_some_and(|body| body.text_range().contains_range(node.text_range()))
    })
}
fn this_available(node: &PhpSyntaxNode, class: &PhpSyntaxNode) -> bool {
    for owner in node.ancestors().take_while(|owner| owner != class) {
        match FunctionLike::cast(owner) {
            Some(FunctionLike::FunctionDecl(_)) => return false,
            Some(FunctionLike::MethodDecl(method))
                if method.modifiers().is_some_and(|m| m.has(Modifier::Static)) =>
            {
                return false
            }
            Some(FunctionLike::Closure(closure)) if closure.is_static() => return false,
            Some(FunctionLike::ArrowFunction(arrow)) if arrow.is_static() => return false,
            _ => {}
        }
    }
    true
}
pub(crate) fn refine(source: &str, spans: &mut [Span]) {
    if source.len() > 2 * 1024 * 1024 {
        return;
    }
    let root = php::parse(source).syntax_node();
    let mut proven = HashMap::<TextRange, T>::new();
    let mut classes = HashMap::<TextRange, (HashMap<String, T>, HashMap<String, T>)>::new();
    for node in root.descendants().take(100_000) {
        if matches!(kind(&node), Some(N::UseAlias | N::LabelStmt)) {
            if let Some(name) = node.children().find_map(ast::Identifier::cast) {
                proven.insert(
                    name.syntax().text_range(),
                    if kind(&node) == Some(N::UseAlias) {
                        T::PhpAliasReference
                    } else {
                        T::PhpGotoLabel
                    },
                );
            }
        }
        if !matches!(
            kind(&node),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass)
        ) {
            continue;
        }
        let Some(body) = node
            .children()
            .find(|child| kind(child) == Some(N::MemberList))
        else {
            continue;
        };
        let (mut methods, mut properties) = (HashMap::new(), HashMap::new());
        for member in body.children() {
            if let Some(method) = ast::MethodDecl::cast(member.clone()) {
                let modifiers = method.modifiers();
                if modifiers.as_ref().is_some_and(|m| m.has(Modifier::Static)) {
                    continue;
                }
                let tag = if modifiers.as_ref().is_some_and(|m| m.has(Modifier::Private)) {
                    T::PhpPrivateMethodCall
                } else if modifiers
                    .as_ref()
                    .is_some_and(|m| m.has(Modifier::Protected))
                {
                    T::PhpProtectedMethodCall
                } else {
                    T::PhpMethodCall
                };
                if let Some(name) = method.name() {
                    methods.insert(name.name().to_ascii_lowercase(), tag);
                }
            }
            if let Some(property) = ast::PropertyDecl::cast(member) {
                let modifiers = property.modifiers();
                let tag = if modifiers.as_ref().is_some_and(|m| m.has(Modifier::Static)) {
                    T::PhpStaticField
                } else if modifiers.as_ref().is_some_and(|m| m.has(Modifier::Private)) {
                    T::PhpPrivateField
                } else if modifiers
                    .as_ref()
                    .is_some_and(|m| m.has(Modifier::Protected))
                {
                    T::PhpProtectedField
                } else {
                    T::PhpField
                };
                for item in property.items() {
                    if let (Some(name), Some(variable)) = (item.name(), item.variable()) {
                        properties.insert(name, tag);
                        proven.insert(variable.text_range(), tag);
                    }
                }
            }
        }
        classes.insert(node.text_range(), (methods, properties));
    }
    for node in root.descendants().take(100_000) {
        if !matches!(
            kind(&node),
            Some(
                N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch
            )
        ) {
            continue;
        }
        let Some(receiver) = node.first_child().and_then(ast::Variable::cast) else {
            continue;
        };
        if receiver.name() != "this" {
            continue;
        }
        let Some(owner) = physical_class(&node) else {
            continue;
        };
        if !this_available(&node, &owner) {
            continue;
        }
        let Some((methods, properties)) = classes.get(&owner.text_range()) else {
            continue;
        };
        let Some(name) = node.children().find_map(ast::Identifier::cast) else {
            continue;
        };
        let method = matches!(kind(&node), Some(N::MethodCall | N::NullsafeMethodCall));
        let map = if method { methods } else { properties };
        let text = name.name();
        let lookup = if method {
            text.to_ascii_lowercase()
        } else {
            text
        };
        if let Some(tag) = map.get(&lookup) {
            proven.insert(name.syntax().text_range(), *tag);
        }
    }
    for span in spans {
        if let Some(tag) = proven.get(&span.range) {
            span.tag = *tag;
        }
    }
}
