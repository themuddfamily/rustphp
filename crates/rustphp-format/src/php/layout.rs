//! The PHP layout engine: rewrites the whitespace between the tokens of the
//! lossless CST (line breaks, blank lines, indentation, spaces) according to
//! the PHP code style ([`PhpStyle`]). Tokens themselves are kept, except for
//! the opt-in code conversions (keyword / constant case, short arrays,
//! trailing commas), so the syntax tree of the result equals the input's
//! modulo whitespace; the existing line breaks inside statements are kept
//! (`KEEP_LINE_BREAKS`), statement and block structure is normalized.
//!
//! Files mixing PHP and HTML are formatted conservatively: line structure
//! stays as written; PHP indentation is relative to each opening-tag line.
//! Raw HTML and tag placement stay outside the PHP whitespace layout.

use std::collections::{HashMap, HashSet};

use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

#[path = "alignment.rs"]
mod alignment;
#[path = "attribute_match.rs"]
mod attribute_match;
#[path = "chains.rs"]
mod chains;
#[path = "list_fill.rs"]
mod list_fill;
#[path = "whitespace.rs"]
mod whitespace;

/// One non-whitespace token with the whitespace before it.
struct Item {
    token: PhpSyntaxToken,
    kind: T,
    /// Whitespace before the token (original).
    gap: TextRange,
    gap_text: String,
    /// Inside a string / heredoc / backticks: spacing is content.
    in_string: bool,
}

struct Ctx {
    /// Item index of the opening bracket (or pseudo opener).
    opener: usize,
    hanging: bool,
}

pub(crate) struct Layout<'a> {
    style: &'a PhpStyle,
    text: &'a str,
    range: Option<TextRange>,
    items: Vec<Item>,
    /// Item index by token start offset.
    index: HashMap<TextSize, usize>,
    /// Output: (gap range, new gap) and per-item replacement text.
    pub(crate) gaps: Vec<String>,
    pub(crate) replace: Vec<Option<String>>,
    /// Indent (columns) of the output line each item is on.
    line_indent: Vec<usize>,
    /// Openers of argument / parameter / array lists placed one item per
    /// line (chop down), decided by an earlier pass.
    pub(crate) chop: HashSet<usize>,
    /// Item indexes whose preceding gap wraps a normal-mode list at a comma.
    pub(crate) fill: HashSet<usize>,
    /// Safe normal-list boundaries joined when KEEP_LINE_BREAKS is disabled.
    pub(crate) list_join: HashSet<usize>,
    /// Target columns for array arrows and consecutive assignment operators.
    pub(crate) align: HashMap<usize, usize>,
    /// Chain gaps forced onto a line at the given visual column.
    pub(crate) chains: HashMap<usize, usize>,
    /// Visual indentation for wrapped attributes and match arms.
    pub(crate) special_wrap: HashMap<usize, usize>,
    /// The closing bracket of each opening bracket.
    partner: Vec<Option<usize>>,
    /// Output column each item starts at.
    column: Vec<usize>,
    stack: Vec<Ctx>,
    conservative: bool,
    /// Physical baseline for PHP code in each island (opening-tag line indent
    /// plus the optional PHP-tags indent). Scope owners may be in older islands.
    tag_base: Vec<usize>,
    active_item: usize,
    /// Comment-delimited spans whose tokens and preceding trivia stay verbatim.
    disabled: Vec<bool>,
    indent_unit: usize,
    continuation: usize,
    tabs: bool,
    tab_size: usize,
    /// Items whose text gets a trailing comma appended.
    pub(crate) append_comma: Vec<bool>,
    /// Whether a safe `else if` / `elseif` rewrite was selected.
    pub(crate) branch_changed: bool,
    pub(crate) doc_changed: bool,
}

/// A keyword token used as a name (`Foo::CLASS_CONST`, `->list()`,
/// `function match()`, `case ARRAY`): never re-cased, spaced like a name.
pub(crate) fn keyword_is_name(token: &PhpSyntaxToken) -> bool {
    if matches!(parent_kind(token), Some(N::Identifier | N::Name)) {
        return true;
    }
    let mut prev = token.prev_token();
    while let Some(t) = prev.clone() {
        if t.kind().is_trivia() || t.kind() == T::Whitespace {
            prev = t.prev_token();
        } else {
            break;
        }
    }
    prev.is_some_and(|t| {
        matches!(
            t.kind().token(),
            Some(
                T::ObjectOperator
                    | T::NullsafeObjectOperator
                    | T::DoubleColon
                    | T::Function
                    | T::Const
            )
        )
    }) && !matches!(token.kind().token(), Some(T::Class))
}

/// The first non-trivia token of a node.
fn first_sig(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    let range = node.text_range();
    let mut token = node.first_token();
    while let Some(t) = token {
        if t.text_range().start() >= range.end() {
            return None;
        }
        if !t.kind().is_trivia() {
            return Some(t);
        }
        token = t.next_token();
    }
    None
}

/// The last non-trivia token of a node.
fn last_sig(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    let range = node.text_range();
    let mut token = node.last_token();
    while let Some(t) = token {
        if t.text_range().end() <= range.start() {
            return None;
        }
        if !t.kind().is_trivia() {
            return Some(t);
        }
        token = t.prev_token();
    }
    None
}

fn parent_kind(token: &PhpSyntaxToken) -> Option<N> {
    token.parent().and_then(|p| p.kind().node())
}

fn node_kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

pub(crate) fn combinable_else_if(root: &PhpSyntaxNode, text: &str) -> Vec<(TextRange, TextRange)> {
    let tokens: Vec<_> = root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| !token.kind().is_trivia())
        .collect();
    tokens
        .windows(2)
        .filter_map(|pair| {
            let (else_token, if_token) = (&pair[0], &pair[1]);
            if else_token.kind().token() != Some(T::Else) || if_token.kind().token() != Some(T::If)
            {
                return None;
            }
            let else_clause = else_token
                .parent()
                .filter(|node| node_kind(node) == Some(N::ElseClause))?;
            let inner = if_token
                .parent()
                .filter(|node| node_kind(node) == Some(N::IfStmt))?;
            if inner.parent().as_ref() != Some(&else_clause)
                || else_clause.children_with_tokens().any(|element| {
                    element
                        .as_token()
                        .is_some_and(|t| t.kind().token() == Some(T::Colon))
                })
                || inner.children_with_tokens().any(|element| {
                    element
                        .as_token()
                        .is_some_and(|t| t.kind().token() == Some(T::EndIf))
                })
            {
                return None;
            }
            let gap = &text[usize::from(else_token.text_range().end())
                ..usize::from(if_token.text_range().start())];
            (gap.chars().all(char::is_whitespace) && !gap.contains('\n'))
                .then_some((else_token.text_range(), if_token.text_range()))
        })
        .collect()
}

fn is_statement(kind: N) -> bool {
    matches!(
        kind,
        N::ExprStmt
            | N::EchoStmt
            | N::NamespaceDecl
            | N::UseDecl
            | N::ConstDecl
            | N::FunctionDecl
            | N::ClassDecl
            | N::InterfaceDecl
            | N::TraitDecl
            | N::EnumDecl
            | N::MethodDecl
            | N::PropertyDecl
            | N::ClassConstDecl
            | N::EnumCase
            | N::TraitUse
            | N::IfStmt
            | N::WhileStmt
            | N::DoWhileStmt
            | N::ForStmt
            | N::ForeachStmt
            | N::SwitchStmt
            | N::BreakStmt
            | N::ContinueStmt
            | N::ReturnStmt
            | N::GlobalStmt
            | N::StaticVarStmt
            | N::UnsetStmt
            | N::DeclareStmt
            | N::TryStmt
            | N::GotoStmt
            | N::LabelStmt
            | N::HaltCompilerStmt
            | N::EmptyStmt
            | N::CaseClause
            | N::InlineHtml
    )
}

/// Brackets the layout tracks (outside strings).
fn opens(kind: T) -> bool {
    matches!(kind, T::LBrace | T::LParen | T::LBracket | T::Attribute)
}

fn closes(kind: T) -> bool {
    matches!(kind, T::RBrace | T::RParen | T::RBracket)
}

/// Block-like brace containers (statements inside, one per line).
fn block_container(token: &PhpSyntaxToken) -> Option<N> {
    if !matches!(token.kind().token(), Some(T::LBrace | T::RBrace)) {
        return None;
    }
    let parent = parent_kind(token)?;
    matches!(
        parent,
        N::Block | N::MemberList | N::CaseList | N::TraitAdaptationList | N::PropertyHookList
    )
    .then_some(parent)
}

impl<'a> Layout<'a> {
    pub(crate) fn new(
        root: &PhpSyntaxNode,
        text: &'a str,
        style: &'a PhpStyle,
        range: Option<TextRange>,
    ) -> Self {
        let mut items = Vec::new();
        let mut pending_ws = String::new();
        let mut gap_start = TextSize::from(0);
        let mut conservative = false;
        let mut disabled = Vec::new();
        let mut formatter_off = false;
        for element in root.descendants_with_tokens() {
            let Some(token) = element.into_token() else {
                continue;
            };
            let kind = token.kind().token().unwrap_or(T::BadCharacter);
            if kind == T::Whitespace {
                if pending_ws.is_empty() {
                    gap_start = token.text_range().start();
                }
                pending_ws.push_str(token.text());
                continue;
            }
            if matches!(kind, T::InlineHtml | T::CloseTag | T::OpenTagWithEcho) {
                conservative = true;
            }
            let start = token.text_range().start();
            let gap = if pending_ws.is_empty() {
                TextRange::empty(start)
            } else {
                TextRange::new(gap_start, start)
            };
            let in_string = token.parent_ancestors().any(|n| {
                matches!(
                    node_kind(&n),
                    Some(N::InterpolatedString | N::Heredoc | N::ShellExec)
                ) && n.first_token().as_ref() != Some(&token)
            });
            let comment = matches!(kind, T::Comment | T::DocComment) && !in_string;
            if comment && !formatter_off && token.text().contains("@formatter:off") {
                formatter_off = true;
            }
            disabled.push(formatter_off);
            if comment && formatter_off && token.text().contains("@formatter:on") {
                formatter_off = false;
            }
            items.push(Item {
                token,
                kind,
                gap,
                gap_text: std::mem::take(&mut pending_ws),
                in_string,
            });
        }
        // A file that is one `<?php` block (no later HTML) is not conservative.
        let index = items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.token.text_range().start(), i))
            .collect();
        let n = items.len();
        let mut partner = vec![None; n];
        let mut open_stack = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if item.in_string {
                continue;
            }
            if opens(item.kind) {
                open_stack.push(i);
            } else if closes(item.kind) {
                if let Some(open) = open_stack.pop() {
                    partner[open] = Some(i);
                }
            }
        }
        let tabs = style.flag("USE_TAB_CHARACTER");
        let tab_size = style.number("TAB_SIZE").max(1);
        let indent_unit = style.number("INDENT_SIZE").max(1);
        let mut tag_base = Vec::with_capacity(n);
        let mut base = 0;
        for item in &items {
            if matches!(item.kind, T::OpenTag | T::OpenTagWithEcho) && !item.in_string {
                let offset = usize::from(item.token.text_range().start());
                let line = text[..offset].rfind('\n').map_or(0, |i| i + 1);
                // Inline HTML remains verbatim. Its content columns are not
                // indentation, so an inline tag uses its host line's indent.
                base = 0;
                for c in text[line..offset]
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                {
                    base += if c == '\t' {
                        tab_size - base % tab_size
                    } else {
                        1
                    };
                }
                if style.flag("INDENT_CODE_IN_PHP_TAGS") {
                    base += indent_unit;
                }
            }
            tag_base.push(base);
        }
        Layout {
            style,
            text,
            range,
            items,
            index,
            gaps: vec![String::new(); n],
            replace: vec![None; n],
            line_indent: vec![0; n],
            column: vec![0; n],
            partner,
            chop: HashSet::new(),
            fill: HashSet::new(),
            align: HashMap::new(),
            stack: Vec::new(),
            conservative,
            tag_base,
            active_item: 0,
            disabled,
            indent_unit: style.number("INDENT_SIZE").max(1),
            continuation: style.number("CONTINUATION_INDENT_SIZE"),
            tabs,
            tab_size: style.number("TAB_SIZE").max(1),
            append_comma: vec![false; n],
            branch_changed: false,
            doc_changed: false,
            list_join: HashSet::new(),
            chains: HashMap::new(),
            special_wrap: HashMap::new(),
        }
    }

    /// The whitespace after the last token.
    pub(crate) fn trailing(&self) -> (TextRange, String) {
        let end = TextSize::of(self.text);
        let last_end = self
            .items
            .last()
            .map(|i| i.token.text_range().end())
            .unwrap_or_default();
        let range = TextRange::new(last_end, end);
        let original = &self.text[range];
        let new = if self.conservative
            || self.disabled.last().copied().unwrap_or(false)
            || self.items.last().is_some_and(|i| i.kind == T::InlineHtml)
        {
            original.to_string()
        } else if let Some(tag) = self.items.last().filter(|i| i.kind == T::OpenTag) {
            // A file that ends at its open tag gets exactly one line break; the
            // `<?php` token may already carry it (`"<?php\n"` stays unchanged).
            if tag.token.text().ends_with('\n') {
                String::new()
            } else {
                "\n".into()
            }
        } else if original.contains('\n') {
            "\n".into()
        } else {
            original.to_string()
        };
        (range, new)
    }

    pub(crate) fn item_gap(&self, i: usize) -> TextRange {
        self.items[i].gap
    }

    pub(crate) fn item_range(&self, i: usize) -> TextRange {
        self.items[i].token.text_range()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn is_disabled(&self, i: usize) -> bool {
        self.disabled[i]
    }

    pub(crate) fn is_inline_html(&self, i: usize) -> bool {
        self.items[i].kind == T::InlineHtml
    }

    pub(crate) fn is_doc_comment(&self, i: usize) -> bool {
        self.items[i].kind == T::DocComment
    }

    pub(crate) fn trailing_disabled(&self) -> bool {
        self.disabled.last().copied().unwrap_or(false)
    }

    /// The output column after item `i`.
    fn end_column(&self, i: usize) -> usize {
        let text = self.replace[i]
            .as_deref()
            .unwrap_or(self.items[i].token.text());
        let comma = usize::from(self.append_comma[i]);
        match text.rfind('\n') {
            Some(pos) => self.width(&text[pos + 1..]) + comma,
            None => self.column_after(self.column[i], text) + comma,
        }
    }

    fn is_comment(&self, i: usize) -> bool {
        matches!(self.items[i].kind, T::Comment | T::DocComment)
    }

    fn is_line_comment(&self, i: usize) -> bool {
        self.items[i].kind == T::Comment && !self.items[i].token.text().starts_with("/*")
    }

    fn prev_sig(&self, i: usize) -> Option<usize> {
        (0..i).rev().find(|&j| !self.is_comment(j))
    }

    fn next_sig(&self, i: usize) -> Option<usize> {
        (i..self.items.len()).find(|&j| !self.is_comment(j))
    }

    fn kind(&self, i: usize) -> T {
        self.items[i].kind
    }

    /// Runs the layout; fills `gaps`, `replace` and `append_comma`.
    pub(crate) fn run(&mut self) {
        self.conversions();
        for i in 0..self.items.len() {
            self.active_item = i;
            let gap = self.gap(i);
            self.column[i] = match gap.rfind('\n') {
                Some(pos) => self.width(&gap[pos + 1..]),
                None if i == 0 => self.width(&gap),
                None => self.column_after(self.end_column(i - 1), &gap),
            };
            self.gaps[i] = gap;
            if self.items[i].kind == T::StartHeredoc && !self.items[i].in_string {
                self.reindent_heredoc(i);
            }
            if self.items[i].kind == T::Comma {
                self.split_trait_use(i);
            }
            let item = &self.items[i];
            if item.in_string {
                continue;
            }
            let kind = item.kind;
            if closes(kind) && !self.stack.is_empty() {
                self.stack.pop();
            }
            if opens(kind) {
                self.stack.push(Ctx {
                    opener: i,
                    hanging: false,
                });
            }
        }
        self.phpdoc_separators();
    }

    /// INDENT_HEREDOC_BODY (PER-CS s10): a flexible heredoc/nowdoc (PHP 7.3+,
    /// closing marker already indented) gets its body and closing marker one
    /// indent level deeper than the line holding `<<<`. The closing marker's
    /// indentation is not part of the string value, so replacing that prefix
    /// on every body line keeps the value; anything irregular stays verbatim.
    fn reindent_heredoc(&mut self, start: usize) {
        if !self.style.flag("INDENT_HEREDOC_BODY") || self.conservative || self.disabled[start] {
            return;
        }
        let Some(node) = self.items[start]
            .token
            .parent()
            .filter(|node| node_kind(node) == Some(N::Heredoc))
        else {
            return;
        };
        if self
            .range
            .is_some_and(|range| !range.contains_range(node.text_range()))
            || node
                .descendants()
                .skip(1)
                .any(|inner| node_kind(&inner) == Some(N::Heredoc))
        {
            return;
        }
        let old = heredoc_closing_indent(&node);
        let Some(end) = node
            .last_token()
            .filter(|t| t.kind().token() == Some(T::EndHeredoc))
        else {
            return;
        };
        let old_prefix = &end.text()[..old];
        let tabs = old_prefix.starts_with('\t');
        if old == 0
            || old_prefix
                .chars()
                .any(|c| c != if tabs { '\t' } else { ' ' })
        {
            return;
        }
        let columns = self.line_indent[start] + self.indent_unit;
        let new_prefix = self.php_indentation(start, columns);
        // Replacements are re-terminated later with the file's line ending, which
        // must then be the body's own: the line endings are part of the value.
        let body = node.text().to_string();
        let foreign_endings = if self.text.contains("\r\n") {
            body.replace("\r\n", "").contains(['\r', '\n'])
        } else {
            body.contains('\r')
        };
        if new_prefix == old_prefix
            || (new_prefix.contains('\t') && new_prefix.contains(' '))
            || foreign_endings
        {
            return;
        }
        let mut updates = Vec::new();
        let mut previous_ends_line = true;
        for element in node.children_with_tokens().skip(1) {
            let (text, token) = match &element {
                rustphp_syntax::rowan::NodeOrToken::Token(token) => {
                    (token.text().to_string(), Some(token.clone()))
                }
                rustphp_syntax::rowan::NodeOrToken::Node(inner) => (inner.text().to_string(), None),
            };
            let kind = token.as_ref().and_then(|t| t.kind().token());
            let rewritable = matches!(kind, Some(T::EncapsedAndWhitespace | T::EndHeredoc));
            if !rewritable {
                // Interpolations neither start a line nor span lines.
                if previous_ends_line || text.contains('\n') {
                    return;
                }
                previous_ends_line = false;
                continue;
            }
            let token = token.expect("token");
            let Some(&item) = self.index.get(&token.text_range().start()) else {
                return;
            };
            if self.disabled[item] {
                return;
            }
            let Some(rewritten) =
                replace_line_prefixes(&text, old_prefix, &new_prefix, previous_ends_line)
            else {
                return;
            };
            previous_ends_line = text.ends_with('\n');
            updates.push((item, rewritten));
        }
        for (item, rewritten) in updates {
            if rewritten != self.items[item].token.text() {
                self.replace[item] = Some(rewritten);
            }
        }
    }

    /// TRAIT_USE_ONE_PER_STATEMENT (PSR-12/PER s4.2): `use A, B;` becomes
    /// one `use` statement per trait, each on its own line.
    fn split_trait_use(&mut self, comma: usize) {
        if !self.style.flag("TRAIT_USE_ONE_PER_STATEMENT")
            || self.disabled[comma]
            || comma + 1 >= self.items.len()
        {
            return;
        }
        let Some(statement) = self.items[comma]
            .token
            .parent()
            .filter(|list| node_kind(list) == Some(N::NameList))
            .and_then(|list| list.parent())
        else {
            return;
        };
        if plain_trait_use(&statement).is_none()
            || self
                .range
                .is_some_and(|range| !range.contains_range(statement.text_range()))
        {
            return;
        }
        let Some(keyword) = self.first_item(&statement) else {
            return;
        };
        if self.disabled[keyword..=comma + 1].contains(&true) {
            return;
        }
        let keyword_text = self.replace[keyword]
            .clone()
            .unwrap_or_else(|| self.items[keyword].token.text().to_string());
        let next = comma + 1;
        let name = self.replace[next]
            .clone()
            .unwrap_or_else(|| self.items[next].token.text().to_string());
        self.replace[comma] = Some(";".into());
        self.replace[next] = Some(format!("{keyword_text} {name}"));
        self.special_wrap.insert(next, self.line_indent[keyword]);
    }

    // ----- conversions ------------------------------------------------------

    /// `new Foo` → `new Foo()` (PSR-12/PER s4). Only a plain class name or
    /// variable gets parentheses; anonymous classes and dynamic references
    /// (`new $a->b`, `new (expr)`) stay as written.
    fn new_with_parentheses(&mut self) {
        for i in 0..self.items.len() {
            if self.items[i].kind != T::New || self.items[i].in_string || self.disabled[i] {
                continue;
            }
            let Some(new) = self.items[i]
                .token
                .parent()
                .filter(|node| node_kind(node) == Some(N::NewExpr))
            else {
                continue;
            };
            let mut children = new.children();
            let (Some(class), None) = (children.next(), children.next()) else {
                continue;
            };
            if !matches!(node_kind(&class), Some(N::Name | N::Variable)) {
                continue;
            }
            let Some(last) = last_sig(&class)
                .and_then(|token| self.index.get(&token.text_range().start()).copied())
            else {
                continue;
            };
            if self.disabled[last] || self.items[last].token.text().contains('\n') {
                continue;
            }
            let text = self.replace[last]
                .clone()
                .unwrap_or_else(|| self.items[last].token.text().to_string());
            self.replace[last] = Some(format!("{text}()"));
        }
    }

    fn conversions(&mut self) {
        let lower_bool = self.style.flag("LOWER_CASE_BOOLEAN_CONST");
        let upper_bool = self.style.flag("UPPER_CASE_BOOLEAN_CONST");
        let lower_null = self.style.flag("LOWER_CASE_NULL_CONST");
        let upper_null = self.style.flag("UPPER_CASE_NULL_CONST");
        let lower_keywords = self.style.flag("LOWER_CASE_KEYWORDS");
        let short_arrays = self.style.flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE");
        for i in 0..self.items.len() {
            let item = &self.items[i];
            if item.in_string || self.disabled[i] {
                continue;
            }
            let text = item.token.text();
            let lower = text.to_ascii_lowercase();
            let in_const_fetch = item
                .token
                .parent()
                .is_some_and(|p| node_kind(&p) == Some(N::Name))
                && item
                    .token
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| node_kind(&p) == Some(N::ConstFetch));
            if item.kind == T::String && in_const_fetch {
                let converted = match lower.as_str() {
                    "true" | "false" if upper_bool => Some(lower.to_ascii_uppercase()),
                    "true" | "false" if lower_bool => Some(lower.clone()),
                    "null" if upper_null => Some("NULL".to_string()),
                    "null" if lower_null => Some("null".to_string()),
                    _ => None,
                };
                if let Some(converted) = converted.filter(|c| c != text) {
                    self.replace[i] = Some(converted);
                }
            } else if lower_keywords
                && item.kind.is_keyword()
                && !keyword_is_name(&item.token)
                && !item.kind.is_magic_constant()
                && text != lower
                && !text.contains(char::is_whitespace)
            {
                self.replace[i] = Some(lower.clone());
            }
            if item.kind == T::Comment && !text.starts_with("/*") && text.trim_end() != text {
                self.replace[i] = Some(text.trim_end().to_string());
            }
            let item = &self.items[i];
            if short_arrays
                && item.kind == T::Array
                && parent_kind(&item.token) == Some(N::ArrayExpr)
            {
                // `array(` … `)` → `[` … `]`
                let open = i + 1;
                if open < self.items.len()
                    && self.items[open].kind == T::LParen
                    && !self.items[open].gap_text.contains('\n')
                {
                    if let Some(close) = self.partner[open] {
                        if self.disabled[open..=close].contains(&true) {
                            continue;
                        }
                        self.replace[i] = Some(String::new());
                        self.replace[open] = Some("[".into());
                        self.replace[close] = Some("]".into());
                    }
                }
            }
        }
        if self.style.flag("NEW_WITH_PARENTHESES") {
            self.new_with_parentheses();
        }
        if self.style.flag("CLASS_CONSTANT_VISIBILITY") {
            for i in 0..self.items.len() {
                if self.items[i].kind == T::Const
                    && !self.disabled[i]
                    && !self.items[i].in_string
                    && const_without_visibility(&self.items[i].token)
                {
                    let text = self.replace[i]
                        .clone()
                        .unwrap_or_else(|| self.items[i].token.text().to_string());
                    self.replace[i] = Some(format!("public {text}"));
                }
            }
        }
        if self.conservative {
            return;
        }
        match self.style.choice("ELSE_IF_STYLE").as_str() {
            "combine" => {
                let root = self
                    .items
                    .first()
                    .and_then(|item| item.token.parent_ancestors().last());
                if let Some(root) = root {
                    for (else_range, if_range) in combinable_else_if(&root, self.text) {
                        if !self.range.is_none_or(|range| {
                            range.start() <= else_range.start() && if_range.end() <= range.end()
                        }) {
                            continue;
                        }
                        let (Some(&else_i), Some(&if_i)) = (
                            self.index.get(&else_range.start()),
                            self.index.get(&if_range.start()),
                        ) else {
                            continue;
                        };
                        if self.disabled[else_i] || self.disabled[if_i] {
                            continue;
                        }
                        let left = self.replace[else_i]
                            .as_deref()
                            .unwrap_or(self.items[else_i].token.text());
                        let right = self.replace[if_i]
                            .as_deref()
                            .unwrap_or(self.items[if_i].token.text());
                        self.replace[else_i] = Some(format!("{left}{right}"));
                        self.replace[if_i] = Some(String::new());
                        self.branch_changed = true;
                    }
                }
            }
            "separate" => {
                for i in 0..self.items.len() {
                    if self.kind(i) != T::ElseIf || self.disabled[i] {
                        continue;
                    }
                    let token = &self.items[i].token;
                    let Some(clause) = token
                        .parent()
                        .filter(|node| node_kind(node) == Some(N::ElseIfClause))
                    else {
                        continue;
                    };
                    if clause.children_with_tokens().any(|element| {
                        element
                            .as_token()
                            .is_some_and(|t| t.kind().token() == Some(T::Colon))
                    }) || !self.range.is_none_or(|range| {
                        range.start() <= token.text_range().start()
                            && token.text_range().end() <= range.end()
                    }) {
                        continue;
                    }
                    let keyword = self.replace[i]
                        .as_deref()
                        .unwrap_or(token.text())
                        .to_string();
                    self.replace[i] = Some(format!("{} {}", &keyword[..4], &keyword[4..]));
                    self.branch_changed = true;
                }
            }
            _ => {}
        }
    }

    // ----- gaps -------------------------------------------------------------

    fn gap(&mut self, b: usize) -> String {
        let original = self.items[b].gap_text.clone();
        if b == 0 {
            return original;
        }
        let a = b - 1;
        if self.replace[b].as_deref() == Some("")
            && self.kind(a) == T::Else
            && self.kind(b) == T::If
        {
            self.line_indent[b] = self.line_indent[a];
            return String::new();
        }
        if self.disabled[b] {
            self.line_indent[b] = original
                .rsplit_once('\n')
                .map_or(self.line_indent[a], |(_, indent)| self.width(indent));
            return original;
        }
        // A removed `if` becomes part of `elseif`, which still follows the
        // configured control-keyword spacing before its condition.
        if self.replace[a].as_deref() == Some("") {
            if self.kind(a) == T::If && self.kind(b) == T::LParen {
                self.line_indent[b] = self.line_indent[a];
                return if self.flag("SPACE_BEFORE_IF_PARENTHESES") {
                    " ".into()
                } else {
                    String::new()
                };
            }
            // `array` converted to `[`: nothing between it and `(`, which
            // stays on the line of the removed keyword (its list's indent).
            self.line_indent[b] = self.line_indent[a];
            return String::new();
        }
        if self.items[b].in_string {
            self.line_indent[b] = self.line_indent[a];
            return original;
        }
        if matches!(
            self.kind(b),
            T::OpenTag | T::OpenTagWithEcho | T::CloseTag | T::InlineHtml
        ) || matches!(self.kind(a), T::CloseTag | T::InlineHtml)
        {
            self.line_indent[b] = self.tag_base[b];
            return original;
        }
        if matches!(self.kind(a), T::OpenTag | T::OpenTagWithEcho) {
            // The lexer includes at most one whitespace character/newline in
            // <?php itself. Short echo tags keep all following trivia in gap.
            let tag = self.items[a].token.text();
            let after_break = tag.ends_with('\n') || original.contains('\n');
            let indent = if self.keep_first_column_comment(b) {
                0
            } else {
                self.indent(b)
            };
            self.line_indent[b] = indent;
            let prefix = self.php_indentation(b, indent);
            if self.conservative {
                if !after_break {
                    return original;
                }
                self.realign_multiline_comment(b, indent);
                return format!("{}{prefix}", "\n".repeat(original.matches('\n').count()));
            }
            let n = original.matches('\n').count();
            let keep = self.style.number("KEEP_BLANK_LINES_IN_DECLARATIONS");
            let minimum = self.style.number("BLANK_LINES_AFTER_OPENING_TAG");
            if tag.ends_with('\n') {
                self.realign_multiline_comment(b, indent);
                return format!("{}{prefix}", "\n".repeat(n.min(keep).max(minimum)));
            }
            if n == 0
                && self.style.flag("NEW_LINE_AFTER_PHP_OPENING_TAG")
                && tag.trim_end().eq_ignore_ascii_case("<?php")
            {
                self.replace[a] = Some(tag.trim_end().to_string());
                self.realign_multiline_comment(b, indent);
                return format!("{}{prefix}", "\n".repeat(minimum + 1));
            }
            if n == 0 {
                return original;
            }
            self.realign_multiline_comment(b, indent);
            return format!("{}{prefix}", "\n".repeat(n.min(keep + 1).max(minimum + 1)));
        }
        let original_newlines = original.matches('\n').count();
        let newlines = if self.conservative {
            original_newlines
        } else {
            (if self.list_join.contains(&b) {
                0
            } else {
                self.newlines(a, b, original_newlines)
            })
            .max(usize::from(self.fill.contains(&b)))
            .max(usize::from(self.chains.contains_key(&b)))
            .max(usize::from(self.special_wrap.contains_key(&b)))
        };
        if newlines == 0 {
            self.line_indent[b] = self.line_indent[a];
            let space = self.align.get(&b).map_or_else(
                || self.space(a, b, &original),
                |&column| " ".repeat(column.saturating_sub(self.end_column(a)).max(1)),
            );
            return space;
        }
        // A trailing comma for multiline arrays.
        if matches!(self.kind(b), T::RBracket | T::RParen | T::RBrace) {
            self.maybe_trailing_comma(b);
        }
        if let Some(top) = self.stack.last_mut() {
            if top.opener == a {
                top.hanging = true;
            }
        }
        let indent = if self.keep_first_column_comment(b) {
            0
        } else {
            self.special_wrap
                .get(&b)
                .or_else(|| self.chains.get(&b))
                .copied()
                .unwrap_or_else(|| self.indent(b))
        };
        self.line_indent[b] = indent;
        self.realign_multiline_comment(b, indent);
        self.php_line_gap(a, b, newlines, indent)
    }

    /// A preserved first-column comment must not become a scope anchor for
    /// following PHP. Only the comment's own placement is exempt.
    fn keep_first_column_comment(&self, item: usize) -> bool {
        if !self.style.flag("KEEP_FIRST_COLUMN_COMMENT") || !self.is_comment(item) {
            return false;
        }
        let offset = usize::from(self.items[item].token.text_range().start());
        offset == 0 || self.text.as_bytes().get(offset - 1) == Some(&b'\n')
    }

    /// Rebase an existing lexical scope into the current PHP island. This
    /// keeps a cross-island if/function body from adding the tag indent twice.
    fn indent_of(&self, item: usize) -> usize {
        self.line_indent[item].saturating_sub(self.tag_base[item]) + self.tag_base[self.active_item]
    }

    fn php_indentation(&self, item: usize, columns: usize) -> String {
        self.indentation(columns, self.structural_columns(item) + self.tag_base[item])
    }

    fn php_line_gap(&self, previous: usize, next: usize, lines: usize, indent: usize) -> String {
        if self.tag_base[next] == 0 {
            return self.line_gap(previous, next, lines, indent);
        }
        // Preserve existing empty-line policy; adjust the PHP structural base
        // for Smart Tabs without changing the shared whitespace provider.
        let prefix = self.php_indentation(next, indent);
        if self.conservative || !self.style.flag("KEEP_INDENTS_ON_EMPTY_LINES") || lines < 2 {
            return format!("{}{prefix}", "\n".repeat(lines));
        }
        let blank_columns = indent.max(self.indent_of(previous));
        let blank = self.indentation(
            blank_columns,
            self.structural_columns(previous)
                .max(self.structural_columns(next))
                + self.tag_base[next],
        );
        let mut out = String::from("\n");
        for _ in 1..lines {
            out.push_str(&blank);
            out.push('\n');
        }
        out.push_str(&prefix);
        out
    }

    fn realign_multiline_comment(&mut self, item: usize, indent: usize) {
        if self.is_comment(item)
            && self.items[item].token.text().contains('\n')
            && !self.keep_first_column_comment(item)
            && self
                .range
                .is_none_or(|range| range.contains_range(self.items[item].token.text_range()))
        {
            self.realign_comment(item, indent);
        }
    }

    /// Whether the trailing-comma option of the list closed by `close` is on.
    fn gains_trailing_comma(&self, close: usize) -> bool {
        if !matches!(self.kind(close), T::RBracket | T::RParen | T::RBrace) {
            return false;
        }
        let option = match parent_kind(&self.items[close].token) {
            Some(N::ArrayExpr) => "COMMA_AFTER_LAST_ARRAY_ELEMENT",
            Some(N::ArgList) => "COMMA_AFTER_LAST_ARGUMENT",
            Some(N::ParamList) => "COMMA_AFTER_LAST_PARAMETER",
            Some(N::ClosureUseList) => "COMMA_AFTER_LAST_CLOSURE_USE_VAR",
            Some(N::MatchArmList) if self.kind(close) == T::RBrace => "COMMA_AFTER_LAST_MATCH_ARM",
            _ => return false,
        };
        self.style.flag(option)
    }

    fn maybe_trailing_comma(&mut self, close: usize) {
        let option = match parent_kind(&self.items[close].token) {
            Some(N::ArrayExpr) => "COMMA_AFTER_LAST_ARRAY_ELEMENT",
            Some(N::ArgList) => "COMMA_AFTER_LAST_ARGUMENT",
            Some(N::ParamList) => "COMMA_AFTER_LAST_PARAMETER",
            Some(N::ClosureUseList) => "COMMA_AFTER_LAST_CLOSURE_USE_VAR",
            Some(N::MatchArmList) if self.kind(close) == T::RBrace => "COMMA_AFTER_LAST_MATCH_ARM",
            _ => return,
        };
        if self.kind(close) == T::RBrace
            && parent_kind(&self.items[close].token) != Some(N::MatchArmList)
        {
            return;
        }
        if !self.style.flag(option) {
            return;
        }
        let Some(prev) = self.prev_sig(close) else {
            return;
        };
        if self.disabled[close] || self.disabled[prev] {
            return;
        }
        if matches!(
            self.kind(prev),
            T::Comma | T::LBracket | T::LParen | T::LBrace
        ) {
            return;
        }
        self.append_comma[prev] = true;
    }

    fn realign_comment(&mut self, i: usize, indent: usize) {
        let text = self.items[i].token.text();
        // A block comment whose body lines are not `*`-prefixed (Laravel's
        // `/*` … `|` … `*/` config banners) is shifted as a whole: its lines,
        // including the closing `*/`, keep their columns relative to `/*`.
        let starred = text.split('\n').skip(1).all(|line| {
            let line = line.trim();
            line.is_empty() || line.starts_with('*')
        });
        if !starred {
            let offset = usize::from(self.items[i].token.text_range().start());
            let line_start = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
            let prefix = &self.text[line_start..offset];
            if !prefix.chars().all(|c| matches!(c, ' ' | '\t')) {
                return;
            }
            let width = |ws: &str| {
                ws.chars().fold(0, |column, c| {
                    if c == '\t' {
                        column + self.tab_size - column % self.tab_size
                    } else {
                        column + 1
                    }
                })
            };
            let old = width(prefix);
            let mut lines = text.split('\n');
            let mut out = lines.next().unwrap_or("").trim_end().to_string();
            for line in lines {
                out.push('\n');
                let line = line.trim_end();
                let trimmed = line.trim_start();
                if trimmed.is_empty() {
                    continue;
                }
                let columns =
                    (width(&line[..line.len() - trimmed.len()]) + indent).saturating_sub(old);
                out.push_str(&self.php_indentation(i, columns));
                out.push_str(trimmed);
            }
            if out != text {
                self.replace[i] = Some(out);
            }
            return;
        }
        let mut lines = text.split('\n');
        let first = lines.next().unwrap_or("").trim_end();
        let mut out = first.to_string();
        for line in lines {
            out.push('\n');
            let line = line.trim_end();
            let trimmed = line.trim_start();
            if trimmed.starts_with('*') {
                out.push_str(&self.php_indentation(i, indent));
                out.push(' ');
                out.push_str(trimmed);
            } else {
                out.push_str(line);
            }
        }
        if out != text {
            self.replace[i] = Some(out);
        }
    }

    /// Apply bounded PHPDoc spacing, alignment and wrapping after indentation;
    /// partial comments and comments on mixed PHP/HTML lines stay intact.
    fn phpdoc_separators(&mut self) {
        if self.conservative {
            return;
        }
        for i in 0..self.items.len() {
            if self.items[i].kind != T::DocComment
                || self.disabled[i]
                || self
                    .range
                    .is_some_and(|range| !range.contains_range(self.items[i].token.text_range()))
            {
                continue;
            }
            let offset = usize::from(self.items[i].token.text_range().start());
            let line_start = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
            if !self.text[line_start..offset].trim().is_empty() {
                continue;
            }
            let text = self.replace[i]
                .as_deref()
                .unwrap_or(self.items[i].token.text());
            let indent = self.php_indentation(i, self.line_indent[i]);
            if let Some(formatted) =
                super::phpdoc::format(text, &indent, self.column[i], self.style)
                    .or_else(|| super::phpdoc::separator(text, &indent, self.style))
            {
                self.replace[i] = Some(formatted);
                self.doc_changed = true;
            }
        }
    }

    fn in_declarations(&self, b: usize) -> bool {
        let token = &self.items[b].token;
        for node in token.parent_ancestors() {
            match node_kind(&node) {
                Some(N::MemberList) | Some(N::SourceFile) => return true,
                Some(N::Block) => {
                    return node
                        .parent()
                        .is_some_and(|p| node_kind(&p) == Some(N::NamespaceDecl))
                }
                Some(N::CaseList) | Some(N::AltBlock) => return false,
                _ => {}
            }
        }
        true
    }

    /// The statement node (or class member) an item starts, if any.
    fn starts(&self, i: usize) -> Option<PhpSyntaxNode> {
        let start = self.items[i].token.text_range().start();
        let mut found = None;
        for node in self.items[i].token.parent_ancestors() {
            if first_sig(&node).map(|t| t.text_range().start()) != Some(start) {
                break;
            }
            if node_kind(&node).is_some_and(is_statement) {
                found = Some(node.clone());
            }
        }
        found
    }

    /// The statement (or member) an item ends.
    fn ends(&self, i: usize) -> Option<PhpSyntaxNode> {
        let end = self.items[i].token.text_range().end();
        let mut found = None;
        for node in self.items[i].token.parent_ancestors() {
            if last_sig(&node).map(|t| t.text_range().end()) != Some(end) {
                break;
            }
            if node_kind(&node).is_some_and(is_statement) {
                found = Some(node.clone());
            }
        }
        found
    }

    fn brace_style_key(&self, brace: usize) -> Option<&'static str> {
        let token = &self.items[brace].token;
        let container = parent_kind(token)?;
        let owner = token.parent()?.parent();
        let owner_kind = owner.as_ref().and_then(node_kind);
        Some(match (container, owner_kind) {
            (N::MemberList, Some(N::AnonymousClass)) => "ANONYMOUS_CLASS_BRACE_STYLE",
            (N::MemberList, _) => "CLASS_BRACE_STYLE",
            (N::Block, Some(N::FunctionDecl | N::MethodDecl)) => "METHOD_BRACE_STYLE",
            (N::Block, Some(N::Closure)) => "LAMBDA_BRACE_STYLE",
            (N::Block, Some(N::NamespaceDecl)) => "NAMESPACE_BRACE_STYLE",
            (N::Block, _) | (N::CaseList, _) => "BRACE_STYLE",
            _ => return None,
        })
    }

    fn newlines(&self, a: usize, b: usize, n: usize) -> usize {
        let ta = &self.items[a].token;
        let tb = &self.items[b].token;
        let ka = self.kind(a);
        let kb = self.kind(b);
        let code_cap = self.style.number("KEEP_BLANK_LINES_IN_CODE") + 1;
        let decl_cap = self.style.number("KEEP_BLANK_LINES_IN_DECLARATIONS") + 1;
        let mut cap = if self.in_declarations(b) {
            decl_cap
        } else {
            code_cap
        };
        if self.is_line_comment(a) {
            return n.clamp(1, cap);
        }
        if let Some(forced) = self
            .chop_newlines(a, b)
            .filter(|_| !(self.is_comment(b) && n == 0))
        {
            return n.clamp(forced, cap.max(forced));
        }
        let a_block = block_container(ta).filter(|_| ka == T::LBrace);
        let b_block = block_container(tb).filter(|_| kb == T::RBrace);
        // `{` of a block / class body placed by the brace style.
        if kb == T::LBrace
            && block_container(tb).is_some()
            && !self.is_comment(a)
            && !self.standalone_block(b)
        {
            let empty = self.matching_close(b) == Some(b + 1);
            let key = self.brace_style_key(b);
            let force = match key {
                Some("METHOD_BRACE_STYLE") => self.style.flag("FORCE_EMPTY_METHODS_IN_ONE_LINE"),
                Some("CLASS_BRACE_STYLE" | "ANONYMOUS_CLASS_BRACE_STYLE") => {
                    self.style.flag("FORCE_EMPTY_CLASSES_IN_ONE_LINE")
                }
                _ => false,
            };
            if empty && force {
                return 0;
            }
            let style = self.brace_style_key(b).map(|k| self.style.choice(k));
            let header_wrapped = tb
                .parent()
                .and_then(|c| c.parent())
                .and_then(|owner| {
                    owner
                        .children()
                        .find(|c| node_kind(c) == Some(N::ParamList))
                })
                .and_then(|params| self.first_item(&params))
                .and_then(|open| self.partner[open].map(|close| (open, close)))
                .is_some_and(|(open, close)| {
                    (open + 1..=close).any(|k| self.gaps[k].contains('\n'))
                });
            // `) {` joins only a `)` on its own line: a list whose last
            // parameter carries the `)` keeps the brace on the next line.
            let rparen_alone = tb
                .parent()
                .and_then(|c| c.parent())
                .and_then(|owner| {
                    owner
                        .children()
                        .find(|c| node_kind(c) == Some(N::ParamList))
                })
                .and_then(|params| self.first_item(&params))
                .and_then(|open| self.partner[open])
                .is_some_and(|close| close < b && self.gaps[close].contains('\n'));
            return match style.as_deref() {
                Some("end_of_line") => 0,
                Some("next_line_if_wrapped") => usize::from(header_wrapped),
                Some(_)
                    if header_wrapped
                        && rparen_alone
                        && self.style.flag("KEEP_RPAREN_AND_LBRACE_ON_ONE_LINE")
                        && self.brace_style_key(b) == Some("METHOD_BRACE_STYLE") =>
                {
                    0
                }
                Some(_) => 1,
                None => n.min(1),
            };
        }
        if let Some(container) = a_block {
            // Empty `{}`: on one line only when the style asks for it.
            if b_block.is_some() && self.matching_close(a) == Some(b) {
                return usize::from(!self.empty_body_on_one_line(a, n));
            }
            let extra = match (container, self.brace_style_key(a)) {
                (N::MemberList, _) => 0,
                (_, Some("METHOD_BRACE_STYLE")) => {
                    self.style.number("BLANK_LINES_BEFORE_METHOD_BODY")
                }
                _ => cap - 1,
            };
            if self.is_comment(b) && n == 0 {
                return 0;
            }
            return n.clamp(1, 1 + extra);
        }
        if b_block.is_some() {
            cap = self.style.number("KEEP_BLANK_LINES_BEFORE_RBRACE") + 1;
            return n.clamp(1, cap);
        }
        // `}` followed by else / catch / finally / while (do-while).
        if ka == T::RBrace && block_container(ta).is_some() {
            let option = match kb {
                T::Else | T::ElseIf => Some("ELSE_ON_NEW_LINE"),
                T::Catch => Some("CATCH_ON_NEW_LINE"),
                T::Finally => Some("FINALLY_ON_NEW_LINE"),
                T::While if parent_kind(tb) == Some(N::DoWhileStmt) => Some("WHILE_ON_NEW_LINE"),
                _ => None,
            };
            if let Some(option) = option {
                return usize::from(self.style.flag(option));
            }
            let expression_block = ta
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| node_kind(&p))
                .is_some_and(|k| matches!(k, N::Closure | N::AnonymousClass | N::MatchExpr));
            if expression_block {
                return n.min(cap);
            }
            if self.is_comment(b) && n == 0 {
                return 0;
            }
            return self.with_minimum(a, b, n.clamp(1, cap));
        }
        // Statement ends.
        if ka == T::Semicolon {
            let in_for_header = parent_kind(ta) == Some(N::ForStmt);
            if !in_for_header {
                if self.is_comment(b) && n == 0 {
                    return 0;
                }
                if kb == T::CloseTag {
                    return n.min(1);
                }
                return self.with_minimum(a, b, n.clamp(1, cap));
            }
        }
        // `case x:` / alternative syntax `:` starts a body.
        if ka == T::Colon && self.opens_body(a) {
            if self.is_comment(b) && n == 0 {
                return 0;
            }
            return n.clamp(1, cap);
        }
        n.min(cap)
    }

    /// The list (opener item, option prefix) a list token belongs to.
    fn list_of(&self, i: usize) -> Option<(usize, &'static str)> {
        let token = &self.items[i].token;
        let parent = token.parent()?;
        let prefix = match node_kind(&parent)? {
            N::ArgList => "CALL_PARAMETERS",
            N::ParamList => "METHOD_PARAMETERS",
            N::ArrayExpr => "ARRAY_INITIALIZER",
            _ => return None,
        };
        let opener = self.first_item(&parent)?;
        let opener = if self.kind(opener) == T::Array {
            opener + 1
        } else {
            opener
        };
        (matches!(self.kind(opener), T::LParen | T::LBracket) && self.partner[opener].is_some())
            .then_some((opener, prefix))
    }

    /// Minimum newlines in a chopped list: after `(` / before `)` (per the
    /// `…_ON_NEXT_LINE` options) and after every top-level comma.
    fn chop_newlines(&self, a: usize, b: usize) -> Option<usize> {
        if self.chop.is_empty() {
            return None;
        }
        let paren = |prefix: &str, which: &str| -> bool {
            let key = match (prefix, which) {
                ("ARRAY_INITIALIZER", "L") => "ARRAY_INITIALIZER_LBRACE_ON_NEXT_LINE".to_string(),
                ("ARRAY_INITIALIZER", _) => "ARRAY_INITIALIZER_RBRACE_ON_NEXT_LINE".to_string(),
                (p, "L") => format!("{p}_LPAREN_ON_NEXT_LINE"),
                (p, _) => format!("{p}_RPAREN_ON_NEXT_LINE"),
            };
            self.style.flag(&key)
        };
        if let Some((opener, prefix)) = self.list_of(a) {
            if self.chop.contains(&opener) {
                if a == opener && self.partner[opener] != Some(b) && paren(prefix, "L") {
                    return Some(1);
                }
                if self.kind(a) == T::Comma && self.partner[opener] != Some(b) {
                    return Some(1);
                }
            }
        }
        if let Some((opener, prefix)) = self.list_of(b) {
            if self.chop.contains(&opener)
                && self.partner[opener] == Some(b)
                && opener != a
                && paren(prefix, "R")
            {
                return Some(1);
            }
        }
        None
    }

    /// Lists the wrap options chop down after this pass: "chop down if long"
    /// lists already split across lines or longer than the right margin,
    /// "wrap always" lists with several items.
    pub(crate) fn lists_to_chop(&self) -> HashSet<usize> {
        let margin = self.style.number("RIGHT_MARGIN");
        let mut out = HashSet::new();
        for opener in 0..self.items.len() {
            if !matches!(self.kind(opener), T::LParen | T::LBracket) || self.items[opener].in_string
            {
                continue;
            }
            let Some((list, prefix)) = self.list_of(opener) else {
                continue;
            };
            if list != opener {
                continue;
            }
            let Some(close) = self.partner[opener] else {
                continue;
            };
            if self.disabled[opener..=close].contains(&true) {
                continue;
            }
            let mode = self.style.choice(&format!("{prefix}_WRAP"));
            let commas: Vec<usize> = (opener + 1..close)
                .filter(|&k| {
                    self.kind(k) == T::Comma && self.list_of(k).map(|l| l.0) == Some(opener)
                })
                .collect();
            let level_gaps = std::iter::once(opener + 1)
                .chain(commas.iter().map(|&c| c + 1))
                .chain(std::iter::once(close))
                .filter(|&k| k <= close);
            let multiline = level_gaps.into_iter().any(|k| self.gaps[k].contains('\n'));
            let one_line = !(opener + 1..=close).any(|k| self.gaps[k].contains('\n'));
            let chop = match mode.as_str() {
                "on_every_item" => {
                    multiline || one_line && self.end_column(close) > margin && close > opener + 1
                }
                "split_into_lines" => !commas.is_empty() || multiline,
                _ => false,
            };
            if chop {
                out.insert(opener);
            }
        }
        out
    }

    /// Columns for `=>` in complete multiline associative arrays. Align only
    /// plain one-pair-per-line lists: comments, mixed keyed/unkeyed entries,
    /// protected spans and split keys retain their original grouping.
    pub(crate) fn key_value_columns(&self, range: Option<TextRange>) -> HashMap<usize, usize> {
        let mut columns = HashMap::new();
        if self.conservative || self.tabs || !self.style.flag("ALIGN_KEY_VALUE_PAIRS") {
            return columns;
        }
        let mut arrays: KeyedArrays = HashMap::new();
        for (arrow, entry) in self.items.iter().enumerate() {
            if entry.kind != T::DoubleArrow || entry.in_string {
                continue;
            }
            let Some(item) = entry
                .token
                .parent()
                .filter(|node| node_kind(node) == Some(N::ArrayItem))
            else {
                continue;
            };
            let Some(array) = item
                .parent()
                .filter(|node| node_kind(node) == Some(N::ArrayExpr))
            else {
                continue;
            };
            let Some(first) = self.first_item(&item) else {
                continue;
            };
            arrays
                .entry(array.text_range())
                .or_insert_with(|| (array, HashMap::new()))
                .1
                .insert(first, (first, arrow));
        }
        for (_, (array, pairs)) in arrays {
            if range.is_some_and(|r| {
                r.start() > array.text_range().start() || r.end() < array.text_range().end()
            }) || pairs.len() < 2
            {
                continue;
            }
            let Some((open, _)) = self.first_item(&array).and_then(|i| self.list_of(i)) else {
                continue;
            };
            let Some(close) = self.partner[open] else {
                continue;
            };
            if self.disabled[open..=close].contains(&true) {
                continue;
            }
            // Partial and mixed lists (rustphp aligns `=>` per array): each
            // run of consecutive keyed items that start their own line and
            // keep key and arrow together aligns on its own. Unkeyed items,
            // items sharing a line and keys spanning lines or holding a
            // comment end a run; comments between items do not.
            let mut runs: Vec<Vec<usize>> = vec![Vec::new()];
            for item in array
                .children()
                .filter(|node| node_kind(node) == Some(N::ArrayItem))
            {
                let eligible = self
                    .first_item(&item)
                    .and_then(|first| pairs.get(&first))
                    .filter(|&&(first, arrow)| {
                        self.gaps[first].contains('\n')
                            && !(first + 1..=arrow)
                                .any(|i| self.gaps[i].contains('\n') || self.is_comment(i))
                    });
                match eligible {
                    Some(&(_, arrow)) => runs.last_mut().expect("run").push(arrow),
                    None => runs.push(Vec::new()),
                }
            }
            for run in runs.into_iter().filter(|run| run.len() >= 2) {
                let target = run
                    .iter()
                    .map(|&arrow| self.column[arrow])
                    .max()
                    .unwrap_or(0);
                if target >= self.style.number("RIGHT_MARGIN") {
                    continue;
                }
                for arrow in run {
                    columns.insert(arrow, target);
                }
            }
        }
        columns
    }

    /// Blank-line minimums between members, after imports, namespaces and
    /// top-level declarations, before `return`.
    fn with_minimum(&self, a: usize, b: usize, newlines: usize) -> usize {
        let Some(next) = self.next_sig(b) else {
            return newlines;
        };
        if block_container(&self.items[next].token).is_some() && self.kind(next) == T::RBrace {
            return newlines;
        }
        let ended = self.ends(a);
        let started = self.starts(next);
        let ended_kind = ended.as_ref().and_then(node_kind);
        let started_kind = started.as_ref().and_then(node_kind);
        let mut minimum = 0;
        let in_members = ended
            .as_ref()
            .and_then(|n| n.parent())
            .is_some_and(|p| node_kind(&p) == Some(N::MemberList));
        if in_members {
            // PSR-12/PER-CS s4.2: a blank line follows the trait `use` block.
            if ended_kind == Some(N::TraitUse) && started_kind != Some(N::TraitUse) {
                return newlines.max(2);
            }
            let around = |kind: Option<N>| match kind {
                Some(N::MethodDecl) => self.style.number("BLANK_LINES_AROUND_METHOD"),
                Some(N::PropertyDecl) => self.style.number("BLANK_LINES_AROUND_FIELD"),
                Some(N::ClassConstDecl) => self.style.number("BLANK_LINES_AROUND_CONSTANTS"),
                _ => 0,
            };
            minimum = if matches!(ended_kind, Some(N::MethodDecl))
                || matches!(started_kind, Some(N::MethodDecl))
            {
                self.style.number("BLANK_LINES_AROUND_METHOD")
            } else if ended_kind == started_kind {
                around(ended_kind)
            } else {
                around(ended_kind).max(around(started_kind))
            };
        } else {
            match ended_kind {
                Some(N::UseDecl) if started_kind != Some(N::UseDecl) => {
                    minimum = self.style.number("BLANK_LINES_AFTER_IMPORTS")
                }
                // PSR-12/PER-CS s3: class, function and constant import
                // blocks are separated by one blank line.
                Some(N::UseDecl)
                    if ended
                        .as_ref()
                        .zip(started.as_ref())
                        .is_some_and(|(a, b)| import_kind(a) != import_kind(b)) =>
                {
                    minimum = 1
                }
                Some(N::NamespaceDecl) => minimum = self.style.number("BLANK_LINES_AFTER_PACKAGE"),
                Some(
                    N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::FunctionDecl,
                ) => minimum = self.style.number("BLANK_LINES_AROUND_CLASS"),
                _ => {}
            }
            match started_kind {
                Some(N::NamespaceDecl) => {
                    minimum = minimum.max(self.style.number("BLANK_LINES_BEFORE_PACKAGE"))
                }
                Some(N::UseDecl) if ended_kind != Some(N::UseDecl) => {
                    minimum = minimum.max(self.style.number("BLANK_LINES_BEFORE_IMPORTS"))
                }
                Some(
                    N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::FunctionDecl,
                ) => minimum = minimum.max(self.style.number("BLANK_LINES_AROUND_CLASS")),
                Some(N::ReturnStmt) if self.style.flag("BLANK_LINE_BEFORE_RETURN_STATEMENT") => {
                    minimum = minimum.max(1)
                }
                _ => {}
            }
        }
        newlines.max(1 + minimum)
    }

    /// Whether the empty body opened at `open` stays `{}`.
    fn empty_body_on_one_line(&self, open: usize, newlines: usize) -> bool {
        match self.brace_style_key(open) {
            Some("METHOD_BRACE_STYLE") => {
                self.style.flag("FORCE_EMPTY_METHODS_IN_ONE_LINE")
                    || newlines == 0 && self.style.flag("KEEP_SIMPLE_METHODS_IN_ONE_LINE")
            }
            Some("CLASS_BRACE_STYLE" | "ANONYMOUS_CLASS_BRACE_STYLE") => {
                self.style.flag("FORCE_EMPTY_CLASSES_IN_ONE_LINE")
                    || newlines == 0 && self.style.flag("KEEP_SIMPLE_CLASSES_IN_ONE_LINE")
            }
            _ => newlines == 0 && self.style.flag("KEEP_SIMPLE_BLOCKS_IN_ONE_LINE"),
        }
    }

    fn matching_close(&self, open: usize) -> Option<usize> {
        self.partner[open]
    }

    /// The `:` of `case x:`, `switch (…):` or an alternative-syntax header.
    fn opens_body(&self, colon: usize) -> bool {
        let token = &self.items[colon].token;
        match parent_kind(token) {
            Some(N::CaseClause) | Some(N::CaseList) => true,
            _ => token
                .next_sibling_or_token()
                .and_then(|n| {
                    let mut next = Some(n);
                    while let Some(e) = next.clone() {
                        if e.as_token().is_some_and(|t| {
                            t.kind().is_trivia() || t.kind().token() == Some(T::Whitespace)
                        }) {
                            next = e.next_sibling_or_token();
                        } else {
                            break;
                        }
                    }
                    next
                })
                .and_then(|e| e.into_node())
                .is_some_and(|n| node_kind(&n) == Some(N::AltBlock)),
        }
    }

    // ----- indentation ------------------------------------------------------

    /// Item index of a node's first significant token.
    fn first_item(&self, node: &PhpSyntaxNode) -> Option<usize> {
        first_sig(node).and_then(|t| self.index.get(&t.text_range().start()).copied())
    }

    /// A `{ … }` block used as a statement of its own.
    fn standalone_block(&self, brace: usize) -> bool {
        let token = &self.items[brace].token;
        parent_kind(token) == Some(N::Block)
            && token
                .parent()
                .and_then(|b| b.parent())
                .and_then(|p| node_kind(&p))
                .is_none_or(|k| matches!(k, N::SourceFile | N::Block | N::AltBlock | N::CaseClause))
    }

    /// The indent of the line starting the declaration / statement that owns
    /// the block opened (or closed) by `brace`.
    fn owner_indent(&self, brace: usize) -> usize {
        let token = &self.items[brace].token;
        let owner = token.parent().and_then(|container| {
            if self.standalone_block(brace) {
                None
            } else {
                container.parent()
            }
        });
        owner
            .and_then(|owner| self.first_item(&owner))
            .filter(|&first| first < brace)
            .map_or_else(
                || self.indent_of(brace.min(self.line_indent.len() - 1)),
                |first| self.indent_of(first),
            )
    }

    /// The indent of a context's closer and the indent of its content.
    /// The third value: `None` for blocks, `Some(hanging)` for brackets.
    fn context_indents(&self, ctx: &Ctx) -> (usize, usize, Option<bool>) {
        let opener = &self.items[ctx.opener].token;
        let block = block_container(opener).is_some() && !self.standalone_block(ctx.opener);
        if block {
            let base = self.owner_indent(ctx.opener);
            let namespace = opener
                .parent()
                .and_then(|block| block.parent())
                .is_some_and(|owner| node_kind(&owner) == Some(N::NamespaceDecl));
            let extra = if namespace && !self.style.flag("NAMESPACE_INDENT") {
                0
            } else {
                self.indent_unit
            };
            return (base, base + extra, None);
        }
        let base = self.indent_of(ctx.opener);
        let match_arms = parent_kind(opener) == Some(N::MatchArmList);
        if ctx.hanging || match_arms || block_container(opener).is_some() {
            let hanging = !match_arms && block_container(opener).is_none();
            (
                base,
                base + self.indent_unit,
                if hanging { Some(true) } else { None },
            )
        } else {
            let align = match parent_kind(opener) {
                Some(N::ParamList) => self.style.flag("ALIGN_MULTILINE_PARAMETERS"),
                Some(N::ArgList) => self.style.flag("ALIGN_MULTILINE_PARAMETERS_IN_CALLS"),
                Some(N::ArrayExpr) => self
                    .style
                    .flag("ALIGN_MULTILINE_ARRAY_INITIALIZER_EXPRESSION"),
                _ => false,
            };
            let first = ctx.opener + 1;
            if align && first < self.items.len() && !self.is_comment(first) {
                (
                    base,
                    self.column[first].saturating_sub(self.tag_base[first])
                        + self.tag_base[self.active_item],
                    Some(false),
                )
            } else {
                (base, base + self.continuation, Some(false))
            }
        }
    }

    fn indent(&self, b: usize) -> usize {
        let kb = self.kind(b);
        let tb = &self.items[b].token;
        // `{` on its own line under its declaration.
        if kb == T::LBrace && block_container(tb).is_some() && !self.standalone_block(b) {
            let base = self.owner_indent(b);
            return match self
                .brace_style_key(b)
                .map(|k| self.style.choice(k))
                .as_deref()
            {
                Some("next_line_shifted") | Some("next_line_shifted2") => base + self.indent_unit,
                _ => base,
            };
        }
        // Only a break directly in this case belongs to the case label's
        // indentation. A break in a nested loop/conditional keeps that body's
        // indentation; numeric break levels do not change syntactic ownership.
        if kb == T::Break && !self.style.flag("INDENT_BREAK_FROM_CASE") {
            if let Some(case) = tb
                .parent()
                .filter(|statement| node_kind(statement) == Some(N::BreakStmt))
                .and_then(|statement| statement.parent())
                .filter(|parent| node_kind(parent) == Some(N::CaseClause))
            {
                if let Some(first) = self.first_item(&case) {
                    return self.indent_of(first);
                }
            }
        }
        // A comment between two `case` clauses belongs to the body above.
        if self.is_comment(b) && parent_kind(tb) == Some(N::CaseList) {
            let clause = self
                .prev_sig(b)
                .and_then(|p| {
                    self.items[p]
                        .token
                        .parent_ancestors()
                        .find(|n| node_kind(n) == Some(N::CaseClause))
                })
                .filter(|c| c.parent().as_ref() == tb.parent().as_ref());
            if let Some(first) = clause.and_then(|c| self.first_item(&c)) {
                return self.indent_of(first) + self.indent_unit;
            }
        }
        // Innermost context: an open bracket or a case / alternative body.
        let bracket = self.stack.last();
        let mut best: Option<(usize, usize, Option<bool>)> = bracket.map(|c| {
            let (_, inner, plain) = self.context_indents(c);
            (c.opener, inner, plain)
        });
        for node in tb.parent_ancestors() {
            let pseudo = match node_kind(&node) {
                Some(N::CaseClause) => node
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| matches!(t.kind().token(), Some(T::Colon | T::Semicolon)))
                    .and_then(|colon| self.index.get(&colon.text_range().start()).copied())
                    .filter(|&colon| colon < b)
                    .map(|colon| {
                        let case = self.first_item(&node).unwrap_or(colon);
                        (colon, self.indent_of(case) + self.indent_unit)
                    }),
                Some(N::AltBlock) | Some(N::CaseList) => {
                    let opener = self.first_item(&node);
                    let is_alt_case_list = node_kind(&node) == Some(N::CaseList)
                        && opener.is_some_and(|o| self.kind(o) == T::Colon);
                    if node_kind(&node) == Some(N::AltBlock) || is_alt_case_list {
                        let first = node.parent().and_then(|s| self.first_item(&s));
                        match (opener, first) {
                            (Some(o), Some(f)) if o <= b && !(is_alt_case_list && o == b) => {
                                let o = if node_kind(&node) == Some(N::AltBlock) {
                                    o.saturating_sub(1)
                                } else {
                                    o
                                };
                                Some((o, self.indent_of(f) + self.indent_unit))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((opener, indent)) = pseudo {
                if best.is_none_or(|(o, _, _)| opener > o) {
                    best = Some((opener, indent, None));
                }
            }
        }
        let Some((opener, inner, plain)) = best else {
            return self.continuation_for(b, self.tag_base[b], None);
        };
        if let Some(c) = bracket.filter(|c| c.opener == opener) {
            if closes(kb) && self.matching_close(c.opener) == Some(b) {
                return self.context_indents(c).0;
            }
        }
        // `endif` / `else:` … close the alternative body.
        if matches!(
            kb,
            T::EndIf
                | T::EndWhile
                | T::EndFor
                | T::EndForeach
                | T::EndSwitch
                | T::EndDeclare
                | T::Else
                | T::ElseIf
        ) {
            if let Some(statement) = tb.parent() {
                if let Some(first) = self.first_item(&statement) {
                    if first < b
                        && node_kind(&statement).is_some_and(|k| {
                            matches!(
                                k,
                                N::IfStmt
                                    | N::WhileStmt
                                    | N::ForStmt
                                    | N::ForeachStmt
                                    | N::SwitchStmt
                                    | N::DeclareStmt
                                    | N::ElseIfClause
                                    | N::ElseClause
                                    | N::CaseList
                            )
                        })
                    {
                        return self.indent_of(first);
                    }
                }
            }
        }
        self.continuation_for(b, inner, plain)
    }

    /// `base` plus a continuation indent when `b` continues an expression
    /// (inside brackets, operator-led lines align with their operands).
    fn continuation_for(&self, b: usize, base: usize, bracket: Option<bool>) -> usize {
        let Some(p) = self.prev_sig(b) else {
            return base;
        };
        let kp = self.kind(p);
        let kb = self.kind(b);
        let tb = &self.items[b].token;
        let terminator = matches!(
            kp,
            T::Semicolon
                | T::LBrace
                | T::LParen
                | T::LBracket
                | T::Comma
                | T::OpenTag
                | T::OpenTagWithEcho
                | T::CloseTag
                | T::InlineHtml
                | T::Attribute
        ) || (kp == T::RBrace
            && !matches!(
                kb,
                T::ObjectOperator | T::NullsafeObjectOperator | T::DoubleColon
            ))
            || (kp == T::Colon && self.opens_body(p))
            || (kp == T::RBracket && parent_kind(&self.items[p].token) == Some(N::AttributeGroup))
            || kp == T::DocComment
            || kb == T::Semicolon;
        // A comment after the last item of a list that gains a trailing
        // comma sits after that comma on the next pass: indent it as such.
        if self.is_comment(b)
            && self
                .next_sig(b)
                .is_some_and(|close| self.gains_trailing_comma(close))
        {
            return base;
        }
        // `use A,` / `global $a,` / `public $a,` … continue their statement:
        // the following names get a continuation indent (rustphp; Laravel's
        // multi-line trait `use` lists).
        if kp == T::Comma
            && bracket.is_none()
            && matches!(
                parent_kind(&self.items[p].token),
                Some(
                    N::TraitUse
                        | N::NameList
                        | N::UseDecl
                        | N::GlobalStmt
                        | N::StaticVarStmt
                        | N::PropertyDecl
                        | N::ClassConstDecl
                        | N::ConstDecl
                )
            )
            && !self.is_comment(b)
        {
            return base + self.continuation;
        }
        if terminator || self.starts(self.next_sig(b).unwrap_or(b)).is_some() {
            return base;
        }
        // `? :` branches of a ternary are indented under their condition
        // (rustphp, Laravel, Symfony); binary operands align.
        let operator_led = matches!(parent_kind(tb), Some(N::BinaryExpr | N::InstanceofExpr));
        match bracket {
            // The content of `foo($a,` continuation lines is already indented.
            Some(false) => base,
            Some(true) if operator_led => base,
            _ => base + self.continuation,
        }
    }

    // ----- spaces -----------------------------------------------------------

    fn flag(&self, key: &str) -> bool {
        self.style.flag(key)
    }

    fn space(&self, a: usize, b: usize, original: &str) -> String {
        let space = self.space_inner(a, b, original);
        // `1 . $x` / `$x . 0` joined would lex as the floats `1.` / `.0`:
        // such a concatenation keeps both spaces.
        if space.is_empty() {
            let text = |i: usize| {
                self.replace[i]
                    .as_deref()
                    .unwrap_or(self.items[i].token.text())
            };
            let hazard = |dot: usize| {
                self.kind(dot) == T::Dot
                    && dot > 0
                    && dot + 1 < self.items.len()
                    && ((matches!(self.kind(dot - 1), T::LNumber | T::DNumber)
                        && text(dot - 1).ends_with(|c: char| c.is_ascii_digit()))
                        || matches!(self.kind(dot + 1), T::LNumber | T::DNumber))
            };
            if hazard(a) || hazard(b) {
                return " ".into();
            }
        }
        space
    }

    fn space_inner(&self, a: usize, b: usize, original: &str) -> String {
        if self.is_comment(b) && !original.is_empty() && self.kind(a) != T::OpenTag {
            // Trailing comments keep their alignment.
            return original.to_string();
        }
        if self.is_comment(a) || self.is_comment(b) {
            return if original.is_empty() {
                String::new()
            } else {
                " ".into()
            };
        }
        match self.space_rule(a, b) {
            Some(true) => " ".into(),
            Some(false) => String::new(),
            None => {
                if original.is_empty() {
                    String::new()
                } else {
                    " ".into()
                }
            }
        }
    }

    fn operator_option(&self, token: &PhpSyntaxToken) -> Option<&'static str> {
        let kind = token.kind().token()?;
        let parent = parent_kind(token)?;
        Some(match parent {
            N::AssignExpr
                if matches!(
                    kind,
                    T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                ) =>
            {
                return None
            }
            N::AssignExpr => "SPACE_AROUND_ASSIGNMENT_OPERATORS",
            N::BinaryExpr => match kind {
                T::Dot => "CONCAT_SPACES",
                T::BooleanAnd | T::BooleanOr => "SPACE_AROUND_LOGICAL_OPERATORS",
                T::LogicalAnd | T::LogicalOr | T::LogicalXor => return Some("ALWAYS"),
                T::IsEqual | T::IsNotEqual | T::IsIdentical | T::IsNotIdentical => {
                    "SPACE_AROUND_EQUALITY_OPERATORS"
                }
                T::Lt | T::Gt | T::IsSmallerOrEqual | T::IsGreaterOrEqual | T::Spaceship => {
                    "SPACE_AROUND_RELATIONAL_OPERATORS"
                }
                T::Plus | T::Minus => "SPACE_AROUND_ADDITIVE_OPERATORS",
                T::Star | T::Slash | T::Percent | T::Pow => "SPACE_AROUND_MULTIPLICATIVE_OPERATORS",
                T::AmpersandFollowedByVarOrVararg
                | T::AmpersandNotFollowedByVarOrVararg
                | T::Bar
                | T::Caret => "SPACE_AROUND_BITWISE_OPERATORS",
                T::Sl | T::Sr => "SPACE_AROUND_SHIFT_OPERATORS",
                T::Coalesce => "SPACE_AROUND_NULL_COALESCE_OPERATOR",
                T::Pipe => "ALWAYS",
                _ => return None,
            },
            N::TernaryExpr if matches!(kind, T::Question | T::Colon) => "SPACE_AFTER_QUEST",
            N::ConstItem
            | N::PropertyItem
            | N::Param
            | N::StaticVar
            | N::EnumCase
            | N::ClassConstDecl
            | N::PropertyHook
                if kind == T::Eq =>
            {
                "SPACE_AROUND_ASSIGNMENT_OPERATORS"
            }
            // PSR-12/PER-CS s3: `declare(strict_types=1)` has no spaces.
            N::DeclareItem if kind == T::Eq => "NEVER",
            N::InstanceofExpr if kind == T::InstanceOf => "ALWAYS",
            _ => return None,
        })
    }

    fn space_rule(&self, a: usize, b: usize) -> Option<bool> {
        let ta = &self.items[a].token;
        let tb = &self.items[b].token;
        let ka = self.kind(a);
        let kb = self.kind(b);
        let pa = parent_kind(ta);
        let pb = parent_kind(tb);
        // Separators.
        if ka == T::Comma && kb == T::Comma {
            return Some(self.flag("SPACE_AFTER_COMMA"));
        }
        if kb == T::Comma {
            return Some(self.flag("SPACE_BEFORE_COMMA"));
        }
        if kb == T::Semicolon {
            return Some(false);
        }
        if ka == T::Comma {
            return Some(self.flag("SPACE_AFTER_COMMA"));
        }
        if ka == T::Semicolon {
            return Some(kb != T::RParen);
        }
        // Member access.
        if matches!(ka, T::ObjectOperator | T::NullsafeObjectOperator)
            || matches!(kb, T::ObjectOperator | T::NullsafeObjectOperator)
        {
            return Some(self.flag("SPACE_AROUND_ARROW"));
        }
        if ka == T::DoubleColon || kb == T::DoubleColon {
            return Some(false);
        }
        if ka == T::Attribute {
            return Some(false);
        }
        if kb == T::RBracket && pb == Some(N::AttributeGroup) {
            return Some(false);
        }
        // Brackets.
        if ka == T::LParen || kb == T::RParen {
            if ka == T::LParen && kb == T::RParen {
                return Some(false);
            }
            return Some(self.flag("SPACE_WITHIN_PARENTHESES"));
        }
        if ka == T::LBracket || kb == T::RBracket {
            if ka == T::LBracket && kb == T::RBracket {
                return Some(false);
            }
            let parent = if ka == T::LBracket { pa } else { pb };
            return Some(match parent {
                Some(N::ArrayExpr) | Some(N::ListExpr) => {
                    self.flag("SPACE_WITHIN_ARRAY_INITIALIZER_BRACES")
                }
                _ => {
                    let inner = if ka == T::LBracket { kb } else { ka };
                    self.flag("SPACE_WITHIN_BRACKETS")
                        || (inner == T::Variable && self.flag("SPACES_AROUND_VAR_WITHIN_BRACKETS"))
                }
            });
        }
        if kb == T::LBracket && !matches!(pb, Some(N::ArrayExpr | N::ListExpr)) {
            return Some(false);
        }
        if kb == T::LParen {
            let name_like = ka.is_keyword() && keyword_is_name(ta);
            let rule = match ka {
                _ if name_like && pb == Some(N::ParamList) => {
                    Some(self.flag("SPACE_BEFORE_METHOD_PARENTHESES"))
                }
                _ if name_like => Some(self.flag("SPACE_BEFORE_METHOD_CALL_PARENTHESES")),
                T::If | T::ElseIf => Some(self.flag("SPACE_BEFORE_IF_PARENTHESES")),
                T::While => Some(self.flag("SPACE_BEFORE_WHILE_PARENTHESES")),
                T::For | T::Foreach => Some(self.flag("SPACE_BEFORE_FOR_PARENTHESES")),
                T::Switch | T::Match => Some(self.flag("SPACE_BEFORE_SWITCH_PARENTHESES")),
                T::Catch => Some(self.flag("SPACE_BEFORE_CATCH_PARENTHESES")),
                T::Function => Some(self.flag("SPACE_BEFORE_CLOSURE_LEFT_PARENTHESIS")),
                T::Fn => Some(self.flag("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS")),
                T::Class => Some(self.flag("SPACE_BEFORE_ANONYMOUS_CLASS_PARENTHESES")),
                T::Use => Some(true),
                T::Array
                | T::List
                | T::Isset
                | T::Empty
                | T::Exit
                | T::Eval
                | T::Unset
                | T::Declare
                | T::Static
                | T::Print => Some(ka == T::Print),
                _ if pb == Some(N::ParamList) => Some(self.flag("SPACE_BEFORE_METHOD_PARENTHESES")),
                k if k.is_keyword() => Some(true),
                k if k.is_name()
                    || matches!(k, T::Variable | T::RParen | T::RBracket | T::RBrace) =>
                {
                    Some(self.flag("SPACE_BEFORE_METHOD_CALL_PARENTHESES"))
                }
                _ => None,
            };
            if let Some(rule) = rule {
                return Some(rule);
            }
        }
        // Blocks.
        if kb == T::LBrace {
            if block_container(tb).is_some() {
                let key = match self.brace_style_key(b) {
                    Some("CLASS_BRACE_STYLE") => "SPACE_BEFORE_CLASS_LBRACE",
                    Some("METHOD_BRACE_STYLE")
                    | Some("LAMBDA_BRACE_STYLE")
                    | Some("ANONYMOUS_CLASS_BRACE_STYLE") => "SPACE_BEFORE_METHOD_LBRACE",
                    _ => match ka {
                        T::Else => "SPACE_BEFORE_ELSE_LBRACE",
                        T::Try | T::Finally => "SPACE_BEFORE_TRY_LBRACE",
                        _ => "SPACE_BEFORE_IF_LBRACE",
                    },
                };
                return Some(self.flag(key));
            }
            if pb == Some(N::UseClauseList) {
                return Some(false);
            }
            if pb == Some(N::MatchArmList) {
                return Some(true);
            }
            return None;
        }
        if ka == T::LBrace && pa == Some(N::UseClauseList)
            || kb == T::RBrace && pb == Some(N::UseClauseList)
        {
            return Some(false);
        }
        if ka == T::LBrace && kb == T::RBrace {
            return Some(false);
        }
        if ka == T::RBrace && block_container(ta).is_some() && kb.is_keyword() {
            return Some(true);
        }
        if (ka == T::LBrace && (block_container(ta).is_some() || pa == Some(N::MatchArmList)))
            || (kb == T::RBrace && (block_container(tb).is_some() || pb == Some(N::MatchArmList)))
        {
            return Some(true);
        }
        // Operators.
        let around = |token: &PhpSyntaxToken| -> Option<bool> {
            self.operator_option(token)
                .map(|key| key == "ALWAYS" || key != "NEVER" && self.flag(key))
        };
        if let Some(space) = around(ta) {
            // `?:` keeps its two characters together.
            if ka == T::Question && kb == T::Colon {
                return Some(false);
            }
            return Some(space);
        }
        if let Some(space) = around(tb) {
            if ka == T::Question && kb == T::Colon {
                return Some(false);
            }
            return Some(space);
        }
        if ka == T::DoubleArrow || kb == T::DoubleArrow {
            return Some(true);
        }
        // Unary operators.
        if pa == Some(N::PrefixExpr)
            && ta
                .parent()
                .and_then(|p| p.first_token())
                .is_some_and(|f| f == *ta)
        {
            return Some(if ka == T::Bang {
                self.flag("SPACE_AFTER_UNARY_NOT")
            } else {
                self.flag("SPACE_AROUND_UNARY_OPERATOR")
            });
        }
        if pb == Some(N::PostfixExpr) && matches!(kb, T::Inc | T::Dec) {
            return Some(false);
        }
        if ka.is_cast() {
            return Some(self.flag("SPACE_AFTER_TYPE_CAST"));
        }
        if ka == T::At {
            return Some(false);
        }
        // Types.
        if ka == T::Question && pa == Some(N::NullableType) {
            return Some(false);
        }
        if matches!(pa, Some(N::UnionType | N::IntersectionType))
            && matches!(
                ka,
                T::Bar | T::AmpersandNotFollowedByVarOrVararg | T::AmpersandFollowedByVarOrVararg
            )
            || matches!(pb, Some(N::UnionType | N::IntersectionType))
                && matches!(
                    kb,
                    T::Bar
                        | T::AmpersandNotFollowedByVarOrVararg
                        | T::AmpersandFollowedByVarOrVararg
                )
        {
            return Some(self.flag("SPACE_AROUND_PIPE_IN_UNION_TYPE"));
        }
        if kb == T::Colon {
            return Some(match pb {
                Some(N::ReturnType) => self.flag("SPACE_BEFORE_COLON_IN_RETURN_TYPE"),
                _ => false,
            });
        }
        if ka == T::Colon {
            return Some(match pa {
                Some(N::ReturnType) => self.flag("SPACE_AFTER_COLON_IN_RETURN_TYPE"),
                Some(N::CaseClause) | Some(N::CaseList) | Some(N::LabelStmt) => true,
                _ => true,
            });
        }
        // References and spreads.
        if matches!(
            ka,
            T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
        ) {
            return Some(false);
        }
        if ka == T::Ellipsis && matches!(pa, Some(N::Param | N::Arg | N::ArrayItem)) {
            return Some(false);
        }
        if kb == T::Ellipsis && matches!(pb, Some(N::Param | N::Arg | N::ArrayItem)) {
            return Some(true);
        }
        if ka == T::Dollar {
            return Some(false);
        }
        if ka == T::RParen && kb == T::Colon {
            return Some(false);
        }
        // Keywords are separated from what follows and precedes them.
        if ka.is_keyword() && !keyword_is_name(ta) && !kb.is_operator() {
            return Some(true);
        }
        if kb.is_keyword() && !ka.is_operator() && !ka.is_cast()
            || kb.is_keyword()
                && matches!(
                    ka,
                    T::RParen | T::RBracket | T::Comma | T::Semicolon | T::Colon
                )
        {
            return Some(true);
        }
        None
    }
}

#[cfg(test)]
#[path = "structural_indent_tests.rs"]
mod structural_indent_tests;

/// `function` / `const` / class import of a `use` declaration.
fn import_kind(node: &PhpSyntaxNode) -> Option<T> {
    rustphp_syntax::php::ast::significant_tokens(node)
        .nth(1)
        .map(|token| token.kind().token())
        .and_then(|kind| kind.filter(|k| matches!(k, T::Function | T::Const)))
}

/// Keyed items of each array: first token index -> (first, `=>` index).
type KeyedArrays = HashMap<TextRange, (PhpSyntaxNode, HashMap<usize, (usize, usize)>)>;

/// The indentation (characters) of a heredoc's closing marker; 0 when the
/// marker is at the start of its line (pre-7.3 heredoc).
pub(crate) fn heredoc_closing_indent(node: &PhpSyntaxNode) -> usize {
    node.last_token()
        .filter(|t| t.kind().token() == Some(T::EndHeredoc))
        .map_or(0, |end| {
            let text = end.text();
            text.len() - text.trim_start_matches([' ', '\t']).len()
        })
}

/// Removes up to `strip` leading blanks from every line of a heredoc token.
pub(crate) fn strip_heredoc_indent(text: &str, strip: usize, at_line_start: bool) -> String {
    if strip == 0 {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for (number, line) in text.split_inclusive('\n').enumerate() {
        if number > 0 || at_line_start {
            let blanks = line.len() - line.trim_start_matches([' ', '\t']).len();
            out.push_str(&line[blanks.min(strip)..]);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Replaces `old` with `new` at the start of each line of a heredoc token;
/// `None` when a non-empty line does not start with `old`.
fn replace_line_prefixes(text: &str, old: &str, new: &str, at_line_start: bool) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 16);
    for (number, line) in text.split_inclusive('\n').enumerate() {
        if (number == 0 && !at_line_start) || line == "\n" || line == "\r\n" {
            out.push_str(line);
        } else {
            out.push_str(new);
            out.push_str(line.strip_prefix(old)?);
        }
    }
    Some(out)
}

/// The trait names of a plain `use A, B;` inside a class (no adaptation
/// block, no comments), or `None`.
pub(crate) fn plain_trait_use(node: &PhpSyntaxNode) -> Option<Vec<PhpSyntaxNode>> {
    if node_kind(node) != Some(N::TraitUse) {
        return None;
    }
    let mut list = None;
    for element in node.children_with_tokens() {
        match element {
            rustphp_syntax::rowan::NodeOrToken::Node(child) => {
                if node_kind(&child) != Some(N::NameList) || list.is_some() {
                    return None;
                }
                list = Some(child);
            }
            rustphp_syntax::rowan::NodeOrToken::Token(token) => match token.kind().token() {
                Some(T::Use | T::Semicolon | T::Whitespace) => {}
                _ => return None,
            },
        }
    }
    let list = list?;
    let mut names = Vec::new();
    for element in list.children_with_tokens() {
        match element {
            rustphp_syntax::rowan::NodeOrToken::Node(child) => {
                if node_kind(&child) != Some(N::Name) {
                    return None;
                }
                names.push(child);
            }
            rustphp_syntax::rowan::NodeOrToken::Token(token) => match token.kind().token() {
                Some(T::Comma | T::Whitespace) => {}
                _ => return None,
            },
        }
    }
    (!names.is_empty()).then_some(names)
}

/// The `const` keyword of a class constant declared without any modifier.
pub(crate) fn const_without_visibility(token: &PhpSyntaxToken) -> bool {
    token.parent().is_some_and(|decl| {
        node_kind(&decl) == Some(N::ClassConstDecl)
            && !decl
                .children()
                .any(|child| node_kind(&child) == Some(N::ModifierList))
    })
}
