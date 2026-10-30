use super::*;
use rustphp_syntax::blade::{self, BladeKind as K};

fn php_payload(body: &str, mode: &str, options: &Options<'_>, newline: &str) -> Option<String> {
    let mut style = options.php.clone();
    for key in [
        "COMMA_AFTER_LAST_ARGUMENT",
        "COMMA_AFTER_LAST_PARAMETER",
        "COMMA_AFTER_LAST_ARRAY_ELEMENT",
    ] {
        style.set(key, "false");
    }
    if mode == "block" {
        let wrapped = format!("<?php{newline}{body}");
        let result = crate::php::format_php(&wrapped, &style).ok()?;
        let raw = result.strip_prefix("<?php")?.trim();
        return Some(format!("{newline}{raw}{newline}"));
    }
    style.set(
        "RIGHT_MARGIN",
        &options.style.right_margin.clamp(20, 4096).to_string(),
    );
    style.set(
        "CONTINUATION_INDENT_SIZE",
        &options.style.continuation_indent.clamp(1, 16).to_string(),
    );
    if options.style.wrap_expressions {
        style.set("CALL_PARAMETERS_WRAP", "normal");
        style.set("ARRAY_INITIALIZER_WRAP", "normal");
    }
    let (prefix, suffix) = match mode {
        "if" => ("<?php if (", ") {}"),
        "for" => ("<?php for (", ") {}"),
        "foreach" => ("<?php foreach (", ") {}"),
        "switch" => ("<?php switch (", ") {}"),
        "expression" => ("<?php $__rustphp_template_value = (", ");"),
        _ => ("<?php __rustphp_template__(", ");"),
    };
    let wrapped = format!("{prefix}{}{newline}{suffix}", body.trim());
    let parsed = rustphp_syntax::php::parse(&wrapped);
    // Inline comment attachment may rely on its closing delimiter's newline.
    // Keep such payloads exact rather than trimming a meaningful line ending.
    if !parsed.ok()
        || parsed
            .syntax_node()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .any(|t| {
                matches!(
                    t.kind().token(),
                    Some(
                        rustphp_syntax::php::PhpTokenKind::Comment
                            | rustphp_syntax::php::PhpTokenKind::DocComment
                    )
                )
            })
    {
        return None;
    }
    let formatted = crate::php::format_php(&wrapped, &style).ok()?;
    let root = rustphp_syntax::php::parse(&formatted).syntax_node();
    let mut depth = 0;
    let mut start = None;
    use rustphp_syntax::php::PhpTokenKind as T;
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        match token.kind().token() {
            Some(T::LParen) => {
                if start.is_none() {
                    start = Some(usize::from(token.text_range().end()));
                }
                depth += 1;
            }
            Some(T::RParen) if start.is_some() => {
                depth -= 1;
                if depth == 0 {
                    return Some(
                        formatted[start?..usize::from(token.text_range().start())]
                            .trim()
                            .to_string(),
                    );
                }
            }
            _ => {}
        }
    }
    None
}
fn outline(source: &str, options: &Options<'_>) -> Vec<(K, String)> {
    blade::tokenize_with(source, options.custom_directives)
        .into_iter()
        .filter(|t| !matches!(t.kind, K::Text | K::Php | K::DirectiveArgs))
        .map(|t| (t.kind, source[t.range].into()))
        .collect()
}
fn raw_regions(
    source: &str,
    tokens: &[blade::BladeToken],
    options: &Options<'_>,
) -> Vec<Range<usize>> {
    blade::blocks_with(source, tokens, options.custom_directives)
        .0
        .into_iter()
        .filter(|b| b.name == "verbatim")
        .filter_map(|b| Some(b.open.start..b.close?.end))
        .collect()
}
fn islands(source: &str, options: &Options<'_>) -> Vec<Range<usize>> {
    let tokens = blade::tokenize_with(source, options.custom_directives);
    let raw = raw_regions(source, &tokens, options);
    let mut out = raw.clone();
    out.extend(
        tokens
            .into_iter()
            .filter(|t| {
                t.kind != K::Text
                    && !raw
                        .iter()
                        .any(|r| r.start <= t.range.start && t.range.end <= r.end)
            })
            .map(|t| t.range),
    );
    out.sort_by_key(|r| r.start);
    out
}
pub(super) fn format(source: &str, options: &Options<'_>) -> Result<String, Error> {
    let tokens = blade::tokenize_with(source, options.custom_directives);
    if tokens.len() > 40_000 {
        return Err(Error::Budget);
    }
    let mut echo = false;
    for token in &tokens {
        match token.kind {
            K::EchoOpen => {
                if echo {
                    return Err(Error::Syntax("nested echo".into()));
                }
                echo = true;
            }
            K::EchoClose => {
                if !echo {
                    return Err(Error::Syntax("unexpected echo close".into()));
                }
                echo = false;
            }
            K::DirectiveArgs if !source[token.range.clone()].ends_with(')') => {
                return Err(Error::Syntax("unclosed directive arguments".into()))
            }
            _ => {}
        }
    }
    if echo {
        return Err(Error::Syntax("unclosed echo".into()));
    }
    let (_, problems) = blade::blocks_with(source, &tokens, options.custom_directives);
    if let Some(problem) = problems.first() {
        return Err(Error::Syntax(problem.message.clone()));
    }
    let mut guards = protected(source);
    guards.extend(raw_regions(source, &tokens, options));
    let mut edits = Vec::new();
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    for (i, token) in tokens.iter().enumerate() {
        if !allowed(&token.range, options, &guards) {
            continue;
        }
        let body = &source[token.range.clone()];
        let replacement = match token.kind {
            K::Php if options.style.format_embedded_php => {
                if body.trim_start().starts_with("<?") {
                    crate::php::format_php(body, options.php).ok()
                } else if i > 0 && tokens[i - 1].kind == K::EchoOpen {
                    php_payload(body, "expression", options, newline).map(|value| {
                        if options.style.spaces_inside_delimiters {
                            format!(" {value} ")
                        } else if value.starts_with("--")
                            && &source[tokens[i - 1].range.clone()] == "{{"
                        {
                            format!(" {value}")
                        } else {
                            value
                        }
                    })
                } else {
                    php_payload(body, "block", options, newline)
                }
            }
            K::DirectiveArgs if options.style.format_embedded_php => {
                let directive = tokens[..i]
                    .iter()
                    .rev()
                    .find(|t| t.kind != K::Text)
                    .filter(|t| t.kind == K::Directive)
                    .map(|t| source[t.range.clone()].trim_start_matches('@'))
                    .unwrap_or("");
                if !blade::DIRECTIVES.contains(&directive)
                    && !options.php_directives.iter().any(|d| d == directive)
                {
                    None
                } else {
                    let mode = match directive {
                        "if" | "elseif" | "unless" | "while" => "if",
                        "for" => "for",
                        "foreach" | "forelse" => "foreach",
                        "switch" => "switch",
                        _ => "args",
                    };
                    body.strip_prefix('(')
                        .and_then(|s| s.strip_suffix(')'))
                        .and_then(|s| php_payload(s, mode, options, newline))
                        .map(|s| format!("({s})"))
                }
            }
            _ => None,
        };
        if let Some(text) = replacement {
            if body != text {
                edits.push(Edit {
                    range: token.range.clone(),
                    text,
                });
            }
        }
    }
    let code = apply(source, &mut edits)?;
    let mapped = mapped_options(options, &edits);
    let result = html(&code, &islands(&code, &mapped), &mapped)?;
    if outline(source, options) != outline(&result, options) {
        return Err(Error::Unsafe);
    }
    Ok(result)
}
