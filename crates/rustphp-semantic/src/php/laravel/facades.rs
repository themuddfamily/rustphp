//! Facades and the service container: `Cache::get()` → the `cache`
//! binding → `Illuminate\Cache\CacheManager`, `app('router')` →
//! `Illuminate\Routing\Router`, bindings registered by the application's
//! service providers and the facade aliases (`Route` → the facade class).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rustphp_core::TextRange;
use rustphp_syntax::php::PhpTokenKind as T;

use super::arrays::{parse_array, returned_array, Value};
use super::{php_files, Imports, Toks};

/// Laravel's core container aliases (`Application::registerCoreContainerAliases`),
/// used when the framework is not installed.
const CORE_ALIASES: &[(&str, &[&str])] = &[
    (
        "app",
        &[
            "Illuminate\\Foundation\\Application",
            "Illuminate\\Contracts\\Container\\Container",
            "Illuminate\\Contracts\\Foundation\\Application",
            "Psr\\Container\\ContainerInterface",
        ],
    ),
    (
        "auth",
        &[
            "Illuminate\\Auth\\AuthManager",
            "Illuminate\\Contracts\\Auth\\Factory",
        ],
    ),
    ("auth.driver", &["Illuminate\\Contracts\\Auth\\Guard"]),
    (
        "auth.password",
        &[
            "Illuminate\\Auth\\Passwords\\PasswordBrokerManager",
            "Illuminate\\Contracts\\Auth\\PasswordBrokerFactory",
        ],
    ),
    (
        "auth.password.broker",
        &[
            "Illuminate\\Auth\\Passwords\\PasswordBroker",
            "Illuminate\\Contracts\\Auth\\PasswordBroker",
        ],
    ),
    (
        "blade.compiler",
        &["Illuminate\\View\\Compilers\\BladeCompiler"],
    ),
    (
        "cache",
        &[
            "Illuminate\\Cache\\CacheManager",
            "Illuminate\\Contracts\\Cache\\Factory",
        ],
    ),
    (
        "cache.store",
        &[
            "Illuminate\\Cache\\Repository",
            "Illuminate\\Contracts\\Cache\\Repository",
            "Psr\\SimpleCache\\CacheInterface",
        ],
    ),
    (
        "config",
        &[
            "Illuminate\\Config\\Repository",
            "Illuminate\\Contracts\\Config\\Repository",
        ],
    ),
    (
        "cookie",
        &[
            "Illuminate\\Cookie\\CookieJar",
            "Illuminate\\Contracts\\Cookie\\Factory",
            "Illuminate\\Contracts\\Cookie\\QueueingFactory",
        ],
    ),
    (
        "db",
        &[
            "Illuminate\\Database\\DatabaseManager",
            "Illuminate\\Database\\ConnectionResolverInterface",
        ],
    ),
    (
        "db.connection",
        &[
            "Illuminate\\Database\\Connection",
            "Illuminate\\Database\\ConnectionInterface",
        ],
    ),
    ("db.schema", &["Illuminate\\Database\\Schema\\Builder"]),
    (
        "encrypter",
        &[
            "Illuminate\\Encryption\\Encrypter",
            "Illuminate\\Contracts\\Encryption\\Encrypter",
            "Illuminate\\Contracts\\Encryption\\StringEncrypter",
        ],
    ),
    (
        "events",
        &[
            "Illuminate\\Events\\Dispatcher",
            "Illuminate\\Contracts\\Events\\Dispatcher",
        ],
    ),
    ("files", &["Illuminate\\Filesystem\\Filesystem"]),
    (
        "filesystem",
        &[
            "Illuminate\\Filesystem\\FilesystemManager",
            "Illuminate\\Contracts\\Filesystem\\Factory",
        ],
    ),
    (
        "filesystem.disk",
        &["Illuminate\\Contracts\\Filesystem\\Filesystem"],
    ),
    (
        "filesystem.cloud",
        &["Illuminate\\Contracts\\Filesystem\\Cloud"],
    ),
    ("hash", &["Illuminate\\Hashing\\HashManager"]),
    ("hash.driver", &["Illuminate\\Contracts\\Hashing\\Hasher"]),
    (
        "log",
        &["Illuminate\\Log\\LogManager", "Psr\\Log\\LoggerInterface"],
    ),
    (
        "mail.manager",
        &[
            "Illuminate\\Mail\\MailManager",
            "Illuminate\\Contracts\\Mail\\Factory",
        ],
    ),
    (
        "mailer",
        &[
            "Illuminate\\Mail\\Mailer",
            "Illuminate\\Contracts\\Mail\\Mailer",
            "Illuminate\\Contracts\\Mail\\MailQueue",
        ],
    ),
    (
        "queue",
        &[
            "Illuminate\\Queue\\QueueManager",
            "Illuminate\\Contracts\\Queue\\Factory",
            "Illuminate\\Contracts\\Queue\\Monitor",
        ],
    ),
    ("queue.connection", &["Illuminate\\Contracts\\Queue\\Queue"]),
    (
        "queue.failer",
        &["Illuminate\\Queue\\Failed\\FailedJobProviderInterface"],
    ),
    ("redirect", &["Illuminate\\Routing\\Redirector"]),
    (
        "redis",
        &[
            "Illuminate\\Redis\\RedisManager",
            "Illuminate\\Contracts\\Redis\\Factory",
        ],
    ),
    (
        "redis.connection",
        &[
            "Illuminate\\Redis\\Connections\\Connection",
            "Illuminate\\Contracts\\Redis\\Connection",
        ],
    ),
    (
        "request",
        &[
            "Illuminate\\Http\\Request",
            "Symfony\\Component\\HttpFoundation\\Request",
        ],
    ),
    (
        "router",
        &[
            "Illuminate\\Routing\\Router",
            "Illuminate\\Contracts\\Routing\\Registrar",
            "Illuminate\\Contracts\\Routing\\BindingRegistrar",
        ],
    ),
    ("session", &["Illuminate\\Session\\SessionManager"]),
    (
        "session.store",
        &[
            "Illuminate\\Session\\Store",
            "Illuminate\\Contracts\\Session\\Session",
        ],
    ),
    (
        "translator",
        &[
            "Illuminate\\Translation\\Translator",
            "Illuminate\\Contracts\\Translation\\Translator",
        ],
    ),
    (
        "url",
        &[
            "Illuminate\\Routing\\UrlGenerator",
            "Illuminate\\Contracts\\Routing\\UrlGenerator",
        ],
    ),
    (
        "validator",
        &[
            "Illuminate\\Validation\\Factory",
            "Illuminate\\Contracts\\Validation\\Factory",
        ],
    ),
    (
        "view",
        &[
            "Illuminate\\View\\Factory",
            "Illuminate\\Contracts\\View\\Factory",
        ],
    ),
];

/// `Facade::defaultAliases()` classes outside `Illuminate\Support\Facades`.
const NON_FACADE_ALIASES: &[(&str, &str)] = &[
    ("Arr", "Illuminate\\Support\\Arr"),
    ("Eloquent", "Illuminate\\Database\\Eloquent\\Model"),
    ("Js", "Illuminate\\Support\\Js"),
    ("Number", "Illuminate\\Support\\Number"),
    ("Str", "Illuminate\\Support\\Str"),
    ("Uri", "Illuminate\\Support\\Uri"),
];

const FACADES: &[&str] = &[
    "App",
    "Artisan",
    "Auth",
    "Blade",
    "Broadcast",
    "Bus",
    "Cache",
    "Concurrency",
    "Config",
    "Context",
    "Cookie",
    "Crypt",
    "Date",
    "DB",
    "Event",
    "File",
    "Gate",
    "Hash",
    "Http",
    "Lang",
    "Log",
    "Mail",
    "Notification",
    "Password",
    "Process",
    "Queue",
    "RateLimiter",
    "Redirect",
    "Request",
    "Response",
    "Route",
    "Schedule",
    "Schema",
    "Session",
    "Storage",
    "URL",
    "Validator",
    "View",
    "Vite",
];

/// A binding registered by a service provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The abstract: a name (`payments`) or an interface FQN.
    pub abstract_: String,
    /// The concrete class, when it is a class constant or `new X`.
    pub concrete: Option<String>,
    pub file: PathBuf,
    pub range: TextRange,
}

/// What the container knows: core aliases, provider bindings and facade
/// aliases.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    /// Binding name → classes (first: the concrete one).
    pub aliases: BTreeMap<String, Vec<String>>,
    pub bindings: Vec<Binding>,
    /// Global class alias (`Route`) → class (`Illuminate\Support\Facades\Route`).
    pub class_aliases: BTreeMap<String, String>,
}

impl Container {
    pub fn load(root: &Path) -> Container {
        let framework = root.join("vendor/laravel/framework/src/Illuminate");
        let aliases = std::fs::read_to_string(framework.join("Foundation/Application.php"))
            .ok()
            .map(|src| core_aliases(&src))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| {
                CORE_ALIASES
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.iter().map(|c| c.to_string()).collect()))
                    .collect()
            });
        let mut class_aliases =
            std::fs::read_to_string(framework.join("Support/Facades/Facade.php"))
                .ok()
                .map(|src| default_aliases(&src))
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| {
                    FACADES
                        .iter()
                        .map(|f| (f.to_string(), format!("Illuminate\\Support\\Facades\\{f}")))
                        .chain(
                            NON_FACADE_ALIASES
                                .iter()
                                .map(|(k, v)| (k.to_string(), v.to_string())),
                        )
                        .collect()
                });
        if let Ok(src) = std::fs::read_to_string(root.join("config/app.php")) {
            class_aliases.extend(config_aliases(&src));
        }
        let mut bindings = Vec::new();
        for file in php_files(&root.join("app/Providers")) {
            if let Ok(src) = std::fs::read_to_string(&file) {
                bindings.extend(provider_bindings(&file, &src));
            }
        }
        Container {
            aliases,
            bindings,
            class_aliases,
        }
    }

    /// The classes an abstract resolves to: its binding's concrete class,
    /// a core alias's classes, else the abstract itself when it is a class.
    pub fn resolve(&self, abstract_: &str) -> Vec<String> {
        let abstract_ = abstract_.trim_start_matches('\\');
        let mut out: Vec<String> = self
            .bindings
            .iter()
            .filter(|b| b.abstract_.eq_ignore_ascii_case(abstract_))
            .filter_map(|b| b.concrete.clone())
            .collect();
        if let Some(classes) = self.aliases.get(abstract_) {
            out.extend(classes.iter().cloned());
        }
        if out.is_empty() && abstract_.contains('\\') {
            out.push(abstract_.to_string());
        }
        out.dedup();
        out
    }
}

/// `Name::class` / `self::class` text → a class FQN.
fn class_of(text: &str, imports: &Imports, self_class: &str) -> Option<String> {
    let name = text.strip_suffix("::class")?.trim();
    if name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("static") {
        return Some(self_class.to_string());
    }
    Some(imports.resolve(name))
}

/// `registerCoreContainerAliases`' table from `Application.php`.
pub fn core_aliases(src: &str) -> BTreeMap<String, Vec<String>> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let self_class = format!("{}\\Application", imports.namespace);
    let mut out = BTreeMap::new();
    let Some(start) = (0..t.len())
        .find(|&i| t.is(i, T::Function) && t.is_name(i + 1, "registerCoreContainerAliases"))
    else {
        return out;
    };
    let Some(array) = (start..t.len()).find(|&i| t.is(i, T::LBracket)) else {
        return out;
    };
    let Some((node, _)) = parse_array(&t, array) else {
        return out;
    };
    for entry in node.entries {
        let (Some((key, _)), Value::Array(classes)) = (entry.key, entry.value) else {
            continue;
        };
        let classes: Vec<String> = classes
            .entries
            .iter()
            .filter_map(|e| match &e.value {
                Value::Scalar(text) => class_of(text, &imports, &self_class),
                _ => None,
            })
            .collect();
        out.insert(key, classes);
    }
    out
}

/// `Facade::defaultAliases()` from `Facade.php`.
pub fn default_aliases(src: &str) -> BTreeMap<String, String> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let Some(start) =
        (0..t.len()).find(|&i| t.is(i, T::Function) && t.is_name(i + 1, "defaultAliases"))
    else {
        return BTreeMap::new();
    };
    let Some(array) = (start..t.len()).find(|&i| t.is(i, T::LBracket)) else {
        return BTreeMap::new();
    };
    string_class_map(&t, array, &imports)
}

fn string_class_map(t: &Toks, array: usize, imports: &Imports) -> BTreeMap<String, String> {
    let Some((node, _)) = parse_array(t, array) else {
        return BTreeMap::new();
    };
    node.entries
        .into_iter()
        .filter_map(|e| {
            let (key, _) = e.key?;
            let Value::Scalar(text) = e.value else {
                return None;
            };
            Some((key, class_of(&text, imports, "")?))
        })
        .collect()
}

/// `'aliases' => Facade::defaultAliases()->merge([...])` in `config/app.php`.
pub fn config_aliases(src: &str) -> BTreeMap<String, String> {
    let Some(node) = returned_array(src) else {
        return BTreeMap::new();
    };
    let imports = Imports::parse(src);
    for entry in node.entries {
        if entry.key.as_ref().map(|(k, _)| k.as_str()) != Some("aliases") {
            continue;
        }
        let text = match entry.value {
            Value::Scalar(text) => text,
            Value::Array(array) => {
                return array
                    .entries
                    .into_iter()
                    .filter_map(|e| {
                        let (key, _) = e.key?;
                        let Value::Scalar(text) = e.value else {
                            return None;
                        };
                        Some((key, class_of(&text, &imports, "")?))
                    })
                    .collect()
            }
        };
        let wrapped = format!("<?php {text};");
        let t = Toks::new(&wrapped);
        if let Some(array) = (0..t.len()).find(|&i| t.is(i, T::LBracket)) {
            return string_class_map(&t, array, &imports);
        }
    }
    BTreeMap::new()
}

/// Bindings in a service provider: `$this->app->bind('x', Foo::class)`,
/// `singleton`, `scoped`, `instance`, the `*If` variants, closures
/// returning `new Foo`, and the `$bindings` / `$singletons` properties.
pub fn provider_bindings(file: &Path, src: &str) -> Vec<Binding> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let mut out = Vec::new();
    for i in 0..t.len() {
        if t.is(i, T::ObjectOperator)
            && [
                "bind",
                "singleton",
                "scoped",
                "instance",
                "bindif",
                "singletonif",
                "scopedif",
            ]
            .contains(&t.text(i + 1).to_ascii_lowercase().as_str())
            && t.is(i + 2, T::LParen)
        {
            let args = t.args(i + 2);
            let Some(&(s, e)) = args.first() else {
                continue;
            };
            let (abstract_, range) = if let Some((name, range)) = t.string(s).filter(|_| e == s + 1)
            {
                (name, range)
            } else if let Some(class) = t.class_constant(s, e) {
                (imports.resolve(class), t.range(s))
            } else {
                continue;
            };
            let concrete = args.get(1).and_then(|&(cs, ce)| {
                if let Some(class) = t.class_constant(cs, ce) {
                    return Some(imports.resolve(class));
                }
                // A closure or `new Foo(...)`: the first `new` inside.
                (cs..ce)
                    .find(|&k| t.is(k, T::New) && t.kind(k + 1).is_some_and(|k| k.is_name()))
                    .map(|k| imports.resolve(t.text(k + 1)))
            });
            let concrete = concrete.or_else(|| {
                // `bind(Foo::class)` binds the class to itself.
                (args.len() == 1 && abstract_.contains('\\')).then(|| abstract_.clone())
            });
            out.push(Binding {
                abstract_,
                concrete,
                file: file.to_path_buf(),
                range,
            });
        }
        // `public $bindings = [Contract::class => Impl::class];`
        if t.is(i, T::Variable)
            && matches!(t.text(i), "$bindings" | "$singletons")
            && t.is(i + 1, T::Eq)
        {
            if let Some((node, _)) = parse_array(&t, i + 2) {
                for entry in node.entries {
                    let Some((key, range)) = entry.key else {
                        continue;
                    };
                    let Value::Scalar(text) = &entry.value else {
                        continue;
                    };
                    out.push(Binding {
                        abstract_: key,
                        concrete: class_of(text, &imports, ""),
                        file: file.to_path_buf(),
                        range,
                    });
                }
            }
            // Class-constant keys are not string keys: scan the array too.
            let Some(open) = (i + 2..t.len()).find(|&k| t.is(k, T::LBracket)) else {
                continue;
            };
            for (s, e) in t.args(open) {
                if let Some(arrow) = (s..e).find(|&k| t.is(k, T::DoubleArrow)) {
                    if let (Some(a), Some(c)) =
                        (t.class_constant(s, arrow), t.class_constant(arrow + 1, e))
                    {
                        out.push(Binding {
                            abstract_: imports.resolve(a),
                            concrete: Some(imports.resolve(c)),
                            file: file.to_path_buf(),
                            range: t.range(s),
                        });
                    }
                }
            }
        }
    }
    out
}

/// What a facade's `getFacadeAccessor()` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accessor {
    /// A container binding name (`'router'`).
    Name(String),
    /// A class (`Foo::class`).
    Class(String),
}

/// A facade class's accessor and its `@see` classes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FacadeInfo {
    pub accessor: Option<Accessor>,
    pub see: Vec<String>,
}

/// Reads a facade class (`getFacadeAccessor()` and `@see` tags).
pub fn facade_info(src: &str) -> Option<FacadeInfo> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let start =
        (0..t.len()).find(|&i| t.is(i, T::Function) && t.is_name(i + 1, "getFacadeAccessor"))?;
    let open = (start..t.len()).find(|&i| t.is(i, T::LBrace))?;
    let close = t.close_of(open)?;
    let accessor = (open..close).find(|&i| t.is(i, T::Return)).and_then(|r| {
        let end = (r..close).find(|&i| t.is(i, T::Semicolon))?;
        if let Some((name, _)) = t.string(r + 1).filter(|_| end == r + 2) {
            return Some(Accessor::Name(name));
        }
        t.class_constant(r + 1, end)
            .map(|c| Accessor::Class(imports.resolve(c)))
    });
    // `@see \Illuminate\Cache\CacheManager` in the class docblock.
    let see = src
        .lines()
        .filter_map(|line| {
            line.trim()
                .trim_start_matches('*')
                .trim()
                .strip_prefix("@see ")
        })
        .filter_map(|rest| rest.split_whitespace().next())
        .filter(|name| !name.contains("::") && !name.contains("//"))
        .map(|name| imports.resolve(name))
        .collect();
    Some(FacadeInfo { accessor, see })
}

impl Container {
    /// The classes behind a facade: the accessor's classes, then its
    /// `@see` classes.
    pub fn facade_targets(&self, facade_src: &str) -> Vec<String> {
        let Some(info) = facade_info(facade_src) else {
            return Vec::new();
        };
        let mut out = match info.accessor {
            Some(Accessor::Name(name)) => self.resolve(&name),
            Some(Accessor::Class(class)) => self.resolve(&class),
            None => Vec::new(),
        };
        for class in info.see {
            if !out.contains(&class) {
                out.push(class);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_core_aliases_and_default_aliases_from_the_framework() {
        let app = r#"<?php
namespace Illuminate\Foundation;
class Application {
    public function registerCoreContainerAliases()
    {
        foreach ([
            'app' => [self::class, \Illuminate\Contracts\Container\Container::class],
            'router' => [\Illuminate\Routing\Router::class, \Illuminate\Contracts\Routing\Registrar::class],
        ] as $key => $aliases) {
            foreach ($aliases as $alias) {
                $this->alias($key, $alias);
            }
        }
    }
}"#;
        let aliases = core_aliases(app);
        assert_eq!(
            aliases["app"],
            [
                "Illuminate\\Foundation\\Application",
                "Illuminate\\Contracts\\Container\\Container"
            ]
        );
        assert_eq!(aliases["router"][0], "Illuminate\\Routing\\Router");
        let facade = r#"<?php
namespace Illuminate\Support\Facades;
use Illuminate\Support\Arr;
abstract class Facade {
    public static function defaultAliases()
    {
        return collect([
            'App' => App::class,
            'Arr' => Arr::class,
        ]);
    }
}"#;
        let defaults = default_aliases(facade);
        assert_eq!(defaults["App"], "Illuminate\\Support\\Facades\\App");
        assert_eq!(defaults["Arr"], "Illuminate\\Support\\Arr");
        let config = "<?php\nuse Illuminate\\Support\\Facades\\Facade;\nreturn [\n  'name' => 'x',\n  'aliases' => Facade::defaultAliases()->merge([\n    'Example' => App\\Facades\\Example::class,\n  ])->toArray(),\n];\n";
        assert_eq!(config_aliases(config)["Example"], "App\\Facades\\Example");
    }

    #[test]
    fn resolves_facades_and_provider_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let providers = dir.path().join("app/Providers");
        std::fs::create_dir_all(&providers).unwrap();
        std::fs::write(
            providers.join("AppServiceProvider.php"),
            r#"<?php
namespace App\Providers;
use App\Billing\Stripe;
use App\Contracts\Gateway;
class AppServiceProvider extends ServiceProvider {
    public $singletons = [Gateway::class => Stripe::class];
    public function register(): void {
        $this->app->bind('payments', Stripe::class);
        $this->app->singleton(Gateway::class, function ($app) {
            return new Stripe($app['config']);
        });
    }
}"#,
        )
        .unwrap();
        let container = Container::load(dir.path());
        assert_eq!(container.resolve("payments"), ["App\\Billing\\Stripe"]);
        assert_eq!(
            container.resolve("App\\Contracts\\Gateway"),
            ["App\\Billing\\Stripe"]
        );
        assert_eq!(
            container.resolve("cache")[0],
            "Illuminate\\Cache\\CacheManager"
        );
        assert_eq!(
            container.class_aliases["Route"],
            "Illuminate\\Support\\Facades\\Route"
        );
        let cache_facade = r#"<?php
namespace Illuminate\Support\Facades;
/**
 * @method static mixed get(string $key, mixed $default = null)
 *
 * @see \Illuminate\Cache\CacheManager
 * @see \Illuminate\Cache\Repository
 */
class Cache extends Facade {
    protected static function getFacadeAccessor()
    {
        return 'cache';
    }
}"#;
        assert_eq!(
            container.facade_targets(cache_facade),
            [
                "Illuminate\\Cache\\CacheManager",
                "Illuminate\\Contracts\\Cache\\Factory",
                "Illuminate\\Cache\\Repository"
            ]
        );
        let custom = "<?php\nnamespace App\\Facades;\nuse App\\Billing\\Stripe;\nclass Payments extends \\Illuminate\\Support\\Facades\\Facade {\n  protected static function getFacadeAccessor(): string { return Stripe::class; }\n}\n";
        assert_eq!(container.facade_targets(custom), ["App\\Billing\\Stripe"]);
    }

    #[test]
    fn reads_the_installed_framework_when_present() {
        let root = Path::new("/tmp/rustpy-work/tmp/p4idx/laravel");
        if !root.join("vendor/laravel/framework").is_dir() {
            return;
        }
        let container = Container::load(root);
        assert!(container.aliases["router"].contains(&"Illuminate\\Routing\\Router".to_string()));
        assert_eq!(
            container.class_aliases["Route"],
            "Illuminate\\Support\\Facades\\Route"
        );
        let route = std::fs::read_to_string(
            root.join("vendor/laravel/framework/src/Illuminate/Support/Facades/Route.php"),
        )
        .unwrap();
        assert_eq!(
            container.facade_targets(&route)[0],
            "Illuminate\\Routing\\Router"
        );
    }
}
