//! PHP array literals as data: the `return [...]` of config and
//! translation files, flattened to dotted keys.

use rustphp_core::TextRange;
use rustphp_syntax::php::PhpTokenKind as T;

use super::Toks;

/// An array literal's entries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArrayNode {
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// A string or integer key with the range of the key (inside quotes).
    pub key: Option<(String, TextRange)>,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Array(ArrayNode),
    /// Source text of any other expression (whitespace collapsed).
    Scalar(String),
}

impl Value {
    /// The literal string value, if the expression is a plain string.
    pub fn as_str(&self) -> Option<String> {
        let Value::Scalar(text) = self else {
            return None;
        };
        let quote = text.chars().next()?;
        (matches!(quote, '\'' | '"') && text.len() >= 2 && text.ends_with(quote))
            .then(|| super::unquote(&text[1..text.len() - 1], quote))
    }
}

/// Parses the array literal starting at token `i` (`[` or `array(`);
/// returns it with the index after its end.
pub(crate) fn parse_array(t: &Toks, i: usize) -> Option<(ArrayNode, usize)> {
    let open = if t.is(i, T::LBracket) {
        i
    } else if t.is(i, T::Array) && t.is(i + 1, T::LParen) {
        i + 1
    } else {
        return None;
    };
    let close = t.close_of(open)?;
    let mut node = ArrayNode::default();
    for (start, end) in t.args(open) {
        // `key => value` at the top level of the element.
        let mut arrow = None;
        let mut depth = 0i32;
        for j in start..end {
            match t.kind(j) {
                Some(T::LParen | T::LBracket | T::LBrace) => depth += 1,
                Some(T::RParen | T::RBracket | T::RBrace) => depth -= 1,
                Some(T::DoubleArrow) if depth == 0 => {
                    arrow = Some(j);
                    break;
                }
                _ => {}
            }
        }
        let key = arrow.and_then(|a| {
            if a != start + 1 {
                return None;
            }
            t.string(start).or_else(|| {
                t.is(start, T::LNumber)
                    .then(|| (t.text(start).to_string(), t.range(start)))
            })
        });
        let value_start = arrow.map_or(start, |a| a + 1);
        let value = match parse_array(t, value_start) {
            Some((inner, next)) if next == end => Value::Array(inner),
            _ => Value::Scalar(source_text(t, value_start, end)),
        };
        node.entries.push(Entry { key, value });
    }
    Some((node, close + 1))
}

/// The source of tokens `start..end` with single spaces between tokens.
pub(crate) fn source_text(t: &Toks, start: usize, end: usize) -> String {
    if start >= end || end > t.len() {
        return String::new();
    }
    let range = TextRange::new(t.range(start).start(), t.range(end - 1).end());
    t.src[range]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The array a file returns (`return [...];`).
pub fn returned_array(src: &str) -> Option<ArrayNode> {
    let t = Toks::new(src);
    (0..t.len())
        .filter(|&i| t.is(i, T::Return))
        .find_map(|i| parse_array(&t, i + 1).map(|(node, _)| node))
}

/// A flattened key: `app.name` with its key range and value.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatKey {
    pub key: String,
    pub range: TextRange,
    pub value: Value,
}

/// Every string-keyed entry of `node`, nested keys joined with `.`
/// (arrays are listed too: `config('app')` is a valid key).
pub fn flatten(prefix: &str, node: &ArrayNode) -> Vec<FlatKey> {
    let mut out = Vec::new();
    for entry in &node.entries {
        let Some((key, range)) = &entry.key else {
            continue;
        };
        let full = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        out.push(FlatKey {
            key: full.clone(),
            range: *range,
            value: entry.value.clone(),
        });
        if let Value::Array(inner) = &entry.value {
            out.extend(flatten(&full, inner));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_a_config_file() {
        let src = "<?php\n\nreturn [\n    'name' => env('APP_NAME', 'Laravel'),\n    'debug' => (bool) env('APP_DEBUG', false),\n    'providers' => ServiceProvider::defaultProviders()->merge([\n        App\\Providers\\AppServiceProvider::class,\n    ])->toArray(),\n    'mail' => array('from' => ['address' => 'a@b.c', 'name' => \"Me\"]),\n    'list' => ['x', 'y'],\n];\n";
        let node = returned_array(src).unwrap();
        let keys = flatten("app", &node);
        let names: Vec<_> = keys.iter().map(|k| k.key.as_str()).collect();
        assert_eq!(
            names,
            [
                "app.name",
                "app.debug",
                "app.providers",
                "app.mail",
                "app.mail.from",
                "app.mail.from.address",
                "app.mail.from.name",
                "app.list"
            ]
        );
        assert_eq!(&src[keys[0].range], "name");
        assert_eq!(
            keys[0].value,
            Value::Scalar("env('APP_NAME', 'Laravel')".into())
        );
        assert_eq!(keys[6].value.as_str().as_deref(), Some("Me"));
        let Value::Array(list) = &keys[7].value else {
            panic!()
        };
        assert_eq!(list.entries.len(), 2);
        assert!(list.entries[0].key.is_none());
    }
}
