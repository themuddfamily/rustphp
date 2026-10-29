//! Structural Search & Replace over the PHP CST (roadmap "PHP Structural
//! Search & Replace templates").
//!
//! A pattern is PHP code with `$name$` placeholders (`$args...$` matches any
//! number of list elements or statements). It is parsed like ordinary code
//! (placeholders become `$__ssr_name` variables, or `__ssr_name` names in
//! name positions such as after `->`, `::`, `new` or before a variable) and
//! matched node by node against the target tree, ignoring whitespace,
//! comments and commas between list elements. A placeholder matches any
//! node; one used twice must match the same text both times.

use rustphp_core::TextRange;
use rustphp_syntax::php::ast::{Expr, PhpAstNode, Stmt};
use rustphp_syntax::php::{
    parse, PhpNodeKind as N, PhpSyntaxElement, PhpSyntaxNode, PhpTokenKind as T,
};
use rustphp_syntax::rowan::NodeOrToken;
use std::cell::Cell;

const MARK: &str = "__ssr_";
const VARIADIC: &str = "___v";

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    source: String,
    root: PhpSyntaxNode,
}

/// One match: its range and the placeholders' texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub range: TextRange,
    pub bindings: Vec<(String, String)>,
}

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

/// Rewrites `$name$` / `$name...$` placeholders into parseable PHP.
fn rewrite(pattern: &str) -> Result<String, String> {
    let bytes = pattern.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < pattern.len() {
        if bytes[i] == b'$' {
            let rest = &pattern[i + 1..];
            let name_len = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let name = &rest[..name_len];
            let after = &rest[name_len..];
            let (variadic, close) = if after.starts_with("...$") {
                (true, 4)
            } else if after.starts_with('$') {
                (false, 1)
            } else {
                (false, 0)
            };
            if !name.is_empty() && close > 0 {
                let before = out.trim_end();
                let next = pattern[i + 1 + name_len + close..].trim_start();
                let name_position = [
                    "->",
                    "::",
                    "new",
                    "instanceof",
                    "function",
                    "class",
                    "extends",
                    "implements",
                    "catch (",
                    "catch(",
                    "|",
                ]
                .iter()
                .any(|k| before.ends_with(k))
                    || next.starts_with('$')
                    || next.starts_with("::")
                    || (before.ends_with('(')
                        && before.trim_end_matches('(').trim_end().ends_with("catch"));
                let statement =
                    variadic && next.starts_with('}') && before.ends_with(['{', ';', '}']);
                let suffix = if variadic { VARIADIC } else { "" };
                if name_position {
                    out.push_str(&format!("{MARK}{name}{suffix}"));
                } else {
                    out.push_str(&format!("${MARK}{name}{suffix}"));
                }
                // `{ $statements...$ }`: a statement.
                if statement {
                    out.push(';');
                }
                i += 1 + name_len + close;
                continue;
            }
        }
        let c = pattern[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    if out.contains("$$") {
        return Err("Unbalanced `$` in pattern".into());
    }
    Ok(out)
}

/// Compiles `pattern` (an expression, a statement or several statements).
pub fn compile(pattern: &str) -> Result<Pattern, String> {
    if pattern.len() > 65_536 {
        return Err("Structural pattern exceeds 64 KiB".into());
    }
    let code = rewrite(pattern.trim())?;
    let trimmed = code.trim_end();
    let needs_semicolon = !trimmed.ends_with(';') && !trimmed.ends_with('}');
    let source = format!("<?php {code}{}", if needs_semicolon { ";" } else { "" });
    let parsed = parse(&source);
    if !parsed.errors().is_empty() {
        // An expression that cannot start a statement (`function () {}`).
        let wrapped = format!("<?php ({code});");
        let p = parse(&wrapped);
        if p.errors().is_empty() {
            let inner = p
                .syntax_node()
                .descendants()
                .find(|n| kind(n) == Some(N::ParenExpr))
                .and_then(|paren| paren.first_child());
            if let Some(root) = inner {
                return Ok(Pattern {
                    source: wrapped,
                    root,
                });
            }
        }
        return Err(format!(
            "Cannot parse the pattern: {}",
            parsed.errors()[0].message
        ));
    }
    let file = parsed.syntax_node();
    let statements: Vec<PhpSyntaxNode> = file
        .children()
        .filter(|c| Stmt::can_cast(c.kind()))
        .collect();
    let root = match statements.as_slice() {
        [single] if kind(single) == Some(N::ExprStmt) && needs_semicolon => {
            single.first_child().ok_or("Empty pattern")?
        }
        [single] => single.clone(),
        [] => return Err("Empty pattern".into()),
        _ => return Err("Use one statement (or a block) as the pattern".into()),
    };
    Ok(Pattern { source, root })
}

impl Pattern {
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn placeholder_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for element in self.root.descendants_with_tokens() {
            if let Some((name, _)) = placeholder(&element) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names.sort();
        names
    }
}

/// Significant children (no trivia, no commas).
fn elements(node: &PhpSyntaxNode) -> Vec<PhpSyntaxElement> {
    node.children_with_tokens()
        .filter(|e| match e {
            NodeOrToken::Token(t) => !t.kind().is_trivia() && t.kind().token() != Some(T::Comma),
            NodeOrToken::Node(_) => true,
        })
        .collect()
}

fn significant_tokens(node: &PhpSyntaxNode) -> Vec<rustphp_syntax::php::PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
        .collect()
}

/// `(name, variadic)` when the pattern element is a placeholder (also a
/// statement `$x...$;`).
fn placeholder(e: &PhpSyntaxElement) -> Option<(String, bool)> {
    let tokens: Vec<_> = match e {
        NodeOrToken::Token(t) => vec![t.clone()],
        NodeOrToken::Node(n) => significant_tokens(n),
    };
    let tokens: Vec<_> = tokens
        .into_iter()
        .filter(|t| t.kind().token() != Some(T::Semicolon))
        .collect();
    if tokens.len() != 1 {
        return None;
    }
    let text = tokens[0].text();
    let name = text.trim_start_matches('$').strip_prefix(MARK)?;
    Some(match name.strip_suffix(VARIADIC) {
        Some(n) => (n.to_string(), true),
        None => (name.to_string(), false),
    })
}

fn range_of(e: &PhpSyntaxElement) -> TextRange {
    match e {
        NodeOrToken::Token(t) => t.text_range(),
        NodeOrToken::Node(n) => {
            let tokens = significant_tokens(n);
            match (tokens.first(), tokens.last()) {
                (Some(a), Some(b)) => TextRange::new(a.text_range().start(), b.text_range().end()),
                _ => n.text_range(),
            }
        }
    }
}

fn normalized(text: &str) -> String {
    let code = format!("<?php {text}");
    let (tokens, _) = rustphp_syntax::php::tokenize(&code);
    tokens
        .iter()
        .filter(|token| !token.kind.is_trivia())
        .map(|token| token.text(&code))
        .collect::<Vec<_>>()
        .join("\0")
}

/// One proposed binding, evaluated during backtracking rather than after the
/// first unconstrained match. Empty variadic captures have count zero.
pub struct Capture<'a> {
    pub name: &'a str,
    pub range: Option<TextRange>,
    pub text: &'a str,
    pub count: usize,
    pub elements: &'a [PhpSyntaxElement],
}

struct Matcher<'a> {
    source: &'a str,
    bindings: Vec<(String, String)>,
    filter: &'a dyn Fn(&Capture<'_>) -> bool,
    budget: &'a Cell<usize>,
    depth: usize,
}

impl Matcher<'_> {
    fn bind(
        &mut self,
        name: &str,
        range: Option<TextRange>,
        elements: &[PhpSyntaxElement],
    ) -> bool {
        if self.budget.get() == 0 {
            return false;
        }
        self.budget.set(self.budget.get() - 1);
        let raw = range.map_or("", |r| &self.source[r]);
        if !(self.filter)(&Capture {
            name,
            range,
            text: raw,
            count: elements.len(),
            elements,
        }) {
            return false;
        }
        let text = raw.to_string();
        if let Some((_, old)) = self.bindings.iter().find(|(n, _)| n == name) {
            return normalized(old) == normalized(&text);
        }
        self.bindings.push((name.to_string(), text));
        true
    }

    fn element(&mut self, p: &PhpSyntaxElement, t: &PhpSyntaxElement) -> bool {
        if let Some((name, _)) = placeholder(p) {
            return self.bind(&name, Some(range_of(t)), std::slice::from_ref(t));
        }
        match (p, t) {
            (NodeOrToken::Token(a), NodeOrToken::Token(b)) => {
                a.kind() == b.kind()
                    && (a.text() == b.text()
                        || a.kind().token().is_some_and(|k| k.is_keyword())
                            && a.text().eq_ignore_ascii_case(b.text()))
            }
            (NodeOrToken::Node(a), NodeOrToken::Node(b)) => {
                a.kind() == b.kind() && self.sequence(&elements(a), &elements(b))
            }
            _ => false,
        }
    }

    fn sequence(&mut self, ps: &[PhpSyntaxElement], ts: &[PhpSyntaxElement]) -> bool {
        if self.depth >= 256 {
            return false;
        }
        self.depth += 1;
        let result = self.sequence_inner(ps, ts);
        self.depth -= 1;
        result
    }
    fn sequence_inner(&mut self, ps: &[PhpSyntaxElement], ts: &[PhpSyntaxElement]) -> bool {
        if self.budget.get() == 0 {
            return false;
        }
        self.budget.set(self.budget.get() - 1);
        let Some((first, rest)) = ps.split_first() else {
            return ts.is_empty();
        };
        if let Some((name, true)) = placeholder(first) {
            // Any number of elements (the fewest that let the rest match).
            for k in 0..=ts.len() {
                let saved = self.bindings.len();
                let range = (k > 0).then(|| range_of(&ts[0]).cover(range_of(&ts[k - 1])));
                if self.bind(&name, range, &ts[..k]) && self.sequence(rest, &ts[k..]) {
                    return true;
                }
                self.bindings.truncate(saved);
            }
            return false;
        }
        let Some((t, trest)) = ts.split_first() else {
            return false;
        };
        let saved = self.bindings.len();
        if self.element(first, t) && self.sequence(rest, trest) {
            return true;
        }
        self.bindings.truncate(saved);
        false
    }
}

/// Matches of `pattern` in `text`.
pub fn search(pattern: &Pattern, text: &str) -> Vec<Match> {
    search_filtered(pattern, text, &|_| true)
}

pub fn search_filtered(
    pattern: &Pattern,
    text: &str,
    filter: &dyn Fn(&Capture<'_>) -> bool,
) -> Vec<Match> {
    let budget = Cell::new(500_000usize);
    let root = parse(text).syntax_node();
    let mut out: Vec<Match> = Vec::new();
    let p = NodeOrToken::Node(pattern.root.clone());
    let placeholder_root = placeholder(&p).is_some();
    for node in root.descendants() {
        if budget.get() == 0 || out.len() >= 2000 {
            break;
        }
        if !placeholder_root && node.kind() != pattern.root.kind() {
            continue;
        }
        if placeholder_root {
            let statement = kind(&pattern.root) == Some(N::ExprStmt);
            if statement && !Stmt::can_cast(node.kind())
                || !statement && !Expr::can_cast(node.kind())
            {
                continue;
            }
        }
        let mut m = Matcher {
            source: text,
            bindings: Vec::new(),
            filter,
            budget: &budget,
            depth: 0,
        };
        let t = NodeOrToken::Node(node.clone());
        if m.element(&p, &t) {
            let range = range_of(&t);
            if !out.iter().any(|o| o.range == range) {
                out.push(Match {
                    range,
                    bindings: m.bindings,
                });
            }
        }
    }
    out
}

/// The replacement text of `m`: `$name$` / `$name...$` become the bound texts.
pub fn expand(replacement: &str, m: &Match) -> String {
    let mut out = replacement.to_string();
    for (name, text) in &m.bindings {
        out = out.replace(&format!("${name}...$"), text);
        out = out.replace(&format!("${name}$"), text);
    }
    out
}

/// The edits replacing every match (outermost first, no overlaps).
pub fn replace(pattern: &Pattern, replacement: &str, text: &str) -> Vec<(TextRange, String)> {
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    for m in search(pattern, text) {
        if edits
            .iter()
            .any(|(r, _)| r.intersect(m.range).is_some_and(|i| !i.is_empty()))
        {
            continue;
        }
        edits.push((m.range, expand(replacement, &m)));
    }
    edits
}

/// The bundled template library: `(name, pattern)`.
pub fn templates() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Method calls", "$object$->$method$($args...$)"),
        ("Nullsafe method calls", "$object$?->$method$($args...$)"),
        ("Static calls", "$class$::$method$($args...$)"),
        ("Function calls", "$function$($args...$)"),
        ("New expressions", "new $class$($args...$)"),
        ("Property fetches", "$object$->$property$"),
        ("Class constants", "$class$::$constant$"),
        ("Assignments", "$var$ = $value$"),
        ("instanceof checks", "$value$ instanceof $class$"),
        ("Loose comparison with null", "$value$ == null"),
        ("isset() calls", "isset($vars...$)"),
        ("if statements", "if ($condition$) { $statements...$ }"),
        ("if without else", "if ($condition$) { $statements...$ }"),
        (
            "foreach loops",
            "foreach ($collection$ as $item$) { $statements...$ }",
        ),
        (
            "foreach with keys",
            "foreach ($collection$ as $key$ => $value$) { $statements...$ }",
        ),
        (
            "try without catch",
            "try { $statements...$ } finally { $finally...$ }",
        ),
        (
            "Empty catch blocks",
            "try { $statements...$ } catch ($type$ $e$) { }",
        ),
        ("Ternary expressions", "$condition$ ? $then$ : $else$"),
        ("Null coalescing", "$value$ ?? $default$"),
        ("echo statements", "echo $values...$;"),
        ("return statements", "return $value$;"),
        ("throw statements", "throw $exception$;"),
        ("Closures", "function ($params...$) { $body...$ }"),
        ("Arrow functions", "fn($params...$) => $body$"),
        ("String concatenation", "$left$ . $right$"),
        ("array() literals", "array($items...$)"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(pattern: &str, text: &str) -> Vec<String> {
        let p = compile(pattern).unwrap();
        search(&p, text)
            .into_iter()
            .map(|m| text[m.range].to_string())
            .collect()
    }

    const CODE: &str = "<?php\n$user->save();\n$user->update(['a' => 1], true);\n$repo?->find(1);\nUser::find(2);\n$x = new User('a', 'b');\nif ($a == null) { echo 1; }\nforeach ($items as $item) { echo $item; process($item); }\ntry { work(); } finally { done(); }\ntry { work(); } catch (Exception $e) { }\ntry { work(); } catch (Exception $e) { log($e); }\n$y = $a + $a;\n$z = $a + $b;\n";

    #[test]
    fn finds_by_structure() {
        assert_eq!(
            found("$o$->$m$($a...$)", CODE),
            vec!["$user->save()", "$user->update(['a' => 1], true)"]
        );
        assert_eq!(
            found("$o$->update($first$, $rest...$)", CODE),
            vec!["$user->update(['a' => 1], true)"]
        );
        assert_eq!(found("$o$?->$m$($a...$)", CODE), vec!["$repo?->find(1)"]);
        assert_eq!(found("$c$::find($id$)", CODE), vec!["User::find(2)"]);
        assert_eq!(
            found("new $c$($args...$)", CODE),
            vec!["new User('a', 'b')"]
        );
        assert_eq!(found("$v$ == null", CODE), vec!["$a == null"]);
        assert_eq!(found("foreach ($c$ as $i$) { $s...$ }", CODE).len(), 1);
        assert_eq!(
            found("try { $s...$ } finally { $f...$ }", CODE),
            vec!["try { work(); } finally { done(); }"]
        );
        assert_eq!(
            found("try { $s...$ } catch ($t$ $e$) { }", CODE),
            vec!["try { work(); } catch (Exception $e) { }"]
        );
        // The same placeholder twice: the same text.
        assert_eq!(found("$v$ + $v$", CODE), vec!["$a + $a"]);
        assert!(compile("$x$ = (").is_err());
        for (name, pattern) in templates() {
            assert!(compile(pattern).is_ok(), "{name}: {pattern}");
        }
    }

    #[test]
    fn replaces_with_bindings() {
        let p = compile("$o$->update($args...$)").unwrap();
        let edits = replace(&p, "$o$->fill($args...$)->save()", CODE);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].1, "$user->fill(['a' => 1], true)->save()");
        let p = compile("$v$ == null").unwrap();
        assert_eq!(replace(&p, "$v$ === null", CODE)[0].1, "$a === null");
    }
}
