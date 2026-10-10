//! Shared by the catalog tests and `examples/i18n_extract.rs`:
//!
//! * extraction of the translatable UI vocabulary from the `rustpy-ui`
//!   sources (action texts, main-menu names, tool window titles, settings
//!   pages), read at run time so that a newly added action makes the
//!   completeness test fail until every complete locale translates it;
//! * strict reading of the catalog files under `locales/` (file order kept,
//!   duplicate keys rejected).
#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, Visitor};
use serde_json::Value;

/// Locales whose catalogs must translate every source string.
pub const COMPLETE_LOCALES: &[&str] = &["zh-CN", "ja", "ko", "de", "fr", "es"];
/// Locales that may be partial: missing strings fall back to English.
pub const PARTIAL_LOCALES: &[&str] = &["pt-BR", "ru"];

pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `crates/rustpy-ui`, the crate whose strings are extracted.
pub fn ui_crate_dir() -> PathBuf {
    crate_dir().join("../rustpy-ui")
}

pub fn locales_dir() -> PathBuf {
    crate_dir().join("locales")
}

// ---------------------------------------------------------------------------
// Rust source tokens
// ---------------------------------------------------------------------------

/// A token of Rust source, as far as string extraction needs: comments,
/// numbers, char literals and lifetimes are dropped, string literals are
/// decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tok {
    Ident(String),
    Str(String),
    Punct(char),
}

pub fn tokenize(src: &str) -> Vec<Tok> {
    let s: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let next = s.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && next == Some('/') {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0usize;
            while i < s.len() {
                if s[i] == '/' && s.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if s[i] == '*' && s.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some((text, end)) = raw_string(&s, i) {
            out.push(Tok::Str(text));
            i = end;
        } else if c == '"' || (c == 'b' && next == Some('"')) {
            let (text, end) = cooked_string(&s, if c == 'b' { i + 2 } else { i + 1 });
            out.push(Tok::Str(text));
            i = end;
        } else if c == '\'' {
            i = skip_char_or_lifetime(&s, i);
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < s.len() && (s[i].is_alphanumeric() || s[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(s[start..i].iter().collect()));
        } else if c.is_ascii_digit() {
            while i < s.len() && (s[i].is_alphanumeric() || s[i] == '_') {
                i += 1;
            }
        } else {
            out.push(Tok::Punct(c));
            i += 1;
        }
    }
    out
}

/// `r"…"`, `r#"…"#`, `br"…"`: the contents and the index after the literal.
fn raw_string(s: &[char], i: usize) -> Option<(String, usize)> {
    let mut j = i;
    if matches!(s.get(j), Some('b' | 'c')) {
        j += 1;
    }
    if s.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0;
    while s.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if s.get(j) != Some(&'"') {
        return None;
    }
    let start = j + 1;
    let mut k = start;
    while k < s.len() {
        if s[k] == '"' && (0..hashes).all(|h| s.get(k + 1 + h) == Some(&'#')) {
            return Some((s[start..k].iter().collect(), k + 1 + hashes));
        }
        k += 1;
    }
    Some((s[start..].iter().collect(), s.len()))
}

/// A `"…"` literal starting after its opening quote: decoded contents and the
/// index after the closing quote.
fn cooked_string(s: &[char], mut j: usize) -> (String, usize) {
    let mut out = String::new();
    while j < s.len() {
        match s[j] {
            '"' => return (out, j + 1),
            '\\' => {
                let e = s.get(j + 1).copied().unwrap_or('\\');
                j += 2;
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\\' | '"' | '\'' => out.push(e),
                    'x' => {
                        let hex: String = s[j.min(s.len())..(j + 2).min(s.len())].iter().collect();
                        if let Ok(v) = u8::from_str_radix(&hex, 16) {
                            out.push(char::from(v));
                        }
                        j += 2;
                    }
                    'u' if s.get(j) == Some(&'{') => {
                        let close = s[j..]
                            .iter()
                            .position(|&c| c == '}')
                            .map_or(s.len(), |p| j + p);
                        let hex: String = s[j + 1..close].iter().filter(|c| **c != '_').collect();
                        if let Some(ch) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            out.push(ch);
                        }
                        j = close + 1;
                    }
                    '\n' | '\r' => {
                        while j < s.len() && s[j].is_whitespace() {
                            j += 1;
                        }
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    (out, j)
}

/// Skips `'x'`, `'\n'`, `'\u{2026}'` or a lifetime/label such as `'static`.
fn skip_char_or_lifetime(s: &[char], i: usize) -> usize {
    if s.get(i + 1) == Some(&'\\') {
        let mut j = i + 3;
        while j < s.len() && s[j] != '\'' {
            j += 1;
        }
        return j + 1;
    }
    if s.get(i + 2) == Some(&'\'') {
        return i + 3;
    }
    let mut j = i + 1;
    while j < s.len() && (s[j].is_alphanumeric() || s[j] == '_') {
        j += 1;
    }
    j
}

fn is_ident(t: Option<&Tok>, name: &str) -> bool {
    matches!(t, Some(Tok::Ident(s)) if s == name)
}

fn is_punct(t: Option<&Tok>, c: char) -> bool {
    t == Some(&Tok::Punct(c))
}

/// Index of the token closing the bracket opened at `open`.
fn closing(toks: &[Tok], open: usize) -> usize {
    let mut depth = 0usize;
    for (j, t) in toks.iter().enumerate().skip(open) {
        match t {
            Tok::Punct('{' | '(' | '[') => depth += 1,
            Tok::Punct('}' | ')' | ']') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    toks.len()
}

fn first_from(toks: &[Tok], from: usize, to: usize, pred: impl Fn(usize) -> bool) -> Option<usize> {
    (from..to.min(toks.len())).find(|&i| pred(i))
}

fn string_literals(toks: &[Tok]) -> Vec<String> {
    toks.iter()
        .filter_map(|t| match t {
            Tok::Str(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// The text (second string) of every `Name => ("Id", "Text", [...])` entry of
/// the `actions! { … }` invocation.
pub fn action_texts(toks: &[Tok]) -> Vec<String> {
    let Some(start) = first_from(toks, 0, toks.len(), |i| {
        is_ident(toks.get(i), "actions")
            && is_punct(toks.get(i + 1), '!')
            && is_punct(toks.get(i + 2), '{')
    }) else {
        return Vec::new();
    };
    let end = closing(toks, start + 2);
    toks[start + 3..end]
        .windows(7)
        .filter_map(|w| match w {
            [Tok::Ident(_), Tok::Punct('='), Tok::Punct('>'), Tok::Punct('('), Tok::Str(_), Tok::Punct(','), Tok::Str(text)] => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

/// String literals in the body of `fn fn_name` inside `impl type_name { … }`.
pub fn fn_strings(toks: &[Tok], type_name: &str, fn_name: &str) -> Vec<String> {
    let found = (|| {
        let imp = first_from(toks, 0, toks.len(), |i| {
            is_ident(toks.get(i), "impl") && is_ident(toks.get(i + 1), type_name)
        })?;
        let open = first_from(toks, imp, toks.len(), |i| is_punct(toks.get(i), '{'))?;
        let close = closing(toks, open);
        let f = first_from(toks, open, close, |i| {
            is_ident(toks.get(i), "fn") && is_ident(toks.get(i + 1), fn_name)
        })?;
        let body = first_from(toks, f, close, |i| is_punct(toks.get(i), '{'))?;
        Some(string_literals(&toks[body..closing(toks, body)]))
    })();
    found.unwrap_or_default()
}

/// String literals in the initializer of `const name: … = …;`.
pub fn const_strings(toks: &[Tok], name: &str) -> Vec<String> {
    let found = (|| {
        let c = first_from(toks, 0, toks.len(), |i| {
            is_ident(toks.get(i), "const") && is_ident(toks.get(i + 1), name)
        })?;
        let eq = first_from(toks, c, toks.len(), |i| is_punct(toks.get(i), '='))?;
        let end =
            first_from(toks, eq, toks.len(), |i| is_punct(toks.get(i), ';')).unwrap_or(toks.len());
        Some(string_literals(&toks[eq..end]))
    })();
    found.unwrap_or_default()
}

/// Menus built by `fn menu_bar`: `ui.menu_button("Label", …)` calls at the
/// outermost nesting level are the top-level menus, deeper ones submenus;
/// `ui.checkbox(&mut …, "Label")` calls are menu toggles.
#[derive(Debug, Default)]
pub struct MenuStrings {
    pub menus: Vec<String>,
    pub submenus: Vec<String>,
    pub toggles: Vec<String>,
}

pub fn menu_strings(toks: &[Tok]) -> MenuStrings {
    let Some(f) = first_from(toks, 0, toks.len(), |i| {
        is_ident(toks.get(i), "fn") && is_ident(toks.get(i + 1), "menu_bar")
    }) else {
        return MenuStrings::default();
    };
    let Some(open) = first_from(toks, f, toks.len(), |i| is_punct(toks.get(i), '{')) else {
        return MenuStrings::default();
    };
    let close = closing(toks, open);
    let mut depth = 0usize;
    let mut menus: Vec<(usize, String)> = Vec::new();
    let mut toggles = Vec::new();
    for i in open..close {
        match &toks[i] {
            Tok::Punct('{') => depth += 1,
            Tok::Punct('}') => depth = depth.saturating_sub(1),
            Tok::Ident(name) if name == "menu_button" && is_punct(toks.get(i + 1), '(') => {
                if let Some(Tok::Str(label)) = toks.get(i + 2) {
                    menus.push((depth, label.clone()));
                }
            }
            Tok::Ident(name) if name == "checkbox" && is_punct(toks.get(i + 1), '(') => {
                let end = closing(toks, i + 1);
                if let Some(label) = string_literals(&toks[i + 1..end]).into_iter().next() {
                    toggles.push(label);
                }
            }
            _ => {}
        }
    }
    let top = menus.iter().map(|(d, _)| *d).min();
    let (outer, inner): (Vec<_>, Vec<_>) = menus.into_iter().partition(|(d, _)| Some(*d) == top);
    MenuStrings {
        menus: outer.into_iter().map(|(_, l)| l).collect(),
        submenus: inner.into_iter().map(|(_, l)| l).collect(),
        toggles,
    }
}

/// The translatable vocabulary of the IDE, by origin.
#[derive(Debug, Default)]
pub struct UiStrings {
    /// `actions.rs`: the text of every action (menus, Find Action, keymap).
    pub actions: Vec<String>,
    /// `app.rs` `fn menu_bar`: top-level menus (File, Edit, View, …).
    pub menus: Vec<String>,
    /// `app.rs` `fn menu_bar`: nested menus (Macros, Tool Windows, …).
    pub submenus: Vec<String>,
    /// `app.rs` `fn menu_bar`: check boxes inside menus.
    pub menu_toggles: Vec<String>,
    /// `app.rs` `BottomTool::title`: tool window titles.
    pub tool_windows: Vec<String>,
    /// `settings_ui.rs` `SettingsPage::title`: settings page headers.
    pub settings_pages: Vec<String>,
    /// `settings_ui.rs` `TREE`: settings tree groups and pages.
    pub settings_tree: Vec<String>,
}

impl UiStrings {
    /// Extracts the strings of the workspace's `crates/rustpy-ui`.
    pub fn from_workspace() -> Result<Self, String> {
        Self::from_ui_crate(&ui_crate_dir())
    }

    pub fn from_ui_crate(dir: &Path) -> Result<Self, String> {
        let read = |rel: &str| {
            let path = dir.join(rel);
            std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))
        };
        let actions = tokenize(&read("src/actions.rs")?);
        let app = tokenize(&read("src/app.rs")?);
        let settings = tokenize(&read("src/app/settings_ui.rs")?);
        let menu = menu_strings(&app);
        Ok(UiStrings {
            actions: action_texts(&actions),
            menus: menu.menus,
            submenus: menu.submenus,
            menu_toggles: menu.toggles,
            tool_windows: fn_strings(&app, "BottomTool", "title"),
            settings_pages: fn_strings(&settings, "SettingsPage", "title"),
            settings_tree: const_strings(&settings, "TREE"),
        })
    }

    pub fn groups(&self) -> [(&'static str, &[String]); 7] {
        [
            ("action texts (actions.rs)", &self.actions),
            ("top-level menus (app.rs menu_bar)", &self.menus),
            ("submenus (app.rs menu_bar)", &self.submenus),
            ("menu check boxes (app.rs menu_bar)", &self.menu_toggles),
            ("tool windows (BottomTool::title)", &self.tool_windows),
            ("settings pages (SettingsPage::title)", &self.settings_pages),
            ("settings tree (settings_ui.rs TREE)", &self.settings_tree),
        ]
    }

    /// Every extracted string once, in first-seen order.
    pub fn all(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.groups()
            .into_iter()
            .flat_map(|(_, strings)| strings.iter().map(String::as_str))
            .filter(|s| seen.insert(*s))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Catalog files
// ---------------------------------------------------------------------------

/// A catalog entry as written in `locales/<code>.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `"Source": "Translation"`.
    Text(String),
    /// `"{n} file": {"one": "…", "other": "…"}`: forms by CLDR category.
    Plural(BTreeMap<String, String>),
}

impl Entry {
    /// Every translated string of the entry.
    pub fn forms(&self) -> Vec<&str> {
        match self {
            Entry::Text(s) => vec![s.as_str()],
            Entry::Plural(forms) => forms.values().map(String::as_str).collect(),
        }
    }
}

/// Reads `locales/<code>.json`, keeping the file order.
pub fn read_catalog(code: &str) -> Result<Vec<(String, Entry)>, String> {
    let path = locales_dir().join(format!("{code}.json"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_catalog(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parses a catalog, rejecting duplicate keys and values that are neither a
/// string nor an object of string plural forms.
pub fn parse_catalog(text: &str) -> Result<Vec<(String, Entry)>, String> {
    let OrderedObject(fields) = serde_json::from_str(text).map_err(|e| e.to_string())?;
    fields
        .into_iter()
        .map(|(key, value)| {
            let entry = match value {
                Value::String(s) => Entry::Text(s),
                Value::Object(forms) => Entry::Plural(
                    forms
                        .into_iter()
                        .map(|(cat, form)| match form {
                            Value::String(s) => Ok((cat, s)),
                            other => Err(format!(
                                "{key:?}: plural form {cat:?} is not a string: {other}"
                            )),
                        })
                        .collect::<Result<_, _>>()?,
                ),
                other => {
                    return Err(format!(
                        "{key:?}: expected a string or plural forms, found {other}"
                    ))
                }
            };
            Ok((key, entry))
        })
        .collect()
}

/// A JSON object in file order; duplicate keys are an error.
struct OrderedObject(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for OrderedObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = OrderedObject;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedObject, A::Error> {
                let mut seen = HashSet::new();
                let mut fields = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if !seen.insert(key.clone()) {
                        return Err(A::Error::custom(format!("duplicate key {key:?}")));
                    }
                    fields.push((key, value));
                }
                Ok(OrderedObject(fields))
            }
        }
        deserializer.deserialize_map(ObjectVisitor)
    }
}

/// `{name}` placeholders of a string, sorted and deduplicated.
pub fn placeholders(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if !after[..close].is_empty()
                    && after[..close]
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_') =>
            {
                out.push(&after[..close]);
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
