//! Strict bounded XML subset: no DTD, external entities or schema execution.
use std::{collections::BTreeMap, ops::Range};
#[derive(Clone, Debug)]
pub(super) struct Attr {
    pub value: String,
    pub range: Range<usize>,
}
#[derive(Debug)]
pub(super) struct Element {
    pub name: String,
    pub attrs: BTreeMap<String, Attr>,
    pub children: Vec<Element>,
}
fn decode(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut pos = 0;
    while let Some(i) = s[pos..].find('&') {
        let i = pos + i;
        out.push_str(&s[pos..i]);
        let end = i + s[i..].find(';')?;
        let entity = &s[i + 1..end];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => char::from_u32(if let Some(hex) = entity.strip_prefix("#x") {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                entity.strip_prefix('#')?.parse().ok()?
            })?,
        };
        out.push(c);
        pos = end + 1;
    }
    out.push_str(&s[pos..]);
    Some(out)
}
fn name(s: &str) -> bool {
    !s.is_empty()
        && s.chars().enumerate().all(|(i, c)| {
            c.is_alphabetic()
                || c == '_'
                || i > 0 && (c.is_ascii_digit() || matches!(c, ':' | '-' | '.'))
        })
}
pub(super) fn parse(text: &str) -> Result<Element, String> {
    if text.len() > 1024 * 1024 {
        return Err("Magento XML exceeds 1 MiB".into());
    }
    let mut roots = Vec::new();
    let mut stack: Vec<Element> = Vec::new();
    let mut pos = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut nodes = 0;
    while let Some(i) = text[pos..].find('<') {
        let at = pos + i;
        if stack.is_empty() && !text[pos..at].trim().is_empty() {
            return Err("Unexpected Magento XML text".into());
        }
        if text[at..].starts_with("<!--") {
            pos = at + 4 + text[at + 4..].find("-->").ok_or("Unclosed XML comment")? + 3;
            continue;
        }
        if text[at..].starts_with("<?") {
            pos = at
                + 2
                + text[at + 2..]
                    .find("?>")
                    .ok_or("Unclosed XML instruction")?
                + 2;
            continue;
        }
        if text[at..].starts_with("<![CDATA[") && !stack.is_empty() {
            pos = at + 9 + text[at + 9..].find("]]>").ok_or("Unclosed XML CDATA")? + 3;
            continue;
        }
        if text[at..].starts_with("<!") {
            return Err("Magento XML DTD/entities are not evaluated".into());
        }
        let mut quote = None;
        let mut end = None;
        for (i, c) in text[at + 1..].char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None
                }
            } else if matches!(c, '\'' | '"') {
                quote = Some(c)
            } else if c == '>' {
                end = Some(at + 1 + i);
                break;
            }
        }
        let end = end.ok_or("Unclosed XML tag")?;
        pos = end + 1;
        let mut raw = text[at + 1..end].trim();
        if let Some(close) = raw.strip_prefix('/') {
            let element = stack.pop().ok_or("Unexpected XML closing tag")?;
            if close.trim() != element.name {
                return Err("Mismatched XML closing tag".into());
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(element)
            } else {
                roots.push(element)
            }
            continue;
        }
        let closed = raw.ends_with('/');
        if closed {
            raw = raw[..raw.len() - 1].trim_end()
        }
        let n = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let tag = &raw[..n];
        if !name(tag) {
            return Err("Invalid XML name".into());
        }
        let mut rest = raw[n..].trim();
        let mut attrs = BTreeMap::new();
        while !rest.is_empty() {
            let k = rest
                .find(|c: char| c == '=' || c.is_whitespace())
                .ok_or("Missing XML attribute")?;
            let key = &rest[..k];
            if !name(key) {
                return Err("Invalid XML attribute".into());
            }
            rest = rest[k..]
                .trim_start()
                .strip_prefix('=')
                .ok_or("Missing XML equals")?
                .trim_start();
            let q = rest.chars().next().ok_or("Missing XML quote")?;
            if !matches!(q, '\'' | '"') {
                return Err("Unquoted XML attribute".into());
            }
            rest = &rest[1..];
            let len = rest.find(q).ok_or("Unclosed XML attribute")?;
            let value = &rest[..len];
            if value.contains('<') {
                return Err("Invalid XML attribute value".into());
            }
            let start = value.as_ptr() as usize - text.as_ptr() as usize;
            let value = decode(value).ok_or("Unknown XML entity")?;
            if attrs
                .insert(
                    key.to_owned(),
                    Attr {
                        value,
                        range: start..start + len,
                    },
                )
                .is_some()
            {
                return Err("Duplicate XML attribute".into());
            }
            rest = rest[len + 1..].trim_start();
        }
        nodes += 1;
        if nodes > 20000 || stack.len() > 64 {
            return Err("Magento XML structural limit".into());
        }
        let element = Element {
            name: tag.into(),
            attrs,
            children: Vec::new(),
        };
        if closed {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(element)
            } else {
                roots.push(element)
            }
        } else {
            stack.push(element)
        }
    }
    if !stack.is_empty() || roots.len() != 1 || !text[pos..].trim().is_empty() {
        return Err("Incomplete Magento XML document".into());
    }
    Ok(roots.remove(0))
}
