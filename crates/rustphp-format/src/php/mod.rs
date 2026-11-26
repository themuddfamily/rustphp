//! The native PHP formatter (roadmap §4 "PHP formatter engine"): Reformat
//! Code for a file, a selection or the line being typed, Optimize Imports
//! ([`imports`]) and Rearrange Code ([`arrange`]), all driven by the PHP code
//! style ([`PhpStyle`]) and working on the lossless CST of
//! `rustphp_syntax::php`.
//!
//! Formatting rewrites whitespace between PHP tokens (plus the opt-in code
//! conversions of the style: keyword / `true` / `null` case, short arrays,
//! trailing commas in multiline arrays). Standalone inline-HTML tokens are
//! delegated to the conservative HTML fragment formatter, which changes only
//! tag trivia; fragments crossing PHP boundaries or containing template
//! syntax stay verbatim. Every result must parse without errors and retain
//! the same PHP token / node structure and HTML content ([`fingerprint`]);
//! otherwise formatting fails with [`PhpFormatError::Unsafe`]. Files that do
//! not parse cleanly are refused.

pub mod arrange;
pub mod imports;
mod layout;
mod phpdoc;
mod statement_conversion;

#[cfg(test)]
mod conversion_rules_tests;
#[cfg(test)]
mod first_column_tag_indent_tests;
#[cfg(test)]
mod tests;

use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;
use rustphp_syntax::php::{parse, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use rustphp_syntax::rowan::NodeOrToken;

pub use arrange::rearrange_php;
pub use imports::{optimize_php_imports, unused_php_imports};

/// Why PHP formatting did not happen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhpFormatError {
    #[error("the file has syntax errors (line {line}: {message})")]
    Syntax { line: usize, message: String },
    #[error("formatting would change the code ({0}); the file was left unchanged")]
    Unsafe(String),
}

/// One replacement in the original text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpEdit {
    pub range: TextRange,
    pub text: String,
}

fn check_syntax(text: &str) -> Result<PhpSyntaxNode, PhpFormatError> {
    let parse = parse(text);
    if let Some(error) = parse.errors().first() {
        let offset = usize::from(error.range.start()).min(text.len());
        return Err(PhpFormatError::Syntax {
            line: text[..offset].matches('\n').count() + 1,
            message: error.message.clone(),
        });
    }
    Ok(parse.syntax_node())
}

/// Formats a whole PHP file.
pub fn format_php(text: &str, style: &PhpStyle) -> Result<String, PhpFormatError> {
    let edits = php_format_edits(text, style, None)?;
    Ok(apply(text, &edits))
}

/// Formats the lines of `range` (Reformat Code with a selection): only the
/// whitespace and tokens inside the range change.
pub fn format_php_range(
    text: &str,
    style: &PhpStyle,
    range: TextRange,
) -> Result<String, PhpFormatError> {
    let edits = php_format_edits(text, style, Some(range))?;
    Ok(apply(text, &edits))
}

/// Formatting on typing: after `}`, `;`, `:` or Enter, reformats the line
/// at `offset` (its indentation and spacing). `None` when nothing changes or
/// the file does not parse.
pub fn php_on_type_edits(text: &str, style: &PhpStyle, offset: TextSize) -> Option<Vec<PhpEdit>> {
    let offset = usize::from(offset).min(text.len());
    // A just-typed `}` formats the whole construct it closes (the reference IDE's
    // on-type behaviour): from the line of the statement or declaration
    // owning the brace, not just the closing line.
    let owner_start = (offset > 0 && text.as_bytes()[offset - 1] == b'}')
        .then(|| {
            let root = rustphp_syntax::php::parse(text).syntax_node();
            let token = root
                .token_at_offset(TextSize::from(offset as u32 - 1))
                .right_biased()?;
            (token.kind().token() == Some(rustphp_syntax::php::PhpTokenKind::RBrace))
                .then(|| {
                    token.parent_ancestors().find(|node| {
                        <rustphp_syntax::php::ast::Stmt as rustphp_syntax::php::ast::PhpAstNode>::can_cast(
                                node.kind(),
                            )
                            || matches!(
                                node.kind().node(),
                                Some(
                                    rustphp_syntax::php::PhpNodeKind::MethodDecl
                                        | rustphp_syntax::php::PhpNodeKind::PropertyDecl
                                        | rustphp_syntax::php::PhpNodeKind::Closure
                                        | rustphp_syntax::php::PhpNodeKind::MatchExpr
                                )
                            )
                    })
                })
                .flatten()
                .map(|node| usize::from(node.text_range().start()))
        })
        .flatten();
    let line_start = owner_start.unwrap_or(offset);
    let start = text[..line_start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
    let range = TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32));
    let edits = php_format_edits(text, style, Some(range)).ok()?;
    // Typing never changes the lines before the edited construct: an edit of
    // the gap before its first token keeps only that line's indentation.
    let first = start + text[start..].len() - text[start..].trim_start_matches([' ', '\t']).len();
    let edits: Vec<PhpEdit> = edits
        .into_iter()
        .filter_map(|edit| {
            let edit_start = usize::from(edit.range.start());
            let end = usize::from(edit.range.end());
            if edit_start > first || end > first {
                return Some(edit);
            }
            if end < start || text[start.max(edit_start)..end].contains('\n') {
                return None;
            }
            let indent = edit.text.rsplit('\n').next().unwrap_or_default();
            let from = start.max(edit_start);
            (text[from..end] != *indent).then(|| PhpEdit {
                range: TextRange::new(TextSize::from(from as u32), edit.range.end()),
                text: indent.to_owned(),
            })
        })
        .collect();
    (!edits.is_empty()).then_some(edits)
}

/// The edits formatting makes (sorted, non-overlapping), restricted to
/// `range` when given. The result of applying them is verified.
pub fn php_format_edits(
    text: &str,
    style: &PhpStyle,
    range: Option<TextRange>,
) -> Result<Vec<PhpEdit>, PhpFormatError> {
    php_format_edits_inner(text, style, range, true)
}

fn php_format_edits_inner(
    text: &str,
    style: &PhpStyle,
    range: Option<TextRange>,
    conversions: bool,
) -> Result<Vec<PhpEdit>, PhpFormatError> {
    let root = check_syntax(text)?;
    if conversions {
        if let Some(converted) = statement_conversion::prepare(&root, text, style, range)? {
            let delta = TextSize::from((converted.len() - text.len()) as u32);
            let adjusted = range.map(|r| TextRange::new(r.start(), r.end() + delta));
            let layout = php_format_edits_inner(&converted, style, adjusted, true)?;
            let formatted = apply(&converted, &layout);
            return Ok(conversion_edit(text, &formatted));
        }
    }
    let crlf = text.contains("\r\n");
    // Wrapping and alignment decisions need the line widths of a pass:
    // re-run until chopped, fill-wrapped and aligned lists are stable.
    let mut chop = std::collections::HashSet::new();
    let mut fill = std::collections::HashSet::new();
    let mut list_join = std::collections::HashSet::new();
    let mut align = std::collections::HashMap::new();
    let mut chains = std::collections::HashMap::new();
    let mut special_wrap = std::collections::HashMap::new();
    let mut layout = layout::Layout::new(&root, text, style, range);
    for _ in 0..4 {
        layout = layout::Layout::new(&root, text, style, range);
        layout.chop = chop.clone();
        layout.fill = fill.clone();
        layout.list_join = list_join.clone();
        layout.align = align.clone();
        layout.chains = chains.clone();
        layout.special_wrap = special_wrap.clone();
        layout.run();
        let more_chop = layout.lists_to_chop();
        let (more_fill, more_join) = layout.lists_to_fill();
        let more_align = layout.alignment_columns(range);
        let more_chains = layout.chain_layout();
        let more_special = layout.attribute_match_layout();
        if more_chop.is_subset(&chop)
            && more_fill.is_subset(&fill)
            && more_join.is_subset(&list_join)
            && more_align == align
            && more_chains == chains
            && more_special == special_wrap
        {
            break;
        }
        chop.extend(more_chop);
        fill.extend(more_fill);
        list_join.extend(more_join);
        align = more_align;
        chains = more_chains;
        special_wrap = more_special;
    }
    // Gaps kept verbatim (conservative layouts) may already hold "\r\n".
    let newline = |s: String| {
        if crlf {
            s.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            s
        }
    };
    let mut edits = Vec::new();
    let mut html_changed = false;
    let mut doc_changed = false;
    let wanted = |r: TextRange| match range {
        None => true,
        // A gap ending at the start can supply the selected token's indent;
        // a gap starting at the exclusive end belongs to the next statement.
        Some(range) => r.end() >= range.start() && r.start() < range.end(),
    };
    for i in 0..layout.len() {
        let gap = layout.item_gap(i);
        let gap_text = std::mem::take(&mut layout.gaps[i]);
        let new_gap = if layout.is_disabled(i) {
            gap_text
        } else {
            newline(gap_text)
        };
        if text[gap] != new_gap && wanted(gap) {
            edits.push(PhpEdit {
                range: gap,
                text: new_gap,
            });
        }
        let token = layout.item_range(i);
        if layout.is_inline_html(i) {
            // A range selection must contain the entire HTML token: a tag
            // split across the selection boundary cannot be safely edited.
            if !layout.is_disabled(i)
                && range.is_none_or(|r| r.start() <= token.start() && token.end() <= r.end())
            {
                if let Ok(rendered) = crate::fragments::format(
                    crate::fragments::Language::Html,
                    &text[token],
                    crate::fragments::Options::default(),
                ) {
                    if text[token] != rendered {
                        edits.push(PhpEdit {
                            range: token,
                            text: rendered,
                        });
                        html_changed = true;
                    }
                }
            }
            continue;
        }
        let mut replacement = layout.replace[i].take();
        if layout.append_comma[i] {
            replacement = Some(format!(
                "{},",
                replacement.as_deref().unwrap_or(&text[token])
            ));
        }
        if let Some(replacement) = replacement.map(newline) {
            let whole_doc = !layout.is_doc_comment(i)
                || range.is_none_or(|r| r.start() <= token.start() && token.end() <= r.end());
            if text[token] != replacement && wanted(token) && whole_doc {
                doc_changed |= layout.is_doc_comment(i) && layout.doc_changed;
                edits.push(PhpEdit {
                    range: token,
                    text: replacement,
                });
            }
        }
    }
    let (trailing, new) = layout.trailing();
    let new = newline(new);
    if !layout.trailing_disabled()
        && text[trailing] != new
        && (range.is_none() || range.is_some_and(|r| r.end() >= trailing.start()))
    {
        edits.push(PhpEdit {
            range: trailing,
            text: new,
        });
    }
    let formatted = apply(text, &edits);
    verify(
        text,
        &formatted,
        html_changed,
        doc_changed,
        layout.branch_changed,
    )?;
    if conversions
        && [
            "IF_BRACE_FORCE",
            "FOR_BRACE_FORCE",
            "WHILE_BRACE_FORCE",
            "DOWHILE_BRACE_FORCE",
        ]
        .iter()
        .any(|key| style.choice(key) == "if_multiline")
    {
        let after_root = check_syntax(&formatted)?;
        if let Some(converted) = statement_conversion::prepare(
            &after_root,
            &formatted,
            style,
            conversion_range(range, &edits),
        )? {
            let delta = TextSize::from((converted.len() - formatted.len()) as u32);
            let adjusted =
                conversion_range(range, &edits).map(|r| TextRange::new(r.start(), r.end() + delta));
            let laid_out = php_format_edits_inner(&converted, style, adjusted, false)?;
            return Ok(conversion_edit(text, &apply(&converted, &laid_out)));
        }
    }
    Ok(edits)
}

/// Applies sorted, non-overlapping edits.
pub fn conversion_range(range: Option<TextRange>, edits: &[PhpEdit]) -> Option<TextRange> {
    let range = range?;
    let offset = |position: TextSize, end: bool| {
        let mut delta = 0isize;
        for edit in edits {
            if edit.range.end() <= position {
                delta += edit.text.len() as isize - usize::from(edit.range.len()) as isize;
            } else if edit.range.start() <= position {
                return TextSize::from(
                    (usize::from(edit.range.start()) as isize
                        + delta
                        + if end { edit.text.len() as isize } else { 0 })
                        as u32,
                );
            } else {
                break;
            }
        }
        TextSize::from((usize::from(position) as isize + delta) as u32)
    };
    Some(TextRange::new(
        offset(range.start(), false),
        offset(range.end(), true),
    ))
}

fn conversion_edit(before: &str, after: &str) -> Vec<PhpEdit> {
    let mut start = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(start) || !after.is_char_boundary(start) {
        start -= 1;
    }
    if start == before.len() && start == after.len() {
        return Vec::new();
    }
    let mut suffix = before[start..]
        .bytes()
        .rev()
        .zip(after[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(before.len() - suffix)
        || !after.is_char_boundary(after.len() - suffix)
    {
        suffix -= 1;
    }
    vec![PhpEdit {
        range: TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((before.len() - suffix) as u32),
        ),
        text: after[start..after.len() - suffix].to_string(),
    }]
}

pub fn apply(text: &str, edits: &[PhpEdit]) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut last = 0;
    for edit in edits {
        let start = usize::from(edit.range.start());
        out.push_str(&text[last..start]);
        out.push_str(&edit.text);
        last = usize::from(edit.range.end());
    }
    out.push_str(&text[last..]);
    out
}

fn canonical_elseif(source: &str, root: &PhpSyntaxNode) -> String {
    let mut out = source.to_string();
    for (else_range, if_range) in layout::combinable_else_if(root, source).into_iter().rev() {
        out.replace_range(
            usize::from(else_range.start())..usize::from(if_range.end()),
            "elseif",
        );
    }
    out
}

fn verify(
    before: &str,
    after: &str,
    html_changed: bool,
    doc_changed: bool,
    branch_changed: bool,
) -> Result<(), PhpFormatError> {
    if before == after {
        return Ok(());
    }
    let reparsed = parse(after);
    if let Some(error) = reparsed.errors().first() {
        return Err(PhpFormatError::Unsafe(format!(
            "the result does not parse: {}",
            error.message
        )));
    }
    let before_root = parse(before).syntax_node();
    let after_root = reparsed.syntax_node();
    let (before_root, after_root) = if branch_changed {
        let normalized_before = parse(&canonical_elseif(before, &before_root));
        let normalized_after = parse(&canonical_elseif(after, &after_root));
        if !normalized_before.errors().is_empty() || !normalized_after.errors().is_empty() {
            return Err(PhpFormatError::Unsafe(
                "the else-if conversion cannot be verified".into(),
            ));
        }
        (
            normalized_before.syntax_node(),
            normalized_after.syntax_node(),
        )
    } else {
        (before_root, after_root)
    };
    let old = fingerprint_with_style(&before_root, html_changed, doc_changed);
    let new = fingerprint_with_style(&after_root, html_changed, doc_changed);
    if old != new {
        let position = old
            .iter()
            .zip(&new)
            .position(|(a, b)| a != b)
            .unwrap_or(old.len().min(new.len()));
        let near =
            |v: &[String]| v[position.saturating_sub(3)..(position + 3).min(v.len())].join(" ");
        return Err(PhpFormatError::Unsafe(format!(
            "structure differs near `{}` → `{}`",
            near(&old),
            near(&new)
        )));
    }
    Ok(())
}

/// The structure of a PHP tree modulo whitespace and the formatter's code
/// conversions: node kinds and token texts (keywords and `true` / `false` /
/// `null` lower-cased, `array(…)` as `[…]`, trailing commas in arrays
/// dropped, comments with their trailing whitespace trimmed and PHPDoc lines
/// stripped of their indentation). Inline HTML is kept byte-for-byte.
pub fn fingerprint(root: &PhpSyntaxNode) -> Vec<String> {
    fingerprint_with_style(root, false, false)
}

/// [`fingerprint`] with PHPDoc layout whitespace normalized, as the formatter's
/// own verification does when it reformats doc comments (literal quoted types
/// and inline code keep their bytes).
pub fn fingerprint_normalizing_docs(root: &PhpSyntaxNode) -> Vec<String> {
    fingerprint_with_style(root, false, true)
}

fn doc_identity(text: &str) -> String {
    phpdoc::identity(text)
}

fn fingerprint_with_style(
    root: &PhpSyntaxNode,
    normalize_html: bool,
    normalize_doc: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    // `new Foo` and `new Foo()` are the same expression (NEW_WITH_PARENTHESES).
    let mut skipped: Option<PhpSyntaxNode> = None;
    let mut heredoc_indent: Vec<(TextRange, usize)> = Vec::new();
    for event in root.preorder_with_tokens() {
        if let Some(node) = &skipped {
            if let rustphp_syntax::rowan::WalkEvent::Leave(NodeOrToken::Node(left)) = &event {
                if left == node {
                    skipped = None;
                }
            }
            continue;
        }
        match event {
            rustphp_syntax::rowan::WalkEvent::Enter(NodeOrToken::Node(node)) => {
                if node.kind().node() == Some(N::ArgList)
                    && node
                        .parent()
                        .is_some_and(|parent| parent.kind().node() == Some(N::NewExpr))
                    && node.children().next().is_none()
                    && node
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| !t.kind().is_trivia() && t.kind() != T::Whitespace)
                        .count()
                        == 2
                {
                    skipped = Some(node);
                    continue;
                }
                // `use A, B;` and `use A; use B;` (TRAIT_USE_ONE_PER_STATEMENT).
                if let Some(names) = layout::plain_trait_use(&node) {
                    for name in names {
                        out.extend(["(TraitUse", "use", "(NameList"].map(String::from));
                        out.extend(fingerprint_with_style(&name, normalize_html, normalize_doc));
                        out.extend([")", ";", ")"].map(String::from));
                    }
                    skipped = Some(node);
                    continue;
                }
                // `static public` and `public static` (modifier order conversion).
                if statement_conversion::plain_modifiers(&node) {
                    let mut modifiers: Vec<String> = node
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| t.kind() != T::Whitespace)
                        .map(|t| t.text().to_ascii_lowercase())
                        .collect();
                    modifiers.sort();
                    out.push("(ModifierList".into());
                    out.extend(modifiers);
                    out.push(")".into());
                    skipped = Some(node);
                    continue;
                }
                if node.kind().node() == Some(N::Heredoc) {
                    heredoc_indent.push((node.text_range(), layout::heredoc_closing_indent(&node)));
                }
                out.push(format!("({}", node.kind().node().map_or("?", N::name)));
            }
            rustphp_syntax::rowan::WalkEvent::Leave(NodeOrToken::Node(_)) => out.push(")".into()),
            rustphp_syntax::rowan::WalkEvent::Enter(NodeOrToken::Token(token)) => {
                let kind = token.kind().token().unwrap_or(T::BadCharacter);
                let parent = token.parent().and_then(|p| p.kind().node());
                let text = token.text();
                match kind {
                    T::Whitespace => continue,
                    T::InlineHtml if normalize_html => out.push(
                        crate::fragments::format(
                            crate::fragments::Language::Html,
                            text,
                            crate::fragments::Options::default(),
                        )
                        .unwrap_or_else(|_| text.to_string()),
                    ),
                    // `const X` and `public const X` (CLASS_CONSTANT_VISIBILITY).
                    T::Const if layout::const_without_visibility(&token) => {
                        out.extend(["(ModifierList", "public", ")", "const"].map(String::from));
                    }
                    T::OpenTag => out.push(text.trim_end().to_ascii_lowercase()),
                    // A flexible heredoc's value does not include the closing
                    // marker's indentation: compare bodies without it.
                    T::EncapsedAndWhitespace | T::EndHeredoc
                        if heredoc_indent
                            .iter()
                            .any(|(range, _)| range.contains_range(token.text_range())) =>
                    {
                        let strip = heredoc_indent
                            .iter()
                            .rev()
                            .find(|(range, _)| range.contains_range(token.text_range()))
                            .map_or(0, |(_, strip)| *strip);
                        let at_line_start = token
                            .prev_token()
                            .is_some_and(|previous| previous.text().ends_with('\n'));
                        out.push(layout::strip_heredoc_indent(text, strip, at_line_start));
                    }
                    T::DocComment if normalize_doc => out.push(doc_identity(text)),
                    T::Comment | T::DocComment => out.push(
                        text.lines()
                            .map(|l| l.trim())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    T::Array if parent == Some(N::ArrayExpr) => continue,
                    T::LParen | T::RParen if parent == Some(N::ArrayExpr) => {
                        out.push(if kind == T::LParen { "[" } else { "]" }.into())
                    }
                    T::Comma
                        if matches!(
                            parent,
                            Some(
                                N::ArrayExpr
                                    | N::ArgList
                                    | N::ParamList
                                    | N::ClosureUseList
                                    | N::MatchArmList
                            )
                        ) =>
                    {
                        let next = token
                            .siblings_with_tokens(rustphp_syntax::rowan::Direction::Next)
                            .skip(1)
                            .find(|e| !e.kind().is_trivia() && e.kind() != T::Whitespace);
                        if next.is_some_and(|e| {
                            matches!(e.kind().token(), Some(T::RBracket | T::RParen | T::RBrace))
                        }) {
                            continue;
                        }
                        out.push(",".into());
                    }
                    _ if kind.is_keyword() && !layout::keyword_is_name(&token) => {
                        out.push(text.to_ascii_lowercase())
                    }
                    T::String if parent == Some(N::Name) => {
                        let lower = text.to_ascii_lowercase();
                        let is_const = matches!(lower.as_str(), "true" | "false" | "null");
                        out.push(if is_const { lower } else { text.to_string() });
                    }
                    _ => out.push(text.to_string()),
                }
            }
            _ => {}
        }
    }
    out
}
