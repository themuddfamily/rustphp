//! Where the caret is in a PHP file, for live templates: inline HTML, a
//! comment or PHPDoc, a string, an expression, a class member position or a
//! statement; plus the enclosing namespace, class and function for
//! `phpNamespace()`, `phpClassName()` and `phpFunctionName()`. A small lexical
//! scan (strings, comments, heredocs, `<?php … ?>` and braces) is enough and
//! never fails on incomplete code.

use crate::live::TemplateContext;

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
