use super::super::drupal::DrupalProject;
use crate::php::{
    db::PhpDb,
    model::{ClassKind, Location, Visibility},
    types::PhpType,
};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::yaml::{self, Document, Kind};
use std::{collections::BTreeSet, path::Path};
#[derive(Clone, Debug)]
enum Mode {
    Class,
    Method,
    Alias,
}
#[derive(Clone, Debug)]
pub struct YamlContext {
    pub range: TextRange,
    pub prefix: String,
    class: String,
    member: Option<String>,
    quote: Option<char>,
    mode: Mode,
    anchors: Vec<(String, String)>,
    allow_services: bool,
}
#[derive(Clone, Copy, Debug)]
pub enum CandidateKind {
    Class,
    Method,
    Alias,
    Service,
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub kind: CandidateKind,
    pub label: String,
    pub insert: String,
    pub detail: String,
}
fn scalar(d: &Document, id: usize) -> Option<&str> {
    match &d.nodes.get(id)?.kind {
        Kind::Scalar { value, .. } => Some(value),
        _ => None,
    }
}
fn deref(d: &Document, mut id: usize) -> Option<usize> {
    let mut seen = BTreeSet::new();
    for _ in 0..32 {
        if !seen.insert(id) {
            return None;
        }
        match d.nodes.get(id)?.kind {
            Kind::Alias(next) => id = next,
            _ => return Some(id),
        }
    }
    None
}
fn mapping(d: &Document, id: usize) -> Option<&[(usize, usize)]> {
    let id = deref(d, id)?;
    match &d.nodes[id].kind {
        Kind::Mapping(entries) => Some(entries),
        _ => None,
    }
}
fn member(d: &Document, id: usize, name: &str) -> Option<usize> {
    let entries = mapping(d, id)?;
    let found: Vec<_> = entries
        .iter()
        .filter(|(k, _)| scalar(d, *k) == Some(name))
        .collect();
    (found.len() == 1).then(|| found[0].1)
}
fn line_map(src: &str) -> Vec<Vec<usize>> {
    let mut at = 0;
    let mut lines = Vec::new();
    for line in src.split_inclusive('\n') {
        let mut positions: Vec<_> = line.char_indices().map(|(i, _)| at + i).collect();
        positions.push(at + line.len());
        at += line.len();
        lines.push(positions);
    }
    if src.is_empty() || src.ends_with('\n') {
        lines.push(vec![src.len()]);
    }
    lines
}
fn offset(lines: &[Vec<usize>], line: usize, column: usize) -> Option<usize> {
    lines
        .get(line.checked_sub(1)?)?
        .get(column.checked_sub(1)?)
        .copied()
}

struct Host {
    value: String,
    map: Vec<usize>,
    quote: Option<char>,
    anchor: Option<String>,
}
fn host(d: &Document, id: usize, src: &str, lines: &[Vec<usize>]) -> Option<Host> {
    let node = d.nodes.get(id)?;
    if node.tag.is_some() {
        return None;
    }
    let mut at = offset(lines, node.line, node.column)?;
    let line_start = lines.get(node.line - 1)?.first().copied()?;
    let end = lines
        .get(node.line)
        .and_then(|l| l.first())
        .copied()
        .map_or(src.len(), |n| n.saturating_sub(1));
    if scalar(d, id) == Some("")
        && src
            .get(at..end)
            .is_some_and(|s| s.chars().all(char::is_whitespace))
    {
        let finish = if src.as_bytes().get(end.wrapping_sub(1)) == Some(&b'\r') {
            end - 1
        } else {
            end
        };
        return Some(Host {
            value: String::new(),
            map: vec![finish],
            quote: None,
            anchor: None,
        });
    }
    let mut anchor = None;
    if src.as_bytes().get(at) == Some(&b'&') {
        let finish = src[at..end].find(char::is_whitespace)? + at;
        anchor = Some(src[at + 1..finish].into());
        at = finish;
        while src
            .as_bytes()
            .get(at)
            .is_some_and(|b| b.is_ascii_whitespace())
            && at < end
        {
            at += 1;
        }
    } else {
        let mut prefix_start = at.saturating_sub(256).max(line_start);
        while !src.is_char_boundary(prefix_start) {
            prefix_start += 1;
        }
        if let Some(pos) = src[prefix_start..at].rfind('&') {
            let name = src[prefix_start + pos + 1..at].trim();
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                anchor = Some(name.into());
            }
        }
    }
    let quote = match *src.as_bytes().get(at)? {
        b'\'' => Some('\''),
        b'"' => Some('"'),
        _ => None,
    };
    if quote.is_some() {
        at += 1;
    }
    let mut map = vec![at];
    let mut out = String::new();
    while at < end {
        let ch = src[at..].chars().next()?;
        if quote == Some(ch) {
            if ch == '\'' && src.as_bytes().get(at + 1) == Some(&b'\'') {
                out.push('\'');
                at += 2;
                map.push(at);
                continue;
            }
            break;
        }
        if quote.is_none() && (ch.is_whitespace() || matches!(ch, ',' | ']' | '}' | '#')) {
            break;
        }
        if ch == '\\' && quote == Some('"') {
            let next = *src.as_bytes().get(at + 1)?;
            let (decoded, count) = match next {
                b'\\' => ('\\', 2),
                b'"' => ('"', 2),
                b'/' => ('/', 2),
                b'x' | b'u' | b'U' => {
                    let digits = match next {
                        b'x' => 2,
                        b'u' => 4,
                        _ => 8,
                    };
                    let finish = at + 2 + digits;
                    let value = u32::from_str_radix(src.get(at + 2..finish)?, 16).ok()?;
                    (char::from_u32(value)?, 2 + digits)
                }
                _ => return None,
            };
            out.push(decoded);
            for _ in 0..decoded.len_utf8() {
                map.push(at + count);
            }
            at += count;
            continue;
        }
        out.push(ch);
        for n in 1..=ch.len_utf8() {
            map.push(at + n);
        }
        at += ch.len_utf8();
    }
    if let Some(expected) = scalar(d, id) {
        if expected != out {
            return None;
        }
    }
    Some(Host {
        value: out,
        map,
        quote,
        anchor,
    })
}
fn resolve_service(project: &DrupalProject, name: &str) -> Option<String> {
    let mut name = name.trim_start_matches('@').to_string();
    let mut seen = BTreeSet::new();
    for _ in 0..32 {
        if !seen.insert(name.clone()) {
            return None;
        }
        let matches: Vec<_> = project.services.iter().filter(|s| s.id == name).collect();
        if matches.len() != 1 {
            return None;
        }
        let class = &matches[0].class;
        if class.contains('\\') {
            return Some(class.trim_start_matches('\\').into());
        }
        name = class.trim_start_matches('@').into();
    }
    None
}
fn target(project: &DrupalProject, value: &str) -> Option<(String, Option<String>, usize)> {
    if let Some((class, method)) = value.split_once("::") {
        if !class.is_empty()
            && class
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
        {
            return Some((
                class.trim_start_matches('\\').into(),
                Some(method.into()),
                class.len() + 2,
            ));
        }
    }
    if let Some((service, method)) = value.split_once(':') {
        return Some((
            resolve_service(project, service)?,
            Some(method.into()),
            service.len() + 1,
        ));
    }
    Some((value.trim_start_matches('\\').into(), None, value.len()))
}
/// Scope by real Drupal file suffix and YAML structure, not a text search for
/// similarly named keys in arbitrary documents. Scalar anchors remain opaque
/// host references and are never replaced with their expanded content.
pub fn yaml_context(
    project: &DrupalProject,
    path: &Path,
    src: &str,
    caret: usize,
) -> Option<YamlContext> {
    if !path.starts_with(&project.root)
        && !project.extensions.iter().any(|e| path.starts_with(&e.dir))
    {
        return None;
    }
    if project.services.len() > 20000
        || src.len() > 256 * 1024
        || caret > src.len()
        || !src.is_char_boundary(caret)
    {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let services = name.ends_with(".services.yml") || name.ends_with(".services.yaml");
    let routing = name.ends_with(".routing.yml") || name.ends_with(".routing.yaml");
    if !services && !routing {
        return None;
    }
    let docs = yaml::parse(src).ok()?;
    if docs.len() != 1 {
        return None;
    }
    let d = &docs[0];
    let lines = line_map(src);
    if d.nodes.len() > 20000 {
        return None;
    }
    let mut refs = Vec::new();
    if services {
        let services = member(d, d.root, "services")?;
        for (key, definition) in mapping(d, services)? {
            if scalar(d, *key).is_some_and(|k| k.starts_with('_')) {
                continue;
            }
            if let Some(class) = member(d, *definition, "class") {
                refs.push((class, class, false));
                if matches!(d.nodes[*definition].kind, Kind::Alias(_)) {
                    refs.push((*definition, class, false));
                }
            }
        }
    } else {
        for (_, route) in mapping(d, d.root)? {
            for (section, keys) in [
                ("defaults", &["_controller", "_form", "_title_callback"][..]),
                ("requirements", &["_custom_access"][..]),
            ] {
                if let Some(section) = member(d, *route, section) {
                    for key in keys {
                        if let Some(id) = member(d, section, key) {
                            refs.push((id, id, *key != "_form"));
                        }
                    }
                }
            }
        }
    }
    refs.sort_unstable();
    refs.dedup();
    let mut anchors = Vec::new();
    for (id, node) in d.nodes.iter().enumerate() {
        if matches!(node.kind, Kind::Scalar { .. }) {
            if let Some(h) = host(d, id, src, &lines) {
                if let Some(anchor) = h.anchor {
                    anchors.push((anchor, h.value));
                }
            }
        }
    }
    for (host_id, value_id, allow_services) in refs {
        if matches!(d.nodes[host_id].kind, Kind::Alias(_)) {
            let at = offset(&lines, d.nodes[host_id].line, d.nodes[host_id].column)?;
            if src.as_bytes().get(at) != Some(&b'*') {
                continue;
            }
            let end = src[at + 1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
                .map_or(src.len(), |n| at + 1 + n);
            if caret < at + 1 || caret > end {
                continue;
            }
            let value_id = deref(d, value_id)?;
            let value = scalar(d, value_id)?;
            let (class, member, _) = target(project, value)?;
            if !allow_services && member.is_some() {
                continue;
            }
            return Some(YamlContext {
                range: TextRange::new(TextSize::new((at + 1) as u32), TextSize::new(caret as u32)),
                prefix: src[at + 1..caret].into(),
                class,
                member,
                quote: None,
                mode: Mode::Alias,
                anchors,
                allow_services,
            });
        }
        let Some(h) = host(d, host_id, src, &lines) else {
            continue;
        };
        let Some(decoded) = h.map.iter().rposition(|p| *p == caret) else {
            continue;
        };
        if !h
            .value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\' | ':' | '.' | '@' | '-'))
        {
            continue;
        }
        let (mut class, member, method_start) = target(project, &h.value)?;
        if !allow_services && member.is_some() {
            continue;
        }
        if allow_services && member.is_none() {
            if let Some(service_class) = resolve_service(project, &h.value) {
                class = service_class;
            }
        }

        let class_end = method_start
            - if h.value.contains("::") {
                2
            } else if member.is_some() {
                1
            } else {
                0
            };
        if member.is_some() && decoded > class_end && decoded < method_start {
            continue;
        }
        let method = member.is_some() && decoded >= method_start;
        let start = if method { method_start } else { 0 };
        let end = if method {
            decoded
        } else {
            decoded.min(if member.is_some() {
                method_start - if h.value.contains("::") { 2 } else { 1 }
            } else {
                h.value.len()
            })
        };
        let prefix = h
            .value
            .get(start..end)?
            .trim_start_matches('\\')
            .to_string();
        return Some(YamlContext {
            range: TextRange::new(
                TextSize::new(h.map[start] as u32),
                TextSize::new(caret as u32),
            ),
            prefix,
            class,
            member: if method { member } else { None },
            quote: h.quote,
            mode: if method { Mode::Method } else { Mode::Class },
            anchors,
            allow_services,
        });
    }
    None
}
fn encode(value: &str, quote: Option<char>) -> String {
    match quote {
        Some('"') => value.replace('\\', "\\\\").replace('"', "\\\""),
        Some('\'') => value.replace('\'', "''"),
        _ => value.into(),
    }
}
pub fn candidates(db: &PhpDb, project: &DrupalProject, context: &YamlContext) -> Vec<Candidate> {
    let lower = context.prefix.to_ascii_lowercase();
    let mut out = Vec::new();
    match context.mode {
        Mode::Alias => {
            for (name, value) in &context.anchors {
                if name.starts_with(&context.prefix)
                    && target(project, value)
                        .is_some_and(|(class, _, _)| db.declared_class(&class).is_some())
                {
                    out.push(Candidate {
                        kind: CandidateKind::Alias,
                        label: name.clone(),
                        insert: name.clone(),
                        detail: value.clone(),
                    });
                }
            }
        }
        Mode::Method => {
            let mut seen = BTreeSet::new();
            for (class, _) in db.hierarchy(&PhpType::named(&context.class)) {
                for m in class.methods.iter().take(2048) {
                    if m.visibility == Visibility::Public
                        && m.name.to_ascii_lowercase().starts_with(&lower)
                        && seen.insert(m.name.to_ascii_lowercase())
                    {
                        out.push(Candidate {
                            kind: CandidateKind::Method,
                            label: m.name.clone(),
                            insert: encode(&m.name, context.quote),
                            detail: class.fqn.clone(),
                        });
                    }
                }
            }
        }
        Mode::Class => {
            let first = context.prefix.rsplit('\\').next().unwrap_or("");
            let mut seen = BTreeSet::new();
            // A qualified prefix (`Drupal\mymodule\Gr`) lists its namespace
            // first: the short-name scan below is capped and a full site has
            // thousands of classes sharing a two-letter prefix.
            if let Some((namespace, _)) = context.prefix.trim_start_matches('\\').rsplit_once('\\')
            {
                for path in db
                    .source()
                    .namespace_files(namespace)
                    .map(|n| n.files)
                    .unwrap_or_default()
                    .iter()
                    .take(512)
                {
                    for class in db.file_model(path).iter().flat_map(|m| m.classes.iter()) {
                        if class.kind == ClassKind::Class
                            && class.fqn.to_ascii_lowercase().starts_with(&lower)
                            && db.declared_class(&class.fqn).is_some()
                            && seen.insert(class.fqn.to_ascii_lowercase())
                        {
                            out.push(Candidate {
                                kind: CandidateKind::Class,
                                label: class.fqn.clone(),
                                insert: encode(&class.fqn, context.quote),
                                detail: String::new(),
                            });
                        }
                    }
                }
            }
            for symbol in db.source().symbols(first, 2048) {
                if symbol.fqn.to_ascii_lowercase().starts_with(&lower)
                    && !seen.contains(&symbol.fqn.to_ascii_lowercase())
                    && db
                        .declared_class(&symbol.fqn)
                        .is_some_and(|c| c.kind == ClassKind::Class)
                {
                    out.push(Candidate {
                        kind: CandidateKind::Class,
                        label: symbol.fqn.clone(),
                        insert: encode(&symbol.fqn, context.quote),
                        detail: String::new(),
                    });
                }
            }
            for service in
                project
                    .services
                    .iter()
                    .take(if context.allow_services { 4096 } else { 0 })
            {
                if service.id.to_ascii_lowercase().starts_with(&lower)
                    && resolve_service(project, &service.id).is_some()
                {
                    out.push(Candidate {
                        kind: CandidateKind::Service,
                        label: service.id.clone(),
                        insert: encode(&service.id, context.quote),
                        detail: service.class.clone(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out.dedup_by(|a, b| a.label == b.label);
    out.truncate(512);
    out
}
pub fn declaration(db: &PhpDb, context: &YamlContext) -> Option<Location> {
    if let Some(member) = &context.member {
        for (class, _) in db.hierarchy(&PhpType::named(&context.class)) {
            if let Some(method) = class
                .methods
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(member) && m.visibility == Visibility::Public)
            {
                return Some(method.location.clone());
            }
        }
        return None;
    }
    db.declared_class(&context.class)
        .map(|c| c.location.clone())
}
