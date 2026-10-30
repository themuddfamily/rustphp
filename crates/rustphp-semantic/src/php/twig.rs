//! Native, read-only Twig intelligence. A query owns a fresh project snapshot;
//! no template projection or inferred context is installed in the shared PHP DB.
//! Twig contracts: templates.html (attribute resolution/macros/scopes),
//! advanced.html (extension callables and injected arguments).
use super::{
    db::{MemberKind, PhpDb},
    model::{Location, Visibility},
    types::PhpType,
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use rustphp_syntax::twig::{self, TwigKind as K};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[path = "twig_context.rs"]
mod context;
#[path = "twig_loader.rs"]
pub mod loader;
#[path = "twig_php.rs"]
mod php;
#[cfg(test)]
#[path = "twig_tests.rs"]
mod tests;

pub struct TwigProject<'a> {
    pub db: &'a PhpDb,
    pub php_files: &'a [PathBuf],
    /// Captured template texts, including editor overlays. Paths are absolute.
    pub templates: &'a [(PathBuf, String)],
    pub roots: &'a [PathBuf],
    pub loader: Option<&'a loader::TwigLoader>,
    pub cancellation: Option<&'a CancellationToken>,
}
/// A statically proven native render/Template producer and physical template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderSite {
    pub caller: Location,
    pub scope: TextRange,
    pub evidence: TextRange,
    pub template: PathBuf,
}
/// Uses exactly the same receiver, alias, named-argument and Template attribute
/// proof as native Twig context inference, including empty context arrays.
pub fn render_sites(project: &TwigProject<'_>) -> Vec<RenderSite> {
    php::render_data(project).1
}
#[derive(Clone, Debug, PartialEq)]
pub struct TwigSymbol {
    pub name: String,
    pub ty: PhpType,
    pub detail: String,
    pub documentation: String,
    pub locations: Vec<Location>,
    pub callable: bool,
}
impl TwigSymbol {
    fn value(name: &str, ty: PhpType, location: Option<Location>) -> Self {
        Self {
            name: name.into(),
            detail: format!("{name}: {ty}"),
            ty,
            documentation: String::new(),
            locations: location.into_iter().collect(),
            callable: false,
        }
    }
}
pub struct TwigCompletion {
    pub start: usize,
    pub items: Vec<TwigSymbol>,
}
#[derive(Default)]
struct Extensions {
    functions: BTreeMap<String, TwigSymbol>,
    filters: BTreeMap<String, TwigSymbol>,
}
type Context = BTreeMap<String, TwigSymbol>;
impl TwigProject<'_> {
    fn cancelled(&self) -> bool {
        self.cancellation.is_some_and(|c| c.is_cancelled())
    }
    fn template(&self, name: &str, _from: &Path) -> Option<&(PathBuf, String)> {
        if let Some(loader) = self.loader.filter(|l| l.configured) {
            return loader.resolve(name, self.templates);
        }
        // Legacy callers without a captured loader retain default-root lookup.
        if name.starts_with('@') || Path::new(name).is_absolute() {
            return None;
        }
        self.roots.iter().find_map(|root| {
            self.templates.iter().find(|(path, _)| {
                path.strip_prefix(root)
                    .ok()
                    .is_some_and(|relative| relative == Path::new(name))
            })
        })
    }
    fn location(&self, path: &Path, start: usize, end: usize) -> Location {
        Location {
            path: path.into(),
            range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
        }
    }
}
/// Completion only inside Twig code, never HTML, comments or verbatim blocks.
pub fn complete(
    project: &TwigProject<'_>,
    path: &Path,
    text: &str,
    offset: usize,
) -> Option<TwigCompletion> {
    if project.cancelled()
        || offset > text.len()
        || !text.is_char_boundary(offset)
        || text.len() > 2 * 1024 * 1024
    {
        return None;
    }
    let tokens = twig::tokenize(text);
    let mut open = None;
    for t in &tokens {
        if t.range.start >= offset {
            break;
        }
        match t.kind {
            K::TagOpen | K::VarOpen => open = Some(t.range.end),
            K::TagClose | K::VarClose => open = None,
            _ => {}
        }
    }
    let open = open?;
    if let Some(result) = template_completion(project, text, offset, &tokens) {
        return Some(result);
    }
    if tokens.iter().any(|t| {
        t.range.start < offset
            && offset < t.range.end
            && matches!(t.kind, K::String | K::Comment | K::Verbatim)
    }) {
        return None;
    }
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(offset, |(i, _)| i);
    let prefix = &text[start..offset];
    let code = text[open..start].trim();
    if code == "block" {
        return Some(TwigCompletion {
            start,
            items: context::blocks(project, path, text, 0)
                .into_values()
                .filter(|s| s.name.starts_with(prefix))
                .collect(),
        });
    }
    let before = text[open..start].trim_end();
    let extensions = php::extensions(project);
    let vars = context::variables(project, path, text, offset, &extensions, 0);
    let mut items = if let Some(receiver) = before.strip_suffix('.') {
        attributes(
            project,
            &context::expression(
                project,
                context::receiver_suffix(receiver.trim()),
                &vars,
                &extensions,
            ),
            None,
        )
    } else if before.ends_with('|') {
        extensions.filters.values().cloned().collect()
    } else {
        vars.values()
            .chain(extensions.functions.values())
            .cloned()
            .collect()
    };
    items.retain(|s| s.name.starts_with(prefix));
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items.truncate(500);
    (!project.cancelled()).then_some(TwigCompletion { start, items })
}
pub fn resolve_at(
    project: &TwigProject<'_>,
    path: &Path,
    text: &str,
    offset: usize,
) -> Option<TwigSymbol> {
    if project.cancelled()
        || offset > text.len()
        || text.len() > 2 * 1024 * 1024
        || !text.is_char_boundary(offset)
    {
        return None;
    }
    let tokens = twig::tokenize(text);
    for reference in twig::template_references(text, &tokens) {
        if reference.range.start <= offset && offset <= reference.range.end {
            let target = project.template(&reference.name, path)?;
            return Some(TwigSymbol::value(
                &reference.name,
                PhpType::String,
                Some(project.location(&target.0, 0, 0)),
            ));
        }
    }
    let token = tokens.into_iter().find(|t| {
        t.range.start <= offset
            && offset <= t.range.end
            && matches!(
                t.kind,
                K::Name | K::Property | K::Function | K::Filter | K::TagName | K::String
            )
    })?;
    let raw = &text[token.range.clone()];
    let name = if token.kind == K::String {
        raw.trim_matches(['\'', '"'])
    } else {
        raw
    };
    if let Some(symbol) = context::named_symbol(project, path, text, token.range.start, name) {
        return Some(symbol);
    }
    let mut completion = complete(project, path, text, token.range.end)?;
    if let Some(symbol) = completion.items.drain(..).find(|s| s.name == name) {
        return Some(symbol);
    }
    // block()/parent() and block declarations resolve to template syntax.
    context::named_symbol(project, path, text, token.range.start, name)
}
fn attributes(project: &TwigProject<'_>, ty: &PhpType, explicit: Option<&str>) -> Vec<TwigSymbol> {
    if let PhpType::Union(parts) = ty {
        // A completion is safe only if the attribute exists on every possible receiver.
        let Some(first) = parts.first() else {
            return vec![];
        };
        let mut all = attributes(project, first, explicit);
        for p in &parts[1..] {
            let next = attributes(project, p, explicit);
            all.retain_mut(|s| {
                if let Some(other) = next.iter().find(|o| o.name == s.name) {
                    s.ty = PhpType::union([s.ty.clone(), other.ty.clone()]);
                    s.detail = format!("{}: {}", s.name, s.ty);
                    s.locations.extend(other.locations.clone());
                    true
                } else {
                    false
                }
            })
        }
        return all;
    }
    if let Some(fields) = ty.shape_fields().or_else(|| {
        if let PhpType::ObjectShape(fields) = ty {
            Some(fields.as_slice())
        } else {
            None
        }
    }) {
        return fields
            .iter()
            .filter(|(_, _, optional)| !*optional)
            .map(|(n, t, _)| {
                let mut s = TwigSymbol::value(n, t.clone(), None);
                s.callable = t.callable_signature().is_some();
                s
            })
            .collect();
    }
    let mut result = BTreeMap::new();
    let members = project.db.members(ty);
    // Twig: array key, public property, then exact/get/is/has public method.
    for m in &members {
        if m.visibility != Visibility::Public || m.is_static || m.kind != MemberKind::Property {
            continue;
        }
        if m.class
            .properties
            .iter()
            .any(|p| p.name == m.name && p.write_only)
        {
            continue;
        }
        result.insert(
            m.name.clone(),
            TwigSymbol::value(&m.name, m.ty.clone(), Some(m.location.clone())),
        );
    }
    for prefix in ["", "get", "is", "has"] {
        for m in &members {
            let Some(method) = &m.method else { continue };
            if m.visibility != Visibility::Public || m.is_static {
                continue;
            }
            if method.params.iter().any(|p| !p.has_default && !p.variadic) {
                if prefix.is_empty() && explicit.is_none() {
                    let mut symbol =
                        TwigSymbol::value(&m.name, m.ty.clone(), Some(m.location.clone()));
                    symbol.callable = true;
                    symbol.documentation = method.description.clone();
                    symbol.detail = format!(
                        "{}({}) → {}",
                        m.name,
                        method
                            .params
                            .iter()
                            .map(|p| format!("{}: {}", p.name, p.ty))
                            .collect::<Vec<_>>()
                            .join(", "),
                        m.ty
                    );
                    result.entry(m.name.clone()).or_insert(symbol);
                }
                continue;
            }
            let Some(tail) = m.name.strip_prefix(prefix) else {
                continue;
            };
            if tail.is_empty() {
                continue;
            }
            let name = if prefix.is_empty() {
                tail.to_string()
            } else {
                let mut chars = tail.chars();
                format!("{}{}", chars.next().unwrap().to_lowercase(), chars.as_str())
            };
            if explicit.is_some_and(|n| n != name) {
                continue;
            }
            result.entry(name.clone()).or_insert_with(|| {
                let mut s = TwigSymbol::value(&name, m.ty.clone(), Some(m.location.clone()));
                s.documentation = method.description.clone();
                s
            });
        }
    }
    result.into_values().collect()
}

/// Namespaced and configured default paths participate in the same string
/// completion contexts as native Twig's template-reference lexer.
fn template_completion(
    project: &TwigProject<'_>,
    text: &str,
    offset: usize,
    tokens: &[twig::TwigToken],
) -> Option<TwigCompletion> {
    let loader = project.loader.filter(|l| l.configured)?;
    let string = tokens
        .iter()
        .find(|t| t.kind == K::String && t.range.start < offset && offset < t.range.end)?;
    let index = tokens.iter().position(|t| t.range == string.range)?;
    let open = tokens[..index]
        .iter()
        .rposition(|t| matches!(t.kind, K::TagOpen | K::VarOpen | K::TagClose | K::VarClose))?;
    if matches!(tokens[open].kind, K::TagClose | K::VarClose) {
        return None;
    }
    let tag = tokens[open..index]
        .iter()
        .find(|t| t.kind == K::TagName)
        .map(|t| &text[t.range.clone()]);
    let function = tokens[open..index]
        .iter()
        .rev()
        .find(|t| t.kind == K::Function)
        .map(|t| &text[t.range.clone()]);
    let takes = tag.is_some_and(|tag| {
        matches!(
            tag,
            "extends" | "include" | "embed" | "import" | "from" | "use" | "form_theme"
        )
    }) || function.is_some_and(|f| matches!(f, "include" | "source"));
    if !takes {
        return None;
    }
    let start = string.range.start + 1;
    if offset < start {
        return None;
    }
    let prefix = &text[start..offset];
    let items = loader
        .template_names(project.templates)
        .into_iter()
        .filter(|n| n.starts_with(prefix))
        .map(|name| {
            let target = loader
                .resolve(&name, project.templates)
                .map(|t| project.location(&t.0, 0, 0));
            TwigSymbol::value(&name, PhpType::String, target)
        })
        .collect();
    Some(TwigCompletion { start, items })
}
