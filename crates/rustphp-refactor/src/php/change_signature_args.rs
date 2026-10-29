//! Expand statically known literal argument packs without executing PHP.
use super::*;
use rustphp_syntax::php::ast::{self, PhpAstNode};
type Arguments = Vec<(Option<String>, String)>;

fn pure(node: &PhpSyntaxNode, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match kind(node) {
        Some(N::Literal) => sig_tokens(node).all(|token| {
            matches!(
                tkind(&token),
                T::LNumber | T::DNumber | T::ConstantEncapsedString
            )
        }),
        Some(N::ConstFetch) => matches!(
            node.text().to_string().trim().to_ascii_lowercase().as_str(),
            "null" | "true" | "false"
        ),
        Some(N::PrefixExpr) => {
            sig_tokens(node)
                .next()
                .is_some_and(|token| matches!(tkind(&token), T::Plus | T::Minus))
                && node
                    .children()
                    .filter(super::super::syntax::is_expr)
                    .all(|child| pure(&child, depth + 1))
        }
        Some(N::ParenExpr) => node
            .children()
            .filter(super::super::syntax::is_expr)
            .all(|child| pure(&child, depth + 1)),
        Some(N::ArrayExpr) => ast::ArrayExpr::cast(node.clone()).is_some_and(|array| {
            array.items().all(|item| {
                !item.by_ref()
                    && !item.is_spread()
                    && item.key().is_none_or(|key| pure(key.syntax(), depth + 1))
                    && item
                        .value()
                        .is_some_and(|value| pure(value.syntax(), depth + 1))
            })
        }),
        _ => false,
    }
}

// PHP arrays are insertion-ordered maps. Explicit keys can overwrite earlier
// entries, numeric keys are reindexed by unpacking, and negative auto-indices
// differ before PHP 8.3. Accept the pack only when both versions give the same
// arguments. References: php.net/manual/en/language.types.array.php and
// php.net/manual/en/functions.arguments.php.
#[derive(Clone, PartialEq, Eq)]
enum Key {
    Number(i64),
    Name(String),
}

fn key(node: &PhpSyntaxNode, text: &str) -> Result<Key, String> {
    let written = text[trimmed_range(node)].trim().to_string();
    let mut raw = written.as_str();
    if raw.len() >= 2
        && matches!(raw.as_bytes()[0], b'\'' | b'"')
        && raw.as_bytes().last() == raw.as_bytes().first()
    {
        raw = &raw[1..raw.len() - 1];
        if raw.contains('\\') {
            return Err("Escaped argument keys need manual review".into());
        }
        if let Ok(number) = raw.parse::<i64>() {
            if number.to_string() == raw {
                return Ok(Key::Number(number));
            }
        }
        if is_identifier(raw) {
            return Ok(Key::Name(raw.into()));
        }
        return Err("An unpacked string key is not a parameter name".into());
    }
    let numeric = written.replace('_', "");
    raw = numeric.as_str();
    if raw.eq_ignore_ascii_case("true") {
        return Ok(Key::Number(1));
    }
    if raw.eq_ignore_ascii_case("false") {
        return Ok(Key::Number(0));
    }
    let negative = raw.starts_with('-');
    raw = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    let parsed = if let Some(digits) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        i64::from_str_radix(digits, 16).ok()
    } else if let Some(digits) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
        i64::from_str_radix(digits, 2).ok()
    } else if let Some(digits) = raw.strip_prefix("0o").or_else(|| raw.strip_prefix("0O")) {
        i64::from_str_radix(digits, 8).ok()
    } else if raw.len() > 1 && raw.starts_with('0') && raw.bytes().all(|c| c.is_ascii_digit()) {
        i64::from_str_radix(raw, 8).ok()
    } else {
        raw.parse::<i64>().ok()
    };
    let number = parsed.and_then(|number| {
        if negative {
            number.checked_neg()
        } else {
            Some(number)
        }
    });
    if let Some(number) = number {
        return Ok(Key::Number(number));
    }
    Err("A computed argument key is not statically known".into())
}

fn dictionary(
    node: PhpSyntaxNode,
    text: &str,
    modern: bool,
    depth: usize,
) -> Result<Vec<(Key, String)>, String> {
    if depth >= 16 {
        return Err("The argument pack nesting limit was reached".into());
    }
    let mut node = node;
    while kind(&node) == Some(N::ParenExpr) {
        node = node
            .children()
            .find(super::super::syntax::is_expr)
            .ok_or("The argument pack is incomplete")?;
    }
    let array =
        ast::ArrayExpr::cast(node).ok_or("The unpacked argument list is not statically known")?;
    let mut entries: Vec<(Key, String)> = Vec::new();
    let mut maximum: Option<i64> = None;
    let mut insert = |explicit: Option<Key>, value: String| -> Result<(), String> {
        if entries.len() >= 256 {
            return Err("The argument pack exceeds the refactoring limit".into());
        }
        let k = match explicit {
            Some(key) => key,
            None => Key::Number(match maximum {
                Some(value) if modern || value >= 0 => {
                    value.checked_add(1).ok_or("Argument array key overflow")?
                }
                _ => 0,
            }),
        };
        if let Key::Number(number) = k {
            maximum = Some(maximum.map_or(number, |old| old.max(number)));
        }
        if let Some((_, previous)) = entries.iter_mut().find(|(old, _)| *old == k) {
            *previous = value;
        } else {
            entries.push((k, value));
        }
        Ok(())
    };
    let mut count = 0;
    for item in array.items() {
        count += 1;
        if count > 256 || item.by_ref() {
            return Err("Reference or oversized argument packs need manual review".into());
        }
        let value = item.value().ok_or("The argument pack is incomplete")?;
        if item.is_spread() {
            for (key, value) in dictionary(value.syntax().clone(), text, modern, depth + 1)? {
                insert(
                    match key {
                        Key::Number(_) => None,
                        key => Some(key),
                    },
                    value,
                )?;
            }
        } else {
            if !pure(value.syntax(), 0) {
                return Err("Unpacked values with runtime evaluation need manual review".into());
            }
            let k = item
                .key()
                .map(|expr| key(expr.syntax(), text))
                .transpose()?;
            insert(k, text[trimmed_range(value.syntax())].into())?;
        }
    }
    Ok(entries)
}

pub(super) fn read(list: &PhpSyntaxNode, text: &str) -> Result<Arguments, String> {
    let mut out = Vec::new();
    let mut explicit_named = false;
    for arg in list.children().filter_map(ast::Arg::cast) {
        if out.len() > 256 {
            return Err("The argument pack exceeds the refactoring limit".into());
        }
        let value = arg.value().ok_or("The argument value is incomplete")?;
        if !arg.is_spread() {
            let name = arg.name().map(|name| name.name());
            explicit_named |= name.is_some();
            out.push((name, text[trimmed_range(value.syntax())].into()));
            continue;
        }
        if explicit_named {
            return Err("Unpacking after an explicit named argument is invalid".into());
        }
        if arg
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .any(|token| token.kind().token().is_some_and(|kind| kind.is_comment()))
        {
            return Err(
                "An unpacked argument contains comments that need manual preservation".into(),
            );
        }
        let expand = |modern| {
            dictionary(value.syntax().clone(), text, modern, 0).map(|entries| {
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        (
                            match key {
                                Key::Number(_) => None,
                                Key::Name(name) => Some(name),
                            },
                            value,
                        )
                    })
                    .collect::<Arguments>()
            })
        };
        let old = expand(false)?;
        let modern = expand(true)?;
        if old != modern {
            return Err("Negative argument array keys depend on the PHP language level".into());
        }
        if out.len() + modern.len() > 256 {
            return Err("The argument pack exceeds the refactoring limit".into());
        }
        out.extend(modern);
    }
    Ok(out)
}
