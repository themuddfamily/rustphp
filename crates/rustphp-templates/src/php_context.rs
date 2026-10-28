//! Where the caret is in a PHP file, for live templates: inline HTML, a
//! comment or PHPDoc, a string, an expression, a class member position or a
//! statement; plus the enclosing namespace, class and function for
//! `phpNamespace()`, `phpClassName()` and `phpFunctionName()`. A small lexical
//! scan (strings, comments, heredocs, `<?php … ?>` and braces) is enough and
//! never fails on incomplete code.

use crate::live::{PhpVariable, TemplateContext};
use once_cell::sync::Lazy;
use regex::Regex;

/// The PHP scope at an offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpScope {
    pub context: TemplateContext,
    pub namespace: Option<String>,
    pub class_name: Option<String>,
    pub function_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Frame {
    Class(Option<String>),
    Function(Option<String>),
    Namespace,
    Block,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Html,
    Code,
    LineComment,
    BlockComment,
    DocComment,
    Single,
    Double,
    Backtick,
    Heredoc,
}

fn is_word(c: u8) -> bool {
    c == b'_' || c == b'\\' || c.is_ascii_alphanumeric() || c >= 0x80
}

/// Scans `source` up to `offset`.
pub fn php_scope_at(source: &str, offset: usize) -> PhpScope {
    let mut offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let bytes = source.as_bytes();
    let mut state = State::Html;
    let mut frames: Vec<Frame> = Vec::new();
    // Words since the last `;`, `{` or `}` (the header of the next block).
    let mut header: Vec<String> = Vec::new();
    let mut namespace: Option<String> = None;
    let mut heredoc_label = String::new();
    let mut i = 0;
    let starts = |i: usize, s: &str| bytes[i..].starts_with(s.as_bytes());
    while i < offset {
        let c = bytes[i];
        match state {
            State::Html => {
                if starts(i, "<?php") {
                    state = State::Code;
                    i += 5;
                    continue;
                }
                if starts(i, "<?=") || starts(i, "<?") {
                    state = State::Code;
                    i += if starts(i, "<?=") { 3 } else { 2 };
                    continue;
                }
            }
            State::Code => {
                if starts(i, "?>") {
                    state = State::Html;
                    i += 2;
                    continue;
                }
                if starts(i, "//") || (c == b'#' && !starts(i, "#[")) {
                    state = State::LineComment;
                } else if starts(i, "/**") && !starts(i, "/**/") {
                    state = State::DocComment;
                    i += 3;
                    continue;
                } else if starts(i, "/*") {
                    state = State::BlockComment;
                    i += 2;
                    continue;
                } else if c == b'\'' {
                    state = State::Single;
                } else if c == b'"' {
                    state = State::Double;
                } else if c == b'`' {
                    state = State::Backtick;
                } else if starts(i, "<<<") {
                    let rest = &source[i + 3..];
                    let label: String = rest
                        .trim_start_matches([' ', '\t'])
                        .trim_start_matches(['"', '\''])
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !label.is_empty() {
                        heredoc_label = label;
                        state = State::Heredoc;
                        i = source[i..].find('\n').map_or(offset, |n| i + n + 1);
                        continue;
                    }
                } else if c == b'{' {
                    let frame = frame_for(&header);
                    if frame == Frame::Namespace {
                        namespace = header
                            .iter()
                            .skip_while(|w| !w.eq_ignore_ascii_case("namespace"))
                            .nth(1)
                            .cloned();
                    }
                    frames.push(frame);
                    header.clear();
                } else if c == b'}' {
                    frames.pop();
                    header.clear();
                } else if c == b';' {
                    if header
                        .first()
                        .is_some_and(|w| w.eq_ignore_ascii_case("namespace"))
                        && header.len() >= 2
                    {
                        namespace = Some(header[1].trim_start_matches('\\').to_string());
                    }
                    header.clear();
                } else if is_word(c) && (i == 0 || !is_word(bytes[i - 1])) {
                    let end = (i..bytes.len())
                        .find(|&j| !is_word(bytes[j]))
                        .unwrap_or(bytes.len());
                    let preceded_by_scope = i >= 2 && &bytes[i - 2..i] == b"::";
                    let preceded_by_var = i >= 1 && bytes[i - 1] == b'$';
                    if !preceded_by_scope && !preceded_by_var {
                        header.push(source[i..end].to_string());
                        if header.len() > 24 {
                            header.remove(0);
                        }
                    }
                    i = end;
                    continue;
                }
            }
            State::LineComment => {
                if c == b'\n' {
                    state = State::Code;
                } else if starts(i, "?>") {
                    state = State::Html;
                    i += 2;
                    continue;
                }
            }
            State::BlockComment | State::DocComment => {
                if starts(i, "*/") {
                    state = State::Code;
                    i += 2;
                    continue;
                }
            }
            State::Single | State::Double | State::Backtick => {
                let quote = match state {
                    State::Single => b'\'',
                    State::Double => b'"',
                    _ => b'`',
                };
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == quote {
                    state = State::Code;
                }
            }
            State::Heredoc => {
                let line_start = i == 0 || bytes[i - 1] == b'\n';
                if line_start {
                    let rest = source[i..].trim_start_matches([' ', '\t']);
                    if rest.starts_with(heredoc_label.as_str())
                        && !rest[heredoc_label.len()..]
                            .starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    {
                        let skip = source[i..].len() - rest.len() + heredoc_label.len();
                        i += skip;
                        state = State::Code;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    let class_name = frames.iter().rev().find_map(|f| match f {
        Frame::Class(name) => Some(name.clone()),
        _ => None,
    });
    let function_name = frames.iter().rev().find_map(|f| match f {
        Frame::Function(name) => Some(name.clone()),
        _ => None,
    });
    let context = match state {
        State::Html => TemplateContext::Html,
        State::LineComment | State::BlockComment => TemplateContext::PhpComment,
        State::DocComment => TemplateContext::PhpDoc,
        State::Single | State::Double | State::Backtick | State::Heredoc => {
            TemplateContext::PhpString
        }
        State::Code => {
            let line_start = source[..offset].rfind('\n').map_or(0, |n| n + 1);
            let before = source[line_start..offset]
                .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
            let before = before.trim();
            let after_open_tag = before.ends_with("<?php") || before == "<?php";
            if !before.is_empty() && !after_open_tag && !before.ends_with(['{', '}', ';']) {
                TemplateContext::PhpExpression
            } else if matches!(frames.last(), Some(Frame::Class(_))) {
                TemplateContext::PhpClassMember
            } else {
                TemplateContext::PhpStatement
            }
        }
    };
    PhpScope {
        context,
        namespace,
        class_name: class_name.flatten(),
        function_name: function_name.flatten(),
    }
}

/// Variables visible at the caret when the semantic index is unavailable (for
/// example, in an unsaved PHP file or between PHP islands in an HTML page).
/// This is deliberately conservative: only declarations and assignments in
/// the current function or global scope are candidates, never string/comment
/// text or variables belonging to a previous function.
pub fn php_variables_at(source: &str, offset: usize) -> Vec<PhpVariable> {
    static TOKENS: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"(?s)<\?(?:php|=)?|\?>|/\*.*?\*/|//[^\r\n]*|\#[^\r\n]*|'(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*"|\$[a-zA-Z_][a-zA-Z_0-9]*|[a-zA-Z_\\][a-zA-Z_0-9\\]*|[0-9]+|[^\s]"#).unwrap()
    });
    let mut end = offset.min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let tokens: Vec<&str> = TOKENS
        .find_iter(&source[..end])
        .map(|m| m.as_str())
        .collect();
    let mut visible: Vec<PhpVariable> = Vec::new();
    let mut saved: Vec<Option<Vec<PhpVariable>>> = Vec::new();
    let mut header: Vec<&str> = Vec::new();
    let mut in_php = false;
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if t.starts_with("<?") {
            in_php = true;
            i += 1;
            continue;
        }
        if t == "?>" {
            in_php = false;
            header.clear();
            i += 1;
            continue;
        }
        if !in_php || t.starts_with("/*") || t.starts_with("//") || t.starts_with('#') {
            i += 1;
            continue;
        }
        if t == "{" {
            let is_function = header
                .iter()
                .any(|word| *word == "function" || *word == "fn");
            if is_function {
                let outer = std::mem::take(&mut visible);
                saved.push(Some(outer));
                // Parameter declarations, including typed iterable/array parameters.
                for (p, word) in header.iter().enumerate() {
                    if let Some(name) = word.strip_prefix('$') {
                        if header.get(p.wrapping_sub(1)) == Some(&"use") {
                            continue;
                        }
                        let ty = header.get(p.wrapping_sub(1)).copied().unwrap_or("mixed");
                        let ty = if matches!(ty, "(" | "," | "&" | "...") {
                            "mixed"
                        } else {
                            ty
                        };
                        record_php_variable(&mut visible, name, ty, None);
                    }
                }
            } else {
                saved.push(None);
            }
            header.clear();
        } else if t == "}" {
            if let Some(Some(outer)) = saved.pop() {
                visible = outer;
            }
            header.clear();
        } else if t == ";" {
            header.clear();
        } else if let Some(name) = t.strip_prefix('$') {
            if tokens.get(i + 1) == Some(&"=") {
                let rhs = tokens.get(i + 2).copied().unwrap_or("");
                let (ty, element) = match rhs {
                    "[" | "array" => {
                        let first = if rhs == "array" { i + 4 } else { i + 3 };
                        let value = tokens.get(first).copied().unwrap_or("");
                        let (ty, _) = inferred_php_value(&tokens, first, value);
                        ("array", Some(ty))
                    }
                    _ => inferred_php_value(&tokens, i + 2, rhs),
                };
                record_php_variable(&mut visible, name, ty, element);
            }
            header.push(t);
        } else if !t.starts_with(['\'', '"']) {
            header.push(t);
            if header.len() > 80 {
                header.remove(0);
            }
        }
        i += 1;
    }
    visible.reverse();
    visible
}

/// Merge semantic scope with the caret-local source scan. The semantic model
/// owns types for names it resolved; the scan fills variables in incomplete or
/// unsaved code even when the model resolved other names in the same scope.
/// Source order keeps the most recently assigned variable first.
pub fn php_variables_with_fallback(
    source: &str,
    offset: usize,
    mut analyzed: Vec<PhpVariable>,
) -> Vec<PhpVariable> {
    let mut visible = php_variables_at(source, offset);
    for variable in &mut visible {
        if let Some(index) = analyzed
            .iter()
            .position(|known| known.name == variable.name)
        {
            *variable = analyzed.remove(index);
        }
    }
    visible.extend(analyzed);
    visible
}

fn inferred_php_value<'a>(
    tokens: &[&'a str],
    at: usize,
    value: &'a str,
) -> (&'a str, Option<&'a str>) {
    if value == "new" {
        (tokens.get(at + 1).copied().unwrap_or("mixed"), None)
    } else if value.starts_with(['\'', '"']) {
        ("string", None)
    } else if value.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        ("int", None)
    } else if value == "[" || value == "array" {
        ("array", Some("mixed"))
    } else {
        ("mixed", None)
    }
}

fn record_php_variable(vars: &mut Vec<PhpVariable>, name: &str, ty: &str, element: Option<&str>) {
    if name == "this" || name.is_empty() {
        return;
    }
    vars.retain(|v| v.name != name);
    vars.push(PhpVariable {
        name: name.to_string(),
        ty: ty.to_string(),
        element: element
            .map(str::to_string)
            .or_else(|| matches!(ty, "array" | "iterable").then(|| "mixed".into())),
    });
}

fn frame_for(header: &[String]) -> Frame {
    let lower: Vec<String> = header.iter().map(|w| w.to_ascii_lowercase()).collect();
    let after = |keyword: &str| -> Option<Option<String>> {
        let at = lower.iter().rposition(|w| w == keyword)?;
        Some(
            header
                .get(at + 1)
                .filter(|w| {
                    !matches!(
                        w.to_ascii_lowercase().as_str(),
                        "extends" | "implements" | "use"
                    )
                })
                .cloned(),
        )
    };
    if lower.first().is_some_and(|w| w == "namespace") {
        return Frame::Namespace;
    }
    for keyword in ["class", "interface", "trait", "enum"] {
        if let Some(name) = after(keyword) {
            // `new class(...) {`: anonymous.
            let anonymous = lower
                .iter()
                .rposition(|w| w == keyword)
                .is_some_and(|at| at > 0 && lower[at - 1] == "new");
            return Frame::Class(if anonymous { None } else { name });
        }
    }
    for keyword in ["function", "fn"] {
        if let Some(name) = after(keyword) {
            // A closure (`function (` / `function use`) has no name.
            return Frame::Function(name.filter(|n| !n.eq_ignore_ascii_case("use")));
        }
    }
    Frame::Block
}

#[cfg(test)]
mod tests {
    use super::*;
    use TemplateContext as T;

    fn at(source: &str) -> PhpScope {
        let offset = source.find('|').expect("caret");
        let text = source.replacen('|', "", 1);
        php_scope_at(&text, offset)
    }

    #[test]
    fn partial_semantic_scope_keeps_typed_collections_and_new_unsaved_variables() {
        use crate::live::{eval_expression, ExpandContext};

        let source = "<?php function render() { $orders = [new Order()]; $recent = 1; fore }";
        let analyzed = vec![
            PhpVariable {
                name: "orders".into(),
                ty: "list<Order>".into(),
                element: Some("Order".into()),
            },
            PhpVariable {
                name: "inferred".into(),
                ty: "int".into(),
                element: None,
            },
        ];
        let vars = php_variables_with_fallback(source, source.find("fore").unwrap(), analyzed);
        assert_eq!(
            vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["recent", "orders", "inferred"]
        );
        assert_eq!(vars[1].ty, "list<Order>");
        let context = ExpandContext {
            php_variables: vars,
            ..Default::default()
        };
        assert_eq!(
            eval_expression("phpVar()", &context, &[]).as_deref(),
            Some("recent")
        );
        assert_eq!(
            eval_expression("phpCollectionVar()", &context, &[]).as_deref(),
            Some("orders")
        );
        assert_eq!(
            eval_expression("phpElementType(\"orders\")", &context, &[]).as_deref(),
            Some("Order")
        );
        let unresolved = php_variables_with_fallback(source, source.find("fore").unwrap(), vec![]);
        assert_eq!(unresolved.first().map(|v| v.name.as_str()), Some("recent"));
    }

    #[test]
    fn contexts() {
        assert_eq!(at("<html>|<?php echo 1; ?>").context, T::Html);
        assert_eq!(at("<?php\n|").context, T::PhpStatement);
        assert_eq!(at("<?php\nfore|").context, T::PhpStatement);
        assert_eq!(at("<?php\n$x = |").context, T::PhpExpression);
        assert_eq!(at("<?php\n// note |").context, T::PhpComment);
        assert_eq!(at("<?php\n/**\n * @par|").context, T::PhpDoc);
        assert_eq!(at("<?php\n$a = 'x |").context, T::PhpString);
        assert_eq!(at("<?php\n$a = \"it\\\"s |").context, T::PhpString);
        assert_eq!(at("<?php\n$a = <<<EOT\n  text |").context, T::PhpString);
        assert_eq!(
            at("<?php\n$a = <<<EOT\n  text\nEOT;\n|").context,
            T::PhpStatement
        );
        assert_eq!(at("<?php\nclass A {\n    pubf|").context, T::PhpClassMember);
        assert_eq!(
            at("<?php\nclass A {\n    function f() {\n        |").context,
            T::PhpStatement
        );
        assert_eq!(
            at("<?php\n#[Attr]\nclass A {\n|").context,
            T::PhpClassMember
        );
        assert_eq!(at("<?php echo 1; ?>\n<p>|</p>").context, T::Html);
    }

    #[test]
    fn fixture_keeps_global_collections_visible_in_inline_html_but_not_function_locals() {
        let source = include_str!("../tests/fixtures/live_template_scope.php");
        let html = source.find("<ul>").unwrap();
        let inline = source.find("foreach ($orders").unwrap();
        let inside = source.find("/* caret:inside */").unwrap();
        let outside = source.find("/* caret:outside */").unwrap();
        for at in [html, inline, outside] {
            let vars = php_variables_at(source, at);
            assert_eq!(vars[0].name, "total");
            assert_eq!(vars[1].name, "orders");
            assert_eq!(vars[1].element.as_deref(), Some("Order"));
            assert!(vars.iter().all(|v| v.name != "local"));
        }
        let vars = php_variables_at(source, inside);
        assert_eq!(
            vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["local", "items"]
        );
    }

    #[test]
    fn lexical_variables_follow_php_islands_and_function_scope() {
        let source = "<?php $orders = [new Order()]; $total = 4; ?>\n<div><?= $orders ?></div>\n<?php function render(array $items) { $local = 'ok'; ";
        let vars = php_variables_at(source, source.len());
        assert_eq!(
            vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["local", "items"]
        );
        assert_eq!(vars[1].element.as_deref(), Some("mixed"));
        let page = "<?php $orders = [new Order()]; ?>\n<div><?= $orders ?></div>";
        let vars = php_variables_at(page, page.find("<div>").unwrap());
        assert_eq!(vars[0].name, "orders");
        assert_eq!(vars[0].element.as_deref(), Some("Order"));
        let after = "<?php function first() { $private = 1; } function second() { $current = 2; ";
        let vars = php_variables_at(after, after.len());
        assert_eq!(
            vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["current"]
        );
    }

    #[test]
    fn lexical_variables_ignore_comments_strings_and_future_assignments() {
        let source = "<?php $items = ['a']; // $fake = [new Ghost()];\n $message = '$notReal = []'; $later = 3;";
        let at = source.find("$later").unwrap();
        let vars = php_variables_at(source, at);
        assert_eq!(
            vars.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["message", "items"]
        );
        assert_eq!(vars[1].element.as_deref(), Some("string"));
        assert!(php_variables_at("<p>$hidden = [1]</p>", 20).is_empty());
    }

    #[test]
    fn enclosing_names() {
        let scope = at("<?php\nnamespace App\\Http;\n\nfinal class Controller extends Base implements I\n{\n    public function index(): void\n    {\n        $f = function () use ($x) {\n            |");
        assert_eq!(scope.namespace.as_deref(), Some("App\\Http"));
        assert_eq!(scope.class_name.as_deref(), Some("Controller"));
        assert_eq!(scope.function_name, None, "inside a closure");
        let scope = at("<?php\nnamespace App { class A { function run() { | } } }");
        assert_eq!(scope.namespace.as_deref(), Some("App"));
        assert_eq!(scope.class_name.as_deref(), Some("A"));
        assert_eq!(scope.function_name.as_deref(), Some("run"));
        let scope = at("<?php\n$x = A::class; $o = new class { function f() { | } };");
        assert_eq!(scope.class_name, None);
        assert_eq!(scope.function_name.as_deref(), Some("f"));
        // Strings and comments do not open braces.
        let scope = at("<?php\nclass B { // {\n  '{'; \"}\"; /* } */\n  |");
        assert_eq!(scope.context, T::PhpClassMember);
    }
}
