//! PHP fold regions (roadmap §1.1 "PHP folding") from the native PHP lexer:
//! class / function / closure / other `{}` bodies, `use` import blocks,
//! PHPDoc and block comments, `#[…]` attribute lists, array literals,
//! heredocs, `<?php … ?>` blocks inside HTML, and `// region` /
//! `// <editor-fold desc="…">` custom regions.
//!
//! Bracketed regions keep the line of the closing bracket visible, like the
//! other bracket-based folds; comments, heredocs and regions hide through
//! their last line.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{self, PhpToken, PhpTokenKind as K};

use super::syntax_support::{FoldKind, FoldRegion};

fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}

/// Fold regions of the PHP source `text`, sorted by first line (outer first).
pub fn fold_regions(text: &str, line_of: &dyn Fn(TextSize) -> usize) -> Vec<FoldRegion> {
    let (tokens, _) = php::tokenize(text);
    let mut out = Vec::new();
    let significant: Vec<usize> = (0..tokens.len())
        .filter(|&i| !tokens[i].kind.is_trivia())
        .collect();
    brackets(&tokens, &significant, line_of, &mut out);
    comments_and_strings(text, &tokens, line_of, &mut out);
    imports(&tokens, &significant, line_of, &mut out);
    php_blocks(&tokens, line_of, &mut out);
    custom_regions(text, &tokens, line_of, &mut out);
    out.sort_by_key(|r| (r.first_line, std::cmp::Reverse(r.last_line)));
    out.dedup_by_key(|r| r.first_line);
    out
}

/// What a `{` opens, from the tokens before it.
fn brace_kind(tokens: &[PhpToken], significant: &[usize], at: usize) -> FoldKind {
    // Walk back over the header: `function f(...): T`, `class A extends B`, `fn`…
    let mut depth = 0i32;
    for &j in significant[..at].iter().rev() {
        match tokens[j].kind {
            K::RParen | K::RBracket => depth += 1,
            K::LParen | K::LBracket => depth -= 1,
            _ if depth > 0 => {}
            K::Function | K::Fn => return FoldKind::Function,
            K::Class | K::Interface | K::Trait | K::Enum => return FoldKind::Class,
            K::Semicolon | K::LBrace | K::RBrace | K::OpenTag | K::OpenTagWithEcho => {
                return FoldKind::Block
            }
            // A `match`/`if` header, or a statement.
            K::If
            | K::ElseIf
            | K::Else
            | K::For
            | K::Foreach
            | K::While
            | K::Switch
            | K::Try
            | K::Catch
            | K::Finally
            | K::Match
            | K::Do
            | K::Declare
            | K::Namespace => return FoldKind::Block,
            _ => {}
        }
        if depth < 0 {
            return FoldKind::Block;
        }
    }
    FoldKind::Block
}

fn brackets(
    tokens: &[PhpToken],
    significant: &[usize],
    line_of: &dyn Fn(TextSize) -> usize,
    out: &mut Vec<FoldRegion>,
) {
    // (index into `significant`, opening kind, is `array(`, is `#[`)
    let mut stack: Vec<(usize, K, bool, bool)> = Vec::new();
    for (si, &i) in significant.iter().enumerate() {
        let t = tokens[i];
        match t.kind {
            K::LBrace | K::CurlyOpen | K::DollarOpenCurlyBraces => {
                stack.push((si, K::LBrace, false, false))
            }
            K::LBracket => stack.push((si, K::LBracket, false, false)),
            K::Attribute => stack.push((si, K::LBracket, false, true)),
            K::LParen => {
                let array = si > 0 && tokens[significant[si - 1]].kind == K::Array;
                stack.push((si, K::LParen, array, false));
            }
            K::RBrace | K::RBracket | K::RParen => {
                let open_kind = match t.kind {
                    K::RBrace => K::LBrace,
                    K::RBracket => K::LBracket,
                    _ => K::LParen,
                };
                // Recover from unbalanced code: pop to the matching opener.
                let Some(pos) = stack.iter().rposition(|(_, k, _, _)| *k == open_kind) else {
                    continue;
                };
                let (osi, _, array, attribute) = stack[pos];
                stack.truncate(pos);
                let open = tokens[significant[osi]];
                let first = line_of(open.range.start());
                let close_line = line_of(t.range.start());
                if close_line <= first + 1 {
                    continue;
                }
                let (kind, placeholder) = match open_kind {
                    K::LBrace => (brace_kind(tokens, significant, osi), "{...}"),
                    K::LBracket if attribute => (FoldKind::Brackets, "#[...]"),
                    K::LBracket => (FoldKind::Brackets, "[...]"),
                    _ if array => (FoldKind::Brackets, "(...)"),
                    // Multi-line argument / parameter lists.
                    _ => (FoldKind::Brackets, "(...)"),
                };
                out.push(FoldRegion {
                    range: TextRange::new(open.range.end(), t.range.start()),
                    first_line: first,
                    last_line: close_line - 1,
                    placeholder: placeholder.to_string(),
                    kind,
                });
            }
            _ => {}
        }
    }
}

/// Preserve the summary and first annotation while allowing the longer
/// description and annotation block to be collapsed independently.
fn doc_sections(
    text: &str,
    token: PhpToken,
    line_of: &dyn Fn(TextSize) -> usize,
    out: &mut Vec<FoldRegion>,
) {
    let comment = token.text(text);
    let scopes = php::phpdoc::scopes(comment);
    let first_tag = scopes.iter().find(|scope| {
        scope.kind == php::phpdoc::ScopeKind::Tag
            && comment[..usize::from(scope.range.start())]
                .rsplit('\n')
                .next()
                .is_some_and(|prefix| prefix.trim_matches([' ', '\t', '*', '/']).is_empty())
    });
    let tag_at = first_tag.map(|scope| usize::from(scope.range.start()));
    let mut lines = Vec::new();
    let mut at = 0;
    for line in comment.split_inclusive('\n') {
        let end = at + line.trim_end_matches(['\r', '\n']).len();
        let content = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches('*')
            .trim();
        if !content.is_empty() && content != "/" {
            lines.push((at, end));
        }
        at += line.len();
    }
    let tag_line = tag_at.map(|at| comment[..at].rfind('\n').map_or(0, |line| line + 1));
    let descriptions: Vec<_> = lines
        .iter()
        .filter(|(start, _)| tag_line.is_none_or(|line| *start < line))
        .collect();
    if let (Some(first), Some(last)) = (descriptions.first(), descriptions.last()) {
        let first_line = line_of(token.range.start() + ts(first.0));
        let last_line = line_of(token.range.start() + ts(last.1));
        if last_line > first_line {
            out.push(FoldRegion {
                range: TextRange::new(
                    token.range.start() + ts(first.1),
                    token.range.start() + ts(last.1),
                ),
                first_line,
                last_line,
                placeholder: " ...".into(),
                kind: FoldKind::Docstring,
            });
        }
    }
    if let Some(tag_at) = tag_at {
        let tag_lines: Vec<_> = lines
            .iter()
            .filter(|(start, end)| *end >= tag_at && *start < comment.len().saturating_sub(2))
            .collect();
        if let (Some(first), Some(last)) = (tag_lines.first(), tag_lines.last()) {
            let first_line = line_of(token.range.start() + ts(first.0));
            let last_line = line_of(token.range.start() + ts(last.1));
            if last_line > first_line {
                out.push(FoldRegion {
                    range: TextRange::new(
                        token.range.start() + ts(first.1),
                        token.range.start() + ts(last.1),
                    ),
                    first_line,
                    last_line,
                    placeholder: " ...".into(),
                    kind: FoldKind::Docstring,
                });
            }
        }
    }
}

/// The first sentence of a PHPDoc block (its summary), for the collapsed
/// placeholder: prose before the first tag, cut at the first sentence end and
/// shortened to a line.
fn doc_summary(comment: &str) -> Option<String> {
    const MAX: usize = 72;
    let mut words: Vec<&str> = Vec::new();
    'lines: for line in comment.lines() {
        let content = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches('*')
            .trim()
            .trim_end_matches("*/")
            .trim();
        if content.starts_with('@') || content.starts_with("```") {
            break;
        }
        if content.is_empty() || content == "/" {
            if words.is_empty() {
                continue;
            }
            break;
        }
        for word in content.split_whitespace() {
            words.push(word);
            if word.ends_with(['.', '!', '?']) && !word.ends_with("e.g.") && !word.ends_with("i.e.")
            {
                break 'lines;
            }
        }
    }
    if words.is_empty() {
        return None;
    }
    let mut summary = String::new();
    for word in words {
        if summary.len() + word.len() + 1 > MAX {
            summary.push('…');
            break;
        }
        if !summary.is_empty() {
            summary.push(' ');
        }
        summary.push_str(word);
    }
    Some(summary)
}

fn comments_and_strings(
    text: &str,
    tokens: &[PhpToken],
    line_of: &dyn Fn(TextSize) -> usize,
    out: &mut Vec<FoldRegion>,
) {
    let mut heredoc_start: Option<PhpToken> = None;
    for t in tokens {
        match t.kind {
            K::DocComment | K::Comment if t.text(text).starts_with("/*") => {
                let (first, last) = (line_of(t.range.start()), line_of(t.range.end()));
                if last > first {
                    let doc = t.kind == K::DocComment;
                    if doc {
                        doc_sections(text, *t, line_of, out);
                    }
                    out.push(FoldRegion {
                        // Keep `/**` visible; the placeholder stands for the rest.
                        range: TextRange::new(
                            t.range.start() + ts(if doc { 3 } else { 2 }),
                            t.range.end(),
                        ),
                        first_line: first,
                        last_line: last,
                        // A folded PHPDoc block keeps its first sentence visible:
                        // `/** Returns the user. ...*/`.
                        placeholder: match doc_summary(t.text(text)) {
                            Some(summary) if doc => format!(" {summary} ...*/"),
                            _ => "...*/".to_string(),
                        },
                        kind: if doc {
                            FoldKind::Docstring
                        } else {
                            FoldKind::Block
                        },
                    });
                }
            }
            K::StartHeredoc => heredoc_start = Some(*t),
            K::EndHeredoc => {
                if let Some(start) = heredoc_start.take() {
                    let (first, last) = (line_of(start.range.start()), line_of(t.range.end()));
                    if last > first + 1 {
                        out.push(FoldRegion {
                            range: TextRange::new(start.range.end() - ts(1), t.range.end()),
                            first_line: first,
                            last_line: last,
                            placeholder: "...".into(),
                            kind: FoldKind::Block,
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

/// Consecutive `use …;` statements outside classes (namespace imports).
fn imports(
    tokens: &[PhpToken],
    significant: &[usize],
    line_of: &dyn Fn(TextSize) -> usize,
    out: &mut Vec<FoldRegion>,
) {
    let mut depth = 0usize;
    // Brace depth of namespace blocks (`namespace A { … }`): imports live there.
    let mut namespace_depths: Vec<usize> = Vec::new();
    let mut group: Option<(TextSize, TextSize, usize, usize)> = None;
    let mut si = 0;
    let flush = |group: &mut Option<(TextSize, TextSize, usize, usize)>,
                 out: &mut Vec<FoldRegion>| {
        if let Some((start, end, first, last)) = group.take() {
            if last > first {
                out.push(FoldRegion {
                    range: TextRange::new(start, end),
                    first_line: first,
                    last_line: last,
                    placeholder: "...".into(),
                    kind: FoldKind::Imports,
                });
            }
        }
    };
    while si < significant.len() {
        let t = tokens[significant[si]];
        match t.kind {
            K::LBrace | K::CurlyOpen | K::DollarOpenCurlyBraces => {
                let namespace = significant[..si]
                    .iter()
                    .rev()
                    .take_while(|&&j| tokens[j].kind != K::Semicolon && tokens[j].kind != K::RBrace)
                    .any(|&j| tokens[j].kind == K::Namespace);
                depth += 1;
                if namespace {
                    namespace_depths.push(depth);
                }
                flush(&mut group, out);
            }
            K::RBrace => {
                if namespace_depths.last() == Some(&depth) {
                    namespace_depths.pop();
                }
                depth = depth.saturating_sub(1);
                flush(&mut group, out);
            }
            K::Use if depth == namespace_depths.last().copied().unwrap_or(0) => {
                // The statement runs to its `;` (group uses contain braces).
                let mut end = si;
                while end < significant.len() && tokens[significant[end]].kind != K::Semicolon {
                    end += 1;
                }
                let Some(&semi) = significant.get(end) else {
                    break;
                };
                let semi = tokens[semi];
                let line = line_of(semi.range.end());
                group = Some(match group {
                    Some((start, _, first, _)) => (start, semi.range.end(), first, line),
                    // The first `use ` keyword stays visible: `use ...`.
                    None => (
                        t.range.end(),
                        semi.range.end(),
                        line_of(t.range.start()),
                        line,
                    ),
                });
                si = end + 1;
                continue;
            }
            _ => flush(&mut group, out),
        }
        si += 1;
    }
    flush(&mut group, out);
}

/// `<?php … ?>` blocks in files that also contain HTML.
fn php_blocks(tokens: &[PhpToken], line_of: &dyn Fn(TextSize) -> usize, out: &mut Vec<FoldRegion>) {
    if !tokens.iter().any(|t| t.kind == K::InlineHtml) {
        return;
    }
    let mut open: Option<PhpToken> = None;
    for t in tokens {
        match t.kind {
            K::OpenTag | K::OpenTagWithEcho => open = Some(*t),
            K::CloseTag => {
                if let Some(o) = open.take() {
                    let (first, last) = (line_of(o.range.start()), line_of(t.range.start()));
                    if last > first + 1 {
                        out.push(FoldRegion {
                            range: TextRange::new(o.range.start() + ts(2), t.range.start()),
                            first_line: first,
                            last_line: last - 1,
                            placeholder: "...".into(),
                            kind: FoldKind::Block,
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

/// `// region Name` … `// endregion`, `// <editor-fold desc="…">` …
/// `// </editor-fold>` (also with `#`).
fn custom_regions(
    text: &str,
    tokens: &[PhpToken],
    line_of: &dyn Fn(TextSize) -> usize,
    out: &mut Vec<FoldRegion>,
) {
    let mut stack: Vec<(usize, TextSize, String)> = Vec::new();
    for t in tokens.iter().filter(|t| t.kind == K::Comment) {
        let body = t.text(text);
        let Some(body) = body.strip_prefix("//").or_else(|| body.strip_prefix('#')) else {
            continue;
        };
        let body = body.trim();
        let lower = body.to_ascii_lowercase();
        if lower.starts_with("region") || lower.starts_with("<editor-fold") {
            let desc = if lower.starts_with("region") {
                body["region".len()..].trim().to_string()
            } else {
                body.split_once("desc=")
                    .map(|(_, d)| {
                        let d = d.trim_start();
                        let quote = d.chars().next().filter(|c| *c == '"' || *c == '\'');
                        match quote {
                            Some(q) => d[1..].split(q).next().unwrap_or("").to_string(),
                            None => d.trim_end_matches('>').trim().to_string(),
                        }
                    })
                    .unwrap_or_default()
            };
            stack.push((line_of(t.range.start()), t.range.end(), desc));
        } else if lower.starts_with("endregion") || lower.starts_with("</editor-fold") {
            if let Some((first, start, desc)) = stack.pop() {
                let last = line_of(t.range.end());
                if last > first {
                    out.push(FoldRegion {
                        range: TextRange::new(start, t.range.end()),
                        first_line: first,
                        last_line: last,
                        placeholder: if desc.is_empty() {
                            "region...".into()
                        } else {
                            desc
                        },
                        kind: FoldKind::Region,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folds(src: &str) -> Vec<(usize, usize, String, FoldKind)> {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(src.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let line_of = |off: TextSize| {
            let off = usize::from(off);
            starts.partition_point(|&s| s <= off) - 1
        };
        fold_regions(src, &line_of)
            .into_iter()
            .map(|r| (r.first_line, r.last_line, r.placeholder, r.kind))
            .collect()
    }

    #[test]
    fn phpdoc_summary_description_and_annotation_group_fold_independently() {
        let src="<?php\n/**\n * Summary user@example.com.\n * Additional description.\n * More details with {@link User}.\n *\n * @param array{\n *   user: User,\n *   id: int\n * } $row\n * @return Result\n */\nfunction build($row) {}";
        let got = folds(src);
        for (first, last) in [(1, 11), (2, 4), (6, 10)] {
            assert!(
                got.iter().any(|region| region.0 == first
                    && region.1 == last
                    && region.3 == FoldKind::Docstring),
                "{got:?}"
            );
        }
    }

    #[test]
    fn folded_phpdoc_keeps_its_first_sentence_visible() {
        let src = "<?php\n/**\n * Loads the user. Second sentence\n * continues here.\n *\n * @param int $id\n */\nfunction load($id) {}\n/**\n * @return int\n */\nfunction n() {}\n/*\n * Plain comment.\n */";
        let got = folds(src);
        let doc = got
            .iter()
            .find(|region| region.0 == 1 && region.1 == 6)
            .unwrap();
        assert_eq!(doc.2, " Loads the user. ...*/");
        assert_eq!(doc.3, FoldKind::Docstring);
        let tags_only = got
            .iter()
            .find(|region| region.0 == 8 && region.1 == 10)
            .unwrap();
        assert_eq!(tags_only.2, "...*/");
        let plain = got.iter().find(|region| region.0 == 12).unwrap();
        assert_eq!((plain.2.as_str(), plain.3), ("...*/", FoldKind::Block));
        assert_eq!(
            doc_summary("/**\n * Alpha beta\n * gamma delta! Omitted\n */").as_deref(),
            Some("Alpha beta gamma delta!")
        );
        assert_eq!(
            doc_summary("/** One-liner summary */").as_deref(),
            Some("One-liner summary")
        );
        assert_eq!(doc_summary("/**\n * ```\n * code\n * ```\n */"), None);
        let long = format!("/**\n * {}\n */", "word ".repeat(40));
        let summary = doc_summary(&long).unwrap();
        assert!(
            summary.ends_with('…') && summary.chars().count() <= 73,
            "{summary}"
        );
    }

    #[test]
    fn ordinary_comment_and_fenced_fake_tags_do_not_gain_annotation_groups() {
        let src="<?php\n/*\n * Summary\n * Details\n * @param Fake $x\n */\n/**\n * Summary\n * ```php\n * @param Fake $x\n * ```\n * Details\n */";
        let got = folds(src);
        assert!(
            !got.iter().any(|region| region.0 == 4 || region.0 == 9),
            "{got:?}"
        );
        assert!(got
            .iter()
            .any(|region| region.0 == 1 && region.3 == FoldKind::Block));
    }

    #[test]
    fn folds_declarations_imports_docs_and_regions() {
        let src = "<?php\n\
namespace App;\n\
\n\
use A\\B;\n\
use C\\{D, E};\n\
use function f;\n\
\n\
/**\n\
 * Doc.\n\
 */\n\
#[Attr(\n\
    1,\n\
)]\n\
final class K\n\
{\n\
    use T;\n\
    public function m(\n\
        int $a,\n\
    ): void {\n\
        $f = function () {\n\
            return [\n\
                1,\n\
            ];\n\
        };\n\
        $s = <<<EOT\n\
            a\n\
            EOT;\n\
    }\n\
}\n\
// region Helpers\n\
function g() {\n\
    return 1;\n\
}\n\
// endregion\n\
// <editor-fold desc=\"More\">\n\
/* a\n\
   b */\n\
// </editor-fold>\n";
        let got = folds(src);
        let has = |first: usize, kind: FoldKind| got.iter().any(|f| f.0 == first && f.3 == kind);
        assert!(has(3, FoldKind::Imports), "{got:?}");
        assert!(
            got.iter().any(|f| f.0 == 3 && f.1 == 5),
            "imports through line 5: {got:?}"
        );
        assert!(has(7, FoldKind::Docstring), "{got:?}");
        assert!(has(10, FoldKind::Brackets), "attribute list: {got:?}");
        assert!(has(14, FoldKind::Class), "{got:?}");
        assert!(has(16, FoldKind::Brackets), "parameter list: {got:?}");
        assert!(has(18, FoldKind::Function), "{got:?}");
        assert!(has(19, FoldKind::Function), "closure: {got:?}");
        assert!(has(20, FoldKind::Brackets), "array: {got:?}");
        assert!(has(24, FoldKind::Block), "heredoc: {got:?}");
        assert!(got
            .iter()
            .any(|f| f.0 == 29 && f.2 == "Helpers" && f.3 == FoldKind::Region));
        assert!(has(30, FoldKind::Function), "{got:?}");
        assert!(got
            .iter()
            .any(|f| f.0 == 34 && f.2 == "More" && f.3 == FoldKind::Region));
        // The trait `use` inside the class is not an import block.
        assert!(!got.iter().any(|f| f.0 == 15));
    }

    #[test]
    fn folds_php_blocks_in_html_and_survives_broken_code() {
        let src = "<ul>\n<?php\nforeach ($a as $b) {\n    echo $b;\n}\n?>\n</ul>\n";
        let got = folds(src);
        assert!(
            got.iter()
                .any(|f| f.0 == 1 && f.1 == 4 && f.3 == FoldKind::Block),
            "{got:?}"
        );
        for broken in [
            "<?php function f() {\n\n",
            "<?php }\n}\n]\n",
            "<?php /**\n * x",
            "<?php <<<E\na\n",
        ] {
            let _ = folds(broken);
        }
    }
}
