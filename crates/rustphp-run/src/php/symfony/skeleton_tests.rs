//! Acceptance against a real Symfony 7 skeleton (`composer create-project
//! symfony/skeleton` + webapp + Doctrine ORM/migrations, sqlite). Skipped when
//! the skeleton is absent: `RUSTPHP_SYMFONY_PROJECT` or
//! `/root/.local/share/rustphp-tools/symfony-app`.
use super::context::{self, RefKind};
use super::service_config::ConfigValue;
use super::*;

pub(crate) fn skeleton_root() -> Option<PathBuf> {
    let dir = std::env::var_os("RUSTPHP_SYMFONY_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root/.local/share/rustphp-tools/symfony-app"));
    (dir.join("bin/console").is_file() && dir.join("src/Controller/PostController.php").is_file())
        .then_some(dir)
}

fn source_project(root: &Path) -> (SymfonySettings, SymfonyProject) {
    let settings = SymfonySettings {
        enabled: Some(true),
        use_console: false,
        ..Default::default()
    };
    let project = load_with_console(root, &settings, &[], |_| Err("no console".into()));
    (settings, project)
}

fn has<'a>(labels: impl IntoIterator<Item = &'a (String, String)>, name: &str) -> bool {
    labels.into_iter().any(|(label, _)| label == name)
}

#[test]
fn skeleton_is_detected_and_enabled() {
    let Some(root) = skeleton_root() else { return };
    assert!(detect(&root));
    let (settings, _) = source_project(&root);
    assert!(enabled(&root, &settings));
    let container = settings
        .container_path(&root)
        .expect("compiled container XML");
    assert!(container.ends_with("App_KernelDevDebugContainer.xml"));
    assert!(settings.console_path(&root).is_file());
    assert!(settings
        .templates_dir(&root)
        .join("base.html.twig")
        .is_file());
}

#[test]
fn routes_from_attributes_annotations_yaml_xml_and_php() {
    let Some(root) = skeleton_root() else { return };
    let (_, project) = source_project(&root);
    // Only the logout route loader service is dynamic; bundle resources resolve.
    assert!(
        !project
            .errors
            .iter()
            .any(|e| e.contains("Unresolved routing resource")
                || e.contains("No routing import matches")),
        "{:?}",
        project.errors
    );
    assert!(project.route("_wdt").is_some(), "bundle PHP routes");
    let roots = scan::bundle_roots(&root);
    assert!(
        roots["FrameworkBundle"].ends_with("symfony/framework-bundle"),
        "{roots:?}"
    );
    let by_name = |name: &str| {
        project
            .route(name)
            .unwrap_or_else(|| panic!("route {name} missing from {:?}", project.routes))
    };
    let index = by_name("post_index");
    assert_eq!(
        (index.path.as_str(), index.methods.as_str()),
        ("/post/", "GET")
    );
    assert!(index
        .location
        .as_ref()
        .is_some_and(|l| l.path.ends_with("src/Controller/PostController.php")));
    assert_eq!(by_name("post_show").path, "/post/{id}");
    assert_eq!(by_name("post_new").path, "/post/new");
    // YAML, XML (imported from routes.yaml) and PHP configurator route files.
    assert_eq!(by_name("yaml_about").path, "/about");
    assert_eq!(by_name("legacy_xml_home").path, "/legacy-xml");
    assert_eq!(by_name("extra_php_home").path, "/extra-php");
    // Annotation routes on a legacy controller.
    assert_eq!(by_name("legacy_hello").path, "/legacy/hello/{name}");
    let candidates = context::candidates(&project, RefKind::Route);
    assert!(has(&candidates, "post_show") && has(&candidates, "legacy_xml_home"));
    // Completion/navigation on a route literal in the controller.
    let controller = root.join("src/Controller/PostController.php");
    let text = std::fs::read_to_string(&controller).unwrap();
    let at = text.find("'post_show'").unwrap() + 1;
    let reference = context::reference_at(&controller, &text, at + 3).unwrap();
    assert_eq!(
        (reference.kind, reference.name.as_str()),
        (RefKind::Route, "post_show")
    );
    let declaration = context::declaration(&project, &root.join("templates"), &reference).unwrap();
    assert!(declaration.path.ends_with("PostController.php"));
}

#[test]
fn services_from_yaml_xml_php_attributes_and_compiled_container() {
    let Some(root) = skeleton_root() else { return };
    let (_, project) = source_project(&root);
    let model = &project.container;
    assert!(!model.incomplete, "{:?}", model.errors);
    for (id, class) in [
        ("app.newsletter", "App\\Service\\Newsletter"),
        ("app.legacy_newsletter", "App\\Service\\Newsletter"),
        ("app.php_newsletter", "App\\Service\\Newsletter"),
        ("App\\Service\\Greeter", "App\\Service\\Greeter"),
        ("App\\Twig\\AppExtension", "App\\Twig\\AppExtension"),
    ] {
        let definition = model
            .definitions
            .get(id)
            .unwrap_or_else(|| panic!("service {id} missing"));
        assert_eq!(definition.service.class, class, "{id}");
    }
    assert_eq!(
        model.parameters.get("app.legacy_flag"),
        Some(&ConfigValue::Literal("true".into()))
    );
    assert_eq!(
        model.parameters.get("app.php_flag"),
        Some(&ConfigValue::Literal("yes".into()))
    );
    // `$container->get('app.newsletter')` typing bindings.
    let bindings = model.type_bindings();
    assert!(bindings
        .iter()
        .any(|(id, class)| id == "app.newsletter" && class == "App\\Service\\Newsletter"));
    assert!(bindings
        .iter()
        .any(|(id, class)| id == "app.legacy_newsletter" && class == "App\\Service\\Newsletter"));
    // Compiled container services survive the merge.
    assert!(
        project.service("router").is_some(),
        "compiled container services"
    );
    assert!(project.parameters.contains_key("kernel.project_dir"));
    // Class-name completion in YAML `class:` values.
    let yaml = root.join("config/services.yaml");
    let text = std::fs::read_to_string(&yaml).unwrap();
    let at = text.find("class: App\\Service\\Newsletter").unwrap() + "class: App".len();
    let reference = context::reference_at(&yaml, &text, at).unwrap();
    assert_eq!(reference.kind, RefKind::Class);
    let classes = context::candidates(&project, RefKind::Class);
    assert!(has(&classes, "App\\Service\\Newsletter"));
    assert!(has(&classes, "App\\Service\\Greeter"));
    assert!(has(&classes, "App\\Controller\\PostController"));
    // `@service` completion in YAML.
    let at = text.find("'@app.newsletter'").unwrap() + 3;
    let reference = context::reference_at(&yaml, &text, at).unwrap();
    assert_eq!(
        (reference.kind, reference.name.as_str()),
        (RefKind::Service, "app.newsletter")
    );
    let services = context::candidates(&project, RefKind::Service);
    assert!(has(&services, "app.newsletter") && has(&services, "app.php_newsletter"));
    let declaration = context::declaration(&project, &root.join("templates"), &reference).unwrap();
    assert!(
        declaration.path.ends_with("config/services.yaml"),
        "{declaration:?}"
    );
}

#[test]
fn autowiring_resolves_constructor_arguments_and_di_attributes() {
    let Some(root) = skeleton_root() else { return };
    let (_, project) = source_project(&root);
    let model = &project.container;
    let greeter: Vec<_> = model
        .wiring
        .iter()
        .filter(|w| w.service == "App\\Service\\Greeter")
        .collect();
    assert!(
        !greeter.is_empty(),
        "no wiring for Greeter: {:?}",
        model.wiring.len()
    );
    let argument = |name: &str| {
        greeter
            .iter()
            .find(|w| w.argument == name)
            .unwrap_or_else(|| panic!("argument {name} not wired: {greeter:?}"))
    };
    // `#[Autowire('%kernel.project_dir%')]`
    // (resolved through the compiled container's parameters when known).
    let project_dir = &argument("projectDir").value;
    assert!(
        *project_dir == ConfigValue::Parameter("kernel.project_dir".into())
            || *project_dir == ConfigValue::Literal(root.to_string_lossy().into()),
        "{project_dir:?}"
    );
    // `#[Autowire(service: 'app.newsletter')]` and the YAML `$newsletter` argument agree.
    assert_eq!(
        argument("newsletter").value,
        ConfigValue::Reference {
            id: "app.newsletter".into(),
            optional: false
        }
    );
    // Autowired by type: `LoggerInterface` → the logger alias.
    let logger = argument("logger");
    assert!(
        matches!(&logger.value, ConfigValue::Reference { id, .. } if matches!(id.as_str(), "Psr\\Log\\LoggerInterface" | "logger" | "monolog.logger")),
        "{logger:?}"
    );
    assert!(logger.problem.is_none(), "{logger:?}");
    // `#[AsEventListener]` listeners are discovered services with the tag.
    let listener = model
        .definitions
        .get("App\\EventListener\\RequestListener")
        .expect("listener discovered");
    assert!(
        listener
            .service
            .tags
            .iter()
            .any(|t| t == "kernel.event_listener"),
        "{:?}",
        listener.service.tags
    );
}

#[test]
fn templates_commands_and_console_runtime() {
    let Some(root) = skeleton_root() else { return };
    let (_, project) = source_project(&root);
    for name in [
        "base.html.twig",
        "post/index.html.twig",
        "post/show.html.twig",
    ] {
        assert!(project.templates.iter().any(|t| t == name), "{name}");
    }
    let controller = root.join("src/Controller/PostController.php");
    let text = std::fs::read_to_string(&controller).unwrap();
    let at = text.find("'post/show.html.twig'").unwrap() + 2;
    let reference = context::reference_at(&controller, &text, at).unwrap();
    assert_eq!(reference.kind, RefKind::Template);
    let declaration = context::declaration(&project, &root.join("templates"), &reference).unwrap();
    assert!(declaration.path.ends_with("templates/post/show.html.twig"));
    // Real `bin/console` (routes and commands), bounded.
    let settings = SymfonySettings {
        enabled: Some(true),
        use_console: true,
        ..Default::default()
    };
    let php = which_php();
    let runtime = load_with_overlays(&root, &settings, &php, &[]);
    assert!(
        runtime.command("debug:router").is_some(),
        "{:?}",
        runtime.errors
    );
    assert!(runtime.command("doctrine:migrations:migrate").is_some());
    assert!(runtime.route("post_index").is_some());
    assert!(runtime.route("_profiler").is_some(), "runtime-only routes");
}

pub(crate) fn which_php() -> PathBuf {
    std::env::var_os("RUSTPHP_PHP")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("php"))
}
