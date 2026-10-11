//! Token-based Python highlighter with light context heuristics.

use rustc_hash::FxHashSet;
use rustpy_core::{TextRange, TextSize};
use rustpy_syntax::lexer::{tokenize, Token};
use rustpy_syntax::SyntaxKind::*;

use crate::{HighlightTag, Span};

static BUILTINS: &[&str] = &[
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "copyright",
    "credits",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "exit",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "quit",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
    "__import__",
    "__build_class__",
    "__debug__",
    "NotImplemented",
    "Ellipsis",
    "BaseException",
    "BaseExceptionGroup",
    "Exception",
    "ExceptionGroup",
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "EncodingWarning",
    "EnvironmentError",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "NotADirectoryError",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "PythonFinalizationError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "ZeroDivisionError",
];

fn builtins() -> &'static FxHashSet<&'static str> {
    static SET: std::sync::OnceLock<FxHashSet<&'static str>> = std::sync::OnceLock::new();
    SET.get_or_init(|| BUILTINS.iter().copied().collect())
}

/// Highlights Python source. Spans are sorted, non-overlapping and cover
/// only non-default text (whitespace and plain identifiers are omitted).
pub fn highlight_python(src: &str) -> Vec<Span> {
    let (tokens, _) = tokenize(src);
    highlight_tokens(src, &tokens)
}

pub fn highlight_tokens(src: &str, tokens: &[Token]) -> Vec<Span> {
    let mut out = Vec::with_capacity(tokens.len());
    let text = |t: &Token| &src[t.range];
    // Significant (non-trivia) token indices for context lookups.
    let sig: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.kind.is_trivia())
        .map(|(i, _)| i)
        .collect();
    let mut nesting = 0usize;
    let mut line_start = true; // next significant token starts a logical line
    let mut after_def_colon_line = false; // previous logical line ended a def/class header
    let mut prev_line_was_header = false;
    let mut in_decorator = false;
    // Mirrors the lexer's f-string modes so replacement-field braces can be
    // told apart from dict/set braces inside the expression.
    let mut frames: Vec<Frame> = Vec::new();
    let mut sig_pos = 0usize;

    for (i, tok) in tokens.iter().enumerate() {
        let kind = tok.kind;
        if kind.is_trivia() {
            if kind == COMMENT {
                let t = text(tok);
                let tag = if is_todo_comment(t) {
                    HighlightTag::TodoComment
                } else {
                    HighlightTag::Comment
                };
                out.push(Span {
                    range: tok.range,
                    tag,
                });
            }
            continue;
        }
        let prev_sig = sig_pos.checked_sub(1).map(|p| tokens[sig[p]]);
        let next_sig = sig.get(sig_pos + 1).map(|&j| tokens[j]);
        let next2_sig = sig.get(sig_pos + 2).map(|&j| tokens[j]);
        sig_pos += 1;
        let starts_line = line_start;
        if kind != NEWLINE && kind != INDENT && kind != DEDENT {
            line_start = false;
        }
        let tag = match kind {
            NEWLINE => {
                line_start = true;
                in_decorator = false;
                after_def_colon_line = prev_line_was_header;
                prev_line_was_header = false;
                continue;
            }
            INDENT | DEDENT => continue,
            DEF_KW | CLASS_KW => {
                prev_line_was_header = true;
                HighlightTag::Keyword
            }
            k if k.is_keyword() => HighlightTag::Keyword,
            IDENT => {
                let t = text(tok);
                let after_dot = prev_sig.is_some_and(|p| p.kind == DOT);
                if prev_sig.is_some_and(|p| p.kind == DEF_KW) {
                    HighlightTag::FunctionDefinition
                } else if prev_sig.is_some_and(|p| p.kind == CLASS_KW) {
                    HighlightTag::ClassDefinition
                } else if in_decorator {
                    HighlightTag::Decorator
                } else if starts_line
                    && is_soft_keyword_use(
                        t,
                        next_sig,
                        next2_sig,
                        line_ends_with_colon(tokens, &sig, sig_pos),
                    )
                {
                    HighlightTag::SoftKeyword
                } else if !after_dot && (t == "self" || t == "cls") {
                    HighlightTag::SelfParameter
                } else if t.len() > 4 && t.starts_with("__") && t.ends_with("__") {
                    HighlightTag::Dunder
                } else if nesting > 0
                    && next_sig.is_some_and(|n| n.kind == EQ)
                    && prev_sig.is_some_and(|p| matches!(p.kind, L_PAREN | COMMA))
                {
                    HighlightTag::KeywordArgument
                } else if !after_dot && builtins().contains(t) {
                    HighlightTag::Builtin
                } else if next_sig.is_some_and(|n| n.kind == L_PAREN) {
                    HighlightTag::FunctionCall
                } else {
                    continue;
                }
            }
            INT_NUMBER | FLOAT_NUMBER | COMPLEX_NUMBER => HighlightTag::Number,
            STRING => {
                let t = text(tok);
                let is_bytes = t
                    .bytes()
                    .take_while(|b| b.is_ascii_alphabetic())
                    .any(|b| b == b'b' || b == b'B');
                if is_bytes {
                    HighlightTag::Bytes
                } else if starts_line
                    && (after_def_colon_line || sig_pos == 1 || starts_module_docstring(prev_sig))
                    && next_sig.is_some_and(|n| n.kind == NEWLINE)
                {
                    HighlightTag::Docstring
                } else {
                    push_string_with_escapes(&mut out, tok.range, t);
                    continue;
                }
            }
            FSTRING_START | TSTRING_START => {
                frames.push(Frame::FString);
                HighlightTag::FString
            }
            FSTRING_END | TSTRING_END => {
                frames.pop();
                HighlightTag::FString
            }
            FSTRING_MIDDLE | TSTRING_MIDDLE => {
                push_string_with_escapes(&mut out, tok.range, text(tok));
                continue;
            }
            L_BRACE if matches!(frames.last(), Some(Frame::FString)) => {
                frames.push(Frame::Expr(0));
                HighlightTag::FStringBrace
            }
            R_BRACE if matches!(frames.last(), Some(Frame::Expr(0))) => {
                frames.pop();
                HighlightTag::FStringBrace
            }
            L_BRACE if matches!(frames.last(), Some(Frame::Expr(_))) => {
                if let Some(Frame::Expr(d)) = frames.last_mut() {
                    *d += 1;
                }
                nesting += 1;
                HighlightTag::Brace
            }
            R_BRACE if matches!(frames.last(), Some(Frame::Expr(_))) => {
                if let Some(Frame::Expr(d)) = frames.last_mut() {
                    *d -= 1;
                }
                nesting = nesting.saturating_sub(1);
                HighlightTag::Brace
            }
            AT if starts_line => {
                in_decorator = true;
                HighlightTag::Decorator
            }
            L_PAREN => {
                nesting += 1;
                HighlightTag::Parenthesis
            }
            L_BRACK => {
                nesting += 1;
                HighlightTag::Bracket
            }
            L_BRACE => {
                nesting += 1;
                HighlightTag::Brace
            }
            R_PAREN => {
                nesting = nesting.saturating_sub(1);
                if in_decorator {
                    in_decorator = false;
                }
                HighlightTag::Parenthesis
            }
            R_BRACK => {
                nesting = nesting.saturating_sub(1);
                HighlightTag::Bracket
            }
            R_BRACE => {
                nesting = nesting.saturating_sub(1);
                HighlightTag::Brace
            }
            COMMA => HighlightTag::Comma,
            DOT => HighlightTag::Dot,
            ERROR_TOKEN => HighlightTag::Error,
            COLON | SEMICOLON => HighlightTag::Punctuation,
            _ => HighlightTag::Operator,
        };
        if kind == DOT && in_decorator {
            out.push(Span {
                range: tok.range,
                tag: HighlightTag::Decorator,
            });
            continue;
        }
        let _ = i;
        out.push(Span {
            range: tok.range,
            tag,
        });
    }
    out
}

#[derive(Copy, Clone, Debug)]
enum Frame {
    /// Inside the literal part of an f/t-string.
    FString,
    /// Inside a replacement field; counts nested dict/set braces.
    Expr(usize),
}

/// Does the logical line containing significant token `sig_pos` end with `:`?
fn line_ends_with_colon(tokens: &[Token], sig: &[usize], sig_pos: usize) -> bool {
    let mut last = None;
    for &j in &sig[sig_pos..] {
        let k = tokens[j].kind;
        if k == NEWLINE {
            break;
        }
        last = Some(k);
    }
    last == Some(COLON)
}

fn starts_module_docstring(prev: Option<Token>) -> bool {
    prev.is_none()
}

fn is_todo_comment(text: &str) -> bool {
    // As a word only: `debug`, `Mastodon` or `HackerNews` are not TODOs.
    crate::common::is_todo_comment(text)
}

fn is_soft_keyword_use(
    t: &str,
    next: Option<Token>,
    next2: Option<Token>,
    ends_with_colon: bool,
) -> bool {
    match t {
        "match" | "case" => {
            ends_with_colon
                && next.is_some_and(|n| {
                    !matches!(
                        n.kind,
                        EQ | DOT | NEWLINE | COMMA | COLON | PLUS_EQ | MINUS_EQ
                    )
                })
        }
        "type" => {
            next.is_some_and(|n| n.kind == IDENT)
                && next2.is_some_and(|n| matches!(n.kind, EQ | L_BRACK))
        }
        _ => false,
    }
}

fn push_string_with_escapes(out: &mut Vec<Span>, range: TextRange, text: &str) {
    let base = u32::from(range.start());
    let raw = text
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic())
        .any(|b| b == b'r' || b == b'R');
    if raw || !text.contains('\\') {
        out.push(Span {
            range,
            tag: HighlightTag::String,
        });
        return;
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut seg_start = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let esc_len = match bytes[i + 1] {
                b'x' => 4,
                b'u' => 6,
                b'U' => 10,
                b'N' => bytes[i + 1..]
                    .iter()
                    .position(|&b| b == b'}')
                    .map(|p| p + 2)
                    .unwrap_or(2),
                b'0'..=b'7' => {
                    let mut n = 2;
                    while n < 4 && i + n < bytes.len() && (b'0'..=b'7').contains(&bytes[i + n]) {
                        n += 1;
                    }
                    n
                }
                _ => 2,
            }
            .min(bytes.len() - i);
            if seg_start < i {
                out.push(Span {
                    range: TextRange::new(
                        TextSize::new(base + seg_start as u32),
                        TextSize::new(base + i as u32),
                    ),
                    tag: HighlightTag::String,
                });
            }
            out.push(Span {
                range: TextRange::new(
                    TextSize::new(base + i as u32),
                    TextSize::new(base + (i + esc_len) as u32),
                ),
                tag: HighlightTag::EscapeSequence,
            });
            i += esc_len;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    if seg_start < bytes.len() {
        out.push(Span {
            range: TextRange::new(
                TextSize::new(base + seg_start as u32),
                TextSize::new(base + bytes.len() as u32),
            ),
            tag: HighlightTag::String,
        });
    }
}

/// Convenience for tests and tools: the tag covering `offset`, if any.
pub fn tag_at(spans: &[Span], offset: TextSize) -> Option<HighlightTag> {
    spans
        .iter()
        .find(|s| s.range.contains(offset))
        .map(|s| s.tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(src: &str) -> Vec<(String, HighlightTag)> {
        highlight_python(src)
            .into_iter()
            .map(|s| (src[s.range].to_string(), s.tag))
            .collect()
    }

    #[test]
    fn basic_tags() {
        let t =
            tags("@dec.o\ndef f(self, x=1):\n    \"\"\"doc\"\"\"\n    return len(x)  # TODO x\n");
        assert!(t.contains(&("@".into(), HighlightTag::Decorator)));
        assert!(t.contains(&("dec".into(), HighlightTag::Decorator)));
        assert!(t.contains(&("f".into(), HighlightTag::FunctionDefinition)));
        assert!(t.contains(&("self".into(), HighlightTag::SelfParameter)));
        assert!(t.contains(&("\"\"\"doc\"\"\"".into(), HighlightTag::Docstring)));
        assert!(t.contains(&("len".into(), HighlightTag::Builtin)));
        assert!(t.contains(&("# TODO x".into(), HighlightTag::TodoComment)));
    }

    #[test]
    fn keyword_args_and_calls() {
        let t = tags("g(a, key=1)\nkey = 2\n");
        assert!(t.contains(&("g".into(), HighlightTag::FunctionCall)));
        assert!(t.contains(&("key".into(), HighlightTag::KeywordArgument)));
        assert_eq!(t.iter().filter(|(s, _)| s == "key").count(), 1);
    }

    #[test]
    fn fstring_and_escapes() {
        let t = tags("f'a{x}\\n'\n");
        assert!(t.contains(&("f'".into(), HighlightTag::FString)));
        assert!(t.contains(&("{".into(), HighlightTag::FStringBrace)));
        assert!(t.contains(&("\\n".into(), HighlightTag::EscapeSequence)));
        let t = tags("f'{ {1: 2}[1] }'\n");
        assert_eq!(
            t.iter()
                .filter(|(_, k)| *k == HighlightTag::FStringBrace)
                .count(),
            2
        );
        assert_eq!(
            t.iter().filter(|(_, k)| *k == HighlightTag::Brace).count(),
            2
        );
    }

    #[test]
    fn soft_keywords() {
        let t = tags("match x:\n    case 1:\n        pass\nmatch = 3\ntype X = int\n");
        assert!(t.contains(&("match".into(), HighlightTag::SoftKeyword)));
        assert!(t.contains(&("case".into(), HighlightTag::SoftKeyword)));
        assert!(t.contains(&("type".into(), HighlightTag::SoftKeyword)));
        assert_eq!(
            t.iter()
                .filter(|(s, k)| s == "match" && *k == HighlightTag::SoftKeyword)
                .count(),
            1
        );
    }
}
