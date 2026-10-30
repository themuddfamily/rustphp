//! Source-mapped, analysis-only PHP projection of Blade. Host bytes and the
//! Blade CST are never changed. Generated delimiters have no source location.
use super::BladeKind;
use rustphp_core::{CancellationToken, TextRange, TextSize};

#[derive(Clone, Debug)]
pub struct Segment {
    pub host: TextRange,
    pub php: TextRange,
}
/// A raw quoted Blade service name and its analysis-only `$name` token.
/// This logical mapping is not a copied edit: Rename must strip `$` explicitly.
#[derive(Clone, Debug)]
pub struct ServiceBinding {
    pub host: TextRange,
    pub php: TextRange,
}

#[derive(Clone, Debug)]
pub struct Projection {
    pub text: String,
    pub segments: Vec<Segment>,
    pub service_bindings: Vec<ServiceBinding>,
    pub unproven_service_bindings: bool,
}
fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
}
impl Projection {
    fn generated(&mut self, text: &str) {
        self.text.push_str(text);
    }
    fn copy(&mut self, source: &str, start: usize, end: usize) {
        if start > end {
            return;
        }
        let at = self.text.len();
        self.text.push_str(&source[start..end]);
        self.segments.push(Segment {
            host: range(start, end),
            php: range(at, self.text.len()),
        });
    }
    // Import/service metadata can change delimiters while retaining literal
    // identifier bytes. Map only those proven identical words, never wrappers
    // or escape sequences; namespace-spanning edits still refuse explicitly.
    fn words_from(&mut self, source: &str, host: TextRange, php: TextRange) {
        fn words(text: &str) -> Vec<(usize, usize, &str)> {
            let mut out = Vec::new();
            let mut start = None;
            for (at, c) in text.char_indices() {
                if c.is_alphanumeric() || c == '_' || !c.is_ascii() {
                    start.get_or_insert(at);
                } else if let Some(from) = start.take() {
                    out.push((from, at, &text[from..at]));
                }
            }
            if let Some(from) = start {
                out.push((from, text.len(), &text[from..]));
            }
            out
        }
        let target = words(&self.text[php]);
        let mut next = 0;
        for (start, end, word) in words(&source[host]) {
            if let Some(found) = target[next..]
                .iter()
                .position(|(_, _, candidate)| *candidate == word)
                .map(|i| i + next)
            {
                let (a, b, _) = target[found];
                self.segments.push(Segment {
                    host: TextRange::new(
                        host.start() + TextSize::new(start as u32),
                        host.start() + TextSize::new(end as u32),
                    ),
                    php: TextRange::new(
                        php.start() + TextSize::new(a as u32),
                        php.start() + TextSize::new(b as u32),
                    ),
                });
                next = found + 1;
            }
        }
    }
    pub fn host_to_php(&self, offset: TextSize) -> Option<TextSize> {
        if let Some(binding) = self
            .service_bindings
            .iter()
            .rev()
            .find(|binding| binding.host.contains_inclusive(offset))
        {
            return Some(binding.php.start() + TextSize::new(1) + (offset - binding.host.start()));
        }
        self.segments
            .iter()
            .find(|s| s.host.contains_inclusive(offset))
            .map(|s| s.php.start() + (offset - s.host.start()))
    }
    pub fn php_to_host(&self, offset: TextSize) -> Option<TextSize> {
        if let Some(binding) = self
            .service_bindings
            .iter()
            .find(|binding| binding.php.contains_inclusive(offset))
        {
            let delta = u32::from(offset - binding.php.start())
                .saturating_sub(1)
                .min(u32::from(binding.host.len()));
            return Some(binding.host.start() + TextSize::new(delta));
        }
        self.segments
            .iter()
            .find(|s| s.php.contains_inclusive(offset))
            .map(|s| s.host.start() + (offset - s.php.start()))
    }
    pub fn service_binding(&self, php: TextRange) -> Option<&ServiceBinding> {
        self.service_bindings
            .iter()
            .find(|binding| binding.php == php)
    }
    /// Only contiguous copied bytes may be edited or reported. Crossing a
    /// generated delimiter/another fragment is always rejected.
    pub fn host_range(&self, php: TextRange) -> Option<TextRange> {
        self.segments
            .iter()
            .find(|s| s.php.contains_range(php))
            .map(|s| {
                TextRange::new(
                    s.host.start() + (php.start() - s.php.start()),
                    s.host.start() + (php.end() - s.php.start()),
                )
            })
    }
    pub fn php_range(&self, host: TextRange) -> Option<TextRange> {
        self.segments
            .iter()
            .find(|s| s.host.contains_range(host))
            .map(|s| {
                TextRange::new(
                    s.php.start() + (host.start() - s.host.start()),
                    s.php.start() + (host.end() - s.host.start()),
                )
            })
    }
}
fn annotated_variable(comment: &str) -> Option<&str> {
    crate::php::phpdoc::scopes(comment)
        .into_iter()
        .find(|scope| scope.kind == crate::php::phpdoc::ScopeKind::Variable)
        .map(|scope| &comment[scope.range])
}
fn arguments(text: &str) -> Vec<&str> {
    use crate::php::PhpTokenKind as K;
    let code = format!("<?php {text}");
    let (tokens, _) = crate::php::tokenize(&code);
    let mut start = 0;
    let mut depth = 0usize;
    let mut out = Vec::new();
    for token in tokens {
        match token.kind {
            K::LParen | K::LBracket | K::LBrace => depth += 1,
            K::RParen | K::RBracket | K::RBrace => depth = depth.saturating_sub(1),
            K::Comma if depth == 0 => {
                let at = usize::from(token.range.start()).saturating_sub(6);
                out.push(text[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}
fn literal(text: &str) -> Option<String> {
    let quote = text.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || text.len() < 2 || text.as_bytes().last() != Some(&quote) {
        return None;
    }
    let mut out = String::new();
    let mut chars = text[1..text.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c == '$' && quote == b'"' || c as u32 == u32::from(quote) {
            return None;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let next = chars.next()?;
        if next == '\\' || next as u32 == u32::from(quote) {
            out.push(next);
        } else if quote == b'"'
            && matches!(
                next,
                'n' | 'r' | 't' | 'v' | 'e' | 'f' | 'x' | 'u' | '0'..='7'
            )
        {
            return None;
        } else {
            out.push('\\');
            out.push(next);
        }
    }
    Some(out)
}
fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text.chars().enumerate().all(|(i, c)| {
            c == '_' || c.is_alphabetic() || !c.is_ascii() || i > 0 && c.is_ascii_digit()
        })
}
fn import_statement(inner: &str) -> Option<String> {
    let args = arguments(inner);
    if args.len() > 2 {
        return None;
    }
    let imported = literal(args[0]).unwrap_or_else(|| args[0].into());
    if imported.is_empty()
        || !imported.chars().all(|c| {
            c.is_alphanumeric()
                || !c.is_ascii()
                || matches!(c, '_' | '\\' | '{' | '}' | ',' | ' ' | '\t')
        })
    {
        return None;
    }
    let alias = if args.len() == 2 {
        let alias = literal(args[1])?;
        if !identifier(&alias) {
            return None;
        }
        format!(" as {alias}")
    } else {
        String::new()
    };
    let statement = format!("use {imported}{alias};\n");
    let parsed = crate::php::parse(&format!("<?php {statement}"));
    if !parsed.errors().is_empty()
        || parsed
            .syntax_node()
            .children()
            .any(|node| node.kind().node() != Some(crate::php::PhpNodeKind::UseDecl))
    {
        return None;
    }
    Some(statement)
}
fn injected_service(inner: &str) -> Option<String> {
    let args = arguments(inner);
    if args.len() != 2 {
        return None;
    }
    let variable = literal(args[0])?;
    if !identifier(&variable) {
        return None;
    }
    let class = service_class(args[1])?;
    Some(format!(
        "/** @var {class} ${variable} */ ${variable};\n{class}::class;\n"
    ))
}

fn service_class(argument: &str) -> Option<String> {
    let class = if let Some(class) = literal(argument) {
        format!("\\{}", class.trim_start_matches('\\'))
    } else {
        argument.trim().strip_suffix("::class")?.trim().to_string()
    };
    if class.is_empty()
        || !class
            .chars()
            .all(|c| c.is_alphanumeric() || !c.is_ascii() || matches!(c, '_' | '\\'))
    {
        return None;
    }
    Some(class)
}

struct Block {
    end: String,
    conditional: bool,
    forelse: bool,
    empty: bool,
}

/// One projected document retains PHP variables and control flow across all
/// fragments. Unknown runtime Blade predicates are opaque branches, not true
/// constants. Partial/malformed blocks recover with unmapped closing syntax.
pub fn project(source: &str, cancellation: Option<&CancellationToken>) -> Option<Projection> {
    project_with(source, &[], cancellation)
}

pub fn project_with(
    source: &str,
    custom: &[super::CustomDirective],
    cancellation: Option<&CancellationToken>,
) -> Option<Projection> {
    if super::validate_directives(custom).is_err() {
        return None;
    }
    if source.len() > 2 * 1024 * 1024 || cancellation.is_some_and(CancellationToken::is_cancelled) {
        return None;
    }
    let tokens = super::tokenize_with(source, custom);
    let mut out = Projection {
        text: "<?php\n".into(),
        segments: Vec::new(),
        service_bindings: Vec::new(),
        unproven_service_bindings: false,
    };
    let mut blocks: Vec<Block> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return None;
        }
        let token = &tokens[i];
        match token.kind {
            BladeKind::EchoOpen
                if !tokens
                    .get(i + 1)
                    .is_some_and(|next| next.kind == BladeKind::Php) =>
            {
                out.generated("echo ");
                out.copy(source, token.range.end, token.range.end);
                out.generated(";\n");
            }
            BladeKind::Comment if source[token.range.clone()].ends_with("--}}") => {
                let inner = &source[token.range.start + 4..token.range.end.saturating_sub(4)];
                if (inner.contains("@var")
                    || inner.contains("@phpstan-var")
                    || inner.contains("@psalm-var"))
                    && !inner.contains("*/")
                {
                    out.generated("/**");
                    out.copy(
                        source,
                        token.range.start + 4,
                        token.range.end.saturating_sub(4),
                    );
                    out.generated("*/\n");
                    if let Some(variable) = annotated_variable(inner) {
                        let from = variable.as_ptr() as usize - source.as_ptr() as usize;
                        out.copy(source, from, from + variable.len());
                        out.generated(";\n");
                    }
                }
            }
            BladeKind::Php => {
                let mut start = token.range.start;
                let mut end = token.range.end;
                let text = &source[token.range.clone()];
                let echo = tokens
                    .get(i.wrapping_sub(1))
                    .is_some_and(|previous| previous.kind == BladeKind::EchoOpen)
                    || text.starts_with("<?=");
                if text.starts_with("<?php") {
                    start += 5;
                } else if text.starts_with("<?=") {
                    start += 3;
                }
                if text.ends_with("?>") {
                    end -= 2;
                }
                if echo {
                    out.generated("echo ");
                }
                out.copy(source, start, end);
                if !echo {
                    let (php_tokens, _) =
                        crate::php::tokenize(&format!("<?php {}", &source[start..end]));
                    if let Some(doc) = php_tokens
                        .iter()
                        .rev()
                        .find(|token| token.kind != crate::php::PhpTokenKind::Whitespace)
                        .filter(|token| token.kind == crate::php::PhpTokenKind::DocComment)
                    {
                        let code = format!("<?php {}", &source[start..end]);
                        if let Some(variable) = annotated_variable(doc.text(&code)) {
                            let offset = variable.as_ptr() as usize - code.as_ptr() as usize;
                            let from = start + offset - 6;
                            out.generated("\n");
                            out.copy(source, from, from + variable.len());
                        }
                    }
                }
                out.generated("\n;\n");
            }
            BladeKind::Directive => {
                let name = &source[token.range.start + 1..token.range.end];
                let next = if tokens.get(i + 1).is_some_and(|t| {
                    t.kind == BladeKind::Text && source[t.range.clone()].trim().is_empty()
                }) {
                    i + 2
                } else {
                    i + 1
                };
                let args = tokens
                    .get(next)
                    .filter(|t| t.kind == BladeKind::DirectiveArgs);
                let inner = args.map(|t| {
                    let start = t.range.start + 1;
                    let end = if source.as_bytes().get(t.range.end.wrapping_sub(1)) == Some(&b')') {
                        t.range.end - 1
                    } else {
                        t.range.end
                    };
                    (start, end)
                });
                let mut consumed = false;
                if name == "php"
                    && inner.is_none()
                    && !tokens
                        .get(i + 1)
                        .is_some_and(|next| next.kind == BladeKind::Php)
                {
                    out.copy(source, token.range.end, token.range.end);
                    out.generated("\n;\n");
                }
                if let Some(directive) = custom.iter().find(|directive| directive.name == name) {
                    if directive.php_arguments {
                        if let Some((start, end)) = inner {
                            out.generated("[");
                            out.copy(source, start, end);
                            out.generated("];\n");
                        }
                    }
                    if let Some(end) = &directive.end {
                        out.generated(if directive.conditional {
                            "if (\\defined('__rustphp_blade_custom')) {\n"
                        } else {
                            "{\n"
                        });
                        blocks.push(Block {
                            end: end.clone(),
                            conditional: directive.conditional,
                            forelse: false,
                            empty: false,
                        });
                    }
                    if inner.is_some() {
                        i = next;
                    }
                    i += 1;
                    continue;
                }
                if let Some(directive) = custom
                    .iter()
                    .find(|directive| directive.branch.as_deref() == Some(name))
                {
                    if blocks.last().is_some_and(|block| {
                        Some(block.end.as_str()) == directive.end.as_deref() && block.conditional
                    }) {
                        out.generated("} elseif (");
                        if directive.php_arguments {
                            if let Some((start, end)) = inner {
                                out.generated("[");
                                out.copy(source, start, end);
                                out.generated("] && ");
                            }
                        }
                        out.generated("\\defined('__rustphp_blade_custom')) {\n");
                    }
                    if inner.is_some() {
                        i = next;
                    }
                    i += 1;
                    continue;
                }
                match name {
                    "use" if inner.is_some() => {
                        let (start, end) = inner.unwrap();
                        if let Some(statement) = import_statement(&source[start..end]) {
                            let at = out.text.len();
                            out.generated(&statement);
                            out.words_from(source, range(start, end), range(at, out.text.len()));
                        }
                        consumed = true; // @use's import grammar is not a PHP expression.
                    }
                    "inject" if inner.is_some() => {
                        let (start, end) = inner.unwrap();
                        out.generated("[");
                        out.copy(source, start, end);
                        out.generated("];\n");
                        let args = arguments(&source[start..end]);
                        let raw_name = args.first().and_then(|arg| {
                            let quote = arg.as_bytes().first()?;
                            if !matches!(quote, b'\'' | b'"')
                                || arg.len() < 2
                                || arg.as_bytes().last() != Some(quote)
                            {
                                return None;
                            }
                            let name = &arg[1..arg.len() - 1];
                            (identifier(name) && name != "this").then_some(name)
                        });
                        if let Some(name) = raw_name {
                            let typed = injected_service(&source[start..end]);
                            let statement = typed
                                .clone()
                                .unwrap_or_else(|| format!("/** @var mixed ${name} */ ${name};\n"));
                            let at = out.text.len();
                            out.generated(&statement);
                            let from = name.as_ptr() as usize - source.as_ptr() as usize;
                            let variable = format!("${name}");
                            for (offset, _) in statement.match_indices(&variable) {
                                let after = offset + variable.len();
                                if statement[after..].chars().next().is_some_and(|c| {
                                    c == '_' || c.is_alphanumeric() || !c.is_ascii()
                                }) {
                                    continue;
                                }
                                out.service_bindings.push(ServiceBinding {
                                    host: range(from, from + name.len()),
                                    php: range(at + offset, at + after),
                                });
                            }
                            if typed.is_some() {
                                if let Some(class) = args.get(1) {
                                    let from = class.as_ptr() as usize - source.as_ptr() as usize;
                                    let first = statement.find("@var ").map(|i| i + 5).unwrap();
                                    let first_end = first + statement[first..].find(" $").unwrap();
                                    let second = statement[first_end..]
                                        .find('\n')
                                        .map(|i| first_end + i + 1)
                                        .unwrap();
                                    let second_end =
                                        second + statement[second..].find("::class").unwrap();
                                    out.words_from(
                                        source,
                                        range(from, from + class.len()),
                                        range(at + first, at + first_end),
                                    );
                                    out.words_from(
                                        source,
                                        range(from, from + class.len()),
                                        range(at + second, at + second_end),
                                    );
                                }
                            }
                        } else {
                            out.unproven_service_bindings = true;
                            // The service class can remain provable even when
                            // its runtime variable name is transformed/dynamic.
                            if let Some(argument) = args.get(1) {
                                if let Some(class) = service_class(argument) {
                                    let at = out.text.len();
                                    out.generated(&format!("{class}::class;\n"));
                                    let from =
                                        argument.as_ptr() as usize - source.as_ptr() as usize;
                                    out.words_from(
                                        source,
                                        range(from, from + argument.len()),
                                        range(at, at + class.len()),
                                    );
                                }
                            }
                        }
                        consumed = true;
                    }
                    "if" | "unless" | "isset" | "empty" if inner.is_some() => {
                        out.generated(match name {
                            "unless" => "if (!(",
                            "isset" => "if (isset(",
                            "empty" => "if (empty(",
                            _ => "if ((",
                        });
                        let (start, end) = inner.unwrap();
                        out.copy(source, start, end);
                        out.generated(")) {\n");
                        consumed = true;
                        blocks.push(Block {
                            end: match name {
                                "unless" => "endunless",
                                "isset" => "endisset",
                                "empty" => "endempty",
                                _ => "endif",
                            }
                            .into(),
                            conditional: true,
                            forelse: false,
                            empty: false,
                        });
                    }
                    "elseif" if blocks.last().is_some_and(|b| b.conditional) => {
                        out.generated("} elseif (");
                        if let Some((start, end)) = inner {
                            out.copy(source, start, end);
                            consumed = true;
                        }
                        out.generated(") {\n");
                    }
                    "elseauth" | "elseguest" | "elsecan" | "elsecannot" | "elsecanany"
                    | "elseenv" | "elseproduction"
                        if !blocks.is_empty() =>
                    {
                        out.generated("} elseif (\\defined('__rustphp_blade_condition')) {\n");
                        if let Some((start, end)) = inner {
                            out.generated("[");
                            out.copy(source, start, end);
                            out.generated("];\n");
                            consumed = true;
                        }
                    }
                    "else" if blocks.last().is_some_and(|b| b.conditional) => {
                        out.generated("} else {\n")
                    }
                    "for" | "foreach" | "while" | "switch" | "forelse" if inner.is_some() => {
                        if name == "forelse" {
                            out.generated("if (\\defined('__rustphp_blade_nonempty')) { foreach (");
                        } else {
                            out.generated(name);
                            out.generated(" (");
                        }
                        let (start, end) = inner.unwrap();
                        out.copy(source, start, end);
                        out.generated(") {\n");
                        consumed = true;
                        blocks.push(Block {
                            end: match name {
                                "for" => "endfor",
                                "foreach" => "endforeach",
                                "while" => "endwhile",
                                "switch" => "endswitch",
                                _ => "endforelse",
                            }
                            .into(),
                            conditional: false,
                            forelse: name == "forelse",
                            empty: false,
                        });
                    }
                    "empty" if blocks.last().is_some_and(|b| b.forelse && !b.empty) => {
                        out.generated("} } else {\n");
                        blocks.last_mut().unwrap().empty = true;
                    }
                    "case" => {
                        out.generated("case ");
                        if let Some((start, end)) = inner {
                            out.copy(source, start, end);
                            consumed = true;
                        }
                        out.generated(":\n");
                    }
                    "default" => out.generated("default:\n"),
                    "break" | "continue" => {
                        if let Some((start, end)) = inner {
                            out.generated("if (");
                            out.copy(source, start, end);
                            out.generated(") ");
                            consumed = true;
                        }
                        out.generated(name);
                        out.generated(";\n");
                    }
                    "php" if inner.is_some() => {
                        let (start, end) = inner.unwrap();
                        out.copy(source, start, end);
                        out.generated("\n;\n");
                        consumed = true;
                    }
                    // These blocks conditionally render; their arguments are
                    // expressions, but no invented PHP callee owns those args.
                    "auth" | "guest" | "can" | "cannot" | "canany" | "env" | "production"
                    | "hasSection" | "sectionMissing" | "hasstack" | "error" | "session"
                    | "context" | "once" | "pushOnce" | "prependOnce" | "pushIf" => {
                        if let Some((start, end)) = inner {
                            out.generated("[");
                            out.copy(source, start, end);
                            out.generated("];\n");
                            consumed = true;
                        }
                        out.generated("if (\\defined('__rustphp_blade_condition')) {\n");
                        blocks.push(Block {
                            end: match name {
                                "auth" => "endauth",
                                "guest" => "endguest",
                                "can" => "endcan",
                                "cannot" => "endcannot",
                                "canany" => "endcanany",
                                "env" => "endenv",
                                "production" => "endproduction",
                                "hasSection" | "sectionMissing" | "hasstack" => "endif",
                                "once" => "endonce",
                                "pushOnce" => "endPushOnce",
                                "prependOnce" => "endPrependOnce",
                                "pushIf" => "endPushIf",
                                "error" => "enderror",
                                "session" => "endsession",
                                _ => "endcontext",
                            }
                            .into(),
                            conditional: true,
                            forelse: false,
                            empty: false,
                        });
                    }
                    _ => {
                        if let Some(index) = blocks.iter().rposition(|block| block.end == name) {
                            for block in blocks.drain(index..).rev() {
                                out.generated(if block.forelse && !block.empty {
                                    "} }\n"
                                } else {
                                    "}\n"
                                });
                            }
                        }
                    }
                }
                if let Some((start, end)) = inner {
                    if !consumed {
                        out.generated("[");
                        out.copy(source, start, end);
                        out.generated("];\n");
                    }
                    i = next;
                }
            }
            _ => {}
        }
        i += 1;
    }
    for block in blocks.into_iter().rev() {
        out.generated(if block.forelse && !block.empty {
            "} }\n"
        } else {
            "}\n"
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments_keep_control_flow_and_exact_utf8_crlf_mapping() {
        let host="@php\r\n$users = lookup();\r\n@endphp\r\n@foreach($users as $user)\r\n@if($user !== null) {{ $user->name }} @endif\r\n@endforeach";
        let projected = project(host, None).unwrap();
        assert!(projected.text.contains("foreach ($users as $user)"));
        assert!(projected.text.contains("if (($user !== null))"));
        for segment in &projected.segments {
            assert_eq!(&host[segment.host], &projected.text[segment.php]);
        }
        let at = TextSize::new(host.find("$user->name").unwrap() as u32);
        assert_eq!(
            projected.php_to_host(projected.host_to_php(at).unwrap()),
            Some(at)
        );
        assert!(projected
            .host_range(range(0, projected.text.len()))
            .is_none());
    }
    #[test]
    fn markup_escaped_and_verbatim_are_not_php() {
        let host="<p>text</p>{{-- $secret --}} @{{ $escaped }} @verbatim {{ $raw }} @endverbatim {{ $real }}";
        let projected = project(host, None).unwrap();
        for ignored in ["secret", "escaped", "raw"] {
            assert!(!projected.text.contains(ignored));
        }
        assert!(projected.text.contains("$real"));
    }
    #[test]
    fn empty_and_partial_fragments_are_editable_without_mapping_markup() {
        for host in ["{{}}", "{{", "@php@endphp", "@php"] {
            let projected = project(host, None).unwrap();
            assert!(projected
                .segments
                .iter()
                .any(|segment| segment.host.is_empty()));
        }
        for host in ["{{--", "{{-- @var", "@verbatim {{ $raw }}"] {
            let _ = project(host, None);
        }
    }
    #[test]
    fn static_import_contracts_and_services_do_not_copy_import_wrappers() {
        let host="@use('App\\Models\\{User, Flight}') @use(function App\\Helpers\\format_money, 'money') @inject('metrics', 'App\\Metrics') {{ money($metrics) }}";
        let projected = project(host, None).unwrap();
        assert!(projected.text.contains("use App\\Models\\{User, Flight};"));
        assert!(projected
            .text
            .contains("use function App\\Helpers\\format_money as money;"));
        assert!(projected.text.contains("@var \\App\\Metrics $metrics"));
        assert!(projected
            .host_to_php(TextSize::new(host.find("App\\Models").unwrap() as u32))
            .is_some());
        for segment in &projected.segments {
            assert_eq!(&host[segment.host], &projected.text[segment.php]);
        }
    }
    #[test]
    fn forelse_and_partial_blocks_recover_without_mapped_wrappers() {
        for host in [
            "@forelse($rows as $row){{ $row }}@empty none @endforelse",
            "@if($x){{ $x->",
            "@unless($x) a @else b @endunless",
        ] {
            let projected = project(host, None).unwrap();
            assert!(projected.host_range(range(0, 5)).is_none());
        }
    }
}

#[cfg(test)]
mod configured_tests {
    use super::*;
    #[test]
    fn declared_php_arguments_share_scope_but_literal_payloads_never_project() {
        let custom = vec![
            super::super::CustomDirective {
                name: "approved".into(),
                end: Some("done".into()),
                branch: Some("otherwise".into()),
                conditional: true,
                ..Default::default()
            },
            super::super::CustomDirective {
                name: "literal".into(),
                php_arguments: false,
                ..Default::default()
            },
        ];
        let host = "@php($user = new User) @approved($user->ok()) {{ $user->name }} @otherwise @literal(not PHP $hidden) {{ $user }} @done";
        let out = project_with(host, &custom, None).unwrap();
        assert!(out.text.contains("$user->ok()"));
        assert!(!out.text.contains("$hidden"));
        assert!(out.text.contains("elseif"));
        for segment in &out.segments {
            assert_eq!(&host[segment.host], &out.text[segment.php]);
        }
        let at = host.find("$user->name").unwrap();
        let mapped = out.host_to_php(TextSize::new(at as u32)).unwrap();
        assert_eq!(out.php_to_host(mapped), Some(TextSize::new(at as u32)));
        assert!(out
            .host_range(TextRange::new(TextSize::new(0), TextSize::new(5)))
            .is_none());
    }
}
