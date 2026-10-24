//! Container and IDE-helper typing: `app('cache')` / `resolve()` /
//! `App::make()` / `app()->make()` typed by the container bindings,
//! global facade aliases (`\Route::get()` without an import), and the
//! `override(…, map([...]))` rules of `.rustphp.meta.php` files.

use std::collections::BTreeMap;
use std::path::Path;

use rustphp_syntax::php::PhpTokenKind as T;

use super::arrays::{parse_array, Value};
use super::facades::Container;
use super::{Imports, Toks};
use crate::php::db::{Callee, PhpDb, PhpExtension};
use crate::php::model::ClassInfo;
use crate::php::types::PhpType;

/// What a `.rustphp.meta.php` override maps an argument to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetaMap {
    /// `map(['key' => Class::class, '' => '@'])`: `@` is the argument
    /// itself (a class name), `'@Suffix'` the argument plus a suffix.
    Map(BTreeMap<String, String>),
    /// `type(0)`: the type of argument 0.
    ArgType(usize),
    /// `elementType(0)`: the element type of argument 0.
    ElementType(usize),
}

/// One `override(target(index), …)` rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaOverride {
    /// `app` (function FQN) or `Illuminate\Container\Container::make`.
    pub target: String,
    pub argument: usize,
    pub map: MetaMap,
}

/// Parses `override(...)` calls of a `.rustphp.meta.php` file.
pub fn parse_meta(src: &str) -> Vec<MetaOverride> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let mut out = Vec::new();
    for i in 0..t.len() {
        if !(t.is_name(i, "override") && t.is(i + 1, T::LParen)) {
            continue;
        }
        let args = t.args(i + 1);
        let (Some(&(ts, te)), Some(&(ms, me))) = (args.first(), args.get(1)) else {
            continue;
        };
        // `\app(0)` or `\Foo::bar(0)`.
        let (target, call_open) = if t.kind(ts).is_some_and(|k| k.is_name())
            && t.is(ts + 1, T::DoubleColon)
            && t.is(ts + 3, T::LParen)
        {
            (
                format!("{}::{}", imports.resolve(t.text(ts)), t.text(ts + 2)),
                ts + 3,
            )
        } else if t.kind(ts).is_some_and(|k| k.is_name()) && t.is(ts + 1, T::LParen) {
            (t.text(ts).trim_start_matches('\\').to_string(), ts + 1)
        } else {
            continue;
        };
        if call_open >= te {
            continue;
        }
        let argument = t
            .args(call_open)
            .first()
            .and_then(|&(s, _)| t.text(s).parse().ok())
            .unwrap_or(0);
        let map = if t.is_name(ms, "map") && t.is(ms + 1, T::LParen) {
            let Some((node, _)) = t
                .args(ms + 1)
                .first()
                .and_then(|&(s, _)| parse_array(&t, s))
            else {
                continue;
            };
            let entries = node
                .entries
                .into_iter()
                .filter_map(|e| {
                    let (key, _) = e.key?;
                    let value = match e.value {
                        Value::Scalar(text) => match text.strip_suffix("::class") {
                            Some(class) => imports.resolve(class.trim()),
                            None => Value::Scalar(text).as_str()?,
                        },
                        Value::Array(_) => return None,
                    };
                    Some((key, value))
                })
                .collect();
            MetaMap::Map(entries)
        } else if (t.is_name(ms, "type") || t.is_name(ms, "elementType")) && t.is(ms + 1, T::LParen)
        {
            let index = t
                .args(ms + 1)
                .first()
                .and_then(|&(s, _)| t.text(s).parse().ok())
                .unwrap_or(0);
            if t.is_name(ms, "type") {
                MetaMap::ArgType(index)
            } else {
                MetaMap::ElementType(index)
            }
        } else {
            continue;
        };
        let _ = me;
        out.push(MetaOverride {
            target,
            argument,
            map,
        });
    }
    out
}

/// The Laravel container and IDE-helper extension.
pub struct LaravelMeta {
    pub container: Container,
    pub overrides: Vec<MetaOverride>,
}

impl LaravelMeta {
    /// Reads the container and `.rustphp.meta.php` (a file or a
    /// directory of them) of the application at `root`.
    pub fn load(root: &Path, use_ide_helpers: bool) -> LaravelMeta {
        let mut overrides = Vec::new();
        if use_ide_helpers {
            let meta = root.join(".rustphp.meta.php");
            let files = if meta.is_dir() {
                super::php_files(&meta)
            } else {
                vec![meta]
            };
            for file in files {
                if let Ok(src) = std::fs::read_to_string(&file) {
                    overrides.extend(parse_meta(&src));
                }
            }
        }
        LaravelMeta {
            container: Container::load(root),
            overrides,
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

    fn meta_type(
        &self,
        db: &PhpDb,
        target: &str,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        let rule = self
            .overrides
            .iter()
            .find(|o| o.target.eq_ignore_ascii_case(target))?;
        match &rule.map {
            MetaMap::Map(map) => {
                if rule.argument != 0 {
                    return None;
                }
                let literal = literal?;
                let mapped = map.get(literal).or_else(|| map.get(""))?;
                let name = if let Some(suffix) = mapped.strip_prefix('@') {
                    format!("{literal}{suffix}")
                } else {
                    mapped.clone()
                };
                Self::class_type(db, &name)
            }
            MetaMap::ArgType(i) => args.get(*i).filter(|t| t.is_known()).cloned(),
            MetaMap::ElementType(i) => match args.get(*i)? {
                PhpType::Array { value, .. } => Some((**value).clone()),
                _ => None,
            },
        }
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
        args: &[PhpType],
    ) -> Option<PhpType> {
        let (target, container_call) = match callee {
            Callee::Function(name) => (
                name.to_string(),
                matches!(name.to_ascii_lowercase().as_str(), "app" | "resolve"),
            ),
            Callee::Method { receiver, name } => {
                let class = receiver.class_names().first()?.to_string();
                let container = matches!(
                    name.to_ascii_lowercase().as_str(),
                    "make" | "makewith" | "get" | "resolve"
                ) && CONTAINER_CLASSES
                    .iter()
                    .any(|c| class.eq_ignore_ascii_case(c) || db.is_subclass(&class, c));
                (format!("{class}::{name}"), container)
            }
        };
        if let Some(t) = self.meta_type(db, &target, literal, args) {
            return Some(t);
        }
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
    fn parses_rustphp_meta_overrides() {
        let meta = r#"<?php
namespace rustphp_META {
    override(\app(0), map([
        '' => '@',
        'cache' => \Illuminate\Cache\CacheManager::class,
    ]));
    override(\Illuminate\Container\Container::makeWith(0), map(['' => '@']));
    override(\array_first(0), elementType(0));
    override(\tap(0), type(0));
}
"#;
        let rules = parse_meta(meta);
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].target, "app");
        assert_eq!(
            rules[0].map,
            MetaMap::Map(
                [
                    ("".to_string(), "@".to_string()),
                    (
                        "cache".to_string(),
                        "Illuminate\\Cache\\CacheManager".to_string()
                    )
                ]
                .into_iter()
                .collect()
            )
        );
        assert_eq!(
            rules[1].target,
            "Illuminate\\Container\\Container::makeWith"
        );
        assert_eq!(rules[2].map, MetaMap::ElementType(0));
        assert_eq!(rules[3].map, MetaMap::ArgType(0));
    }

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
        db.add_extension(Arc::new(LaravelMeta::load(dir.path(), true)));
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
