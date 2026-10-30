//! Host-byte references in static DI configuration and native PHP attributes.
use super::*;
use crate::php::symfony::{route_config::php as expressions, service_config::classes};
fn scalar(text: &str, start: usize, end: usize) -> Option<Range<usize>> {
    let mut start = start;
    while start < end && text.as_bytes()[start].is_ascii_whitespace() {
        start += 1;
    }
    if start >= end {
        return None;
    }
    let quote = text.as_bytes()[start];
    if matches!(quote, b'\'' | b'"') {
        let mut at = start + 1;
        while at < end {
            if text.as_bytes()[at] == b'\\' {
                at = (at + 2).min(end);
                continue;
            }
            if text.as_bytes()[at] == quote {
                return Some(start + 1..at);
            }
            at += 1;
        }
        Some(start + 1..end)
    } else {
        let end = text[start..end]
            .find(['#', '\r', '\n'])
            .map(|at| start + at)
            .unwrap_or(end);
        Some(start..text[..end].trim_end().len())
    }
}
fn reference(kind: RefKind, text: &str, range: Range<usize>) -> Reference {
    Reference {
        kind,
        name: text[range.clone()].replace("\\\\", "\\"),
        range,
    }
}
pub(super) fn references(path: &Path, text: &str) -> Vec<Reference> {
    if text.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(extension, "yaml" | "yml") {
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            let code = line.trim_start();
            if code.starts_with('#') {
                offset += line.len();
                continue;
            }
            if let Some((key, value)) = line.split_once(':') {
                let key = key.trim();
                let start = offset + line.len() - value.len();
                let kind = match key {
                    "class" => Some(RefKind::Class),
                    "alias" | "parent" | "decorates" => Some(RefKind::Service),
                    _ => None,
                };
                if let Some(kind) = kind {
                    if let Some(range) = scalar(
                        text,
                        start,
                        offset + line.trim_end_matches(['\r', '\n']).len(),
                    ) {
                        if !text[range.clone()].starts_with(['@', '%']) {
                            out.push(reference(kind, text, range));
                        }
                    }
                }
                for marker in ["!tagged_iterator", "!tagged_locator"] {
                    if let Some(at) = line.find(marker) {
                        let start = offset + at + marker.len();
                        if let Some(range) = scalar(
                            text,
                            start,
                            offset + line.trim_end_matches(['\r', '\n']).len(),
                        ) {
                            if !text[range.clone()].starts_with('{') {
                                out.push(reference(RefKind::Tag, text, range));
                            }
                        }
                    }
                }
            }
            offset += line.len();
        }
        return out;
    }
    if extension == "xml" {
        for (range, quote) in strings(text) {
            let Some(open) = text[..quote].rfind('<') else {
                continue;
            };
            let end = text[quote..]
                .find('>')
                .map(|at| quote + at)
                .unwrap_or(text.len());
            let tag = &text[open + 1..end];
            let name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .rsplit(':')
                .next()
                .unwrap_or("");
            let before = text[open + 1..quote]
                .trim_end()
                .trim_end_matches('=')
                .trim_end();
            let key = before
                .rsplit(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
                .next()
                .unwrap_or("");
            let kind = match (name, key) {
                (_, "class") => Some(RefKind::Class),
                (_, "alias" | "parent" | "decorates") => Some(RefKind::Service),
                ("argument" | "property" | "bind", "id")
                    if tag.contains("type=\"service\"") || tag.contains("type='service'") =>
                {
                    Some(RefKind::Service)
                }
                ("tag", "name") | (_, "tag") => Some(RefKind::Tag),
                _ => None,
            };
            if let Some(kind) = kind {
                out.push(reference(kind, text, range));
            }
        }
        return out;
    }
    let (namespace, aliases) = expressions::names(text);
    let (tokens, _) = rustphp_syntax::php::tokenize(text);
    let strings: Vec<_> = tokens
        .into_iter()
        .filter(|token| token.kind == rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString)
        .filter_map(|token| {
            let start = usize::from(token.range.start());
            let end = usize::from(token.range.end());
            (end > start + 1).then_some((start + 1..end - 1, start))
        })
        .collect();
    for (range, quote) in strings {
        let short = enclosing_call(text, quote).unwrap_or("");
        let call = if short.is_empty() {
            short
        } else {
            let end = short.as_ptr() as usize - text.as_ptr() as usize + short.len();
            let mut start = end - short.len();
            while start > 0
                && (text.as_bytes()[start - 1] == b'\\'
                    || text.as_bytes()[start - 1].is_ascii_alphanumeric()
                    || text.as_bytes()[start - 1] == b'_')
            {
                start -= 1;
            }
            &text[start..end]
        };
        let resolved = classes::resolve(call, &namespace, &aliases);
        let before = text[..quote].trim_end();
        let named = before.strip_suffix(':').and_then(|before| {
            before
                .trim_end()
                .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
        });
        let kind = match resolved.as_str() {
            "Symfony\\Component\\DependencyInjection\\Attribute\\Autowire" => match named {
                Some("service") => Some(RefKind::Service),
                Some("param") => Some(RefKind::Parameter),
                _ => None,
            },
            "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireIterator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\TaggedIterator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireLocator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\TaggedLocator" => {
                Some(RefKind::Tag)
            }
            "Symfony\\Component\\DependencyInjection\\Attribute\\Target" => {
                Some(RefKind::InjectionTarget)
            }
            "Symfony\\Component\\DependencyInjection\\Reference" => Some(RefKind::Service),
            _ => None,
        };
        let kind = kind.or_else(|| {
            let helper = call.rsplit('\\').next().unwrap_or(call);
            if text.contains("Symfony\\Component\\DependencyInjection\\Loader\\Configurator") {
                match helper {
                    "service" | "ref" => Some(RefKind::Service),
                    "param" => Some(RefKind::Parameter),
                    "tagged_iterator" | "tagged_locator" | "tag" => Some(RefKind::Tag),
                    "class" | "setClass" => Some(RefKind::Class),
                    _ => None,
                }
            } else {
                None
            }
        });
        if let Some(kind) = kind {
            out.push(reference(kind, text, range));
        }
    }
    out
}
/// Completion uses host literal encoding; labels remain normal semantic names.
pub fn insertion(path: &Path, text: &str, range: &Range<usize>, value: &str) -> String {
    let quote = range
        .start
        .checked_sub(1)
        .and_then(|at| text.as_bytes().get(at))
        .copied();
    match path.extension().and_then(|s| s.to_str()) {
        Some("xml") => value
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;"),
        Some("yaml" | "yml") => {
            if quote == Some(b'"') {
                value.replace('\\', "\\\\").replace('"', "\\\"")
            } else if quote == Some(b'\'') {
                value.replace('\'', "''")
            } else {
                value.into()
            }
        }
        _ => {
            if matches!(quote, Some(b'\'' | b'"')) {
                let mut value = value.replace('\\', "\\\\");
                if quote == Some(b'\'') {
                    value = value.replace('\'', "\\'");
                } else {
                    value = value.replace('"', "\\\"").replace('$', "\\$");
                }
                value
            } else {
                value.into()
            }
        }
    }
}
