//! Static Blade layout slots and output stacks, with captured host ranges.
//! Dynamic expressions and unrelated views never create guessed symbols.
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::{
    blade::{self, BladeKind},
    php::PhpTokenKind as K,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Section,
    Stack,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Definition,
    Reference,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub path: PathBuf,
    pub range: TextRange,
    pub name: String,
    pub kind: Kind,
    pub role: Role,
}
#[derive(Clone, Debug)]
pub struct Context {
    pub range: TextRange,
    pub quote: char,
    pub kind: Kind,
    pub role: Role,
    pub prefix: String,
}
#[derive(Clone, Debug)]
struct Literal {
    value: String,
    range: TextRange,
    quote: char,
    closed: bool,
}
fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}
fn decode(inner: &str, quote: char) -> Option<String> {
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            if quote == '"' && c == '$' {
                return None;
            }
            out.push(c);
            continue;
        }
        let next = chars.next()?;
        match next {
            '\\' => out.push('\\'),
            '\'' if quote == '\'' => out.push('\''),
            '"' | '$' if quote == '"' => out.push(next),
            'n' if quote == '"' => out.push('\n'),
            'r' if quote == '"' => out.push('\r'),
            't' if quote == '"' => out.push('\t'),
            _ => {
                out.push('\\');
                out.push(next);
            }
        }
    }
    Some(out)
}
pub fn encode(name: &str, quote: char) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' if quote == '\'' => out.push_str("\\'"),
            '"' if quote == '"' => out.push_str("\\\""),
            '$' if quote == '"' => out.push_str("\\$"),
            _ => out.push(c),
        }
    }
    out
}
fn literals(
    source: &str,
    args: std::ops::Range<usize>,
) -> (Vec<Option<Literal>>, Option<Vec<String>>) {
    let start = args.start + 1;
    let end = if source.as_bytes().get(args.end.saturating_sub(1)) == Some(&b')') {
        args.end - 1
    } else {
        args.end
    };
    if start > end {
        return (Vec::new(), None);
    }
    let code = format!("<?php {}", &source[start..end]);
    let (tokens, _) = rustphp_syntax::php::tokenize(&code);
    let mut groups = vec![Vec::new()];
    let mut depth = 0usize;
    for token in tokens.into_iter().filter(|token| {
        !token.kind.is_trivia() && !matches!(token.kind, K::OpenTag | K::OpenTagWithEcho)
    }) {
        match token.kind {
            K::LParen | K::LBracket | K::LBrace => depth += 1,
            K::RParen | K::RBracket | K::RBrace => depth = depth.saturating_sub(1),
            K::Comma if depth == 0 => {
                groups.push(Vec::new());
                continue;
            }
            _ => {}
        }
        groups.last_mut().unwrap().push(token);
    }
    let choices = groups.first().and_then(|tokens| {
        if tokens.first()?.kind != K::LBracket || tokens.last()?.kind != K::RBracket {
            return None;
        }
        let mut names = Vec::new();
        let mut value = true;
        for token in &tokens[1..tokens.len() - 1] {
            if value {
                if token.kind != K::ConstantEncapsedString {
                    return None;
                }
                let raw = token.text(&code);
                let quote = raw.chars().next()?;
                if raw.len() < 2 || !raw.ends_with(quote) {
                    return None;
                }
                names.push(decode(&raw[1..raw.len() - 1], quote)?);
            } else if token.kind != K::Comma {
                return None;
            }
            value = !value;
        }
        Some(names)
    });
    let values = groups
        .into_iter()
        .map(|group| {
            let token = *group.first()?;
            let complete = group.len() == 1 && token.kind == K::ConstantEncapsedString;
            let partial_single = group.len() == 1
                && token.kind == K::EncapsedAndWhitespace
                && token.text(&code).starts_with('\'');
            let partial_double = token.kind == K::DoubleQuote
                && group[1..]
                    .iter()
                    .all(|token| token.kind == K::EncapsedAndWhitespace);
            if !complete && !partial_single && !partial_double {
                return None;
            }
            let raw = &code[TextRange::new(token.range.start(), group.last()?.range.end())];
            let quote = raw.chars().next()?;
            if !matches!(quote, '\'' | '"') {
                return None;
            }
            let closed = complete && raw.len() >= 2 && raw.ends_with(quote);
            let length = raw.len() - usize::from(closed);
            let value = decode(&raw[1..length], quote)?;
            if value.len() > 256 || value.contains(['\r', '\n', '\0']) {
                return None;
            }
            let at = start + usize::from(token.range.start()).saturating_sub(6) + 1;
            Some(Literal {
                value,
                range: TextRange::new(ts(at), ts(at + length - 1)),
                quote,
                closed,
            })
        })
        .collect();
    (values, choices)
}
fn slot(directive: &str) -> Option<(Kind, Role, usize)> {
    Some(match directive {
        "section" => (Kind::Section, Role::Definition, 0),
        "yield" | "hasSection" | "sectionMissing" => (Kind::Section, Role::Reference, 0),
        "stack" | "hasstack" => (Kind::Stack, Role::Reference, 0),
        "push" | "prepend" | "pushOnce" | "prependOnce" => (Kind::Stack, Role::Definition, 0),
        "pushIf" => (Kind::Stack, Role::Definition, 1),
        _ => return None,
    })
}
type Directive = (String, Vec<Option<Literal>>, Option<Vec<String>>);

fn directives(source: &str) -> Vec<Directive> {
    let tokens = blade::tokenize(source);
    let mut out = Vec::new();
    for (index, token) in tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.kind == BladeKind::Directive)
    {
        let mut next = index + 1;
        if tokens.get(next).is_some_and(|token| {
            token.kind == BladeKind::Text && source[token.range.clone()].trim().is_empty()
        }) {
            next += 1;
        }
        if let Some(args) = tokens
            .get(next)
            .filter(|token| token.kind == BladeKind::DirectiveArgs)
        {
            let (values, choices) = literals(source, args.range.clone());
            out.push((
                source[token.range.start + 1..token.range.end].to_string(),
                values,
                choices,
            ));
        }
    }
    out
}
pub fn context(source: &str, offset: TextSize) -> Option<Context> {
    for (name, args, _) in directives(source) {
        let Some((kind, role, index)) = slot(&name) else {
            continue;
        };
        let Some(Some(literal)) = args.get(index) else {
            continue;
        };
        if literal.range.contains_inclusive(offset) {
            let prefix = decode(
                &source[TextRange::new(literal.range.start(), offset)],
                literal.quote,
            )?;
            return Some(Context {
                range: literal.range,
                quote: literal.quote,
                kind,
                role,
                prefix,
            });
        }
    }
    None
}
#[derive(Clone, Debug, Default)]
pub struct Workspace {
    pub symbols: Vec<Symbol>,
    extends: Vec<(PathBuf, PathBuf)>,
    includes: Vec<(PathBuf, PathBuf)>,
}
impl Workspace {
    pub fn capture(views: &Path, files: &BTreeMap<PathBuf, String>) -> Self {
        let resolve = |name: &str| -> Option<PathBuf> {
            let rel = if let Some((package, view)) = name.split_once("::") {
                format!("vendor/{package}/{}", view.replace('.', "/"))
            } else {
                name.replace('.', "/")
            };
            if rel.is_empty()
                || rel.starts_with('/')
                || rel.contains('\\')
                || rel
                    .split('/')
                    .any(|part| part.is_empty() || part == ".." || part == ".")
            {
                return None;
            }
            let path = views.join(format!("{rel}.blade.php"));
            if files.contains_key(&path) {
                return Some(path);
            }
            let path = views.join(rel).join("index.blade.php");
            files.contains_key(&path).then_some(path)
        };
        let mut graph = Self::default();
        for (path, source) in files.iter().take(5000) {
            if source.len() > 2 * 1024 * 1024 {
                continue;
            }
            for (name, args, choices) in directives(source) {
                if let Some((kind, role, index)) = slot(&name) {
                    if let Some(Some(literal)) = args.get(index) {
                        if literal.closed && !literal.value.is_empty() {
                            graph.symbols.push(Symbol {
                                path: path.clone(),
                                range: literal.range,
                                name: literal.value.clone(),
                                kind,
                                role,
                            });
                        }
                    }
                }
                if matches!(name.as_str(), "includeFirst" | "componentFirst") {
                    if let Some(target) = choices
                        .and_then(|choices| choices.into_iter().find_map(|name| resolve(&name)))
                    {
                        graph.includes.push((path.clone(), target));
                    }
                }
                let link = match name.as_str() {
                    "extends" => Some((true, 0)),
                    "include" | "includeIf" | "each" | "component" => Some((false, 0)),
                    "includeWhen" | "includeUnless" => Some((false, 1)),
                    _ => None,
                };
                if let Some((inherit, index)) = link {
                    if let Some(target) = args
                        .get(index)
                        .and_then(Option::as_ref)
                        .filter(|literal| literal.closed)
                        .and_then(|literal| resolve(&literal.value))
                    {
                        if inherit {
                            graph.extends.push((path.clone(), target));
                        } else {
                            graph.includes.push((path.clone(), target));
                        }
                    }
                }
            }
        }
        graph
    }
    fn related(&self, path: &Path, read: bool) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        let mut seeds = VecDeque::from([path.to_path_buf()]);
        if read {
            while let Some(parent) = seeds.pop_front() {
                if !found.insert(parent.clone()) {
                    continue;
                }
                for (child, base) in &self.extends {
                    if *base == parent {
                        seeds.push_back(child.clone());
                    }
                }
            }
        }
        found.insert(path.to_path_buf());
        let mut queue: VecDeque<_> = found.iter().cloned().collect();
        while let Some(file) = queue.pop_front() {
            for (child, parent) in &self.extends {
                if *child == file && found.insert(parent.clone()) {
                    queue.push_back(parent.clone());
                }
            }
            for (caller, callee) in &self.includes {
                let target = if *caller == file {
                    Some(callee)
                } else if *callee == file {
                    Some(caller)
                } else {
                    None
                };
                if let Some(target) = target {
                    if found.insert(target.clone()) {
                        queue.push_back(target.clone());
                    }
                }
            }
        }
        found
    }
    pub fn names(&self, path: &Path, context: &Context) -> Vec<String> {
        let related = self.related(path, context.role == Role::Reference);
        let mut names: BTreeSet<_> = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == context.kind
                    && related.contains(&symbol.path)
                    && symbol.name.starts_with(&context.prefix)
            })
            .map(|symbol| symbol.name.clone())
            .collect();
        if context.role == Role::Definition {
            names.extend(
                self.symbols
                    .iter()
                    .filter(|symbol| {
                        symbol.kind == context.kind
                            && symbol.role == Role::Reference
                            && related.contains(&symbol.path)
                            && symbol.name.starts_with(&context.prefix)
                    })
                    .map(|symbol| symbol.name.clone()),
            );
        }
        names.into_iter().collect()
    }
    pub fn targets(&self, path: &Path, source: &str, offset: TextSize) -> Option<Vec<Symbol>> {
        let context = context(source, offset)?;
        let name = decode(&source[context.range], context.quote)?;
        let related = self.related(path, context.role == Role::Reference);
        let mut targets: Vec<_> = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == context.kind
                    && symbol.name == name
                    && symbol.role != context.role
                    && related.contains(&symbol.path)
            })
            .cloned()
            .collect();
        targets.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
        targets.dedup();
        Some(targets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn files(items: &[(&str, &str)]) -> BTreeMap<PathBuf, String> {
        items
            .iter()
            .map(|(name, text)| (Path::new("/views").join(name), (*text).into()))
            .collect()
    }
    fn at(text: &str, word: &str) -> TextSize {
        ts(text.find(word).unwrap() + word.len())
    }
    #[test]
    fn inherited_sections_stacks_and_included_unsaved_views_navigate_both_ways() {
        let layout = "@yield('body') @hasSection('body') @endif @sectionMissing('aside') @endif @stack('scripts')";
        let child = "@extends('layout') @section('body') Hi @endsection @push('scripts') JS @endpush @include('fragment')";
        let files = files(&[
            ("layout.blade.php", layout),
            ("child.blade.php", child),
            (
                "fragment.blade.php",
                "@prepend('scripts') inline @endprepend",
            ),
            ("unrelated.blade.php", "@section('private') no @endsection"),
        ]);
        let graph = Workspace::capture(Path::new("/views"), &files);
        let targets = graph
            .targets(
                Path::new("/views/layout.blade.php"),
                layout,
                at(layout, "body"),
            )
            .unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].path, Path::new("/views/child.blade.php"));
        let targets = graph
            .targets(
                Path::new("/views/layout.blade.php"),
                layout,
                at(layout, "scripts"),
            )
            .unwrap();
        assert_eq!(targets.len(), 2);
        assert!(graph
            .targets(
                Path::new("/views/child.blade.php"),
                child,
                at(child, "body")
            )
            .unwrap()
            .iter()
            .all(|s| s.path == Path::new("/views/layout.blade.php")));
        let partial = "@yield('scr";
        let context = super::context(partial, ts(partial.len())).unwrap();
        assert!(graph
            .names(Path::new("/views/layout.blade.php"), &context)
            .is_empty()); // sections and stacks stay distinct
        let partial = "@stack('scr";
        let context = super::context(partial, ts(partial.len())).unwrap();
        assert_eq!(
            graph.names(Path::new("/views/layout.blade.php"), &context),
            vec!["scripts"]
        );
    }
    #[test]
    fn cycles_static_choice_namespaces_and_dynamic_refusals() {
        let a = "@extends('b') @includeFirst(['missing','pkg::piece']) @stack('assets') @yield($dynamic) @section('prefix' . $suffix)";
        let files = files(&[
            ("a.blade.php", a),
            ("b.blade.php", "@extends('a') @section('title', 'T')"),
            (
                "vendor/pkg/piece.blade.php",
                "@pushIf($ok, 'assets') x @endPushIf",
            ),
        ]);
        let graph = Workspace::capture(Path::new("/views"), &files);
        assert_eq!(graph.symbols.len(), 3);
        assert_eq!(
            graph
                .targets(Path::new("/views/a.blade.php"), a, at(a, "assets"))
                .unwrap()
                .len(),
            1
        );
        assert!(super::context("@yield($dynamic)", ts(12)).is_none());
        assert!(super::context("@yield('x' . $suffix)", ts(9)).is_none());
        let quoted = "@section('it\\'s')";
        let context = super::context(quoted, ts(quoted.len() - 2)).unwrap();
        assert_eq!(encode("it's", context.quote), "it\\'s");
    }
    #[test]
    fn sibling_overrides_do_not_pollute_child_completion() {
        let a = "@extends('layout') @section('first') @endsection @yield('')";
        let files = files(&[
            ("layout.blade.php", "@yield('base')"),
            ("a.blade.php", a),
            (
                "b.blade.php",
                "@extends('layout') @section('sibling') @endsection",
            ),
        ]);
        let graph = Workspace::capture(Path::new("/views"), &files);
        let context = super::context(a, ts(a.len() - 2)).unwrap();
        let names = graph.names(Path::new("/views/a.blade.php"), &context);
        assert!(names.contains(&"base".to_string()));
        assert!(!names.contains(&"sibling".to_string()));
    }
}
