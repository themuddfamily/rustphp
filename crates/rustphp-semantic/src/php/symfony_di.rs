//! Immutable Symfony DI bindings captured by the source/container providers.
//! No filesystem access and no project PHP execution in native semantic queries.
use super::{
    db::{Callee, PhpExtension},
    PhpDb, PhpType,
};
use std::collections::BTreeMap;
pub struct SymfonyDi {
    bindings: BTreeMap<String, String>,
    stamp: u64,
}
impl SymfonyDi {
    pub fn new(bindings: Vec<(String, String)>, stamp: u64) -> Self {
        Self {
            bindings: bindings.into_iter().collect(),
            stamp,
        }
    }
    // Physical inheritance is evidence even when the external interface file
    // is absent from the captured index. PHPDoc mixins are not DI contracts.
    fn declared_ancestor(db: &PhpDb, class: &str, base: &str) -> bool {
        let mut pending = vec![class.to_string()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(name) = pending.pop() {
            if name.eq_ignore_ascii_case(base) {
                return true;
            }
            if seen.len() >= 128 {
                return false;
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            if db.class_declaration_files(&name).len() != 1 {
                continue;
            }
            if let Some(declaration) = db.declared_class(&name) {
                pending.extend(declaration.parent.iter().cloned());
                pending.extend(declaration.interfaces.iter().cloned());
            }
        }
        false
    }
    fn receiver(db: &PhpDb, ty: &PhpType) -> bool {
        match ty {
            PhpType::Named { fqn, .. } => [
                "Symfony\\Component\\DependencyInjection\\ContainerInterface",
                "Symfony\\Component\\DependencyInjection\\Container",
                "Psr\\Container\\ContainerInterface",
                "Symfony\\Component\\DependencyInjection\\ServiceLocator",
            ]
            .iter()
            .any(|base| Self::declared_ancestor(db, fqn, base)),
            PhpType::Union(parts) => {
                !parts.is_empty()
                    && parts
                        .iter()
                        .all(|part| matches!(part, PhpType::Null) || Self::receiver(db, part))
            }
            PhpType::Intersection(parts) => parts.iter().any(|part| Self::receiver(db, part)),
            _ => false,
        }
    }
}
impl PhpExtension for SymfonyDi {
    fn call_type(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        _args: &[PhpType],
    ) -> Option<PhpType> {
        let Callee::Method { receiver, name } = callee else {
            return None;
        };
        if !name.eq_ignore_ascii_case("get") || !Self::receiver(db, receiver) {
            return None;
        }
        let class = self.bindings.get(literal?)?;
        // Resolve through the captured project DB, including its unsaved overlays.
        db.declared_class(class)
            .map(|declaration| PhpType::named(declaration.fqn.clone()))
    }
    fn stamp(&self) -> u64 {
        self.stamp
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;
    #[test]
    fn physical_unindexed_interfaces_work_without_promoting_doc_mixins_or_cycles() {
        let source = MemorySource::new();
        source.insert(
            "/p/contracts.php",
            r#"<?php namespace App;
class Base implements \Psr\Container\ContainerInterface {}
class Child extends Base {}
/** @mixin \Psr\Container\ContainerInterface */ class Documented {}
class CycleA extends CycleB {} class CycleB extends CycleA {}
"#,
        );
        let db = PhpDb::new(Arc::new(source));
        assert!(SymfonyDi::receiver(&db, &PhpType::named("App\\Child")));
        assert!(!SymfonyDi::receiver(
            &db,
            &PhpType::named("App\\Documented")
        ));
        assert!(!SymfonyDi::receiver(&db, &PhpType::named("App\\CycleA")));
        db.set_overlay(
            "/p/contracts.php",
            "<?php namespace App; class Base {} class Child extends Base {}",
        );
        assert!(!SymfonyDi::receiver(&db, &PhpType::named("App\\Child")));
    }

    #[test]
    fn exact_ids_aliases_and_confirmed_container_receivers_preserve_other_get_calls() {
        let source = MemorySource::new();
        source.insert("/p/c.php","<?php namespace App;class Mailer{} class Other{function get(string $id):int{return 1;}} class Container implements \\Psr\\Container\\ContainerInterface {function get($id):mixed{}} ");
        let db = PhpDb::new(Arc::new(source));
        let extension = SymfonyDi::new(
            vec![
                ("mailer".into(), "App\\Mailer".into()),
                ("App\\Mailer".into(), "App\\Mailer".into()),
            ],
            17,
        );
        for receiver in [
            PhpType::named("App\\Container"),
            PhpType::named("Psr\\Container\\ContainerInterface"),
        ] {
            assert_eq!(
                extension.call_type(
                    &db,
                    &Callee::Method {
                        receiver: &receiver,
                        name: "get"
                    },
                    Some("mailer"),
                    &[]
                ),
                Some(PhpType::named("App\\Mailer"))
            );
        }
        let receiver = PhpType::named("App\\Other");
        assert!(extension
            .call_type(
                &db,
                &Callee::Method {
                    receiver: &receiver,
                    name: "get"
                },
                Some("mailer"),
                &[]
            )
            .is_none());
        assert!(extension
            .call_type(&db, &Callee::Function("get"), Some("mailer"), &[])
            .is_none());
        assert_eq!(extension.stamp(), 17);
    }
}
