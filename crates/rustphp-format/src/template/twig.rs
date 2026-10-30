use super::*;
use rustphp_syntax::twig::{self, TwigKind as K, TwigToken};
fn identity(source: &str) -> Vec<(K, String)> {
    twig::tokenize(source)
        .into_iter()
        .filter(|t| !matches!(t.kind, K::Whitespace | K::Text))
        .map(|t| (t.kind, source[t.range].into()))
        .collect()
}
fn word(kind: K) -> bool {
    matches!(
        kind,
        K::TagName
            | K::Keyword
            | K::Name
            | K::Filter
            | K::Function
            | K::Test
            | K::Property
            | K::String
            | K::Number
    )
}
fn island(tokens: &[TwigToken], source: &str, options: &Options<'_>) -> String {
    let style = options.style;
    let significant: Vec<_> = tokens.iter().filter(|t| t.kind != K::Whitespace).collect();
    let mut out = String::new();
    let mut column = 0;
    for (i, token) in significant.iter().enumerate() {
        let current = &source[token.range.clone()];
        if i > 0 {
            let previous = significant[i - 1];
            let before = &source[previous.range.clone()];
            let original = &source[previous.range.end..token.range.start];
            let delimiter = matches!(previous.kind, K::TagOpen | K::VarOpen)
                || matches!(token.kind, K::TagClose | K::VarClose);
            let space = if delimiter {
                style.spaces_inside_delimiters
                    || matches!(previous.kind, K::TagOpen | K::VarOpen)
                        && !before.ends_with(['-', '~'])
                        && current.starts_with(['-', '~'])
                    || matches!(token.kind, K::TagClose | K::VarClose)
                        && !current.starts_with(['-', '~'])
                        && before.ends_with(['-', '~'])
            } else if matches!(current, ")" | "]" | "}" | "," | "." | "(")
                || matches!(before, "(" | "[" | "{" | ".")
            {
                false
            } else if before == "," {
                style.space_after_comma
            } else if current == ":" {
                false
            } else if before == ":" {
                true
            } else if word(previous.kind) && word(token.kind)
                || previous.kind == K::Operator && token.kind == K::Operator
            {
                true
            } else if matches!(previous.kind, K::Operator) || matches!(token.kind, K::Operator) {
                style.space_around_operators
            } else {
                false
            };
            let must_break = style.keep_line_breaks && original.contains('\n');
            let remaining_width: usize = if style.wrap_expressions && before == "," {
                significant[i..]
                    .iter()
                    .take_while(|token| {
                        !matches!(token.kind, K::TagClose | K::VarClose)
                            && &source[token.range.clone()] != ","
                    })
                    .map(|token| source[token.range.clone()].chars().count() + 1)
                    .sum()
            } else {
                0
            };
            let wrap = style.wrap_expressions
                && before == ","
                && column + usize::from(space) + remaining_width
                    > style.right_margin.clamp(20, 4096);
            if must_break || wrap {
                out.push('\n');
                out.push_str(&" ".repeat(style.continuation_indent.clamp(1, 16)));
                column = style.continuation_indent.clamp(1, 16);
            } else if space {
                out.push(' ');
                column += 1;
            }
        }
        out.push_str(current);
        column += current.chars().count();
    }
    out
}
fn spans(_source: &str, tokens: &[TwigToken]) -> Result<Vec<Range<usize>>, Error> {
    let mut out = Vec::new();
    let mut open = None;
    for token in tokens {
        match token.kind {
            K::TagOpen | K::VarOpen => {
                if open.is_some() {
                    return Err(Error::Syntax("nested delimiter".into()));
                }
                open = Some(token.range.start);
            }
            K::TagClose | K::VarClose => {
                out.push(
                    open.take()
                        .ok_or_else(|| Error::Syntax("unexpected close".into()))?
                        ..token.range.end,
                );
            }
            K::Comment | K::Verbatim => out.push(token.range.clone()),
            _ => {}
        }
    }
    if open.is_some() {
        return Err(Error::Syntax("unclosed delimiter".into()));
    }
    Ok(out)
}
pub(super) fn format(source: &str, options: &Options<'_>) -> Result<String, Error> {
    let tokens = twig::tokenize(source);
    if tokens.len() > 40_000 {
        return Err(Error::Budget);
    }
    let (blocks, problems) = twig::blocks(source, &tokens);
    if let Some(problem) = problems.first() {
        return Err(Error::Syntax(problem.message.clone()));
    }
    let mut guards = protected(source);
    guards.extend(
        blocks
            .into_iter()
            .filter(|b| b.name == "verbatim")
            .filter_map(|b| Some(b.open.start..b.close?.end)),
    );
    let mut edits = Vec::new();
    let mut cursor = 0;
    for range in spans(source, &tokens)? {
        while cursor < tokens.len() && tokens[cursor].range.end <= range.start {
            cursor += 1;
        }
        let start = cursor;
        while cursor < tokens.len() && tokens[cursor].range.start < range.end {
            cursor += 1;
        }
        let subset = &tokens[start..cursor];
        if !allowed(&range, options, &guards) {
            continue;
        }
        if subset
            .first()
            .is_none_or(|t| !matches!(t.kind, K::TagOpen | K::VarOpen))
            || subset.iter().any(|t| {
                matches!(t.kind, K::Comment | K::Verbatim)
                    || t.kind == K::String && source[t.range.clone()].contains('\n')
            })
        {
            continue;
        }
        let mut text = island(subset, source, options);
        if source.contains("\r\n") {
            text = text.replace('\n', "\r\n");
        }
        if text != source[range.clone()] {
            edits.push(Edit { range, text });
        }
    }
    let code = apply(source, &mut edits)?;
    let parsed = twig::tokenize(&code);
    let mapped = mapped_options(options, &edits);
    let result = html(&code, &spans(&code, &parsed)?, &mapped)?;
    if identity(source) != identity(&result) {
        return Err(Error::Unsafe);
    }
    Ok(result)
}
