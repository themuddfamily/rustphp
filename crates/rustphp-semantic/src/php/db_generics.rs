//! Shared strict generic relation. Unknown symbols, raw arguments, ambiguous
//! inheritance and exhausted budgets never become a false compatibility proof.
use super::{PhpDb, PhpType};
use crate::php::{
    model::ClassKind,
    phpdoc::{bind_template_arguments, TemplateDeclaration},
    types::{self, TemplateVariance as V},
};
impl PhpDb {
    pub fn class_template_declarations(&self, fqn: &str) -> Vec<TemplateDeclaration> {
        let Some(class) = self.class(fqn) else {
            return Vec::new();
        };
        let native = self
            .file_model(&class.location.path)
            .and_then(|model| {
                model
                    .class_template_declarations
                    .get(&class.location)
                    .cloned()
            })
            .unwrap_or_default();
        if native.is_empty() {
            self.model_helper_templates(fqn)
        } else {
            native
        }
    }
    pub fn template_argument_variance(&self, fqn: &str, index: usize) -> Option<V> {
        self.class_template_declarations(fqn)
            .get(index)
            .map(|declaration| declaration.variance)
    }
    pub fn generic_compatible(&self, value: &PhpType, target: &PhpType) -> Option<bool> {
        relation(self, value, target, 0, &mut 4096)
    }
}
fn all(relations: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut result = Some(true);
    for relation in relations {
        match relation {
            Some(false) => return Some(false),
            None => result = None,
            _ => {}
        }
    }
    result
}
fn any(relations: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut result = Some(false);
    for relation in relations {
        match relation {
            Some(true) => return Some(true),
            None => result = None,
            _ => {}
        }
    }
    result
}
fn relation(
    db: &PhpDb,
    value: &PhpType,
    target: &PhpType,
    depth: u8,
    budget: &mut usize,
) -> Option<bool> {
    use PhpType as P;
    if depth >= 48 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    if value.contains_dependent() || target.contains_dependent() {
        let context = types::DependentContext {
            preserve_unbound: true,
            ..Default::default()
        };
        let a = db.evaluate_dependent_type(value, &context);
        let b = db.evaluate_dependent_type(target, &context);
        if &a != value || &b != target {
            return relation(db, &a, &b, depth + 1, budget);
        }
    }
    if matches!(value, P::Mixed | P::Template(_)) || matches!(target, P::Template(_)) {
        return None;
    }
    if matches!(target, P::Mixed) {
        return Some(true);
    }
    if let Some(relation) = db.enum_case_compatible(value, target) {
        return Some(relation);
    }
    if let Some(relation) = types::scalar_compatible(value, target) {
        return Some(relation);
    }
    if let P::Union(items) = value {
        return all(items
            .iter()
            .map(|item| relation(db, item, target, depth + 1, budget)));
    }
    if let P::Union(items) = target {
        return any(items
            .iter()
            .map(|item| relation(db, value, item, depth + 1, budget)));
    }
    if let P::Intersection(items) = target {
        return all(items
            .iter()
            .map(|item| relation(db, value, item, depth + 1, budget)));
    }
    if let P::Intersection(items) = value {
        return any(items
            .iter()
            .map(|item| relation(db, item, target, depth + 1, budget)));
    }
    // Collection refinements must remain authoritative, rather than falling
    // through to permissive erased Array/Shape compatibility.
    if value.collection_view().is_some() && target.collection_view().is_some() {
        return types::collection_compatible(value, target, |v, t| {
            relation(db, v, t, depth + 1, budget)
        });
    }
    if let P::AnonymousClass(id) = value {
        if db.anonymous_class(id).is_none() {
            return None;
        }
        return relation(
            db,
            &P::Named {
                fqn: id.key().into(),
                args: Vec::new(),
            },
            target,
            depth + 1,
            budget,
        );
    }
    if let P::AnonymousClass(id) = target {
        if db.anonymous_class(id).is_none() {
            return None;
        }
        return relation(
            db,
            value,
            &P::Named {
                fqn: id.key().into(),
                args: Vec::new(),
            },
            depth + 1,
            budget,
        );
    }
    match (value, target) {
        (
            P::Named { fqn, args },
            P::Named {
                fqn: target_fqn,
                args: expected,
            },
        ) => {
            let source = db.class(fqn)?;
            let target_class = db.class(target_fqn)?;
            if source.kind == ClassKind::Trait || target_class.kind == ClassKind::Trait {
                return None;
            }
            if expected.len() > target_class.templates.len() || args.len() > source.templates.len()
            {
                return None;
            }
            // Unlike member lookup, nominal traversal never follows @mixin or
            // trait-use edges, and retains distinct diamond instantiations.
            let mut queue = vec![(fqn.clone(), args.clone(), 0usize)];
            let mut seen = Vec::new();
            let mut matches = Vec::new();
            let mut unresolved = false;
            while let Some((name, args, level)) = queue.pop() {
                if level > 48 || *budget == 0 {
                    return None;
                }
                *budget -= 1;
                if seen.contains(&(name.to_ascii_lowercase(), args.clone())) {
                    continue;
                }
                seen.push((name.to_ascii_lowercase(), args.clone()));
                let Some(class) = db.class(&name) else {
                    unresolved = true;
                    continue;
                };
                let bindings = bind_template_arguments(&class.templates, &args);
                if class.fqn.eq_ignore_ascii_case(target_fqn) {
                    matches.push(bindings);
                    continue;
                }
                for parent in class.parent.iter().chain(&class.interfaces) {
                    let arguments = class
                        .supertype_args
                        .iter()
                        .find(|(fqn, _)| fqn.eq_ignore_ascii_case(parent))
                        .map(|(_, args)| {
                            args.iter()
                                .map(|argument| argument.substitute(None, &bindings))
                                .collect()
                        })
                        .unwrap_or_default();
                    queue.push((parent.clone(), arguments, level + 1));
                }
            }
            if matches.is_empty() {
                return if unresolved { None } else { Some(false) };
            }
            if expected.is_empty() {
                return Some(true);
            }
            if unresolved
                || matches
                    .iter()
                    .skip(1)
                    .any(|bindings| bindings != &matches[0])
            {
                return None;
            }
            let bindings = &matches[0];
            all(expected
                .iter()
                .zip(&target_class.templates)
                .enumerate()
                .map(|(index, (expected, (name, _)))| {
                    let actual = &bindings.iter().find(|(bound, _)| bound == name)?.1;
                    match db.template_argument_variance(target_fqn, index)? {
                        V::Covariant => relation(db, actual, expected, depth + 1, budget),
                        V::Contravariant => relation(db, expected, actual, depth + 1, budget),
                        V::Invariant => {
                            let forward = relation(db, actual, expected, depth + 1, budget);
                            let reverse = relation(db, expected, actual, depth + 1, budget);
                            all([forward, reverse])
                        }
                    }
                }))
        }
        (P::CallableSignature(value), P::CallableSignature(target)) => {
            types::callable_compatible(value, target, |v, t| relation(db, v, t, depth + 1, budget))
        }
        (P::CallableSignature(_), P::Callable) => Some(true),
        (P::Named { .. } | P::ObjectShape(_), P::Object) => Some(true),
        (P::ClassString(Some(value)), P::ClassString(Some(target))) => {
            relation(db, value, target, depth + 1, budget)
        }
        (P::ClassString(_), P::ClassString(None)) => Some(true),
        (
            _,
            P::Iterable {
                key,
                value: target_value,
            },
        ) if value.collection_view().is_some() => {
            let (actual_key, actual_value) = value.iteration();
            let keys = relation(db, &actual_key, key, depth + 1, budget);
            let values = relation(db, &actual_value, target_value, depth + 1, budget);
            all([keys, values])
        }
        (
            P::Iterable { key, value },
            P::Iterable {
                key: target_key,
                value: target_value,
            },
        ) => {
            let keys = relation(db, key, target_key, depth + 1, budget);
            let values = relation(db, value, target_value, depth + 1, budget);
            all([keys, values])
        }
        _ if value == target => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::MemorySource;
    use std::sync::Arc;
    fn database() -> PhpDb {
        let source = MemorySource::new();
        source.insert(
            "/p/generics.php",
            r#"<?php
class Animal {} final class Dog extends Animal {} final class Cat extends Animal {}
/**
 * @template T */ class Box {}
/**
 * @template-covariant T */ interface Producer {}
/**
 * @template-contravariant T */ interface Consumer {}
/**
 * @template U
 * @implements Producer<U> */ class Derived implements Producer {}
/**
 * @template U
 * @extends Derived<U> */ class Deep extends Derived {}
/**
 * @mixin Producer<Dog> */ class Pretend {}
/**
 * @extends Producer<Dog> */ interface Left extends Producer {}
/**
 * @extends Producer<Cat> */ interface Right extends Producer {}
class Diamond implements Left,Right {}
/**
 * @template-covariant T */ trait Shared {}
"#,
        );
        PhpDb::new(Arc::new(source))
    }
    fn named(name: &str, arg: &str) -> PhpType {
        PhpType::Named {
            fqn: name.into(),
            args: vec![PhpType::named(arg)],
        }
    }
    #[test]
    fn declared_variance_controls_both_directions_and_invariant_rejection() {
        let db = database();
        for (name, forward, reverse) in [
            ("Producer", Some(true), Some(false)),
            ("Consumer", Some(false), Some(true)),
            ("Box", Some(false), Some(false)),
        ] {
            assert_eq!(
                db.generic_compatible(&named(name, "Dog"), &named(name, "Animal")),
                forward
            );
            assert_eq!(
                db.generic_compatible(&named(name, "Animal"), &named(name, "Dog")),
                reverse
            );
        }
        assert_eq!(
            db.template_argument_variance("Shared", 0),
            Some(V::Covariant)
        );
    }
    #[test]
    fn inherited_arguments_substitute_but_mixins_raw_unknown_and_diamonds_do_not_prove() {
        let db = database();
        assert_eq!(
            db.generic_compatible(&named("Deep", "Dog"), &named("Producer", "Animal")),
            Some(true)
        );
        assert_eq!(
            db.generic_compatible(&PhpType::named("Pretend"), &named("Producer", "Animal")),
            Some(false)
        );
        assert_eq!(
            db.generic_compatible(&PhpType::named("Producer"), &named("Producer", "Animal")),
            None
        );
        assert_eq!(
            db.generic_compatible(&named("Missing", "Dog"), &named("Producer", "Animal")),
            None
        );
        assert_eq!(
            db.generic_compatible(&PhpType::named("Diamond"), &named("Producer", "Animal")),
            None
        );
    }
    #[test]
    fn overlays_invalidate_variance_metadata_and_keep_source_slots() {
        let db = database();
        let path = std::path::Path::new("/p/generics.php");
        db.set_overlay(
            path.to_path_buf(),
            "<?php class Animal{} final class Dog extends Animal{} /**
 * @template-contravariant T */ interface Producer{}",
        );
        assert_eq!(
            db.template_argument_variance("Producer", 0),
            Some(V::Contravariant)
        );
        assert_eq!(
            db.generic_compatible(&named("Producer", "Dog"), &named("Producer", "Animal")),
            Some(false)
        );
    }
}

#[cfg(test)]
mod origin_fixtures {
    use super::super::{MemorySource, PhpSource, SymbolScope, WithoutMeta};
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
    };
    struct RuntimeSource(MemorySource);
    impl PhpSource for RuntimeSource {
        fn origin(&self, path: &Path) -> Option<SymbolScope> {
            (path == Path::new("/p/exact.php")).then_some(SymbolScope::Runtime)
        }
        fn class_files(&self, name: &str) -> Vec<PathBuf> {
            self.0.class_files(name)
        }
        fn function_files(&self, name: &str) -> Vec<PathBuf> {
            self.0.function_files(name)
        }
        fn constant_files(&self, name: &str) -> Vec<PathBuf> {
            self.0.constant_files(name)
        }
        fn read(&self, path: &Path) -> Option<Arc<str>> {
            self.0.read(path)
        }
    }
    #[test]
    fn meta_filter_preserves_exact_provenance_and_memory_has_no_runtime_claim() {
        let source = WithoutMeta(Arc::new(RuntimeSource(MemorySource::new())));
        assert_eq!(
            source.origin(Path::new("/p/exact.php")),
            Some(SymbolScope::Runtime)
        );
        assert_eq!(
            source.origin(Path::new("/looks/like/rustphp-stubs/Deprecated.php")),
            None
        );
        assert_eq!(MemorySource::new().origin(Path::new("/p/exact.php")), None);
    }
}
