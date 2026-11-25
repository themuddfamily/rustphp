//! Resolved, source-aware deprecation attributes. Never instantiate an attribute
//! or evaluate project PHP. rustphp `since` gates runtime stubs only; native
//! PHP's `since` is descriptive text, not a language-level threshold.
use super::{
    db::{PhpDb, SymbolScope},
    model::Location,
    names::NameContext,
    query,
};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
use std::path::Path;
#[path = "deprecation_replacement.rs"]
mod replacement;
pub use replacement::{replacement_edit, ReplacementEdit};
#[cfg(test)]
#[path = "deprecation_tests.rs"]
mod tests;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rustphp,
    Native,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deprecation {
    pub kind: Kind,
    pub reason: Option<String>,
    pub replacement: Option<String>,
    pub since: Option<String>,
    pub location: Location,
    pub runtime_stub: bool,
    since_known: bool,
    native_minimum: (u8, u8),
}
impl Deprecation {
    pub fn active_at(&self, level: (u8, u8)) -> bool {
        if self.kind == Kind::Native {
            return level >= self.native_minimum;
        }
        if !self.runtime_stub {
            return true;
        }
        self.since_known
            && self
                .since
                .as_deref()
                .and_then(version)
                .is_some_and(|since| since <= level)
    }
    pub fn message(&self, display: &str) -> String {
        let mut message = format!("'{display}' is deprecated");
        if let Some(since) = self
            .since
            .as_ref()
            .filter(|s| !s.is_empty() && (self.runtime_stub || self.kind == Kind::Native))
        {
            message.push_str(&format!(
                " since {}{since}",
                if self.runtime_stub && self.kind == Kind::Rustphp {
                    "PHP "
                } else {
                    ""
                }
            ));
        }
        if let Some(reason) = self.reason.as_ref().filter(|s| !s.is_empty()) {
            message.push_str(&format!(": {}", reason.trim_end_matches('.')))
        }
        message
    }
    pub fn documentation(&self) -> String {
        let mut text = String::from("\n\n**Deprecated**");
        if let Some(since) = self
            .since
            .as_ref()
            .filter(|s| !s.is_empty() && (self.runtime_stub || self.kind == Kind::Native))
        {
            text.push_str(&format!(" since {since}"));
        }
        if let Some(reason) = self.reason.as_ref().filter(|s| !s.is_empty()) {
            text.push_str(&format!(": {reason}"));
        }
        if let Some(replacement) = self.replacement.as_ref().filter(|s| !s.is_empty()) {
            text.push_str("\n\nReplacement template:\n```php\n");
            text.push_str(replacement);
            text.push_str("\n```");
        }
        text
    }
}
fn version(text: &str) -> Option<(u8, u8)> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    if parts.any(|p| p.parse::<u16>().is_err()) {
        return None;
    }
    Some((major, minor))
}
pub fn declaration_node(root: &PhpSyntaxNode, range: TextRange) -> Option<PhpSyntaxNode> {
    rustphp_syntax::php::query::covering_node(root, range)
        .ancestors()
        .find(|node| {
            matches!(
                node.kind().node(),
                Some(
                    N::FunctionDecl
                        | N::MethodDecl
                        | N::ClassDecl
                        | N::InterfaceDecl
                        | N::TraitDecl
                        | N::EnumDecl
                        | N::ClassConstDecl
                        | N::ConstDecl
                        | N::PropertyDecl
                        | N::EnumCase
                        | N::Param
                )
            )
        })
}
fn arguments(attr: &ast::Attribute, names: &[&str]) -> Option<Vec<Option<String>>> {
    let mut values = vec![None; names.len()];
    let mut occupied = vec![false; names.len()];
    let mut next = 0;
    let mut named = false;
    if let Some(args) = attr.args() {
        for arg in args.args() {
            if arg.is_spread() {
                return None;
            }
            let slot = if let Some(name) = arg.name() {
                named = true;
                names.iter().position(|n| *n == name.name())?
            } else {
                if named {
                    return None;
                }
                let slot = next;
                next += 1;
                slot
            };
            if slot >= names.len() || occupied[slot] {
                return None;
            }
            occupied[slot] = true;
            let expr = arg.value()?;
            values[slot] = (expr.syntax().kind() == N::Literal)
                .then(|| super::types::decode_string(&expr.syntax().text().to_string()))
                .flatten();
            // A dynamic argument is unknown, not its source spelling. Keep a
            // sentinel distinct from an omitted default, without executing it.
            if values[slot].is_none() {
                values[slot] = Some("\0".into());
            }
        }
    }
    Some(values)
}
pub fn declaration(db: &PhpDb, location: &Location) -> Option<Deprecation> {
    let parse = db.parse(&location.path)?;
    let root = parse.syntax_node();
    let decl = declaration_node(&root, location.range)?;
    on_node(db, location, &root, &decl)
}
pub fn on_node(
    db: &PhpDb,
    location: &Location,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Option<Deprecation> {
    let names = NameContext::at(root, node.text_range().start());
    let mut found: Option<Deprecation> = None;
    for group in ast::children::<ast::AttributeGroup>(node) {
        for attr in group.attributes() {
            let name = names.resolve_class_name(&attr.name()?.syntax().text().to_string());
            let kind = if name.eq_ignore_ascii_case("reference-vendor\\reference-ide\\Deprecated") {
                Kind::Rustphp
            } else if name.eq_ignore_ascii_case("Deprecated") {
                Kind::Native
            } else {
                continue;
            };
            // Non-repeatable contracts; duplicate attributes are invalid/ambiguous.
            if let Some(previous) = &found {
                if previous.kind == kind {
                    return None;
                }
                if previous.kind == Kind::Rustphp {
                    continue;
                }
            }
            let runtime_stub = db.source().origin(&location.path) == Some(SymbolScope::Runtime);
            let native_minimum = match node.kind().node() {
                Some(N::FunctionDecl | N::MethodDecl | N::ClassConstDecl | N::EnumCase) => (8, 4),
                Some(N::TraitDecl | N::ConstDecl) => (8, 5),
                _ => {
                    if kind == Kind::Native {
                        continue;
                    }
                    (8, 4)
                }
            };
            let (reason, replace, since, since_known) = if kind == Kind::Rustphp {
                let args = arguments(&attr, &["reason", "replacement", "since"])?;
                let since = args[2].clone().or_else(|| Some("5.6".into()));
                let known = since.as_deref() != Some("\0");
                (args[0].clone(), args[1].clone(), since, known)
            } else {
                let args = arguments(&attr, &["message", "since"])?;
                (args[0].clone(), None, args[1].clone(), true)
            };
            let reason = reason.filter(|s| s != "\0");
            let replace = replace.filter(|s| s != "\0");
            let since = since.filter(|s| s != "\0");
            found = Some(Deprecation {
                kind,
                reason,
                replacement: replace,
                since,
                location: location.clone(),
                runtime_stub,
                since_known,
                native_minimum,
            });
        }
    }
    found
}
pub fn resolved_at(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    level: (u8, u8),
) -> Option<Deprecation> {
    let location = query::resolve_at(db, path, offset)?.location()?;
    declaration(db, &location).filter(|d| d.active_at(level))
}
