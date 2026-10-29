//! [`ParserScanner`]: the [`DeclarationScanner`] backed by the PHP parser
//! (`rustphp_syntax::php`). It reads declarations from the CST instead of
//! raw tokens, so it is not confused by unusual layouts (attributes and
//! comments anywhere, keywords as names, nested braces in defaults), and it
//! produces the same symbols as [`super::extract::TokenScanner`] for valid
//! code (checked by the tests and `examples/php_scan_parity.rs`).

use rustphp_syntax::php::ast::{self, ClassLike, Expr, Member, PhpAstNode};
use rustphp_syntax::php::query::doc_comment;
use rustphp_syntax::php::{
    parse, PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as K,
};

use super::extract::{
    doc_tag, DeclarationScanner, PhpDocTypeRef, PhpFileSymbols, PhpSymbol, PhpSymbolKind,
};

/// Parser-based declaration scanner.
#[derive(Copy, Clone, Debug, Default)]
pub struct ParserScanner;

impl DeclarationScanner for ParserScanner {
    fn scan(&self, src: &str) -> PhpFileSymbols {
        parse_scan(src)
    }
}

#[derive(Default, Clone)]
struct Scope {
    namespace: String,
    /// `use` class imports: (alias, target).
    classes: Vec<(String, String)>,
}

impl Scope {
    fn qualify(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_owned()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }

    fn resolve_class(&self, name: &str) -> String {
        if let Some(full) = name.strip_prefix('\\') {
            return full.to_owned();
        }
        if let Some(rest) = name.strip_prefix("namespace\\") {
            return self.qualify(rest);
        }
        let (first, rest) = match name.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        if let Some((_, target)) = self
            .classes
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(first))
        {
            return match rest {
                Some(rest) => format!("{target}\\{rest}"),
                None => target.clone(),
            };
        }
        self.qualify(name)
    }
}

fn doc_type_refs(token: &PhpSyntaxToken, scope: &Scope) -> Vec<PhpDocTypeRef> {
    let doc = token.text();
    let templates: Vec<&str> = doc
        .lines()
        .filter_map(|line| {
            let line = line
                .trim_start()
                .trim_start_matches(['/', '*'])
                .trim_start();
            let (tag, rest) = line.split_once(char::is_whitespace)?;
            matches!(
                tag,
                "@template"
                    | "@template-covariant"
                    | "@template-contravariant"
                    | "@phpstan-template"
                    | "@psalm-template"
                    | "@phpstan-template-covariant"
                    | "@psalm-template-covariant"
                    | "@phpstan-template-contravariant"
                    | "@psalm-template-contravariant"
            )
            .then(|| rest.split_whitespace().next())
            .flatten()
        })
        .collect();
    let mut refs = Vec::new();
    let mut line_offset = 0;
    for line in doc.split_inclusive('\n') {
        let mut body = line.trim_start_matches([' ', '\t']);
        let mut at = line.len() - body.len();
        if let Some(rest) = body.strip_prefix("/**") {
            body = rest;
            at += 3;
        } else if let Some(rest) = body.strip_prefix('*') {
            body = rest;
            at += 1;
        } else {
            line_offset += line.len();
            continue;
        }
        let trimmed = body.trim_start_matches([' ', '\t']);
        at += body.len() - trimmed.len();
        let Some((tag, body)) = trimmed.split_once(char::is_whitespace) else {
            line_offset += line.len();
            continue;
        };
        let plain_tag = tag
            .strip_prefix("@phpstan-")
            .or_else(|| tag.strip_prefix("@psalm-"))
            .or_else(|| tag.strip_prefix('@'))
            .unwrap_or("");
        let template_bound = matches!(
            plain_tag,
            "template" | "template-covariant" | "template-contravariant"
        );
        if !template_bound
            && !matches!(
                plain_tag,
                "param"
                    | "return"
                    | "var"
                    | "throws"
                    | "mixin"
                    | "extends"
                    | "implements"
                    | "use"
                    | "property"
                    | "property-read"
                    | "property-write"
            )
        {
            line_offset += line.len();
            continue;
        }
        // `split_once` consumes the first whitespace character. Retain byte
        // offsets even for Unicode whitespace in documentation.
        at += tag.len() + trimmed[tag.len()..].chars().next().unwrap().len_utf8();
        let trimmed = body.trim_start_matches([' ', '\t']);
        at += body.len() - trimmed.len();
        let trimmed = if template_bound {
            // The template identifier is a declaration, while its optional
            // `of` / `as` bound is a real type use.
            let Some((_, rest)) = trimmed.split_once(char::is_whitespace) else {
                line_offset += line.len();
                continue;
            };
            let rest = rest.trim_start();
            let Some((keyword, bound)) = rest.split_once(char::is_whitespace) else {
                line_offset += line.len();
                continue;
            };
            if !matches!(keyword, "of" | "as") {
                line_offset += line.len();
                continue;
            }
            let bound = bound.trim_start();
            at += trimmed.len() - bound.len();
            bound
        } else {
            trimmed
        };
        let bytes = trimmed.as_bytes();
        let mut end = 0;
        let mut depth = 0usize;
        while end < bytes.len() {
            let byte = bytes[end];
            match byte {
                b'<' | b'{' | b'(' | b'[' => depth += 1,
                b'>' | b'}' | b')' | b']' => depth = depth.saturating_sub(1),
                b' ' | b'\t' | b'\r' | b'\n' if depth == 0 => {
                    let next = trimmed[end..].trim_start();
                    let previous = trimmed[..end].trim_end();
                    if !next.starts_with(['|', '&']) && !previous.ends_with(['|', '&']) {
                        break;
                    }
                }
                b'$' if depth == 0 => break,
                b'*' | b'/' if depth == 0 && trimmed[end..].starts_with("*/") => break,
                _ => {}
            }
            end += 1;
        }
        let ty = &trimmed[..end];
        let mut i = 0;
        while i < ty.len() {
            let bytes = ty.as_bytes();
            if matches!(bytes[i], b'\'' | b'"') {
                let quote = bytes[i];
                i += 1;
                while i < ty.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(ty.len());
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            if !matches!(bytes[i], b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'\\') {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < ty.len()
                && matches!(bytes[i], b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'\\' | b'-')
            {
                i += 1;
            }
            let name = &ty[start..i];
            let short = name.rsplit('\\').next().unwrap_or(name);
            if name.contains('-')
                || short.is_empty()
                || templates.contains(&name)
                || (ty.as_bytes().get(i) == Some(&b':') && ty.as_bytes().get(i + 1) != Some(&b':'))
                || matches!(
                    short.to_ascii_lowercase().as_str(),
                    "array"
                        | "list"
                        | "iterable"
                        | "callable"
                        | "closure"
                        | "class-string"
                        | "int"
                        | "integer"
                        | "float"
                        | "double"
                        | "string"
                        | "bool"
                        | "boolean"
                        | "true"
                        | "false"
                        | "null"
                        | "mixed"
                        | "void"
                        | "never"
                        | "object"
                        | "resource"
                        | "self"
                        | "static"
                        | "parent"
                        | "scalar"
                        | "numeric"
                )
            {
                continue;
            }
            let offset =
                u32::from(token.text_range().start()) + (line_offset + at + i - short.len()) as u32;
            refs.push(PhpDocTypeRef {
                fqn: scope.resolve_class(name),
                start: offset,
                end: offset + short.len() as u32,
            });
        }
        line_offset += line.len();
    }
    refs
}

struct Collector {
    line_starts: Vec<u32>,
    out: PhpFileSymbols,
}

/// [`ParserScanner`] as a function.
pub fn parse_scan(src: &str) -> PhpFileSymbols {
    let parse = parse(src);
    let root = parse.syntax_node();
    let mut c = Collector {
        line_starts: std::iter::once(0)
            .chain(src.match_indices('\n').map(|(i, _)| i as u32 + 1))
            .collect(),
        out: PhpFileSymbols::default(),
    };
    let mut scope = Scope::default();
    c.list(&root, &mut scope);
    let (mut refs, todos) = mentions(src, &root, &c.line_starts);
    refs.extend(c.out.doc_types.iter().map(|reference| {
        reference
            .fqn
            .rsplit('\\')
            .next()
            .unwrap_or(&reference.fqn)
            .to_ascii_lowercase()
    }));
    refs.sort();
    refs.dedup();
    c.out.refs = refs;
    c.out.todos = todos;
    c.out
}

/// The names a file mentions and its TODO comments (see
/// [`PhpFileSymbols::refs`]).
fn mentions(
    src: &str,
    root: &PhpSyntaxNode,
    line_starts: &[u32],
) -> (Vec<String>, Vec<(u32, String)>) {
    use rustphp_syntax::php::PhpTokenKind as T;
    let mut refs: Vec<String> = Vec::new();
    let mut todos = Vec::new();
    let mut add = |word: &str, refs: &mut Vec<String>| {
        let last = word
            .rsplit('\\')
            .next()
            .unwrap_or(word)
            .trim_start_matches('$');
        if !last.is_empty() && last.len() <= 128 {
            refs.push(last.to_ascii_lowercase());
        }
    };
    let words =
        |text: &str, refs: &mut Vec<String>, add: &mut dyn FnMut(&str, &mut Vec<String>)| {
            let mut word = String::new();
            for c in text.chars().chain(std::iter::once(' ')) {
                if c.is_ascii_alphanumeric() || c == '_' || c == '\\' || !c.is_ascii() {
                    word.push(c);
                } else {
                    if word
                        .chars()
                        .next()
                        .is_some_and(|f| f.is_ascii_uppercase() || f == '\\')
                    {
                        add(&word, refs);
                    }
                    word.clear();
                }
            }
        };
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        let Some(kind) = token.kind().token() else {
            continue;
        };
        let text = token.text();
        match kind {
            T::String
            | T::NameQualified
            | T::NameFullyQualified
            | T::NameRelative
            | T::Variable => add(text, &mut refs),
            T::ConstantEncapsedString
                if text.len() > 2 && text.contains('\\')
                    || text.len() > 2
                        && text[1..].starts_with(|c: char| c.is_ascii_uppercase()) =>
            {
                words(&text[1..text.len() - 1], &mut refs, &mut add)
            }
            _ => {}
        }
        if matches!(kind, T::Comment | T::DocComment) {
            for (i, line) in text.lines().enumerate() {
                let upper = line.to_ascii_uppercase();
                if let Some(at) = upper.find("TODO").or_else(|| upper.find("FIXME")) {
                    let offset = u32::from(token.text_range().start());
                    let first = line_starts.partition_point(|s| *s <= offset) as u32 - 1;
                    todos.push((first + i as u32, line[at..].trim().to_string()));
                }
            }
        }
    }
    let _ = src;
    refs.sort();
    refs.dedup();
    (refs, todos)
}

impl Collector {
    fn record_doc(&mut self, node: &PhpSyntaxNode, scope: &Scope) {
        if let Some(doc) = doc_comment(node) {
            self.out.doc_types.extend(doc_type_refs(&doc, scope));
        }
    }

    fn line(&self, offset: u32) -> u32 {
        self.line_starts.partition_point(|start| *start <= offset) as u32 - 1
    }

    fn push(
        &mut self,
        kind: PhpSymbolKind,
        token: &PhpSyntaxToken,
        name: String,
        fqn: String,
        decl: &PhpSyntaxNode,
    ) -> usize {
        self.push_item(kind, token, name, fqn, decl, true)
    }

    /// `first`: the first name of a declaration (`$a` of `public $a, $b;`);
    /// later names do not repeat its PHPDoc and attributes (as the token
    /// scanner, which consumes them with the first name).
    fn push_item(
        &mut self,
        kind: PhpSymbolKind,
        token: &PhpSyntaxToken,
        name: String,
        fqn: String,
        decl: &PhpSyntaxNode,
        first: bool,
    ) -> usize {
        let (from, to, attr_deprecated) = if first {
            attributes(decl)
        } else {
            (None, None, false)
        };
        let doc = if first { doc_comment(decl) } else { None };
        let doc = doc.as_ref().map(|d| d.text().to_string());
        let version = |tag: &str| {
            doc.as_deref()
                .and_then(|d| doc_tag(d, tag))
                .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
                .map(str::to_owned)
        };
        let range = token.text_range();
        self.out.symbols.push(PhpSymbol {
            kind,
            name,
            fqn,
            start: range.start().into(),
            end: range.end().into(),
            line: self.line(range.start().into()),
            extends: Vec::new(),
            implements: Vec::new(),
            uses: Vec::new(),
            body_end: body_end(kind, decl),
            available_from: from,
            available_to: to,
            since: version("@since"),
            removed: version("@removed"),
            deprecated: attr_deprecated
                || doc
                    .as_deref()
                    .is_some_and(|d| doc_tag(d, "@deprecated").is_some()),
        });
        self.out.symbols.len() - 1
    }

    /// Statements of a file, namespace body or block (and nested blocks).
    fn list(&mut self, list: &PhpSyntaxNode, scope: &mut Scope) {
        for node in list.children() {
            self.node(&node, scope);
        }
    }

    fn node(&mut self, node: &PhpSyntaxNode, scope: &mut Scope) {
        if matches!(
            node.kind().node(),
            Some(
                N::ClassDecl
                    | N::InterfaceDecl
                    | N::TraitDecl
                    | N::EnumDecl
                    | N::FunctionDecl
                    | N::ExprStmt
            )
        ) {
            self.record_doc(node, scope);
        }
        match node.kind().node() {
            Some(N::NamespaceDecl) => {
                let name = node
                    .children()
                    .find(|c| c.kind() == N::Name)
                    .and_then(|n| ast::significant_tokens(&n).next())
                    .map(|t| t.text().trim_start_matches('\\').to_owned())
                    .unwrap_or_default();
                *scope = Scope {
                    namespace: name.clone(),
                    classes: Vec::new(),
                };
                if !self.out.namespaces.contains(&name) {
                    self.out.namespaces.push(name);
                }
                if let Some(body) = node.children().find(|c| c.kind() == N::Block) {
                    self.list(&body, scope);
                    *scope = Scope::default();
                }
            }
            Some(N::UseDecl) => {
                let Some(decl) = ast::UseDecl::cast(node.clone()) else {
                    return;
                };
                if decl.kind() != ast::UseKind::Class {
                    return;
                }
                let mut add = |target: String, alias: Option<String>| {
                    let target = target.trim_start_matches('\\').to_owned();
                    let alias = alias.unwrap_or_else(|| {
                        target.rsplit('\\').next().unwrap_or(&target).to_owned()
                    });
                    scope.classes.push((alias, target));
                };
                for clause in decl.clauses() {
                    if let Some(name) = clause.name() {
                        add(name.text_name(), clause.alias().map(|a| a.name()));
                    }
                }
                for group in decl.groups() {
                    let Some(prefix) = group.prefix() else {
                        continue;
                    };
                    for clause in group.clauses() {
                        if clause.own_kind().is_some_and(|k| k != ast::UseKind::Class) {
                            continue;
                        }
                        if let Some(name) = clause.name() {
                            add(
                                format!(
                                    "{}\\{}",
                                    prefix.text_name().trim_start_matches('\\'),
                                    name.text_name()
                                ),
                                clause.alias().map(|a| a.name()),
                            );
                        }
                    }
                }
            }
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => {
                self.class(node, scope)
            }
            Some(N::FunctionDecl) => {
                if let Some(ident) = node.children().find(|c| c.kind() == N::Identifier) {
                    if let Some(token) = ast::significant_tokens(&ident).next() {
                        let name = token.text().to_owned();
                        let fqn = scope.qualify(&name);
                        self.push(PhpSymbolKind::Function, &token, name, fqn, node);
                    }
                }
                // Functions declared inside functions are global too.
                self.descend(node, scope);
            }
            Some(N::ConstDecl) => {
                for (i, item) in node
                    .children()
                    .filter(|c| c.kind() == N::ConstItem)
                    .enumerate()
                {
                    if let Some(token) = item
                        .children()
                        .find(|c| c.kind() == N::Identifier)
                        .and_then(|i| ast::significant_tokens(&i).next())
                    {
                        let name = token.text().to_owned();
                        let fqn = scope.qualify(&name);
                        self.push_item(PhpSymbolKind::Constant, &token, name, fqn, node, i == 0);
                    }
                }
            }
            Some(N::AnonymousClass | N::ClassConstFetch) => {}
            Some(N::FuncCall) => {
                self.define(node);
                self.descend(node, scope);
            }
            Some(_) => self.descend(node, scope),
            None => {}
        }
    }

    /// Visits the children of a node that may contain declarations.
    fn descend(&mut self, node: &PhpSyntaxNode, scope: &mut Scope) {
        for child in node.children() {
            self.node(&child, scope);
        }
    }

    /// `define('NAME', value)` / `\define(…)`.
    fn define(&mut self, call: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(call.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        if !name
            .text_name()
            .trim_start_matches('\\')
            .eq_ignore_ascii_case("define")
        {
            return;
        }
        let Some(first) = call.args().and_then(|a| a.args().next()) else {
            return;
        };
        let Some(Expr::Literal(lit)) = first.value() else {
            return;
        };
        let Some(token) = lit.token() else { return };
        if token.kind() != K::ConstantEncapsedString {
            return;
        }
        let text = token.text();
        let fqn = text[1..text.len().saturating_sub(1)].replace("\\\\", "\\");
        let fqn = fqn.trim_start_matches('\\').to_owned();
        if fqn.is_empty() || fqn.contains('$') {
            return;
        }
        let short = fqn.rsplit('\\').next().unwrap_or(&fqn).to_owned();
        self.push(PhpSymbolKind::Constant, &token, short, fqn, call.syntax());
    }

    fn class(&mut self, node: &PhpSyntaxNode, scope: &mut Scope) {
        let Some(class) = ClassLike::cast(node.clone()) else {
            return;
        };
        let Some(ident) = class.name() else { return };
        let Some(token) = ident.token() else { return };
        let kind = match class {
            ClassLike::ClassDecl(_) => PhpSymbolKind::Class,
            ClassLike::InterfaceDecl(_) => PhpSymbolKind::Interface,
            ClassLike::TraitDecl(_) => PhpSymbolKind::Trait,
            ClassLike::EnumDecl(_) => PhpSymbolKind::Enum,
        };
        let name = token.text().to_owned();
        let fqn = scope.qualify(&name);
        let index = self.push(kind, &token, name, fqn.clone(), node);
        let resolve = |names: Vec<_>| -> Vec<String> {
            names
                .iter()
                .map(|n: &rustphp_syntax::php::ast::Name| scope.resolve_class(&n.text_name()))
                .collect()
        };
        self.out.symbols[index].extends = resolve(class.extends());
        self.out.symbols[index].implements = resolve(class.implements());
        for member in class.members() {
            match member {
                Member::MethodDecl(m) => {
                    self.record_doc(m.syntax(), scope);
                    for token in m
                        .syntax()
                        .descendants_with_tokens()
                        .filter_map(|element| element.into_token())
                        .filter(|token| token.kind() == K::DocComment)
                    {
                        self.out.doc_types.extend(doc_type_refs(&token, scope));
                    }
                    if let Some(t) = m.name().and_then(|i| i.token()) {
                        let name = t.text().to_owned();
                        self.push(
                            PhpSymbolKind::Method,
                            &t,
                            name.clone(),
                            format!("{fqn}::{name}"),
                            m.syntax(),
                        );
                    }
                }
                Member::PropertyDecl(p) => {
                    self.record_doc(p.syntax(), scope);
                    for (i, item) in p.items().enumerate() {
                        if let Some(t) = item.variable() {
                            let name = t.text().to_owned();
                            self.push_item(
                                PhpSymbolKind::Property,
                                &t,
                                name.clone(),
                                format!("{fqn}::{name}"),
                                p.syntax(),
                                i == 0,
                            );
                        }
                    }
                }
                Member::ClassConstDecl(c) => {
                    for (i, item) in c.items().enumerate() {
                        if let Some(t) = item.name().and_then(|i| i.token()) {
                            let name = t.text().to_owned();
                            self.push_item(
                                PhpSymbolKind::ClassConstant,
                                &t,
                                name.clone(),
                                format!("{fqn}::{name}"),
                                c.syntax(),
                                i == 0,
                            );
                        }
                    }
                }
                Member::EnumCase(c) => {
                    if let Some(t) = c.name().and_then(|i| i.token()) {
                        let name = t.text().to_owned();
                        self.push(
                            PhpSymbolKind::EnumCase,
                            &t,
                            name.clone(),
                            format!("{fqn}::{name}"),
                            c.syntax(),
                        );
                    }
                }
                Member::TraitUse(t) => {
                    let traits: Vec<String> = t
                        .traits()
                        .iter()
                        .map(|n| scope.resolve_class(&n.text_name()))
                        .collect();
                    self.out.symbols[index].uses.extend(traits);
                }
            }
        }
    }
}

/// `#[rustphpStubsElementAvailable(from: '…', to: '…')]` and
/// `#[Deprecated]` on a declaration.
fn attributes(decl: &PhpSyntaxNode) -> (Option<String>, Option<String>, bool) {
    let (mut from, mut to, mut deprecated) = (None, None, false);
    for group in decl.children().filter(|c| c.kind() == N::AttributeGroup) {
        for attr in group.children().filter(|c| c.kind() == N::Attribute) {
            let Some(attr) = ast::Attribute::cast(attr) else {
                continue;
            };
            let Some(name) = attr.name() else { continue };
            let short = name.text_name();
            let short = short.rsplit('\\').next().unwrap_or("");
            if short == "Deprecated" {
                deprecated = true;
            }
            if short != "rustphpStubsElementAvailable" {
                continue;
            }
            let Some(args) = attr.args() else { continue };
            for (i, arg) in args.args().enumerate() {
                let value = match arg.value() {
                    Some(Expr::Literal(l)) => l.token().map(|t| {
                        let t = t.text();
                        t[1..t.len().saturating_sub(1)].to_owned()
                    }),
                    _ => None,
                };
                let Some(value) = value else { continue };
                match (arg.name().map(|n| n.name()).as_deref(), i) {
                    (Some("from"), _) | (None, 0) => from = Some(value),
                    (Some("to"), _) | (None, 1) => to = Some(value),
                    _ => {}
                }
            }
        }
    }
    (from, to, deprecated)
}

/// Where the body of a class-like or function-like declaration ends (its
/// closing `}`), as the token scanner records it; 0 without a body.
fn body_end(kind: PhpSymbolKind, decl: &PhpSyntaxNode) -> u32 {
    let has_body = matches!(
        kind,
        PhpSymbolKind::Class
            | PhpSymbolKind::Interface
            | PhpSymbolKind::Trait
            | PhpSymbolKind::Enum
            | PhpSymbolKind::Function
            | PhpSymbolKind::Method
    );
    match decl.last_token() {
        Some(t) if has_body && t.text() == "}" => t.text_range().end().into(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::extract::scan;
    use super::*;

    const SRC: &str = r#"<?php
namespace App\Http;

use Illuminate\Foundation\Http\FormRequest as Base;
use Psr\{Log\LoggerInterface, Container\ContainerInterface as Container};

const VERSION = '1.0', NAME = "app";
define('APP_ROOT', __DIR__);
\define('App\\Http\\DEBUG', true);

#[Attribute]
final class Request extends Base implements LoggerInterface, \Countable, Container
{
    use HasThings;
    public const string KIND = 'request';
    private static ?array $cache = [1, 2], $other;
    public function __construct(private int $promoted = 0) {}
    public function &handle(array $input = []): static { $f = function () {}; return $this; }
    public function class(): string { return self::class; }
}

interface Contract { public function run(); }
trait HasThings { protected $things; }
enum Suit: string implements Contract {
    case Hearts = 'H';
    case Spades = 'S';
    const Wild = self::Spades;
    public function run() { return match($this) { Suit::Hearts => 1, default => 2 }; }
}

/**
 * @since 8.0
 * @deprecated
 */
#[rustphpStubsElementAvailable(from: '8.0', to: '8.3')]
function helper(): void {}
if (!function_exists('polyfill')) { function polyfill() {} }
$anonymous = new class extends Base { public function inner() {} };
echo Request::class;
namespace Other { class X {} }
"#;

    #[test]
    fn mentions_and_todos() {
        let out = super::parse_scan(
            "<?php\nnamespace App;\n\nuse Foo\\Bar;\n\n/** @param Baz $b */\nfunction f($b) {\n    // TODO: tidy up\n    return $b->run(Bar::make(), 'App\\\\Models\\\\User');\n}\n",
        );
        for name in ["bar", "baz", "run", "make", "user", "f"] {
            assert!(
                out.refs.binary_search(&name.to_string()).is_ok(),
                "{name}: {:?}",
                out.refs
            );
        }
        assert_eq!(out.todos, vec![(7, "TODO: tidy up".to_string())]);
    }

    #[test]
    fn phpdoc_type_slots_resolve_imports_without_indexing_prose() {
        let src = "<?php\nnamespace App;\nuse Vendor\\Model as Alias;\n/**\n * Prose about Alias and Imaginary.\n * @template T\n * @param array<int, Alias|\\Other\\Foo> $items extra Alias\n * @return Alias The Alias is returned\n */\nfunction build($items) {}\nclass Holder {\n    /** @var Alias An Alias description */\n    public $value;\n    function run() { /** @var Alias $local */ $local = null; }\n}\n";
        let out = parse_scan(src);
        let rendered: Vec<_> = out
            .doc_types
            .iter()
            .map(|reference| {
                (
                    reference.fqn.as_str(),
                    &src[reference.start as usize..reference.end as usize],
                )
            })
            .collect();
        assert_eq!(
            rendered,
            [
                ("Vendor\\Model", "Alias"),
                ("Other\\Foo", "Foo"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
            ]
        );
        assert!(!out.refs.iter().any(|name| name == "imaginary"));
        assert!(out.refs.iter().any(|name| name == "model"));
    }

    #[test]
    fn phpdoc_inheritance_magic_properties_and_exception_types_resolve_imports() {
        let src = r#"<?php
namespace App;
use Vendor\Model as Alias;
/**
 * @template-covariant T of Alias
 * @psalm-template U as \Other\Base
 * @extends Collection<T>
 * @phpstan-implements Contract<Alias>
 * @use Helper<Alias>
 * @mixin Alias prose Imaginary
 * @property-read Alias $read description Imaginary
 * @psalm-property-write Alias $write
 * @phpstan-return Alias
 * @throws \Other\Failure explanation Imaginary
 * @param T $value
 * @return U
 * @see Imaginary
 */
class Holder {}
"#;
        let out = parse_scan(src);
        let rendered: Vec<_> = out
            .doc_types
            .iter()
            .map(|reference| {
                (
                    reference.fqn.as_str(),
                    &src[reference.start as usize..reference.end as usize],
                )
            })
            .collect();
        assert_eq!(
            rendered,
            [
                ("Vendor\\Model", "Alias"),
                ("Other\\Base", "Base"),
                ("App\\Collection", "Collection"),
                ("App\\Contract", "Contract"),
                ("Vendor\\Model", "Alias"),
                ("App\\Helper", "Helper"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Other\\Failure", "Failure"),
            ]
        );
        assert!(!out
            .doc_types
            .iter()
            .any(|reference| reference.fqn.ends_with("Imaginary")));
    }

    #[test]
    fn phpdoc_shape_string_keys_are_not_class_references() {
        let src =
            "<?php namespace App; /** @param array{'Model': Model} $shape */ function f($shape) {}";
        let refs = parse_scan(src).doc_types;
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].fqn, "App\\Model");
        assert_eq!(&src[refs[0].start as usize..refs[0].end as usize], "Model");
    }

    #[test]
    fn same_symbols_as_the_token_scanner() {
        let ours = parse_scan(SRC);
        let theirs = scan(SRC);
        // The token scanner collects declarations only (no mentions/TODOs).
        assert_eq!(ours.symbols, theirs.symbols);
        assert_eq!(ours.namespaces, theirs.namespaces);
        let helper = ours.symbols.iter().find(|s| s.name == "helper").unwrap();
        assert_eq!(helper.available_from.as_deref(), Some("8.0"));
        assert_eq!(helper.available_to.as_deref(), Some("8.3"));
        assert_eq!(helper.since.as_deref(), Some("8.0"));
        assert!(helper.deprecated);
        assert_eq!(ours.namespaces, ["App\\Http", "Other"]);
    }
}
