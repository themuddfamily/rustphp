//! NEON (Nette Object Notation, used by `phpstan.neon` and Nette
//! configuration): a small tolerant parser into JSON values with the
//! source ranges of block mapping members, for structure, validation and
//! completion. Supported: `#` comments, indented block mappings and `-`
//! sequences, inline `[…]` / `{…}` (spanning lines), `key: value` and
//! `key=value` inside them, quoted strings (`'…'`, `"…"`, `'''…'''`),
//! numbers, booleans (`true`/`yes`/`on` …), `null`, and entities
//! `Name(args)` (as `{"entity": "Name", "args": [...]}`).

use std::ops::Range;

use serde_json::{Map, Number, Value};

/// A block mapping member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeonMember {
    /// Keys from the root (sequence items are keyed by their index).
    pub path: Vec<String>,
    pub key_range: Range<usize>,
    /// The value text's range (for nested blocks: the key line's end).
    pub value_range: Range<usize>,
}

/// A syntax error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeonError {
    pub range: Range<usize>,
    pub message: String,
}

/// A parsed document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NeonDocument {
    pub value: Value,
    pub members: Vec<NeonMember>,
    pub errors: Vec<NeonError>,
}

impl NeonDocument {
    /// The value at a key path.
    pub fn get(&self, path: &[&str]) -> Option<&Value> {
        let mut v = &self.value;
        for key in path {
            v = match v {
                Value::Object(m) => m.get(*key)?,
                Value::Array(a) => a.get(key.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(v)
    }

    /// The member at a key path.
    pub fn member(&self, path: &[&str]) -> Option<&NeonMember> {
        self.members
            .iter()
            .find(|m| m.path.iter().map(String::as_str).eq(path.iter().copied()))
    }
}

#[derive(Clone, Debug)]
struct Line {
    indent: usize,
    /// Byte offset of the content in the document.
    start: usize,
    /// Content without the comment and trailing blanks.
    text: String,
}

/// Cuts a `#` comment (at the start or after a blank, outside quotes).
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev_blank = true;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && prev_blank => return &line[..i],
            None => {}
        }
        prev_blank = c == ' ' || c == '\t';
    }
    line
}

fn lines(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        let content = strip_comment(line).trim_end();
        let trimmed = content.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let indent = content.len() - trimmed.len();
        out.push(Line {
            indent,
            start: start + indent,
            text: trimmed.to_string(),
        });
    }
    out
}

/// The `key: rest` split of a block line: the first `:` followed by a blank
/// or the end, outside quotes and brackets. `None` when the line has no key.
fn split_key(text: &str) -> Option<(usize, usize)> {
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                ':' if depth == 0
                    && (i + 1 == bytes.len() || matches!(bytes[i + 1], b' ' | b'\t')) =>
                {
                    return Some((i, i + 1));
                }
                _ => {}
            },
        }
    }
    None
}

fn unquote(key: &str) -> String {
    let k = key.trim();
    if k.len() >= 2
        && ((k.starts_with('"') && k.ends_with('"')) || (k.starts_with('\'') && k.ends_with('\'')))
    {
        k[1..k.len() - 1].to_string()
    } else {
        k.to_string()
    }
}

fn is_dash(text: &str) -> bool {
    text == "-" || text.starts_with("- ") || text.starts_with("-\t")
}

/// Parses NEON text.
pub fn parse(text: &str) -> NeonDocument {
    let mut p = Parser {
        source: text,
        lines: lines(text),
        i: 0,
        doc: NeonDocument::default(),
    };
    if p.lines.is_empty() {
        p.doc.value = Value::Null;
        return p.doc;
    }
    let indent = p.lines[0].indent;
    let value = p.block(indent, &[]);
    while p.i < p.lines.len() {
        let l = &p.lines[p.i];
        p.doc.errors.push(NeonError {
            range: l.start..l.start + l.text.len(),
            message: "Unexpected indentation".into(),
        });
        p.i += 1;
    }
    p.doc.value = value;
    p.doc
}

struct Parser<'s> {
    source: &'s str,
    lines: Vec<Line>,
    i: usize,
    doc: NeonDocument,
}

impl Parser<'_> {
    fn error(&mut self, range: Range<usize>, message: impl Into<String>) {
        self.doc.errors.push(NeonError {
            range,
            message: message.into(),
        });
    }

    /// An inline value starting at line `self.i`'s `col` (byte offset in the
    /// line text), continuing over following lines while brackets are open.
    fn inline_value(&mut self, col: usize) -> (Value, Range<usize>) {
        let line = self.lines[self.i].clone();
        let mut text = line.text[col..].to_string();
        let start = line.start + col;
        let mut end = line.start + line.text.len();
        self.i += 1;
        // Multi-line inline structures and ''' strings.
        let open = |t: &str| {
            let mut depth = 0i32;
            let mut quote: Option<char> = None;
            for c in t.chars() {
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None => match c {
                        '"' | '\'' => quote = Some(c),
                        '[' | '{' | '(' => depth += 1,
                        ']' | '}' | ')' => depth -= 1,
                        _ => {}
                    },
                }
            }
            depth > 0
        };
        if text.starts_with("'''") || text.starts_with("\"\"\"") {
            let fence = text[..3].to_string();
            if text.len() == 3 || !text[3..].contains(&fence) {
                let mut body = Vec::new();
                while self.i < self.lines.len() {
                    let l = self.lines[self.i].clone();
                    self.i += 1;
                    end = l.start + l.text.len();
                    if l.text.trim() == fence {
                        return (Value::String(body.join("\n")), start..end);
                    }
                    body.push(l.text);
                }
                self.error(start..end, "Unterminated multi-line string");
                return (Value::String(body.join("\n")), start..end);
            }
        }
        while open(&text) && self.i < self.lines.len() {
            let l = self.lines[self.i].clone();
            self.i += 1;
            text.push('\n');
            text.push_str(&l.text);
            end = l.start + l.text.len();
        }
        let mut inline = Inline {
            text: &text,
            pos: 0,
            errors: Vec::new(),
        };
        let value = inline.value();
        inline.skip_blank();
        if inline.pos < text.len() {
            inline.errors.push((
                inline.pos,
                format!(
                    "Unexpected `{}`",
                    text[inline.pos..].chars().next().unwrap_or(' ')
                ),
            ));
        }
        for (at, message) in inline.errors {
            // Offsets in continued text are approximate past the first line.
            let at = (start + at).min(end);
            self.error(at..(at + 1).min(self.source.len()).max(at), message);
        }
        (value, start..end)
    }

    /// A block (mapping, sequence or scalar) whose lines are at `indent`.
    fn block(&mut self, indent: usize, path: &[String]) -> Value {
        let Some(first) = self.lines.get(self.i).cloned() else {
            return Value::Null;
        };
        if is_dash(&first.text) {
            return self.sequence(indent, path);
        }
        if split_key(&first.text).is_none() {
            return self.inline_value(0).0;
        }
        let mut map = Map::new();
        while let Some(line) = self.lines.get(self.i).cloned() {
            if line.indent < indent {
                break;
            }
            if line.indent > indent {
                self.error(
                    line.start..line.start + line.text.len(),
                    "Unexpected indentation",
                );
                self.i += 1;
                continue;
            }
            if is_dash(&line.text) {
                break;
            }
            let Some((colon, after)) = split_key(&line.text) else {
                self.error(
                    line.start..line.start + line.text.len(),
                    "Expected `key: value`",
                );
                self.i += 1;
                continue;
            };
            let key = unquote(&line.text[..colon]);
            let key_range = line.start..line.start + line.text[..colon].trim_end().len();
            let child_path: Vec<String> = path.iter().cloned().chain([key.clone()]).collect();
            let rest = line.text[after..].trim_start();
            let (value, value_range) = if rest.is_empty() {
                self.i += 1;
                let here = line.start + line.text.len();
                match self.lines.get(self.i).cloned() {
                    Some(next) if next.indent > indent => {
                        let member_index = self.doc.members.len();
                        self.doc.members.push(NeonMember {
                            path: child_path.clone(),
                            key_range: key_range.clone(),
                            value_range: here..here,
                        });
                        let v = self.block(next.indent, &child_path);
                        if map.contains_key(&key) {
                            self.error(key_range.clone(), format!("Duplicate key `{key}`"));
                        }
                        map.insert(key, v);
                        let _ = member_index;
                        continue;
                    }
                    // `key:` followed by a sequence at the same indentation.
                    Some(next) if next.indent == indent && is_dash(&next.text) => {
                        self.doc.members.push(NeonMember {
                            path: child_path.clone(),
                            key_range: key_range.clone(),
                            value_range: here..here,
                        });
                        let v = self.sequence(indent, &child_path);
                        map.insert(key, v);
                        continue;
                    }
                    _ => (Value::Null, here..here),
                }
            } else {
                let col = line.text.len() - rest.len();
                self.inline_value(col)
            };
            if map.contains_key(&key) {
                self.error(key_range.clone(), format!("Duplicate key `{key}`"));
            }
            self.doc.members.push(NeonMember {
                path: child_path,
                key_range,
                value_range,
            });
            map.insert(key, value);
        }
        Value::Object(map)
    }

    fn sequence(&mut self, indent: usize, path: &[String]) -> Value {
        let mut items = Vec::new();
        while let Some(line) = self.lines.get(self.i).cloned() {
            if line.indent != indent || !is_dash(&line.text) {
                if line.indent > indent {
                    self.error(
                        line.start..line.start + line.text.len(),
                        "Unexpected indentation",
                    );
                    self.i += 1;
                    continue;
                }
                break;
            }
            let item_path: Vec<String> = path
                .iter()
                .cloned()
                .chain([items.len().to_string()])
                .collect();
            let rest = line.text[1..].trim_start();
            if rest.is_empty() {
                self.i += 1;
                match self.lines.get(self.i).cloned() {
                    Some(next) if next.indent > indent => {
                        let v = self.block(next.indent, &item_path);
                        items.push(v);
                    }
                    _ => items.push(Value::Null),
                }
                continue;
            }
            let col = line.text.len() - rest.len();
            if split_key(rest).is_some() && !rest.starts_with(['[', '{']) {
                // `- key: value` starts a mapping at the item's column.
                self.lines[self.i] = Line {
                    indent: indent + col,
                    start: line.start + col,
                    text: rest.to_string(),
                };
                let v = self.block(indent + col, &item_path);
                items.push(v);
            } else {
                let (v, _) = self.inline_value(col);
                items.push(v);
            }
        }
        Value::Array(items)
    }
}

/// Inline (flow) syntax.
struct Inline<'t> {
    text: &'t str,
    pos: usize,
    errors: Vec<(usize, String)>,
}

impl Inline<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn skip_blank(&mut self) {
        while let Some(c) = self.peek() {
            if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Value {
        self.skip_blank();
        let value = match self.peek() {
            Some('[') => self.collection(']'),
            Some('{') => self.collection('}'),
            Some('(') => self.collection(')'),
            Some('"') | Some('\'') => Value::String(self.quoted()),
            None => Value::Null,
            Some(_) => self.literal(),
        };
        // Entity: `Name(args)`.
        if self.peek() == Some('(') {
            let args = self.collection(')');
            return serde_json::json!({ "entity": value, "args": args });
        }
        value
    }

    fn quoted(&mut self) -> String {
        let q = self.peek().unwrap_or('"');
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.pos += c.len_utf8();
            if c == q {
                // `''` inside single quotes is an escaped quote.
                if q == '\'' && self.peek() == Some('\'') {
                    self.pos += 1;
                    out.push('\'');
                    continue;
                }
                return out;
            }
            if q == '"' && c == '\\' {
                if let Some(e) = self.peek() {
                    self.pos += e.len_utf8();
                    out.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    continue;
                }
            }
            out.push(c);
        }
        self.errors.push((start, "Unterminated string".into()));
        out
    }

    fn literal(&mut self) -> Value {
        let start = self.pos;
        while let Some(c) = self.peek() {
            let next = self.text[self.pos + c.len_utf8()..].chars().next();
            let stop = matches!(c, ',' | ']' | '}' | ')' | '(' | '=' | '\n')
                || (c == ':' && next.is_none_or(|n| n == ' ' || n == '\t' || n == '\n'));
            if stop {
                break;
            }
            self.pos += c.len_utf8();
        }
        scalar(self.text[start..self.pos].trim())
    }

    /// `[a, b]`, `{k: v}`, `(…)`: a list unless it has keys.
    fn collection(&mut self, close: char) -> Value {
        let open_at = self.pos;
        self.pos += 1;
        let mut list = Vec::new();
        let mut map = Map::new();
        loop {
            self.skip_blank();
            match self.peek() {
                None => {
                    self.errors.push((open_at, format!("Missing `{close}`")));
                    break;
                }
                Some(c) if c == close => {
                    self.pos += 1;
                    break;
                }
                Some(',') => {
                    self.pos += 1;
                    continue;
                }
                Some(c) if matches!(c, ']' | '}' | ')') => {
                    self.errors
                        .push((self.pos, format!("Expected `{close}`, found `{c}`")));
                    self.pos += 1;
                    break;
                }
                _ => {}
            }
            let before = self.pos;
            let item = self.value();
            self.skip_blank();
            if matches!(self.peek(), Some(':') | Some('=')) {
                self.pos += 1;
                let key = match &item {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let v = self.value();
                map.insert(key, v);
            } else {
                list.push(item);
            }
            if self.pos == before {
                // No progress: skip the offending character.
                self.errors.push((self.pos, "Unexpected character".into()));
                self.pos += self.peek().map_or(1, char::len_utf8);
            }
        }
        if close == '}' || !map.is_empty() {
            for (i, v) in list.into_iter().enumerate() {
                map.insert(i.to_string(), v);
            }
            Value::Object(map)
        } else {
            Value::Array(list)
        }
    }
}

/// A bare scalar: booleans, null, numbers, else a string.
fn scalar(text: &str) -> Value {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => return Value::Bool(true),
        "false" | "no" | "off" => return Value::Bool(false),
        "null" | "" => return Value::Null,
        _ => {}
    }
    if let Ok(i) = text.parse::<i64>() {
        return Value::Number(i.into());
    }
    if text.contains(['.', 'e', 'E']) {
        if let Some(n) = text.parse::<f64>().ok().and_then(Number::from_f64) {
            return Value::Number(n);
        }
    }
    Value::String(text.to_string())
}

/// The completion context at `offset`: the key path of the enclosing block
/// mapping, the typed prefix, whether the cursor is in a key (`true`) or a
/// value, and the prefix start.
pub fn context_at(text: &str, offset: usize) -> (Vec<String>, String, bool, usize) {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let current = &text[line_start..offset];
    let indent = current.len() - current.trim_start().len();
    let typed = current.trim_start().trim_start_matches("- ");
    let (in_key, prefix, prefix_start) =
        match split_key(typed).or_else(|| typed.find(": ").map(|i| (i, i + 1))) {
            Some((_, after)) => {
                let value = typed[after..].trim_start();
                (false, value.to_string(), offset - value.len())
            }
            None => (true, typed.to_string(), offset - typed.len()),
        };
    // Enclosing keys: walk back over lines with smaller indentation.
    let mut path = Vec::new();
    let mut limit = indent;
    for line in text[..line_start].lines().rev() {
        let content = strip_comment(line).trim_end();
        let t = content.trim_start();
        if t.is_empty() {
            continue;
        }
        let ind = content.len() - t.len();
        if ind < limit {
            if let Some((colon, _)) = split_key(t) {
                if t[colon + 1..].trim().is_empty() {
                    path.push(unquote(&t[..colon]));
                }
            }
            limit = ind;
            if ind == 0 {
                break;
            }
        }
    }
    path.reverse();
    if !in_key {
        if let Some((colon, _)) = split_key(typed).or_else(|| typed.find(": ").map(|i| (i, i + 1)))
        {
            path.push(unquote(&typed[..colon]));
        }
    }
    (path, prefix, in_key, prefix_start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PHPSTAN: &str = r#"# PHPStan configuration
includes:
    - vendor/phpstan/phpstan-strict-rules/rules.neon
    - phpstan-baseline.neon

parameters:
    level: 8
    paths:
        - src
        - tests
    excludePaths:
        analyse:
            - src/Legacy/*
    tmpDir: var/cache/phpstan # comment
    reportUnmatchedIgnoredErrors: false
    ignoreErrors:
        -
            message: '#^Call to an undefined method#'
            path: src/Foo.php
        - '#Unsafe usage of new static#'
    inline: [a, b, {c: 1, d: 'x'}]
    parallel: {maximumNumberOfProcesses: 4, processTimeout: 300.0}

services:
    -
        class: App\PHPStan\MyRule
        tags: [phpstan.rules.rule]
    - App\Other(%currentWorkingDirectory%, yes)
"#;

    #[test]
    fn parses_a_phpstan_configuration() {
        let doc = parse(PHPSTAN);
        assert!(doc.errors.is_empty(), "{:?}", doc.errors);
        assert_eq!(doc.get(&["parameters", "level"]), Some(&json!(8)));
        assert_eq!(
            doc.get(&["parameters", "paths"]),
            Some(&json!(["src", "tests"]))
        );
        assert_eq!(
            doc.get(&["includes", "1"]),
            Some(&json!("phpstan-baseline.neon"))
        );
        assert_eq!(
            doc.get(&["parameters", "excludePaths", "analyse", "0"]),
            Some(&json!("src/Legacy/*"))
        );
        assert_eq!(
            doc.get(&["parameters", "tmpDir"]),
            Some(&json!("var/cache/phpstan"))
        );
        assert_eq!(
            doc.get(&["parameters", "reportUnmatchedIgnoredErrors"]),
            Some(&json!(false))
        );
        assert_eq!(
            doc.get(&["parameters", "ignoreErrors", "0", "message"]),
            Some(&json!("#^Call to an undefined method#"))
        );
        assert_eq!(
            doc.get(&["parameters", "ignoreErrors", "1"]),
            Some(&json!("#Unsafe usage of new static#"))
        );
        assert_eq!(
            doc.get(&["parameters", "inline"]),
            Some(&json!(["a", "b", {"c": 1, "d": "x"}]))
        );
        assert_eq!(
            doc.get(&["parameters", "parallel", "processTimeout"]),
            Some(&json!(300.0))
        );
        assert_eq!(
            doc.get(&["services", "0", "tags"]),
            Some(&json!(["phpstan.rules.rule"]))
        );
        assert_eq!(
            doc.get(&["services", "1"]),
            Some(&json!({"entity": "App\\Other", "args": ["%currentWorkingDirectory%", true]}))
        );
        let level = doc.member(&["parameters", "level"]).unwrap();
        assert_eq!(&PHPSTAN[level.key_range.clone()], "level");
        assert_eq!(&PHPSTAN[level.value_range.clone()], "8");
        assert!(doc.member(&["parameters"]).is_some());
    }

    #[test]
    fn multi_line_inline_and_strings() {
        let doc =
            parse("a: [\n  1,\n  2\n]\nb: '''\n  text\n  more\n'''\nc: \"esc\\n\"\nd: 'it''s'\n");
        assert!(doc.errors.is_empty(), "{:?}", doc.errors);
        assert_eq!(doc.get(&["a"]), Some(&json!([1, 2])));
        assert_eq!(doc.get(&["b"]), Some(&json!("text\nmore")));
        assert_eq!(doc.get(&["c"]), Some(&json!("esc\n")));
        assert_eq!(doc.get(&["d"]), Some(&json!("it's")));
        assert_eq!(parse("").value, Value::Null);
        assert_eq!(parse("key:\n- a\n- b\n").value, json!({"key": ["a", "b"]}));
    }

    #[test]
    fn reports_errors_without_panicking() {
        let doc = parse("a: [1, 2\nb: 1\n");
        assert!(
            doc.errors.iter().any(|e| e.message.contains("Missing `]`")),
            "{:?}",
            doc.errors
        );
        let doc = parse("a: 1\n    b: 2\nc 3\na: 4\n");
        let messages: Vec<&str> = doc.errors.iter().map(|e| e.message.as_str()).collect();
        assert!(messages.contains(&"Unexpected indentation"), "{messages:?}");
        assert!(messages.contains(&"Expected `key: value`"), "{messages:?}");
        assert!(
            messages.iter().any(|m| m.contains("Duplicate key")),
            "{messages:?}"
        );
        for junk in [
            "]",
            "{{{",
            "a: 'x",
            "- - -",
            ":",
            "a: (",
            "\"\n",
            "a:\n  - b: [\n",
        ] {
            let _ = parse(junk);
        }
    }

    #[test]
    fn completion_context() {
        let text = "parameters:\n    level: 8\n    pa";
        let (path, prefix, key, start) = context_at(text, text.len());
        assert_eq!(path, ["parameters"]);
        assert_eq!(prefix, "pa");
        assert!(key);
        assert_eq!(start, text.len() - 2);
        let text = "parameters:\n    level: m";
        let (path, prefix, key, _) = context_at(text, text.len());
        assert_eq!(path, ["parameters", "level"]);
        assert_eq!(prefix, "m");
        assert!(!key);
        let (path, _, key, _) = context_at("inc", 3);
        assert!(path.is_empty() && key);
    }
}
