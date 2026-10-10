//! The debugger in the editor (roadmap §3.3): variable values at the end of
//! executed lines, and the value tooltip of the expression under the mouse /
//! Quick Evaluate Expression while the program is suspended.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustpy_debug::{DebugSession, Variable};

use crate::editor::view::InlineValue;

/// Value types not worth repeating at the end of lines.
const QUIET_TYPES: &[&str] = &["module", "function", "builtin_function_or_method", "type", "method", "method-wrapper", "ABCMeta"];

/// Lines scanned above the execution point when no `def` is found.
const MAX_SCAN_LINES: usize = 400;

/// Values of one function at one suspension, and at the one before.
#[derive(Default, Clone, Debug)]
struct Snapshot {
    epoch: u64,
    values: HashMap<String, (String, String)>,
    previous: Option<HashMap<String, (String, String)>>,
}

/// Remembers locals per function across suspensions to flag changed values.
#[derive(Default)]
pub struct InlineState {
    /// Suspension, frame and locals fingerprint last recorded.
    seen: Option<(u64, i64, u64)>,
    by_function: HashMap<(PathBuf, String), Snapshot>,
}

/// A cheap fingerprint of locals' names and values (Set Value changes it).
fn fingerprint(locals: &[Variable]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in locals {
        v.name.hash(&mut h);
        v.value.hash(&mut h);
    }
    h.finish()
}

impl InlineState {
    /// Records the locals of the selected frame once they are loaded (again
    /// after Set Value changed them).
    pub fn update(&mut self, session: &DebugSession) {
        if !session.is_stopped() {
            return;
        }
        let Some(frame) = session.current_frame() else { return };
        let Some(path) = frame.path.as_deref() else { return };
        let Some(locals) = session.scopes.first().and_then(|s| session.variables.get(&s.variables_reference)) else { return };
        self.record(session.stop_epoch, frame.id, path, &frame.name, locals);
    }

    /// Records `locals` of `function` (frame `frame_id` in `path`) at suspension
    /// `epoch`; what was recorded at an earlier suspension becomes the previous values.
    fn record(&mut self, epoch: u64, frame_id: i64, path: &Path, function: &str, locals: &[Variable]) {
        let key = (epoch, frame_id, fingerprint(locals));
        if self.seen == Some(key) {
            return;
        }
        let values: HashMap<String, (String, String)> = locals.iter().map(|v| (v.name.clone(), (v.value.clone(), v.type_name.clone()))).collect();
        let snap = self.by_function.entry((path.to_path_buf(), function.to_string())).or_default();
        if snap.epoch != epoch {
            let had = !snap.values.is_empty() || snap.epoch != 0;
            let old = std::mem::take(&mut snap.values);
            snap.previous = had.then_some(old);
            snap.epoch = epoch;
        }
        snap.values = values;
        self.seen = Some(key);
    }

    /// Locals of the selected frame whose value differs from the previous suspension.
    pub fn changed_names(&self, session: &DebugSession) -> std::collections::HashSet<String> {
        let Some(frame) = session.current_frame() else { return Default::default() };
        let Some(path) = frame.path.clone() else { return Default::default() };
        let Some(snap) = self.by_function.get(&(path, frame.name.clone())).filter(|s| s.epoch == session.stop_epoch) else { return Default::default() };
        let Some(prev) = &snap.previous else { return Default::default() };
        snap.values.iter().filter(|(n, (v, _))| prev.get(*n).map(|p| &p.0) != Some(v)).map(|(n, _)| n.clone()).collect()
    }

    /// Values to paint after the lines of `path` for the selected frame: names
    /// used on each line from the start of its function to the execution line.
    pub fn values_for(&self, session: &DebugSession, path: &Path, line_text: impl Fn(usize) -> String, line_count: usize) -> Vec<InlineValue> {
        if !session.is_stopped() {
            return Vec::new();
        }
        let Some(frame) = session.current_frame().filter(|f| f.path.as_deref() == Some(path)) else { return Vec::new() };
        let Some(snap) = self.by_function.get(&(path.to_path_buf(), frame.name.clone())).filter(|s| s.epoch == session.stop_epoch) else { return Vec::new() };
        let exec = frame.line.saturating_sub(1).min(line_count.saturating_sub(1));
        let start = function_start(&line_text, exec, &frame.name);
        inline_values(&snap.values, snap.previous.as_ref(), (start..=exec).map(|l| (l, line_text(l))))
    }
}

/// First line of the code of the function `name` executing at `exec` (0-based).
fn function_start(line_text: &impl Fn(usize) -> String, exec: usize, name: &str) -> usize {
    let lowest = exec.saturating_sub(MAX_SCAN_LINES);
    if name == "<module>" {
        return lowest;
    }
    let exec_indent = indent_of(&line_text(exec));
    for l in (lowest..exec).rev() {
        let text = line_text(l);
        let t = text.trim_start();
        let def = t.strip_prefix("async ").unwrap_or(t).trim_start();
        if let Some(rest) = def.strip_prefix("def ") {
            let fname: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if (fname == name || name.starts_with('<')) && indent_of(&text) < exec_indent.max(1) {
                return l;
            }
        }
    }
    exec.saturating_sub(50)
}

fn indent_of(s: &str) -> usize {
    s.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

const KEYWORDS: &[&str] = &["False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield", "match", "case"];

/// `name: value` lists for `lines` (0-based number, text) from the locals `values`
/// (`name → (value, type)`); a line is flagged when one of its values differs
/// from `previous`.
pub fn inline_values(values: &HashMap<String, (String, String)>, previous: Option<&HashMap<String, (String, String)>>, lines: impl Iterator<Item = (usize, String)>) -> Vec<InlineValue> {
    let mut out = Vec::new();
    let mut in_string: Option<String> = None;
    for (line, text) in lines {
        let mut names: Vec<String> = Vec::new();
        for name in identifiers(&text, &mut in_string) {
            if names.contains(&name) || KEYWORDS.contains(&name.as_str()) {
                continue;
            }
            if let Some((_, ty)) = values.get(&name) {
                if !QUIET_TYPES.contains(&ty.as_str()) {
                    names.push(name);
                }
            }
        }
        if names.is_empty() {
            continue;
        }
        let mut changed = false;
        let parts: Vec<String> = names
            .iter()
            .map(|n| {
                let value = &values[n].0;
                if let Some(prev) = previous {
                    changed |= prev.get(n).map(|p| &p.0) != Some(value);
                }
                format!("{n}: {}", truncate(&value.replace('\n', "⏎"), 50))
            })
            .collect();
        out.push(InlineValue { line, text: truncate(&parts.join(", "), 110), changed });
    }
    out
}

/// At most `max` characters of `s` (with `…` when cut).
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Identifiers of a source line outside strings and comments, skipping
/// attribute names (`obj.attr` gives `obj`). `in_string` carries an open
/// triple-quoted string across lines.
fn identifiers(text: &str, in_string: &mut Option<String>) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut prev_sig: Option<char> = None;
    while i < chars.len() {
        if let Some(q) = in_string.clone() {
            let qc: Vec<char> = q.chars().collect();
            if chars[i] == '\\' {
                i += 2;
                continue;
            }
            if chars[i..].starts_with(&qc) {
                i += qc.len();
                *in_string = None;
                prev_sig = Some('"');
            } else {
                i += 1;
            }
            continue;
        }
        let c = chars[i];
        if c == '#' {
            break;
        }
        if c == '"' || c == '\'' {
            let triple: String = std::iter::repeat_n(c, 3).collect();
            let q = if chars[i..].starts_with(&[c, c, c]) { triple } else { c.to_string() };
            i += q.chars().count();
            *in_string = Some(q);
            continue;
        }
        if c.is_ascii_digit() {
            // Numbers (`1e5`, `0x1F`, `1_000.5`) contain no names.
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            prev_sig = Some('0');
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            // A string prefix (`f"…"`, `rb'…'`) is not a name.
            let is_prefix = i < chars.len() && (chars[i] == '"' || chars[i] == '\'') && word.len() <= 2 && word.chars().all(|c| "rRbBuUfF".contains(c));
            if prev_sig != Some('.') && !is_prefix {
                out.push(word);
            }
            prev_sig = Some('a');
            continue;
        }
        if !c.is_whitespace() {
            prev_sig = Some(c);
        }
        i += 1;
    }
    // Single-quoted strings end with the line.
    if in_string.as_ref().is_some_and(|q| q.chars().count() == 1) {
        *in_string = None;
    }
    out
}

/// The expression to evaluate for the mouse at char `column` of `line`: the
/// identifier there with the dotted / subscripted chain before it
/// (`self.items[0].name` when hovering `name`). None outside identifiers.
pub fn hover_expression(line: &str, column: usize) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    if column >= chars.len() || !is_ident(chars[column]) {
        return None;
    }
    if inside_string_or_comment(&chars[..column]) {
        return None;
    }
    let mut end = column;
    while end < chars.len() && is_ident(chars[end]) {
        end += 1;
    }
    let mut start = column;
    while start > 0 && is_ident(chars[start - 1]) {
        start -= 1;
    }
    if chars[start].is_ascii_digit() {
        return None;
    }
    // Walk left over `.name`, `[...]` and `(...)` parts.
    loop {
        let mut j = start;
        while j > 0 && chars[j - 1] == ' ' {
            j -= 1;
        }
        if j == 0 || chars[j - 1] != '.' {
            break;
        }
        let mut k = j - 1;
        while k > 0 && chars[k - 1] == ' ' {
            k -= 1;
        }
        // Brackets after a name: `a[0].b`, `f(x).b`.
        while k > 0 && matches!(chars[k - 1], ']' | ')') {
            let close = chars[k - 1];
            let open = if close == ']' { '[' } else { '(' };
            let mut depth = 0;
            let mut m = k;
            let mut found = None;
            while m > 0 {
                m -= 1;
                if chars[m] == close {
                    depth += 1;
                } else if chars[m] == open {
                    depth -= 1;
                    if depth == 0 {
                        found = Some(m);
                        break;
                    }
                }
            }
            let Some(m) = found else { return Some(chars[start..end].iter().collect()) };
            k = m;
        }
        let name_end = k;
        while k > 0 && is_ident(chars[k - 1]) {
            k -= 1;
        }
        if k == name_end {
            break; // `).x` of a call result: stop at the name we have
        }
        start = k;
    }
    let expr: String = chars[start..end].iter().collect();
    let first = expr.split(|c: char| !is_ident(c)).next().unwrap_or("");
    if KEYWORDS.contains(&first) && first != "self" {
        return None;
    }
    Some(expr)
}

/// Whether the end of `before` (the start of a line) is inside a string or a comment.
fn inside_string_or_comment(before: &[char]) -> bool {
    let mut quote: Option<Vec<char>> = None;
    let mut i = 0;
    while i < before.len() {
        let c = before[i];
        match &quote {
            Some(q) => {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if before[i..].starts_with(q) {
                    i += q.len();
                    quote = None;
                    continue;
                }
            }
            None if c == '#' => return true,
            None if c == '"' || c == '\'' => {
                let q = if before[i..].starts_with(&[c, c, c]) { vec![c, c, c] } else { vec![c] };
                i += q.len();
                quote = Some(q);
                continue;
            }
            None => {}
        }
        i += 1;
    }
    quote.is_some()
}

/// State of the editor's value popup (hover or Quick Evaluate).
#[derive(Clone, Debug, Default)]
pub struct ValuePopup {
    pub expression: String,
    /// Screen position of the popup's top-left corner.
    pub anchor: egui::Pos2,
    /// Quick Evaluate: stays until Escape or a click elsewhere.
    pub pinned: bool,
    /// The popup's rectangle in the last frame (the pointer may move into it).
    pub rect: Option<egui::Rect>,
}

/// The editor hover while suspended: which expression is under the mouse and since when.
#[derive(Clone, Debug, Default)]
pub struct HoverTracker {
    pub expression: Option<String>,
    pub since: f64,
}

/// What the variable tooltip shows for a result.
pub fn describe(v: &Variable) -> String {
    let ty = if v.type_name.is_empty() { String::new() } else { format!(" {{{}}}", v.type_name) };
    format!("{} = {}{ty}", v.name, truncate(&v.value.replace('\n', "⏎"), 300))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(&str, &str, &str)]) -> HashMap<String, (String, String)> {
        pairs.iter().map(|(n, v, t)| (n.to_string(), (v.to_string(), t.to_string()))).collect()
    }

    #[test]
    fn values_follow_the_names_on_each_line() {
        let src = ["def f(a, items):", "    total = 0  # total of items", "    for x in items:", "        total += x * a", "    s = 'items: ' + str(total)", "    return math.floor(total)"];
        let values = vals(&[("a", "2", "int"), ("items", "[1, 2, 3]", "list"), ("total", "12", "int"), ("x", "3", "int"), ("math", "<module 'math'>", "module")]);
        let prev = vals(&[("a", "2", "int"), ("items", "[1, 2, 3]", "list"), ("total", "6", "int"), ("x", "2", "int")]);
        let out = inline_values(&values, Some(&prev), src.iter().enumerate().map(|(i, s)| (i, s.to_string())));
        let texts: Vec<(usize, &str, bool)> = out.iter().map(|v| (v.line, v.text.as_str(), v.changed)).collect();
        assert_eq!(texts, vec![(0, "a: 2, items: [1, 2, 3]", false), (1, "total: 12", true), (2, "x: 3, items: [1, 2, 3]", true), (3, "total: 12, x: 3, a: 2", true), (4, "total: 12", true), (5, "total: 12", true)]);
        // Without a previous suspension nothing is flagged; long values are cut.
        let long = vals(&[("big", &"9".repeat(80), "int")]);
        let out = inline_values(&long, None, std::iter::once((0, "print(big)".to_string())));
        assert!(!out[0].changed);
        assert_eq!(out[0].text.chars().count(), "big: ".len() + 50);
        assert!(out[0].text.ends_with('…'));
    }

    #[test]
    fn set_value_refreshes_the_recorded_locals() {
        let var = |n: &str, v: &str| Variable { name: n.into(), value: v.into(), type_name: "int".into(), variables_reference: 0, evaluate_name: None };
        let (p, key) = (Path::new("/p/a.py"), (PathBuf::from("/p/a.py"), "f".to_string()));
        let mut st = InlineState::default();
        st.record(1, 7, p, "f", &[var("x", "1")]);
        st.record(2, 7, p, "f", &[var("x", "2")]);
        assert_eq!((st.by_function[&key].values["x"].0.as_str(), st.by_function[&key].previous.as_ref().unwrap()["x"].0.as_str()), ("2", "1"));
        // Set Value in the same suspension: the new value shows; the previous suspension stays the reference.
        st.record(2, 7, p, "f", &[var("x", "40")]);
        assert_eq!((st.by_function[&key].values["x"].0.as_str(), st.by_function[&key].previous.as_ref().unwrap()["x"].0.as_str()), ("40", "1"));
    }

    #[test]
    fn strings_comments_and_attributes_are_skipped() {
        let mut s = None;
        assert_eq!(identifiers("x = obj.attr + f'{y}' # z", &mut s), vec!["x", "obj"]);
        assert_eq!(identifiers("doc = \"\"\"start x", &mut s), vec!["doc"]);
        assert!(s.is_some());
        assert_eq!(identifiers("still y\"\"\" + z", &mut s), vec!["z"]);
        assert_eq!(identifiers("n = 1e5 + v2", &mut None), vec!["n", "v2"]);
    }

    #[test]
    fn hover_expressions() {
        let line = "    total = self.items[0].price * qty  # self.x";
        let col = |needle: &str| line.find(needle).unwrap();
        assert_eq!(hover_expression(line, col("price")).as_deref(), Some("self.items[0].price"));
        assert_eq!(hover_expression(line, col("items")).as_deref(), Some("self.items"));
        assert_eq!(hover_expression(line, col("self")).as_deref(), Some("self"));
        assert_eq!(hover_expression(line, col("qty") + 1).as_deref(), Some("qty"));
        assert_eq!(hover_expression(line, col("=")), None);
        assert_eq!(hover_expression(line, line.rfind('x').unwrap()), None, "comment");
        assert_eq!(hover_expression("print('total is')", 8), None, "string");
        assert_eq!(hover_expression("for x in range(3):", 0), None, "keyword");
        assert_eq!(hover_expression("d[k].v", 5).as_deref(), Some("d[k].v"));
    }

    #[test]
    fn function_start_finds_the_def() {
        let src = ["import os", "", "class A:", "    def run(self, n):", "        x = n", "        if x:", "            return x", "", "def other():", "    pass"];
        let text = |l: usize| src.get(l).unwrap_or(&"").to_string();
        assert_eq!(function_start(&text, 6, "run"), 3);
        assert_eq!(function_start(&text, 9, "other"), 8);
        assert_eq!(function_start(&text, 1, "<module>"), 0);
        assert_eq!(truncate("abcdef", 4), "abc…");
    }
}
