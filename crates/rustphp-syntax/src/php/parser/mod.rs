//! Event-based recursive-descent PHP parser producing a lossless `rowan`
//! tree with error recovery (roadmap §2.1, "PHP parser with lossless CST").
//!
//! The machinery mirrors the Python parser (`crate::parser`): the grammar
//! emits start/finish/token events over the significant tokens of the native
//! lexer ([`super::lexer`]); a sink turns the events into a green tree and
//! attaches the trivia (whitespace, comments, PHPDoc, `<?php`) so that the
//! tree text is exactly the source. The grammar follows Zend's
//! `zend_language_parser.y` (PHP 5.6–8.5) and lives in [`grammar`].

mod grammar;
#[cfg(test)]
mod tests;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rowan::{GreenNode, GreenNodeData, GreenToken, NodeOrToken};
use rustc_hash::{FxHashMap, FxHasher};
use rustphp_core::{Diagnostic, TextRange, TextSize};

use super::lexer::{lex, LexOptions, PhpLexed};
use super::syntax_kind::{is_trivia, PhpNodeKind, PhpSyntaxKind, PhpSyntaxNode};
use super::token::{PhpToken, PhpTokenKind};

pub(crate) use grammar::StatementList;

/// Result of parsing a PHP file: the green tree, the lexer and parser
/// diagnostics, and the lexed tokens (kept for incremental re-parsing).
#[derive(Clone, Debug)]
pub struct PhpParse {
    green: GreenNode,
    /// Lexer and parser diagnostics, sorted.
    errors: Vec<Diagnostic>,
    /// The parser's own diagnostics (incremental re-parsing splices them).
    parse_errors: Vec<Diagnostic>,
    lexed: Arc<PhpLexed>,
}

impl PartialEq for PhpParse {
    fn eq(&self, other: &Self) -> bool {
        self.green == other.green && self.errors == other.errors
    }
}

impl Eq for PhpParse {}

impl PhpParse {
    /// Assembles a parse from its green tree, parser diagnostics and tokens.
    pub(crate) fn new(
        green: GreenNode,
        mut parse_errors: Vec<Diagnostic>,
        lexed: Arc<PhpLexed>,
    ) -> Self {
        sort_errors(&mut parse_errors);
        let mut errors = lexed.errors().to_vec();
        errors.extend(parse_errors.iter().cloned());
        sort_errors(&mut errors);
        PhpParse {
            green,
            errors,
            parse_errors,
            lexed,
        }
    }

    pub(crate) fn parse_errors(&self) -> &[Diagnostic] {
        &self.parse_errors
    }

    pub fn syntax_node(&self) -> PhpSyntaxNode {
        PhpSyntaxNode::new_root(self.green.clone())
    }

    pub fn green(&self) -> &GreenNode {
        &self.green
    }

    /// Lexer and parser diagnostics, sorted by position.
    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }

    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// The tokens of the parsed text.
    pub fn tokens(&self) -> &[PhpToken] {
        self.lexed.tokens()
    }

    pub(crate) fn lexed(&self) -> &Arc<PhpLexed> {
        &self.lexed
    }
}

/// Parses a PHP file (inline HTML, `<?php` code, `?>` …) with default lexer
/// options (`short_open_tag` off).
pub fn parse(text: &str) -> PhpParse {
    parse_with(text, LexOptions::default())
}

/// [`parse`] with explicit lexer options.
pub fn parse_with(text: &str, options: LexOptions) -> PhpParse {
    parse_lexed(text, lex(text, options))
}

/// Parses already lexed text (incremental re-parsing re-lexes first).
pub(crate) fn parse_lexed(text: &str, lexed: PhpLexed) -> PhpParse {
    let tokens = lexed.tokens();
    let mut p = Parser::new(text, tokens);
    grammar::source_file(&mut p);
    let (events, mut parse_errors) = p.finish();
    let green = Sink::new(text, tokens, events).build(&mut parse_errors);
    PhpParse::new(green, parse_errors, Arc::new(lexed))
}

/// Parses `text` as one PHP expression (no `<?php` needed): for evaluate
/// dialogs, watches and injected fragments.
pub fn parse_expression(text: &str) -> PhpParse {
    // Lex as code by prefixing an open tag, then drop it again.
    let prefixed = format!("<?php {text}");
    let lexed = lex(&prefixed, LexOptions::default());
    let tokens = lexed.tokens();
    let mut p = Parser::new(&prefixed, tokens);
    let m = p.start();
    grammar::expr(&mut p);
    while !p.at_eof() {
        p.error_and_bump("unexpected token after the expression");
    }
    m.complete(&mut p, PhpNodeKind::SourceFile);
    let (events, mut parse_errors) = p.finish();
    let green = Sink::new(&prefixed, tokens, events).build(&mut parse_errors);
    PhpParse::new(green, parse_errors, Arc::new(lexed))
}

pub(crate) fn sort_errors(errors: &mut Vec<Diagnostic>) {
    errors.sort_by_key(|d| (d.range.start(), d.range.end()));
    errors.dedup();
}

/// Re-parses one braced list for incremental re-parsing: `tokens` run from
/// its `{` to its `}` (both included, with the trivia between them) and are
/// parsed as `list` with the loop the full parse uses. Returns the children
/// of the list node (as a node of `kind`), the parser errors (absolute
/// positions) and the nesting budget used, or `None` when the statements did
/// not stop exactly at the final `}`.
pub(crate) fn parse_statement_run(
    text: &str,
    tokens: &[PhpToken],
    list: StatementList,
    kind: PhpNodeKind,
) -> Option<(GreenNode, Vec<Diagnostic>, u32)> {
    let mut p = Parser::new(text, tokens);
    let m = p.start();
    grammar::statement_run(&mut p, list);
    if !p.at(PhpTokenKind::RBrace) || p.pos + 1 != p.sig.len() {
        return None;
    }
    p.bump(PhpTokenKind::RBrace);
    let max_depth = p.max_depth;
    m.complete(&mut p, kind);
    let (events, mut errors) = p.finish();
    let green = Sink::new(text, tokens, events).build(&mut errors);
    Some((green, errors, max_depth))
}

/// Parse a bounded file-level run with the exact source-file loop. Token
/// ranges remain absolute; the sink only emits the supplied tokens. Callers
/// must prove both boundaries with unchanged guard statements.
pub(crate) fn parse_file_run(text: &str, tokens: &[PhpToken]) -> (GreenNode, Vec<Diagnostic>, u32) {
    let mut p = Parser::new(text, tokens);
    grammar::source_file(&mut p);
    let max_depth = p.max_depth;
    let (events, mut errors) = p.finish();
    let green = Sink::new(text, tokens, events).build(&mut errors);
    (green, errors, max_depth)
}

// ---------------------------------------------------------------------------
// Token sets

/// A set of token kinds (the PHP token set has fewer than 256 kinds).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct TokenSet([u128; 2]);

impl TokenSet {
    pub(crate) const fn new(kinds: &[PhpTokenKind]) -> TokenSet {
        let mut bits = [0u128; 2];
        let mut i = 0;
        while i < kinds.len() {
            let k = kinds[i] as usize;
            bits[k / 128] |= 1u128 << (k % 128);
            i += 1;
        }
        TokenSet(bits)
    }

    pub(crate) const fn union(self, other: TokenSet) -> TokenSet {
        TokenSet([self.0[0] | other.0[0], self.0[1] | other.0[1]])
    }

    pub(crate) fn contains(&self, kind: PhpTokenKind) -> bool {
        let k = kind as usize;
        k < 256 && self.0[k / 128] & (1u128 << (k % 128)) != 0
    }
}

// ---------------------------------------------------------------------------
// Events & markers

#[derive(Debug, Clone, Copy)]
enum Event {
    Start {
        kind: Option<PhpNodeKind>,
        forward_parent: Option<u32>,
    },
    Finish,
    Token,
}

#[must_use = "a marker must be completed or abandoned"]
pub(crate) struct Marker {
    pos: u32,
}

impl Marker {
    pub(crate) fn complete(self, p: &mut Parser<'_>, kind: PhpNodeKind) -> CompletedMarker {
        match &mut p.events[self.pos as usize] {
            Event::Start { kind: slot, .. } => *slot = Some(kind),
            _ => unreachable!(),
        }
        p.events.push(Event::Finish);
        CompletedMarker {
            pos: self.pos,
            kind,
        }
    }

    pub(crate) fn abandon(self, p: &mut Parser<'_>) {
        if self.pos as usize == p.events.len() - 1 {
            if let Some(Event::Start {
                kind: None,
                forward_parent: None,
            }) = p.events.pop()
            {
                return;
            }
            unreachable!()
        }
        // Otherwise the start stays as a tombstone that the sink skips.
    }
}

#[derive(Copy, Clone, Debug)]
pub(crate) struct CompletedMarker {
    pos: u32,
    kind: PhpNodeKind,
}

impl CompletedMarker {
    /// Starts a node *before* this completed one, which becomes its first child.
    pub(crate) fn precede(self, p: &mut Parser<'_>) -> Marker {
        let new = p.start();
        if let Event::Start { forward_parent, .. } = &mut p.events[self.pos as usize] {
            *forward_parent = Some(new.pos - self.pos);
        }
        new
    }

    pub(crate) fn kind(&self) -> PhpNodeKind {
        self.kind
    }
}

// ---------------------------------------------------------------------------
// Parser

pub(crate) struct Parser<'a> {
    text: &'a str,
    tokens: &'a [PhpToken],
    /// Indices of the significant (non-trivia) tokens.
    sig: Vec<usize>,
    pos: usize,
    events: Vec<Event>,
    errors: Vec<Diagnostic>,
    stall_pos: usize,
    stall_steps: u32,
    /// Nesting budget in use (see [`Parser::enter`]).
    depth: u32,
    /// Highest `depth` reached.
    max_depth: u32,
}

/// Consecutive [`Parser::step`] calls at one token that mean a loop is stuck.
/// Nested list loops that all end at the same token call `step` there once
/// each, so the limit stays far above the nesting budget.
const STALL_LIMIT: u32 = 100_000;

/// Budget for the nesting of recursive grammar rules (about 100–200 bytes of
/// stack per unit). PHP itself stops much earlier on deep nesting; deeper
/// input gets a diagnostic instead of overflowing the stack.
pub(crate) const MAX_DEPTH: u32 = 3_000;

impl<'a> Parser<'a> {
    fn new(text: &'a str, tokens: &'a [PhpToken]) -> Self {
        let sig = tokens
            .iter()
            .enumerate()
            .filter(|(_, t)| !is_trivia(t.kind))
            .map(|(i, _)| i)
            .collect();
        Parser {
            text,
            tokens,
            sig,
            pos: 0,
            events: Vec::with_capacity(tokens.len() * 2),
            errors: Vec::new(),
            stall_pos: usize::MAX,
            stall_steps: 0,
            depth: 0,
            max_depth: 0,
        }
    }

    fn finish(self) -> (Vec<Event>, Vec<Diagnostic>) {
        (self.events, self.errors)
    }

    // ----- lookahead ------------------------------------------------------

    fn token(&self, n: usize) -> Option<&PhpToken> {
        self.sig.get(self.pos + n).map(|&i| &self.tokens[i])
    }

    /// Kind of the n-th upcoming significant token (`None` at the end).
    pub(crate) fn nth(&self, n: usize) -> Option<PhpTokenKind> {
        self.token(n).map(|t| t.kind)
    }

    pub(crate) fn current(&self) -> Option<PhpTokenKind> {
        self.nth(0)
    }

    pub(crate) fn at(&self, kind: PhpTokenKind) -> bool {
        self.current() == Some(kind)
    }

    pub(crate) fn nth_at(&self, n: usize, kind: PhpTokenKind) -> bool {
        self.nth(n) == Some(kind)
    }

    pub(crate) fn at_ts(&self, set: TokenSet) -> bool {
        self.current().is_some_and(|k| set.contains(k))
    }

    pub(crate) fn at_eof(&self) -> bool {
        self.pos >= self.sig.len()
    }

    /// Text of the n-th upcoming significant token.
    pub(crate) fn nth_text(&self, n: usize) -> &'a str {
        self.token(n).map(|t| &self.text[t.range]).unwrap_or("")
    }

    pub(crate) fn current_range(&self) -> TextRange {
        self.token(0)
            .map(|t| t.range)
            .unwrap_or_else(|| TextRange::empty(TextSize::new(self.text.len() as u32)))
    }

    /// End offset of the previously consumed significant token.
    pub(crate) fn prev_end(&self) -> TextSize {
        if self.pos == 0 {
            return TextSize::new(0);
        }
        self.tokens[self.sig[self.pos - 1]].range.end()
    }

    /// Whether trivia separates the previous token from the current one.
    pub(crate) fn has_trivia_before_current(&self) -> bool {
        self.pos > 0
            && self.pos < self.sig.len()
            && self.sig[self.pos] != self.sig[self.pos - 1] + 1
    }

    // ----- consuming --------------------------------------------------------

    pub(crate) fn start(&mut self) -> Marker {
        let pos = self.events.len() as u32;
        self.events.push(Event::Start {
            kind: None,
            forward_parent: None,
        });
        Marker { pos }
    }

    pub(crate) fn bump_any(&mut self) {
        if self.pos < self.sig.len() {
            self.pos += 1;
            self.events.push(Event::Token);
        }
    }

    pub(crate) fn bump(&mut self, kind: PhpTokenKind) {
        debug_assert!(self.at(kind), "expected {kind:?}, at {:?}", self.current());
        self.bump_any();
    }

    pub(crate) fn eat(&mut self, kind: PhpTokenKind) -> bool {
        if self.at(kind) {
            self.bump_any();
            true
        } else {
            false
        }
    }

    /// Consumes `kind` or reports "expected …".
    pub(crate) fn expect(&mut self, kind: PhpTokenKind) -> bool {
        if self.eat(kind) {
            return true;
        }
        self.error_expected(&describe(kind));
        false
    }

    /// Reports `expected <what>` at the current token (or the end of the
    /// previous one when the current token starts a new line).
    pub(crate) fn error_expected(&mut self, what: &str) {
        let found = self.found();
        self.push_error_at_prev(format!("expected {what}, found {found}"));
    }

    /// Describes the current token for messages.
    pub(crate) fn found(&self) -> String {
        match self.current() {
            None => "end of file".into(),
            Some(PhpTokenKind::InlineHtml) => "inline HTML".into(),
            Some(PhpTokenKind::CloseTag) => "'?>'".into(),
            Some(PhpTokenKind::Variable) => format!("variable '{}'", self.nth_text(0)),
            Some(PhpTokenKind::ConstantEncapsedString) => "string literal".into(),
            Some(_) => {
                let text = self.nth_text(0);
                let short: String = text.chars().take(30).collect();
                format!("'{short}'")
            }
        }
    }

    /// Records an error at the current token without consuming it.
    pub(crate) fn push_error(&mut self, msg: impl Into<String>) {
        let range = self.current_range();
        self.push_error_range(range, msg);
    }

    /// Records an error just after the previous token: a missing `;` is
    /// reported where it belongs, not at the start of the next line.
    pub(crate) fn push_error_at_prev(&mut self, msg: impl Into<String>) {
        let range = if self.pos > 0 {
            TextRange::empty(self.prev_end())
        } else {
            self.current_range()
        };
        self.push_error_range(range, msg);
    }

    fn push_error_range(&mut self, range: TextRange, msg: impl Into<String>) {
        if self
            .errors
            .last()
            .is_some_and(|e| e.range.start() == range.start())
        {
            return;
        }
        self.errors.push(Diagnostic::error(range, "syntax", msg));
    }

    /// Reports an error and wraps the current token in an `Error` node.
    pub(crate) fn error_and_bump(&mut self, msg: impl Into<String>) {
        self.push_error(msg);
        if !self.at_eof() {
            let m = self.start();
            self.bump_any();
            m.complete(self, PhpNodeKind::Error);
        }
    }

    /// Called at the head of grammar loops: a loop that makes no progress
    /// (a parser bug) has its current token skipped as an error.
    pub(crate) fn step(&mut self) {
        if self.pos != self.stall_pos {
            self.stall_pos = self.pos;
            self.stall_steps = 0;
            return;
        }
        self.stall_steps += 1;
        if self.stall_steps > STALL_LIMIT && !self.at_eof() {
            self.stall_steps = 0;
            self.error_and_bump("internal error: the parser made no progress here");
        }
    }

    /// Enters a recursive rule; `false` (with an error) when nested too deeply.
    pub(crate) fn enter(&mut self) -> bool {
        if self.depth >= MAX_DEPTH {
            self.push_error("too many nested expressions or blocks");
            return false;
        }
        self.depth += 1;
        self.max_depth = self.max_depth.max(self.depth);
        true
    }

    pub(crate) fn leave(&mut self) {
        self.depth -= 1;
    }
}

/// How messages name a token kind: `';'`, `'function'`, `identifier`, …
pub(crate) fn describe(kind: PhpTokenKind) -> String {
    use PhpTokenKind as K;
    match kind {
        K::String => "identifier".into(),
        K::Variable => "variable".into(),
        K::ConstantEncapsedString => "string".into(),
        K::LNumber => "integer".into(),
        K::DNumber => "number".into(),
        K::InlineHtml => "inline HTML".into(),
        K::CloseTag => "'?>'".into(),
        K::DoubleArrow => "'=>'".into(),
        K::DoubleColon => "'::'".into(),
        K::ObjectOperator => "'->'".into(),
        K::NullsafeObjectOperator => "'?->'".into(),
        K::Ellipsis => "'...'".into(),
        K::NsSeparator => "'\\'".into(),
        K::Attribute => "'#['".into(),
        K::AmpersandFollowedByVarOrVararg | K::AmpersandNotFollowedByVarOrVararg => "'&'".into(),
        _ => {
            let name = kind.php_name();
            match name.strip_prefix("T_") {
                Some(rest) if kind.is_keyword() => format!("'{}'", rest.to_ascii_lowercase()),
                Some(rest) => rest.to_ascii_lowercase().replace('_', " "),
                None => format!("'{name}'"),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Green tree builder (as in `crate::parser`: interning with cached hashes)

type GreenElement = NodeOrToken<GreenNode, GreenToken>;

#[derive(Default)]
struct TreeBuilder<'t> {
    parents: Vec<(PhpSyntaxKind, usize)>,
    children: Vec<(u64, GreenElement)>,
    tokens: FxHashMap<(PhpSyntaxKind, &'t str), (u64, GreenToken)>,
    nodes: FxHashMap<u64, Vec<GreenNode>>,
}

impl<'t> TreeBuilder<'t> {
    fn token(&mut self, kind: PhpSyntaxKind, text: &'t str) {
        let (hash, token) = self
            .tokens
            .entry((kind, text))
            .or_insert_with(|| {
                let mut h = FxHasher::default();
                (kind, text).hash(&mut h);
                (h.finish() | 1, GreenToken::new(kind.into(), text))
            })
            .clone();
        self.children.push((hash, NodeOrToken::Token(token)));
    }

    fn start_node(&mut self, kind: PhpSyntaxKind) {
        self.parents.push((kind, self.children.len()));
    }

    fn finish_node(&mut self) {
        let (kind, first) = self.parents.pop().expect("finish_node without start_node");
        let children = &self.children[first..];
        let hash = if children.len() <= 3 && children.iter().all(|(h, _)| *h != 0) {
            let mut h = FxHasher::default();
            kind.hash(&mut h);
            for (child, _) in children {
                child.hash(&mut h);
            }
            h.finish() | 1
        } else {
            0
        };
        let node = if hash == 0 {
            GreenNode::new(kind.into(), self.children.drain(first..).map(|(_, e)| e))
        } else {
            let bucket = self.nodes.entry(hash).or_default();
            match bucket
                .iter()
                .find(|n| n.kind() == kind.into() && same_children(n, &self.children[first..]))
            {
                Some(n) => {
                    let n = n.clone();
                    self.children.truncate(first);
                    n
                }
                None => {
                    let n =
                        GreenNode::new(kind.into(), self.children.drain(first..).map(|(_, e)| e));
                    bucket.push(n.clone());
                    n
                }
            }
        };
        self.children.push((hash, NodeOrToken::Node(node)));
    }

    fn finish(mut self) -> GreenNode {
        assert!(self.parents.is_empty(), "unfinished nodes");
        match self.children.pop() {
            Some((_, NodeOrToken::Node(root))) if self.children.is_empty() => root,
            _ => panic!("the tree must have exactly one root node"),
        }
    }
}

fn same_children(node: &GreenNodeData, children: &[(u64, GreenElement)]) -> bool {
    node.children().len() == children.len()
        && node
            .children()
            .zip(children)
            .all(|(a, (_, b))| match (a, b) {
                (NodeOrToken::Node(a), NodeOrToken::Node(b)) => std::ptr::eq(a, &**b),
                (NodeOrToken::Token(a), NodeOrToken::Token(b)) => std::ptr::eq(a, &**b),
                _ => false,
            })
}

// ---------------------------------------------------------------------------
// Sink: events → green tree

/// Depth limit of the tree (rowan drops and walks recurse per level): deeper
/// nodes are flattened into the node at the limit (still lossless).
pub(crate) const MAX_TREE_DEPTH: usize = 12_000;

struct Sink<'a> {
    text: &'a str,
    tokens: &'a [PhpToken],
    token_pos: usize,
    events: Vec<Event>,
    builder: TreeBuilder<'a>,
}

impl<'a> Sink<'a> {
    fn new(text: &'a str, tokens: &'a [PhpToken], events: Vec<Event>) -> Self {
        Sink {
            text,
            tokens,
            token_pos: 0,
            events,
            builder: TreeBuilder::default(),
        }
    }

    fn build(mut self, errors: &mut Vec<Diagnostic>) -> GreenNode {
        let mut forward: Vec<PhpNodeKind> = Vec::new();
        let mut depth = 0usize;
        let mut opened: Vec<bool> = Vec::new();
        let mut flattened_at: Option<TextRange> = None;
        let mut events = std::mem::take(&mut self.events);
        let last = events.len().saturating_sub(1);
        for i in 0..events.len() {
            let ev = std::mem::replace(
                &mut events[i],
                Event::Start {
                    kind: None,
                    forward_parent: None,
                },
            );
            match ev {
                Event::Start {
                    kind: None,
                    forward_parent: None,
                } => {}
                Event::Start {
                    kind,
                    forward_parent,
                } => {
                    if let Some(kind) = kind {
                        forward.push(kind);
                    }
                    let mut idx = i;
                    let mut fp = forward_parent;
                    while let Some(fwd) = fp {
                        idx += fwd as usize;
                        let next = std::mem::replace(
                            &mut events[idx],
                            Event::Start {
                                kind: None,
                                forward_parent: None,
                            },
                        );
                        fp = match next {
                            Event::Start {
                                kind,
                                forward_parent,
                            } => {
                                if let Some(kind) = kind {
                                    forward.push(kind);
                                }
                                forward_parent
                            }
                            _ => unreachable!(),
                        };
                    }
                    // Leading trivia belongs to the parent (the root has none).
                    if depth > 0 {
                        self.eat_trivia();
                    }
                    for kind in forward.drain(..).rev() {
                        if depth < MAX_TREE_DEPTH {
                            self.builder.start_node(kind.into());
                            depth += 1;
                            opened.push(true);
                        } else {
                            let here = self.tokens.get(self.token_pos).map_or_else(
                                || TextRange::empty(TextSize::new(self.text.len() as u32)),
                                |t| t.range,
                            );
                            flattened_at.get_or_insert(here);
                            opened.push(false);
                        }
                    }
                }
                Event::Finish => {
                    if i == last {
                        while self.token_pos < self.tokens.len() {
                            self.push_token();
                        }
                    }
                    if opened.pop().expect("every Finish has a Start") {
                        self.builder.finish_node();
                        depth -= 1;
                    }
                }
                Event::Token => {
                    self.eat_trivia();
                    self.push_token();
                }
            }
        }
        debug_assert_eq!(self.token_pos, self.tokens.len(), "all tokens consumed");
        if let Some(range) = flattened_at {
            errors.push(Diagnostic::error(
                range,
                "syntax",
                "too many nested expressions or blocks",
            ));
        }
        self.builder.finish()
    }

    fn eat_trivia(&mut self) {
        while self
            .tokens
            .get(self.token_pos)
            .is_some_and(|t| is_trivia(t.kind))
        {
            self.push_token();
        }
    }

    fn push_token(&mut self) {
        let t = self.tokens[self.token_pos];
        self.builder.token(t.kind.into(), &self.text[t.range]);
        self.token_pos += 1;
    }
}

/// Debug rendering of a PHP tree (tests): one node/token per line, trivia
/// omitted.
pub fn debug_tree(node: &PhpSyntaxNode) -> String {
    let mut out = String::new();
    for event in node.preorder_with_tokens() {
        match event {
            rowan::WalkEvent::Enter(NodeOrToken::Node(n)) => {
                let depth = n.ancestors().count() - 1;
                out.push_str(&format!(
                    "{}{:?}@{:?}\n",
                    "  ".repeat(depth),
                    n.kind(),
                    n.text_range()
                ));
            }
            rowan::WalkEvent::Enter(NodeOrToken::Token(t)) if !t.kind().is_trivia() => {
                let depth = t.parent_ancestors().count();
                out.push_str(&format!(
                    "{}{:?}@{:?} {:?}\n",
                    "  ".repeat(depth),
                    t.kind(),
                    t.text_range(),
                    t.text()
                ));
            }
            _ => {}
        }
    }
    out
}

/// Compact S-expression rendering without ranges or trivia (assertions).
pub fn sexp(node: &PhpSyntaxNode) -> String {
    fn go(el: NodeOrToken<PhpSyntaxNode, super::syntax_kind::PhpSyntaxToken>, out: &mut String) {
        match el {
            NodeOrToken::Node(n) => {
                out.push('(');
                out.push_str(n.kind().node().map_or("?", PhpNodeKind::name));
                for c in n.children_with_tokens() {
                    if c.as_token().is_some_and(|t| t.kind().is_trivia()) {
                        continue;
                    }
                    out.push(' ');
                    go(c, out);
                }
                out.push(')');
            }
            NodeOrToken::Token(t) => out.push_str(t.text()),
        }
    }
    let mut s = String::new();
    go(NodeOrToken::Node(node.clone()), &mut s);
    s
}
