use super::*;
use crate::php::types::{CallableParameter, CallableSignature};

/// Split only at top level; quoted strings, hashes, lists and calls stay whole.
pub(super) fn split(text: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote, mut escape) = (0, 0, None, false);
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false
            } else if c == '\\' {
                escape = true
            } else if c == q {
                quote = None
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == delimiter && depth == 0 {
            parts.push(text[start..i].trim());
            start = i + c.len_utf8();
        }
    }
    parts.push(text[start..].trim());
    parts
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_ascii_digit())
}
fn invocation(s: &str) -> Option<(&str, Vec<&str>)> {
    let i = s.find('(')?;
    s.strip_suffix(')')?;
    Some((s[..i].trim(), split(&s[i + 1..s.len() - 1], ',')))
}
fn call_result(t: &PhpType) -> PhpType {
    t.callable_signature()
        .map(|s| (*s.return_type).clone())
        .unwrap_or(PhpType::Mixed)
}
pub(super) fn expression(
    p: &TwigProject<'_>,
    raw: &str,
    vars: &Context,
    ext: &Extensions,
) -> PhpType {
    expression_inner(p, raw, vars, ext, 0)
}
fn expression_inner(
    p: &TwigProject<'_>,
    raw: &str,
    vars: &Context,
    ext: &Extensions,
    depth: usize,
) -> PhpType {
    let raw = raw.trim();
    if depth >= 32 || raw.is_empty() || raw.len() > 8192 {
        return PhpType::Mixed;
    }
    let pipe = split(raw, '|');
    if pipe.len() > 1 {
        let mut ty = expression_inner(p, pipe[0], vars, ext, depth + 1);
        for filter in &pipe[1..] {
            let name = invocation(filter).map_or(*filter, |(n, _)| n);
            ty = match name {
                "default" => ty,
                "first" | "last" => ty.element(None),
                "keys" => PhpType::array(PhpType::Int, PhpType::String),
                "length" => PhpType::Int,
                "upper" | "lower" | "trim" | "escape" | "e" | "join" | "format" => PhpType::String,
                _ => ext
                    .filters
                    .get(name)
                    .map(|s| call_result(&s.ty))
                    .unwrap_or(PhpType::Mixed),
            }
        }
        return ty;
    }
    if php::literal(raw).is_some() {
        return PhpType::String;
    }
    if raw == "true" || raw == "false" {
        return PhpType::Bool;
    }
    if raw == "null" || raw == "none" {
        return PhpType::Null;
    }
    if raw.parse::<i64>().is_ok() {
        return PhpType::Int;
    }
    if raw.parse::<f64>().is_ok() {
        return PhpType::Float;
    }
    if raw.starts_with('{') && raw.ends_with('}') {
        let mut fields = Vec::new();
        for entry in split(&raw[1..raw.len() - 1], ',') {
            let pair = split(entry, ':');
            if pair.len() != 2 {
                return PhpType::Mixed;
            }
            let key =
                php::literal(pair[0]).or_else(|| identifier(pair[0]).then(|| pair[0].to_string()));
            let Some(key) = key else {
                return PhpType::Mixed;
            };
            fields.push((
                key,
                expression_inner(p, pair[1], vars, ext, depth + 1),
                false,
            ));
        }
        return PhpType::Shape(fields);
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        return PhpType::array(
            PhpType::Int,
            PhpType::union(
                split(&raw[1..raw.len() - 1], ',')
                    .iter()
                    .map(|s| expression_inner(p, s, vars, ext, depth + 1)),
            ),
        );
    }
    let chain = split(raw, '.');
    if chain.len() > 1 {
        let mut ty = expression_inner(p, chain[0], vars, ext, depth + 1);
        for attribute in &chain[1..] {
            let (name, call) = invocation(attribute)
                .map(|(n, _)| (n, true))
                .unwrap_or((attribute, false));
            // Explicit obj.getName() resolves that exact method, whereas
            // obj.name uses Twig's property/getter precedence.
            if call {
                if let Some(m) =
                    p.db.member(&ty, MemberKind::Method, name)
                        .filter(|m| m.visibility == Visibility::Public && !m.is_static)
                {
                    ty = m.ty;
                    continue;
                }
            }
            ty = attributes(p, &ty, Some(name))
                .into_iter()
                .find(|s| s.name == name)
                .map(|s| if call { call_result(&s.ty) } else { s.ty })
                .unwrap_or(PhpType::Mixed);
        }
        return ty;
    }
    if let Some((name, _)) = invocation(raw) {
        return ext
            .functions
            .get(name)
            .or_else(|| vars.get(name))
            .map(|s| call_result(&s.ty))
            .unwrap_or(PhpType::Mixed);
    }
    // Constant string offsets are equivalent to mapping attributes, but do not
    // invoke getters; unknown/dynamic offsets deliberately remain unknown.
    if let Some((base, index)) = raw.split_once('[') {
        if let Some(index) = index.strip_suffix(']') {
            if let Some(key) = php::literal(index) {
                return expression_inner(p, base, vars, ext, depth + 1).element(Some(&key));
            }
        }
    }
    vars.get(raw)
        .map(|s| s.ty.clone())
        .unwrap_or(PhpType::Mixed)
}
#[derive(Clone)]
struct Tag {
    start: usize,
    end: usize,
    name: String,
    body: String,
    body_start: usize,
}
fn tags(text: &str) -> Vec<Tag> {
    let tokens = twig::tokenize(text);
    let mut out = Vec::new();
    let mut open = None;
    for t in tokens {
        match t.kind {
            K::TagOpen => open = Some(t.range.start),
            K::TagClose => {
                if let Some(start) = open.take() {
                    let raw = text[start + 2..t.range.start]
                        .trim_matches(['-', '~', ' ', '\r', '\n', '\t']);
                    let n = raw.find(char::is_whitespace).unwrap_or(raw.len());
                    let body = raw[n..].trim();
                    let body_start =
                        start + 2 + text[start + 2..t.range.start].find(body).unwrap_or(0);
                    out.push(Tag {
                        start,
                        end: t.range.end,
                        name: raw[..n].into(),
                        body: body.into(),
                        body_start,
                    });
                }
            }
            _ => {}
        }
    }
    out
}
fn declared(p: &TwigProject<'_>, path: &Path, tag: &Tag, name: &str, ty: PhpType) -> TwigSymbol {
    let start = tag.body.find(name).unwrap_or(0) + tag.body_start;
    TwigSymbol::value(name, ty, Some(p.location(path, start, start + name.len())))
}
fn macros(p: &TwigProject<'_>, path: &Path, text: &str) -> Context {
    let mut out = Context::new();
    for tag in tags(text) {
        if tag.name != "macro" {
            continue;
        }
        let Some((name, args)) = invocation(&tag.body) else {
            continue;
        };
        if !identifier(name) {
            continue;
        }
        let params = args
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (name, value) = s
                    .split_once('=')
                    .map_or((*s, None), |(n, v)| (n.trim(), Some(v.trim())));
                CallableParameter {
                    name: Some(name.into()),
                    ty: value
                        .map(|v| expression(p, v, &Context::new(), &Extensions::default()))
                        .unwrap_or(PhpType::Mixed),
                    optional: value.is_some(),
                    variadic: false,
                    by_ref: false,
                }
            })
            .collect();
        let mut s = declared(
            p,
            path,
            &tag,
            name,
            PhpType::CallableSignature(Box::new(CallableSignature {
                params,
                return_type: Box::new(PhpType::String),
                is_closure: false,
                by_ref: false,
                templates: vec![],
                defaults: vec![],
                native_params: vec![],
            })),
        );
        s.callable = true;
        s.detail = format!("macro {}", tag.body);
        s.documentation = "Twig macro; arguments and globals form an isolated context.".into();
        out.insert(name.into(), s);
    }
    out
}
fn macro_object(p: &TwigProject<'_>, path: &Path, text: &str) -> PhpType {
    PhpType::Shape(
        macros(p, path, text)
            .into_iter()
            .map(|(name, s)| (name, s.ty, false))
            .collect(),
    )
}
fn template_argument<'a>(
    p: &'a TwigProject<'_>,
    path: &Path,
    text: &str,
) -> Option<(&'a PathBuf, &'a String)> {
    let name = php::literal(text)?;
    p.template(&name, path).map(|(p, t)| (p, t))
}
fn base(p: &TwigProject<'_>, path: &Path) -> Context {
    let contexts = php::render_contexts(p);
    let mut sites = Vec::new();
    if let Some(own) = contexts.get(path) {
        sites.push(own.clone())
    }
    // Parse each dependency once. Following an inheritance cycle must not
    // repeatedly tokenize a large parent for every child in the project.
    let parents: BTreeMap<PathBuf, PathBuf> = p
        .templates
        .iter()
        .take(512)
        .filter_map(|(child, text)| {
            tags(text)
                .into_iter()
                .find(|t| t.name == "extends")
                .and_then(|tag| {
                    template_argument(p, child, &tag.body)
                        .map(|(parent, _)| (child.clone(), parent.clone()))
                })
        })
        .collect();
    for child in contexts.keys() {
        if p.cancelled() {
            return Context::new();
        }
        let mut cursor = child;
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..16 {
            let Some(parent) = parents.get(cursor) else {
                break;
            };
            if !seen.insert(parent) {
                break;
            }
            if parent == path {
                sites.push(contexts[child].clone());
                break;
            }
            cursor = parent;
        }
    }
    let Some(mut out) = sites.pop() else {
        return Context::new();
    };
    for site in sites {
        out.retain(|name, s| {
            if let Some(other) = site.get(name) {
                s.ty = PhpType::union([s.ty.clone(), other.ty.clone()]);
                s.locations.extend(other.locations.clone());
                s.detail = format!("{name}: {}", s.ty);
                true
            } else {
                false
            }
        })
    }
    out
}
fn annotation(p: &TwigProject<'_>, path: &Path, text: &str, start: usize, vars: &mut Context) {
    let Some((_, after)) = text.split_once("@var") else {
        return;
    };
    let parts: Vec<_> = after
        .trim()
        .trim_end_matches("#}")
        .split_whitespace()
        .collect();
    if parts.len() < 2 {
        return;
    }
    let (name, ty) = if identifier(parts[0].trim_start_matches('$'))
        && (parts[0].starts_with('$') || parts[0].chars().next().is_some_and(char::is_lowercase))
    {
        (parts[0].trim_start_matches('$'), parts[1])
    } else {
        (parts[1].trim_start_matches('$'), parts[0])
    };
    if !identifier(name) {
        return;
    }
    let names = crate::php::names::NameContext::default();
    let Some(ty) = crate::php::types::parse_doc_type_str(ty, &names) else {
        return;
    };
    let offset = text.find(name).unwrap_or(0) + start;
    vars.insert(
        name.into(),
        TwigSymbol::value(
            name,
            ty,
            Some(p.location(path, offset, offset + name.len())),
        ),
    );
}
/// Scope transitions mirror Twig: macro isolation; loop-local bindings; block
/// bodies see inherited render context; set outside loops survives afterwards.
pub(super) fn variables(
    p: &TwigProject<'_>,
    path: &Path,
    text: &str,
    offset: usize,
    ext: &Extensions,
    depth: usize,
) -> Context {
    if depth >= 16 || p.cancelled() {
        return Context::new();
    }
    let mut vars = base(p, path);
    vars.insert(
        "_self".into(),
        TwigSymbol::value("_self", macro_object(p, path, text), None),
    );
    vars.insert(
        "_charset".into(),
        TwigSymbol::value("_charset", PhpType::String, None),
    );
    vars.insert(
        "_context".into(),
        TwigSymbol::value("_context", PhpType::mixed_array(), None),
    );
    let tags = tags(text);
    let mut stack: Vec<(String, Context)> = Vec::new();
    // Interleave comments so @var obeys the same macro/loop scope as set.
    let comments: Vec<_> = twig::tokenize(text)
        .into_iter()
        .filter(|t| t.kind == K::Comment && t.range.start < offset)
        .collect();
    let mut ci = 0;
    for tag in tags.iter().filter(|t| t.end <= offset) {
        if p.cancelled() {
            return Context::new();
        }
        while ci < comments.len() && comments[ci].range.start < tag.start {
            let c = &comments[ci];
            annotation(p, path, &text[c.range.clone()], c.range.start, &mut vars);
            ci += 1;
        }
        match tag.name.as_str() {
            "macro" => {
                stack.push(("macro".into(), vars.clone()));
                vars.retain(|name, _| matches!(name.as_str(), "_self" | "_charset"));
                if let Some((name, _)) = invocation(&tag.body) {
                    if let Some(sig) = macros(p, path, text)
                        .get(name)
                        .and_then(|s| s.ty.callable_signature())
                        .cloned()
                    {
                        for param in sig.params {
                            if let Some(name) = param.name {
                                vars.insert(name.clone(), declared(p, path, tag, &name, param.ty));
                            }
                        }
                    }
                }
                vars.insert(
                    "varargs".into(),
                    TwigSymbol::value("varargs", PhpType::mixed_array(), None),
                );
            }
            "with" => {
                stack.push(("with".into(), vars.clone()));
                let (source, only) = tag
                    .body
                    .strip_suffix(" only")
                    .map(|s| (s, true))
                    .unwrap_or((&tag.body, false));
                let values = expression(p, source, &vars, ext);
                if only {
                    vars.clear();
                }
                if let PhpType::Shape(fields) = values {
                    for (name, ty, _) in fields {
                        vars.insert(name.clone(), declared(p, path, tag, &name, ty));
                    }
                }
            }
            "endwith" => {
                if let Some(index) = stack.iter().rposition(|(name, _)| name == "with") {
                    vars = stack[index].1.clone();
                    stack.truncate(index);
                }
            }
            "for" => {
                stack.push(("for".into(), vars.clone()));
                if let Some((names, source)) = tag.body.split_once(" in ") {
                    let source = expression(p, source, &vars, ext);
                    let names: Vec<_> = names.split(',').map(str::trim).collect();
                    for (i, name) in names.iter().enumerate() {
                        if !identifier(name) {
                            continue;
                        }
                        let ty = if names.len() > 1 && i == 0 {
                            match &source {
                                PhpType::Array { key, .. } | PhpType::Iterable { key, .. } => {
                                    (**key).clone()
                                }
                                _ => PhpType::Mixed,
                            }
                        } else {
                            source.element(None)
                        };
                        vars.insert((*name).into(), declared(p, path, tag, name, ty));
                    }
                }
                vars.insert(
                    "loop".into(),
                    TwigSymbol::value(
                        "loop",
                        PhpType::Shape(vec![
                            ("index".into(), PhpType::Int, false),
                            ("index0".into(), PhpType::Int, false),
                            ("first".into(), PhpType::Bool, false),
                            ("last".into(), PhpType::Bool, false),
                            ("length".into(), PhpType::Int, false),
                        ]),
                        None,
                    ),
                );
            }
            "endfor" | "endmacro" => {
                let expected = tag.name.trim_start_matches("end");
                if let Some(index) = stack.iter().rposition(|(name, _)| name == expected) {
                    let before = stack[index].1.clone();
                    if expected == "for" {
                        let mut merged = before;
                        for (name, old) in &mut merged {
                            if let Some(new) = vars.get(name) {
                                old.ty = PhpType::union([old.ty.clone(), new.ty.clone()]);
                                old.detail = format!("{name}: {}", old.ty);
                            }
                        }
                        vars = merged;
                    } else {
                        vars = before;
                    }
                    stack.truncate(index);
                }
            }
            "if" => stack.push(("if".into(), vars.clone())),
            "else" | "elseif" => {
                if let Some((kind, before)) = stack.last_mut() {
                    if kind == "if" || kind == "for" {
                        for (name, old) in before.iter_mut() {
                            if let Some(new) = vars.get(name) {
                                old.ty = PhpType::union([old.ty.clone(), new.ty.clone()]);
                                old.detail = format!("{name}: {}", old.ty);
                            }
                        }
                        vars = before.clone();
                    }
                }
            }
            "endif" => {
                if let Some(index) = stack.iter().rposition(|(name, _)| name == "if") {
                    let before = stack[index].1.clone();
                    vars.retain(|name, s| {
                        if let Some(old) = before.get(name) {
                            s.ty = PhpType::union([s.ty.clone(), old.ty.clone()]);
                            true
                        } else {
                            false
                        }
                    });
                    for (name, s) in before {
                        vars.entry(name).or_insert(s);
                    }
                    stack.truncate(index);
                }
            }
            "set" => {
                if let Some((names, value)) = tag.body.split_once('=') {
                    let names: Vec<_> = names.split(',').map(str::trim).collect();
                    let values = split(value, ',');
                    for (i, name) in names.iter().enumerate() {
                        if identifier(name) {
                            let ty = values
                                .get(i)
                                .map(|v| expression(p, v, &vars, ext))
                                .unwrap_or(PhpType::Mixed);
                            vars.insert((*name).into(), declared(p, path, tag, name, ty));
                        }
                    }
                } else if identifier(&tag.body) {
                    vars.insert(
                        tag.body.clone(),
                        declared(p, path, tag, &tag.body, PhpType::String),
                    );
                }
            }
            "import" => {
                if let Some((source, alias)) = tag.body.rsplit_once(" as ") {
                    if identifier(alias) {
                        let target = if source.trim() == "_self" {
                            Some((path, text))
                        } else {
                            template_argument(p, path, source)
                                .map(|(p, t)| (p.as_path(), t.as_str()))
                        };
                        if let Some((target, body)) = target {
                            vars.insert(
                                alias.into(),
                                declared(p, path, tag, alias, macro_object(p, target, body)),
                            );
                        }
                    }
                }
            }
            "from" => {
                if let Some((source, names)) = tag.body.split_once(" import ") {
                    let target = if source.trim() == "_self" {
                        Some((path, text))
                    } else {
                        template_argument(p, path, source).map(|(p, t)| (p.as_path(), t.as_str()))
                    };
                    if let Some((target, body)) = target {
                        let available = macros(p, target, body);
                        for name in names.split(',') {
                            let (original, alias) = name
                                .trim()
                                .split_once(" as ")
                                .unwrap_or((name.trim(), name.trim()));
                            if let Some(s) = available.get(original) {
                                let mut s = s.clone();
                                s.name = alias.into();
                                vars.insert(alias.into(), s);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    while ci < comments.len() {
        let c = &comments[ci];
        annotation(p, path, &text[c.range.clone()], c.range.start, &mut vars);
        ci += 1;
    }
    vars
}
pub(super) fn named_symbol(
    p: &TwigProject<'_>,
    path: &Path,
    text: &str,
    offset: usize,
    name: &str,
) -> Option<TwigSymbol> {
    let all = tags(text);
    let prefix = &text[..offset];
    if prefix
        .trim_end_matches(['\'', '"', ' '])
        .ends_with("block(")
    {
        return blocks(p, path, text, 0).remove(name);
    }
    if name == "parent" {
        let mut open = Vec::new();
        for tag in all.iter().filter(|t| t.end <= offset) {
            if tag.name == "block" {
                open.push(tag.body.split_whitespace().next().unwrap_or(""))
            } else if tag.name == "endblock" {
                open.pop();
            }
        }
        let current = *open.last()?;
        for tag in &all {
            if tag.name == "extends" {
                let (target, body) = template_argument(p, path, &tag.body)?;
                return blocks(p, target, body, 0).remove(current);
            }
        }
    }
    // Definition locations are also useful when invoked on a declaration.
    for tag in &all {
        if matches!(tag.name.as_str(), "macro" | "block")
            && tag.start <= offset
            && offset <= tag.end
        {
            let declared_name = tag.body.split(['(', ' ']).next()?;
            if declared_name == name {
                return Some(declared(
                    p,
                    path,
                    tag,
                    name,
                    if tag.name == "macro" {
                        PhpType::String
                    } else {
                        PhpType::Mixed
                    },
                ));
            }
        }
    }
    // Macro namespaces use shape types for completion, but retain the macro's
    // physical location for navigation and documentation.
    let tokens = twig::tokenize(text);
    let index = tokens.iter().position(|t| t.range.start == offset)?;
    let previous: Vec<_> = tokens[..index]
        .iter()
        .rev()
        .filter(|t| t.kind != K::Whitespace)
        .take(2)
        .collect();
    if previous
        .first()
        .is_some_and(|t| &text[t.range.clone()] == ".")
    {
        let alias = previous.get(1).map(|t| &text[t.range.clone()])?;
        let active = variables(p, path, text, offset, &Extensions::default(), 0);
        let receiver = active.get(alias)?;
        for tag in all
            .iter()
            .rev()
            .filter(|t| t.end <= offset && t.name == "import")
        {
            let (source, as_name) = tag.body.rsplit_once(" as ")?;
            if as_name != alias {
                continue;
            }
            if source.trim() == "_self" && receiver.ty == macro_object(p, path, text) {
                return macros(p, path, text).remove(name);
            }
            let (target, body) = template_argument(p, path, source)?;
            if receiver.ty == macro_object(p, target, body) {
                return macros(p, target, body).remove(name);
            }
        }
        if alias == "_self" && receiver.ty == macro_object(p, path, text) {
            return macros(p, path, text).remove(name);
        }
    }
    None
}

/// The receiver expression after the last surrounding expression boundary.
/// Keep balanced calls/offsets intact (factory().user), but omit the outer
/// call/tag/assignment prefix (render(user., set x = user.).
pub(super) fn receiver_suffix(raw: &str) -> &str {
    let (mut depth, mut start) = (0, 0);
    for (i, c) in raw.char_indices().rev() {
        match c {
            ')' | ']' | '}' => depth += 1,
            '(' | '[' | '{' => {
                if depth == 0 {
                    start = i + c.len_utf8();
                    break;
                }
                depth -= 1
            }
            '=' | ',' | '~' | '+' | '-' | '>' | '<' if depth == 0 => {
                start = i + c.len_utf8();
                break;
            }
            c if c.is_whitespace() && depth == 0 => {
                start = i + c.len_utf8();
                break;
            }
            _ => {}
        }
    }
    raw[start..].trim()
}
pub(super) fn blocks(p: &TwigProject<'_>, path: &Path, text: &str, depth: usize) -> Context {
    if depth >= 16 || p.cancelled() {
        return Context::new();
    }
    let all = tags(text);
    let mut result = Context::new();
    for tag in &all {
        if matches!(tag.name.as_str(), "extends" | "use") {
            let (source, aliases) = tag
                .body
                .split_once(" with ")
                .map(|(s, a)| (s, Some(a)))
                .unwrap_or((&tag.body, None));
            if let Some((target, body)) = template_argument(p, path, source) {
                let mut inherited = blocks(p, target, body, depth + 1);
                if let Some(aliases) = aliases {
                    for alias in aliases.split(',') {
                        if let Some((old, new)) = alias.trim().split_once(" as ") {
                            if let Some(mut symbol) = inherited.remove(old) {
                                symbol.name = new.into();
                                symbol.detail = format!("block {new}");
                                inherited.insert(new.into(), symbol);
                            }
                        }
                    }
                }
                result.extend(inherited);
            }
        }
    }
    for tag in &all {
        if tag.name == "block" {
            let name = tag.body.split_whitespace().next().unwrap_or("");
            if identifier(name) {
                let mut symbol = declared(p, path, tag, name, PhpType::String);
                symbol.detail = format!("block {name}");
                result.insert(name.into(), symbol);
            }
        }
    }
    result
}
