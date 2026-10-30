//! Laravel Blade (`.blade.php`): a lossless lexer splitting a template into
//! HTML text, echoes (`{{ … }}`, `{!! … !!}`), comments (`{{-- … --}}`),
//! directives (`@name` with an optional `( … )` argument list), `@php …
//! @endphp` / `<?php … ?>` PHP blocks and `@verbatim` text; the block
//! structure of paired directives (`@if … @endif`, `@section … @endsection`,
//! …) for folding and diagnostics; and the view references of `@extends`,
//! `@include*`, `@each`, `@component` and `<x-component>` tags.
//!
//! The tokens cover the source without gaps; PHP inside echoes, arguments
//! and blocks is left to the PHP lexer.

#[path = "blade_directives.rs"]
mod directives;
pub use directives::{validate as validate_directives, CustomDirective};

use std::ops::Range;

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BladeKind {
    /// Template text (HTML).
    Text,
    /// `{{`, `{!!`.
    EchoOpen,
    /// `}}`, `!!}`.
    EchoClose,
    /// PHP code: an echo's expression, a `@php` block body, a `<?php … ?>`
    /// block (tags included).
    Php,
    /// `{{-- … --}}`.
    Comment,
    /// `@name` (the `@` included).
    Directive,
    /// `( … )` after a directive, parentheses included (PHP inside).
    DirectiveArgs,
    /// `@@name` / `@{{ … }}`: escaped, printed literally.
    Escaped,
}

/// A token: kind and byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BladeToken {
    pub kind: BladeKind,
    pub range: Range<usize>,
}

/// Blade's built-in directives.
pub const DIRECTIVES: &[&str] = &[
    "if",
    "elseif",
    "else",
    "endif",
    "unless",
    "endunless",
    "isset",
    "endisset",
    "empty",
    "endempty",
    "auth",
    "endauth",
    "guest",
    "endguest",
    "env",
    "endenv",
    "production",
    "endproduction",
    "hasSection",
    "hasstack",
    "sectionMissing",
    "switch",
    "case",
    "break",
    "default",
    "endswitch",
    "for",
    "endfor",
    "foreach",
    "endforeach",
    "forelse",
    "endforelse",
    "while",
    "endwhile",
    "continue",
    "include",
    "includeIf",
    "includeWhen",
    "includeUnless",
    "includeFirst",
    "each",
    "extends",
    "section",
    "endsection",
    "show",
    "stop",
    "append",
    "overwrite",
    "yield",
    "parent",
    "push",
    "endpush",
    "pushIf",
    "pushOnce",
    "endPushOnce",
    "prepend",
    "endprepend",
    "prependOnce",
    "endPrependOnce",
    "stack",
    "once",
    "endonce",
    "component",
    "endcomponent",
    "slot",
    "endslot",
    "componentFirst",
    "props",
    "aware",
    "php",
    "endphp",
    "verbatim",
    "endverbatim",
    "csrf",
    "method",
    "vite",
    "viteReactRefresh",
    "livewire",
    "livewireStyles",
    "livewireScripts",
    "can",
    "endcan",
    "cannot",
    "endcannot",
    "canany",
    "endcanany",
    "error",
    "enderror",
    "fragment",
    "endfragment",
    "session",
    "endsession",
    "context",
    "endcontext",
    "lang",
    "choice",
    "dd",
    "dump",
    "json",
    "js",
    "class",
    "style",
    "checked",
    "selected",
    "disabled",
    "readonly",
    "required",
    "inject",
    "use",
    "dateTime",
];

/// Openers and their closers; `@section('x', 'value')` with two arguments
/// and `@php(…)` are inline and open no block.
const PAIRS: &[(&str, &[&str])] = &[
    ("if", &["endif"]),
    ("unless", &["endunless"]),
    ("isset", &["endisset"]),
    ("auth", &["endauth"]),
    ("guest", &["endguest"]),
    ("env", &["endenv"]),
    ("production", &["endproduction"]),
    ("switch", &["endswitch"]),
    ("for", &["endfor"]),
    ("foreach", &["endforeach"]),
    ("forelse", &["endforelse"]),
    ("while", &["endwhile"]),
    (
        "section",
        &["endsection", "show", "stop", "append", "overwrite"],
    ),
    ("push", &["endpush"]),
    ("pushIf", &["endPushIf"]),
    ("pushOnce", &["endPushOnce"]),
    ("prepend", &["endprepend"]),
    ("prependOnce", &["endPrependOnce"]),
    ("once", &["endonce"]),
    ("component", &["endcomponent"]),
    ("slot", &["endslot"]),
    ("php", &["endphp"]),
    ("verbatim", &["endverbatim"]),
    ("can", &["endcan"]),
    ("cannot", &["endcannot"]),
    ("canany", &["endcanany"]),
    ("error", &["enderror"]),
    ("fragment", &["endfragment"]),
    ("session", &["endsession"]),
    ("context", &["endcontext"]),
    ("hasSection", &["endif"]),
    ("hasstack", &["endif"]),
    ("sectionMissing", &["endif"]),
];

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// End of the PHP-ish balanced `( … )` starting at `open` (an `(`), quotes
/// and nested parentheses respected; `None` when unterminated.
fn balanced(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    let mut quote = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = b,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

/// Whether `@name` at `at` is a directive: not preceded by a word character
/// (`user@example.com`), and a known directive or followed by `(` (a custom
/// directive).
fn directive_at(bytes: &[u8], at: usize, declared: &[CustomDirective]) -> Option<usize> {
    if at > 0 && (is_name(bytes[at - 1]) || bytes[at - 1] == b'.') {
        return None;
    }
    let start = at + 1;
    if start >= bytes.len() || !is_name_start(bytes[start]) {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && is_name(bytes[end]) {
        end += 1;
    }
    let name = std::str::from_utf8(&bytes[start..end]).ok()?;
    let custom = bytes[end..].iter().find(|b| **b != b' ').copied() == Some(b'(');
    (DIRECTIVES.contains(&name)
        || name.starts_with("end")
        || custom
        || declared.iter().any(|d| {
            d.name == name || d.end.as_deref() == Some(name) || d.branch.as_deref() == Some(name)
        }))
    .then_some(end)
}

/// Tokenizes a Blade template.
pub fn tokenize(src: &str) -> Vec<BladeToken> {
    tokenize_with(src, &[])
}

/// Lossless tokenizer with project-declared argumentless directives.
pub fn tokenize_with(src: &str, custom: &[CustomDirective]) -> Vec<BladeToken> {
    let bytes = src.as_bytes();
    let mut out: Vec<BladeToken> = Vec::new();
    let mut text_start = 0;
    let mut i = 0;
    let push = |out: &mut Vec<BladeToken>, kind: BladeKind, range: Range<usize>| {
        if range.start < range.end {
            out.push(BladeToken { kind, range });
        }
    };
    let flush = |out: &mut Vec<BladeToken>, from: usize, to: usize| {
        if from < to {
            out.push(BladeToken {
                kind: BladeKind::Text,
                range: from..to,
            });
        }
    };
    while i < bytes.len() {
        let rest = &bytes[i..];
        // `{{-- comment --}}`.
        if rest.starts_with(b"{{--") {
            flush(&mut out, text_start, i);
            let end = find(bytes, i + 4, b"--}}").map_or(bytes.len(), |e| e + 4);
            push(&mut out, BladeKind::Comment, i..end);
            i = end;
            text_start = i;
            continue;
        }
        // `@{{ … }}` and `@@directive`: escaped.
        if rest.starts_with(b"@{{") {
            flush(&mut out, text_start, i);
            let end = find(bytes, i + 3, b"}}").map_or(bytes.len(), |e| e + 2);
            push(&mut out, BladeKind::Escaped, i..end);
            i = end;
            text_start = i;
            continue;
        }
        if rest.starts_with(b"@@") && rest.get(2).is_some_and(|b| is_name_start(*b)) {
            flush(&mut out, text_start, i);
            let mut end = i + 2;
            while end < bytes.len() && is_name(bytes[end]) {
                end += 1;
            }
            push(&mut out, BladeKind::Escaped, i..end);
            i = end;
            text_start = i;
            continue;
        }
        // Echoes.
        let echo = if rest.starts_with(b"{!!") {
            Some((3, b"!!}".as_slice()))
        } else if rest.starts_with(b"{{") {
            Some((2, b"}}".as_slice()))
        } else {
            None
        };
        if let Some((open, close)) = echo {
            flush(&mut out, text_start, i);
            push(&mut out, BladeKind::EchoOpen, i..i + open);
            match find(bytes, i + open, close) {
                Some(e) => {
                    push(&mut out, BladeKind::Php, i + open..e);
                    push(&mut out, BladeKind::EchoClose, e..e + close.len());
                    i = e + close.len();
                }
                None => {
                    push(&mut out, BladeKind::Php, i + open..bytes.len());
                    i = bytes.len();
                }
            }
            text_start = i;
            continue;
        }
        // `<?php … ?>`.
        if rest.starts_with(b"<?php") || rest.starts_with(b"<?=") {
            flush(&mut out, text_start, i);
            let end = find(bytes, i + 2, b"?>").map_or(bytes.len(), |e| e + 2);
            push(&mut out, BladeKind::Php, i..end);
            i = end;
            text_start = i;
            continue;
        }
        if bytes[i] == b'@' {
            if let Some(name_end) = directive_at(bytes, i, custom) {
                flush(&mut out, text_start, i);
                let name = &src[i + 1..name_end];
                push(&mut out, BladeKind::Directive, i..name_end);
                i = name_end;
                // Arguments, possibly after spaces (`@if ($x)`).
                let mut j = i;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                let mut had_args = false;
                if j < bytes.len() && bytes[j] == b'(' {
                    let end = balanced(bytes, j).unwrap_or_else(|| {
                        // Unterminated: to the end of the line.
                        bytes[j..]
                            .iter()
                            .position(|b| *b == b'\n')
                            .map_or(bytes.len(), |p| j + p)
                    });
                    if j > i {
                        push(&mut out, BladeKind::Text, i..j);
                    }
                    push(&mut out, BladeKind::DirectiveArgs, j..end);
                    i = end;
                    had_args = true;
                }
                // `@php … @endphp` (without arguments) and `@verbatim`.
                if name == "php" && !had_args {
                    let end = find(bytes, i, b"@endphp").unwrap_or(bytes.len());
                    push(&mut out, BladeKind::Php, i..end);
                    i = end;
                } else if name == "verbatim" {
                    let end = find(bytes, i, b"@endverbatim").unwrap_or(bytes.len());
                    push(&mut out, BladeKind::Text, i..end);
                    i = end;
                }
                text_start = i;
                continue;
            }
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    flush(&mut out, text_start, bytes.len());
    out
}

/// A paired directive block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BladeBlock {
    /// The opening directive's name (`foreach`).
    pub name: String,
    /// The opening directive token's range.
    pub open: Range<usize>,
    /// The closing directive's range (`None` when unclosed).
    pub close: Option<Range<usize>>,
}

/// A structural problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BladeProblem {
    pub range: Range<usize>,
    pub message: String,
}

/// Paired blocks (outer first, by opening offset) and unbalanced
/// directives.
pub fn blocks(src: &str, tokens: &[BladeToken]) -> (Vec<BladeBlock>, Vec<BladeProblem>) {
    blocks_with(src, tokens, &[])
}

pub fn blocks_with(
    src: &str,
    tokens: &[BladeToken],
    custom: &[CustomDirective],
) -> (Vec<BladeBlock>, Vec<BladeProblem>) {
    let mut stack: Vec<BladeBlock> = Vec::new();
    let mut done: Vec<BladeBlock> = Vec::new();
    let mut problems = Vec::new();
    for (index, t) in tokens.iter().enumerate() {
        if t.kind != BladeKind::Directive {
            continue;
        }
        let name = &src[t.range.start + 1..t.range.end];
        let args = tokens
            .get(index + 1)
            .filter(|n| n.kind == BladeKind::DirectiveArgs)
            .or_else(|| {
                tokens.get(index + 2).filter(|n| {
                    n.kind == BladeKind::DirectiveArgs
                        && tokens[index + 1].kind == BladeKind::Text
                        && src[tokens[index + 1].range.clone()].trim().is_empty()
                })
            })
            .map(|a| &src[a.range.clone()]);
        let inline = match name {
            // `@section('title', 'Home')`: a value, no block.
            "section" | "push" | "prepend" | "slot" => {
                args.is_some_and(|a| top_level_commas(a) > 0)
            }
            "php" => args.is_some(),
            _ => false,
        };
        if !inline
            && (PAIRS.iter().any(|(open, _)| *open == name)
                || custom
                    .iter()
                    .any(|directive| directive.name == name && directive.end.is_some()))
        {
            stack.push(BladeBlock {
                name: name.to_string(),
                open: t.range.clone(),
                close: None,
            });
            continue;
        }
        // `@empty` closes nothing inside `@forelse` (a branch) but opens a
        // block of its own elsewhere (`@empty($x) … @endempty`).
        if name == "empty" && !stack.last().is_some_and(|b| b.name == "forelse") {
            stack.push(BladeBlock {
                name: name.to_string(),
                open: t.range.clone(),
                close: None,
            });
            continue;
        }
        if let Some(directive) = custom.iter().find(|d| d.branch.as_deref() == Some(name)) {
            if !stack
                .last()
                .is_some_and(|block| block.name == directive.name)
            {
                problems.push(BladeProblem {
                    range: t.range.clone(),
                    message: format!("@{name} has no matching @{}", directive.name),
                });
            }
            continue;
        }
        let closes = |b: &BladeBlock| {
            PAIRS
                .iter()
                .find(|(open, _)| *open == b.name)
                .map(|(_, closers)| closers.contains(&name))
                .unwrap_or(name == "endempty" && b.name == "empty")
                || custom.iter().any(|directive| {
                    directive.name == b.name && directive.end.as_deref() == Some(name)
                })
        };
        let is_closer = PAIRS.iter().any(|(_, c)| c.contains(&name))
            || name == "endempty"
            || custom
                .iter()
                .any(|directive| directive.end.as_deref() == Some(name));
        if !is_closer {
            continue;
        }
        match stack.iter().rposition(closes) {
            Some(pos) => {
                // Blocks opened after the matching one are unclosed.
                while stack.len() > pos + 1 {
                    let b = stack.pop().unwrap_or_else(|| unreachable!());
                    problems.push(BladeProblem {
                        range: b.open.clone(),
                        message: format!("@{} is not closed", b.name),
                    });
                    done.push(b);
                }
                let mut b = stack.pop().unwrap_or_else(|| unreachable!());
                b.close = Some(t.range.clone());
                done.push(b);
            }
            // `@show`/`@stop` and `@endif` after `@hasSection` are only
            // closers; a stray one is an error.
            None => problems.push(BladeProblem {
                range: t.range.clone(),
                message: format!("@{name} without an opening directive"),
            }),
        }
    }
    for b in stack {
        problems.push(BladeProblem {
            range: b.open.clone(),
            message: format!("@{} is not closed", b.name),
        });
        done.push(b);
    }
    done.sort_by_key(|b| b.open.start);
    (done, problems)
}

fn top_level_commas(args: &str) -> usize {
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut count = 0;
    let bytes = args.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = b,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b',' if depth == 1 => count += 1,
                _ => {}
            }
        }
        i += 1;
    }
    count
}

/// A reference to another view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewReference {
    /// Dotted view name (`layouts.app`, `components.alert`).
    pub name: String,
    /// The name's range in the source (inside the quotes, or the tag name).
    pub range: Range<usize>,
}

/// The views referenced by `@extends`, `@include*`, `@each`, `@component`,
/// `@livewire` excluded, and `<x-name>` component tags
/// (`components.name`).
pub fn view_references(src: &str, tokens: &[BladeToken]) -> Vec<ViewReference> {
    let mut out = Vec::new();
    for (index, t) in tokens.iter().enumerate() {
        match t.kind {
            BladeKind::Directive => {
                let name = &src[t.range.start + 1..t.range.end];
                let takes_view = matches!(
                    name,
                    "extends"
                        | "include"
                        | "includeIf"
                        | "includeWhen"
                        | "includeUnless"
                        | "includeFirst"
                        | "each"
                        | "component"
                        | "componentFirst"
                );
                if !takes_view {
                    continue;
                }
                let Some(args) = tokens[index + 1..]
                    .iter()
                    .take(2)
                    .find(|n| n.kind == BladeKind::DirectiveArgs)
                else {
                    continue;
                };
                // includeWhen/Unless: the view is the second argument;
                // includeFirst: every string of the (first) array.
                let wanted = if matches!(name, "includeWhen" | "includeUnless") {
                    1
                } else {
                    0
                };
                let strings = string_literals(src, args.range.clone())
                    .into_iter()
                    .filter(|(_, _, argument)| *argument == wanted);
                let picked: Vec<(String, Range<usize>, usize)> =
                    if matches!(name, "includeFirst" | "componentFirst") {
                        strings.collect()
                    } else {
                        strings.take(1).collect()
                    };
                for (name, range, _) in picked {
                    out.push(ViewReference { name, range });
                }
            }
            BladeKind::Text => {
                let text = &src[t.range.clone()];
                let mut from = 0;
                while let Some(p) = text[from..].find("<x-") {
                    let start = from + p + 3;
                    let end = text[start..]
                        .find(|c: char| {
                            !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_'))
                        })
                        .map_or(text.len(), |e| start + e);
                    let tag = &text[start..end];
                    if !tag.is_empty() && !tag.starts_with("slot") && !tag.contains("::") {
                        out.push(ViewReference {
                            name: format!("components.{tag}"),
                            range: t.range.start + start..t.range.start + end,
                        });
                    }
                    from = end.max(start);
                }
            }
            _ => {}
        }
    }
    out
}

/// The string literals (unquoted) in `range` with their inner ranges and
/// the index of the top-level argument they are in.
fn string_literals(src: &str, range: Range<usize>) -> Vec<(String, Range<usize>, usize)> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = range.start;
    let mut depth = 0i32;
    let mut argument = 0;
    while i < range.end {
        let b = bytes[i];
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 1 => argument += 1,
            b'\'' | b'"' => {
                let start = i + 1;
                let mut j = start;
                while j < range.end && bytes[j] != b {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let end = j.min(range.end);
                out.push((src[start..end].to_string(), start..end, argument));
                i = j + 1;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The view file of a dotted view name: `<views>/a/b.blade.php` (also
/// `.php`), `None` for namespaced views (`package::view`).
pub fn view_path(views_dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    if name.contains("::") || name.is_empty() {
        return None;
    }
    let rel = name.replace('.', "/");
    let blade = views_dir.join(format!("{rel}.blade.php"));
    if blade.is_file() {
        return Some(blade);
    }
    let plain = views_dir.join(format!("{rel}.php"));
    if plain.is_file() {
        return Some(plain);
    }
    let index = views_dir.join(&rel).join("index.blade.php");
    index.is_file().then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "@extends('layouts.app')\n\n@section('title', 'Home')\n\n@section('content')\n    <h1 class=\"{{ $class }}\">{{ $title }}</h1>\n    @foreach ($users as $user)\n        <p>{!! $user->name !!} {{-- note --}}</p>\n        @if($user->admin)\n            <x-alert type=\"info\" />\n        @endif\n    @endforeach\n    @include('partials.footer', ['year' => 2026])\n    mail me at user@example.com, @@media and @{{ raw }}\n    @php\n        $x = 1;\n    @endphp\n@endsection\n";

    fn kinds(src: &str) -> Vec<(BladeKind, &str)> {
        tokenize(src)
            .into_iter()
            .map(|t| (t.kind, &src[t.range]))
            .collect()
    }

    #[test]
    fn lexes_losslessly() {
        let tokens = tokenize(SAMPLE);
        let mut end = 0;
        for t in &tokens {
            assert_eq!(t.range.start, end, "{t:?}");
            end = t.range.end;
        }
        assert_eq!(end, SAMPLE.len());
        let k = kinds(SAMPLE);
        assert!(k.contains(&(BladeKind::Directive, "@extends")));
        assert!(k.contains(&(BladeKind::DirectiveArgs, "('layouts.app')")));
        assert!(k.contains(&(BladeKind::DirectiveArgs, "($users as $user)")));
        assert!(k.contains(&(BladeKind::DirectiveArgs, "($user->admin)")));
        assert!(k.contains(&(BladeKind::EchoOpen, "{!!")));
        assert!(k.contains(&(BladeKind::Php, " $user->name ")));
        assert!(k.contains(&(BladeKind::Comment, "{{-- note --}}")));
        assert!(k.contains(&(BladeKind::Escaped, "@@media")));
        assert!(k.contains(&(BladeKind::Escaped, "@{{ raw }}")));
        assert!(k.contains(&(BladeKind::Php, "\n        $x = 1;\n    ")));
        // An e-mail address is text.
        assert!(!k.iter().any(|(_, t)| *t == "@example"));
        for junk in [
            "{{",
            "@if(",
            "{!! x",
            "@php",
            "{{--",
            "@",
            "@@",
            "<?php echo 1",
        ] {
            let t = tokenize(junk);
            assert_eq!(t.last().map_or(0, |t| t.range.end), junk.len(), "{junk}");
        }
    }

    #[test]
    fn pairs_blocks_and_reports_problems() {
        let tokens = tokenize(SAMPLE);
        let (blocks, problems) = blocks(SAMPLE, &tokens);
        assert!(problems.is_empty(), "{problems:?}");
        let names: Vec<&str> = blocks.iter().map(|b| b.name.as_str()).collect();
        // The inline `@section('title', 'Home')` opens no block.
        assert_eq!(names, ["section", "foreach", "if", "php"]);
        assert!(blocks.iter().all(|b| b.close.is_some()));
        let src = "@if($a)\n@foreach($x as $y)\n@endif\n@endwhile\n@forelse($a as $b)\n@empty\n@endforelse\n";
        let (blocks, problems) = super::blocks(src, &tokenize(src));
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "@foreach is not closed",
                "@endwhile without an opening directive"
            ]
        );
        assert!(blocks
            .iter()
            .any(|b| b.name == "forelse" && b.close.is_some()));
    }

    #[test]
    fn finds_view_references() {
        let tokens = tokenize(SAMPLE);
        let refs = view_references(SAMPLE, &tokens);
        let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["layouts.app", "components.alert", "partials.footer"]
        );
        assert_eq!(&SAMPLE[refs[0].range.clone()], "layouts.app");
        assert_eq!(&SAMPLE[refs[1].range.clone()], "alert");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("layouts")).unwrap();
        std::fs::write(dir.path().join("layouts/app.blade.php"), "").unwrap();
        assert_eq!(
            view_path(dir.path(), "layouts.app"),
            Some(dir.path().join("layouts/app.blade.php"))
        );
        assert_eq!(view_path(dir.path(), "mail::message"), None);
        assert_eq!(view_path(dir.path(), "missing"), None);
        let src = "@includeWhen($user->is('admin'), 'admin.menu')";
        let refs = view_references(src, &tokenize(src));
        assert_eq!(
            refs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["admin.menu"]
        );
    }
}

#[path = "blade_php.rs"]
pub mod php;

#[cfg(test)]
mod configured_tests {
    use super::*;
    #[test]
    fn argumentless_blocks_branches_and_escaped_text_are_lossless() {
        let custom = vec![CustomDirective {
            name: "approved".into(),
            end: Some("done".into()),
            branch: Some("otherwise".into()),
            conditional: true,
            ..Default::default()
        }];
        let text =
            "@@approved @verbatim @approved @endverbatim @approved\nbody\n@otherwise\nother\n@done";
        let tokens = tokenize_with(text, &custom);
        assert_eq!(
            tokens
                .iter()
                .map(|t| &text[t.range.clone()])
                .collect::<String>(),
            text
        );
        let (blocks, problems) = blocks_with(text, &tokens, &custom);
        assert!(problems.is_empty());
        assert_eq!(blocks.iter().filter(|b| b.name == "approved").count(), 1);
        assert!(blocks
            .iter()
            .find(|b| b.name == "approved")
            .unwrap()
            .close
            .is_some());
        let text = "@otherwise @done";
        assert_eq!(
            blocks_with(text, &tokenize_with(text, &custom), &custom)
                .1
                .len(),
            2
        );
    }
}
