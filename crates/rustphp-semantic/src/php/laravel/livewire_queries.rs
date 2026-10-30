use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    Model,
    Action,
    Wire,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingContext {
    pub kind: BindingKind,
    pub range: TextRange,
    pub path: String,
}
pub struct BindingCompletion {
    pub start: TextSize,
    pub items: Vec<LivewireSymbol>,
}

/// Only quoted HTML attributes are expressions here. Text, comments, PHP,
/// script contents and Blade raw/verbatim blocks never become wire bindings.
pub fn binding_context(text: &str, offset: usize) -> Option<BindingContext> {
    if text.len() > 2 * 1024 * 1024 || offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let projection = rustphp_syntax::blade::php::project(text, None)?;
    if projection
        .host_to_php(TextSize::new(offset as u32))
        .is_some()
    {
        return None;
    }
    let b = text.as_bytes();
    let mut i = 0;
    let mut raw: Option<String> = None;
    while i < b.len() {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        if text[i..].starts_with("{{--") || text[i..].starts_with("<!--") {
            let end = if text[i..].starts_with("{{--") {
                "--}}"
            } else {
                "-->"
            };
            i = text[i..]
                .find(end)
                .map(|n| i + n + end.len())
                .unwrap_or(b.len());
            continue;
        }
        if text[i..].starts_with("@verbatim") {
            i = text[i..]
                .find("@endverbatim")
                .map(|n| i + n + 12)
                .unwrap_or(b.len());
            continue;
        }
        if text[i..].starts_with("@php") && b.get(i + 4) != Some(&b'(') {
            i = text[i..]
                .find("@endphp")
                .map(|n| i + n + 7)
                .unwrap_or(b.len());
            continue;
        }
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if text[i..].starts_with("<?") {
            i = text[i..].find("?>").map(|n| i + n + 2).unwrap_or(b.len());
            continue;
        }
        let start = i;
        i += 1;
        let closing = b.get(i) == Some(&b'/');
        if closing {
            i += 1
        }
        let name_start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b':')) {
            i += 1
        }
        if name_start == i {
            continue;
        }
        let tag = text[name_start..i].to_ascii_lowercase();
        if let Some(current) = &raw {
            if !closing || &tag != current {
                i = start + 1;
                continue;
            }
        }
        let skip = raw.is_some() || closing;
        while i < b.len() && b[i] != b'>' {
            if b[i].is_ascii_whitespace() || b[i] == b'/' {
                i += 1;
                continue;
            }
            let from = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>') {
                i += 1
            }
            let attr = &text[from..i];
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1
            }
            if b.get(i) != Some(&b'=') {
                continue;
            }
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1
            }
            let Some(&quote) = b.get(i).filter(|q| matches!(q, b'\'' | b'"')) else {
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1
                }
                continue;
            };
            i += 1;
            let value = i;
            while i < b.len() && b[i] != quote {
                i += 1
            }
            let end = i;
            i = (i + 1).min(b.len());
            if skip || offset < value || offset > end {
                continue;
            }
            let source = &text[value..end];
            if source.contains("{{") || source.contains("{!!") || source.contains("<?") {
                return None;
            }
            let base = attr.split('.').next().unwrap_or(attr);
            let mut kind = if base == "wire:model" {
                BindingKind::Model
            } else if base.starts_with("wire:")
                && !matches!(
                    base,
                    "wire:key"
                        | "wire:id"
                        | "wire:ignore"
                        | "wire:replace"
                        | "wire:loading"
                        | "wire:dirty"
                        | "wire:target"
                        | "wire:offline"
                        | "wire:cloak"
                        | "wire:stream"
                        | "wire:transition"
                        | "wire:navigate"
                        | "wire:show"
                        | "wire:text"
                )
            {
                BindingKind::Action
            } else {
                BindingKind::Wire
            };
            let mut at = value;
            if kind == BindingKind::Wire
                || kind == BindingKind::Action && text[value..offset].contains("$wire.")
            {
                kind = BindingKind::Wire;
                // Alpine expressions: only an actual $wire path, never arbitrary JS identifiers.
                let before = &text[value..offset];
                let wire = before.rfind("$wire.")?;
                if wire > 0
                    && (before.as_bytes()[wire - 1].is_ascii_alphanumeric()
                        || matches!(before.as_bytes()[wire - 1], b'_' | b'$' | b'\'' | b'"'))
                {
                    return None;
                }
                let mut quoted = None;
                let mut escape = false;
                for c in before[..wire].chars() {
                    if escape {
                        escape = false;
                        continue;
                    }
                    if c == '\\' {
                        escape = true;
                        continue;
                    }
                    if let Some(q) = quoted {
                        if c == q {
                            quoted = None
                        }
                    } else if matches!(c, '\'' | '"' | '`') {
                        quoted = Some(c)
                    }
                }
                if quoted.is_some()
                    || before[..wire].rfind("/*").is_some_and(|start| {
                        before[..wire].rfind("*/").is_none_or(|end| end < start)
                    })
                    || before[..wire]
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| line.contains("//"))
                {
                    return None;
                }
                at = value + wire + 6;
            } else {
                while at < end && b[at].is_ascii_whitespace() {
                    at += 1
                }
            }
            if text[at..end].starts_with("$wire.") {
                at += 6;
                kind = BindingKind::Wire;
            }
            // Literal $set/$toggle state names have the same write rules as wire:model.
            if text[at..end].starts_with("$set(") || text[at..end].starts_with("$toggle(") {
                let open = text[at..end].find('(')? + at + 1;
                at = open;
                while at < end && b[at].is_ascii_whitespace() {
                    at += 1
                }
                let q = *b.get(at)?;
                if !matches!(q, b'\'' | b'"') {
                    return None;
                }
                at += 1;
                kind = BindingKind::Model;
                let close = text[at..end].find(q as char)? + at;
                if offset < at || offset > close {
                    return None;
                }
            }
            let mut finish = at;
            while finish < end
                && (b[finish].is_ascii_alphanumeric() || matches!(b[finish], b'_' | b'.'))
            {
                finish += 1
            }
            if offset < at || offset > finish {
                return None;
            }
            let token_start = text[at..offset].rfind('.').map_or(at, |n| at + n + 1);
            let mut token_end = offset;
            while token_end < finish && b[token_end] != b'.' {
                token_end += 1
            }
            return Some(BindingContext {
                kind,
                range: range(token_start, token_end),
                path: text[at..offset].to_string(),
            });
        }
        if raw.is_some() && closing {
            raw = None
        } else if !closing && matches!(tag.as_str(), "script" | "style" | "textarea") {
            raw = Some(tag)
        }
        if i < b.len() {
            i += 1
        }
    }
    None
}
fn candidates(
    p: &LivewireProject<'_>,
    ctx: &ComponentContext,
    binding: &BindingContext,
) -> Vec<LivewireSymbol> {
    let mut parts = binding.path.split('.').collect::<Vec<_>>();
    let prefix = parts.pop().unwrap_or("");
    let mut out = if parts.is_empty() {
        match binding.kind {
            BindingKind::Action => ctx.actions.values().cloned().collect(),
            BindingKind::Model => ctx
                .properties
                .values()
                .filter(|s| s.writable)
                .cloned()
                .collect(),
            BindingKind::Wire => ctx
                .properties
                .values()
                .chain(ctx.actions.values())
                .cloned()
                .collect(),
        }
    } else {
        if binding.kind == BindingKind::Action {
            return Vec::new();
        }
        let Some(root) = ctx
            .properties
            .get(parts[0])
            .filter(|s| binding.kind != BindingKind::Model || s.writable)
        else {
            return Vec::new();
        };
        let mut ty = root.ty.clone();
        for part in &parts[1..] {
            if let Some(member) =
                p.db.member(&ty, MemberKind::Property, part)
                    .filter(|m| m.visibility == Visibility::Public && !m.is_static)
            {
                ty = member.ty;
            } else {
                ty = ty.element(Some(part));
            }
        }
        let mut values = Vec::new();
        for (key, ty, optional) in ty.shape_fields().into_iter().flatten() {
            if !optional {
                let mut symbol = root.clone();
                symbol.name = key.clone();
                symbol.ty = ty.clone();
                symbol.detail = format!("{key}: {ty}");
                values.push(symbol);
            }
        }
        for member in p.db.members(&ty).into_iter().filter(|m| {
            m.kind == MemberKind::Property && m.visibility == Visibility::Public && !m.is_static
        }) {
            let writable = member
                .class
                .property(&member.name)
                .is_none_or(|s| !s.readonly && !s.read_only)
                && context::writable(p, &member.location);
            if binding.kind == BindingKind::Model && !writable {
                continue;
            }
            values.push(LivewireSymbol {
                name: member.name.clone(),
                ty: member.ty.clone(),
                location: member.location,
                detail: format!("{}: {}", member.name, member.ty),
                documentation: String::new(),
                callable: false,
                writable,
            });
        }
        values
    };
    out.retain(|s| s.name.starts_with(prefix));
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}
pub fn complete(
    p: &LivewireProject<'_>,
    ctx: &ComponentContext,
    text: &str,
    offset: usize,
) -> Option<BindingCompletion> {
    let binding = binding_context(text, offset)?;
    Some(BindingCompletion {
        start: binding.range.start(),
        items: candidates(p, ctx, &binding),
    })
}
pub fn resolve_at(
    p: &LivewireProject<'_>,
    ctx: &ComponentContext,
    text: &str,
    offset: usize,
) -> Option<LivewireSymbol> {
    let binding = binding_context(text, offset)?;
    let end = usize::from(binding.range.end());
    let full = binding_context(text, end)?;
    let name = &text[binding.range];
    candidates(p, ctx, &full)
        .into_iter()
        .find(|s| s.name == name)
}

/// Physical `$this->member` references in rendered PHP, including anonymous
/// components whose identity cannot be represented by a runtime class name.
pub fn this_symbol_at(ctx: &ComponentContext, text: &str, offset: usize) -> Option<LivewireSymbol> {
    use rustphp_syntax::php::{
        ast::{self, PhpAstNode},
        PhpNodeKind as N,
    };
    let projection = rustphp_syntax::blade::php::project(text, None)?;
    let php = projection.host_to_php(TextSize::new(offset as u32))?;
    let root = rustphp_syntax::php::parse(&projection.text).syntax_node();
    for node in root
        .descendants()
        .filter(|n| n.text_range().contains_inclusive(php))
    {
        if node.ancestors().any(|n| {
            matches!(
                n.kind().node(),
                Some(
                    N::MethodDecl
                        | N::FunctionDecl
                        | N::Closure
                        | N::ArrowFunction
                        | N::AnonymousClass
                        | N::ClassDecl
                )
            )
        }) {
            continue;
        }
        if let Some(fetch) = ast::PropertyFetch::cast(node.clone()) {
            let name = fetch.name()?;
            if !name.syntax().text_range().contains_inclusive(php)
                || fetch.object()?.syntax().text().to_string().trim() != "$this"
            {
                continue;
            }
            return ctx
                .computed
                .get(&name.name())
                .or_else(|| ctx.properties.get(&name.name()))
                .cloned();
        }
        if let Some(call) = ast::MethodCall::cast(node) {
            let name = call.name()?;
            if !name.syntax().text_range().contains_inclusive(php)
                || call.object()?.syntax().text().to_string().trim() != "$this"
            {
                continue;
            }
            return ctx.actions.get(&name.name()).cloned();
        }
    }
    None
}
