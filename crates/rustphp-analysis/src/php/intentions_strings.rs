//! PHP string representations; no Python decoder or runtime execution is used.
//! php.net/manual/en/language.types.string.php and Zend's escape-string scanner
//! define the deliberately different quote/nowdoc/heredoc escape rules.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Literal {
    Double,
    Heredoc,
}
#[derive(Clone)]
enum Part {
    Text(String),
    Value(String),
}

pub(super) fn collect(
    cx: &Cx<'_>,
    start: &PhpSyntaxNode,
    token: &PhpSyntaxToken,
    out: &mut Vec<PhpIntention>,
) {
    if let Some(host) = start
        .ancestors()
        .find(|n| matches!(kind(n), Some(N::InterpolatedString | N::Heredoc)))
    {
        let is_double = kind(&host) == Some(N::InterpolatedString);
        if let Some(parts) = parts(cx.text, &host, cx.options.level()) {
            let mut format = String::new();
            let mut arguments = Vec::new();
            let mut concatenation = Vec::new();
            let literal = if is_double {
                Literal::Double
            } else {
                Literal::Heredoc
            };
            for part in &parts {
                match part {
                    Part::Text(raw) => {
                        let Some(text) = double_body(raw, literal, true, cx.options.level()) else {
                            return;
                        };
                        format.push_str(&text);
                        if !raw.is_empty() {
                            let Some(text) = double_body(raw, literal, false, cx.options.level())
                            else {
                                return;
                            };
                            concatenation.push(
                                if !text.contains('\\')
                                    && !text.contains('$')
                                    && !text.contains('"')
                                {
                                    single_quote(&text)
                                } else {
                                    format!("\"{text}\"")
                                },
                            );
                        }
                    }
                    Part::Value(value) => {
                        format.push_str("%s");
                        // Cast in caller argument order, not later inside sprintf:
                        // this freezes references and keeps __toString/warnings
                        // before the next original interpolation is evaluated.
                        arguments.push(format!("(string) ({value})"));
                        concatenation.push(value.clone());
                    }
                }
            }
            if !arguments.is_empty() {
                out.push(edit(
                    "Convert interpolation to 'sprintf()'",
                    vec![(
                        host.text_range(),
                        format!("\\sprintf(\"{format}\", {})", arguments.join(", ")),
                    )],
                ));
            }
            if concatenation.len() > 1 {
                // A leading literal forces the first value's conversion before
                // another value is evaluated, rather than delaying two casts.
                if matches!(
                    parts
                        .iter()
                        .find(|p| !matches!(p, Part::Text(t) if t.is_empty())),
                    Some(Part::Value(_))
                ) {
                    concatenation.insert(0, "''".into());
                }
                out.push(edit(
                    "Convert interpolation to concatenation",
                    vec![(host.text_range(), concatenation.join(" . "))],
                ));
            }
        }
        if is_double {
            let mut body = String::new();
            let mut multiline_value = false;
            for element in host.children_with_tokens() {
                match element {
                    rustphp_syntax::rowan::NodeOrToken::Token(t)
                        if t.kind().token() == Some(T::EncapsedAndWhitespace) =>
                    {
                        body.push_str(&double_to_heredoc(t.text()))
                    }
                    rustphp_syntax::rowan::NodeOrToken::Token(t)
                        if t.kind().token() == Some(T::DoubleQuote) => {}
                    rustphp_syntax::rowan::NodeOrToken::Node(n)
                        if kind(&n) == Some(N::StringInterpolation) =>
                    {
                        let text = n.text().to_string();
                        multiline_value |= text.contains(['\r', '\n']);
                        body.push_str(&text);
                    }
                    _ => return,
                }
            }
            if let Some(code) = document(cx, host.text_range(), &body, false, multiline_value) {
                out.push(edit("Convert to heredoc", vec![(host.text_range(), code)]));
            }
        }
        return;
    }
    if token.kind().token() != Some(T::ConstantEncapsedString) {
        return;
    }
    let raw = token.text();
    let raw = raw
        .strip_prefix('b')
        .or_else(|| raw.strip_prefix('B'))
        .unwrap_or(raw);
    if raw.len() < 2 {
        return;
    }
    let quote = raw.as_bytes()[0];
    if !matches!(quote, b'\'' | b'"') || raw.as_bytes().last().copied() != Some(quote) {
        return;
    }
    let inner = &raw[1..raw.len() - 1];
    if quote == b'\'' {
        let body = single_body(inner);
        if let Some(code) = document(cx, token.text_range(), &body, true, false) {
            out.push(edit("Convert to nowdoc", vec![(token.text_range(), code)]));
        }
    } else {
        let body = double_to_heredoc(inner);
        if let Some(code) = document(cx, token.text_range(), &body, false, false) {
            out.push(edit("Convert to heredoc", vec![(token.text_range(), code)]));
        }
    }
}

fn single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn single_body(raw: &str) -> String {
    let mut result = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|c| matches!(c, '\\' | '\'')) {
            result.push(chars.next().unwrap());
        } else {
            result.push(c);
        }
    }
    result
}
fn double_to_heredoc(raw: &str) -> String {
    let mut result = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => result.push('"'),
                Some(next) => {
                    result.push('\\');
                    result.push(next);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Re-encode literal pieces as a double-quoted PHP format string. Escaped
/// percent bytes (including octal overflow and Unicode) must also become %%.
fn double_body(raw: &str, source: Literal, percent: bool, level: (u8, u8)) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut result = String::new();
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            let c = raw[i..].chars().next()?;
            if c == '%' && percent {
                result.push_str("%%");
            } else if c == '"' && source == Literal::Heredoc {
                result.push_str("\\\"");
            } else if c == '$' {
                result.push_str("\\$");
            } else {
                result.push(c);
            }
            i += c.len_utf8();
            continue;
        }
        let start = i;
        i += 1;
        let Some(next) = bytes.get(i).copied() else {
            result.push_str("\\\\");
            break;
        };
        i += 1;
        if next >= 128 {
            i += raw[i - 1..].chars().next()?.len_utf8() - 1;
        }
        let mut decoded = None;
        if matches!(next, b'x' | b'X') {
            let mut value = 0u32;
            let mut count = 0;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() && count < 2 {
                value = value * 16 + (bytes[i] as char).to_digit(16)?;
                i += 1;
                count += 1;
            }
            if count > 0 {
                decoded = Some(value);
            }
        } else if (b'0'..=b'7').contains(&next) {
            let mut value = u32::from(next - b'0');
            let mut count = 1;
            while i < bytes.len() && (b'0'..=b'7').contains(&bytes[i]) && count < 3 {
                value = value * 8 + u32::from(bytes[i] - b'0');
                i += 1;
                count += 1;
            }
            decoded = Some(value & 255);
        } else if next == b'u' && level >= (7, 0) && bytes.get(i) == Some(&b'{') {
            i += 1;
            let digits = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if digits == i || bytes.get(i) != Some(&b'}') {
                return None;
            }
            let value = u32::from_str_radix(&raw[digits..i], 16).ok()?;
            char::from_u32(value)?;
            decoded = Some(value);
            i += 1;
        }
        if percent && next == b'%' {
            result.push_str("\\%%");
        } else if percent && decoded == Some(u32::from(b'%')) {
            result.push_str("%%");
        } else if source == Literal::Heredoc && next == b'"' {
            result.push_str("\\\\\\\"");
        } else {
            result.push_str(&raw[start..i]);
        }
    }
    Some(result)
}

fn eol(source: &str) -> &'static str {
    let bytes = source.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\r' {
            return if bytes.get(i + 1) == Some(&b'\n') {
                "\r\n"
            } else {
                "\r"
            };
        }
        if *b == b'\n' {
            return "\n";
        }
    }
    "\n"
}
fn lines(raw: &str) -> Vec<&str> {
    let bytes = raw.as_bytes();
    let mut result = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'\r' | b'\n') {
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            i += 1;
            result.push(&raw[start..i]);
            start = i;
        } else {
            i += 1;
        }
    }
    result.push(&raw[start..]);
    result
}
fn document(
    cx: &Cx<'_>,
    range: TextRange,
    body: &str,
    nowdoc: bool,
    force_column_zero: bool,
) -> Option<String> {
    if nowdoc && cx.options.level() < (5, 3) {
        return None;
    }
    let mut label = "TEXT".to_string();
    while body.contains(&label) {
        label.push('_');
    }
    let line_indent = line_indent(cx.text, range.start());
    let mut indent = if cx.options.level() < (7, 3) || force_column_zero {
        String::new()
    } else if line_indent.contains('\t') && line_indent.contains(' ') {
        String::new()
    } else if line_indent.contains('\t') {
        format!("{line_indent}\t")
    } else {
        format!("{line_indent}    ")
    };
    // Do not combine tabs and spaces from original physical body indentation.
    if !indent.is_empty() {
        let expected = indent.as_bytes()[0];
        if lines(body).iter().any(|line| {
            line.as_bytes()
                .iter()
                .take_while(|c| matches!(c, b' ' | b'\t'))
                .any(|c| *c != expected)
        }) {
            indent.clear();
        }
    }
    let newline = eol(cx.text);
    let header = if nowdoc {
        format!("<<<'{label}'")
    } else {
        format!("<<<{label}")
    };
    let body = lines(body)
        .into_iter()
        .map(|line| format!("{indent}{line}"))
        .collect::<String>();
    let mut code = format!("{header}{newline}{body}{newline}{indent}{label}");
    if cx.options.level() < (7, 3) {
        let tail = &cx.text[usize::from(range.end())..];
        let line = tail.split(['\r', '\n']).next().unwrap_or("");
        // Legacy terminators must occupy their line (apart from a semicolon).
        if (!line.trim().is_empty() && line.trim() != ";") || !tail.contains(['\r', '\n']) {
            code.push_str(newline);
        }
    }
    Some(code)
}

fn parts(source: &str, host: &PhpSyntaxNode, level: (u8, u8)) -> Option<Vec<Part>> {
    let heredoc = kind(host) == Some(N::Heredoc);
    let (content, indent) = if heredoc {
        let start = host
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind().token() == Some(T::StartHeredoc))?;
        if start.text().contains('\'') {
            return None;
        }
        let end = host
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind().token() == Some(T::EndHeredoc))?;
        let mut finish = usize::from(end.text_range().start());
        while finish > usize::from(start.text_range().end())
            && matches!(source.as_bytes()[finish - 1], b' ' | b'\t')
        {
            finish -= 1;
        }
        if finish > usize::from(start.text_range().end()) && source.as_bytes()[finish - 1] == b'\n'
        {
            finish -= 1;
            if finish > usize::from(start.text_range().end())
                && source.as_bytes()[finish - 1] == b'\r'
            {
                finish -= 1;
            }
        } else if finish > usize::from(start.text_range().end())
            && source.as_bytes()[finish - 1] == b'\r'
        {
            finish -= 1;
        }
        let indent = end
            .text()
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect::<String>();
        if !indent.is_empty() && level < (7, 3) {
            return None;
        }
        (
            TextRange::new(start.text_range().end(), TextSize::from(finish as u32)),
            indent,
        )
    } else {
        let raw = host.text().to_string();
        let opening = if matches!(raw.as_bytes().first(), Some(b'b' | b'B'))
            && raw.as_bytes().get(1) == Some(&b'"')
        {
            2
        } else if raw.starts_with('"') {
            1
        } else {
            return None;
        };
        if !raw.ends_with('"') {
            return None;
        }
        (
            TextRange::new(
                host.text_range().start() + TextSize::new(opening),
                host.text_range().end() - TextSize::new(1),
            ),
            String::new(),
        )
    };
    let mut result = Vec::new();
    let mut line_start = heredoc;
    for element in host.children_with_tokens() {
        match element {
            rustphp_syntax::rowan::NodeOrToken::Token(token)
                if token.kind().token() == Some(T::EncapsedAndWhitespace) =>
            {
                let Some(span) = token
                    .text_range()
                    .intersect(content)
                    .filter(|r| !r.is_empty())
                else {
                    continue;
                };
                let raw = &source[span];
                let mut text = String::new();
                for part in lines(raw) {
                    let part = if line_start && !indent.is_empty() {
                        part.strip_prefix(&indent).or_else(|| {
                            part.trim_matches([' ', '\t', '\r', '\n'])
                                .is_empty()
                                .then_some(part.trim_start_matches([' ', '\t']))
                        })?
                    } else {
                        part
                    };
                    text.push_str(part);
                    line_start = part.ends_with(['\n', '\r']);
                }
                result.push(Part::Text(text));
            }
            rustphp_syntax::rowan::NodeOrToken::Node(node)
                if kind(&node) == Some(N::StringInterpolation) =>
            {
                if node
                    .children_with_tokens()
                    .any(|e| e.kind().token() == Some(T::DollarOpenCurlyBraces))
                {
                    return None;
                } // keep deprecated syntax diagnostics
                if heredoc && line_start && !indent.is_empty() {
                    return None;
                }
                let expr = node.children().find_map(Expr::cast)?;
                if !matches!(
                    kind(expr.syntax()),
                    Some(
                        N::Variable
                            | N::VariableVariable
                            | N::ArrayDimFetch
                            | N::PropertyFetch
                            | N::NullsafePropertyFetch
                            | N::StaticPropertyFetch
                            | N::MethodCall
                            | N::NullsafeMethodCall
                            | N::StaticCall
                            | N::FuncCall
                    )
                ) {
                    return None;
                }
                if level < (8, 0)
                    && expr.syntax().descendants().any(|n| {
                        matches!(
                            kind(&n),
                            Some(N::NullsafePropertyFetch | N::NullsafeMethodCall)
                        )
                    })
                {
                    return None;
                }
                let mut value = trimmed(expr.syntax()).1;
                let complex = node
                    .children_with_tokens()
                    .any(|e| e.kind().token() == Some(T::CurlyOpen));
                if !complex && kind(expr.syntax()) == Some(N::ArrayDimFetch) {
                    let base = expr.syntax().first_child()?;
                    let key = expr.syntax().children().nth(1)?;
                    if kind(&key) != Some(N::Variable) {
                        value = format!(
                            "{}[{}]",
                            trimmed(&base).1,
                            single_quote(&key.text().to_string())
                        );
                    }
                }
                let comments = node
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| {
                        matches!(t.kind().token(), Some(T::Comment | T::DocComment))
                            && !expr.syntax().text_range().contains_range(t.text_range())
                    })
                    .map(|t| format!("{}\n", t.text()))
                    .collect::<String>();
                if !comments.is_empty() {
                    value = format!("({comments}{value})");
                }
                result.push(Part::Value(value));
                line_start = false;
            }
            _ => {}
        }
    }
    Some(result)
}

#[cfg(test)]
#[path = "intentions_strings_tests.rs"]
mod tests;
