//! Source-only Livewire view context. No application boot, hydration, database
//! access or shared semantic overlays are used. Inputs belong to one capture.
use crate::php::{
    db::MemberKind,
    model::{Location, Visibility},
    PhpDb, PhpType,
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
#[path = "livewire_context.rs"]
mod context;
#[path = "livewire_queries.rs"]
mod queries;
#[path = "livewire_registry.rs"]
mod registry;
#[path = "livewire_single.rs"]
mod single;
pub use queries::{
    binding_context as queries_context, complete, resolve_at, this_symbol_at, BindingCompletion,
    BindingContext, BindingKind,
};
#[cfg(test)]
#[path = "livewire_tests.rs"]
mod tests;

pub struct LivewireProject<'a> {
    pub db: &'a PhpDb,
    pub root: &'a Path,
    /// Captured PHP paths, with unsaved texts installed in this private DB.
    pub php_files: &'a [PathBuf],
    pub cancellation: Option<&'a CancellationToken>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct LivewireSymbol {
    pub name: String,
    pub ty: PhpType,
    pub location: Location,
    pub detail: String,
    pub documentation: String,
    pub callable: bool,
    pub writable: bool,
}
#[derive(Clone, Debug)]
pub struct ComponentContext {
    pub class: String,
    pub location: Location,
    pub properties: BTreeMap<String, LivewireSymbol>,
    pub actions: BTreeMap<String, LivewireSymbol>,
    /// Computed values are `$this->name`, never implicit `$name` variables.
    pub computed: BTreeMap<String, LivewireSymbol>,
    pub view_bindings: BTreeMap<String, LivewireSymbol>,
    /// Captured backing declarations and configuration, for baseline consumers.
    pub sources: BTreeMap<PathBuf, String>,
}
impl LivewireProject<'_> {
    pub fn cancelled(&self) -> bool {
        self.cancellation.is_some_and(|c| c.is_cancelled())
    }
    /// A shared view belonging to distinct component classes is ambiguous.
    pub fn component_context(&self, view: &Path) -> Option<ComponentContext> {
        context::component(self, view)
    }
}
impl ComponentContext {
    pub fn bindings(&self) -> Vec<(String, PhpType)> {
        let mut out: BTreeMap<_, _> = self
            .view_bindings
            .iter()
            .map(|(n, s)| (n.clone(), s.ty.clone()))
            .collect();
        out.extend(
            self.properties
                .iter()
                .map(|(n, s)| (n.clone(), s.ty.clone())),
        );
        out.insert(
            "this".into(),
            if self.class.is_empty() {
                PhpType::ObjectShape(
                    self.properties
                        .values()
                        .chain(self.computed.values())
                        .map(|s| (s.name.clone(), s.ty.clone(), false))
                        .collect(),
                )
            } else {
                PhpType::named(&self.class)
            },
        );
        out.into_iter().collect()
    }
    pub fn variable(&self, name: &str) -> Option<&LivewireSymbol> {
        self.properties
            .get(name)
            .or_else(|| self.view_bindings.get(name))
    }
}
fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit())
}
fn action_allowed(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !matches!(n.as_str(), "render" | "mount" | "exception")
        && !n.starts_with("__")
        && !["hydrate", "dehydrate", "updating", "updated"]
            .iter()
            .any(|p| n.starts_with(p))
}
fn member_symbol(
    p: &LivewireProject<'_>,
    class: &str,
    name: &str,
    kind: MemberKind,
) -> Option<LivewireSymbol> {
    let m = p.db.member(&PhpType::named(class), kind, name)?;
    if m.is_static || m.visibility != Visibility::Public {
        return None;
    }
    Some(LivewireSymbol {
        name: m.name.clone(),
        ty: m.ty.clone(),
        location: m.location.clone(),
        detail: format!("{}::{}: {}", m.class.fqn, m.name, m.ty),
        documentation: m
            .method
            .as_ref()
            .map(|m| m.description.clone())
            .unwrap_or_default(),
        callable: kind == MemberKind::Method,
        writable: true,
    })
}

/// Computed properties augment only a request-local Blade database, never the
/// project model. Real declared properties retain precedence.
pub fn computed_extension(
    ctx: &ComponentContext,
) -> std::sync::Arc<dyn crate::php::db::PhpExtension> {
    struct Computed {
        class: String,
        location: Location,
        values: Vec<LivewireSymbol>,
    }
    impl crate::php::db::PhpExtension for Computed {
        fn augment_class(
            &self,
            _db: &PhpDb,
            class: &crate::php::model::ClassInfo,
        ) -> Option<crate::php::model::ClassInfo> {
            if !class.fqn.eq_ignore_ascii_case(&self.class) || class.location != self.location {
                return None;
            }
            let mut c = class.clone();
            for s in &self.values {
                if c.properties.iter().any(|p| p.name == s.name) {
                    continue;
                }
                c.properties.push(crate::php::model::PropertyInfo {
                    name: s.name.clone(),
                    location: s.location.clone(),
                    ty: s.ty.clone(),
                    declared: None,
                    visibility: Visibility::Public,
                    is_static: false,
                    readonly: false,
                    magic: true,
                    read_only: true,
                    write_only: false,
                    deprecated: false,
                });
            }
            Some(c)
        }
    }
    std::sync::Arc::new(Computed {
        class: ctx.class.clone(),
        location: ctx.location.clone(),
        values: ctx.computed.values().cloned().collect(),
    })
}
