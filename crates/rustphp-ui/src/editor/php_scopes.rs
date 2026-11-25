//! PHP declarations enclosing an offset (breadcrumbs, sticky lines) and the
//! semantic ("rainbow") colouring of locals and parameters, from the native
//! PHP parser, so neither needs the optional Python syntax tree.

use rustphp_core::{TextRange, TextSize};
use rustphp_highlight::{HighlightTag, Span};
use rustphp_syntax::php::ast::{ClassLike, FunctionDecl, MethodDecl, PhpAstNode};
use rustphp_syntax::php::{self, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

/// A named class-like, function or method declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpScope {
    /// `Order` for a class, `add()` for a function or method.
    pub name: String,
    /// The whole declaration (doc comment and attributes excluded).
    pub range: TextRange,
    /// The start of the declared name: its line is the header line.
    pub name_start: TextSize,
    /// The index of the enclosing scope in the list.
    pub parent: Option<usize>,
}

fn named(node: &PhpSyntaxNode) -> Option<(String, TextSize)> {
    let (name, call) = match node.kind().node()? {
        N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl => {
            (ClassLike::cast(node.clone())?.name()?, false)
        }
        N::MethodDecl => (MethodDecl::cast(node.clone())?.name()?, true),
        N::FunctionDecl => (FunctionDecl::cast(node.clone())?.name()?, true),
        _ => return None,
    };
    let token = name.token()?;
    let text = token.text().to_string();
    if text.is_empty() {
        return None;
    }
    let label = if call { format!("{text}()") } else { text };
    Some((label, token.text_range().start()))
}

/// The declarations of `text` in document order (outer before inner).
pub fn scopes(text: &str) -> Vec<PhpScope> {
    let parse = php::parse(text);
    let mut out: Vec<PhpScope> = Vec::new();
    // Indices of the scopes still open at the current node.
    let mut open: Vec<usize> = Vec::new();
    for node in parse.syntax_node().descendants() {
        let Some((name, name_start)) = named(&node) else {
            continue;
        };
        let range = node.text_range();
        while open
            .last()
            .is_some_and(|&i| !out[i].range.contains_range(range))
        {
            open.pop();
        }
        out.push(PhpScope {
            name,
            range,
            name_start,
            parent: open.last().copied(),
        });
        open.push(out.len() - 1);
        if out.len() > 20_000 {
            break;
        }
    }
    out
}

/// The indices of the scopes around `offset`, outermost first.
pub fn enclosing(scopes: &[PhpScope], offset: TextSize) -> Vec<usize> {
    scopes
        .iter()
        .enumerate()
        .filter(|(_, s)| s.range.start() <= offset && offset < s.range.end())
        .map(|(i, _)| i)
        .collect()
}

/// Breadcrumbs at `offset`: names and ranges, outermost first.
pub fn breadcrumbs(scopes: &[PhpScope], offset: TextSize) -> Vec<(String, TextRange)> {
    enclosing(scopes, offset)
        .into_iter()
        .map(|i| (scopes[i].name.clone(), scopes[i].range))
        .collect()
}

/// The declarations sharing the parent of `scopes[index]` (breadcrumb menus).
pub fn siblings(scopes: &[PhpScope], index: usize) -> Vec<(String, TextRange)> {
    let parent = scopes[index].parent;
    scopes
        .iter()
        .filter(|s| s.parent == parent)
        .map(|s| (s.name.clone(), s.range))
        .collect()
}

const RAINBOW: [HighlightTag; 6] = [
    HighlightTag::Rainbow1,
    HighlightTag::Rainbow2,
    HighlightTag::Rainbow3,
    HighlightTag::Rainbow4,
    HighlightTag::Rainbow5,
    HighlightTag::Rainbow6,
];

const SUPERGLOBALS: [&str; 10] = [
    "$this",
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
];

/// Semantic highlighting: every local variable and parameter inside a
/// function, method, closure or arrow function gets a colour that is stable
/// for its name (`$this` and superglobals keep their lexical colour).
pub fn rainbow_spans(text: &str) -> Vec<Span> {
    let parse = php::parse(text);
    let mut out = Vec::new();
    for token in parse.syntax_node().descendants_with_tokens() {
        let Some(token) = token.into_token() else {
            continue;
        };
        if token.kind().token() != Some(T::Variable) {
            continue;
        }
        let name = token.text();
        if SUPERGLOBALS.contains(&name) || name.len() < 2 {
            continue;
        }
        let in_function = token.parent_ancestors().any(|a| {
            matches!(
                a.kind().node(),
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
            )
        });
        // Property declarations (`private int $x;`) are not locals.
        let property = token
            .parent_ancestors()
            .take_while(|a| !matches!(a.kind().node(), Some(N::MethodDecl | N::FunctionDecl)))
            .any(|a| matches!(a.kind().node(), Some(N::PropertyDecl)));
        if !in_function || property {
            continue;
        }
        let mut h: u32 = 2166136261;
        for c in name.bytes() {
            h = (h ^ c as u32).wrapping_mul(16777619);
        }
        out.push(Span {
            range: token.text_range(),
            tag: RAINBOW[(h as usize) % RAINBOW.len()],
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "<?php\nnamespace App;\n\nfinal class Order\n{\n    private int $total = 0;\n\n    public function add(int $amount): self\n    {\n        $fn = function ($x) use ($amount) { return $x + $amount; };\n        $this->total += $fn(1);\n        return $this;\n    }\n}\n\nfunction helper(): void {}\n";

    #[test]
    fn breadcrumbs_and_siblings_follow_the_php_declarations() {
        let scopes = scopes(CODE);
        let names: Vec<&str> = scopes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Order", "add()", "helper()"]);
        assert_eq!(scopes[1].parent, Some(0));
        assert_eq!(scopes[2].parent, None);
        let at = TextSize::from(CODE.find("$fn(1)").unwrap() as u32);
        let crumbs: Vec<String> = breadcrumbs(&scopes, at).into_iter().map(|c| c.0).collect();
        assert_eq!(crumbs, vec!["Order", "add()"]);
        let top: Vec<String> = siblings(&scopes, 0).into_iter().map(|c| c.0).collect();
        assert_eq!(top, vec!["Order", "helper()"]);
        let header = CODE[..usize::from(scopes[1].name_start)].lines().count();
        assert_eq!(
            header, 8,
            "the method's header line is the one with its name"
        );
        assert!(breadcrumbs(&scopes, TextSize::from(3)).is_empty());
    }

    #[test]
    fn rainbow_colours_locals_and_parameters_stably_by_name() {
        let spans = rainbow_spans(CODE);
        let text: Vec<&str> = spans.iter().map(|s| &CODE[s.range]).collect();
        assert_eq!(
            text,
            vec!["$amount", "$fn", "$x", "$amount", "$x", "$amount", "$fn"],
            "no property, $this or top-level variables"
        );
        let tag_of = |name: &str| {
            spans
                .iter()
                .filter(|s| &CODE[s.range] == name)
                .map(|s| s.tag)
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(tag_of("$amount").len(), 1, "one colour per name");
        assert!(spans.iter().all(|s| RAINBOW.contains(&s.tag)));
    }
}
