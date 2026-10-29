//! PHP smart keys, comments and encoding checks (roadmap §1.2 "PHP smart
//! keys", "PHP comments", "PHP encoding specifics"), driven by the native PHP
//! lexer:
//!
//! - Enter: indentation after `{ ( [`, alternative syntax (`if (…):`) and
//!   `case …:`; Smart Enter between brackets; `* ` continuation inside PHPDoc
//!   and block comments; a PHPDoc stub (`@param`/`@return`/`@throws`) after
//!   `/**` above a declaration.
//! - Typing: `}` / `endif;` / `else:` re-indent their line, `<?` in HTML gets
//!   its `?>`, `{` before `$var` in a double-quoted string makes `{$var}`.
//! - Comments: `//` (or `#`) line comments, `/* */` block comments,
//!   `<!-- -->` inside HTML regions, PHPDoc generation with Ctrl+Shift+/ on a
//!   declaration line.
//! - Intention: convert a single-quoted string to double quotes.
//! - Diagnostics: lexer errors, a UTF-8 BOM before `<?php`, and a
//!   `declare(encoding=…)` that disagrees with the file encoding.

use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};
use rustphp_syntax::php::{self, PhpToken, PhpTokenKind as K};
use rustphp_text::util::{indent_width, leading_whitespace, make_indent};
use rustphp_text::{Edit, Encoding};

use super::state::{Caret, EditOptions, EditorState, Language, LastOp};

fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}

/// Prefix put before a substring so that the lexer starts in PHP mode.
const PHP_PREFIX: &str = "<?php ";

// ----- declarations ---------------------------------------------------------

/// What a PHPDoc comment documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeclarationKind {
    Function {
        constructor: bool,
        /// `(type, name)`; the name includes `...` for variadics.
        params: Vec<(Option<String>, String)>,
        return_type: Option<String>,
        returns_value: bool,
        throws: Vec<String>,
    },
    ClassLike,
    Property {
        var_type: Option<String>,
    },
    Constant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// Offset of the first token (attributes and modifiers included).
    pub start: usize,
    pub kind: DeclarationKind,
}

const MODIFIERS: &[K] = &[
    K::Public,
    K::Protected,
    K::Private,
    K::PublicSet,
    K::ProtectedSet,
    K::PrivateSet,
    K::Static,
    K::Abstract,
    K::Final,
    K::Readonly,
    K::Var,
];

/// Renders type tokens (`?int`, `int|string`, `\Foo\Bar`, `(A&B)|null`).
fn type_text(src: &str, tokens: &[&PhpToken]) -> Option<String> {
    let text: String = tokens.iter().map(|t| t.text(src)).collect();
    (!text.is_empty()).then_some(text)
}

/// The declaration starting at the first token at or after `from` in
/// `text` (attributes and modifiers allowed before it).
pub fn declaration_at(text: &str, from: usize) -> Option<Declaration> {
    let src = format!("{PHP_PREFIX}{}", &text[from..]);
    let (tokens, _) = php::tokenize(&src);
    let sig: Vec<&PhpToken> = tokens
        .iter()
        .skip(1)
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let offset = |t: &PhpToken| usize::from(t.range.start()) - PHP_PREFIX.len() + from;
    let mut i = 0;
    let start = offset(sig.first()?);
    // Attribute groups.
    while sig.get(i)?.kind == K::Attribute {
        let mut depth = 0i32;
        loop {
            match sig.get(i)?.kind {
                K::Attribute | K::LBracket => depth += 1,
                K::RBracket => depth -= 1,
                _ => {}
            }
            i += 1;
            if depth == 0 {
                break;
            }
        }
    }
    let mut modifiers = 0;
    while MODIFIERS.contains(&sig.get(i)?.kind) {
        i += 1;
        modifiers += 1;
    }
    let kind = match sig.get(i)?.kind {
        K::Function => function(&src, &sig[i + 1..])?,
        K::Class | K::Interface | K::Trait | K::Enum => DeclarationKind::ClassLike,
        K::Const => DeclarationKind::Constant,
        _ if modifiers > 0 => {
            // Typed or untyped property: `private ?Foo $x`, `var $y`.
            let rest = &sig[i..];
            let var = rest.iter().position(|t| t.kind == K::Variable)?;
            if rest[..var].iter().any(|t| {
                !(t.kind.is_name()
                    || matches!(
                        t.kind,
                        K::Question | K::Bar | K::LParen | K::RParen | K::Array | K::Static
                    )
                    || t.kind == K::AmpersandNotFollowedByVarOrVararg)
            }) {
                return None;
            }
            DeclarationKind::Property {
                var_type: type_text(&src, &rest[..var]),
            }
        }
        _ => return None,
    };
    Some(Declaration { start, kind })
}

fn function(src: &str, sig: &[&PhpToken]) -> Option<DeclarationKind> {
    let mut i = 0;
    if matches!(
        sig.get(i)?.kind,
        K::AmpersandFollowedByVarOrVararg | K::AmpersandNotFollowedByVarOrVararg
    ) {
        i += 1;
    }
    // The name may be a keyword (`function list()`); closures have none.
    let name = sig.get(i)?;
    let constructor = name.text(src).eq_ignore_ascii_case("__construct");
    if name.kind != K::LParen {
        i += 1;
    }
    if sig.get(i)?.kind != K::LParen {
        return None;
    }
    i += 1;
    let mut params = Vec::new();
    let mut current: Vec<&PhpToken> = Vec::new();
    let mut depth = 0i32;
    loop {
        let t = sig.get(i)?;
        i += 1;
        match t.kind {
            K::RParen | K::Comma if depth == 0 => {
                if let Some(param) = parameter(src, &current) {
                    params.push(param);
                }
                current.clear();
                if t.kind == K::RParen {
                    break;
                }
                continue;
            }
            K::LParen | K::LBracket | K::Attribute => depth += 1,
            K::RParen | K::RBracket => depth -= 1,
            _ => {}
        }
        current.push(t);
    }
    let mut return_type = None;
    if sig.get(i).is_some_and(|t| t.kind == K::Colon) {
        let begin = i + 1;
        let mut j = begin;
        while sig
            .get(j)
            .is_some_and(|t| !matches!(t.kind, K::LBrace | K::Semicolon | K::DoubleArrow))
        {
            j += 1;
        }
        return_type = type_text(src, &sig[begin..j]);
        i = j;
    }
    let mut throws = Vec::new();
    let mut returns_value = false;
    if sig.get(i).is_some_and(|t| t.kind == K::LBrace) {
        let mut depth = 0i32;
        let mut j = i;
        while let Some(t) = sig.get(j) {
            match t.kind {
                K::LBrace | K::CurlyOpen | K::DollarOpenCurlyBraces => depth += 1,
                K::RBrace => depth -= 1,
                K::Throw if sig.get(j + 1).is_some_and(|n| n.kind == K::New) => {
                    if let Some(class) = sig.get(j + 2).filter(|n| n.kind.is_name()) {
                        let class = class.text(src).to_string();
                        if !throws.contains(&class) {
                            throws.push(class);
                        }
                    }
                }
                // Nested closures / functions return on their own.
                K::Return if depth == 1 => {
                    returns_value |= sig.get(j + 1).is_some_and(|n| n.kind != K::Semicolon);
                }
                _ => {}
            }
            j += 1;
            if depth == 0 {
                break;
            }
        }
    }
    Some(DeclarationKind::Function {
        constructor,
        params,
        return_type,
        returns_value,
        throws,
    })
}

fn parameter(src: &str, tokens: &[&PhpToken]) -> Option<(Option<String>, String)> {
    // Skip attributes and promotion modifiers.
    let mut i = 0;
    while let Some(t) = tokens.get(i) {
        if t.kind == K::Attribute {
            let mut depth = 0;
            while let Some(t) = tokens.get(i) {
                match t.kind {
                    K::Attribute | K::LBracket => depth += 1,
                    K::RBracket => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
        } else if MODIFIERS.contains(&t.kind) {
            i += 1;
        } else {
            break;
        }
    }
    let rest = &tokens[i.min(tokens.len())..];
    let var = rest.iter().position(|t| t.kind == K::Variable)?;
    let variadic = rest[..var].iter().any(|t| t.kind == K::Ellipsis);
    let type_tokens: Vec<&PhpToken> = rest[..var]
        .iter()
        .copied()
        .filter(|t| !matches!(t.kind, K::Ellipsis | K::AmpersandFollowedByVarOrVararg))
        .collect();
    let name = format!(
        "{}{}",
        if variadic { "..." } else { "" },
        rest[var].text(src)
    );
    Some((type_text(src, &type_tokens), name))
}

/// The tag lines (`@param int $a`, …) of a PHPDoc stub for `decl`.
pub fn phpdoc_tags(decl: &Declaration) -> Vec<String> {
    match &decl.kind {
        DeclarationKind::Function {
            constructor,
            params,
            return_type,
            returns_value,
            throws,
        } => {
            let mut lines: Vec<String> = params
                .iter()
                .map(|(ty, name)| match ty {
                    Some(ty) => format!("@param {ty} {name}"),
                    None => format!("@param {name}"),
                })
                .collect();
            if !constructor {
                match return_type {
                    Some(ty) => lines.push(format!("@return {ty}")),
                    None if *returns_value => lines.push("@return mixed".into()),
                    None => {}
                }
            }
            lines.extend(throws.iter().map(|class| format!("@throws {class}")));
            lines
        }
        DeclarationKind::Property { var_type } => {
            vec![format!("@var {}", var_type.as_deref().unwrap_or("mixed"))]
        }
        DeclarationKind::ClassLike | DeclarationKind::Constant => Vec::new(),
    }
}

/// The lines after `/**` of a stub: an empty summary line, the tags and the
/// closing `*/`, each starting with `\n{indent} `. Returns the text and the
/// caret offset (end of the summary line) within it.
pub fn phpdoc_continuation(decl: Option<&Declaration>, indent: &str) -> (String, usize) {
    let mut text = format!("\n{indent} * ");
    let caret = text.len();
    let tags = decl.map(phpdoc_tags).unwrap_or_default();
    for tag in &tags {
        text.push_str(&format!("\n{indent} * {tag}"));
    }
    text.push_str(&format!("\n{indent} */"));
    (text, caret)
}

/// [`phpdoc_continuation`] with tags from the semantic model when known.
pub fn phpdoc_continuation_with(
    tags: Option<Vec<String>>,
    decl: Option<&Declaration>,
    indent: &str,
) -> (String, usize) {
    let Some(tags) = tags else {
        return phpdoc_continuation(decl, indent);
    };
    let mut text = format!("\n{indent} * ");
    let caret = text.len();
    for tag in &tags {
        text.push_str(&format!("\n{indent} * {tag}"));
    }
    text.push_str(&format!("\n{indent} */"));
    (text, caret)
}

/// PHP adjustments of an accepted completion: the `$` of variables, and a
/// `;` after a call that forms a whole statement (`foo|` → `foo();`).
pub fn completion_insert(
    variable: bool,
    callable: bool,
    mut insert: String,
    caret: Option<usize>,
    line_before: &str,
    line_after: &str,
    keys: &rustphp_settings::editor_pages::PhpSmartKeys,
) -> (String, Option<usize>) {
    if variable
        && keys.completion_insert_dollar
        && !insert.starts_with('$')
        && !line_before.ends_with('$')
    {
        insert.insert(0, '$');
        return (insert, caret.map(|c| c + 1));
    }
    let statement_start =
        line_before.trim().is_empty() || line_before.trim_end().ends_with([';', '{', '}']);
    if callable
        && keys.completion_insert_parentheses
        && insert.ends_with(')')
        && statement_start
        && line_after.trim().is_empty()
    {
        insert.push(';');
    }
    (insert, caret)
}

// ----- lexical context -------------------------------------------------------

/// The token containing `offset` (an unterminated token at the end of the
/// file contains the end offset too).
fn token_at(tokens: &[PhpToken], offset: usize, len: usize) -> Option<&PhpToken> {
    let off = ts(offset);
    let i = tokens.partition_point(|t| t.range.end() <= off);
    tokens
        .get(i)
        .filter(|t| t.range.start() <= off)
        .or_else(|| (offset == len).then(|| tokens.last()).flatten())
}

/// Whether `offset` is in inline HTML (outside `<?php … ?>`).
pub fn in_html(text: &str, offset: usize) -> bool {
    let (tokens, _) = php::tokenize(text);
    match token_at(&tokens, offset, text.len()) {
        Some(t) => t.kind == K::InlineHtml,
        // Empty file or the very end after `?>`.
        None => tokens.last().is_none_or(|t| t.kind == K::CloseTag),
    }
}

/// Capture the exact destination of a single-caret HTML-region paste without
/// changing the editor. The app asks before converting executable-looking PHP.
pub fn html_php_paste_choice(state: &EditorState, pasted: &str) -> Option<(TextRange, String)> {
    if state.language != Language::Php
        || state.doc.is_read_only()
        || state.is_large_file()
        || state.carets.len() != 1
        || state.column_mode
        || state.block.is_some()
        || state.virtual_caret(0).head != state.doc.offset_to_position(state.primary().head())
        || state.virtual_caret(0).anchor != state.doc.offset_to_position(state.primary().sel.anchor)
    {
        return None;
    }
    let range = if pasted.ends_with('\n') && !state.has_selection() {
        TextRange::empty(
            state
                .doc
                .line_range(state.doc.line_of(state.primary().head()))
                .start(),
        )
    } else {
        state.primary().range()
    };
    let wrapped = inline_html_paste(&state.doc.text(), state.path.as_deref(), range, pasted)?;
    Some((range, wrapped))
}

/// Wrap executable PHP pasted into inline HTML after a PHP closing tag.
/// This deliberately does not guess from arbitrary prose or convert templates.
/// Lexing is bounded and runs against the original document, before insertion.
pub fn inline_html_paste(
    source: &str,
    path: Option<&std::path::Path>,
    range: TextRange,
    pasted: &str,
) -> Option<String> {
    const MAX_PASTE: usize = 256 * 1024;
    const MAX_SOURCE: usize = 2 * 1024 * 1024;
    let path = path?.file_name()?.to_str()?.to_ascii_lowercase();
    if !path.ends_with(".php")
        || path.ends_with(".blade.php")
        || path.ends_with(".twig.php")
        || source.len() > MAX_SOURCE
        || pasted.len() > MAX_PASTE
        || pasted.trim().is_empty()
    {
        return None;
    }
    let start = usize::from(range.start());
    let end = usize::from(range.end());
    if start > end
        || end > source.len()
        || !source.is_char_boundary(start)
        || !source.is_char_boundary(end)
    {
        return None;
    }
    let (tokens, errors) = php::tokenize(source);
    if !errors.is_empty() {
        return None;
    }
    let html_start = if let Some(html) = tokens.iter().find(|t| {
        t.kind == K::InlineHtml
            && usize::from(t.range.start()) <= start
            && end <= usize::from(t.range.end())
    }) {
        usize::from(html.range.start())
    } else if start == source.len()
        && end == start
        && tokens.last().is_some_and(|t| t.kind == K::CloseTag)
    {
        start
    } else {
        return None;
    };
    // An HTML-only document, or a region before its first PHP island, is not
    // an invitation to turn markup or template expressions into executable PHP.
    if !tokens
        .iter()
        .any(|t| t.kind == K::CloseTag && usize::from(t.range.end()) <= html_start)
    {
        return None;
    }
    // Never inject PHP delimiters inside an HTML element or attribute. Limit
    // scanning to the current inline-HTML token (and to a small local window).
    if start - html_start > MAX_PASTE {
        return None;
    }
    let mut tag = false;
    let mut quote = None;
    for c in source[html_start..start].chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if tag && (c == '\'' || c == '"') {
            quote = Some(c);
        } else if c == '<' {
            tag = true;
        } else if c == '>' {
            tag = false;
        }
    }
    if tag || quote.is_some() {
        return None;
    }

    let trimmed = pasted.trim_start();
    if trimmed.starts_with("<?php") || trimmed.starts_with("<?=") {
        let (parts, errors) = php::tokenize(pasted);
        if !errors.is_empty()
            || !parts
                .iter()
                .any(|t| matches!(t.kind, K::OpenTag | K::OpenTagWithEcho))
        {
            return None;
        }
        // A complete island is already safe. An unclosed one would consume
        // all subsequent HTML: terminate it unless its last token is a comment
        // whose trailing newline is needed to keep the closer out of the comment.
        if parts.last().is_some_and(|t| t.kind == K::CloseTag)
            || (parts.last().is_some_and(|t| t.kind == K::InlineHtml)
                && parts.iter().any(|t| t.kind == K::CloseTag))
        {
            return None;
        }
        let mut result = pasted.to_owned();
        if parts
            .last()
            .is_some_and(|t| t.kind == K::Comment && t.text(pasted).starts_with("//"))
            && !result.ends_with('\n')
        {
            result.push('\n');
        }
        result.push_str(" ?>");
        return Some(result);
    }
    let candidate = format!("{PHP_PREFIX}{pasted}");
    let (parts, errors) = php::tokenize(&candidate);
    if !errors.is_empty()
        || parts.iter().skip(1).any(|t| {
            matches!(
                t.kind,
                K::OpenTag | K::OpenTagWithEcho | K::CloseTag | K::InlineHtml
            )
        })
    {
        return None;
    }
    let significant: Vec<_> = parts
        .iter()
        .skip(1)
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let first = significant.first()?;
    // Require a PHP-specific lexical signal. Bare names, markup, ordinary
    // HTML text and comments are intentionally left alone.
    let code = first.kind == K::Variable
        || matches!(
            first.kind,
            K::Echo
                | K::Print
                | K::If
                | K::Foreach
                | K::For
                | K::While
                | K::Switch
                | K::Function
                | K::Class
                | K::Return
                | K::Throw
                | K::New
                | K::Namespace
                | K::Use
        )
        || (first.kind.is_name()
            && significant.get(1).is_some_and(|t| t.kind == K::LParen)
            && significant.iter().any(|t| t.kind == K::Semicolon));
    if !code
        || !significant
            .iter()
            .any(|t| matches!(t.kind, K::Semicolon | K::RBrace))
    {
        return None;
    }
    let mut result = format!("<?php {pasted}");
    if parts
        .last()
        .is_some_and(|t| t.kind == K::Comment && t.text(&candidate).starts_with("//"))
        && !result.ends_with('\n')
    {
        result.push('\n');
    }
    result.push_str(" ?>");
    Some(result)
}

/// Whether `offset` lies inside a `/* … */` or `/** … */` comment (after its
/// opening and before its closing delimiter).
fn in_block_comment(tokens: &[PhpToken], text: &str, offset: usize) -> bool {
    token_at(tokens, offset, text.len()).is_some_and(|t| {
        let body = t.text(text);
        let start = usize::from(t.range.start());
        matches!(t.kind, K::Comment | K::DocComment)
            && body.starts_with("/*")
            && offset >= start + 2
            && (!body.ends_with("*/") || body.len() < 4 || offset <= usize::from(t.range.end()) - 2)
    })
}

/// Whether the `/**` ending at `offset` opens a comment that is not closed
/// before the next comment or declaration (just typed).
fn unclosed_doc_opener(text: &str, offset: usize) -> bool {
    let rest = &text[offset..];
    // `/**|*/` (auto-closed) counts as empty.
    let rest = rest.strip_prefix("*/").unwrap_or(rest);
    match rest.find("*/") {
        None => true,
        Some(close) => rest[..close].contains("/*"),
    }
}

/// Indentation after Enter: `(indent, closing line, closer indent)`.
pub fn enter_indent(
    before: &str,
    line_indent: usize,
    after: Option<char>,
    opts: &EditOptions,
) -> (usize, bool, usize) {
    let trimmed = before.trim_end();
    let step = opts.indent_size;
    let body = line_indent + step;
    if let Some(last) = trimmed.chars().last() {
        if matches!(last, '{' | '(' | '[') {
            let closer = match last {
                '{' => '}',
                '(' => ')',
                _ => ']',
            };
            return (body, after == Some(closer), line_indent);
        }
        if last == ':' && opts.php.indent_alternative_syntax && opens_alternative_block(trimmed) {
            return (body, false, line_indent);
        }
    }
    (line_indent, false, line_indent)
}

/// `if (…):`, `else:`, `foreach (…):`, `case X:`, `default:` …
fn opens_alternative_block(line: &str) -> bool {
    let line = line.trim_start();
    let word: String = line
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        word.as_str(),
        "if" | "elseif"
            | "else"
            | "for"
            | "foreach"
            | "while"
            | "switch"
            | "declare"
            | "case"
            | "default"
    )
}

/// Keywords that close an alternative-syntax block (dedented when typed).
fn closes_alternative_block(word: &str, typed: char) -> bool {
    let word = word.to_ascii_lowercase();
    match typed {
        ';' => matches!(
            word.as_str(),
            "endif" | "endforeach" | "endfor" | "endwhile" | "endswitch" | "enddeclare"
        ),
        ':' => word == "else" || word.starts_with("elseif") || word.starts_with("else if"),
        _ => false,
    }
}

/// Indentation of the line holding the `{` that a `}` typed at `offset`
/// would close.
fn open_brace_line_start(text: &str, offset: usize) -> Option<usize> {
    let (tokens, _) = php::tokenize(&text[..offset]);
    let mut depth = 0usize;
    for t in tokens.iter().rev() {
        match t.kind {
            K::RBrace => depth += 1,
            K::LBrace | K::CurlyOpen | K::DollarOpenCurlyBraces => {
                if depth == 0 {
                    let start = usize::from(t.range.start());
                    return Some(text[..start].rfind('\n').map_or(0, |n| n + 1));
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// Edits converting the single-quoted string at `offset` to double quotes
/// (keeping `$` so that it interpolates, which is why one converts).
pub fn single_to_double_quotes(text: &str, offset: usize) -> Option<Vec<(TextRange, String)>> {
    let (tokens, _) = php::tokenize(text);
    let t = token_at(&tokens, offset, text.len())?;
    let body = t.text(text);
    let prefix = usize::from(body.starts_with(['b', 'B']));
    if t.kind != K::ConstantEncapsedString
        || !body[prefix..].starts_with('\'')
        || !body.ends_with('\'')
        || body.len() < prefix + 2
        || !body.as_bytes()[..body.len() - 1]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count()
            .is_multiple_of(2)
    {
        return None;
    }
    let inner = &body[prefix + 1..body.len() - 1];
    let mut out = String::from(&body[..prefix]);
    out.push('"');
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek() {
                Some('\'') => {
                    out.push('\'');
                    chars.next();
                }
                Some('\\') => {
                    out.push_str("\\\\");
                    chars.next();
                }
                // `\n` is two characters in single quotes.
                _ => out.push_str("\\\\"),
            },
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out.push('"');
    Some(vec![(t.range, out)])
}

// ----- editor commands -------------------------------------------------------

impl EditorState {
    /// Enter in PHP for the cases the generic Enter does not cover: a
    /// PHPDoc stub after `/**` and `* ` continuation inside comments.
    pub(super) fn php_newline(&mut self, opts: &EditOptions) -> bool {
        if self.language != Language::Php
            || self.carets.len() != 1
            || self.has_selection()
            || self.is_large_file()
        {
            return false;
        }
        let head = self.primary().head();
        let line = self.doc.line_of(head);
        let lr = self.doc.line_range(line);
        let line_text = self.doc.line_text(line);
        let col = usize::from(head - lr.start()).min(line_text.len());
        let before = &line_text[..col];
        let after = &line_text[col..];
        let indent = leading_whitespace(&line_text).to_string();
        let text = self.doc.text();
        let offset = usize::from(head);
        // `/**` + Enter: PHPDoc stub.
        if opts.php.phpdoc_stub_on_enter
            && before.trim() == "/**"
            && matches!(after.trim(), "" | "*/")
            && unclosed_doc_opener(&text, offset)
        {
            let next_line = usize::from(lr.end());
            let decl = declaration_at(&text, (next_line + 1).min(text.len()))
                .filter(|_| next_line < text.len());
            let opener = usize::from(lr.start()) + before.rfind("/**").unwrap_or(0);
            let tags = self.semantic_phpdoc_tags(&text, Some(opener), decl.as_ref());
            let (insert, caret) = phpdoc_continuation_with(tags, decl.as_ref(), &indent);
            let range = TextRange::new(head, lr.start() + ts(line_text.len()));
            let group = self.group_for(LastOp::Other);
            self.apply(
                vec![Edit::replace(range, insert)],
                vec![Caret::at(head + ts(caret))],
                group,
                Some("PHPDoc stub"),
            );
            return true;
        }
        // Inside a doc / block comment: continue with `* `.
        if opts.php.continue_comments {
            let (tokens, _) = php::tokenize(&text);
            if in_block_comment(&tokens, &text, offset) && !after.trim_start().starts_with("*/") {
                let trimmed = before.trim_start();
                let prefix = if trimmed.starts_with("/*") {
                    format!("{indent} * ")
                } else if trimmed.starts_with('*') {
                    format!("{indent}* ")
                } else {
                    return false;
                };
                let ws_after = leading_whitespace(after).len();
                let range = TextRange::new(head, head + ts(ws_after));
                let insert = format!("\n{prefix}");
                let group = self.group_for(LastOp::Other);
                let caret = head + ts(insert.len());
                self.apply(
                    vec![Edit::replace(range, insert)],
                    vec![Caret::at(caret)],
                    group,
                    None,
                );
                return true;
            }
        }
        false
    }

    /// PHP typing helpers; true when the character was handled.
    pub(super) fn php_smart_char(&mut self, c: char, opts: &EditOptions) -> bool {
        if self.language != Language::Php || self.carets.len() != 1 || self.is_large_file() {
            return false;
        }
        let head = self.primary().head();
        let offset = usize::from(head);
        let line = self.doc.line_of(head);
        let lr = self.doc.line_range(line);
        let line_text = self.doc.line_text(line);
        let col = usize::from(head - lr.start()).min(line_text.len());
        let before = &line_text[..col];
        match c {
            '}' if opts.php.reindent_closing
                && opts.auto_indent
                && before.trim().is_empty()
                && self.doc.char_at(head) != Some('}') =>
            {
                let text = self.doc.text();
                let Some(open_line) = open_brace_line_start(&text, offset) else {
                    return false;
                };
                let open_indent = indent_width(
                    &text[open_line
                        ..text[open_line..]
                            .find('\n')
                            .map_or(text.len(), |n| open_line + n)],
                    opts.tab_size,
                );
                let indent = make_indent(open_indent, opts.use_tabs, opts.tab_size);
                let range = TextRange::new(lr.start(), head);
                let caret = lr.start() + ts(indent.len() + 1);
                let group = self.group_for(LastOp::Typing);
                self.apply(
                    vec![Edit::replace(range, format!("{indent}}}"))],
                    vec![Caret::at(caret)],
                    group,
                    None,
                );
                true
            }
            ';' | ':' if opts.php.reindent_closing && opts.auto_indent => {
                let word = before.trim();
                if !closes_alternative_block(word, c) || !line_text[col..].trim().is_empty() {
                    return false;
                }
                // Dedent to the closest line above that is indented less.
                let current = indent_width(&line_text, opts.tab_size);
                let mut target = None;
                for l in (0..line).rev() {
                    let t = self.doc.line_text(l);
                    if t.trim().is_empty() {
                        continue;
                    }
                    let w = indent_width(&t, opts.tab_size);
                    if w < current {
                        target = Some(w);
                        break;
                    }
                }
                let Some(target) = target else {
                    return false;
                };
                let indent = make_indent(target, opts.use_tabs, opts.tab_size);
                let ws = leading_whitespace(&line_text).len();
                let range = TextRange::new(lr.start(), head);
                let new = format!("{indent}{}{c}", &before[ws..]);
                let caret = lr.start() + ts(new.len());
                let group = self.group_for(LastOp::Typing);
                self.apply(
                    vec![Edit::replace(range, new)],
                    vec![Caret::at(caret)],
                    group,
                    None,
                );
                true
            }
            '?' if opts.php.auto_close_php_tags && before.ends_with('<') => {
                let text = self.doc.text();
                if !in_html(&text, offset) || text[offset..].starts_with('?') {
                    return false;
                }
                let group = self.group_for(LastOp::Typing);
                self.apply(
                    vec![Edit::insert(head, "??>".to_string())],
                    vec![Caret::at(head + ts(1))],
                    group,
                    None,
                );
                true
            }
            '{' if opts.php.wrap_interpolation_braces => {
                let text = self.doc.text();
                let (tokens, _) = php::tokenize(&text);
                let i = tokens.partition_point(|t| t.range.start() < head);
                let Some(var) = tokens
                    .get(i)
                    .filter(|t| t.kind == K::Variable && t.range.start() == head)
                else {
                    return false;
                };
                let in_string = i > 0
                    && matches!(
                        tokens[i - 1].kind,
                        K::EncapsedAndWhitespace | K::DoubleQuote | K::StartHeredoc | K::Backtick
                    );
                if !in_string {
                    return false;
                }
                let end = var.range.end();
                let group = self.group_for(LastOp::Typing);
                self.apply(
                    vec![
                        Edit::insert(head, "{".to_string()),
                        Edit::insert(end, "}".to_string()),
                    ],
                    vec![Caret::at(head + ts(1))],
                    group,
                    None,
                );
                true
            }
            _ => false,
        }
    }

    /// Line-comment style at the selected lines: `None` when the lines are
    /// inline HTML (commented with `<!-- -->`), else `//` or `#`.
    pub(super) fn php_line_comment_prefix(&self) -> Option<&'static str> {
        let prefs = &self.preferences.php_smart_keys;
        if prefs.html_comments_in_html {
            let line = self.doc.line_of(self.primary().range().start());
            let text = self.doc.text();
            let lr = self.doc.line_range(line);
            let first =
                usize::from(lr.start()) + leading_whitespace(&self.doc.line_text(line)).len();
            if in_html(&text, first) {
                return None;
            }
        }
        Some(if prefs.line_comment_hash { "#" } else { "//" })
    }

    /// The semantic model's tags for `decl` (the unclosed `/**` at `opener`
    /// blanked out so it does not swallow the code).
    fn semantic_phpdoc_tags(
        &self,
        text: &str,
        opener: Option<usize>,
        decl: Option<&Declaration>,
    ) -> Option<Vec<String>> {
        let provider = self.phpdoc_tags.as_ref()?;
        let decl = decl?;
        let mut code = text.to_string();
        if let Some(at) = opener.filter(|at| code.get(*at..*at + 3) == Some("/**")) {
            code.replace_range(at..at + 3, "   ");
        }
        (provider.0)(&code, decl.start)
    }

    /// Ctrl+Shift+/ on a declaration line (no selection): inserts a PHPDoc
    /// stub above it. Returns false when the caret line is no declaration or
    /// is already documented.
    pub(super) fn php_insert_phpdoc_above(&mut self) -> bool {
        if self.language != Language::Php || self.carets.len() != 1 || self.has_selection() {
            return false;
        }
        let line = self.doc.line_of(self.primary().head());
        let lr = self.doc.line_range(line);
        let line_text = self.doc.line_text(line);
        let indent = leading_whitespace(&line_text).to_string();
        let start = usize::from(lr.start());
        let text = self.doc.text();
        if in_html(&text, start + indent.len()) {
            return false;
        }
        let Some(decl) = declaration_at(&text, start) else {
            return false;
        };
        if decl.start >= usize::from(lr.end()) {
            return false;
        }
        // Already documented: the previous non-blank line ends a doc comment.
        let documented = (0..line)
            .rev()
            .map(|l| self.doc.line_text(l))
            .find(|t| !t.trim().is_empty())
            .is_some_and(|t| t.trim_end().ends_with("*/"));
        if documented {
            return false;
        }
        let tags = self.semantic_phpdoc_tags(&text, None, Some(&decl));
        let (rest, caret) = phpdoc_continuation_with(tags, Some(&decl), &indent);
        let insert = format!("{indent}/**{rest}\n");
        let group = self.group_for(LastOp::Other);
        self.apply(
            vec![Edit::insert(lr.start(), insert)],
            vec![Caret::at(lr.start() + ts(indent.len() + 3 + caret))],
            group,
            Some("PHPDoc"),
        );
        true
    }

    /// Lexer errors and encoding problems of a PHP file (cached per version).
    pub fn php_diagnostics(&mut self) -> Vec<Diagnostic> {
        let version = self.doc.version();
        if let Some((v, d)) = &self.php_diagnostics_cache {
            if *v == version {
                return d.clone();
            }
        }
        let diagnostics = if self.is_large_file() {
            Vec::new()
        } else {
            php_file_diagnostics(&self.doc.text(), self.doc.encoding())
        };
        self.php_diagnostics_cache = Some((version, diagnostics.clone()));
        diagnostics
    }

    /// Context actions of PHP files for Alt+Enter: `(title, edits)`.
    pub fn php_intentions(&self) -> Vec<(String, Vec<(TextRange, String)>)> {
        if self.language != Language::Php || self.is_large_file() {
            return Vec::new();
        }
        let head = usize::from(self.primary().head());
        let text = self.doc.text();
        let mut out = Vec::new();
        if let Some(edits) = single_to_double_quotes(&text, head) {
            out.push(("Convert to double-quoted string".to_string(), edits));
        }
        out
    }
}

/// Diagnostics of a PHP source: lexer errors, a BOM before `<?php`, and a
/// `declare(encoding=…)` that disagrees with `encoding`.
pub fn php_file_diagnostics(text: &str, encoding: Encoding) -> Vec<Diagnostic> {
    let (tokens, mut out) = php::tokenize(text);
    if encoding == Encoding::Utf8Bom {
        if let Some(open) = tokens
            .first()
            .filter(|t| matches!(t.kind, K::OpenTag | K::OpenTagWithEcho))
        {
            out.push(Diagnostic::new(
                TextRange::new(open.range.start(), open.range.start() + ts(open.text(text).trim_end().len())),
                Severity::Warning,
                "PhpBomBeforeOpenTag",
                "The UTF-8 BOM before '<?php' is sent as output: header() and session_start() fail with \
                 'headers already sent'. Convert the file to UTF-8 without BOM (File › File Encoding).",
            ));
        }
    }
    if let Some(name) = rustphp_text::php_declared_encoding_name(text.as_bytes()) {
        let at = text.find(name).unwrap_or(0);
        let range = TextRange::new(ts(at), ts(at + name.len()));
        let actual = if encoding == Encoding::Utf8Bom {
            Encoding::Utf8
        } else {
            encoding
        };
        match rustphp_text::php_declared_encoding(text.as_bytes()) {
            Some(declared) if declared != actual => out.push(Diagnostic::new(
                range,
                Severity::Warning,
                "PhpDeclareEncodingMismatch",
                format!(
                    "declare(encoding='{name}') does not match the file encoding {}",
                    actual.label()
                ),
            )),
            Some(_) => {}
            None => out.push(Diagnostic::new(
                range,
                Severity::WeakWarning,
                "PhpDeclareEncodingUnknown",
                format!(
                    "Unsupported encoding '{name}': the file is read with its detected encoding"
                ),
            )),
        }
    }
    out
}

#[cfg(test)]
mod tests;
