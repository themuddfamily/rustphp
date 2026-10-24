//! Twig (`.twig`, `.html.twig`): a lossless lexer for template text, `{{ … }}`
//! output, `{% … %}` tags (also with `-`/`~` whitespace control) and
//! `{# … #}` comments, with the expressions inside split into names,
//! filters, functions, tests, properties, strings, numbers, operators and
//! punctuation; the tag block structure (`block`/`endblock`, `for`/`endfor`,
//! …) for folding and diagnostics; and the template references of
//! `extends`, `include`, `embed`, `import`, `from`, `use` and the
//! `include()`/`source()` functions.

use std::ops::Range;

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TwigKind {
    Text,
    /// `{%`, `{%-`, `{%~`.
    TagOpen,
    /// `%}`, `-%}`, `~%}`.
    TagClose,
    /// `{{`, `{{-`, `{{~`.
    VarOpen,
    /// `}}`, `-}}`, `~}}`.
    VarClose,
    /// `{# … #}`.
    Comment,
    /// The tag's name (`for`, `endblock`).
    TagName,
    /// Expression keywords and operators spelled as words (`in`, `is`,
    /// `not`, `and`, `true`, `null`, …).
    Keyword,
    Name,
    /// A name after `|`.
    Filter,
    /// A name followed by `(` (not after `|`).
    Function,
    /// A name after `is` / `is not`.
    Test,
    /// A name after `.`.
    Property,
    String,
    Number,
    Operator,
    Punctuation,
    Whitespace,
    /// Text inside `{% verbatim %}` … `{% endverbatim %}`.
    Verbatim,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwigToken {
    pub kind: TwigKind,
    pub range: Range<usize>,
}

/// Core and Symfony tags.
pub const TAGS: &[&str] = &[
    "apply",
    "endapply",
    "autoescape",
    "endautoescape",
    "block",
    "endblock",
    "cache",
    "endcache",
    "deprecated",
    "do",
    "embed",
    "endembed",
    "extends",
    "flush",
    "for",
    "else",
    "endfor",
    "from",
    "guard",
    "endguard",
    "if",
    "elseif",
    "endif",
    "import",
    "include",
    "macro",
    "endmacro",
    "sandbox",
    "endsandbox",
    "set",
    "endset",
    "types",
    "use",
    "verbatim",
    "endverbatim",
    "with",
    "endwith",
    "trans",
    "endtrans",
    "trans_default_domain",
    "form_theme",
    "stopwatch",
    "endstopwatch",
    "dump",
    "spaceless",
    "endspaceless",
    "filter",
    "endfilter",
];

/// Core and Symfony filters.
pub const FILTERS: &[&str] = &[
    "abs",
    "batch",
    "capitalize",
    "column",
    "convert_encoding",
    "country_name",
    "currency_name",
    "currency_symbol",
    "data_uri",
    "date",
    "date_modify",
    "default",
    "escape",
    "e",
    "filter",
    "find",
    "first",
    "format",
    "format_currency",
    "format_date",
    "format_datetime",
    "format_number",
    "format_time",
    "html_to_markdown",
    "inky_to_html",
    "inline_css",
    "join",
    "json_encode",
    "keys",
    "language_name",
    "last",
    "length",
    "locale_name",
    "lower",
    "map",
    "markdown_to_html",
    "merge",
    "nl2br",
    "number_format",
    "raw",
    "reduce",
    "replace",
    "reverse",
    "round",
    "shuffle",
    "slice",
    "slug",
    "sort",
    "spaceless",
    "split",
    "striptags",
    "timezone_name",
    "title",
    "trim",
    "u",
    "upper",
    "url_encode",
    "trans",
    "humanize",
    "yaml_encode",
    "yaml_dump",
    "abbr_class",
    "abbr_method",
    "format_args",
    "file_excerpt",
    "file_link",
    "serialize",
    "sanitize_html",
    "plural",
    "singular",
];

/// Core and Symfony functions.
pub const FUNCTIONS: &[&str] = &[
    "attribute",
    "block",
    "constant",
    "cycle",
    "date",
    "dump",
    "enum",
    "enum_cases",
    "html_classes",
    "html_cva",
    "include",
    "max",
    "min",
    "parent",
    "random",
    "range",
    "source",
    "country_names",
    "country_timezones",
    "currency_names",
    "language_names",
    "locale_names",
    "script_names",
    "timezone_names",
    "template_from_string",
    "path",
    "url",
    "asset",
    "asset_version",
    "absolute_url",
    "relative_path",
    "csrf_token",
    "is_granted",
    "is_granted_for_user",
    "logout_path",
    "logout_url",
    "form",
    "form_start",
    "form_end",
    "form_widget",
    "form_errors",
    "form_label",
    "form_help",
    "form_row",
    "form_rest",
    "field_name",
    "field_value",
    "field_label",
    "field_help",
    "field_errors",
    "field_choices",
    "render",
    "render_esi",
    "controller",
    "fragment_uri",
    "impersonation_exit_path",
    "impersonation_exit_url",
    "importmap",
    "t",
    "ux_icon",
    "encore_entry_link_tags",
    "encore_entry_script_tags",
    "workflow_can",
    "workflow_transitions",
];

/// Core tests.
pub const TESTS: &[&str] = &[
    "constant",
    "defined",
    "divisible",
    "empty",
    "even",
    "iterable",
    "null",
    "none",
    "odd",
    "same",
    "sequence",
    "mapping",
    "true",
    "false",
];

const WORD_OPERATORS: &[&str] = &[
    "and",
    "or",
    "not",
    "in",
    "is",
    "matches",
    "starts",
    "ends",
    "with",
    "b-and",
    "b-or",
    "b-xor",
    "xor",
    "true",
    "false",
    "null",
    "none",
    "if",
    "else",
    "as",
    "only",
    "ignore",
    "missing",
    "from",
    "import",
    "same",
    "divisible",
    "by",
    "defined",
];

/// Tags that open a block and the tag closing it.
const PAIRS: &[(&str, &str)] = &[
    ("apply", "endapply"),
    ("autoescape", "endautoescape"),
    ("block", "endblock"),
    ("cache", "endcache"),
    ("embed", "endembed"),
    ("for", "endfor"),
    ("guard", "endguard"),
    ("if", "endif"),
    ("macro", "endmacro"),
    ("sandbox", "endsandbox"),
    ("set", "endset"),
    ("verbatim", "endverbatim"),
    ("with", "endwith"),
    ("trans", "endtrans"),
    ("stopwatch", "endstopwatch"),
    ("spaceless", "endspaceless"),
    ("filter", "endfilter"),
];

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

/// Tokenizes a Twig template.
pub fn tokenize(src: &str) -> Vec<TwigToken> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text_start = 0;
    let push = |out: &mut Vec<TwigToken>, kind: TwigKind, range: Range<usize>| {
        if range.start < range.end {
            out.push(TwigToken { kind, range });
        }
    };
    while i + 1 < bytes.len() {
        if bytes[i] != b'{' || !matches!(bytes[i + 1], b'{' | b'%' | b'#') {
            i += 1;
            continue;
        }
        push(&mut out, TwigKind::Text, text_start..i);
        let kind = bytes[i + 1];
        if kind == b'#' {
            let end = find(bytes, i + 2, b"#}").map_or(bytes.len(), |e| e + 2);
            push(&mut out, TwigKind::Comment, i..end);
            i = end;
            text_start = i;
            continue;
        }
        let mut open_end = i + 2;
        if matches!(bytes.get(open_end), Some(b'-' | b'~')) {
            open_end += 1;
        }
        push(
            &mut out,
            if kind == b'%' {
                TwigKind::TagOpen
            } else {
                TwigKind::VarOpen
            },
            i..open_end,
        );
        let close: &[u8] = if kind == b'%' { b"%}" } else { b"}}" };
        let (body_end, close_range) = match find_close(bytes, open_end, close) {
            Some(c) => {
                let start = if c > open_end && matches!(bytes[c - 1], b'-' | b'~') {
                    c - 1
                } else {
                    c
                };
                (start, Some(start..c + 2))
            }
            None => (bytes.len(), None),
        };
        let first_tag = expression(src, open_end..body_end, kind == b'%', &mut out);
        if let Some(r) = close_range {
            push(
                &mut out,
                if kind == b'%' {
                    TwigKind::TagClose
                } else {
                    TwigKind::VarClose
                },
                r.clone(),
            );
            i = r.end;
        } else {
            i = bytes.len();
        }
        // `{% verbatim %}…{% endverbatim %}`: raw text.
        if first_tag.as_deref() == Some("verbatim") {
            let end = verbatim_end(bytes, i);
            push(&mut out, TwigKind::Verbatim, i..end);
            i = end;
        }
        text_start = i;
    }
    push(&mut out, TwigKind::Text, text_start..bytes.len());
    out
}

/// The closing delimiter after `from`, skipping strings.
fn find_close(bytes: &[u8], from: usize, close: &[u8]) -> Option<usize> {
    let mut i = from;
    let mut quote = 0u8;
    while i + 1 < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
        } else if b == b'\'' || b == b'"' {
            quote = b;
        } else if bytes[i..].starts_with(close) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Start of the `{% endverbatim %}` tag after `from` (or the end).
fn verbatim_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while let Some(p) = find(bytes, i, b"{%") {
        let mut j = p + 2;
        while j < bytes.len() && matches!(bytes[j], b'-' | b'~' | b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        if bytes[j..].starts_with(b"endverbatim") {
            return p;
        }
        i = p + 2;
    }
    bytes.len()
}

/// Tokenizes an expression in `range` (a tag's when `tag`): returns the tag
/// name.
fn expression(
    src: &str,
    range: Range<usize>,
    tag: bool,
    out: &mut Vec<TwigToken>,
) -> Option<String> {
    let bytes = src.as_bytes();
    let mut i = range.start;
    let mut tag_name: Option<String> = None;
    // What the previous significant token was, for name classification.
    let mut prev: Option<(TwigKind, &str)> = None;
    // After `is` (or `is not`): the next name is a test.
    let mut after_is = false;
    while i < range.end {
        let b = bytes[i];
        let start = i;
        let (kind, end) = if b.is_ascii_whitespace() {
            let mut j = i;
            while j < range.end && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            (TwigKind::Whitespace, j)
        } else if b == b'\'' || b == b'"' {
            let mut j = i + 1;
            while j < range.end && bytes[j] != b {
                if bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            (TwigKind::String, (j + 1).min(range.end))
        } else if b.is_ascii_digit() {
            let mut j = i;
            while j < range.end
                && (bytes[j].is_ascii_digit() || bytes[j] == b'.' || bytes[j] == b'_')
            {
                // `1..5` is a range operator, not a decimal point.
                if bytes[j] == b'.' && bytes.get(j + 1) == Some(&b'.') {
                    break;
                }
                j += 1;
            }
            (TwigKind::Number, j)
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i;
            while j < range.end && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            // `b-and`, `b-or`, `b-xor`.
            if &src[i..j] == "b" && bytes.get(j) == Some(&b'-') {
                let mut k = j + 1;
                while k < range.end && bytes[k].is_ascii_alphabetic() {
                    k += 1;
                }
                if WORD_OPERATORS.contains(&&src[i..k]) {
                    j = k;
                }
            }
            let word = &src[i..j];
            let next = bytes[j..range.end]
                .iter()
                .find(|c| !c.is_ascii_whitespace())
                .copied();
            let kind = if tag && tag_name.is_none() {
                tag_name = Some(word.to_string());
                TwigKind::TagName
            } else {
                match prev {
                    Some((TwigKind::Operator, "|")) => TwigKind::Filter,
                    Some((TwigKind::Punctuation, ".")) => TwigKind::Property,
                    _ if after_is && word == "not" => TwigKind::Keyword,
                    _ if after_is && (TESTS.contains(&word) || !WORD_OPERATORS.contains(&word)) => {
                        TwigKind::Test
                    }
                    _ if WORD_OPERATORS.contains(&word) => TwigKind::Keyword,
                    _ if next == Some(b'(') => TwigKind::Function,
                    _ => TwigKind::Name,
                }
            };
            (kind, j)
        } else {
            let two = &src[i..(i + 2).min(range.end)];
            let len = if ["==", "!=", "<=", ">=", "..", "//", "**", "??", "?:", "=>"].contains(&two)
            {
                2
            } else {
                1
            };
            let text = &src[i..i + len];
            let kind = if matches!(text, "(" | ")" | "[" | "]" | "{" | "}" | "," | ":" | ".") {
                TwigKind::Punctuation
            } else {
                TwigKind::Operator
            };
            (kind, i + len)
        };
        let end = end.max(start + 1).min(range.end);
        out.push(TwigToken {
            kind,
            range: start..end,
        });
        if kind != TwigKind::Whitespace {
            let text = &src[start..end];
            after_is = kind == TwigKind::Keyword && (text == "is" || (text == "not" && after_is));
            prev = Some((kind, text));
        }
        i = end;
    }
    tag_name
}

/// A paired tag block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwigBlock {
    pub name: String,
    /// The opening tag (`{% … %}`) range.
    pub open: Range<usize>,
    /// The closing tag's range.
    pub close: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwigProblem {
    pub range: Range<usize>,
    pub message: String,
}

/// Each tag: `(name, whole tag range, expression tokens range in `tokens`)`.
fn tags(src: &str, tokens: &[TwigToken]) -> Vec<(String, Range<usize>, Range<usize>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind == TwigKind::TagOpen {
            let start = tokens[i].range.start;
            let mut j = i + 1;
            let mut name = String::new();
            while j < tokens.len()
                && tokens[j].kind != TwigKind::TagClose
                && tokens[j].kind != TwigKind::TagOpen
            {
                if tokens[j].kind == TwigKind::TagName {
                    name = src[tokens[j].range.clone()].to_string();
                }
                j += 1;
            }
            let end = tokens
                .get(j)
                .filter(|t| t.kind == TwigKind::TagClose)
                .map_or(tokens[j.min(tokens.len()) - 1].range.end, |t| t.range.end);
            out.push((name, start..end, i + 1..j));
            i = j;
        }
        i += 1;
    }
    out
}

/// Paired blocks (by opening offset) and unbalanced tags. `{% set x = 1 %}`
/// and `{% block title 'x' %}` (inline forms) open no block.
pub fn blocks(src: &str, tokens: &[TwigToken]) -> (Vec<TwigBlock>, Vec<TwigProblem>) {
    let mut stack: Vec<TwigBlock> = Vec::new();
    let mut done = Vec::new();
    let mut problems = Vec::new();
    for (name, range, body) in tags(src, tokens) {
        let significant: Vec<&TwigToken> = tokens[body.clone()]
            .iter()
            .filter(|t| t.kind != TwigKind::Whitespace)
            .collect();
        let inline = match name.as_str() {
            "set" => significant.iter().any(|t| &src[t.range.clone()] == "="),
            // `{% block name value %}`: more than the name.
            "block" => significant.len() > 2,
            _ => false,
        };
        if !inline && PAIRS.iter().any(|(open, _)| *open == name) {
            stack.push(TwigBlock {
                name: name.clone(),
                open: range,
                close: None,
            });
            continue;
        }
        let Some((opener, _)) = PAIRS.iter().find(|(_, close)| *close == name) else {
            continue;
        };
        match stack.iter().rposition(|b| b.name == *opener) {
            Some(pos) => {
                while stack.len() > pos + 1 {
                    let b = stack.pop().unwrap_or_else(|| unreachable!());
                    problems.push(TwigProblem {
                        range: b.open.clone(),
                        message: format!("{{% {} %}} is not closed", b.name),
                    });
                    done.push(b);
                }
                let mut b = stack.pop().unwrap_or_else(|| unreachable!());
                b.close = Some(range);
                done.push(b);
            }
            None => problems.push(TwigProblem {
                range,
                message: format!("{{% {name} %}} without {{% {opener} %}}"),
            }),
        }
    }
    for b in stack {
        problems.push(TwigProblem {
            range: b.open.clone(),
            message: format!("{{% {} %}} is not closed", b.name),
        });
        done.push(b);
    }
    for t in tokens {
        if matches!(t.kind, TwigKind::TagOpen | TwigKind::VarOpen) {
            let closed = tokens.iter().any(|c| {
                c.range.start > t.range.start
                    && matches!(c.kind, TwigKind::TagClose | TwigKind::VarClose)
            });
            if !closed {
                problems.push(TwigProblem {
                    range: t.range.clone(),
                    message: "Unclosed delimiter".into(),
                });
            }
        }
    }
    done.sort_by_key(|b| b.open.start);
    (done, problems)
}

/// A reference to another template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateReference {
    /// As written (`base.html.twig`, `@App/layout.html.twig`).
    pub name: String,
    /// Inside the quotes.
    pub range: Range<usize>,
}

/// Templates named by `extends`, `include`, `embed`, `import`, `from`,
/// `use`, `form_theme` and the `include()` / `source()` functions.
pub fn template_references(src: &str, tokens: &[TwigToken]) -> Vec<TemplateReference> {
    let mut out = Vec::new();
    let mut current_tag: Option<String> = None;
    let mut prev_function: Option<String> = None;
    for t in tokens {
        match t.kind {
            TwigKind::TagName => current_tag = Some(src[t.range.clone()].to_string()),
            TwigKind::TagClose | TwigKind::VarClose => current_tag = None,
            TwigKind::Function => prev_function = Some(src[t.range.clone()].to_string()),
            TwigKind::String => {
                let in_tag = current_tag.as_deref().is_some_and(|tag| {
                    matches!(
                        tag,
                        "extends" | "include" | "embed" | "import" | "from" | "use" | "form_theme"
                    )
                });
                let in_function = prev_function
                    .as_deref()
                    .is_some_and(|f| f == "include" || f == "source");
                let text = &src[t.range.clone()];
                if (in_tag || in_function) && text.len() >= 2 {
                    let inner = t.range.start + 1..t.range.end - 1;
                    let name = src[inner.clone()].to_string();
                    if name.contains(".twig") || name.ends_with(".html") || name.contains('/') {
                        out.push(TemplateReference { name, range: inner });
                    }
                }
                prev_function = None;
            }
            TwigKind::Whitespace | TwigKind::Punctuation => {}
            _ => prev_function = None,
        }
    }
    out
}

/// Resolves a template name against template directories (`templates/`,
/// Symfony bundles' `@Name/…` are not resolved).
pub fn template_path(dirs: &[std::path::PathBuf], name: &str) -> Option<std::path::PathBuf> {
    if name.starts_with('@') {
        return None;
    }
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{% extends \"base.html.twig\" %}\n{% import 'macros.twig' as m %}\n{% block body %}\n  <h1 class=\"{{ cls }}\">{{ page.title|upper|default('x') }}</h1>\n  {# comment #}\n  {%- for user in users if user.active -%}\n    {{ include('row.html.twig', {u: user}) }}\n    {% if user is defined and user.age is divisible by(3) %}x{% endif %}\n  {% endfor %}\n  {% set total = 1..5 %}\n  {% verbatim %}{{ not parsed }}{% endverbatim %}\n{% endblock %}\n";

    fn kinds(src: &str) -> Vec<(TwigKind, &str)> {
        tokenize(src)
            .into_iter()
            .map(|t| (t.kind, &src[t.range]))
            .collect()
    }

    #[test]
    fn lexes_losslessly_with_expression_kinds() {
        let tokens = tokenize(SAMPLE);
        let mut end = 0;
        for t in &tokens {
            assert_eq!(t.range.start, end, "{t:?}");
            end = t.range.end;
        }
        assert_eq!(end, SAMPLE.len());
        let k = kinds(SAMPLE);
        for expected in [
            (TwigKind::TagName, "extends"),
            (TwigKind::String, "\"base.html.twig\""),
            (TwigKind::Name, "page"),
            (TwigKind::Property, "title"),
            (TwigKind::Filter, "upper"),
            (TwigKind::Filter, "default"),
            (TwigKind::Comment, "{# comment #}"),
            (TwigKind::TagOpen, "{%-"),
            (TwigKind::TagClose, "-%}"),
            (TwigKind::Keyword, "in"),
            (TwigKind::Function, "include"),
            (TwigKind::Test, "defined"),
            (TwigKind::Keyword, "and"),
            (TwigKind::Number, "1"),
            (TwigKind::Operator, ".."),
            (TwigKind::Verbatim, "{{ not parsed }}"),
        ] {
            assert!(k.contains(&expected), "{expected:?} in {k:?}");
        }
        for junk in ["{{", "{% if", "{#", "{{ 'x", "{", "{% verbatim %}x"] {
            let t = tokenize(junk);
            assert_eq!(t.last().map_or(0, |t| t.range.end), junk.len(), "{junk}");
        }
    }

    #[test]
    fn pairs_blocks_and_finds_references() {
        let tokens = tokenize(SAMPLE);
        let (blocks, problems) = blocks(SAMPLE, &tokens);
        assert!(problems.is_empty(), "{problems:?}");
        let names: Vec<&str> = blocks.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["block", "for", "if", "verbatim"]);
        let refs = template_references(SAMPLE, &tokens);
        let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["base.html.twig", "macros.twig", "row.html.twig"]);
        assert_eq!(&SAMPLE[refs[0].range.clone()], "base.html.twig");
        let src = "{% block a %}{% for x in y %}{% endblock %}{% endif %}{{ open";
        let (_, problems) = super::blocks(src, &tokenize(src));
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "{% for %} is not closed",
                "{% endif %} without {% if %}",
                "Unclosed delimiter"
            ]
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("base.html.twig"), "").unwrap();
        assert!(template_path(&[dir.path().to_path_buf()], "base.html.twig").is_some());
        assert!(template_path(&[dir.path().to_path_buf()], "@App/x.twig").is_none());
    }
}
