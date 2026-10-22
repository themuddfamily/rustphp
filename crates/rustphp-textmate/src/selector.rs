//! TextMate scope selectors as used by grammar `injections`
//! (`text.html.php - (meta.embedded | meta.tag), L:source.js`), with
//! vscode-textmate's semantics: a space-separated path matches scopes in
//! order (each element a scope or a dot-separated prefix of one), `-`
//! negates, `|` and `,` inside parentheses are alternatives, top-level `,`
//! separates selectors, each optionally prefixed with `L:` (wins ties
//! against the grammar's own patterns) or `R:`.

/// A parsed selector expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Expr {
    /// Scope prefixes that must appear in this order.
    Path(Vec<String>),
    /// `- expr` (`None` when nothing followed the `-`: never matches).
    Not(Option<Box<Expr>>),
    /// Every operand matches.
    All(Vec<Expr>),
    /// Some alternative matches.
    Any(Vec<Expr>),
}

impl Expr {
    /// Whether the expression matches a scope stack (outermost first).
    pub(crate) fn matches(&self, scopes: &[String]) -> bool {
        match self {
            Expr::Path(path) => path_matches(path, scopes),
            Expr::Not(inner) => inner.as_ref().is_some_and(|e| !e.matches(scopes)),
            Expr::All(items) => items.iter().all(|e| e.matches(scopes)),
            Expr::Any(items) => items.iter().any(|e| e.matches(scopes)),
        }
    }
}

/// One top-level selector with its priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selector {
    pub expr: Expr,
    /// `L:`: an injection match wins ties with the grammar's own patterns.
    pub left: bool,
}

fn scope_matches(scope: &str, prefix: &str) -> bool {
    scope
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn path_matches(path: &[String], scopes: &[String]) -> bool {
    if scopes.len() < path.len() {
        return false;
    }
    let mut next = 0;
    path.iter().all(|prefix| {
        match scopes[next..]
            .iter()
            .position(|scope| scope_matches(scope, prefix))
        {
            Some(i) => {
                next += i + 1;
                true
            }
            None => false,
        }
    })
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Splits like vscode-textmate's `([LR]:|[\w.:][\w.:-]*|[,|\-()])`,
/// skipping anything else.
fn tokens(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < src.len() {
        let c = bytes[i] as char;
        if (c == 'L' || c == 'R') && bytes.get(i + 1) == Some(&b':') {
            out.push(&src[i..i + 2]);
            i += 2;
        } else if is_word(c) || c == '.' || c == ':' {
            let start = i;
            i += 1;
            while i < src.len() {
                let c = bytes[i] as char;
                if is_word(c) || matches!(c, '.' | ':' | '-') {
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(&src[start..i]);
        } else if matches!(c, ',' | '|' | '-' | '(' | ')') {
            out.push(&src[i..i + 1]);
            i += 1;
        } else {
            // Skip one (possibly multi-byte) character.
            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

fn is_identifier(token: &str) -> bool {
    token.chars().any(|c| is_word(c) || c == '.' || c == ':')
}

struct Parser<'s> {
    tokens: Vec<&'s str>,
    pos: usize,
    /// Guards the recursion on hostile input (`((((…`).
    depth: usize,
}

const MAX_DEPTH: usize = 64;

impl<'s> Parser<'s> {
    fn peek(&self) -> Option<&'s str> {
        self.tokens.get(self.pos).copied()
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    fn operand(&mut self) -> Option<Expr> {
        let token = self.peek()?;
        if self.depth > MAX_DEPTH {
            return None;
        }
        match token {
            "-" => {
                self.bump();
                self.depth += 1;
                let inner = self.operand();
                self.depth -= 1;
                Some(Expr::Not(inner.map(Box::new)))
            }
            "(" => {
                self.bump();
                self.depth += 1;
                let inner = self.inner();
                self.depth -= 1;
                if self.peek() == Some(")") {
                    self.bump();
                }
                Some(inner)
            }
            t if is_identifier(t) => {
                let mut path = Vec::new();
                while let Some(t) = self.peek().filter(|t| is_identifier(t)) {
                    path.push(t.to_string());
                    self.bump();
                }
                Some(Expr::Path(path))
            }
            _ => None,
        }
    }

    fn conjunction(&mut self) -> Expr {
        let mut items = Vec::new();
        while let Some(e) = self.operand() {
            items.push(e);
        }
        Expr::All(items)
    }

    fn inner(&mut self) -> Expr {
        let mut items = vec![self.conjunction()];
        while matches!(self.peek(), Some("|" | ",")) {
            while matches!(self.peek(), Some("|" | ",")) {
                self.bump();
            }
            items.push(self.conjunction());
        }
        Expr::Any(items)
    }
}

/// Parses a selector list (`a - b, L:c`).
pub(crate) fn parse(src: &str) -> Vec<Selector> {
    let mut parser = Parser {
        tokens: tokens(src),
        pos: 0,
        depth: 0,
    };
    let mut out = Vec::new();
    while let Some(token) = parser.peek() {
        let mut left = false;
        if token.len() == 2 && token.ends_with(':') {
            left = token == "L:";
            parser.bump();
        }
        out.push(Selector {
            expr: parser.conjunction(),
            left,
        });
        if parser.peek() != Some(",") {
            break;
        }
        parser.bump();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn matches(selector: &str, stack: &str) -> Vec<(bool, bool)> {
        parse(selector)
            .iter()
            .map(|s| (s.expr.matches(&scopes(stack)), s.left))
            .collect()
    }

    #[test]
    fn paths_prefixes_and_negation() {
        assert_eq!(matches("text.html", "text.html.php"), [(true, false)]);
        assert_eq!(matches("text.htm", "text.html.php"), [(false, false)]);
        assert_eq!(
            matches("text.html meta.tag", "text.html.php meta.tag.block.html"),
            [(true, false)]
        );
        assert_eq!(
            matches("meta.tag text.html", "text.html.php meta.tag.block.html"),
            [(false, false)]
        );
        let sel = "text.html.php - (meta.embedded | meta.tag)";
        assert_eq!(matches(sel, "text.html.php"), [(true, false)]);
        assert_eq!(
            matches(sel, "text.html.php meta.embedded.block.php"),
            [(false, false)]
        );
        assert_eq!(matches(sel, "text.html.php meta.tag.x"), [(false, false)]);
        // Twig writes negations without a space.
        assert_eq!(
            matches(
                "L:text.html.twig -meta.tag.template -comment.block.twig",
                "text.html.twig"
            ),
            [(true, true)]
        );
        assert_eq!(
            matches(
                "L:text.html.twig -meta.tag.template -comment.block.twig",
                "text.html.twig comment.block.twig"
            ),
            [(false, true)]
        );
    }

    #[test]
    fn top_level_lists_and_priorities() {
        let sel = "text.html.php - (meta.embedded | meta.tag), L:((text.html.php meta.tag) - (meta.embedded.block.php | meta.embedded.line.php)), R:source.js";
        let parsed = parse(sel);
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed.iter().map(|s| s.left).collect::<Vec<_>>(),
            [false, true, false]
        );
        let stack = scopes("text.html.php meta.tag.inline.a.html");
        assert!(!parsed[0].expr.matches(&stack));
        assert!(parsed[1].expr.matches(&stack));
        let inside = scopes("text.html.php meta.tag.inline.a.html meta.embedded.line.php");
        assert!(!parsed[1].expr.matches(&inside));
    }

    #[test]
    fn hostile_input_does_not_panic() {
        for src in [
            "",
            ",,,",
            "-",
            "((((",
            ")))",
            "L:",
            "é - ü",
            &"(".repeat(500),
        ] {
            let _ = parse(src)
                .iter()
                .map(|s| s.expr.matches(&scopes("a b")))
                .count();
        }
        assert_eq!(matches("-", "a"), [(false, false)]);
    }
}
