//! A light, lexer-based scan of PHP files for the framework integrations:
//! function and method calls with their (string) arguments, and function /
//! method declarations with their attributes. It works on files that do not
//! parse (it only needs tokens) and is fast enough for whole WordPress or
//! Drupal cores, and a text-based "call around the caret" for code being
//! typed (unterminated strings, unclosed calls).
use std::ops::Range;

use rustphp_syntax::php::{lex, LexOptions, PhpTokenKind as T};

/// A string literal argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrLit {
    /// The value: literal text, with `*` for each interpolated or
    /// concatenated non-literal part (`"save_post_{$type}"` → `save_post_*`).
    pub value: String,
    /// Byte range of the literal text (inside the quotes) of the first part.
    pub content: Range<usize>,
    /// Whether some part of the value is not literal.
    pub dynamic: bool,
}

/// An argument of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arg {
    pub range: Range<usize>,
    pub text: String,
    /// The argument as a string (literal, interpolated or concatenation).
    pub string: Option<StrLit>,
}

/// A function or method call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The called name as written (`add_action`, `\Drupal::service`'s `service`).
    pub name: String,
    pub name_range: Range<usize>,
    /// `->`/`?->`/`::` calls: the receiver as written (`$this`, `$wp`,
    /// `\Drupal`, `self`); `None` for function calls.
    pub receiver: Option<String>,
    pub is_static: bool,
    pub args: Vec<Arg>,
    /// Byte offset of `(` and of the matching `)` (the text end when unclosed).
    pub open: usize,
    pub close: usize,
}

impl Call {
    pub fn arg_string(&self, index: usize) -> Option<&StrLit> {
        self.args.get(index).and_then(|a| a.string.as_ref())
    }
}

/// An attribute (`#[Hook('help')]`) on a declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// The attribute class as written (`Hook`, `\Drupal\Core\Hook\Attribute\Hook`).
    pub name: String,
    /// Its first string argument.
    pub string: Option<StrLit>,
}

/// A function or method declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionDecl {
    pub name: String,
    pub name_range: Range<usize>,
    /// The parameter list as written, without the parentheses.
    pub params: String,
    /// Whether it is declared in a class-like body (a method).
    pub method: bool,
    /// The enclosing class-like name (methods).
    pub class: Option<String>,
    pub attributes: Vec<Attribute>,
}

/// The calls and declarations of a PHP file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub calls: Vec<Call>,
    pub functions: Vec<FunctionDecl>,
    /// The file's namespace (the first `namespace` declaration).
    pub namespace: String,
}

struct Tok {
    kind: T,
    range: Range<usize>,
}

fn significant(src: &str) -> Vec<Tok> {
    lex(src, LexOptions::default())
        .tokens()
        .iter()
        .filter(|t| !t.kind.is_trivia())
        .map(|t| Tok {
            kind: t.kind,
            range: usize::from(t.range.start())..usize::from(t.range.end()),
        })
        .collect()
}

fn is_name(kind: T) -> bool {
    kind.is_name()
}

/// The value of a quoted literal token (`'a\'b'` → `a'b`).
pub fn unquote(text: &str) -> String {
    let Some(quote) = text.chars().next() else {
        return String::new();
    };
    let inner = text
        .get(1..text.len().saturating_sub(1))
        .unwrap_or_default();
    if quote == '\'' {
        inner.replace("\\'", "'").replace("\\\\", "\\")
    } else {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    }
}

/// The string value of the argument tokens `toks` (see [`StrLit`]).
fn string_of(src: &str, toks: &[Tok]) -> Option<StrLit> {
    let mut value = String::new();
    let mut content: Option<Range<usize>> = None;
    let mut dynamic = false;
    let mut any_literal = false;
    let mut in_quotes = false;
    let mut depth = 0usize;
    fn star(value: &mut String) {
        if !value.ends_with('*') {
            value.push('*');
        }
    }
    for t in toks {
        match t.kind {
            T::ConstantEncapsedString if depth == 0 => {
                let text = &src[t.range.clone()];
                // `b'…'` binary strings.
                let skip = usize::from(text.starts_with(['b', 'B']));
                value.push_str(&unquote(&text[skip..]));
                content.get_or_insert(t.range.start + 1 + skip..t.range.end - 1);
                any_literal = true;
            }
            T::DoubleQuote => {
                if !in_quotes && content.is_none() {
                    content = Some(t.range.end..t.range.end);
                }
                in_quotes = !in_quotes;
                any_literal = true;
            }
            T::EncapsedAndWhitespace if depth == 0 => {
                if let Some(c) = &mut content {
                    if c.end == t.range.start && !dynamic {
                        c.end = t.range.end;
                    }
                }
                value.push_str(&src[t.range.clone()]);
            }
            T::CurlyOpen | T::DollarOpenCurlyBraces => {
                depth += 1;
                dynamic = true;
                star(&mut value);
            }
            T::RBrace if depth > 0 => depth -= 1,
            T::Dot if depth == 0 && !in_quotes => {}
            _ if depth > 0 => {}
            _ => {
                dynamic = true;
                star(&mut value);
            }
        }
    }
    any_literal.then(|| StrLit {
        value,
        content: content.unwrap_or(0..0),
        dynamic,
    })
}

/// Scans `src` (PHP).
pub fn scan(src: &str) -> Scan {
    let toks = significant(src);
    let mut out = Scan::default();
    // Brace depth at which each class-like body opened.
    let mut class_bodies: Vec<(usize, String)> = Vec::new();
    let mut pending_class: Option<String> = None;
    let mut depth = 0usize;
    let mut attributes: Vec<Attribute> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        match t.kind {
            T::Namespace if out.namespace.is_empty() => {
                if let Some(n) = toks.get(i + 1).filter(|n| is_name(n.kind)) {
                    out.namespace = src[n.range.clone()].trim_start_matches('\\').to_string();
                }
            }
            T::Class | T::Interface | T::Trait | T::Enum => {
                let prev = i.checked_sub(1).map(|p| toks[p].kind);
                if !matches!(prev, Some(T::DoubleColon | T::New)) {
                    pending_class = toks
                        .get(i + 1)
                        .filter(|n| n.kind == T::String)
                        .map(|n| src[n.range.clone()].to_string())
                        .or(Some(String::new()));
                    attributes.clear();
                }
            }
            T::LBrace | T::CurlyOpen | T::DollarOpenCurlyBraces => {
                depth += 1;
                if t.kind == T::LBrace {
                    if let Some(name) = pending_class.take() {
                        class_bodies.push((depth, name));
                    }
                }
            }
            T::RBrace => {
                if class_bodies.last().is_some_and(|(d, _)| *d == depth) {
                    class_bodies.pop();
                }
                depth = depth.saturating_sub(1);
                attributes.clear();
            }
            T::Semicolon => attributes.clear(),
            T::Attribute => {
                // `#[Name(args), Other]`: the first attribute's name and string.
                let mut j = i + 1;
                let mut level = 1;
                let start = j;
                while j < toks.len() && level > 0 {
                    match toks[j].kind {
                        T::LBracket | T::Attribute => level += 1,
                        T::RBracket => level -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if let Some(name) = toks.get(start).filter(|n| is_name(n.kind)) {
                    let string = toks
                        .get(start + 1)
                        .filter(|p| p.kind == T::LParen)
                        .and_then(|_| {
                            let end = (start + 2..j)
                                .find(|&k| matches!(toks[k].kind, T::Comma | T::RParen))
                                .unwrap_or(j);
                            string_of(src, &toks[start + 2..end])
                        });
                    attributes.push(Attribute {
                        name: src[name.range.clone()].to_string(),
                        string,
                    });
                }
                i = j;
                continue;
            }
            T::Function => {
                let mut j = i + 1;
                if toks.get(j).is_some_and(|n| {
                    matches!(
                        n.kind,
                        T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                    )
                }) {
                    j += 1;
                }
                if let (Some(name), Some(open)) = (toks.get(j), toks.get(j + 1)) {
                    if (name.kind == T::String || name.kind.is_keyword()) && open.kind == T::LParen
                    {
                        let close = matching(&toks, j + 1);
                        let params_end = close.map_or(src.len(), |c| toks[c].range.start);
                        out.functions.push(FunctionDecl {
                            name: src[name.range.clone()].to_string(),
                            name_range: name.range.clone(),
                            params: src[open.range.end..params_end].trim().to_string(),
                            method: class_bodies.last().is_some_and(|(d, _)| *d == depth),
                            class: class_bodies
                                .last()
                                .filter(|(d, _)| *d == depth)
                                .map(|(_, n)| n.clone()),
                            attributes: std::mem::take(&mut attributes),
                        });
                        i = j + 1;
                        continue;
                    }
                }
                attributes.clear();
            }
            kind if is_name(kind) || kind == T::Variable => {
                if let Some(call) = call_at(src, &toks, i) {
                    out.calls.push(call);
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The index of the token closing the bracket opened at `open`.
fn matching(toks: &[Tok], open: usize) -> Option<usize> {
    let mut level = 0usize;
    for (k, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            T::LParen | T::LBracket | T::LBrace | T::CurlyOpen | T::DollarOpenCurlyBraces => {
                level += 1
            }
            T::RParen | T::RBracket | T::RBrace => {
                level = level.saturating_sub(1);
                if level == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

fn call_at(src: &str, toks: &[Tok], i: usize) -> Option<Call> {
    let name = &toks[i];
    if toks.get(i + 1)?.kind != T::LParen || name.kind == T::Variable {
        return None;
    }
    let prev = i.checked_sub(1).map(|p| &toks[p]);
    if prev.is_some_and(|p| matches!(p.kind, T::Function | T::New | T::Const)) {
        return None;
    }
    let (receiver, is_static) = match prev.map(|p| p.kind) {
        Some(T::ObjectOperator | T::NullsafeObjectOperator | T::DoubleColon) => {
            let op = prev?;
            let r = i
                .checked_sub(2)
                .map(|p| src[toks[p].range.clone()].to_string())
                .unwrap_or_default();
            (Some(r), op.kind == T::DoubleColon)
        }
        _ => (None, false),
    };
    let open = i + 1;
    let close = matching(toks, open);
    let end = close.unwrap_or(toks.len());
    let mut args = Vec::new();
    let mut level = 0usize;
    let mut start = open + 1;
    for k in open + 1..=end {
        let at_end = k == end;
        let kind = toks.get(k).map(|t| t.kind);
        match kind {
            Some(T::LParen | T::LBracket | T::LBrace | T::CurlyOpen | T::DollarOpenCurlyBraces)
                if !at_end =>
            {
                level += 1
            }
            Some(T::RParen | T::RBracket | T::RBrace) if !at_end => level = level.saturating_sub(1),
            _ => {}
        }
        if at_end || (kind == Some(T::Comma) && level == 0) {
            if start < k {
                let range = toks[start].range.start..toks[k - 1].range.end;
                args.push(Arg {
                    text: src[range.clone()].to_string(),
                    string: string_of(src, &toks[start..k]),
                    range,
                });
            }
            start = k + 1;
        }
    }
    Some(Call {
        name: src[name.range.clone()].to_string(),
        name_range: name.range.clone(),
        receiver,
        is_static,
        args,
        open: toks[open].range.start,
        close: close.map_or(src.len(), |c| toks[c].range.start),
    })
}

/// Template variables a PHP file passes to Smarty: `$smarty->assign('name', …)`
/// / `assignByRef()` / `append()`, and the keys of `assign(['a' => …])`.
pub fn assigned_variables(src: &str) -> Vec<String> {
    if !src.contains("assign") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for call in scan(src).calls {
        if call.receiver.is_none()
            || !matches!(
                call.name.as_str(),
                "assign" | "assignByRef" | "append" | "assignGlobal"
            )
        {
            continue;
        }
        if let Some(name) = call.arg_string(0).filter(|s| !s.dynamic) {
            out.push(name.value.clone());
        } else if let Some(arg) = call.args.first() {
            let text = arg.text.trim();
            if text.starts_with('[') || text.starts_with("array") {
                for part in text.split("=>").collect::<Vec<_>>().iter().rev().skip(1) {
                    let key = part.rsplit([',', '[', '(']).next().unwrap_or("").trim();
                    if key.len() >= 2 && key.starts_with(['\'', '"']) {
                        out.push(unquote(key));
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 0-based line of byte `offset`.
pub fn line_of(src: &str, offset: usize) -> usize {
    src.as_bytes()[..offset.min(src.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

/// The call around a caret, found textually (the code may be incomplete):
/// the called name, the receiver (`->`/`::` calls), the argument index and,
/// when the caret is inside a string literal, the literal's text range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaretCall {
    pub name: String,
    pub receiver: Option<String>,
    pub arg: usize,
    /// The string literal's content up to its closing quote (or line end).
    pub string: Option<Range<usize>>,
    /// The first argument's string value when it is a plain literal.
    pub first_string: Option<String>,
}

/// The opening quote of the string literal containing `offset` on its line.
fn string_start(src: &str, offset: usize) -> Option<(usize, u8)> {
    let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let bytes = src.as_bytes();
    let mut open: Option<(usize, u8)> = None;
    let mut i = line_start;
    while i < offset {
        let c = bytes[i];
        match open {
            Some(_) if c == b'\\' => i += 1,
            Some((_, q)) if c == q => open = None,
            None if c == b'\'' || c == b'"' => open = Some((i, c)),
            None if c == b'/' && bytes.get(i + 1) == Some(&b'/') => return None,
            None if c == b'#' && bytes.get(i + 1) != Some(&b'[') => return None,
            _ => {}
        }
        i += 1;
    }
    open
}

/// See [`CaretCall`].
pub fn caret_call(src: &str, offset: usize) -> Option<CaretCall> {
    let offset = offset.min(src.len());
    if !src.is_char_boundary(offset) {
        return None;
    }
    let (from, string) = match string_start(src, offset) {
        Some((quote, q)) => {
            let rest = &src[quote + 1..];
            let end = rest
                .bytes()
                .enumerate()
                .scan(false, |escaped, (k, c)| {
                    let stop = !*escaped && (c == q || c == b'\n');
                    *escaped = !*escaped && c == b'\\';
                    Some((k, stop))
                })
                .find(|(_, stop)| *stop)
                .map_or(rest.len(), |(k, _)| k);
            (quote, Some(quote + 1..quote + 1 + end))
        }
        None => (offset, None),
    };
    call_before(src, from, string)
}

/// The call whose argument list contains byte `from` (found by walking back
/// to the unmatched `(`); `string` is passed through to the result.
pub fn call_before(src: &str, from: usize, string: Option<Range<usize>>) -> Option<CaretCall> {
    // Walk back to the unmatched `(`, counting top-level commas.
    let bytes = src.as_bytes();
    let mut level = 0i32;
    let mut arg = 0;
    let mut i = from;
    let mut quote: Option<u8> = None;
    let mut open = None;
    let limit = from.saturating_sub(4000);
    while i > limit {
        i -= 1;
        let c = bytes[i];
        if let Some(q) = quote {
            if c == q && (i == 0 || bytes[i - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match c {
            b'\'' | b'"' => quote = Some(c),
            b')' | b']' | b'}' => level += 1,
            b'[' | b'{' if level > 0 => level -= 1,
            b'(' if level > 0 => level -= 1,
            b'(' => {
                open = Some(i);
                break;
            }
            // An array argument (`[ 'a', | ]`) or block: not a direct argument.
            b'[' | b'{' | b';' => return None,
            b',' if level == 0 => arg += 1,
            _ => {}
        }
    }
    let open = open?;
    let before = src[..open].trim_end();
    let start = before
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\'))
        .map_or(0, |i| i + 1);
    let name = before[start..].trim_start_matches('\\');
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let head = before[..start].trim_end();
    let receiver = if let Some(h) = head
        .strip_suffix("?->")
        .or_else(|| head.strip_suffix("->"))
        .or_else(|| head.strip_suffix("::"))
    {
        let h = h.trim_end();
        let r_start = h
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\' || c == '$'))
            .map_or(0, |i| i + 1);
        Some(h[r_start..].to_string())
    } else {
        if head.ends_with("function") || head.ends_with("new") {
            return None;
        }
        None
    };
    // The first argument as a plain literal (`add_action('init', '|')`).
    let first_string = {
        let args = &src[open + 1..from.max(open + 1)];
        let a = args.trim_start();
        let q = a.chars().next().filter(|c| *c == '\'' || *c == '"');
        q.and_then(|q| {
            let rest = &a[1..];
            rest.find(q).map(|end| rest[..end].to_string())
        })
    };
    Some(CaretCall {
        name: name.rsplit('\\').next().unwrap_or(name).to_string(),
        receiver,
        arg,
        string,
        first_string,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_arguments_and_dynamic_strings() {
        let src = "<?php\nadd_action( 'init', array( $this, 'boot' ), 10 );\n$x = apply_filters( \"save_post_{$post->post_type}\", $v );\ndo_action('pre_' . $name . '_x');\n\\Drupal::service('router')->match('/');\n";
        let scan = scan(src);
        let names: Vec<&str> = scan.calls.iter().map(|c| c.name.as_str()).collect();
        // `array(` is a keyword, not a call.
        assert_eq!(
            names,
            [
                "add_action",
                "apply_filters",
                "do_action",
                "service",
                "match"
            ]
        );
        let add = &scan.calls[0];
        assert_eq!(add.args.len(), 3);
        assert_eq!(add.arg_string(0).unwrap().value, "init");
        assert_eq!(&src[add.arg_string(0).unwrap().content.clone()], "init");
        let filters = &scan.calls[1];
        let name = filters.arg_string(0).unwrap();
        assert_eq!(name.value, "save_post_*");
        assert!(name.dynamic);
        assert_eq!(&src[name.content.clone()], "save_post_");
        assert_eq!(scan.calls[2].arg_string(0).unwrap().value, "pre_*_x");
        let service = &scan.calls[3];
        assert_eq!(service.receiver.as_deref(), Some("\\Drupal"));
        assert!(service.is_static);
        assert_eq!(scan.calls[4].receiver.as_deref(), Some(")"));
    }

    #[test]
    fn declarations_with_attributes_and_classes() {
        let src = "<?php\nnamespace Drupal\\demo\\Hook;\nfunction demo_form_alter(&$form, $state) {}\nclass DemoHooks {\n  #[Hook('help')]\n  public function help($route) { $f = function () {}; }\n}\nfunction &by_ref() {}\n";
        let scan = scan(src);
        assert_eq!(scan.namespace, "Drupal\\demo\\Hook");
        let f: Vec<(&str, bool)> = scan
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f.method))
            .collect();
        assert_eq!(
            f,
            [
                ("demo_form_alter", false),
                ("help", true),
                ("by_ref", false)
            ]
        );
        assert_eq!(scan.functions[0].params, "&$form, $state");
        assert_eq!(scan.functions[1].class.as_deref(), Some("DemoHooks"));
        assert_eq!(scan.functions[1].attributes[0].name, "Hook");
        assert_eq!(
            scan.functions[1].attributes[0]
                .string
                .as_ref()
                .unwrap()
                .value,
            "help"
        );
        assert!(scan.functions[0].attributes.is_empty());
    }

    #[test]
    fn smarty_assignments() {
        let src = "<?php\n$smarty->assign('title', $t);\n$tpl->assign(['user' => $u, 'items' => []]);\n$x->assign($dyn, 1);\n";
        assert_eq!(assigned_variables(src), ["items", "title", "user"]);
    }

    #[test]
    fn the_call_around_the_caret() {
        let src = "<?php\nadd_action( 'in";
        let c = caret_call(src, src.len()).unwrap();
        assert_eq!((c.name.as_str(), c.arg), ("add_action", 0));
        assert_eq!(&src[c.string.unwrap()], "in");
        let src = "<?php add_filter('the_title', 'my_title', 10);";
        let at = src.find("my_t").unwrap() + 2;
        let c = caret_call(src, at).unwrap();
        assert_eq!((c.name.as_str(), c.arg), ("add_filter", 1));
        assert_eq!(c.first_string.as_deref(), Some("the_title"));
        assert_eq!(&src[c.string.unwrap()], "my_title");
        let src = "<?php $c->get(Foo::class, ";
        let c = caret_call(src, src.len()).unwrap();
        assert_eq!(
            (c.name.as_str(), c.receiver.as_deref(), c.arg),
            ("get", Some("$c"), 1)
        );
        assert!(c.string.is_none());
        assert!(caret_call("<?php function foo($a", 20).is_none());
    }
}
