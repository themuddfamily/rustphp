//! Source fixtures mirror the official Symfony loader/configurator APIs linked
//! in route_config.rs. They never include PHP or invoke bin/console.
use super::*;
use crate::php::symfony::{
    self,
    context::{self, RefKind},
};
fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    root
}
fn settings() -> SymfonySettings {
    SymfonySettings {
        use_console: false,
        ..Default::default()
    }
}
fn route<'a>(inventory: &'a Inventory, name: &str) -> &'a Route {
    inventory
        .routes
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("Missing {name}: {:?}", inventory))
}
#[test]
fn xml_imports_environment_defaults_order_and_source_locations() {
    let root = fixture(&[
        (
            "config/routes.xml",
            r#"<?xml version="1.0"?>
<routes xmlns="http://symfony.com/schema/routing">
 <import resource="parts.xml" prefix="/admin" name-prefix="admin_" methods="POST"><default key="_controller">App\Controller\Admin::index</default></import>
 <when env="dev"><route id="dev" path="/_debug"/></when>
 <when env="prod"><route id="prod" path="/prod"/></when>
 <route id="override" path="/last"/>
</routes>"#,
        ),
        (
            "config/parts.xml",
            r#"<routes><route id="home" path="/" methods="GET"/><route id="override" path="/earlier"/></routes>"#,
        ),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    let home = route(&inventory, "admin_home");
    assert_eq!(
        (&*home.path, &*home.methods, &*home.controller),
        ("/admin/", "POST", "App\\Controller\\Admin::index")
    );
    assert!(home.location.as_ref().unwrap().path.ends_with("parts.xml"));
    assert_eq!(route(&inventory, "override").path, "/last");
    assert!(inventory.routes.iter().all(|r| r.name != "prod"));
    assert_eq!(route(&inventory, "dev").location.as_ref().unwrap().line, 4);
}
#[test]
fn configurator_imports_aliases_nested_collections_and_default_timing() {
    let root = fixture(&[
        (
            "config/routes.php",
            r#"<?php
use Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator;
use App\Controller\BlogController as Blog;
return static function (RoutingConfigurator $routes): void {
 $routes->import(__DIR__.'/parts.xml')->prefix('/v1')->namePrefix('v1_');
 $group=$routes->collection('admin_')->prefix('/admin')->methods(['GET']);
 $group->add('home','/')->controller([Blog::class,'index']);
 $group->methods(['POST']);
 $group->add('write','/write')->controller(Blog::class);
 $group->collection('nested_')->prefix('/nested')->add('show','/{id}');
 if ('dev' === $routes->env()) { $routes->add('debug','/_debug'); }
 elseif ('prod' === $routes->env()) { $routes->add('prod','/prod'); }
};"#,
        ),
        (
            "config/parts.xml",
            r#"<routes><route id="raw" path="/raw"/></routes>"#,
        ),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "v1_raw").path, "/v1/raw");
    let home = route(&inventory, "admin_home");
    assert_eq!(
        (&*home.path, &*home.methods, &*home.controller),
        ("/admin/", "GET", "App\\Controller\\BlogController::index")
    );
    assert_eq!(route(&inventory, "admin_write").methods, "POST");
    assert_eq!(
        route(&inventory, "admin_nested_show").path,
        "/admin/nested/{id}"
    );
    assert!(inventory.routes.iter().any(|r| r.name == "debug"));
    assert!(inventory.routes.iter().all(|r| r.name != "prod"));
}
#[test]
fn returned_collection_native_route_objects_and_ordered_mutations() {
    let root = fixture(&[(
        "config/routes.php",
        r#"<?php
use Symfony\Component\Routing\{Route, RouteCollection};
$routes = new RouteCollection();
$routes->add('first',new Route('/a',['_controller'=>'App\\C::first'],[],[],'',[],['GET']));
$routes->addPrefix('/before');
$routes->add('second',new Route('/b'));
$routes->addNamePrefix('legacy_');
return $routes;"#,
    )]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    let first = route(&inventory, "legacy_first");
    assert_eq!(
        (&*first.path, &*first.methods, &*first.controller),
        ("/before/a", "GET", "App\\C::first")
    );
    assert_eq!(route(&inventory, "legacy_second").path, "/b");
}
#[test]
fn legacy_collection_builder_mount_and_import_signature() {
    let root = fixture(&[
        (
            "config/routes.php",
            r#"<?php
use Symfony\Component\Routing\RouteCollectionBuilder as Builder;
$routes = new Builder($loader);
 $child=$routes->createBuilder();
 $child->add('/x','App\\C::x','x')->setMethods(['GET']);
 $routes->mount('/api',$child);
 $routes->import('parts.xml','/old','xml')->setMethods(['POST']);
 $routes->setMethods(['PATCH']);
 return $routes->build();
"#,
        ),
        (
            "config/parts.xml",
            r#"<routes><route id="old" path="/old"/></routes>"#,
        ),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "x").path, "/api/x");
    assert_eq!(route(&inventory, "x").methods, "GET");
    assert_eq!(route(&inventory, "old").path, "/old/old");
    assert_eq!(route(&inventory, "old").methods, "POST");
}
#[test]
fn modern_static_arrays_localized_paths_and_exact_key_lines() {
    let root = fixture(&[(
        "config/routes.php",
        r#"<?php
namespace Symfony\Component\Routing\Loader\Configurator;
use App\Controller\PageController;
return Routes::config([
 'about'=>['path'=>['en'=>'/about','fr'=>'/a-propos'],'controller'=>[PageController::class,'about'],'methods'=>['GET']],
 'when@prod'=>['production'=>['path'=>'/prod']],
]);"#,
    )]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    let about = route(&inventory, "about.en");
    assert_eq!(about.controller, "App\\Controller\\PageController::about");
    assert_eq!(about.location.as_ref().unwrap().line, 5);
    assert_eq!(route(&inventory, "about.fr").path, "/a-propos");
    assert!(inventory.routes.iter().all(|r| r.name != "production"));
}
#[test]
fn annotation_aliases_prefixes_methods_env_invokable_and_unrelated_docblocks() {
    let root = fixture(&[
        (
            "config/routes.xml",
            r#"<routes><import resource="../src/Controller/" type="annotation" prefix="/api" name-prefix="api_"/></routes>"#,
        ),
        (
            "src/Controller/News.php",
            r#"<?php
namespace App\Controller;
use Symfony\Component\Routing\Annotation as Routing;
/** @Routing\Route("/news", name="news_", methods={"GET"}) */
class NewsController {
 /** @Routing\Route("/{id}", name="show", methods={"HEAD"}) */
 public function show() {}
 /** @Routing\Route("/dev", name="dev", env="dev") */
 public function debug() {}
 /** @Routing\Route("/prod", name="prod", env="prod") */
 public function production() {}
 /** @Routing\Route("/never", name="never") */
 private $unrelated;
 public function unrelated() {}
}
"#,
        ),
        (
            "src/Controller/Invoke.php",
            r#"<?php
namespace App\Controller;
use Symfony\Component\Routing\Annotation\Route;
/** @Route("/invoke", name="invoke") */
class InvokeController { public function __invoke() {} }
"#,
        ),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    let show = route(&inventory, "api_news_show");
    assert_eq!(
        (&*show.path, &*show.methods, &*show.controller),
        (
            "/api/news/{id}",
            "GET|HEAD",
            "App\\Controller\\NewsController::show"
        )
    );
    assert_eq!(
        route(&inventory, "api_invoke").controller,
        "App\\Controller\\InvokeController"
    );
    assert!(inventory
        .routes
        .iter()
        .all(|r| !r.name.ends_with("prod") && !r.name.ends_with("never")));
    assert_eq!(
        inventory
            .routes
            .iter()
            .filter(|r| r.name == "api_news_show")
            .count(),
        1
    );
}
#[test]
fn overlays_cross_format_graph_and_actual_reference_consumers_share_inventory() {
    let root = fixture(&[
        (
            "config/routes.yaml",
            "group:\n  resource: parts.xml\n  prefix: /first\n  name_prefix: first_\n",
        ),
        (
            "config/parts.xml",
            r#"<routes><route id="show" path="/{id}"/></routes>"#,
        ),
    ]);
    let path = root.path().join("config/routes.yaml");
    let overlay = "group:\n  resource: parts.xml\n  prefix: /unsaved\n  name_prefix: changed_\n";
    let project = symfony::load_with_overlays(
        root.path(),
        &settings(),
        Path::new("/must-not-run-php"),
        &[(path, overlay.into())],
    );
    let candidates = context::candidates(&project, RefKind::Route);
    assert!(candidates
        .iter()
        .any(|(name, path)| name == "changed_show" && path.contains("/unsaved/{id}")));
    assert!(project.route("first_show").is_none());
    for source in [
        "<?php $this->generateUrl('changed_show');",
        "<?php $this->redirectToRoute('changed_show');",
        "{{ path('changed_show') }}",
        "{{ url('changed_show') }}",
    ] {
        let at = source.find("changed_show").unwrap() + 2;
        let reference = context::reference_at(Path::new("view.php"), source, at).unwrap();
        assert_eq!(reference.kind, RefKind::Route);
        assert!(
            context::declaration(&project, Path::new("templates"), &reference)
                .unwrap()
                .path
                .ends_with("parts.xml")
        );
        assert!(context::unknown_references(
            Path::new("view.php"),
            source,
            &project,
            Path::new("templates")
        )
        .is_empty());
    }
    assert_eq!(project.route("changed_show").unwrap().methods, "ANY");
    assert_eq!(
        context::unknown_references(
            Path::new("view.php"),
            "<?php $this->generateUrl('missing');",
            &project,
            Path::new("templates")
        )
        .len(),
        1
    );
}
#[test]
fn canonical_cycles_dynamic_conditions_unavailable_resources_and_explicit_roots() {
    let root = fixture(&[
        (
            "config/routes.yaml",
            "cycle:\n  resource: cycle.xml\nmissing:\n  resource: '@Unknown/routes.php'\n",
        ),
        (
            "config/cycle.xml",
            r#"<routes><import resource="./../config/routes.yaml"/><route id="finite" path="/finite"/></routes>"#,
        ),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(inventory.incomplete);
    assert!(inventory.errors.iter().any(|e| e.contains("cycle")));
    assert_eq!(route(&inventory, "finite").path, "/finite");
    assert!(inventory.routes.len() < 3);
    let root = fixture(&[(
        "config/routes.php",
        r#"<?php
use Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator;
return function(RoutingConfigurator $routes) { if ($dynamic) {$routes->add('guessed','/wrong');} $routes->import($computed);$routes->add('known','/known'); };
"#,
    )]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(inventory.incomplete);
    assert!(inventory.routes.iter().all(|r| r.name != "guessed"));
    assert_eq!(route(&inventory, "known").path, "/known");
    let mut model = SymfonyProjectForTest::from(inventory);
    assert!(context::unknown_references(
        Path::new("c.php"),
        "<?php $this->generateUrl('unproven');",
        &model.0,
        Path::new("templates")
    )
    .is_empty());
    model.0.route_incomplete = false;
    assert_eq!(
        context::unknown_references(
            Path::new("c.php"),
            "<?php $this->generateUrl('unproven');",
            &model.0,
            Path::new("templates")
        )
        .len(),
        1
    );
    let root = fixture(&[
        (
            "config/routes.xml",
            r#"<routes><import resource="@Catalog/routes.xml" name-prefix="catalog_"/></routes>"#,
        ),
        (
            "packages/catalog/routes.xml",
            r#"<routes><route id="list" path="/catalog"/></routes>"#,
        ),
    ]);
    let mut configured = settings();
    configured
        .route_import_roots
        .insert("Catalog".into(), "packages/catalog".into());
    let inventory = load(root.path(), &configured, &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "catalog_list").path, "/catalog");
}
struct SymfonyProjectForTest(symfony::SymfonyProject);
impl From<Inventory> for SymfonyProjectForTest {
    fn from(value: Inventory) -> Self {
        Self(symfony::SymfonyProject {
            routes: value.routes,
            route_incomplete: value.incomplete,
            ..Default::default()
        })
    }
}
#[test]
fn malformed_xml_never_resolves_entities_and_dynamic_php_never_runs() {
    let root = fixture(&[(
        "config/routes.xml",
        r#"<!DOCTYPE routes SYSTEM "file:///etc/passwd"><routes><route id="unsafe" path="&external;"/></routes>"#,
    )]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(inventory.incomplete);
    assert!(inventory.routes.is_empty());
    let root = fixture(&[(
        "config/routes.php",
        "<?php return execute_arbitrary_application_code();",
    )]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(inventory.incomplete);
    assert!(inventory.routes.is_empty());
}

#[test]
fn annotation_locales_excludes_and_glob_zero_depth_are_proven() {
    let root=fixture(&[("config/routes.yaml","controllers:\n  resource: '../src/Controller/**/*.php'\n  type: annotation\n  prefix: /api\n  exclude: '../src/Controller/Excluded.php'\n"),("src/Controller/Page.php",r#"<?php
namespace App\Controller;
use Symfony\Component\Routing\Annotation\Route;
class PageController {
 /** @Route({"en" = "/about", "fr" = "/a-propos"}, name="about") */
 public function about() {}
}
"#),("src/Controller/Excluded.php",r#"<?php
use Symfony\Component\Routing\Annotation\Route;
class ExcludedController {
 /** @Route("/excluded", name="excluded") */
 public function excluded() {}
}
"#)]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "about.en").path, "/api/about");
    assert_eq!(route(&inventory, "about.fr").path, "/api/a-propos");
    assert!(inventory
        .routes
        .iter()
        .all(|route| route.name != "excluded"));
}

#[test]
fn explicit_external_files_roots_globs_and_unsaved_overlays_are_loaded() {
    let outer = tempfile::tempdir().unwrap();
    let project = outer.path().join("project");
    let shared = outer.path().join("shared");
    std::fs::create_dir_all(project.join("config")).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    let external = shared.join("routes.xml");
    std::fs::write(
        &external,
        "<routes><route id=\"external\" path=\"/external\"/></routes>",
    )
    .unwrap();
    std::fs::write(
        shared.join("extra.xml"),
        "<routes><route id=\"extra\" path=\"/extra\"/></routes>",
    )
    .unwrap();
    std::fs::write(
        project.join("config/routes.yaml"),
        "external:\n  resource: '../../shared/routes.xml'\n  name_prefix: imported_\n",
    )
    .unwrap();
    let mut configured = settings();
    configured
        .route_entrypoints
        .push(shared.join("extra.xml").to_string_lossy().into());
    let overlay = "<routes><route id=\"external\" path=\"/unsaved\"/></routes>";
    let inventory = load(&project, &configured, &[(external.clone(), overlay.into())]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "imported_external").path, "/unsaved");
    assert_eq!(route(&inventory, "extra").path, "/extra");
    std::fs::write(
        project.join("config/routes.yaml"),
        format!(
            "external:\n  resource: '{}'\n  name_prefix: absolute_\n",
            external.display()
        ),
    )
    .unwrap();
    let inventory = load(&project, &configured, &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "absolute_external").path, "/external");
    configured
        .route_import_roots
        .insert("Shared".into(), shared.to_string_lossy().into());
    std::fs::write(
        project.join("config/routes.yaml"),
        "external:\n  resource: '@Shared/*.xml'\n  prefix: /alias\n  name_prefix: alias_\n",
    )
    .unwrap();
    let inventory = load(&project, &configured, &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "alias_external").path, "/alias/external");
    assert_eq!(route(&inventory, "alias_extra").path, "/alias/extra");
    configured.route_import_roots.clear();
    configured.route_entrypoints = vec![shared.join("*.xml").to_string_lossy().into()];
    std::fs::write(project.join("config/routes.yaml"), "{}\n").unwrap();
    let inventory = load(&project, &configured, &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(route(&inventory, "external").path, "/external");
    assert_eq!(route(&inventory, "extra").path, "/extra");
}

#[test]
fn environment_files_import_in_kernel_order_and_later_names_replace_earlier() {
    let root = fixture(&[
        (
            "config/routes/dev/first.yaml",
            "same:\n  path: /environment\n",
        ),
        (
            "config/routes/global.xml",
            "<routes><route id=\"same\" path=\"/global\"/></routes>",
        ),
        ("config/routes.yaml", "same:\n  path: /main\n"),
    ]);
    let inventory = load(root.path(), &settings(), &[]);
    assert!(!inventory.incomplete, "{inventory:?}");
    assert_eq!(
        inventory
            .routes
            .iter()
            .filter(|route| route.name == "same")
            .count(),
        1
    );
    assert_eq!(route(&inventory, "same").path, "/main");
}

#[cfg(unix)]
#[test]
fn external_directory_walks_do_not_follow_links_outside_declared_root() {
    let outer = tempfile::tempdir().unwrap();
    let project = outer.path().join("project");
    let declared = outer.path().join("declared");
    let other = outer.path().join("other");
    for dir in [project.join("config"), declared.clone(), other.clone()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        declared.join("route.xml"),
        "<routes><route id=\"declared\" path=\"/declared\"/></routes>",
    )
    .unwrap();
    std::fs::write(
        other.join("route.xml"),
        "<routes><route id=\"outside\" path=\"/outside\"/></routes>",
    )
    .unwrap();
    std::os::unix::fs::symlink(&other, declared.join("escape")).unwrap();
    std::fs::write(
        project.join("config/routes.xml"),
        format!(
            "<routes><import resource=\"{}\"/></routes>",
            declared.display()
        ),
    )
    .unwrap();
    let inventory = load(&project, &settings(), &[]);
    assert!(inventory.incomplete);
    assert_eq!(route(&inventory, "declared").path, "/declared");
    assert!(inventory.routes.iter().all(|route| route.name != "outside"));
}

#[test]
fn registered_bundle_aliases_resolve_through_the_composer_psr4_map() {
    let root = fixture(&[
        (
            "config/bundles.php",
            "<?php\nreturn [\n    Acme\\DemoBundle\\AcmeDemoBundle::class => ['all' => true],\n    Missing\\NopeBundle::class => ['all' => true],\n];\n",
        ),
        (
            "vendor/composer/autoload_psr4.php",
            "<?php\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\nreturn array(\n    'Acme\\\\DemoBundle\\\\' => array($vendorDir . '/acme/demo-bundle/src'),\n    'App\\\\' => array($baseDir . '/src'),\n);\n",
        ),
        (
            "vendor/acme/demo-bundle/src/AcmeDemoBundle.php",
            "<?php namespace Acme\\DemoBundle; class AcmeDemoBundle {}",
        ),
        (
            "vendor/acme/demo-bundle/src/Resources/config/routing.xml",
            "<routes><route id=\"acme_demo\" path=\"/demo\"/></routes>",
        ),
        (
            "config/routes.yaml",
            "acme:\n  resource: '@AcmeDemoBundle/Resources/config/routing.xml'\n  prefix: /bundle\nlogout:\n  resource: security.route_loader.logout\n  type: service\n",
        ),
    ]);
    let roots = crate::php::symfony::scan::bundle_roots(root.path());
    assert_eq!(roots.len(), 1, "{roots:?}");
    assert!(roots["AcmeDemoBundle"].ends_with("acme/demo-bundle/src"));
    let inventory = load(root.path(), &settings(), &[]);
    assert_eq!(route(&inventory, "acme_demo").path, "/bundle/demo");
    // The loader service is reported once and never scanned from disk.
    assert!(inventory.incomplete);
    assert!(
        inventory
            .errors
            .iter()
            .any(|e| e.contains("loader service security.route_loader.logout")),
        "{:?}",
        inventory.errors
    );
    assert!(!inventory
        .errors
        .iter()
        .any(|e| e.contains("No routing import matches")));
    // An explicit root still wins over the located bundle.
    let mut configured = settings();
    configured
        .route_import_roots
        .insert("AcmeDemoBundle".into(), "config".into());
    std::fs::write(
        root.path().join("config/routing.xml"),
        "<routes><route id=\"local\" path=\"/local\"/></routes>",
    )
    .unwrap();
    std::fs::write(
        root.path().join("config/routes.yaml"),
        "acme:\n  resource: '@AcmeDemoBundle/routing.xml'\n",
    )
    .unwrap();
    let inventory = load(root.path(), &configured, &[]);
    assert_eq!(route(&inventory, "local").path, "/local");
}
