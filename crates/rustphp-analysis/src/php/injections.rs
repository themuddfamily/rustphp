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
//!   resolved native function, method, constructor or proven closure.
//! - User rules (Settings › Language Injections): a function or method
//!   name with a parameter index, or a text prefix with file masks.
//!
//! Offsets are host offsets; [`highlight_text`] keeps them 1:1 (escapes as
//! written, interpolations blanked) and [`decode`] yields the runtime text.

use std::collections::HashMap;
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::{compact_text, NameContext};
#[path = "injections_parameters.rs"]
mod parameters;
pub use parameters::{resolve_parameter_languages, ParameterLanguages};
#[cfg(test)]
#[path = "injections_parameters_tests.rs"]
mod parameter_tests;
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

/// A complete literal under the caret, independent of automatic rules. Used by
/// owned temporary injection; callers retain document/version/path identity.
pub fn target(source: &str, caret: TextSize, language: &str) -> Option<PhpInjection> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    let language = language_name(language)?;
    let parse = rustphp_syntax::php::parse(source);
    if !parse.errors().is_empty() {
        return None;
    }
    let lit = parse
        .syntax_node()
        .descendants()
        .filter_map(|node| literal_of(&node, source))
        .filter(|lit| lit.content.contains_inclusive(caret))
        .min_by_key(|lit| lit.literal.len())?;
    Some(PhpInjection {
        literal: lit.literal,
        content: lit.content,
        language: language.into(),
        verbose: false,
        interpolations: lit.interpolations,
        kind: lit.kind,
        heredoc_indent: lit.heredoc_indent,
    })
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
    let path = path.unwrap_or(Path::new("untitled.php"));
    let memory = std::sync::Arc::new(rustphp_semantic::php::db::MemorySource::new());
    memory.insert(path.to_path_buf(), source);
    let db = rustphp_semantic::php::PhpDb::new(memory);
    let facts =
        resolve_parameter_languages(&db, path, source, &rustphp_core::CancellationToken::new());
    discover_with_context(source, root, rules, Some(path), &facts)
}

/// Discover using immutable, exact-host native parameter facts. A changed host
/// cannot reuse ranges from an earlier worker result.
pub fn discover_with_context(
    source: &str,
    root: &PhpSyntaxNode,
    rules: &[InjectionRule],
    path: Option<&Path>,
    facts: &ParameterLanguages,
) -> Vec<PhpInjection> {
    if source.len() > MAX_SOURCE {
        return Vec::new();
    }
    let local_facts;
    let facts = if facts.host_source.as_ref() == source {
        facts
    } else if let Some(carried) = facts.carried_over(source) {
        // An edit of the text the background facts were resolved for.
        local_facts = carried;
        &local_facts
    } else {
        // Standalone editors retain correct same-file contracts while the
        // asynchronous indexed context is absent or invalidated.
        let path = path.unwrap_or(Path::new("untitled.php"));
        let memory = std::sync::Arc::new(rustphp_semantic::php::db::MemorySource::new());
        memory.insert(path.to_path_buf(), source);
        let db = rustphp_semantic::php::PhpDb::new(memory);
        local_facts =
            resolve_parameter_languages(&db, path, source, &rustphp_core::CancellationToken::new());
        &local_facts
    };
    let valid_facts = facts.host_source.as_ref() == source;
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
        if language.is_none() && valid_facts {
            language = facts
                .languages
                .get(&lit.literal)
                .and_then(|value| language_name(value));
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

/// A decoded runtime fragment retains unknown PHP values separately from bytes.
#[derive(Clone, Debug)]
pub struct RuntimeFragment {
    pub text: String,
    pub holes: Vec<(std::ops::Range<usize>, String)>,
}

/// Decode PHP bytes without executing PHP. Non UTF-8 strings cannot be submitted
/// to the Unicode SQL console and are rejected rather than replaced lossily.
pub fn decode_runtime(source: &str, injection: &PhpInjection) -> Result<RuntimeFragment, String> {
    let start = usize::from(injection.content.start());
    let raw = source
        .get(start..usize::from(injection.content.end()))
        .ok_or("PHP literal is no longer current")?;
    let mut out = Vec::new();
    let mut holes = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    let closing = source
        .get(usize::from(injection.content.end())..usize::from(injection.literal.end()))
        .unwrap_or("")
        .trim_start_matches(['\r', '\n']);
    let closing_indent: String = closing
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect();
    if closing_indent.contains(' ') && closing_indent.contains('\t') {
        return Err("Mixed PHP heredoc indentation".into());
    }
    let mut indent_style = if injection.heredoc_indent > 0 {
        closing_indent.as_bytes().first().copied()
    } else {
        None
    };
    let mut ranges = injection.interpolations.iter().peekable();
    while i < raw.len() {
        if line_start && injection.heredoc_indent > 0 {
            let from = i;
            while i < raw.len() && matches!(raw.as_bytes()[i], b' ' | b'\t') {
                i += 1;
            }
            let whitespace = &raw[from..i];
            let blank = i == raw.len() || matches!(raw.as_bytes()[i], b'\r' | b'\n');
            if !blank && whitespace.len() < injection.heredoc_indent {
                return Err("Invalid PHP heredoc indentation".into());
            }
            let strip = whitespace.len().min(injection.heredoc_indent);
            if whitespace[..strip].contains(' ') && whitespace[..strip].contains('\t') {
                return Err("Mixed PHP heredoc indentation".into());
            }
            if strip > 0 {
                let style = whitespace.as_bytes()[0];
                if indent_style.is_some_and(|expected| expected != style) {
                    return Err("Mixed PHP heredoc indentation".into());
                }
                indent_style = Some(style);
            }
            out.extend_from_slice(&whitespace.as_bytes()[strip..]);
            line_start = false;
            if i == raw.len() {
                break;
            }
        }
        if let Some(range) = ranges.peek() {
            if i == usize::from(range.start()).saturating_sub(start) {
                let end = usize::from(range.end()).saturating_sub(start);
                let expression = raw.get(i..end).ok_or("Invalid PHP interpolation range")?;
                let at = out.len();
                // A stand-in exists only in this result; its range is authoritative.
                out.push(b'?');
                holes.push((at..at + 1, expression.to_owned()));
                i = end;
                ranges.next();
                continue;
            }
        }
        let b = raw.as_bytes()[i];
        if b == b'\\' && i + 1 < raw.len() && injection.kind != LiteralKind::Nowdoc {
            let next = raw.as_bytes()[i + 1];
            let double = matches!(injection.kind, LiteralKind::Double | LiteralKind::Heredoc);
            let simple = match next {
                b'\\' => Some(b'\\'),
                b'\'' if injection.kind == LiteralKind::Single => Some(b'\''),
                b'$' if double => Some(b'$'),
                b'"' if injection.kind == LiteralKind::Double => Some(b'"'),
                b'n' if double => Some(b'\n'),
                b'r' if double => Some(b'\r'),
                b't' if double => Some(b'\t'),
                b'v' if double => Some(11),
                b'e' if double => Some(27),
                b'f' if double => Some(12),
                _ => None,
            };
            if let Some(value) = simple {
                out.push(value);
                i += 2;
                continue;
            }
            if double && (next == b'x' || next.is_ascii_digit() && next < b'8') {
                let radix = if next == b'x' { 16 } else { 8 };
                let from = i + if radix == 16 { 2 } else { 1 };
                let mut end = from;
                let mut value = 0u32;
                while end < raw.len() && end - from < if radix == 16 { 2 } else { 3 } {
                    let Some(digit) = (raw.as_bytes()[end] as char).to_digit(radix) else {
                        break;
                    };
                    value = value * radix + digit;
                    end += 1;
                }
                if end > from {
                    out.push(value as u8);
                    i = end;
                    continue;
                }
            }
            if double && raw[i..].starts_with("\\u{") {
                let from = i + 3;
                let end = raw[from..]
                    .find('}')
                    .map(|n| from + n)
                    .ok_or("Invalid PHP Unicode escape")?;
                let value = u32::from_str_radix(&raw[from..end], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or("Invalid PHP Unicode escape")?;
                let mut bytes = [0; 4];
                out.extend_from_slice(value.encode_utf8(&mut bytes).as_bytes());
                i = end + 1;
                continue;
            }
        }
        out.push(b);
        i += 1;
        line_start = b == b'\n';
    }
    if ranges.next().is_some() {
        return Err("Invalid PHP interpolation range".into());
    }
    let text = String::from_utf8(out).map_err(|_| "PHP string contains non UTF-8 bytes")?;
    Ok(RuntimeFragment { text, holes })
}

/// Display decoding. Execution must use `decode_runtime` and its hole metadata.
pub fn decode(source: &str, injection: &PhpInjection) -> String {
    decode_runtime(source, injection)
        .map(|fragment| fragment.text)
        .unwrap_or_default()
}

/// Turn supported PHP value interpolations into explicit named SQL parameters.
/// Whole quoted SQL values are prompted so prefixes and suffixes stay visible.
pub fn sql_runtime(
    source: &str,
    injection: &PhpInjection,
) -> Result<(String, std::collections::BTreeMap<String, String>), String> {
    let runtime = decode_runtime(source, injection)?;
    let text = &runtime.text;
    if !runtime.holes.is_empty() && text.contains('\\') {
        return Err(
            "PHP interpolation with dialect-dependent SQL escapes requires an explicit SQL query"
                .into(),
        );
    }
    let mut replacements = Vec::<(std::ops::Range<usize>, String)>::new();
    let mut i = 0;
    while i < text.len() {
        let b = text.as_bytes()[i];
        if b == b'\'' {
            let start = i;
            i += 1;
            loop {
                if i >= text.len() {
                    return Err("Unclosed SQL string in PHP fragment".into());
                }
                if text.as_bytes()[i] == b'\\' {
                    i = (i + 2).min(text.len());
                    continue;
                }
                if text.as_bytes()[i] == b'\'' {
                    i += 1;
                    if text.as_bytes().get(i) == Some(&b'\'') {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            let contained: Vec<_> = runtime
                .holes
                .iter()
                .filter(|(r, _)| start <= r.start && r.end <= i)
                .collect();
            if !contained.is_empty() {
                let mut label = text[start..i].to_owned();
                for (r, expression) in contained.into_iter().rev() {
                    label.replace_range(r.start - start..r.end - start, expression);
                }
                // SQL dialect prefixes (E'', N'', etc.) change literal meaning;
                // do not leave a prefix attached to a parameter.
                if start > 0
                    && (text.as_bytes()[start - 1].is_ascii_alphanumeric()
                        || text.as_bytes()[start - 1] == b'_')
                {
                    return Err(
                        "PHP interpolation in a prefixed SQL string requires an explicit SQL query"
                            .into(),
                    );
                }
                replacements.push((start..i, label));
            }
            continue;
        }
        if matches!(b, b'"' | b'`' | b'[')
            || text[i..].starts_with("--")
            || text[i..].starts_with("/*")
            || b == b'$'
            || b == b'#'
        {
            // Avoid interpreting dialect identifiers, comments, dollar quotes or
            // alternate string forms as ordinary value expressions.
            if runtime.holes.iter().any(|(r, _)| r.start >= i) {
                return Err("PHP interpolation in SQL identifiers, comments or dialect quoting requires an explicit SQL query".into());
            }
        }
        if let Some((range, expression)) = runtime.holes.iter().find(|(r, _)| r.start == i) {
            let before = text[..i].trim_end();
            let after = &text[range.end..];
            let value_context = before.ends_with(['=', '<', '>', '!'])
                || before.to_ascii_uppercase().ends_with("VALUES (");
            let value_end = after.is_empty()
                || after.starts_with([',', ')', ';'])
                || after.starts_with(char::is_whitespace);
            if !value_context || !value_end {
                return Err("PHP interpolation changes SQL structure; write an explicit SQL query with value parameters".into());
            }
            replacements.push((range.clone(), expression.clone()));
            i = range.end;
            continue;
        }
        // Advance by a character, preserving UTF-8 boundaries for slicing.
        i += text[i..].chars().next().unwrap().len_utf8();
    }
    let mut sql = text.clone();
    let mut labels = std::collections::BTreeMap::new();
    // Reading the same simple local variable again does not change its value.
    // Any complex expression is a barrier: it may mutate locals or invoke user
    // code, so no value identity is inferred across it (or for its own group).
    let mut stable = std::collections::BTreeMap::new();
    let mut named = Vec::new();
    let mut next = 1;
    for (range, label) in replacements {
        let contained: Vec<_> = runtime
            .holes
            .iter()
            .filter(|(hole, _)| range.start <= hole.start && hole.end <= range.end)
            .collect();
        let simple = contained
            .iter()
            .all(|(_, expression)| simple_local_read(expression));
        let key = format!(
            "{:?}",
            (
                &text[range.clone()],
                contained
                    .iter()
                    .map(|(hole, expression)| (hole.start - range.start, expression.as_str()))
                    .collect::<Vec<_>>()
            )
        );
        if !simple {
            stable.clear();
        }
        let name = if simple {
            stable.get(&key).cloned()
        } else {
            None
        }
        .unwrap_or_else(|| {
            let name = format!("php_value_{next}");
            next += 1;
            if simple {
                stable.insert(key, name.clone());
            }
            name
        });
        if text.contains(&name) {
            return Err("PHP runtime parameter name conflicts with SQL text".into());
        }
        labels.insert(format!(":{name}"), label.clone());
        labels.insert(name.clone(), label);
        named.push((range, name));
    }
    for (range, name) in named.into_iter().rev() {
        sql.replace_range(range, &format!(":{name}"));
    }
    Ok((sql, labels))
}

fn simple_local_read(expression: &str) -> bool {
    let expression = expression
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(expression);
    let Some(name) = expression.strip_prefix('$') else {
        return false;
    };
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            name,
            "GLOBALS"
                | "this"
                | "_SERVER"
                | "_GET"
                | "_POST"
                | "_FILES"
                | "_COOKIE"
                | "_SESSION"
                | "_REQUEST"
                | "_ENV"
        )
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
        let source = &rustphp_index::php::stubs::expand_stub_names(
            r#"<?php
use @STUBNS@\Language;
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
"#,
        );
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
        let source = &rustphp_index::php::stubs::expand_stub_names(
            r#"<?php
namespace Demo;
use @STUBNS@\Language as Embedded;
class Language {}
function annotated(#[Embedded(languageName: 'JSON')] string $body) {}
function fullyQualified(#[\@STUBNS@\Language('XML')] string $body) {}
function impostor(#[Language('CSS')] string $body) {}
annotated('{"ok":true}');
fullyQualified('xml body');
impostor('ordinary string');
"#,
        );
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
    fn runtime_fixture(raw: &str, kind: LiteralKind, expressions: &[&str]) -> PhpInjection {
        let mut from = 0;
        let interpolations = expressions
            .iter()
            .map(|expression| {
                let start = from + raw[from..].find(expression).unwrap();
                from = start + expression.len();
                TextRange::new(TextSize::from(start as u32), TextSize::from(from as u32))
            })
            .collect();
        PhpInjection {
            literal: TextRange::new(0.into(), TextSize::from(raw.len() as u32)),
            content: TextRange::new(0.into(), TextSize::from(raw.len() as u32)),
            language: "sql".into(),
            verbose: false,
            interpolations,
            kind,
            heredoc_indent: 0,
        }
    }

    #[test]
    fn runtime_bytes_and_holes_remain_distinct() {
        let raw = r"SELECT '\x3f', '\077', '\u{1f600}', '$name', '?' WHERE id = $id";
        let injection = runtime_fixture(raw, LiteralKind::Double, &["$name", "$id"]);
        let decoded = decode_runtime(raw, &injection).unwrap();
        assert_eq!(decoded.text, "SELECT '?', '?', '😀', '?', '?' WHERE id = ?");
        assert_eq!(decoded.holes.len(), 2);
        let (sql, labels) = sql_runtime(raw, &injection).unwrap();
        assert_eq!(
            sql,
            "SELECT '?', '?', '😀', :php_value_1, '?' WHERE id = :php_value_2"
        );
        assert_eq!(labels["php_value_1"], "'$name'");
        assert_eq!(labels["php_value_2"], "$id");
        let invalid = r"SELECT '\xff'";
        assert!(
            decode_runtime(invalid, &runtime_fixture(invalid, LiteralKind::Double, &[])).is_err()
        );
    }

    #[test]
    fn sql_interpolated_strings_prompt_the_complete_value() {
        let raw = "SELECT * FROM t WHERE name = 'prefix $name / $name suffix' AND id = $id";
        let injection = runtime_fixture(raw, LiteralKind::Double, &["$name", "$name", "$id"]);
        let (sql, labels) = sql_runtime(raw, &injection).unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE name = :php_value_1 AND id = :php_value_2"
        );
        assert_eq!(labels["php_value_1"], "'prefix $name / $name suffix'");
        for raw in [
            "SELECT * FROM $table",
            "SELECT * FROM t ORDER BY $column",
            "SELECT 1 -- $comment",
            "SELECT \"$column\" FROM t",
        ] {
            let expression = if raw.contains("$table") {
                "$table"
            } else if raw.contains("$comment") {
                "$comment"
            } else {
                "$column"
            };
            assert!(sql_runtime(
                raw,
                &runtime_fixture(raw, LiteralKind::Double, &[expression])
            )
            .is_err());
        }
    }

    #[test]
    fn heredoc_indent_applies_before_escape_decoding() {
        let raw = "    SELECT\\n    still_on_same_source_line\n    FROM t";
        let mut injection = runtime_fixture(raw, LiteralKind::Heredoc, &[]);
        injection.heredoc_indent = 4;
        assert_eq!(
            decode_runtime(raw, &injection).unwrap().text,
            "SELECT\n    still_on_same_source_line\nFROM t"
        );
        let raw = "  SELECT 1";
        injection.content = TextRange::new(0.into(), TextSize::from(raw.len() as u32));
        assert!(decode_runtime(raw, &injection).is_err());
    }
    #[test]
    fn repeated_local_values_share_prompts_until_a_complex_expression() {
        let raw = "SELECT * FROM t WHERE a=$id OR b=$id OR c='pre $name' OR d='pre $name'";
        let injection =
            runtime_fixture(raw, LiteralKind::Double, &["$id", "$id", "$name", "$name"]);
        let (sql, labels) = sql_runtime(raw, &injection).unwrap();
        assert_eq!(sql, "SELECT * FROM t WHERE a=:php_value_1 OR b=:php_value_1 OR c=:php_value_2 OR d=:php_value_2");
        assert_eq!(labels["php_value_1"], "$id");
        assert_eq!(labels["php_value_2"], "'pre $name'");

        let raw = "SELECT * FROM t WHERE a=$id OR b={$object->mutate()} OR c=$id OR d=$id OR e={$object->mutate()}";
        let injection = runtime_fixture(
            raw,
            LiteralKind::Double,
            &[
                "$id",
                "{$object->mutate()}",
                "$id",
                "$id",
                "{$object->mutate()}",
            ],
        );
        let (sql, _) = sql_runtime(raw, &injection).unwrap();
        assert_eq!(sql, "SELECT * FROM t WHERE a=:php_value_1 OR b=:php_value_2 OR c=:php_value_3 OR d=:php_value_3 OR e=:php_value_4");

        let raw =
            "SELECT * FROM t WHERE a='pre $id' OR b='pre {$object->mutate()} $id' OR c='pre $id'";
        let injection = runtime_fixture(
            raw,
            LiteralKind::Double,
            &["$id", "{$object->mutate()}", "$id", "$id"],
        );
        let (sql, _) = sql_runtime(raw, &injection).unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE a=:php_value_1 OR b=:php_value_2 OR c=:php_value_3"
        );
    }
}
