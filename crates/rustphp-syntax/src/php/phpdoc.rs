//! Lexical PHPDoc presentation scopes, relative to the unchanged comment token.
//! These ranges never participate in name resolution or alter CST boundaries.
use rustphp_core::{TextRange, TextSize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Tag,
    Type,
    Variable,
    Reference,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub range: TextRange,
    pub kind: ScopeKind,
}
fn emit(out: &mut Vec<Scope>, start: usize, end: usize, kind: ScopeKind) {
    if start < end {
        out.push(Scope {
            range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
            kind,
        });
    }
}
fn skip(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}
fn word(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(|c| {
        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\\' | b'$' | b'-') || !c.is_ascii()
    }) {
        at += 1;
    }
    at
}

/// End of one balanced type expression, including multiline shapes/callables
/// and whitespace around union/intersection operators, excluding prose.
fn type_end(text: &[u8], start: usize) -> usize {
    let mut at = start;
    let mut stack = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    while let Some(&c) = text.get(at) {
        if let Some(q) = quote {
            if c == q && !escaped {
                quote = None;
            }
            escaped = c == b'\\' && !escaped;
            at += 1;
            continue;
        }
        if matches!(c, b'\'' | b'"') {
            quote = Some(c);
            at += 1;
            continue;
        }
        match c {
            b'<' | b'(' | b'{' | b'[' => stack.push(c),
            b'>' | b')' | b'}' | b']' => {
                let expected = match c {
                    b'>' => b'<',
                    b')' => b'(',
                    b'}' => b'{',
                    _ => b'[',
                };
                if stack.last() != Some(&expected) {
                    break;
                }
                stack.pop();
            }
            b'$' if stack.is_empty() => break,
            b'=' | b',' if stack.is_empty() => break,
            c if c.is_ascii_whitespace() && stack.is_empty() => {
                let next = skip(text, at);
                let previous = text[start..at]
                    .iter()
                    .rev()
                    .find(|c| !c.is_ascii_whitespace());
                let operator = text.get(next).is_some_and(|c| matches!(c, b'|' | b'&'))
                    && !(text.get(next) == Some(&b'&')
                        && text
                            .get(skip(text, next + 1))
                            .is_some_and(|c| matches!(c, b'$' | b'.')));
                if !operator && !previous.is_some_and(|c| matches!(c, b'|' | b'&')) {
                    break;
                }
            }
            _ => {}
        }
        at += 1;
    }
    while at > start && text[at - 1].is_ascii_whitespace() {
        at -= 1;
    }
    at
}
fn typed(out: &mut Vec<Scope>, text: &[u8], start: usize) -> usize {
    let start = skip(text, start);
    let end = type_end(text, start);
    emit(out, start, end, ScopeKind::Type);
    end
}
fn variable(out: &mut Vec<Scope>, text: &[u8], at: usize) {
    let mut at = skip(text, at);
    if text.get(at) == Some(&b'&') {
        at += 1;
    }
    if text.get(at..at + 3) == Some(b"...") {
        at += 3;
    }
    if text.get(at) == Some(&b'$') {
        emit(out, at, word(text, at), ScopeKind::Variable);
    }
}
fn payload(out: &mut Vec<Scope>, text: &[u8], start: usize, tag: &str) {
    let tag = tag
        .strip_prefix("phpstan-")
        .or_else(|| tag.strip_prefix("psalm-"))
        .unwrap_or(tag);
    let start = skip(text, start);
    match tag {
        "param" | "param-out" | "var" | "global" | "property" | "property-read"
        | "property-write" | "assert" | "assert-if-true" | "assert-if-false" => {
            if text.get(start) == Some(&b'$') {
                variable(out, text, start);
            } else {
                let end = typed(out, text, start);
                variable(out, text, end);
            }
        }
        "return"
        | "throws"
        | "mixin"
        | "extends"
        | "implements"
        | "use"
        | "template-extends"
        | "template-implements"
        | "template-use"
        | "self-out"
        | "this-out" => {
            typed(out, text, start);
        }
        "template" | "template-covariant" | "template-contravariant" => {
            let end = word(text, start);
            emit(out, start, end, ScopeKind::Type);
            let bound = skip(text, end);
            let bound_end = word(text, bound);
            if text
                .get(bound..bound_end)
                .is_some_and(|word| word == b"of" || word == b"as")
            {
                let end = typed(out, text, bound_end);
                let default = skip(text, end);
                if text.get(default) == Some(&b'=') {
                    typed(out, text, default + 1);
                }
            } else if text.get(bound) == Some(&b'=') {
                typed(out, text, bound + 1);
            }
        }
        "type" => {
            let end = word(text, start);
            emit(out, start, end, ScopeKind::Type);
            let value = skip(text, end);
            typed(
                out,
                text,
                if text.get(value) == Some(&b'=') {
                    value + 1
                } else {
                    value
                },
            );
        }
        "method" => {
            let first = word(text, start);
            let start = if text.get(start..first) == Some(b"static") {
                skip(text, first)
            } else {
                start
            };
            let name_end = word(text, start);
            let after_name = skip(text, name_end);
            let signature_type = text.get(start..name_end).is_some_and(|name| {
                name.eq_ignore_ascii_case(b"callable")
                    || name.eq_ignore_ascii_case(b"closure")
                    || name.eq_ignore_ascii_case(b"\\closure")
            });
            let open = if text.get(after_name) == Some(&b'(') && !signature_type {
                after_name // PHPDoc permits an omitted (mixed) return type.
            } else {
                let end = typed(out, text, start);
                let method = skip(text, end);
                skip(text, word(text, method))
            };
            if text.get(open) != Some(&b'(') {
                return;
            }
            let mut at = open + 1;
            while at < text.len() {
                at = skip(text, at);
                if text.get(at) == Some(&b')') {
                    break;
                }
                let end = if text.get(at) == Some(&b'$') {
                    at
                } else {
                    typed(out, text, at)
                };
                variable(out, text, end);
                // Skip defaults and find the next top-level parameter safely.
                let mut depth = 0usize;
                let mut quote = None;
                let mut escaped = false;
                let mut next = end;
                while let Some(&c) = text.get(next) {
                    if let Some(q) = quote {
                        if c == q && !escaped {
                            quote = None;
                        }
                        escaped = c == b'\\' && !escaped;
                    } else if matches!(c, b'\'' | b'"') {
                        quote = Some(c);
                    } else if matches!(c, b'(' | b'[' | b'{') {
                        depth += 1;
                    } else if matches!(c, b')' | b']' | b'}') {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    } else if c == b',' && depth == 0 {
                        break;
                    }
                    next += 1;
                }
                if text.get(next) != Some(&b',') {
                    break;
                }
                at = next + 1;
            }
        }
        "see" | "link" => {
            let end = text[start..]
                .iter()
                .position(u8::is_ascii_whitespace)
                .map_or(text.len(), |n| start + n);
            if !text[start..end].windows(3).any(|part| part == b"://") {
                emit(out, start, end, ScopeKind::Reference);
            }
        }
        _ => {}
    }
}

/// Dedicated tag/type/variable/reference scopes, sorted and non-overlapping.
/// Only line-leading tags and inline `{@link ...}`/`{@see ...}`/`{@inheritDoc}`
/// are recognized;
/// prose (including email addresses) and Markdown code fences remain comments.
pub fn scopes(text: &str) -> Vec<Scope> {
    // Oversized generated documentation retains generic comment presentation.
    if text.len() > 1024 * 1024 {
        return Vec::new();
    }
    let mut normalized = text.as_bytes().to_vec();
    let mut tags = Vec::new();
    let mut offset = 0;
    let mut fence = false;
    for line in text.split_inclusive('\n') {
        let mut start = offset;
        let end = offset + line.len();
        while start < end && matches!(normalized[start], b' ' | b'\t' | b'\r') {
            start += 1;
        }
        if normalized.get(start..start + 3) == Some(b"/**") {
            normalized[start..start + 3].fill(b' ');
            start += 3;
        } else if normalized.get(start) == Some(&b'*') {
            normalized[start] = b' ';
            start += 1;
        }
        start = skip(&normalized, start).min(end);
        if normalized
            .get(start..start + 3)
            .is_some_and(|s| s == b"```" || s == b"~~~")
        {
            fence = !fence;
        }
        if !fence && normalized.get(start) == Some(&b'@') {
            let tag_end = word(&normalized, start + 1);
            if tag_end > start + 1 {
                tags.push((start, tag_end));
            }
        }
        if fence {
            normalized[offset..end].fill(b' ');
        }
        offset = end;
    }
    if let Some(close) = text.rfind("*/") {
        normalized[close..].fill(b' ');
    }
    let mut out = Vec::new();
    for (index, &(start, end)) in tags.iter().enumerate() {
        emit(&mut out, start, end, ScopeKind::Tag);
        let limit = tags.get(index + 1).map_or(normalized.len(), |tag| tag.0);
        payload(&mut out, &normalized[..limit], end, &text[start + 1..end]);
    }
    // Inline links are presentation references, never a second token stream.
    for (at, _) in text.match_indices("{@").take(1024) {
        if normalized.get(at) != Some(&b'{') {
            continue;
        }
        let end = word(&normalized, at + 2);
        let inline = &text[at + 2..end];
        let inherits = inline.eq_ignore_ascii_case("inheritdoc");
        if !inherits && !matches!(inline, "link" | "see") {
            continue;
        }
        let Some(close) = text[end..].find('}').map(|n| end + n) else {
            continue;
        };
        emit(&mut out, at + 1, end, ScopeKind::Tag);
        if inherits {
            continue;
        }
        payload(&mut out, &normalized[..close], end, inline);
    }
    // Multiline type scopes must not recolor the comment's leading stars.
    let mut split = Vec::new();
    for scope in out {
        let start = usize::from(scope.range.start());
        let end = usize::from(scope.range.end());
        let mut part_start = start;
        for (offset, (normalized_byte, original_byte)) in normalized[start..end]
            .iter()
            .zip(&text.as_bytes()[start..end])
            .enumerate()
        {
            if normalized_byte != original_byte {
                let at = start + offset;
                emit(&mut split, part_start, at, scope.kind);
                part_start = at + 1;
            }
        }
        emit(&mut split, part_start, end, scope.kind);
    }
    let mut out = split;
    out.sort_by_key(|s| (s.range.start(), std::cmp::Reverse(s.range.len())));
    let mut end = TextSize::new(0);
    out.retain(|scope| {
        if scope.range.start() < end {
            return false;
        }
        end = scope.range.end();
        true
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pieces(text: &str, kind: ScopeKind) -> Vec<&str> {
        scopes(text)
            .into_iter()
            .filter(|s| s.kind == kind)
            .map(|s| &text[s.range])
            .collect()
    }
    #[test]
    fn types_exclude_prose_and_cover_nested_multiline_and_method_parameters() {
        let doc="/**\n * Résumé user@example.com\n * @param array{\n *   user: User, items: list<object{id:int}>\n * } $rows Human description\n * @method static Result build(User $user, ?Options $options = null) Description\n * @template T of Base<User> = Fallback\n * @return User | null Human prose\n */";
        let types = pieces(doc, ScopeKind::Type);
        assert!(types.iter().any(|s| s.starts_with("array{")));
        assert!(types
            .iter()
            .any(|s| s.contains("items: list<object{id:int}>")));
        assert!(types.iter().all(|s| !s.contains("\n *")));
        for expected in [
            "Result",
            "User",
            "?Options",
            "T",
            "Base<User>",
            "Fallback",
            "User | null",
        ] {
            assert!(types.contains(&expected), "{types:?}");
        }
        assert_eq!(
            pieces(doc, ScopeKind::Variable),
            ["$rows", "$user", "$options"]
        );
        assert!(!scopes(doc)
            .iter()
            .any(|scope| doc[scope.range].contains("Human")));
    }
    #[test]
    fn omitted_method_return_and_reference_parameters_keep_distinct_scopes() {
        let doc = "/** @method build(User &$user, string ...$names) Description */";
        assert_eq!(pieces(doc, ScopeKind::Type), ["User", "string"]);
        assert_eq!(pieces(doc, ScopeKind::Variable), ["$user", "$names"]);
        assert!(!pieces(doc, ScopeKind::Type).contains(&"build"));
    }
    #[test]
    fn crlf_utf8_and_partial_types_keep_valid_original_byte_ranges() {
        let doc = "/**\r\n * Éléments\r\n * @param array{\r\n *   name: Utilisateur,\r\n * } $entrée Description\r\n */";
        for scope in scopes(doc) {
            assert!(doc.is_char_boundary(usize::from(scope.range.start())));
            assert!(doc.is_char_boundary(usize::from(scope.range.end())));
        }
        assert_eq!(pieces(doc, ScopeKind::Variable), ["$entrée"]);
        for partial in [
            "/**",
            "/** @param",
            "/** @method m(",
            "/** @return array{key:",
        ] {
            let _ = scopes(partial);
        }
    }
    #[test]
    fn links_and_fences_preserve_comment_prose() {
        let doc="/**\n * See {@link Vendor\\Type::run()} and user@example.com.\n * ```php\n * @param Fake $wrong\n * ```\n * @return Real Actual prose\n */";
        assert_eq!(pieces(doc, ScopeKind::Type), ["Real"]);
        assert_eq!(pieces(doc, ScopeKind::Reference), ["Vendor\\Type::run()"]);
        assert_eq!(pieces(doc, ScopeKind::Tag), ["@link", "@return"]);
    }

    #[test]
    fn inline_inheritdoc_is_a_tag_without_a_payload() {
        let doc = "/**\n * {@inheritDoc} Adds caching.\n * {@inheritdoc}\n * @return self\n */";
        assert_eq!(
            pieces(doc, ScopeKind::Tag),
            ["@inheritDoc", "@inheritdoc", "@return"]
        );
        assert_eq!(pieces(doc, ScopeKind::Type), ["self"]);
        assert!(pieces(doc, ScopeKind::Reference).is_empty());
    }
}
