//! Name resolution (roadmap "Symbol table & scopes"): the namespace and
//! `use` imports in effect at a position, and PHP's rules for turning a
//! written name into a fully qualified one.
//!
//! * fully qualified `\A\B` is taken as is;
//! * `namespace\A` is relative to the current namespace;
//! * qualified `A\B` expands an imported first segment (`use X\A;` makes it
//!   `X\A\B`), else is prefixed with the current namespace;
//! * unqualified class names use the class imports, else the current
//!   namespace; unqualified function and constant names use their own
//!   imports, else the current namespace **with a fallback to the global
//!   one** (resolved by the caller, which knows what exists).

use rustc_hash::FxHashMap;
use rustphp_core::TextSize;
use rustphp_syntax::php::ast::{PhpAstNode, UseDecl, UseKind};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};
use rustphp_syntax::rowan::NodeOrToken;

use super::types::TypeNames;

/// The namespace and imports in effect at a position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameContext {
    /// The current namespace (`` for the global one), without `\`.
    pub namespace: String,
    /// `use` imports: lower-case alias → fully qualified name.
    pub classes: FxHashMap<String, String>,
    pub functions: FxHashMap<String, String>,
    /// Constant aliases are case-sensitive.
    pub constants: FxHashMap<String, String>,
    /// Template parameters in scope (`@template T` of the class and method).
    pub templates: Vec<String>,
}

/// What a name refers to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NameRole {
    Class,
    Function,
    Constant,
}

impl NameContext {
    /// The context at `offset` of a file: walks the top-level statements
    /// (and braced namespaces) before it.
    pub fn at(root: &PhpSyntaxNode, offset: TextSize) -> NameContext {
        let mut ctx = NameContext::default();
        ctx.walk(root, offset);
        ctx
    }

    fn walk(&mut self, list: &PhpSyntaxNode, offset: TextSize) {
        for node in list.children() {
            if node.text_range().start() > offset {
                break;
            }
            match node.kind().node() {
                Some(N::NamespaceDecl) => {
                    let name = node
                        .children()
                        .find(|c| c.kind() == N::Name)
                        .map(|n| {
                            n.text()
                                .to_string()
                                .trim()
                                .trim_start_matches('\\')
                                .to_string()
                        })
                        .unwrap_or_default();
                    let body = node.children().find(|c| c.kind() == N::Block);
                    match body {
                        Some(body) => {
                            if body.text_range().contains_inclusive(offset) {
                                *self = NameContext {
                                    namespace: name,
                                    ..NameContext::default()
                                };
                                self.walk(&body, offset);
                                return;
                            }
                        }
                        None => {
                            // `namespace A;`: a new namespace with fresh imports.
                            *self = NameContext {
                                namespace: name,
                                ..NameContext::default()
                            };
                        }
                    }
                }
                Some(N::UseDecl) => {
                    if let Some(decl) = UseDecl::cast(node.clone()) {
                        self.add_use(&decl);
                    }
                }
                _ => {}
            }
        }
    }

    fn add_use(&mut self, decl: &UseDecl) {
        let kind = decl.kind();
        let mut add = |kind: UseKind, fqn: String, alias: Option<String>| {
            let fqn = fqn.trim_start_matches('\\').to_string();
            let alias =
                alias.unwrap_or_else(|| fqn.rsplit('\\').next().unwrap_or(&fqn).to_string());
            match kind {
                UseKind::Class => {
                    self.classes.insert(alias.to_ascii_lowercase(), fqn);
                }
                UseKind::Function => {
                    self.functions.insert(alias.to_ascii_lowercase(), fqn);
                }
                UseKind::Const => {
                    self.constants.insert(alias, fqn);
                }
            }
        };
        for clause in decl.clauses() {
            let Some(name) = clause.name() else { continue };
            add(
                clause.own_kind().unwrap_or(kind),
                name.text_name(),
                clause.alias().map(|a| a.name()),
            );
        }
        for group in decl.groups() {
            let Some(prefix) = group.prefix() else {
                continue;
            };
            let prefix = prefix.text_name();
            for clause in group.clauses() {
                let Some(name) = clause.name() else { continue };
                add(
                    clause.own_kind().unwrap_or(kind),
                    format!("{}\\{}", prefix.trim_end_matches('\\'), name.text_name()),
                    clause.alias().map(|a| a.name()),
                );
            }
        }
    }

    fn qualify(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_string()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }

    /// The fully qualified class name for `name` as written (`self`,
    /// `static` and `parent` are the caller's business).
    pub fn resolve_class_name(&self, name: &str) -> String {
        if let Some(fq) = name.strip_prefix('\\') {
            return fq.to_string();
        }
        if let Some(rest) = strip_namespace_prefix(name) {
            return self.qualify(rest);
        }
        match name.split_once('\\') {
            Some((first, rest)) => match self.classes.get(&first.to_ascii_lowercase()) {
                Some(fqn) => format!("{fqn}\\{rest}"),
                None => self.qualify(name),
            },
            None => self
                .classes
                .get(&name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| self.qualify(name)),
        }
    }

    /// Candidates for a function or constant name, in lookup order: the
    /// namespaced name, then (for unqualified names) the global one.
    pub fn resolve_function_or_constant(&self, name: &str, role: NameRole) -> Vec<String> {
        if let Some(fq) = name.strip_prefix('\\') {
            return vec![fq.to_string()];
        }
        if let Some(rest) = strip_namespace_prefix(name) {
            return vec![self.qualify(rest)];
        }
        if name.contains('\\') {
            return vec![self.resolve_class_name(name)];
        }
        let imported = match role {
            NameRole::Function => self.functions.get(&name.to_ascii_lowercase()),
            NameRole::Constant => self.constants.get(name),
            NameRole::Class => self.classes.get(&name.to_ascii_lowercase()),
        };
        if let Some(fqn) = imported {
            return vec![fqn.clone()];
        }
        let mut out = vec![self.qualify(name)];
        if !self.namespace.is_empty() {
            out.push(name.to_string());
        }
        out
    }
}

fn strip_namespace_prefix(name: &str) -> Option<&str> {
    let prefix = "namespace\\";
    (name.len() > prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &name[prefix.len()..])
}

impl TypeNames for NameContext {
    fn resolve_class(&self, name: &str) -> String {
        self.resolve_class_name(name)
    }
    fn is_template(&self, name: &str) -> bool {
        self.templates.iter().any(|t| t == name)
    }
}

/// The trivia-free text of a node (names have no inner trivia, but `use`
/// prefixes may).
pub fn compact_text(node: &PhpSyntaxNode) -> String {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
        .map(|t| t.text().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_syntax::php::parse;

    #[test]
    fn imports_and_namespaces() {
        let src = "<?php\nnamespace App\\Http;\nuse Illuminate\\Support\\{Arr, Str as S};\nuse function Foo\\bar;\nuse const Foo\\BAZ;\nuse Vendor\\Pkg;\n// here\nnamespace Other;\n// there\n";
        let root = parse(src).syntax_node();
        let here = NameContext::at(&root, TextSize::new(src.find("// here").unwrap() as u32));
        assert_eq!(here.namespace, "App\\Http");
        assert_eq!(here.resolve_class_name("Arr"), "Illuminate\\Support\\Arr");
        assert_eq!(here.resolve_class_name("s"), "Illuminate\\Support\\Str");
        assert_eq!(here.resolve_class_name("Pkg\\Thing"), "Vendor\\Pkg\\Thing");
        assert_eq!(here.resolve_class_name("Request"), "App\\Http\\Request");
        assert_eq!(here.resolve_class_name("\\DateTime"), "DateTime");
        assert_eq!(
            here.resolve_class_name("namespace\\Sub\\X"),
            "App\\Http\\Sub\\X"
        );
        assert_eq!(
            here.resolve_function_or_constant("bar", NameRole::Function),
            ["Foo\\bar"]
        );
        assert_eq!(
            here.resolve_function_or_constant("BAZ", NameRole::Constant),
            ["Foo\\BAZ"]
        );
        assert_eq!(
            here.resolve_function_or_constant("strlen", NameRole::Function),
            ["App\\Http\\strlen", "strlen"]
        );
        let there = NameContext::at(&root, TextSize::new(src.find("// there").unwrap() as u32));
        assert_eq!(there.namespace, "Other");
        assert!(there.classes.is_empty());
        let braced = "<?php namespace A { use B\\C; /*1*/ } namespace { /*2*/ }";
        let root = parse(braced).syntax_node();
        let one = NameContext::at(&root, TextSize::new(braced.find("/*1*/").unwrap() as u32));
        assert_eq!(one.resolve_class_name("C"), "B\\C");
        let two = NameContext::at(&root, TextSize::new(braced.find("/*2*/").unwrap() as u32));
        assert_eq!(two.namespace, "");
        assert_eq!(two.resolve_class_name("C"), "C");
    }
}
