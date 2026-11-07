use super::*;
use crate::php::{
    cms::drupal::{self, DrupalProject, Extension, Service},
    db::{MemorySource, PhpDb},
    types::PhpType,
};
use rustphp_syntax::php::PhpNodeKind as N;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
fn fixture() -> (PhpDb, Arc<DrupalProject>) {
    let source = Arc::new(MemorySource::new());
    let api = r"<?php use Drupal\Core\Form\FormStateInterface as State;
/**
 * Alter a form.
 * @param array<string, mixed> $form
 * @param State $state
 * @param string $id
 */
function hook_form_alter(array &$form, State $state, $id) {}
/** @param \Drupal\Core\Entity\EntityInterface $entity */
function hook_entity_presave($entity) {}
function hook_form_FORM_ID_alter(array &$form, State $state) {}
";
    source.insert("/site/core/form.api.php", api);
    source.insert(
        "/site/modules/demo/Types.php",
        r"<?php namespace Drupal\demo\Controller;
class Base { public function inherited() {} }
class Page extends Base {public function hello() {} private function hidden() {}}",
    );
    source.insert(
        "/site/modules/demo/demo.module",
        r"<?php
function demo_form_alter($form, $state, $id) {$state;}
function demo_form_user_login_alter($form, $state) {$state;}
/** @param \OwnDoc $value */
function demo_entity_presave($value) {$value;}
function demo_unknown($anything) {$anything;}",
    );
    source.insert(
        "/site/modules/demo/src/Hook/Named.php",
        r"<?php namespace Drupal\demo\Hook;
use Drupal\Core\Hook\Attribute\Hook as DrupalHook;
#[DrupalHook('entity_presave', method: 'persist')]
class Named {
public function persist($entity) {$entity;}
#[DrupalHook('form_alter')] public function alter($form,$state,$id) {$state;}
}
#[DrupalHook('entity_presave')]
class Invokable {public function __invoke($entity) {$entity;}}
class Wrong {#[\Unrelated\Hook('entity_presave')] public function save($entity) {$entity;}}
",
    );
    let mut project = DrupalProject {
        root: PathBuf::from("/site"),
        hooks: drupal::scan_api(Path::new("/site/core/form.api.php"), api),
        extensions: vec![Extension {
            name: "demo".into(),
            kind: "module".into(),
            dir: "/site/modules/demo".into(),
        }],
        ..Default::default()
    };
    for (id, class) in [
        ("demo.real", r"Drupal\demo\Controller\Page"),
        ("demo.alias", "demo.real"),
        ("cycle.a", "cycle.b"),
        ("cycle.b", "cycle.a"),
    ] {
        project.services.push(Service {
            id: id.into(),
            class: class.into(),
            path: "/site/modules/demo/demo.services.yml".into(),
            line: 0,
        });
    }
    let project = Arc::new(project);
    let db = PhpDb::new(source);
    db.add_extension(Arc::new(DrupalContext::new(project.clone())));
    (db, project)
}
fn hints(db: &PhpDb, path: &str, name: &str) -> crate::php::FunctionContext {
    let path = Path::new(path);
    let parse = db.parse(path).unwrap();
    let root = parse.syntax_node();
    let function = root
        .descendants()
        .find(|n| {
            matches!(n.kind().node(), Some(N::FunctionDecl | N::MethodDecl))
                && n.children()
                    .any(|c| c.kind().node() == Some(N::Identifier) && c.text() == name)
        })
        .unwrap();
    db.extension_function_context(path, &function)
}
#[test]
fn real_api_positional_facts_and_exact_resolved_attribute_forms() {
    let (db, _) = fixture();
    let path = "/site/modules/demo/demo.module";
    let facts = hints(&db, path, "demo_form_alter");
    assert_eq!(
        facts.parameters[1],
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
    assert_eq!(facts.parameters[2], Some(PhpType::String));
    let facts = hints(&db, path, "demo_form_user_login_alter");
    assert_eq!(
        facts.parameters[1],
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
    assert!(hints(&db, path, "demo_unknown").parameters.is_empty());
    let path = "/site/modules/demo/src/Hook/Named.php";
    for method in ["persist", "__invoke"] {
        assert_eq!(
            hints(&db, path, method).parameters[0],
            Some(PhpType::named(r"Drupal\Core\Entity\EntityInterface"))
        );
    }
    assert_eq!(
        hints(&db, path, "alter").parameters[1],
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
    assert!(hints(&db, path, "save").parameters.is_empty());
}
#[test]
fn native_and_authored_types_win_in_live_inference_and_api_overlay_refreshes() {
    let (db, _) = fixture();
    let path = Path::new("/site/modules/demo/demo.module");
    let text = db.text(path).unwrap();
    let at = text.find("{$state;").unwrap() + 2;
    assert_eq!(
        crate::php::query::type_at(&db, path, rustphp_core::TextSize::new(at as u32)),
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
    let at = text.find("{$value;").unwrap() + 2;
    assert_eq!(
        crate::php::query::type_at(&db, path, rustphp_core::TextSize::new(at as u32)),
        Some(PhpType::named("OwnDoc"))
    );
    db.set_overlay(
        path,
        "<?php function demo_entity_presave(\\NativeOwn $value) {$value;}",
    );
    let changed = db.text(path).unwrap();
    let at = changed.find("{$value;").unwrap() + 2;
    assert_eq!(
        crate::php::query::type_at(&db, path, rustphp_core::TextSize::new(at as u32)),
        Some(PhpType::named("NativeOwn"))
    );
    let api = Path::new("/site/core/form.api.php");
    let changed = db
        .text(api)
        .unwrap()
        .replace("@param string $id", "@param int $id");
    db.set_overlay(api, &changed);
    let original = "<?php function demo_form_alter($form,$state,$id) {}";
    db.set_overlay(path, original);
    assert_eq!(
        hints(&db, path.to_str().unwrap(), "demo_form_alter").parameters[2],
        Some(PhpType::Int)
    );
}
#[test]
fn hook_ambiguity_and_wrong_module_scope_stay_unknown() {
    let (db, project) = fixture();
    let mut project = (*project).clone();
    project.hooks.push(project.hooks[0].clone());
    let provider = DrupalContext::new(Arc::new(project));
    let path = Path::new("/site/modules/demo/demo.module");
    let parse = db.parse(path).unwrap();
    let root = parse.syntax_node();
    let function = root
        .descendants()
        .find(|n| n.kind().node() == Some(N::FunctionDecl))
        .unwrap();
    assert!(crate::php::PhpExtension::function_context(&provider, &db, path, &function).is_none());
    let wrong = Path::new("/elsewhere/demo.module");
    db.set_overlay(wrong, "<?php function demo_form_alter($form,$state,$id) {}");
    let parse = db.parse(wrong).unwrap();
    let function = parse
        .syntax_node()
        .descendants()
        .find(|n| n.kind().node() == Some(N::FunctionDecl))
        .unwrap();
    assert!(db
        .extension_function_context(wrong, &function)
        .parameters
        .is_empty());
}
#[test]
fn yaml_quoted_class_ranges_native_candidates_and_ordinary_navigation() {
    let (db, project) = fixture();
    let path = Path::new("/site/modules/demo/demo.services.yml");
    let src="# π\r\nservices:\r\n  demo.page:\r\n    class: \"\\u0044rupal\\\\demo\\\\Controller\\\\Pa\"\r\n";
    let at = src.find("Pa\"").unwrap() + 2;
    let ctx = yaml_context(&project, path, src, at).unwrap();
    assert_eq!(ctx.prefix, r"Drupal\demo\Controller\Pa");
    assert_eq!(&src[ctx.range], r"\u0044rupal\\demo\\Controller\\Pa");
    let items = candidates(&db, &project, &ctx);
    assert!(items
        .iter()
        .any(|i| i.label == r"Drupal\demo\Controller\Page"
            && i.insert == r"Drupal\\demo\\Controller\\Page"));
    assert!(!items.iter().any(|i| i.label == "demo.alias"));
    let full = "services:\n  demo.page:\n    class: 'Drupal\\demo\\Controller\\Page'\n";
    let at = full.find("Page").unwrap() + 2;
    let ctx = yaml_context(&project, path, full, at).unwrap();
    assert_eq!(
        declaration(&db, &ctx).unwrap().path,
        PathBuf::from("/site/modules/demo/Types.php")
    );
    assert!(yaml_context(&project, Path::new("/site/other.yaml"), full, at).is_none());
    let unrelated = "parameters:\n  class: 'Drupal\\demo\\Controller\\Page'\n";
    assert!(yaml_context(
        &project,
        path,
        unrelated,
        unrelated.find("Page").unwrap() + 2
    )
    .is_none());
}
#[test]
fn yaml_alias_host_ranges_callbacks_services_and_cycles() {
    let (db, project) = fixture();
    let services = Path::new("/site/modules/demo/demo.services.yml");
    let src="parameters:\n  page_class: &page 'Drupal\\demo\\Controller\\Page'\nservices:\n  demo.page:\n    class: *page\n";
    let at = src.rfind("*page").unwrap() + 3;
    let ctx = yaml_context(&project, services, src, at).unwrap();
    assert_eq!(&src[ctx.range], "pa");
    assert!(candidates(&db, &project, &ctx)
        .iter()
        .any(|i| i.insert == "page"));
    assert!(declaration(&db, &ctx).is_some());
    let routes = Path::new("/site/modules/demo/demo.routing.yml");
    let src="demo.page:\n  path: /demo\n  defaults:\n    _controller: 'demo.alias:hello'\n    _form: 'Drupal\\demo\\Controller\\Page'\n";
    let at = src.find("hello").unwrap() + 2;
    let ctx = yaml_context(&project, routes, src, at).unwrap();
    let items = candidates(&db, &project, &ctx);
    assert!(items.iter().any(|i| i.label == "hello"));
    assert!(!items.iter().any(|i| i.label == "hidden"));
    assert!(declaration(&db, &ctx).is_some());
    let inherited = src.replace("hello", "inherited");
    let at = inherited.find("inherited").unwrap() + 3;
    let ctx = yaml_context(&project, routes, &inherited, at).unwrap();
    assert!(declaration(&db, &ctx).is_some());
    let cyclic = src.replace("demo.alias:hello", "cycle.a:hello");
    assert!(yaml_context(&project, routes, &cyclic, cyclic.find("hello").unwrap() + 2).is_none());
    let wrong =
        "demo.page:\n  options:\n    _controller: 'Drupal\\demo\\Controller\\Page::hello'\n";
    assert!(yaml_context(&project, routes, wrong, wrong.find("hello").unwrap() + 2).is_none());
}
/// Real Drupal checkout (RUSTPHP_DRUPAL_ROOT): the core `hook_form_alter()`
/// contract types an untyped custom-module implementation.
#[test]
#[ignore = "needs a Drupal checkout (RUSTPHP_DRUPAL_ROOT)"]
fn real_drupal_form_alter_implementation_is_typed() {
    let root = std::path::PathBuf::from(std::env::var("RUSTPHP_DRUPAL_ROOT").unwrap());
    let project = Arc::new(drupal::load(&root, Some(&root)));
    let source = Arc::new(MemorySource::new());
    let api = root.join("core/lib/Drupal/Core/Form/form.api.php");
    source.insert(api.clone(), &std::fs::read_to_string(&api).unwrap());
    let module = root.join("modules/custom/acme/acme.module");
    let text =
        "<?php\nfunction acme_form_alter(&$form, $form_state, $form_id) {\n  $form_state;\n}\n";
    source.insert(module.clone(), text);
    let db = PhpDb::new(source);
    db.add_extension(Arc::new(DrupalContext::new(project.clone())));
    eprintln!(
        "hooks named form_alter: {:?}; acme extension: {:?}",
        project
            .hooks
            .iter()
            .filter(|h| h.name == "form_alter")
            .map(|h| h.path.clone())
            .collect::<Vec<_>>(),
        project
            .extensions
            .iter()
            .filter(|e| e.name == "acme")
            .map(|e| e.dir.clone())
            .collect::<Vec<_>>()
    );
    let at = text.find("$form_state;").unwrap() + 2;
    assert_eq!(
        crate::php::query::type_at(&db, &module, rustphp_core::TextSize::new(at as u32)),
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
}
/// The same real contract through member completion on the untyped argument.
#[test]
#[ignore = "needs a Drupal checkout (RUSTPHP_DRUPAL_ROOT)"]
fn real_drupal_form_alter_argument_completes_members() {
    let root = std::path::PathBuf::from(std::env::var("RUSTPHP_DRUPAL_ROOT").unwrap());
    let project = Arc::new(drupal::load(&root, Some(&root)));
    let source = Arc::new(MemorySource::new());
    for file in [
        "core/lib/Drupal/Core/Form/form.api.php",
        "core/lib/Drupal/Core/Form/FormStateInterface.php",
    ] {
        let path = root.join(file);
        source.insert(path.clone(), &std::fs::read_to_string(&path).unwrap());
    }
    let module = root.join("modules/custom/acme/acme.module");
    let text =
        "<?php\nfunction acme_form_alter(&$form, $form_state, $form_id) {\n  $form_state->\n}\n";
    source.insert(module.clone(), text);
    let db = PhpDb::new(source);
    db.add_extension(Arc::new(DrupalContext::new(project)));
    let at = text.find("->").unwrap() + 2;
    let result = crate::php::completion::complete(
        &db,
        &module,
        text,
        at,
        &crate::php::completion::CompletionOptions::default(),
    );
    let labels: Vec<String> = result.items.iter().map(|i| i.label.to_string()).collect();
    assert!(labels.iter().any(|l| l == "getValue"), "{labels:?}");
}
/// drupal/drupal checkouts symlink vendor/drupal/core to ../../core: the
/// indexed copy is the same contract, while a different one stays ambiguous.
#[test]
fn path_repository_copy_of_an_api_file_is_not_a_second_contract() {
    let api = "<?php\n/** @param \\Drupal\\Core\\Form\\FormStateInterface $state */\nfunction hook_form_alter(array &$form, $state, $id) {}\n";
    let build = |vendor_api: &str| {
        let source = Arc::new(MemorySource::new());
        source.insert("/site/core/form.api.php", api);
        source.insert("/site/vendor/drupal/core/form.api.php", vendor_api);
        source.insert(
            "/site/modules/demo/demo.module",
            "<?php\nfunction demo_form_alter($form, $state, $id) {$state;}\n",
        );
        let project = DrupalProject {
            root: PathBuf::from("/site"),
            hooks: drupal::scan_api(Path::new("/site/core/form.api.php"), api),
            extensions: vec![Extension {
                name: "demo".into(),
                kind: "module".into(),
                dir: "/site/modules/demo".into(),
            }],
            ..Default::default()
        };
        let db = PhpDb::new(source);
        db.add_extension(Arc::new(DrupalContext::new(Arc::new(project))));
        hints(&db, "/site/modules/demo/demo.module", "demo_form_alter").parameters
    };
    assert_eq!(
        build(api).get(1).cloned().flatten(),
        Some(PhpType::named(r"Drupal\Core\Form\FormStateInterface"))
    );
    let different = api.replace("FormStateInterface $state", "FormState $state");
    assert!(build(&different).is_empty());
}
/// A full site has thousands of classes sharing a short prefix (`Gr…`): the
/// module's own namespace is still offered for a qualified prefix.
#[test]
fn yaml_qualified_class_prefix_survives_many_same_prefix_classes() {
    let source = Arc::new(MemorySource::new());
    let mut crowd = String::from("<?php namespace Vendor\\Crowd;\n");
    for i in 0..2100 {
        crowd.push_str(&format!("class Gr{i:04} {{}}\n"));
    }
    source.insert("/site/vendor/crowd/Crowd.php", &crowd);
    source.insert(
        "/site/modules/acme/src/Greeter.php",
        "<?php\nnamespace Drupal\\acme;\nclass Greeter {}\n",
    );
    let project = DrupalProject {
        root: PathBuf::from("/site"),
        extensions: vec![Extension {
            name: "acme".into(),
            kind: "module".into(),
            dir: "/site/modules/acme".into(),
        }],
        ..Default::default()
    };
    let db = PhpDb::new(source);
    let path = Path::new("/site/modules/acme/acme.services.yml");
    let src = "services:\n  acme.greeter:\n    class: Drupal\\acme\\Gr\n";
    let ctx = yaml_context(&project, path, src, src.len() - 1).unwrap();
    let labels: Vec<_> = candidates(&db, &project, &ctx)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(labels, [r"Drupal\acme\Greeter"]);
}
