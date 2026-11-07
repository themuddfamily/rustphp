//! Producer/consumer source fixtures; intentionally do not execute Laravel/PHP.
use super::*;
use crate::php::laravel::{
    actions::{ActionProject, ActionSlot},
    keys::LaravelIndex,
    routes::{project_routes_with_options, project_routes_with_sources},
};

struct Project {
    dir: tempfile::TempDir,
}
impl Project {
    fn new() -> Self {
        let p = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        p.put("composer.json",r#"{"require":{"laravel/framework":"^12","spatie/laravel-route-attributes":"^1"},"autoload":{"psr-4":{"App\\":"app/"}}}"#);
        p.put("vendor/composer/installed.json",r#"{"packages":[{"name":"spatie/laravel-route-attributes","version":"1.28.0","install-path":"../spatie/laravel-route-attributes","autoload":{"psr-4":{"Spatie\\RouteAttributes\\":"src/"}}}]}"#);
        p.put("vendor/spatie/laravel-route-attributes/composer.json",r#"{"name":"spatie/laravel-route-attributes","autoload":{"psr-4":{"Spatie\\RouteAttributes\\":"src/"}},"extra":{"laravel":{"providers":["Spatie\\RouteAttributes\\RouteAttributesServiceProvider"]}}}"#);
        p.put(
            "vendor/spatie/laravel-route-attributes/src/RouteAttributesServiceProvider.php",
            "<?php namespace Spatie\\RouteAttributes; class RouteAttributesServiceProvider {}",
        );
        p.put("vendor/spatie/laravel-route-attributes/config/route-attributes.php",r#"<?php return ['enabled'=>true,'directories'=>[app_path('Http/Controllers')],'middleware'=>[\Illuminate\Routing\Middleware\SubstituteBindings::class],'scope-bindings'=>null];"#);
        let specs=[
            ("Route","array|string $methods, public string $uri, public ?string $name=null, array|string $middleware=[], array|string $withoutMiddleware=[]"),
            ("Get","string $uri, ?string $name=null, array|string $middleware=[], array|string $withoutMiddleware=[]"),
            ("Post","string $uri, ?string $name=null, array|string $middleware=[], array|string $withoutMiddleware=[]"),
            ("Any","string $uri, ?string $name=null, array|string $middleware=[], array|string $withoutMiddleware=[]"),
            ("Prefix","public string $prefix"),("Domain","public string $domain"),("DomainFromConfig","public string $domain"),
            ("Group","public ?string $prefix=null, public ?string $domain=null, public ?string $as=null, public ?array $where=[]"),
            ("Middleware","string|array $middleware=[]"),("Where","public string $param, public string $constraint"),
            ("WhereNumber","string $param"),("WhereAlpha","string $param"),("WhereIn","string $param, array $constraint"),
            ("Defaults","public string $key, public string $value"),("ScopeBindings","public bool $scopeBindings=true"),
            ("WithTrashed","bool $withTrashed=true"),
            ("Resource","public string $resource, public bool $apiResource=false, public array|string|null $except=null, public array|string|null $only=null, public array|string|null $names=null, public array|string|null $parameters=null, public ?bool $shallow=null"),
            ("ApiResource","public string $resource, public array|string|null $except=null, public array|string|null $only=null, public array|string|null $names=null, public array|string|null $parameters=null, public ?bool $shallow=null"),
        ];
        for (name, args) in specs {
            p.put(&format!("vendor/spatie/laravel-route-attributes/src/Attributes/{name}.php"),&format!("<?php namespace Spatie\\RouteAttributes\\Attributes; class {name} {{ public function __construct({args}) {{}} }}"));
        }
        p.put(
            "vendor/spatie/laravel-route-attributes/src/Attributes/Fallback.php",
            "<?php namespace Spatie\\RouteAttributes\\Attributes; class Fallback {}",
        );
        p
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn put(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap()
    }
    fn routes(&self) -> Vec<Route> {
        project_routes_with_sources(self.root(), &BTreeMap::new())
    }
    fn controller(&self, text: &str) {
        self.put("app/Http/Controllers/ExampleController.php", text)
    }
}
fn named<'a>(routes: &'a [Route], name: &str) -> &'a Route {
    routes
        .iter()
        .find(|r| r.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("missing route {name}: {routes:?}"))
}

#[test]
fn aliased_group_imports_named_args_and_real_source_contracts() {
    let p = Project::new();
    let src = r#"<?php namespace App\Http\Controllers;
use Spatie\RouteAttributes\Attributes\{Get as Read, Post, Prefix, Domain, Middleware, WhereNumber, Defaults, ScopeBindings, WithTrashed};
#[Prefix('admin'), Domain('{tenant}.example.test'), Middleware(['auth']), WhereNumber('id'), Defaults('lang','en'), ScopeBindings]
class ExampleController {
 #[Read(name:'users.show', uri:'users/{id}', middleware:['can:read'], withoutMiddleware:['auth']), WithTrashed]
 public function show($id) {}
 #[Post('users', name:'users.store')] protected function store() {}
}"#;
    p.controller(src);
    let routes = p.routes();
    let r = named(&routes, "users.show");
    assert_eq!(r.methods, ["GET", "HEAD"]);
    assert_eq!(r.uri, "admin/users/{id}");
    assert_eq!(
        r.controller,
        Some((
            "App\\Http\\Controllers\\ExampleController".into(),
            "show".into()
        ))
    );
    assert_eq!(
        r.middleware,
        [
            "Illuminate\\Routing\\Middleware\\SubstituteBindings",
            "auth",
            "can:read"
        ]
    );
    assert_eq!(r.details.domain.as_deref(), Some("{tenant}.example.test"));
    assert_eq!(r.details.wheres["id"], "[0-9]+");
    assert_eq!(r.details.defaults["lang"], "en");
    assert_eq!(r.details.excluded_middleware, ["auth"]);
    assert_eq!(r.details.scope_bindings, Some(true));
    assert!(r.details.with_trashed);
    assert_eq!(&src[r.range], "users.show");
    assert_eq!(
        &src[r.details.method_location.as_ref().unwrap().range],
        "show"
    );
    assert!(src[r.details.attribute_location.as_ref().unwrap().range].starts_with("Read("));
    // Reflection registers non-public attributed methods too; don't pretend the
    // runtime provider filtered visibility when showing the actual route list.
    assert_eq!(named(&routes, "users.store").methods, ["POST"]);
    let index = LaravelIndex::build(p.root());
    assert!(index
        .routes
        .iter()
        .any(|r| r.name.as_deref() == Some("users.show")));
    assert!(index.keys.iter().any(|k| k.key == "users.show"));
}

#[test]
fn absent_package_disabled_discovery_and_explicit_provider() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\Get; class ExampleController { #[Get('/',name:'home')] function __invoke(){} }"#);
    let composer = r#"{"autoload":{"psr-4":{"App\\":"app/"}},"extra":{"laravel":{"dont-discover":["spatie/laravel-route-attributes"]}}}"#;
    p.put("composer.json", composer);
    assert!(p.routes().is_empty());
    p.put("bootstrap/providers.php",r#"<?php use Spatie\RouteAttributes\RouteAttributesServiceProvider as Routes; return [Routes::class];"#);
    assert_eq!(p.routes().len(), 1);
    p.put("vendor/composer/installed.json", r#"{"packages":[]}"#);
    assert!(p.routes().is_empty());
}

#[test]
fn dynamic_disabled_and_unknown_directories_do_not_invent_routes() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; #[\Spatie\RouteAttributes\Attributes\Get('/')] class ExampleController {}"#);
    for config in [
        "['enabled'=>false]",
        "['enabled'=>env('ROUTES',true)]",
        "['directories'=>find_controllers()]",
        "['directories'=>[app_path('Http/Controllers')=>['patterns'=>['/regex/']]]]",
    ] {
        p.put(
            "config/route-attributes.php",
            &format!("<?php return {config};"),
        );
        assert!(p.routes().is_empty(), "{config}");
    }
}

#[test]
fn php_level_options_override_explicit_platform_but_never_package_constraints() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('/',name:'home')] function index(){} }"#);
    assert_eq!(p.routes().len(), 1);
    assert!(project_routes_with_options(
        p.root(),
        &BTreeMap::new(),
        &AttributeRouteOptions {
            php_level: Some((7, 4))
        }
    )
    .is_empty());
    p.put(
        "composer.json",
        r#"{"autoload":{"psr-4":{"App\\":"app/"}},"config":{"platform":{"php":"7.4.33"}}}"#,
    );
    assert!(p.routes().is_empty());
    assert_eq!(
        project_routes_with_options(
            p.root(),
            &BTreeMap::new(),
            &AttributeRouteOptions {
                php_level: Some((8, 3))
            }
        )
        .len(),
        1
    );
}

#[test]
fn overlays_cover_new_controller_config_and_installed_metadata() {
    let p = Project::new();
    let file = p.root().join("app/Http/Controllers/NewController.php");
    let source = Arc::<str>::from(
        r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\Get; class NewController { #[Get('new',name:'new')] function index(){} }"#,
    );
    let mut overlays = BTreeMap::from([(file.clone(), source)]);
    let routes = project_routes_with_sources(p.root(), &overlays);
    assert_eq!(named(&routes, "new").file, file);
    overlays.insert(
        p.root().join("config/route-attributes.php"),
        Arc::from("<?php return ['enabled'=>false];"),
    );
    assert!(project_routes_with_sources(p.root(), &overlays).is_empty());
    overlays.remove(&p.root().join("config/route-attributes.php"));
    overlays.insert(
        p.root().join("vendor/composer/installed.json"),
        Arc::from(r#"{"packages":[]}"#),
    );
    assert!(project_routes_with_sources(p.root(), &overlays).is_empty());
}

#[test]
fn class_groups_prefix_names_where_overrides_domain_config_defaults() {
    let p = Project::new();
    p.put(
        "config/domains.php",
        "<?php return ['admin'=>'admin.example.test'];",
    );
    p.controller(r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\{Group,Prefix,Domain,Get,WhereNumber,Defaults,ScopeBindings,WithTrashed};
 #[Prefix('ignored'),Domain('ignored.test'), Group(prefix:'one',as:'one.',where:['id'=>'group']), Group(prefix:'two',domain:'second.test',as:'two.')]
 #[WhereNumber('id'), Defaults('lang','en'), ScopeBindings,WithTrashed]
 class ExampleController { #[Get('{id}',name:'show'),Defaults('lang','fr'),ScopeBindings(false),WithTrashed(false)] function show(){} }"#);
    let routes = p.routes();
    assert_eq!(routes.len(), 2);
    let r = named(&routes, "one.show");
    assert_eq!(r.uri, "one/{id}");
    assert_eq!(r.details.wheres["id"], "[0-9]+");
    assert_eq!(r.details.defaults["lang"], "fr");
    assert_eq!(r.details.scope_bindings, Some(false));
    assert!(!r.details.with_trashed);
    assert_eq!(routes[0].details.domain.as_deref(), Some("second.test"));
    p.controller(r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\{DomainFromConfig,Domain,Get}; #[Domain('fallback.test'),DomainFromConfig('domains.admin')] class ExampleController { #[Get('a',name:'a')] function a(){} }"#);
    assert_eq!(
        named(&p.routes(), "a").details.domain.as_deref(),
        Some("admin.example.test")
    );
    p.put(
        "config/domains.php",
        "<?php return ['admin'=>env('DOMAIN')];",
    );
    assert!(p.routes().is_empty());
}

#[test]
fn inherited_methods_keep_physical_attributes_but_parent_class_attributes_do_not_inherit() {
    let p = Project::new();
    p.put("app/BaseController.php",r#"<?php namespace App; use Spatie\RouteAttributes\Attributes\{Prefix,Get}; #[Prefix('parent')] class BaseController { #[Get('base',name:'base')] function inherited(){} }"#);
    p.controller("<?php namespace App\\Http\\Controllers; class ExampleController extends \\App\\BaseController {}");
    let routes = p.routes();
    let r = named(&routes, "base");
    assert_eq!(r.uri, "base");
    assert_eq!(r.file, p.root().join("app/BaseController.php"));
    assert_eq!(r.details.method_location.as_ref().unwrap().path, r.file);
    assert_eq!(
        r.details.controller_location.as_ref().unwrap().path,
        p.root().join("app/Http/Controllers/ExampleController.php")
    );
    p.controller("<?php namespace App\\Http\\Controllers; class ExampleController extends \\App\\BaseController { function inherited(){} }");
    assert!(p.routes().is_empty());
}

#[test]
fn trait_alias_and_conflict_do_not_choose_arbitrary_method() {
    let p = Project::new();
    for name in ["A", "B"] {
        p.put(&format!("app/{name}.php"),&format!("<?php namespace App; trait {name} {{ #[\\Spatie\\RouteAttributes\\Attributes\\Get('{name}',name:'{name}')] function run(){{}} }}"));
    }
    p.controller("<?php namespace App\\Http\\Controllers; class ExampleController { use \\App\\A, \\App\\B; }");
    assert!(p.routes().is_empty());
    p.controller("<?php namespace App\\Http\\Controllers; class ExampleController { use \\App\\A, \\App\\B { \\App\\A::run insteadof \\App\\B; \\App\\B::run as alternate; } }");
    let routes = p.routes();
    assert_eq!(named(&routes, "A").controller.as_ref().unwrap().1, "run");
    assert_eq!(
        named(&routes, "B").controller.as_ref().unwrap().1,
        "alternate"
    );
}

#[test]
fn spoofed_short_attributes_dynamic_values_and_named_argument_mistakes_are_not_routes() {
    let p = Project::new();
    for attr in [
        "Get('a',name:'x')",
        "\\Symfony\\Component\\Routing\\Attribute\\Route('/a',name:'x')",
        "\\Spatie\\RouteAttributes\\Attributes\\Get($uri,name:'x')",
        "\\Spatie\\RouteAttributes\\Attributes\\Get(uri:'a',Name:'x')",
        "\\Spatie\\RouteAttributes\\Attributes\\Get(...$args)",
    ] {
        p.controller(&format!("<?php namespace App\\Http\\Controllers; class ExampleController {{ #[{attr}] function x(){{}} }}"));
        assert!(p.routes().is_empty(), "{attr}");
    }
}

#[test]
fn configured_namespace_directory_patterns_and_group_options() {
    let p = Project::new();
    p.put(
        "composer.json",
        r#"{"autoload":{"psr-4":{"App\\":"app/","Api\\":"api/"}}}"#,
    );
    p.put("config/route-attributes.php",r#"<?php return ['directories'=>[base_path('api')=>['namespace'=>'Api\\','base_path'=>base_path('api'),'prefix'=>'v2','as'=>'api.','middleware'=>['api'],'patterns'=>['*Controller.php'],'not_patterns'=>['Skip*']]]];"#);
    p.put("api/ReadController.php",r#"<?php namespace Api; class ReadController { #[\Spatie\RouteAttributes\Attributes\Get('read',name:'read')] function index(){} }"#);
    p.put("api/SkipController.php",r#"<?php namespace Api; class SkipController { #[\Spatie\RouteAttributes\Attributes\Get('skip',name:'skip')] function index(){} }"#);
    let routes = p.routes();
    assert_eq!(routes.len(), 1);
    let r = named(&routes, "api.read");
    assert_eq!(r.uri, "v2/read");
    assert_eq!(r.middleware[0], "api");
}

#[test]
fn resource_api_shallow_parameters_names_and_source_location() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\{ApiResource,Prefix,Domain,WhereNumber,Defaults}; #[Prefix('api'),Domain('api.example.test'),WhereNumber('comment'),Defaults('unused','ignored')]
 #[ApiResource('photos.comments',only:['index','show','update'],names:['show'=>'comment.detail'],parameters:['photos'=>'image','comments'=>'remark'],shallow:true)]
 class ExampleController { function index(){} function show(){} function update(){} }"#);
    let routes = p.routes();
    assert_eq!(routes.len(), 3);
    let list = named(&routes, "photos.comments.index");
    assert_eq!(list.uri, "api/photos/{image}/comments");
    let show = named(&routes, "comment.detail");
    assert_eq!(show.uri, "api/comments/{remark}");
    assert_eq!(show.details.domain.as_deref(), Some("api.example.test"));
    assert!(show.details.wheres.is_empty());
    assert!(show.details.defaults.is_empty());
    assert_eq!(
        show.details.method_location.as_ref().unwrap().path,
        show.file
    );
    assert_eq!(named(&routes, "comments.update").methods, ["PUT", "PATCH"]);
}

#[test]
fn literal_route_custom_verbs_any_fallback_and_method_overrides() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; use Spatie\RouteAttributes\Attributes\{Route,Any,Fallback,Where,WhereIn}; #[Where('id','class')]
 class ExampleController { #[Route(['get','PURGE'],'item/{id}',name:'item'), WhereIn('id',['red','blue'])] function item(){} #[Any('{fallback}',name:'fallback'),Fallback] function fallback(){} }"#);
    let routes = p.routes();
    let r = named(&routes, "item");
    assert_eq!(r.methods, ["GET", "PURGE", "HEAD"]);
    assert_eq!(r.details.wheres["id"], "red|blue");
    assert_eq!(named(&routes, "fallback").methods.len(), 7);
    assert!(named(&routes, "fallback").details.fallback);
}

#[test]
fn registered_attribute_route_produces_real_action_completion_and_navigation() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('read',name:'read')] public function show(){} }"#);
    let memory = Arc::new(MemorySource::default());
    let controller = p.root().join("app/Http/Controllers/ExampleController.php");
    memory.insert(&controller, &std::fs::read_to_string(&controller).unwrap());
    let call = p.root().join("call.php");
    let text = "<?php action([\\App\\Http\\Controllers\\ExampleController::class, 'sh']);";
    memory.insert(&call, text);
    let db = PhpDb::new(memory);
    let routes = p.routes();
    let paths = vec![controller];
    let aliases = BTreeMap::new();
    let project = ActionProject {
        db: &db,
        routes: &routes,
        facade_aliases: &aliases,
        source_paths: &paths,
        cancellation: None,
    };
    let offset = TextSize::new(text.find("sh'").unwrap() as u32 + 2);
    let context = project.context(&call, offset).unwrap();
    assert!(matches!(context.slot, ActionSlot::Method { .. }));
    let targets = project.complete(&context);
    let show = targets.iter().find(|t| t.name == "show").unwrap();
    assert!(show.registered);
    assert_eq!(show.location.path, paths[0]);
}

#[test]
fn configured_external_directory_is_real_provider_input_not_project_containment_guess() {
    let p = Project::new();
    let external = tempfile::tempdir().unwrap();
    let file = external.path().join("ExternalController.php");
    std::fs::write(&file,r#"<?php namespace External; class ExternalController { #[\Spatie\RouteAttributes\Attributes\Get('outside',name:'outside')] function index(){} }"#).unwrap();
    let root = external
        .path()
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    p.put(
        "config/route-attributes.php",
        &format!("<?php return ['directories'=>['External\\\\'=>'{root}']];"),
    );
    p.put("composer.json", &serde_json::json!({"autoload":{"psr-4":{"App\\":"app/","External\\":external.path().to_string_lossy()}}}).to_string());
    let routes = p.routes();
    assert_eq!(named(&routes, "outside").file, file);
}

#[test]
fn package_vendor_dir_install_path_and_controller_path_mapping_are_authoritative() {
    let p = Project::new();
    std::fs::rename(p.root().join("vendor"), p.root().join("deps")).unwrap();
    p.put(
        "composer.json",
        r#"{"config":{"vendor-dir":"deps"},"autoload":{"psr-4":{"App\\":"app/"}}}"#,
    );
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('ok',name:'ok')] function index(){} }"#);
    assert_eq!(p.routes().len(), 1);
    p.controller(r#"<?php namespace App\Http\Controllers; class WrongFileName { #[\Spatie\RouteAttributes\Attributes\Get('wrong',name:'wrong')] function index(){} }"#);
    assert!(p.routes().is_empty());
}

#[test]
fn competing_attribute_definition_in_overlay_cannot_impersonate_installed_provider() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('a',name:'a')] function index(){} }"#);
    let overlays=BTreeMap::from([(p.root().join("fake.php"),Arc::from("<?php namespace Spatie\\RouteAttributes\\Attributes; class Get {function __construct($uri,$name=null){}}"))]);
    assert!(project_routes_with_sources(p.root(), &overlays).is_empty());
}

#[test]
fn plain_route_files_remain_available_without_an_attribute_provider() {
    let p = Project::new();
    p.put("vendor/composer/installed.json", r#"{"packages":[]}"#);
    p.put(
        "routes/web.php",
        r#"<?php Route::get('plain',fn()=>1)->name('plain');"#,
    );
    let routes = p.routes();
    assert_eq!(routes.len(), 1);
    assert_eq!(named(&routes, "plain").details, RouteDetails::default());
}

#[test]
fn generated_composer_classmap_is_captured_without_running_it() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('mapped',name:'mapped')] function index(){} }"#);
    p.put("vendor/composer/autoload_classmap.php",r#"<?php $vendorDir = dirname(__DIR__); $baseDir = dirname($vendorDir); return array('App\\Http\\Controllers\\ExampleController' => $baseDir . '/app/Http/Controllers/ExampleController.php');"#);
    assert_eq!(named(&p.routes(), "mapped").uri, "mapped");
    p.put(
        "vendor/composer/autoload_classmap.php",
        r#"<?php return make_classmap();"#,
    );
    assert!(p.routes().is_empty());
}

/// `composer install` with `optimize-autoloader` (Laravel's default) writes
/// thousands of classmap entries; they must not hide attribute routes.
#[test]
fn optimized_composer_classmap_with_thousands_of_entries_is_captured() {
    let p = Project::new();
    p.controller(r#"<?php namespace App\Http\Controllers; class ExampleController { #[\Spatie\RouteAttributes\Attributes\Get('mapped',name:'mapped')] function index(){} }"#);
    let mut map = String::from("<?php\n\n// autoload_classmap.php @generated by Composer\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n");
    for n in 0..5000 {
        map.push_str(&format!(
            "    'Vendor\\\\Package\\\\Class{n}' => $vendorDir . '/vendor/package/src/Class{n}.php',\n"
        ));
    }
    map.push_str("    'App\\\\Http\\\\Controllers\\\\ExampleController' => $baseDir . '/app/Http/Controllers/ExampleController.php',\n    'Composer\\\\InstalledVersions' => __DIR__ . '/..' . '/composer/InstalledVersions.php',\n);\n");
    p.put("vendor/composer/autoload_classmap.php", &map);
    assert_eq!(named(&p.routes(), "mapped").uri, "mapped");
    // A computed entry still makes the whole classmap unknown.
    p.put(
        "vendor/composer/autoload_classmap.php",
        &map.replace(
            "$vendorDir . '/vendor/package/src/Class7.php'",
            "$vendorDir . PATH",
        ),
    );
    assert!(p.routes().is_empty());
}

#[test]
fn inherited_private_methods_are_not_reflection_methods_of_child() {
    let p = Project::new();
    p.put("app/BaseController.php",r#"<?php namespace App; class BaseController { #[\Spatie\RouteAttributes\Attributes\Get('hidden',name:'hidden')] private function hidden(){} #[\Spatie\RouteAttributes\Attributes\Get('visible',name:'visible')] protected function visible(){} }"#);
    p.controller("<?php namespace App\\Http\\Controllers; class ExampleController extends \\App\\BaseController {}");
    let routes = p.routes();
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].name.as_deref(), Some("visible"));
}

#[test]
fn expression_fragments_keep_constructor_defaults_and_overlay_literal_ranges() {
    let p = Project::new();
    let source = r#"<?php namespace App\Http\Controllers;
use Spatie\RouteAttributes\Attributes\Get;
class ExampleController { #[Get('before', name:'original')] public function show() {} }
"#;
    p.controller(source);
    let routes = p.routes();
    let route = named(&routes, "original");
    assert_eq!(route.uri, "before");
    assert_eq!(&source[route.range], "original");
    // Empty constructor array defaults must remain known, not InlineHtml or
    // fabricated defaults. Overlay expression ranges remain physical bytes.
    assert_eq!(
        route.middleware,
        ["Illuminate\\Routing\\Middleware\\SubstituteBindings"]
    );
    let updated = source
        .replace("'before'", "'after'")
        .replace("'original'", "'updated'");
    let overlays = BTreeMap::from([(
        p.root().join("app/Http/Controllers/ExampleController.php"),
        Arc::<str>::from(updated.clone()),
    )]);
    let routes = project_routes_with_sources(p.root(), &overlays);
    let route = named(&routes, "updated");
    assert_eq!(route.uri, "after");
    assert_eq!(&updated[route.range], "updated");
    assert!(!routes
        .iter()
        .any(|route| route.name.as_deref() == Some("original")));
}
