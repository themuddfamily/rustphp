//! Reference cells are flow state, never encoded as variable names or PHP types.
use super::*;
use std::{collections::BTreeSet, ops::Deref};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ReferenceKey {
    Literal(String),
    Append,
    Any,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ReferencePlace {
    pub root: String,
    pub keys: Vec<ReferenceKey>,
}
impl ReferencePlace {
    pub fn local(root: String) -> Self {
        Self {
            root,
            keys: Vec::new(),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Env {
    values: FxHashMap<String, PhpType>,
    must: BTreeSet<(ReferencePlace, ReferencePlace)>,
    may: BTreeSet<(ReferencePlace, ReferencePlace)>,
    exposed: BTreeSet<String>,
    unknown: bool,
    definitions: FxHashMap<String, DefinitionState>,
    unknown_symbols: bool,
    preserve_definitions: bool,
    /// Variables holding a first-class callable (`$f = check(...)`): the
    /// creating expression, so its PHPDoc assertion contract applies to
    /// `$f($x)`. Any write to the variable forgets it.
    callable_origins: FxHashMap<String, TextRange>,
}
impl Deref for Env {
    type Target = FxHashMap<String, PhpType>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl FromIterator<(String, PhpType)> for Env {
    fn from_iter<T: IntoIterator<Item = (String, PhpType)>>(items: T) -> Self {
        let mut env = Self::default();
        for (name, ty) in items {
            env.insert(name, ty);
        }
        env
    }
}
impl IntoIterator for Env {
    type Item = (String, PhpType);
    type IntoIter = std::collections::hash_map::IntoIter<String, PhpType>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}
impl<'a> IntoIterator for &'a Env {
    type Item = (&'a String, &'a PhpType);
    type IntoIter = std::collections::hash_map::Iter<'a, String, PhpType>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}
fn pair(a: ReferencePlace, b: ReferencePlace) -> (ReferencePlace, ReferencePlace) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}
impl Env {
    pub fn definition(&self, name: &str) -> DefinitionState {
        self.definitions
            .get(name)
            .copied()
            .unwrap_or(if self.unknown_symbols {
                DefinitionState::Unknown
            } else {
                DefinitionState::Undefined
            })
    }
    pub fn set_definition(&mut self, name: String, state: DefinitionState) {
        self.definitions.insert(name, state);
    }
    pub fn refine(&mut self, name: String, ty: PhpType) -> Option<PhpType> {
        let old = self.preserve_definitions;
        self.preserve_definitions = true;
        let result = self.insert(name, ty);
        self.preserve_definitions = old;
        result
    }
    pub fn unknown_symbols(&mut self, can_unset: bool) {
        self.unknown_symbol_definitions(can_unset);
        self.invalidate_where(|name| name != "this");
    }
    pub(super) fn unknown_symbol_definitions(&mut self, can_unset: bool) {
        self.unknown_symbols = true;
        for (name, definition) in &mut self.definitions {
            if name != "this" && (can_unset || *definition != DefinitionState::Defined) {
                *definition = DefinitionState::Unknown;
            }
        }
    }
    pub fn merge_definitions(&mut self, envs: &[Env]) {
        let names = envs
            .iter()
            .flat_map(|env| env.definitions.keys().chain(env.values.keys()))
            .cloned()
            .collect::<BTreeSet<_>>();
        self.unknown_symbols = envs.iter().any(|env| env.unknown_symbols);
        self.definitions.clear();
        for name in names {
            let mut states = envs.iter().map(|env| env.definition(&name));
            if let Some(first) = states.next() {
                let joined = states.fold(first, DefinitionState::join);
                self.definitions.insert(name, joined);
            }
        }
    }
    fn related(&self, place: &ReferencePlace, definite: bool) -> BTreeSet<ReferencePlace> {
        let mut found = BTreeSet::from([place.clone()]);
        let edges = if definite { &self.must } else { &self.may };
        let mut exhausted = false;
        for _ in 0..128 {
            let before = found.len();
            let current: Vec<_> = found.iter().cloned().collect();
            for place in current {
                for (a, b) in edges {
                    for (from, to) in [(a, b), (b, a)] {
                        if place.root == from.root && place.keys.starts_with(&from.keys) {
                            let mut alias = to.clone();
                            alias.keys.extend_from_slice(&place.keys[from.keys.len()..]);
                            if alias.keys.len() <= 8 && found.len() < 128 {
                                found.insert(alias);
                            } else {
                                exhausted = true;
                            }
                        }
                    }
                }
            }
            if before == found.len() {
                break;
            }
        }
        if exhausted && !definite {
            found.extend(self.endpoints());
        }

        found
    }
    fn check_budget(&mut self) {
        if self.may.len() > 512 || self.must.len() > 512 {
            self.may.clear();
            self.must.clear();
            self.unknown = true;
            self.values.values_mut().for_each(|ty| *ty = PhpType::Mixed);
        }
    }
    fn endpoints(&self) -> BTreeSet<ReferencePlace> {
        self.may
            .iter()
            .flat_map(|(a, b)| [a.clone(), b.clone()])
            .collect()
    }
    pub(super) fn reference_value(&self, place: &ReferencePlace) -> PhpType {
        self.read(place)
    }
    fn read(&self, place: &ReferencePlace) -> PhpType {
        let mut ty = self
            .values
            .get(&place.root)
            .cloned()
            .unwrap_or(PhpType::Mixed);
        for key in &place.keys {
            ty = PhpType::union(ty.members().into_iter().map(|ty| {
                let Some(facts) = ty.collection_view() else {
                    return PhpType::Mixed;
                };
                let ReferenceKey::Literal(key) = key else {
                    return facts.iteration().1;
                };
                if let Some(fields) = facts.array.shape_fields() {
                    if let Some((_, value, optional)) =
                        fields.iter().find(|(name, _, _)| name == key)
                    {
                        return if *optional {
                            PhpType::nullable(value.clone())
                        } else {
                            value.clone()
                        };
                    }
                    if facts.tail.is_none() {
                        return PhpType::Null;
                    }
                }
                facts.iteration().1
            }));
        }
        ty
    }
    pub(super) fn set_callable_origin(&mut self, name: String, origin: TextRange) {
        self.callable_origins.insert(name, origin);
    }
    pub(super) fn callable_origin(&self, name: &str) -> Option<TextRange> {
        self.callable_origins.get(name).copied()
    }
    /// Origins survive a join only when every path agrees on them.
    pub(super) fn merge_callable_origins(&mut self, envs: &[Env]) {
        self.callable_origins = envs
            .first()
            .map(|first| {
                first
                    .callable_origins
                    .iter()
                    .filter(|(name, origin)| {
                        envs.iter()
                            .all(|env| env.callable_origins.get(*name) == Some(*origin))
                    })
                    .map(|(name, origin)| (name.clone(), *origin))
                    .collect()
            })
            .unwrap_or_default();
    }
    fn set(&mut self, place: &ReferencePlace, ty: PhpType) {
        self.callable_origins.remove(&place.root);
        fn write(current: PhpType, keys: &[ReferenceKey], ty: PhpType) -> PhpType {
            let Some((key, tail)) = keys.split_first() else {
                return ty;
            };
            let key_type = match key {
                ReferenceKey::Literal(key) => Some(super::super::types::shape_key(key)),
                ReferenceKey::Append => None,
                ReferenceKey::Any => Some(PhpType::Mixed),
            };
            if matches!(
                current,
                PhpType::String
                    | PhpType::StringLiteral(_)
                    | PhpType::NonEmptyString
                    | PhpType::NonFalsyString
            ) {
                // Offset writes never turn an existing string into an array.
                // Invalid append/nested/key operations leave its kind intact;
                // legal byte replacement loses exact contents and length.
                return match key {
                    ReferenceKey::Literal(key)
                        if tail.is_empty() && key.trim().parse::<i64>().is_ok() =>
                    {
                        PhpType::String
                    }
                    ReferenceKey::Any if tail.is_empty() => PhpType::String,
                    _ => current,
                };
            }
            let old = match key {
                ReferenceKey::Literal(key) => current.element(Some(key)),
                _ => PhpType::Null,
            };
            let mut facts = match current.collection_view() {
                Some(facts) => facts,
                None if current == PhpType::Null => super::super::types::ArrayFacts::empty(),
                None => return PhpType::Mixed,
            };
            facts = facts.write(key_type.as_ref(), write(old, tail, ty));
            facts.into_type()
        }
        let current = self
            .values
            .get(&place.root)
            .cloned()
            .unwrap_or(PhpType::Null);
        self.values
            .insert(place.root.clone(), write(current, &place.keys, ty));
        if !self.preserve_definitions {
            self.definitions
                .insert(place.root.clone(), DefinitionState::Defined);
        }
    }
    fn propagate(&mut self, place: &ReferencePlace, ty: PhpType) {
        let must = self.related(place, true);
        let may = self.related(place, false);
        if self.unknown {
            for (name, value) in &mut self.values {
                if name != &place.root && name != "this" {
                    *value = PhpType::Mixed;
                }
            }
        }
        for alias in may.difference(&must) {
            let old = self.read(alias);
            let definition = self.definition(&alias.root);
            self.set(alias, PhpType::union([old, ty.clone()]));
            if !self.preserve_definitions {
                self.definitions.insert(
                    alias.root.clone(),
                    definition.join(DefinitionState::Defined),
                );
            }
        }
        for alias in must {
            self.set(&alias, ty.clone());
        }
    }
    /// A fact update (including an in-place collection operation) retains cell
    /// addresses. Assignment replacing a container uses `replace` instead.
    pub fn insert(&mut self, name: String, ty: PhpType) -> Option<PhpType> {
        let old = self.values.get(&name).cloned();
        let children: Vec<_> = self
            .endpoints()
            .into_iter()
            .filter(|place| !place.keys.is_empty())
            .map(|place| {
                let value = self.read(&place);
                (place, value)
            })
            .collect();
        self.propagate(&ReferencePlace::local(name), ty);
        for (place, old) in children {
            let value = self.read(&place);
            if value != old {
                self.propagate(&place, value);
            }
        }
        old
    }
    pub fn declare(&mut self, name: String, ty: PhpType) {
        self.materialize();
        self.detach_address(&ReferencePlace::local(name.clone()));
        self.insert(name, ty);
    }
    fn materialize(&mut self) {
        let endpoints = self.endpoints();
        for place in endpoints {
            for definite in [true, false] {
                let related: Vec<_> = self.related(&place, definite).into_iter().collect();
                for (index, a) in related.iter().enumerate() {
                    for b in related.iter().skip(index + 1) {
                        let edge = pair(a.clone(), b.clone());
                        self.may.insert(edge.clone());
                        if definite {
                            self.must.insert(edge);
                        }
                        if self.may.len() > 512 || self.must.len() > 512 {
                            self.check_budget();
                            return;
                        }
                    }
                }
            }
        }
    }
    fn detach_address(&mut self, place: &ReferencePlace) {
        let removed: Vec<_> = self
            .endpoints()
            .into_iter()
            .filter(|child| {
                child.root == place.root && child.keys.starts_with(&place.keys)
                    || place.keys.is_empty() && child.root.starts_with(&format!("{}->", place.root))
            })
            .collect();
        for child in removed {
            self.detach(&child);
        }
    }
    pub fn replace(&mut self, name: String, ty: PhpType) {
        self.detach_descendants(&ReferencePlace::local(name.clone()));
        // Remembered method results on the replaced object no longer apply.
        let prefix = format!("{name}->");
        self.forget_where(|key| key.ends_with("()") && key.starts_with(&prefix));
        self.insert(name, ty);
    }
    pub(super) fn write_place(&mut self, place: &ReferencePlace, ty: PhpType) {
        self.detach_descendants(place);
        self.propagate(place, ty);
    }
    fn detach_descendants(&mut self, place: &ReferencePlace) {
        let must = self.related(place, true);
        let may = self.related(place, false);
        let mut definite = Vec::new();
        let mut possible = Vec::new();
        for child in self.endpoints() {
            let descendant = |parent: &ReferencePlace| {
                child.root == parent.root
                    && child.keys.starts_with(&parent.keys)
                    && child.keys.len() > parent.keys.len()
                    || parent.keys.is_empty()
                        && child.root.starts_with(&format!("{}->", parent.root))
            };
            if must.iter().any(descendant) {
                definite.push(child);
            } else if may.iter().any(descendant) {
                possible.push(child);
            }
        }
        for child in definite {
            self.detach(&child);
        }
        for child in possible {
            self.must.retain(|(a, b)| a != &child && b != &child);
        }
    }
    fn detach(&mut self, place: &ReferencePlace) {
        self.must.retain(|(a, b)| a != place && b != place);
        self.may.retain(|(a, b)| a != place && b != place);
    }
    pub fn remove(&mut self, name: &str) -> Option<PhpType> {
        self.materialize();
        self.detach_address(&ReferencePlace::local(name.into()));
        self.exposed.remove(name);
        self.definitions
            .insert(name.into(), DefinitionState::Undefined);
        self.values.remove(name)
    }
    pub(super) fn unset_place(&mut self, place: &ReferencePlace) {
        self.materialize();
        if let Some((last, prefix)) = place.keys.split_last() {
            let parent = ReferencePlace {
                root: place.root.clone(),
                keys: prefix.to_vec(),
            };
            for mut parent in self.related(&parent, true) {
                parent.keys.push(last.clone());
                self.detach_address(&parent);
            }
        } else {
            self.detach_address(place);
        }
    }
    pub(super) fn bind(&mut self, left: ReferencePlace, right: ReferencePlace) {
        if left.keys.len() > 8
            || right.keys.len() > 8
            || left.root == right.root
                && left.keys != right.keys
                && (left.keys.starts_with(&right.keys) || right.keys.starts_with(&left.keys))
        {
            self.unknown_binding();
            return;
        }
        let ty = match self.definition(&right.root) {
            DefinitionState::Undefined => PhpType::Null,
            DefinitionState::MaybeUndefined => PhpType::nullable(self.read(&right)),
            DefinitionState::Unknown => PhpType::Mixed,
            DefinitionState::Defined => self.read(&right),
        };
        if left == right {
            self.set(&right, ty);
            return;
        }
        self.materialize();
        self.detach_address(&left);
        let must = self.related(&right, true);
        let may = self.related(&right, false);
        for alias in must {
            if alias != left {
                self.must.insert(pair(left.clone(), alias));
            }
        }
        for alias in may {
            if alias != left {
                self.may.insert(pair(left.clone(), alias));
            }
        }
        self.set(&right, ty.clone());
        self.set(&left, ty);
        self.check_budget();
    }
    pub(super) fn refine_place(&mut self, place: &ReferencePlace, ty: PhpType) {
        let old = self.preserve_definitions;
        self.preserve_definitions = true;
        self.write_place(place, ty);
        self.preserve_definitions = old;
    }
    pub(super) fn invalidate_place(&mut self, place: &ReferencePlace) {
        // A callee may replace the referenced cell and thereby detach any
        // nested slots. A wide value is safe on both normal and throw paths.
        self.refine_place(place, PhpType::Mixed);
    }
    pub fn expose(&mut self, name: String) {
        self.exposed.insert(name);
    }
    pub fn unknown_binding(&mut self) {
        self.unknown = true;
        self.must.clear();
        self.invalidate_where(|name| name != "this");
    }
    pub fn invalidate_where(&mut self, mut predicate: impl FnMut(&str) -> bool) {
        let names: Vec<_> = self
            .values
            .keys()
            .filter(|name| predicate(name))
            .cloned()
            .collect();
        for name in names {
            self.refine(name, PhpType::Mixed);
        }
    }
    /// Drop derived facts outright (no cell, alias or definition state).
    pub(super) fn forget_where(&mut self, mut predicate: impl FnMut(&str) -> bool) {
        self.values.retain(|name, _| !predicate(name));
    }
    pub fn invalidate_exposed(&mut self) {
        if self.unknown {
            self.invalidate_where(|name| name != "this");
        }
        for name in self.exposed.clone() {
            self.refine(name, PhpType::Mixed);
        }
    }
    pub(super) fn same_cell(&self, a: &ReferencePlace, b: &ReferencePlace) -> bool {
        self.related(a, true).contains(b)
    }
    pub(super) fn nested_references(&self, place: &ReferencePlace) -> Vec<ReferencePlace> {
        self.endpoints()
            .into_iter()
            .filter(|child| {
                self.related(child, false).iter().any(|child| {
                    child.root == place.root
                        && child.keys.starts_with(&place.keys)
                        && child.keys.len() > place.keys.len()
                })
            })
            .collect()
    }
    pub(super) fn invalidate_contained_references(&mut self, call: &PhpSyntaxNode) {
        for argument in call_args(call) {
            if let Some(source) = place(&argument) {
                for child in self.nested_references(&source) {
                    self.invalidate_place(&child);
                }
            }
        }
    }
    pub fn collection_mutation(&mut self, name: String, ty: PhpType) {
        // Reindex/removal operations preserve reference cells but may change
        // their keys. Keep a possible element relation instead of treating a
        // missing old key as a write of null through the reference.
        let children: Vec<_> = self
            .endpoints()
            .into_iter()
            .filter(|place| place.root == name && !place.keys.is_empty())
            .collect();
        for child in children {
            let others = self.related(&child, false);
            self.detach(&child);
            let wildcard = ReferencePlace {
                root: name.clone(),
                keys: vec![ReferenceKey::Any],
            };
            for other in others {
                if other != child && other != wildcard {
                    self.may.insert(pair(wildcard.clone(), other));
                }
            }
        }
        self.insert(name, ty);
        self.check_budget();
    }
    pub fn possible_aliases(&mut self, names: &[String]) {
        for (index, a) in names.iter().enumerate() {
            for b in names.iter().skip(index + 1) {
                self.may.insert(pair(
                    ReferencePlace::local(a.clone()),
                    ReferencePlace::local(b.clone()),
                ));
            }
        }
        self.check_budget();
    }
    pub fn merge_references(&mut self, envs: &[Env]) {
        let Some(first) = envs.first() else {
            return;
        };
        self.must = first.must.clone();
        for env in envs {
            self.must.retain(|edge| env.must.contains(edge));
            self.may.extend(env.may.iter().cloned());
            self.exposed.extend(env.exposed.iter().cloned());
            self.unknown |= env.unknown;
        }
        self.check_budget();
        if self.unknown {
            let missing: Vec<_> = self
                .values
                .keys()
                .filter(|name| envs.iter().any(|env| !env.contains_key(*name)))
                .cloned()
                .collect();
            for name in missing {
                self.values.insert(name, PhpType::Mixed);
            }
        }
    }
}
/// Only syntactically stable places are used as definite reference addresses.
pub(super) fn place(node: &PhpSyntaxNode) -> Option<ReferencePlace> {
    if let Some(root) = place_key(node) {
        return Some(ReferencePlace::local(root));
    }
    if kind(node) == Some(N::ArrayDimFetch) {
        let parts = exprs(node);
        let mut base = place(parts.first()?)?;
        let expression = ast::Expr::cast(parts.get(1)?.clone())?;
        let key = super::super::types::array_key(&super::super::model::literal_type(&expression))?;
        base.keys.push(ReferenceKey::Literal(key));
        return Some(base);
    }
    None
}

impl Analyzer<'_> {
    pub(super) fn invalidate_unknown_arguments(&self, call: &PhpSyntaxNode, env: &mut Env) {
        env.invalidate_exposed();
        for argument in call_args(call) {
            if let Some(places) = self.variable_places(&argument, env) {
                for place in places {
                    env.invalidate_place(&place);
                }
            } else if matches!(
                kind(&argument),
                Some(
                    N::VariableVariable
                        | N::ArrayDimFetch
                        | N::PropertyFetch
                        | N::StaticPropertyFetch
                )
            ) {
                env.unknown_binding();
            }
        }
    }
}

#[cfg(test)]
#[path = "infer_references_tests.rs"]
mod tests;
