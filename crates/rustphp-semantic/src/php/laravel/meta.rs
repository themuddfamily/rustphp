//! Container typing: `app('cache')` / `resolve()` / `App::make()` /
//! `app()->make()` typed by the container bindings, and global facade
//! aliases (`\Route::get()` without an import). `.reference-ide.meta.php`
//! overrides are read by `crate::php::meta` for every project.

use std::path::Path;

use super::facades::Container;
use crate::php::db::{Callee, PhpDb, PhpExtension};
use crate::php::model::ClassInfo;
use crate::php::types::PhpType;

/// The Laravel container extension.
pub struct LaravelMeta {
    pub container: Container,
}

impl LaravelMeta {
    /// Reads the container of the application at `root`.
    pub fn load(root: &Path) -> LaravelMeta {
        LaravelMeta {
            container: Container::load(root),
        }
    }

    fn class_type(db: &PhpDb, name: &str) -> Option<PhpType> {
        db.declared_class(name)
            .map(|c| PhpType::named(c.fqn.clone()))
    }

    /// The type a container abstract resolves to.
    fn resolved(&self, db: &PhpDb, abstract_: &str) -> Option<PhpType> {
        self.container
            .resolve(abstract_)
            .iter()
            .find_map(|class| Self::class_type(db, class))
    }
}

const CONTAINER_CLASSES: &[&str] = &[
    "Illuminate\\Contracts\\Container\\Container",
    "Illuminate\\Container\\Container",
    "Illuminate\\Support\\Facades\\App",
];

impl PhpExtension for LaravelMeta {
    fn call_type(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        _args: &[PhpType],
    ) -> Option<PhpType> {
        let container_call = match callee {
            Callee::Function(name) => {
                matches!(name.to_ascii_lowercase().as_str(), "app" | "resolve")
            }
            Callee::Method { receiver, name } => {
                let class = receiver.class_names().first()?.to_string();
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "make" | "makewith" | "get" | "resolve"
                ) && CONTAINER_CLASSES
                    .iter()
                    .any(|c| class.eq_ignore_ascii_case(c) || db.is_subclass(&class, c))
            }
        };
        if container_call {
            let literal = literal?;
            // A class name is typed by the declared generics.
            if Self::class_type(db, literal).is_some() {
                return None;
            }
            return self.resolved(db, literal);
        }
        None
    }

    fn augment_class(&self, _db: &PhpDb, _class: &ClassInfo) -> Option<ClassInfo> {
        None
    }

    fn class_alias(&self, fqn: &str) -> Option<String> {
        self.container
            .class_aliases
            .get(fqn.trim_start_matches('\\'))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use crate::php::type_at;
    use std::sync::Arc;

    #[test]
    fn types_container_lookups_and_global_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let source = MemorySource::new();
        source.insert(
            "/v/CacheManager.php",
            "<?php\nnamespace Illuminate\\Cache;\nclass CacheManager { public function store(): Repository {} }\nclass Repository {}\n",
        );
        source.insert(
            "/v/Router.php",
            "<?php\nnamespace Illuminate\\Routing;\nclass Router { public function get(): Route {} }\nclass Route {}\n",
        );
        source.insert(
            "/v/helpers.php",
            "<?php\n/** @return mixed */\nfunction app($abstract = null) {}\n",
        );
        source.insert(
            "/v/Facades.php",
            "<?php\nnamespace Illuminate\\Support\\Facades;\n/** @method static \\Illuminate\\Routing\\Route get(string $uri) */\nclass Route {}\n",
        );
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(LaravelMeta::load(dir.path())));
        let path = Path::new("/app/x.php");
        let src = "<?php\n$c = app('cache');\n$r = app('router');\n$g = \\Route::get('/');\n";
        db.set_overlay(path, src);
        let at = |needle: &str| {
            format!(
                "{:?}",
                type_at(
                    &db,
                    path,
                    rustphp_core::TextSize::new(src.find(needle).unwrap() as u32)
                )
            )
        };
        assert!(at("$c").contains("Illuminate\\\\Cache\\\\CacheManager"));
        assert!(at("$r").contains("Illuminate\\\\Routing\\\\Router"));
        // `\Route` is Laravel's global alias of the facade.
        assert!(
            at("$g").contains("Illuminate\\\\Routing\\\\Route"),
            "{}",
            at("$g")
        );
    }
}
