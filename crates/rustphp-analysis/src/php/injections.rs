//! Languages injected into PHP string literals and heredocs (roadmap "PHP
//! language injections (P5)"):
//!
//! - SQL in the query arguments of PDO, mysqli, pg_*, Doctrine DBAL and the
//!   Laravel query builder (`DB::raw`, `whereRaw`, `selectRaw`, …); calls
//!   with generic names (`query`, `select`, `prepare`) only when the text
//!   starts like SQL.
//! - Regular expressions in `preg_*` patterns, without their delimiters
//!   and modifiers (`x` makes the pattern verbose).
//! - JSON in `json_decode()`, XPath in `DOMXPath::query()/evaluate()` and
//!   `SimpleXMLElement::xpath()`, HTML in strings that look like markup.
//! - Heredocs and nowdocs by label (`<<<SQL`, `<<<HTML`, `<<<JSON`,
//!   `<<<XML`, `<<<JS`, `<<<CSS`).
//! - `/** @lang SQL */`, `/* language=SQL */` or `// language=SQL` before
//!   the string or its statement; `#[Language('SQL')]` on a parameter of a
//!   function or method declared in the same file.
//! - User rules (Settings › Language Injections): a function or method
//!   name with a parameter index, or a text prefix with file masks.
//!
//! Offsets are host offsets; [`highlight_text`] keeps them 1:1 (escapes as
//! written, interpolations blanked) and [`decode`] yields the runtime text.

use std::collections::HashMap;
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::{compact_text, NameContext};
use rustphp_settings::editor_pages::InjectionRule;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

/// How the host literal is written (decoding and re-encoding differ).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LiteralKind {
    Single,
    Double,
    Heredoc,
    Nowdoc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpInjection {
    /// The whole literal (quotes, heredoc markers).
    pub literal: TextRange,
    /// The injected text (inside quotes / heredoc markers / regex delimiters).
    pub content: TextRange,
    /// Lower-case language name: `sql`, `regex`, `html`, `css`, `javascript`,
    /// `json`, `xml`, `xpath`.
    pub language: String,
    /// Regex `x` modifier.
    pub verbose: bool,
    /// Interpolated variables and expressions inside `content`.
    pub interpolations: Vec<TextRange>,
    pub kind: LiteralKind,
    /// Indentation removed from each line of a PHP 7.3+ indented heredoc.
    pub heredoc_indent: usize,
}

const MAX_SOURCE: usize = 2 * 1024 * 1024;
const MAX_INJECTIONS: usize = 512;

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

/// A normalised language name, or `None` for unknown ones.
pub fn language_name(text: &str) -> Option<&'static str> {
    Some(
        match text
            .trim()
            .trim_matches(['\'', '"'])
            .to_ascii_lowercase()
            .as_str()
        {
            "sql" | "mysql" | "postgresql" | "pgsql" | "sqlite" | "tsql" | "plsql" => "sql",
            "regexp" | "regex" | "pcre" | "php regexp" => "regex",
            "html" | "htm" => "html",
            "css" => "css",
            "js" | "javascript" | "ecmascript" => "javascript",
            "json" => "json",
            "xml" => "xml",
            "xpath" => "xpath",
            _ => return None,
        },
    )
}

/// A string node's literal shape: (literal, content, kind, interpolations, heredoc label).
struct Literal {
    literal: TextRange,
    content: TextRange,
    kind: LiteralKind,
    interpolations: Vec<TextRange>,
    label: Option<String>,
    heredoc_indent: usize,
}

fn literal_of(node: &PhpSyntaxNode, source: &str) -> Option<Literal> {
    let range = node.text_range();
    let interpolations = || -> Vec<TextRange> {
        node.children()
            .filter(|c| kind(c) != Some(N::Error))
            .map(|c| c.text_range())
            .chain(
                node.children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| t.kind().token() == Some(T::Variable))
                    .map(|t| t.text_range()),
            )
            .collect()
    };
    match kind(node)? {
        N::Literal => {
            let token = ast::Literal::cast(node.clone())?.token()?;
            if token.kind().token() != Some(T::ConstantEncapsedString) {
                return None;
            }
            let text = token.text();
            let quote_at = text.find(['\'', '"'])?;
            let kind = if text[quote_at..].starts_with('\'') {
                LiteralKind::Single
            } else {
                LiteralKind::Double
            };
            let r = token.text_range();
            if text.len() < quote_at + 2 {
                return None;
            }
            Some(Literal {
                literal: r,
                content: TextRange::new(
                    r.start() + TextSize::from(quote_at as u32 + 1),
                    r.end() - TextSize::from(1),
                ),
                kind,
                interpolations: Vec::new(),
                label: None,
                heredoc_indent: 0,
            })
        }
        N::InterpolatedString => {
            let text = &source[usize::from(range.start())..usize::from(range.end())];
            let quote_at = text.find('"')?;
            if text.len() < quote_at + 2 || !text.ends_with('"') {
                return None;
            }
            Some(Literal {
                literal: range,
                content: TextRange::new(
                    range.start() + TextSize::from(quote_at as u32 + 1),
                    range.end() - TextSize::from(1),
                ),
                kind: LiteralKind::Double,
                interpolations: interpolations(),
                label: None,
                heredoc_indent: 0,
            })
        }
        N::Heredoc => {
            let tokens: Vec<_> = node
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .collect();
            let start = tokens
                .iter()
                .find(|t| t.kind().token() == Some(T::StartHeredoc))?;
            let end = tokens
                .iter()
                .rev()
                .find(|t| t.kind().token() == Some(T::EndHeredoc))?;
            let head = start.text();
            let label: String = head
                .trim_start_matches("<<<")
                .trim()
                .trim_matches(['\'', '"'])
                .to_string();
            let nowdoc = head.contains('\'');
            // Content: after `<<<X\n`, before the newline ending the last line.
            let content_start = start.text_range().end();
            let end_line_start = {
                let at = usize::from(end.text_range().start());
                source[..at].rfind('\n').unwrap_or(at)
            };
            let indent = end.text().len() - end.text().trim_start().len();
            let content_end = TextSize::from(end_line_start.max(usize::from(content_start)) as u32);
            Some(Literal {
                literal: range,
                content: TextRange::new(content_start, content_end),
                kind: if nowdoc {
                    LiteralKind::Nowdoc
                } else {
                    LiteralKind::Heredoc
                },
                interpolations: if nowdoc { Vec::new() } else { interpolations() },
                label: Some(label),
                heredoc_indent: indent,
            })
        }
        _ => None,
    }
}

/// rustphp `#[Language('SQL')]` parameters of functions and methods declared
/// in the file: lower-case name → [(parameter index, language)].
fn language_attributes(root: &PhpSyntaxNode) -> HashMap<String, Vec<(usize, &'static str)>> {
    let mut out: HashMap<String, Vec<(usize, &'static str)>> = HashMap::new();
    for func in root.descendants().filter_map(ast::FunctionLike::cast) {
        let Some(name) = func.name() else { continue };
        let names = NameContext::at(root, func.syntax().text_range().start());
        for (index, param) in func.params().enumerate() {
            for group in param.attributes() {
                for attribute in group.attributes() {
                    let is_language = attribute.name().is_some_and(|name| {
                        names
                            .resolve_class_name(&compact_text(name.syntax()))
                            .eq_ignore_ascii_case("rustphp\\rustphp\\Language")
                    });
                    if !is_language {
                        continue;
                    }
                    let language = attribute.args().and_then(|args| {
                        args.args()
                            .find(|arg| {
                                arg.name()
                                    .is_none_or(|name| name.name().eq_ignore_ascii_case("language"))
                            })
                            .and_then(|arg| arg.value())
                            .and_then(|value| language_name(&value.syntax().text().to_string()))
                    });
                    if let Some(language) = language {
                        out.entry(name.name().to_ascii_lowercase())
                            .or_default()
                            .push((index, language));
                    }
                }
            }
        }
    }
    out
}

/// A `language=X` / `@lang X` directive in a comment.
fn directive(comment: &str) -> Option<&'static str> {
    let at = comment
        .find("language=")
        .map(|i| i + "language=".len())
        .or_else(|| comment.find("@lang ").map(|i| i + "@lang ".len()))?;
    let word: String = comment[at..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    language_name(&word)
}

/// The comment directive right before `node` or before its statement.
fn comment_language(node: &PhpSyntaxNode) -> Option<&'static str> {
    // Inline: `/* language=SQL */ '…'` or `/** @lang SQL */ '…'`.
    let mut previous = node.first_token()?.prev_token();
    while let Some(token) = previous.clone() {
        match token.kind().token() {
            Some(T::Whitespace) => previous = token.prev_token(),
            Some(T::Comment | T::DocComment) => {
                if let Some(language) = directive(token.text()) {
                    return Some(language);
                }
                break;
            }
            _ => break,
        }
    }
    // Statement-level: the comment line(s) above the statement.
    let statement = node.ancestors().find(|a| {
        ast::Stmt::can_cast(a.kind())
            && a.parent().is_some_and(|p| {
                matches!(
                    kind(&p),
                    Some(N::Block | N::SourceFile | N::AltBlock | N::CaseClause)
                )
            })
    })?;
    let mut previous = statement.first_token()?.prev_token();
    while let Some(token) = previous {
        match token.kind().token() {
            Some(T::Whitespace) => previous = token.prev_token(),
            Some(T::Comment | T::DocComment) => return directive(token.text()),
            _ => return None,
        }
    }
    None
}

const SQL_ALWAYS: &[&str] = &[
    "raw",
    "selectraw",
    "whereraw",
    "orwhereraw",
    "havingraw",
    "orhavingraw",
    "orderbyraw",
    "groupbyraw",
    "fromraw",
    "unprepared",
    "createnativequery",
    "mysqli_query",
    "mysqli_prepare",
    "mysqli_real_query",
    "mysqli_multi_query",
    "pg_query",
    "pg_query_params",
    "pg_prepare",
    "pg_send_query",
];
const SQL_IF_LOOKS: &[&str] = &[
    "query",
    "prepare",
    "exec",
    "real_query",
    "multi_query",
    "executequery",
    "executestatement",
    "executeupdate",
    "fetchallassociative",
    "fetchassociative",
    "fetchone",
    "fetchallnumeric",
    "fetchnumeric",
    "fetchfirstcolumn",
    "fetchallkeyvalue",
    "iterateassociative",
    "select",
    "selectone",
    "insert",
    "update",
    "delete",
    "statement",
    "affectingstatement",
    "cursor",
];
const PREG: &[&str] = &[
    "preg_match",
    "preg_match_all",
    "preg_replace",
    "preg_replace_callback",
    "preg_split",
    "preg_grep",
    "preg_filter",
];

fn looks_like_sql(text: &str) -> bool {
    let lower = text.trim_start().to_ascii_lowercase();
    [
        "select ",
        "select\n",
        "insert ",
        "update ",
        "delete ",
        "with ",
        "create ",
        "alter ",
        "drop ",
        "replace ",
        "show ",
        "set ",
        "call ",
        "explain ",
        "truncate ",
        "begin",
        "commit",
        "rollback",
        "merge ",
        "pragma ",
        "describe ",
        "grant ",
        "revoke ",
        "lock ",
        "unlock ",
    ]
    .iter()
    .any(|k| lower.starts_with(k))
}

/// The SQL parameter index of a call to `name` (lower-case), when it takes SQL.
fn sql_parameter(name: &str, args: usize) -> Option<(usize, bool)> {
    let always = SQL_ALWAYS.contains(&name);
    let index = match name {
        "mysqli_query" | "mysqli_prepare" | "mysqli_real_query" | "mysqli_multi_query"
        | "pg_query_params" | "pg_send_query" => 1,
        "pg_query" => usize::from(args >= 2),
        "pg_prepare" => 2,
        _ => 0,
    };
    if always {
        Some((index, false))
    } else if SQL_IF_LOOKS.contains(&name) {
        Some((index, true))
    } else {
        None
    }
}

/// The call's name (lower-case function or method name) and the argument
/// index of `node` when it is a direct positional argument.
fn call_argument(node: &PhpSyntaxNode) -> Option<(String, usize, usize, Option<String>)> {
    let arg = node.parent().filter(|p| kind(p) == Some(N::Arg))?;
    let list = arg.parent().filter(|p| kind(p) == Some(N::ArgList))?;
    let call = list.parent()?;
    let args: Vec<PhpSyntaxNode> = list
        .children()
        .filter(|c| kind(c) == Some(N::Arg))
        .collect();
    let index = args.iter().position(|a| a == &arg)?;
    let named = ast::Arg::cast(arg.clone())
        .and_then(|a| a.name())
        .map(|n| n.name());
    let name = match kind(&call)? {
        N::FuncCall => {
            let name = ast::FuncCall::cast(call.clone())?.name()?;
            let text = rustphp_semantic::php::names::compact_text(name.syntax());
            text.rsplit('\\').next()?.to_string()
        }
        N::MethodCall | N::NullsafeMethodCall | N::StaticCall => call
            .children()
            .filter(|c| kind(c) == Some(N::Identifier))
            .last()?
            .text()
            .to_string(),
        N::NewExpr => return None,
        _ => return None,
    };
    Some((name.trim().to_ascii_lowercase(), index, args.len(), named))
}

/// The `/pattern/flags` split of a preg pattern's content: (inner range, verbose).
fn regex_body(source: &str, content: TextRange) -> Option<(TextRange, bool)> {
    let text = &source[usize::from(content.start())..usize::from(content.end())];
    let lead = text.len() - text.trim_start().len();
    let rest = &text[lead..];
    let open = rest.chars().next()?;
    if open.is_alphanumeric() || open == '\\' || open.is_whitespace() {
        return None;
    }
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        c => c,
    };
    let close_at = rest.rfind(close)?;
    if close_at == 0 {
        return None;
    }
    let modifiers = &rest[close_at + close.len_utf8()..];
    if !modifiers
        .chars()
        .all(|c| c.is_ascii_alphabetic() || c.is_whitespace())
    {
        return None;
    }
    let start = content.start() + TextSize::from((lead + open.len_utf8()) as u32);
    let end = content.start() + TextSize::from((lead + close_at) as u32);
    Some((TextRange::new(start, end), modifiers.contains('x')))
}

/// Finds the injections of a PHP file (`path` for rules with file masks).
pub fn discover(
    source: &str,
    root: &PhpSyntaxNode,
    rules: &[InjectionRule],
    path: Option<&Path>,
) -> Vec<PhpInjection> {
    if source.len() > MAX_SOURCE {
        return Vec::new();
    }
    let attributes = language_attributes(root);
    let path = path.unwrap_or(Path::new("untitled.php"));
    let mut out = Vec::new();
    for node in root.descendants() {
        if out.len() >= MAX_INJECTIONS {
            break;
        }
        if !matches!(
            kind(&node),
            Some(N::Literal | N::InterpolatedString | N::Heredoc)
        ) {
            continue;
        }
        let Some(lit) = literal_of(&node, source) else {
            continue;
        };
        let text = &source[usize::from(lit.content.start())..usize::from(lit.content.end())];
        let mut language: Option<&'static str> = comment_language(&node);
        if language.is_none() {
            if let Some(label) = &lit.label {
                language = match label.to_ascii_uppercase().as_str() {
                    "JS" | "JAVASCRIPT" => Some("javascript"),
                    other => language_name(other),
                };
            }
        }
        let call = call_argument(&node);
        if language.is_none() {
            if let Some((name, index, count, named)) = &call {
                // User rules: function or method name + parameter index.
                language = rules
                    .iter()
                    .take(128)
                    .filter(|r| r.enabled && !r.function.trim().is_empty())
                    .filter(|r| {
                        rustphp_settings::editor_pages::matches(&r.file_masks, path)
                            || r.file_masks.trim().is_empty()
                    })
                    .find(|r| {
                        let function = r.function.trim().to_ascii_lowercase();
                        let short = function
                            .rsplit(['\\', ':', '>'])
                            .next()
                            .unwrap_or(&function);
                        short == name && r.parameter == *index
                    })
                    .and_then(|r| language_name(&r.language));
                if language.is_none() {
                    language = attributes.get(name).and_then(|params| {
                        params.iter().find(|(i, _)| i == index).map(|(_, l)| *l)
                    });
                }
                if language.is_none() {
                    if PREG.contains(&name.as_str())
                        && (*index == 0 || named.as_deref() == Some("pattern"))
                    {
                        language = Some("regex");
                    } else if name == "json_decode" && *index == 0 {
                        language = Some("json");
                    } else if (name == "query" || name == "evaluate" || name == "xpath")
                        && *index == 0
                        && (text.starts_with('/')
                            || text.starts_with(".//")
                            || text.starts_with("./")
                            || text.starts_with("//")
                            || (name == "xpath"))
                        && !looks_like_sql(text)
                    {
                        language = Some("xpath");
                    } else if let Some((sql_index, check)) = sql_parameter(name, *count) {
                        let matches_index = *index == sql_index
                            || matches!(named.as_deref(), Some("query" | "sql" | "expression"));
                        if matches_index && (!check || looks_like_sql(text)) {
                            language = Some("sql");
                        }
                    }
                }
            }
        }
        if language.is_none() {
            // User rules: text prefix with file masks.
            language = rules
                .iter()
                .take(128)
                .filter(|r| r.enabled && r.function.trim().is_empty() && !r.prefix.is_empty())
                .filter(|r| rustphp_settings::editor_pages::matches(&r.file_masks, path))
                .find(|r| text.starts_with(&r.prefix))
                .and_then(|r| language_name(&r.language));
        }
        if language.is_none() {
            let trimmed = text.trim_start();
            let markup = trimmed.starts_with('<')
                && trimmed[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!')
                && text.trim_end().ends_with('>');
            if markup
                && call
                    .as_ref()
                    .is_none_or(|(n, ..)| !PREG.contains(&n.as_str()))
            {
                language = Some("html");
            }
        }
        let Some(language) = language else { continue };
        let (content, verbose) = if language == "regex" {
            if !lit.interpolations.is_empty() {
                continue;
            }
            match regex_body(source, lit.content) {
                Some(body) => body,
                None => continue,
            }
        } else {
            (lit.content, false)
        };
        out.push(PhpInjection {
            literal: lit.literal,
            content,
            language: language.to_string(),
            verbose,
            interpolations: lit.interpolations,
            kind: lit.kind,
            heredoc_indent: lit.heredoc_indent,
        });
    }
    out
}

/// The content with the same byte length as the host text: escapes as
/// written, interpolations blanked to `_` (identifiers in most languages).
pub fn highlight_text(source: &str, injection: &PhpInjection) -> String {
    let start = usize::from(injection.content.start());
    let mut text: Vec<u8> = source.as_bytes()[start..usize::from(injection.content.end())].to_vec();
    for range in &injection.interpolations {
        let from = usize::from(range.start()).saturating_sub(start);
        let to = usize::from(range.end())
            .saturating_sub(start)
            .min(text.len());
        for b in text.iter_mut().take(to).skip(from) {
            if *b != b'\n' {
                *b = b'_';
            }
        }
    }
    String::from_utf8(text).unwrap_or_default()
}

/// The runtime text of the injection (escapes decoded, heredoc indentation
/// removed); interpolations become `?` placeholders.
pub fn decode(source: &str, injection: &PhpInjection) -> String {
    let start = usize::from(injection.content.start());
    let raw = &source[start..usize::from(injection.content.end())];
    let mut out = String::new();
    let mut i = 0usize;
    let bytes = raw.as_bytes();
    let mut interpolations = injection.interpolations.iter().peekable();
    while i < raw.len() {
        if let Some(r) = interpolations.peek() {
            let from = usize::from(r.start()).saturating_sub(start);
            if i >= from {
                out.push('?');
                i = usize::from(r.end()).saturating_sub(start).max(i + 1);
                interpolations.next();
                continue;
            }
        }
        let c = raw[i..].chars().next().unwrap();
        if c == '\\' && i + 1 < raw.len() {
            let next = bytes[i + 1] as char;
            let decoded = match injection.kind {
                LiteralKind::Single => match next {
                    '\\' | '\'' => Some(next),
                    _ => None,
                },
                LiteralKind::Nowdoc => None,
                LiteralKind::Double | LiteralKind::Heredoc => match next {
                    'n' => Some('\n'),
                    't' => Some('\t'),
                    'r' => Some('\r'),
                    'v' => Some('\u{b}'),
                    'e' => Some('\u{1b}'),
                    'f' => Some('\u{c}'),
                    '\\' | '$' => Some(next),
                    '"' if injection.kind == LiteralKind::Double => Some('"'),
                    _ => None,
                },
            };
            if let Some(d) = decoded {
                out.push(d);
                i += 2;
                continue;
            }
        }
        out.push(c);
        i += c.len_utf8();
    }
    if injection.heredoc_indent > 0 {
        let indent = injection.heredoc_indent;
        out = out
            .split('\n')
            .map(|line| {
                let strip = line.len() - line.trim_start_matches([' ', '\t']).len();
                &line[strip.min(indent)..]
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    out
}

/// Encodes `text` back into the host literal's content (`None` when it
/// cannot be represented, e.g. a nowdoc containing its closing label).
pub fn encode(injection: &PhpInjection, text: &str, label: Option<&str>) -> Option<String> {
    if !injection.interpolations.is_empty() {
        return None;
    }
    let mut out = String::new();
    match injection.kind {
        LiteralKind::Single => {
            for c in text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    c => out.push(c),
                }
            }
        }
        LiteralKind::Double | LiteralKind::Heredoc => {
            for c in text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '$' => out.push_str("\\$"),
                    '"' if injection.kind == LiteralKind::Double => out.push_str("\\\""),
                    c => out.push(c),
                }
            }
        }
        LiteralKind::Nowdoc => {
            if label.is_some_and(|l| text.lines().any(|line| line.trim_start().starts_with(l))) {
                return None;
            }
            out.push_str(text);
        }
    }
    if injection.heredoc_indent > 0 {
        let indent = " ".repeat(injection.heredoc_indent);
        out = out
            .split('\n')
            .map(|line| {
                if line.is_empty() {
                    String::new()
                } else {
                    format!("{indent}{line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    Some(out)
}

/// `true` for nodes that are string literals an injection can live in.
pub fn is_string_node(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(N::Literal | N::InterpolatedString | N::Heredoc)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(source: &str) -> Vec<(String, String)> {
        let parse = rustphp_syntax::php::parse(source);
        discover(source, &parse.syntax_node(), &[], None)
            .into_iter()
            .map(|i| {
                (
                    i.language.clone(),
                    source[usize::from(i.content.start())..usize::from(i.content.end())]
                        .to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn sql_regex_json_xpath_html_and_directives_are_injected() {
        let source = r#"<?php
use rustphp\rustphp\Language;
$pdo->query('SELECT id FROM users');
$pdo->query('not sql');
$db->prepare("UPDATE users SET name = ? WHERE id = $id");
DB::table('users')->whereRaw('age > ?', [18]);
DB::raw('count(*) as total');
mysqli_query($link, 'DELETE FROM logs');
preg_match('/^(\d+)-x$/i', $s);
preg_replace('~a # comment~x', 'b', $s);
json_decode('{"a": 1}');
$xpath->query('//div[@class="x"]');
$html = '<div class="a">x</div>';
/** @lang CSS */
$css = 'body { color: red }';
$js = /* language=JavaScript */ 'alert(1)';
$sql = <<<SQL
    SELECT * FROM posts
    SQL;
$nowdoc = <<<'JSON'
{"b": 2}
JSON;
function run(#[Language('SQL')] string $query) {}
run('SELECT 1');
"#;
        let found = found(source);
        let expected: Vec<(&str, &str)> = vec![
            ("sql", "SELECT id FROM users"),
            ("sql", "UPDATE users SET name = ? WHERE id = $id"),
            ("sql", "age > ?"),
            ("sql", "count(*) as total"),
            ("sql", "DELETE FROM logs"),
            ("regex", "^(\\d+)-x$"),
            ("regex", "a # comment"),
            ("json", "{\"a\": 1}"),
            ("xpath", "//div[@class=\"x\"]"),
            ("html", "<div class=\"a\">x</div>"),
            ("css", "body { color: red }"),
            ("javascript", "alert(1)"),
            ("sql", "    SELECT * FROM posts"),
            ("json", "{\"b\": 2}"),
            ("sql", "SELECT 1"),
        ];
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn language_attribute_resolves_imports_and_ignores_unrelated_namesakes() {
        let source = r#"<?php
namespace Demo;
use rustphp\rustphp\Language as Embedded;
class Language {}
function annotated(#[Embedded(language: 'JSON')] string $body) {}
function fullyQualified(#[\rustphp\rustphp\Language('XML')] string $body) {}
function impostor(#[Language('CSS')] string $body) {}
annotated('{"ok":true}');
fullyQualified('xml body');
impostor('ordinary string');
"#;
        assert_eq!(
            found(source),
            [
                ("json".into(), "{\"ok\":true}".into()),
                ("xml".into(), "xml body".into())
            ]
        );
    }

    #[test]
    fn user_rules_by_function_and_parameter() {
        let source = "<?php\n$repo->native('irrelevant', 'SELECT 2');\n";
        let parse = rustphp_syntax::php::parse(source);
        let rules = vec![InjectionRule {
            language: "SQL".into(),
            function: "Repo::native".into(),
            parameter: 1,
            enabled: true,
            ..Default::default()
        }];
        let found = discover(source, &parse.syntax_node(), &rules, None);
        assert_eq!(found.len(), 1);
        assert_eq!(
            &source[usize::from(found[0].content.start())..usize::from(found[0].content.end())],
            "SELECT 2"
        );
    }

    #[test]
    fn decode_and_encode_round_trip() {
        let source = "<?php\n$a = $pdo->query('SELECT \\'x\\' FROM t');\n$b = $pdo->query(\"SELECT * FROM t WHERE id = $id AND n = '\\$'\");\n$c = <<<SQL\n    SELECT 1\n    FROM t\n    SQL;\n";
        let parse = rustphp_syntax::php::parse(source);
        let found = discover(source, &parse.syntax_node(), &[], None);
        assert_eq!(decode(source, &found[0]), "SELECT 'x' FROM t");
        assert_eq!(
            decode(source, &found[1]),
            "SELECT * FROM t WHERE id = ? AND n = '$'"
        );
        assert_eq!(decode(source, &found[2]), "SELECT 1\nFROM t");
        assert_eq!(
            encode(&found[0], "SELECT 'y'", None).as_deref(),
            Some("SELECT \\'y\\'")
        );
        assert_eq!(encode(&found[1], "x", None), None);
        assert_eq!(
            encode(&found[2], "SELECT 2\nFROM u", Some("SQL")).as_deref(),
            Some("    SELECT 2\n    FROM u")
        );
        let blanked = highlight_text(source, &found[1]);
        assert_eq!(blanked.len(), usize::from(found[1].content.len()));
        assert!(blanked.contains("id = ___ AND"));
    }
}
