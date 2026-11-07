//! Recorded-style static configurations based on the official DI loader APIs.
//! These fixtures never include PHP, invoke a console or compile a container.
use super::*;
use crate::php::symfony::{
    self,
    context::{self, RefKind},
};
const CLASSES: &str = r#"<?php
namespace App;
use Symfony\Component\DependencyInjection\Attribute\{Autowire,Target,AutowireIterator,AsAlias,AutoconfigureTag};
use Symfony\Contracts\Service\Attribute\Required;
interface Mailer {}
#[AsAlias('public.mail', public: true)]
#[AutoconfigureTag('app.handler')]
class MailA implements Mailer {}
class MailB implements Mailer {}
class Consumer {
 public function __construct(#[Autowire(service: 'primary')] Mailer $first, #[Target('bulk')] Mailer $second, #[Autowire('%label%')] string $label) {}
 #[Required] public function setMailer(Mailer $setter) {}
}
class IteratorConsumer {public function __construct(#[AutowireIterator('app.handler')] iterable $handlers) {}}
"#;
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
fn definition<'a>(model: &'a ContainerModel, id: &str) -> &'a Definition {
    model
        .definitions
        .get(id)
        .unwrap_or_else(|| panic!("Missing {id}: {:?}", model.errors))
}
#[test]
fn yaml_prototypes_aliases_bindings_attributes_tags_and_wiring_are_live() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.yaml",
            r#"parameters:
  label: Hello
services:
  _defaults:
    autowire: true
    autoconfigure: true
    bind:
      'string $label': '%label%'
  App\:
    resource: '../src/'
  primary:
    class: App\MailA
    public: true
  App\Mailer: '@primary'
  'App\Mailer $bulk': '@App\MailB'
"#,
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        model.resolved_id("public.mail").unwrap().service.class,
        "App\\MailA"
    );
    assert!(definition(&model, "public.mail").service.public);
    let wiring: Vec<_> = model
        .wiring
        .iter()
        .filter(|w| w.service == "App\\Consumer")
        .collect();
    assert_eq!(wiring.len(), 4);
    assert!(wiring.iter().all(|w| w.problem.is_none()), "{wiring:?}");
    assert_eq!(
        wiring
            .iter()
            .find(|w| w.argument == "first")
            .unwrap()
            .class
            .as_deref(),
        Some("App\\MailA")
    );
    assert_eq!(
        wiring
            .iter()
            .find(|w| w.argument == "second")
            .unwrap()
            .class
            .as_deref(),
        Some("App\\MailB")
    );
    assert_eq!(
        wiring.iter().find(|w| w.argument == "label").unwrap().value,
        ConfigValue::Literal("Hello".into())
    );
    assert!(model
        .wiring
        .iter()
        .find(|w| w.service == "App\\IteratorConsumer")
        .unwrap()
        .problem
        .is_none());
    assert!(model
        .type_bindings()
        .iter()
        .any(|(id, class)| id == "primary" && class == "App\\MailA"));
}
#[test]
fn xml_services_imports_arguments_aliases_and_default_binds() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.xml",
            r#"<container xmlns="http://symfony.com/schema/dic/services">
 <imports><import resource="parameters.xml"/></imports>
 <services>
  <defaults autowire="true" autoconfigure="true"><bind key="string $label">%label%</bind></defaults>
  <service id="primary" class="App\MailA" public="true"><tag name="app.handler"/></service>
  <service id="App\Mailer" alias="primary"/>
  <service id="App\Mailer $bulk" alias="primary"/>
  <service id="App\Consumer" class="App\Consumer"><argument key="$first" id="primary" type="service"/></service>
 </services>
</container>"#,
        ),
        (
            "config/parameters.xml",
            r#"<container><parameters><parameter key="label">XML</parameter></parameters></container>"#,
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    let points: Vec<_> = model
        .wiring
        .iter()
        .filter(|w| w.service == "App\\Consumer")
        .collect();
    assert!(points.iter().all(|w| w.problem.is_none()), "{points:?}");
    assert_eq!(
        points.iter().find(|w| w.argument == "label").unwrap().value,
        ConfigValue::Literal("XML".into())
    );
    assert!(definition(&model, "primary")
        .service
        .tags
        .contains(&"app.handler".into()));
}
#[test]
fn php_configurators_imports_defaults_aliases_args_calls_prototypes_and_environment() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.php",
            r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;
use function Symfony\Component\DependencyInjection\Loader\Configurator\{service,param};
use App\{MailA,MailB,Mailer,Consumer};
return static function (ContainerConfigurator $container): void {
 $container->import(__DIR__.'/parameters.yaml');
 $services=$container->services();
 $services->defaults()->autowire()->autoconfigure()->bind('string $label',param('label'));
 $services->load('App\\','../src/');
 $services->set('primary',MailA::class)->public()->tag('app.handler');
 $services->alias(Mailer::class,'primary');
 $services->alias(Mailer::class.' $bulk',MailB::class);
 $services->set(Consumer::class)->arg('$first',service('primary'))->call('setMailer',[service('primary')]);
 if ('dev' === $container->env()) {$services->alias('selected','primary');}
};"#,
        ),
        ("config/parameters.yaml", "parameters:\n  label: PHP\n"),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        model.resolved_id("selected").unwrap().service.class,
        "App\\MailA"
    );
    assert!(model
        .wiring
        .iter()
        .filter(|w| w.service == "App\\Consumer")
        .all(|w| w.problem.is_none()));
    assert!(definition(&model, "primary").service.public);
}
#[test]
fn modern_php_arrays_and_legacy_definitions_references() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.php",
            r#"<?php
namespace Symfony\Component\DependencyInjection\Loader\Configurator;
use App\MailA;
return App::config(['parameters'=>['mail.class'=>MailA::class], 'services'=>['primary'=>['class'=>'%mail.class%','public'=>true],'alias'=>'@primary']]);
"#,
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        model.resolved_id("alias").unwrap().service.class,
        "App\\MailA"
    );
    std::fs::write(
        root.path().join("config/services.php"),
        r#"<?php
use Symfony\Component\DependencyInjection\{Definition,Reference};
use App\MailA;
$container->setParameter('label','legacy');
$container->register('primary',MailA::class)->setPublic(true);
$container->setAlias('alias','primary');
$container->setDefinition('copy',new Definition(MailA::class));
"#,
    )
    .unwrap();
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        model.resolved_id("copy").unwrap().service.class,
        "App\\MailA"
    );
    assert!(model.type_bindings().iter().any(|(id, _)| id == "alias"));
}
#[test]
fn parent_definitions_explicit_overrides_and_zero_argument_constructor() {
    let source = r#"<?php
namespace App;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
class ParentService {public function __construct(string $label, string $second='default') {}}
class ChildService extends ParentService {public function __construct() {}}
class Configured {public function __construct(#[Autowire(service:'wrong')] ParentService $dependency) {}}
"#;
    let root = fixture(&[
        ("src/Services.php", source),
        (
            "config/services.yaml",
            r#"services:
  base:
    class: App\ParentService
    abstract: true
    autowire: true
    arguments: ['base', 'second']
  child:
    parent: base
    arguments:
      0: replacement
  App\ChildService:
    autowire: true
  App\Configured:
    autowire: true
    arguments: ['@child']
"#,
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        definition(&model, "child").service.class,
        "App\\ParentService"
    );
    assert!(model
        .wiring
        .iter()
        .all(|w| w.service != "App\\ChildService"));
    let point = model
        .wiring
        .iter()
        .find(|w| w.service == "App\\Configured")
        .unwrap();
    assert_eq!(point.class.as_deref(), Some("App\\ParentService"));
    assert!(point.problem.is_none());
}
#[test]
fn compiled_dump_services_aliases_and_parameters_survive_static_overlay_changes() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.yaml",
            "services:\n  primary:\n    class: '%mail.class%'\n",
        ),
        (
            "cache/container.xml",
            r#"<container><parameters><parameter key="mail.class">App\MailA</parameter><parameter key="runtime.parameter">kept</parameter></parameters><services><service id="runtime" class="App\MailB" public="true"/><service id="runtime.alias" alias="runtime"/></services></container>"#,
        ),
    ]);
    let mut settings = settings();
    settings.container_xml = "cache/container.xml".into();
    let project = symfony::load_with_overlays(
        root.path(),
        &settings,
        Path::new("/must-not-execute-php"),
        &[],
    );
    assert_eq!(project.service("runtime").unwrap().class, "App\\MailB");
    assert_eq!(project.parameters["runtime.parameter"], "kept");
    assert_eq!(
        project
            .container
            .resolved_id("primary")
            .unwrap()
            .service
            .class,
        "App\\MailA"
    );
    assert!(project
        .container
        .type_bindings()
        .iter()
        .any(|(id, class)| id == "runtime.alias" && class == "App\\MailB"));
    let changed = "services:\n  primary:\n    class: App\\MailB\n";
    let overlay = (root.path().join("config/services.yaml"), changed.into());
    let changed = symfony::load_with_overlays(
        root.path(),
        &settings,
        Path::new("/must-not-execute-php"),
        &[overlay],
    );
    assert_eq!(
        changed
            .container
            .resolved_id("primary")
            .unwrap()
            .service
            .class,
        "App\\MailB"
    );
    assert_ne!(project.container.stamp, changed.container.stamp);
}
#[test]
fn host_references_completion_navigation_unknowns_and_wiring_diagnostics_consume_model() {
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.yaml",
            r#"services:
  _defaults: {autowire: true, autoconfigure: true}
  App\: {resource: '../src/'}
  primary: {class: App\MailA, tags: [app.handler]}
  App\Mailer: '@primary'
  'App\Mailer $bulk': '@App\MailB'
"#,
        ),
    ]);
    let project =
        symfony::load_with_overlays(root.path(), &settings(), Path::new("/must-not-run"), &[]);
    let yaml =
        "services:\n  x:\n    class: 'App\\MailA'\n    arguments: [!tagged_iterator app.handler]\n";
    let at = yaml.find("App\\MailA").unwrap() + 4;
    let reference = context::reference_at(Path::new("services.yaml"), yaml, at).unwrap();
    assert_eq!(reference.kind, RefKind::Class);
    assert!(context::candidates(&project, RefKind::Class)
        .iter()
        .any(|(name, _)| name == "App\\MailA"));
    assert!(
        context::declaration(&project, Path::new("templates"), &reference)
            .unwrap()
            .path
            .ends_with("Services.php")
    );
    let php="<?php use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire; function f(#[Autowire(service: 'absent')] $value) {}";
    let at = php.find("absent").unwrap() + 2;
    assert_eq!(
        context::reference_at(Path::new("a.php"), php, at)
            .unwrap()
            .kind,
        RefKind::Service
    );
    assert!(
        context::unknown_references(Path::new("a.php"), php, &project, Path::new("templates"))
            .iter()
            .any(|(_, message)| message.contains("absent"))
    );
    assert_eq!(
        context::insertion(
            Path::new("services.yaml"),
            "class: \"\"",
            &(8..8),
            "App\\MailA"
        ),
        "App\\\\MailA"
    );
}
#[test]
fn external_imports_cycles_dynamic_overrides_and_unrelated_helpers_never_yield_certain_types() {
    let outer = tempfile::tempdir().unwrap();
    let project = outer.path().join("project");
    let external = outer.path().join("external");
    std::fs::create_dir_all(project.join("config")).unwrap();
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(project.join("src/Services.php"), CLASSES).unwrap();
    std::fs::write(external.join("services.xml"),"<container><services><service id=\"external\" class=\"App\\MailA\"/></services></container>").unwrap();
    std::fs::write(
        project.join("config/services.yaml"),
        "imports:\n  - {resource: '../../external/services.xml'}\n",
    )
    .unwrap();
    let model = load(&project, &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        model.resolved_id("external").unwrap().service.class,
        "App\\MailA"
    );
    std::fs::write(
        project.join("config/services.php"),
        "<?php return execute_project_code();",
    )
    .unwrap();
    std::fs::remove_file(project.join("config/services.yaml")).unwrap();
    let model = load(&project, &settings(), &[]);
    assert!(model.incomplete);
    assert!(model.type_bindings().is_empty());
    std::fs::write(project.join("config/services.php"),r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;
use App\MailA;
return function(ContainerConfigurator $c) {$s=$c->services();$s->set('mail',MailA::class);$c->import($unknown);};
"#).unwrap();
    let model = load(&project, &settings(), &[]);
    assert!(model.definitions.contains_key("mail"));
    assert!(model.incomplete);
    assert!(model.type_bindings().is_empty());
    std::fs::write(
        project.join("config/services.yaml"),
        "imports:\n  - {resource: services.yaml}\nservices:\n  mail: {class: App\\MailA}\n",
    )
    .unwrap();
    let model = load(&project, &settings(), &[]);
    assert!(model.incomplete);
    assert!(model.errors.iter().any(|error| error.contains("cycle")));
    assert!(model.type_bindings().is_empty());
}
#[test]
fn marker_attributes_tag_autoconfigured_classes_and_methods_only() {
    let root = fixture(&[
        (
            "src/Markers.php",
            r#"<?php
namespace App;
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\EventDispatcher\Attribute\AsEventListener;
use Twig\Attribute\AsTwigFilter;
#[AsCommand(name: 'app:greet')]
class GreetCommand {}
class Listener {
    #[AsEventListener(event: 'kernel.request')]
    public function onRequest(): void {}
    #[AsEventListener(event: 'kernel.response')]
    public function onResponse(): void {}
}
#[AsEventListener(event: 'kernel.request')]
class ClassListener {}
class Filters { #[AsTwigFilter('shout')] public function shout(): string { return ''; } }
"#,
        ),
        (
            "config/services.yaml",
            r#"services:
  _defaults:
    autowire: true
    autoconfigure: true
  App\:
    resource: '../src/'
  App\ClassListener:
    autoconfigure: false
"#,
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert_eq!(
        definition(&model, "App\\GreetCommand").service.tags,
        vec!["console.command".to_string()]
    );
    assert_eq!(
        definition(&model, "App\\Listener").service.tags,
        vec!["kernel.event_listener".to_string()]
    );
    assert_eq!(
        definition(&model, "App\\Filters").service.tags,
        vec!["twig.attribute_extension".to_string()]
    );
    // Explicitly non-autoconfigured definitions never receive marker tags.
    assert!(definition(&model, "App\\ClassListener")
        .service
        .tags
        .is_empty());
    let tags = context::candidates(
        &symfony::SymfonyProject {
            container: model.clone(),
            services: model.services(),
            ..Default::default()
        },
        RefKind::Tag,
    );
    assert!(tags.iter().any(|(t, _)| t == "console.command"));
}

#[test]
fn empty_yaml_blocks_keep_the_model_complete() {
    // The Symfony skeleton ships `parameters:` with no entries.
    let root = fixture(&[
        ("src/Services.php", CLASSES),
        (
            "config/services.yaml",
            "parameters:\n\nimports:\n\nservices:\n  app.mailer:\n    class: App\\MailA\n",
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    assert!(!model.incomplete, "{:?}", model.errors);
    assert!(model
        .type_bindings()
        .iter()
        .any(|(id, class)| id == "app.mailer" && class == "App\\MailA"));
}

#[test]
fn type_named_alias_autowires_vendor_targets() {
    // `Psr\Log\LoggerInterface` aliases a vendor class whose hierarchy is not scanned.
    let root = fixture(&[
        (
            "src/Greeter.php",
            "<?php\nnamespace App;\nuse Psr\\Log\\LoggerInterface;\nclass Greeter { public function __construct(LoggerInterface $logger) {} }\n",
        ),
        (
            "config/services.yaml",
            "services:\n  _defaults:\n    autowire: true\n  monolog.logger:\n    class: Monolog\\Logger\n  Psr\\Log\\LoggerInterface: '@monolog.logger'\n  App\\Greeter: ~\n",
        ),
    ]);
    let model = load(root.path(), &settings(), &[]);
    let logger = model
        .wiring
        .iter()
        .find(|w| w.service == "App\\Greeter" && w.argument == "logger")
        .expect("logger wired");
    assert_eq!(
        logger.value,
        ConfigValue::Reference {
            id: "monolog.logger".into(),
            optional: false
        },
        "{logger:?}"
    );
    assert!(logger.problem.is_none());
}
