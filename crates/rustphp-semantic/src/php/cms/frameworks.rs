//! Built-in framework plugins for CakePHP, Yii 2, Laminas and CodeIgniter 4
//! (roadmap §8.3 "Other frameworks").
//!
//! rustphp bundles deep support for Laravel, Symfony, WordPress, Drupal,
//! Joomla! and (through its plugin) Magento 2; CakePHP, Yii, Laminas and
//! CodeIgniter are served by third-party plugins plus `.reference-ide.meta.php`
//! files (handled by [`crate::php::meta`] for every project). This module is
//! the RustPHP counterpart of those plugins' factory typing, active only when
//! the framework is required in `composer.json`:
//!
//! - CakePHP: `fetchTable('Articles')`, `getTableLocator()->get('Articles')`,
//!   `TableRegistry::get()` → `App\Model\Table\ArticlesTable` (`Plugin.Name`
//!   → the plugin's namespace); `loadComponent('Flash')` → the application's
//!   or CakePHP's `FlashComponent`.
//! - Yii 2: `Yii::createObject(Foo::class)` and `Yii::$container->get()` →
//!   `Foo`.
//! - Laminas / Mezzio: `$container->get(Foo::class)` (PSR-11, Interop,
//!   ServiceManager, plugin managers) → `Foo`.
//! - CodeIgniter 4: `model('UserModel')` → `App\Models\UserModel`,
//!   `config('App')` → `Config\App`, `service('request')` /
//!   `single_service()` → the return type of `Config\Services::request()`.
//!
//! Types are proven from the project index only (a class must be declared);
//! nothing is executed. Not covered (documented gaps): CakePHP magic
//! controller properties and association finders, Yii `Yii::$app` component
//! configuration arrays, Laminas `module.config.php` factories and view
//! helpers, CodeIgniter route/view-name completion.
use std::path::Path;

use crate::php::db::{Callee, MemberKind, PhpDb, PhpExtension};
use crate::php::types::PhpType;

/// The detected frameworks of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameworkPlugins {
    /// CakePHP: the application namespace (`App`).
    pub cakephp: Option<String>,
    pub yii: bool,
    pub laminas: bool,
    pub codeigniter: bool,
}

impl FrameworkPlugins {
    /// The plugins for the project at `root`; `None` when no framework of
    /// this module is required.
    pub fn load(root: &Path) -> Option<FrameworkPlugins> {
        let requires = |packages: &[&str]| super::composer_requires(root, packages);
        let plugins = FrameworkPlugins {
            cakephp: requires(&["cakephp/cakephp"]).then(|| app_namespace(root)),
            yii: requires(&["yiisoft/yii2"]),
            laminas: requires(&[
                "laminas/laminas-servicemanager",
                "laminas/laminas-mvc",
                "mezzio/mezzio",
            ]),
            codeigniter: requires(&["codeigniter4/framework", "codeigniter4/codeigniter4"]),
        };
        (plugins != FrameworkPlugins::default()).then_some(plugins)
    }

    /// Display names of the detected frameworks.
    pub fn names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.cakephp.is_some() {
            out.push("CakePHP");
        }
        if self.yii {
            out.push("Yii");
        }
        if self.laminas {
            out.push("Laminas");
        }
        if self.codeigniter {
            out.push("CodeIgniter");
        }
        out
    }

    fn cake_type(&self, db: &PhpDb, method: &str, name: &str) -> Option<PhpType> {
        let app = self.cakephp.as_deref()?;
        let (namespace, short) = match name.split_once('.') {
            Some((plugin, short)) => (plugin.replace('/', "\\"), short),
            None => (app.to_string(), name),
        };
        if !valid_name(short) {
            return None;
        }
        let candidates = match method {
            "component" => vec![
                format!("{namespace}\\Controller\\Component\\{short}Component"),
                format!("Cake\\Controller\\Component\\{short}Component"),
            ],
            _ => vec![format!("{namespace}\\Model\\Table\\{short}Table")],
        };
        candidates.iter().find_map(|class| declared(db, class))
    }

    fn codeigniter_type(&self, db: &PhpDb, function: &str, name: &str) -> Option<PhpType> {
        match function {
            "model" => {
                let short = name.rsplit('\\').next().unwrap_or(name);
                [format!("App\\Models\\{short}"), name.to_string()]
                    .iter()
                    .find_map(|class| declared(db, class))
            }
            "config" => {
                let short = name.rsplit('\\').next().unwrap_or(name);
                [
                    format!("Config\\{short}"),
                    format!("App\\Config\\{short}"),
                    name.to_string(),
                ]
                .iter()
                .find_map(|class| declared(db, class))
            }
            "service" | "single_service" => {
                if !valid_name(name) {
                    return None;
                }
                ["Config\\Services", "CodeIgniter\\Config\\Services"]
                    .iter()
                    .filter(|class| db.declared_class(class).is_some())
                    .find_map(|class| {
                        let member =
                            db.member(&PhpType::named(*class), MemberKind::Method, name)?;
                        member.ty.is_known().then_some(member.ty)
                    })
            }
            _ => None,
        }
    }
}

/// CakePHP's application namespace from the PSR-4 rule for `src/`.
fn app_namespace(root: &Path) -> String {
    std::fs::read_to_string(root.join("composer.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| {
            json["autoload"]["psr-4"].as_object().and_then(|rules| {
                rules.iter().find_map(|(prefix, dir)| {
                    let dirs: Vec<&str> = match dir {
                        serde_json::Value::String(d) => vec![d.as_str()],
                        serde_json::Value::Array(list) => {
                            list.iter().filter_map(|d| d.as_str()).collect()
                        }
                        _ => Vec::new(),
                    };
                    dirs.iter()
                        .any(|d| d.trim_end_matches('/') == "src")
                        .then(|| prefix.trim_end_matches('\\').to_string())
                })
            })
        })
        .filter(|ns| !ns.is_empty())
        .unwrap_or_else(|| "App".into())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
}

fn declared(db: &PhpDb, class: &str) -> Option<PhpType> {
    db.declared_class(class.trim_start_matches('\\'))
        .map(|c| PhpType::named(c.fqn.clone()))
}

/// The class named by the first argument: `Foo::class` or a quoted name.
fn class_argument(db: &PhpDb, literal: Option<&str>, args: &[PhpType]) -> Option<PhpType> {
    if let Some(PhpType::ClassString(Some(inner))) = args.first() {
        if let PhpType::Named { fqn, .. } = inner.as_ref() {
            return declared(db, fqn);
        }
    }
    literal.and_then(|name| declared(db, name))
}

fn receiver_is(db: &PhpDb, receiver: &PhpType, bases: &[&str]) -> bool {
    receiver.class_names().iter().any(|class| {
        bases
            .iter()
            .any(|base| class.eq_ignore_ascii_case(base) || db.is_subclass(class, base))
    })
}

const CAKE_LOCATORS: &[&str] = &[
    "Cake\\ORM\\Locator\\LocatorInterface",
    "Cake\\Datasource\\Locator\\LocatorInterface",
    "Cake\\ORM\\TableRegistry",
];
const CAKE_LOCATOR_AWARE: &[&str] = &[
    "Cake\\ORM\\Locator\\LocatorAwareTrait",
    "Cake\\Datasource\\ModelAwareTrait",
    "Cake\\Controller\\Controller",
    "Cake\\Command\\Command",
    "Cake\\View\\Cell",
];
const CAKE_COMPONENT_HOSTS: &[&str] = &[
    "Cake\\Controller\\Controller",
    "Cake\\Controller\\ComponentRegistry",
    "Cake\\Controller\\Component",
];
const YII_FACTORIES: &[&str] = &["Yii", "yii\\BaseYii", "yii\\di\\Container"];
const CONTAINERS: &[&str] = &[
    "Psr\\Container\\ContainerInterface",
    "Interop\\Container\\ContainerInterface",
    "Laminas\\ServiceManager\\ServiceLocatorInterface",
    "Laminas\\ServiceManager\\AbstractPluginManager",
];

impl PhpExtension for FrameworkPlugins {
    fn call_type(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        match callee {
            Callee::Function(name) => {
                let name = name.trim_start_matches('\\').to_ascii_lowercase();
                if !self.codeigniter {
                    return None;
                }
                if let Some(PhpType::ClassString(Some(_))) = args.first() {
                    return (name == "model" || name == "config")
                        .then(|| class_argument(db, None, args))
                        .flatten();
                }
                self.codeigniter_type(db, &name, literal?)
            }
            Callee::Method { receiver, name } => {
                let method = name.to_ascii_lowercase();
                if self.cakephp.is_some() {
                    let cake = match method.as_str() {
                        "fetchtable" | "loadmodel"
                            if receiver_is(db, receiver, CAKE_LOCATOR_AWARE) =>
                        {
                            Some("table")
                        }
                        "get" if receiver_is(db, receiver, CAKE_LOCATORS) => Some("table"),
                        "loadcomponent" | "load"
                            if receiver_is(db, receiver, CAKE_COMPONENT_HOSTS) =>
                        {
                            Some("component")
                        }
                        _ => None,
                    };
                    if let Some(kind) = cake {
                        if let Some(found) = literal.and_then(|l| self.cake_type(db, kind, l)) {
                            return Some(found);
                        }
                    }
                }
                if self.yii
                    && matches!(method.as_str(), "createobject" | "get")
                    && receiver_is(db, receiver, YII_FACTORIES)
                {
                    if let Some(found) = class_argument(db, literal, args) {
                        return Some(found);
                    }
                }
                if self.laminas
                    && matches!(method.as_str(), "get" | "build")
                    && receiver_is(db, receiver, CONTAINERS)
                {
                    return class_argument(db, literal, args);
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    fn method(receiver: &str, name: &str) -> (PhpType, String) {
        (PhpType::named(receiver), name.to_string())
    }

    fn call(
        plugins: &FrameworkPlugins,
        db: &PhpDb,
        (receiver, name): &(PhpType, String),
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        plugins.call_type(
            db,
            &Callee::Method {
                receiver,
                name: name.as_str(),
            },
            literal,
            args,
        )
    }

    #[test]
    fn detection_reads_composer_requirements_and_cake_namespace() {
        let dir = tempfile::tempdir().unwrap();
        assert!(FrameworkPlugins::load(dir.path()).is_none());
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require":{"cakephp/cakephp":"^5.0","codeigniter4/framework":"^4"},
                "autoload":{"psr-4":{"Blog\\":"src/","Blog\\Test\\":"tests/"}}}"#,
        )
        .unwrap();
        let plugins = FrameworkPlugins::load(dir.path()).unwrap();
        assert_eq!(plugins.cakephp.as_deref(), Some("Blog"));
        assert!(plugins.codeigniter && !plugins.yii && !plugins.laminas);
        assert_eq!(plugins.names(), ["CakePHP", "CodeIgniter"]);
    }

    #[test]
    fn cakephp_tables_and_components_resolve_by_convention() {
        let source = MemorySource::new();
        source.insert(
            "/p/cake.php",
            r"<?php
namespace Cake\ORM\Locator { interface LocatorInterface {} trait LocatorAwareTrait {} }
namespace Cake\Controller { class Controller { use \Cake\ORM\Locator\LocatorAwareTrait; } }
namespace Cake\Controller\Component { class FlashComponent {} }
namespace App\Model\Table { class ArticlesTable {} }
namespace Shop\Admin\Model\Table { class OrdersTable {} }
namespace App\Controller { class ArticlesController extends \Cake\Controller\Controller {} }
namespace App\Controller\Component { class AuthComponent {} }
namespace Other { class Thing { function fetchTable($n) {} } }
",
        );
        let db = PhpDb::new(Arc::new(source));
        let plugins = FrameworkPlugins {
            cakephp: Some("App".into()),
            ..Default::default()
        };
        let controller = method("App\\Controller\\ArticlesController", "fetchTable");
        assert_eq!(
            call(&plugins, &db, &controller, Some("Articles"), &[]),
            Some(PhpType::named("App\\Model\\Table\\ArticlesTable"))
        );
        assert_eq!(
            call(&plugins, &db, &controller, Some("Shop/Admin.Orders"), &[]),
            Some(PhpType::named("Shop\\Admin\\Model\\Table\\OrdersTable"))
        );
        assert_eq!(call(&plugins, &db, &controller, Some("Missing"), &[]), None);
        let locator = method("Cake\\ORM\\Locator\\LocatorInterface", "get");
        assert_eq!(
            call(&plugins, &db, &locator, Some("Articles"), &[]),
            Some(PhpType::named("App\\Model\\Table\\ArticlesTable"))
        );
        let components = method("App\\Controller\\ArticlesController", "loadComponent");
        assert_eq!(
            call(&plugins, &db, &components, Some("Flash"), &[]),
            Some(PhpType::named(
                "Cake\\Controller\\Component\\FlashComponent"
            ))
        );
        assert_eq!(
            call(&plugins, &db, &components, Some("Auth"), &[]),
            Some(PhpType::named("App\\Controller\\Component\\AuthComponent"))
        );
        // Unrelated receivers keep their declared types.
        let other = method("Other\\Thing", "fetchTable");
        assert_eq!(call(&plugins, &db, &other, Some("Articles"), &[]), None);
    }

    #[test]
    fn yii_and_laminas_factories_use_class_arguments() {
        let source = MemorySource::new();
        source.insert(
            "/p/f.php",
            r"<?php
namespace yii { class BaseYii { static function createObject($t) {} } }
namespace { class Yii extends \yii\BaseYii {} }
namespace Psr\Container { interface ContainerInterface { function get(string $id); } }
namespace Laminas\ServiceManager { class ServiceManager implements \Psr\Container\ContainerInterface { function get($id) {} } }
namespace App { class Mailer {} class Box { function get($id) {} } }
",
        );
        let db = PhpDb::new(Arc::new(source));
        let class = [PhpType::ClassString(Some(Box::new(PhpType::named(
            "App\\Mailer",
        ))))];
        let yii = FrameworkPlugins {
            yii: true,
            ..Default::default()
        };
        assert_eq!(
            call(&yii, &db, &method("Yii", "createObject"), None, &class),
            Some(PhpType::named("App\\Mailer"))
        );
        let laminas = FrameworkPlugins {
            laminas: true,
            ..Default::default()
        };
        let manager = method("Laminas\\ServiceManager\\ServiceManager", "get");
        assert_eq!(
            call(&laminas, &db, &manager, None, &class),
            Some(PhpType::named("App\\Mailer"))
        );
        assert_eq!(
            call(&laminas, &db, &manager, Some("App\\Missing"), &[]),
            None
        );
        assert_eq!(
            call(&laminas, &db, &method("App\\Box", "get"), None, &class),
            None
        );
        // Yii is off for the Laminas project.
        assert_eq!(
            call(&laminas, &db, &method("Yii", "createObject"), None, &class),
            None
        );
    }

    #[test]
    fn codeigniter_helpers_resolve_models_configs_and_services() {
        let source = MemorySource::new();
        source.insert(
            "/p/ci.php",
            r"<?php
namespace App\Models { class UserModel {} }
namespace Config { class App {}
  class Services { public static function request(): \CodeIgniter\HTTP\IncomingRequest {} } }
namespace CodeIgniter\HTTP { class IncomingRequest {} }
",
        );
        let db = PhpDb::new(Arc::new(source));
        let plugins = FrameworkPlugins {
            codeigniter: true,
            ..Default::default()
        };
        let function = |name: &str, literal: Option<&str>, args: &[PhpType]| {
            plugins.call_type(&db, &Callee::Function(name), literal, args)
        };
        assert_eq!(
            function("model", Some("UserModel"), &[]),
            Some(PhpType::named("App\\Models\\UserModel"))
        );
        assert_eq!(
            function("config", Some("App"), &[]),
            Some(PhpType::named("Config\\App"))
        );
        assert_eq!(
            function("service", Some("request"), &[]),
            Some(PhpType::named("CodeIgniter\\HTTP\\IncomingRequest"))
        );
        assert_eq!(function("service", Some("missing"), &[]), None);
        assert_eq!(function("view", Some("UserModel"), &[]), None);
        let class = [PhpType::ClassString(Some(Box::new(PhpType::named(
            "App\\Models\\UserModel",
        ))))];
        assert_eq!(
            function("model", None, &class),
            Some(PhpType::named("App\\Models\\UserModel"))
        );
    }

    #[test]
    fn live_inference_types_framework_factory_calls() {
        let source = MemorySource::new();
        source.insert(
            "/p/lib.php",
            r"<?php
namespace Cake\ORM\Locator { trait LocatorAwareTrait { public function fetchTable(?string $alias = null): \Cake\ORM\Table {} } }
namespace Cake\ORM { class Table {} }
namespace Cake\Controller { class Controller { use \Cake\ORM\Locator\LocatorAwareTrait; } }
namespace App\Model\Table { class ArticlesTable extends \Cake\ORM\Table {} }
namespace yii { class BaseYii { /** @return object */ public static function createObject($type) {} } }
namespace { class Yii extends \yii\BaseYii {} }
namespace App { class Mailer {} }
",
        );
        let text = r"<?php
namespace App\Controller;
class ArticlesController extends \Cake\Controller\Controller {
    function index() { $articles = $this->fetchTable('Articles'); $articles; $m = \Yii::createObject(\App\Mailer::class); $m; }
}
";
        source.insert("/p/src/Controller/ArticlesController.php", text);
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(FrameworkPlugins {
            cakephp: Some("App".into()),
            yii: true,
            ..Default::default()
        }));
        let path = Path::new("/p/src/Controller/ArticlesController.php");
        let at = |needle: &str| {
            let offset = text.find(needle).unwrap() + 1;
            crate::php::query::type_at(&db, path, rustphp_core::TextSize::new(offset as u32))
        };
        assert_eq!(
            at("$articles;"),
            Some(PhpType::named("App\\Model\\Table\\ArticlesTable"))
        );
        assert_eq!(at("$m;"), Some(PhpType::named("App\\Mailer")));
    }

    /// yii2-app-basic ships `config/__autocomplete.php` with a parentless
    /// `class Yii` stub; `Yii::createObject(User::class)->` still completes.
    #[test]
    fn yii_static_factory_chain_completes_created_object_members() {
        let source = MemorySource::new();
        source.insert(
            "/p/config/__autocomplete.php",
            r"<?php
class Yii { /** @var \yii\web\Application */ public static $app; }
",
        );
        source.insert(
            "/p/vendor/yii/BaseYii.php",
            r"<?php
namespace yii;
class BaseYii {
    /**
     * @template T
     * @param class-string<T>|array{class?: class-string<T>, __class?: class-string<T>, ...}|callable(): T $type
     * @return T the created object
     */
    public static function createObject($type, array $params = []) {}
}
",
        );
        source.insert(
            "/p/vendor/yii/Yii.php",
            "<?php\nclass Yii extends \\yii\\BaseYii {}\n",
        );
        source.insert(
            "/p/models/User.php",
            r"<?php
namespace app\models;
class User { public function validatePassword($p) {} }
",
        );
        let text = "<?php\nnamespace app\\controllers;\nuse app\\models\\User;\nfunction a() {\n    \\Yii::createObject(User::class)->validatePa\n}\n";
        source.insert("/p/controllers/C.php", text);
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(FrameworkPlugins {
            yii: true,
            ..Default::default()
        }));
        let path = Path::new("/p/controllers/C.php");
        let offset = text.find("validatePa").unwrap() + "validatePa".len();
        let out = crate::php::completion::complete(
            &db,
            path,
            text,
            offset,
            &crate::php::completion::CompletionOptions::default(),
        );
        let labels: Vec<String> = out.items.iter().map(|i| i.label.to_string()).collect();
        assert!(
            labels.contains(&"validatePassword".to_string()),
            "{labels:?}"
        );
        // The stub adds `$app`; the real declaration keeps its parent.
        let yii = db.declared_class("Yii").unwrap();
        assert_eq!(yii.parent.as_deref(), Some("yii\\BaseYii"));
        assert!(yii.properties.iter().any(|p| p.name == "app"));
        assert!(db
            .member(&PhpType::named("Yii"), MemberKind::Method, "createObject")
            .is_some());
    }
}
