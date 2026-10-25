//! Smarty (`.tpl`) and Latte (`.latte`) templates: a lossless lexer for
//! template text and `{…}` tags (Smarty with configurable delimiters,
//! `{literal}` blocks and `{* … *}` comments; Latte with `{* … *}` comments
//! and `n:` attributes), with the expressions inside split into tag names,
//! variables, properties, modifiers, strings, numbers and operators; the tag
//! block structure (`{if}` … `{/if}`) for folding and diagnostics; and the
//! template references of `{include}` / `{extends}` / `{layout}` / `{embed}`.

use std::ops::Range;

/// Which template language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Dialect {
    #[default]
    Smarty,
    Latte,
}

/// Lexer options: the dialect and (Smarty) the tag delimiters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub dialect: Dialect,
    pub left: String,
    pub right: String,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            dialect: Dialect::Smarty,
            left: "{".into(),
            right: "}".into(),
        }
    }
}

impl Options {
    pub fn latte() -> Self {
        Options {
            dialect: Dialect::Latte,
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    /// The left delimiter (`{`, `{/`).
    Open,
    /// The right delimiter.
    Close,
    /// `{* … *}`.
    Comment,
    /// The tag name (`if`, `/if`, `include`).
    TagName,
    /// `$name`.
    Variable,
    /// A name after `.` / `->`.
    Property,
    /// A name after `|`.
    Modifier,
    /// A bare word (attribute names, constants, functions).
    Name,
    String,
    Number,
    Operator,
    Punctuation,
    Whitespace,
    /// Text inside `{literal}` … `{/literal}` (Smarty) or `{syntax off}`.
    Literal,
    /// A Latte `n:if` / `n:foreach` attribute name in HTML.
    NAttribute,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
}

/// Smarty built-in tags (functions and blocks).
pub const SMARTY_TAGS: &[&str] = &[
    "append",
    "assign",
    "block",
    "call",
    "capture",
    "config_load",
    "debug",
    "extends",
    "for",
    "foreach",
    "foreachelse",
    "function",
    "if",
    "elseif",
    "else",
    "include",
    "insert",
    "ldelim",
    "rdelim",
    "literal",
    "nocache",
    "section",
    "sectionelse",
    "setfilter",
    "strip",
    "while",
    "break",
    "continue",
    "counter",
    "cycle",
    "eval",
    "fetch",
    "html_checkboxes",
    "html_image",
    "html_options",
    "html_radios",
    "html_select_date",
    "html_select_time",
    "html_table",
    "mailto",
    "math",
    "textformat",
];

/// Smarty tags with a closing `{/tag}`.
pub const SMARTY_BLOCKS: &[&str] = &[
    "block",
    "capture",
    "for",
    "foreach",
    "function",
    "if",
    "literal",
    "nocache",
    "section",
    "setfilter",
    "strip",
    "while",
    "textformat",
];

/// Smarty variable modifiers.
pub const SMARTY_MODIFIERS: &[&str] = &[
    "capitalize",
    "cat",
    "count",
    "count_characters",
    "count_paragraphs",
    "count_sentences",
    "count_words",
    "date_format",
    "default",
    "escape",
    "from_charset",
    "indent",
    "json_encode",
    "lower",
    "nl2br",
    "number_format",
    "regex_replace",
    "replace",
    "spacify",
    "string_format",
    "strip",
    "strip_tags",
    "to_charset",
    "truncate",
    "unescape",
    "upper",
    "wordwrap",
    "noprint",
];

/// Latte tags.
pub const LATTE_TAGS: &[&str] = &[
    "block",
    "capture",
    "case",
    "contentType",
    "debugbreak",
    "default",
    "define",
    "do",
    "dump",
    "else",
    "elseif",
    "elseifset",
    "embed",
    "extends",
    "first",
    "for",
    "foreach",
    "if",
    "ifset",
    "ifchanged",
    "import",
    "include",
    "iterateWhile",
    "l",
    "last",
    "layout",
    "r",
    "sandbox",
    "sep",
    "spaceless",
    "switch",
    "syntax",
    "templatePrint",
    "templateType",
    "try",
    "rollback",
    "var",
    "varPrint",
    "varType",
    "while",
    "continueIf",
    "breakIf",
    "skipIf",
    "exitIf",
    "link",
    "plink",
    "control",
    "form",
    "input",
    "label",
    "translate",
    "_",
    "cache",
    "snippet",
    "snippetArea",
    "parameters",
    "trace",
];

/// Latte tags with a closing `{/tag}`.
pub const LATTE_BLOCKS: &[&str] = &[
    "block",
    "capture",
    "define",
    "embed",
    "first",
    "for",
    "foreach",
    "if",
    "ifset",
    "ifchanged",
    "iterateWhile",
    "last",
    "sandbox",
    "sep",
    "spaceless",
    "switch",
    "syntax",
    "try",
    "while",
    "form",
    "snippet",
    "snippetArea",
    "cache",
    "translate",
];

/// Latte filters.
pub const LATTE_FILTERS: &[&str] = &[
    "batch",
    "breakLines",
    "bytes",
    "capitalize",
    "ceil",
    "checkUrl",
    "clamp",
    "dataStream",
    "date",
    "escapeUrl",
    "explode",
    "filter",
    "first",
    "firstUpper",
    "floor",
    "group",
    "implode",
    "indent",
    "join",
    "last",
    "length",
    "localDate",
    "lower",
    "number",
    "padLeft",
    "padRight",
    "query",
    "random",
    "repeat",
    "replace",
    "replaceRE",
    "reverse",
    "round",
    "slice",
    "sort",
    "spaceless",
    "split",
    "strip",
    "stripHtml",
    "substr",
    "trim",
    "truncate",
    "upper",
    "webalize",
    "noescape",
];

/// Tags of `dialect`.
pub fn tags_of(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Smarty => SMARTY_TAGS,
        Dialect::Latte => LATTE_TAGS,
    }
}

/// Modifiers / filters of `dialect`.
pub fn modifiers_of(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Smarty => SMARTY_MODIFIERS,
        Dialect::Latte => LATTE_FILTERS,
    }
}

/// Block tags of `dialect`.
pub fn blocks_of(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Smarty => SMARTY_BLOCKS,
        Dialect::Latte => LATTE_BLOCKS,
    }
}

struct Lexer<'a> {
    src: &'a str,
    opts: &'a Options,
    pos: usize,
    out: Vec<Token>,
}

impl Lexer<'_> {
    fn push(&mut self, kind: Kind, start: usize, end: usize) {
        if end > start {
            // Merge adjacent text.
            if let Some(last) = self.out.last_mut() {
                if last.kind == kind && kind == Kind::Text && last.range.end == start {
                    last.range.end = end;
                    return;
                }
            }
            self.out.push(Token {
                kind,
                range: start..end,
            });
        }
    }

    /// Whether a tag starts at `at` (Smarty's auto-literal and Latte: `{`
    /// followed by whitespace is text).
    fn tag_starts(&self, at: usize) -> bool {
        let rest = &self.src[at..];
        if !rest.starts_with(self.opts.left.as_str()) {
            return false;
        }
        let after = &rest[self.opts.left.len()..];
        if self.opts.left == "{" {
            !after.is_empty() && !after.starts_with(char::is_whitespace)
        } else {
            !after.is_empty()
        }
    }

    fn run(&mut self) {
        let left = self.opts.left.clone();
        let right = self.opts.right.clone();
        let comment_open = format!("{left}*");
        let comment_close = format!("*{right}");
        let mut text_start = self.pos;
        while self.pos < self.src.len() {
            let at = self.pos;
            if self.src[at..].starts_with(&comment_open) {
                self.push(Kind::Text, text_start, at);
                let end = self.src[at + comment_open.len()..]
                    .find(&comment_close)
                    .map_or(self.src.len(), |i| {
                        at + comment_open.len() + i + comment_close.len()
                    });
                self.push(Kind::Comment, at, end);
                self.pos = end;
                text_start = end;
                continue;
            }
            if self.opts.dialect == Dialect::Latte && self.src[at..].starts_with("n:") {
                let prev = self.src[..at].chars().next_back();
                if prev.is_some_and(char::is_whitespace) {
                    let len = self.src[at + 2..]
                        .find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
                        .unwrap_or(self.src.len() - at - 2);
                    if len > 0 {
                        self.push(Kind::Text, text_start, at);
                        self.push(Kind::NAttribute, at, at + 2 + len);
                        self.pos = at + 2 + len;
                        text_start = self.pos;
                        continue;
                    }
                }
            }
            if self.tag_starts(at) {
                self.push(Kind::Text, text_start, at);
                let name = self.tag(at, &left, &right);
                text_start = self.pos;
                let raw = match (self.opts.dialect, name.as_str()) {
                    (Dialect::Smarty, "literal") => Some(format!("{left}/literal{right}")),
                    (Dialect::Latte, "syntax") => Some(format!("{left}/syntax{right}")),
                    _ => None,
                };
                if let Some(close) = raw {
                    let end = self.src[self.pos..]
                        .find(&close)
                        .map_or(self.src.len(), |i| self.pos + i);
                    self.push(Kind::Literal, self.pos, end);
                    self.pos = end;
                    text_start = end;
                }
                continue;
            }
            self.pos += self.src[at..].chars().next().map_or(1, char::len_utf8);
        }
        self.push(Kind::Text, text_start, self.src.len());
    }

    /// Lexes one tag at `at`; returns its name.
    fn tag(&mut self, at: usize, left: &str, right: &str) -> String {
        let src = self.src;
        let mut i = at + left.len();
        let closing = src[i..].starts_with('/');
        if closing {
            i += 1;
        }
        self.push(Kind::Open, at, i);
        // The tag name.
        let mut name = String::new();
        let name_end = src[i..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map_or(src.len(), |n| i + n);
        if name_end > i && !src[i..].starts_with(|c: char| c.is_ascii_digit()) {
            name = src[i..name_end].to_string();
            self.push(Kind::TagName, i, name_end);
            i = name_end;
        }
        let mut prev_kind: Option<Kind> = None;
        while i < src.len() {
            if src[i..].starts_with(right) {
                self.push(Kind::Close, i, i + right.len());
                self.pos = i + right.len();
                return name;
            }
            let c = src[i..].chars().next().unwrap_or(' ');
            let start = i;
            let kind;
            if c == '\n' && self.opts.dialect == Dialect::Latte && right == "}" {
                // Latte tags do not span lines: stop.
                self.pos = i;
                return name;
            }
            if c.is_whitespace() {
                i += src[i..]
                    .find(|c: char| !c.is_whitespace())
                    .unwrap_or(src.len() - i);
                kind = Kind::Whitespace;
            } else if c == '$' {
                i += 1 + src[i + 1..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(src.len() - i - 1);
                kind = Kind::Variable;
            } else if c == '\'' || c == '"' {
                let mut j = i + 1;
                let bytes = src.as_bytes();
                while j < src.len() && bytes[j] != c as u8 {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                i = (j + 1).min(src.len());
                kind = Kind::String;
            } else if c.is_ascii_digit() {
                i += src[i..]
                    .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .unwrap_or(src.len() - i);
                kind = Kind::Number;
            } else if c.is_alphabetic() || c == '_' {
                i += src[i..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\'))
                    .unwrap_or(src.len() - i);
                kind = match prev_kind {
                    Some(Kind::Operator) if src[..start].ends_with('|') => Kind::Modifier,
                    Some(Kind::Punctuation)
                        if src[..start].ends_with('.') || src[..start].ends_with("->") =>
                    {
                        Kind::Property
                    }
                    _ => Kind::Name,
                };
            } else if c == '|' {
                i += 1;
                kind = Kind::Operator;
            } else if src[i..].starts_with("->") {
                i += 2;
                kind = Kind::Punctuation;
            } else if matches!(c, '.' | ',' | '(' | ')' | '[' | ']' | ':' | ';' | '@') {
                i += c.len_utf8();
                kind = Kind::Punctuation;
            } else {
                i += c.len_utf8();
                kind = Kind::Operator;
            }
            self.push(kind, start, i);
            if kind != Kind::Whitespace {
                prev_kind = Some(kind);
            }
        }
        self.pos = src.len();
        name
    }
}

/// Lexes `src`: the tokens cover the text without gaps.
pub fn tokenize(src: &str, opts: &Options) -> Vec<Token> {
    let mut lx = Lexer {
        src,
        opts,
        pos: 0,
        out: Vec::new(),
    };
    if opts.left.is_empty() || opts.right.is_empty() {
        return vec![Token {
            kind: Kind::Text,
            range: 0..src.len(),
        }];
    }
    lx.run();
    lx.out
}

/// A tag: `{name …}` or `{/name}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub closing: bool,
    /// The whole tag, delimiters included.
    pub range: Range<usize>,
    pub name_range: Range<usize>,
}

/// The tags of a token stream.
pub fn tags(src: &str, tokens: &[Token]) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind == Kind::Open {
            let open = &tokens[i];
            let closing = src[open.range.clone()].ends_with('/');
            let end = tokens[i..]
                .iter()
                .position(|t| t.kind == Kind::Close)
                .map_or(tokens.len() - 1, |p| i + p);
            if let Some(name) = tokens.get(i + 1).filter(|t| t.kind == Kind::TagName) {
                out.push(Tag {
                    name: src[name.range.clone()].to_string(),
                    closing,
                    range: open.range.start..tokens[end].range.end,
                    name_range: name.range.clone(),
                });
            }
            i = end + 1;
            continue;
        }
        i += 1;
    }
    out
}

/// A block: opening and closing tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub open: Range<usize>,
    pub close: Range<usize>,
}

/// Blocks and unmatched tags (`(range, message)`).
pub fn blocks(
    src: &str,
    tokens: &[Token],
    dialect: Dialect,
) -> (Vec<Block>, Vec<(Range<usize>, String)>) {
    let block_tags = blocks_of(dialect);
    let mut stack: Vec<Tag> = Vec::new();
    let mut blocks = Vec::new();
    let mut problems = Vec::new();
    for tag in tags(src, tokens) {
        if tag.closing {
            match stack.iter().rposition(|t| t.name == tag.name) {
                Some(p) => {
                    for unclosed in stack.drain(p + 1..) {
                        problems.push((
                            unclosed.range,
                            format!("'{{{}}}' is not closed", unclosed.name),
                        ));
                    }
                    let open = stack.pop().expect("matched tag");
                    blocks.push(Block {
                        name: tag.name.clone(),
                        open: open.range,
                        close: tag.range,
                    });
                }
                None => problems.push((
                    tag.range.clone(),
                    format!("'{{/{}}}' has no opening tag", tag.name),
                )),
            }
        } else if block_tags.contains(&tag.name.as_str()) {
            // `{block name="x"/}`-style self closing and Latte's `{block x /}`.
            let text = &src[tag.range.clone()];
            if !text.trim_end_matches('}').trim_end().ends_with('/') {
                stack.push(tag);
            }
        }
    }
    for unclosed in stack {
        // Latte's `{block}` / `{define}` may be used without closing at the end.
        if dialect == Dialect::Latte && matches!(unclosed.name.as_str(), "block" | "define") {
            continue;
        }
        problems.push((
            unclosed.range,
            format!("'{{{}}}' is not closed", unclosed.name),
        ));
    }
    (blocks, problems)
}

/// A template reference: `{include file='x.tpl'}`, `{include 'x.latte'}`,
/// `{extends 'base.tpl'}`, `{layout '@layout.latte'}`, `{embed …}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateReference {
    pub name: String,
    /// The name inside the quotes.
    pub range: Range<usize>,
}

pub fn template_references(src: &str, tokens: &[Token]) -> Vec<TemplateReference> {
    let mut out = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if t.kind != Kind::TagName
            || !matches!(
                &src[t.range.clone()],
                "include" | "extends" | "layout" | "embed" | "import" | "sandbox" | "config_load"
            )
        {
            continue;
        }
        // The first string in the tag (`file='x'` or positional).
        for u in &tokens[i + 1..] {
            match u.kind {
                Kind::Close | Kind::Open => break,
                Kind::String => {
                    let start = u.range.start + 1;
                    let end = (u.range.end - 1).max(start);
                    let name = &src[start..end];
                    // Smarty's `file='string:…'` resources are not files.
                    if !name.contains(':') || name.starts_with("file:") {
                        out.push(TemplateReference {
                            name: name.trim_start_matches("file:").to_string(),
                            range: start..end,
                        });
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    out
}

/// The template a reference points to: relative to the including file's
/// directory, then to each of `dirs`.
pub fn template_path(
    from: &std::path::Path,
    dirs: &[std::path::PathBuf],
    name: &str,
) -> Option<std::path::PathBuf> {
    let name = name.trim_start_matches('@');
    std::iter::once(
        from.parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default(),
    )
    .chain(dirs.iter().cloned())
    .map(|d| d.join(name))
    .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str, opts: &Options) -> Vec<(Kind, String)> {
        tokenize(src, opts)
            .into_iter()
            .filter(|t| t.kind != Kind::Whitespace)
            .map(|t| (t.kind, src[t.range].to_string()))
            .collect()
    }

    #[test]
    fn smarty_tokens_are_lossless() {
        let src = "<h1>{$page.title|upper|truncate:30}</h1>\n{* note *}\n{if $user->admin}{include file='admin.tpl'}{/if}\n<script>var a = { b: 1 };</script>\n{literal}{$raw}{/literal}";
        let tokens = tokenize(src, &Options::default());
        let joined: String = tokens.iter().map(|t| &src[t.range.clone()]).collect();
        assert_eq!(joined, src);
        let k = kinds(src, &Options::default());
        assert!(k.contains(&(Kind::Variable, "$page".into())));
        assert!(k.contains(&(Kind::Property, "title".into())));
        assert!(k.contains(&(Kind::Modifier, "upper".into())));
        assert!(k.contains(&(Kind::Modifier, "truncate".into())));
        assert!(k.contains(&(Kind::Comment, "{* note *}".into())));
        assert!(k.contains(&(Kind::TagName, "if".into())));
        assert!(k.contains(&(Kind::Property, "admin".into())));
        assert!(k.contains(&(Kind::String, "'admin.tpl'".into())));
        assert!(k.contains(&(Kind::Literal, "{$raw}".into())));
        // `{ b: 1 }` in JavaScript is text (auto-literal).
        assert!(k
            .iter()
            .any(|(kind, t)| *kind == Kind::Text && t.contains("{ b: 1 }")));
        let refs = template_references(src, &tokens);
        assert_eq!(refs[0].name, "admin.tpl");
        assert_eq!(&src[refs[0].range.clone()], "admin.tpl");
        let (blocks, problems) = blocks(src, &tokens, Dialect::Smarty);
        assert_eq!(
            blocks.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
            ["if", "literal"]
        );
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn custom_delimiters_and_problems() {
        let opts = Options {
            left: "<!--{".into(),
            right: "}-->".into(),
            ..Default::default()
        };
        let src = "<p><!--{$name}--></p><!--{foreach $items as $i}--><!--{/if}-->";
        let k = kinds(src, &opts);
        assert!(k.contains(&(Kind::Open, "<!--{".into())));
        assert!(k.contains(&(Kind::Variable, "$name".into())));
        assert!(k.contains(&(Kind::Close, "}-->".into())));
        let tokens = tokenize(src, &opts);
        let (_, problems) = blocks(src, &tokens, Dialect::Smarty);
        let messages: Vec<&str> = problems.iter().map(|p| p.1.as_str()).collect();
        assert_eq!(
            messages,
            ["'{/if}' has no opening tag", "'{foreach}' is not closed"]
        );
    }

    #[test]
    fn latte_tags_filters_and_n_attributes() {
        let src = "{layout '@layout.latte'}\n{block content}\n<ul n:if=\"$items\">{foreach $items as $item}<li>{$item->name|upper}</li>{/foreach}</ul>\n{include 'parts/footer.latte', year: 2025}\n";
        let opts = Options::latte();
        let k = kinds(src, &opts);
        assert!(k.contains(&(Kind::NAttribute, "n:if".into())));
        assert!(k.contains(&(Kind::Modifier, "upper".into())));
        assert!(k.contains(&(Kind::TagName, "layout".into())));
        let tokens = tokenize(src, &opts);
        let names: Vec<String> = template_references(src, &tokens)
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, ["@layout.latte", "parts/footer.latte"]);
        let (blocks, problems) = blocks(src, &tokens, Dialect::Latte);
        assert_eq!(blocks.len(), 1);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
