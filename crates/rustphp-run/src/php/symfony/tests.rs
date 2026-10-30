use super::context::{self, RefKind};
use super::*;

const CONTROLLER: &str = r#"<?php

namespace App\Controller;

use Symfony\Component\Routing\Attribute\Route;

#[Route('/blog', name: 'blog_')]
final class BlogController extends AbstractController
{
    #[Route('', name: 'index', methods: ['GET'])]
    public function index(): Response
    {
        return $this->render('blog/index.html.twig', ['url' => $this->generateUrl('blog_show', ['slug' => 'x'])]);
    }

    #[Route('/{slug}', name: 'show', methods: ['GET', 'HEAD'])]
    public function show(string $slug): Response
    {
        $greeter = $this->container->get('app.greeter.formal');
        return $this->redirectToRoute('blog_missing');
    }

    #[Route(path: '/about')]
    public function about(): Response {}
}
"#;

#[test]
fn attributes_yaml_and_container_sources() {
    let mut sources = scan::Sources::default();
    scan::scan_php(
        Path::new("src/Controller/BlogController.php"),
        CONTROLLER,
        &mut sources,
    );
    scan::scan_php(
        Path::new("src/Command/GreetCommand.php"),
        "<?php\nnamespace App\\Command;\n\n#[AsCommand(name: 'app:greet', description: 'Greets someone')]\nfinal class GreetCommand extends Command {}\n",
        &mut sources,
    );
    let routes: Vec<(&str, &str, &str, usize)> = sources
        .routes
        .iter()
        .map(|r| {
            (
                r.name.as_str(),
                r.path.as_str(),
                r.methods.as_str(),
                r.location.as_ref().unwrap().line,
            )
        })
        .collect();
    assert_eq!(
        routes,
        [
            ("blog_index", "/blog", "GET", 10),
            ("blog_show", "/blog/{slug}", "GET|HEAD", 16),
            ("blog_app_blog_about", "/blog/about", "ANY", 23),
        ]
    );
    assert_eq!(
        sources.routes[1].controller,
        "App\\Controller\\BlogController::show"
    );
    assert_eq!(sources.commands[0].name, "app:greet");
    assert_eq!(sources.commands[0].description, "Greets someone");
    assert_eq!(sources.commands[0].location.as_ref().unwrap().line, 4);
    scan::scan_routes_yaml(
        Path::new("config/routes.yaml"),
        "controllers:\n    resource: routing.controllers\n\nlegacy_home:\n    path: /legacy\n    controller: App\\Controller\\BlogController::index\n    methods: [GET, post]\n",
        &mut sources,
    );
    let legacy = sources
        .routes
        .iter()
        .find(|r| r.name == "legacy_home")
        .unwrap();
    assert_eq!(
        (legacy.path.as_str(), legacy.methods.as_str()),
        ("/legacy", "GET|POST")
    );
    assert_eq!(legacy.location.as_ref().unwrap().line, 4);
    scan::scan_services_yaml(
        Path::new("config/services.yaml"),
        "parameters:\n    app.formal_greeting: Good day\n\nservices:\n    _defaults:\n        autowire: true\n    App\\:\n        resource: '../src/'\n    app.greeter.formal:\n        class: App\\Service\\Greeter\n        arguments:\n            $greeting: '%app.formal_greeting%'\n        tags: ['app.greeter']\n    greeter: '@app.greeter.formal'\n    App\\Service\\Mailer: ~\n",
        &mut sources,
    );
    let services: Vec<(&str, &str, &str, usize)> = sources
        .services
        .iter()
        .map(|s| {
            (
                s.id.as_str(),
                s.class.as_str(),
                s.alias.as_str(),
                s.location.as_ref().unwrap().line,
            )
        })
        .collect();
    assert_eq!(
        services,
        [
            ("app.greeter.formal", "App\\Service\\Greeter", "", 9),
            ("greeter", "", "app.greeter.formal", 14),
            ("App\\Service\\Mailer", "App\\Service\\Mailer", "", 15),
        ]
    );
    assert_eq!(sources.services[0].tags, ["app.greeter"]);
    assert_eq!(sources.parameters["app.formal_greeting"], "Good day");
    let (services, parameters) = scan::container_xml(
        "<container><parameters><parameter key=\"kernel.debug\">true</parameter><parameter key=\"x\"/></parameters><services>\n<service id=\"app.greeter.formal\" class=\"App\\Service\\Greeter\" autowire=\"true\">\n<tag name=\"app.greeter\"/>\n</service>\n<service id=\"router\" alias=\"router.default\" public=\"true\"/>\n</services></container>",
    );
    assert_eq!(services.len(), 2);
    assert_eq!(services[0].tags, ["app.greeter"]);
    assert_eq!(
        (services[1].alias.as_str(), services[1].public),
        ("router.default", true)
    );
    assert_eq!(parameters["kernel.debug"], "true");
}

#[test]
fn console_json_outputs() {
    let routes = routes_from_router_json(
        r#"{"blog_show":{"path":"\/blog\/{slug}","method":"GET|HEAD","defaults":{"_controller":"App\\Controller\\BlogController::show"}},"_preview_error":{"path":"\/_error","method":"ANY","defaults":{}}}"#,
    );
    assert_eq!(routes.len(), 2);
    assert_eq!(
        routes[1].controller,
        "App\\Controller\\BlogController::show"
    );
    let commands = commands_from_list_json(
        r#"{"commands":[{"name":"_complete","hidden":true},{"name":"app:greet","description":"Greets","usage":["app:greet"]},{"name":"cache:clear","description":"Clears the cache"}]}"#,
    );
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["app:greet", "cache:clear"]);
}

#[test]
fn references_completion_navigation_and_inspection() {
    let refs = context::code_references(CONTROLLER);
    let found: Vec<(RefKind, &str)> = refs.iter().map(|r| (r.kind, r.name.as_str())).collect();
    assert_eq!(
        found,
        [
            (RefKind::Template, "blog/index.html.twig"),
            (RefKind::Route, "blog_show"),
            (RefKind::Service, "app.greeter.formal"),
            (RefKind::Route, "blog_missing"),
        ]
    );
    let at = CONTROLLER.find("blog_show").unwrap() + 3;
    let reference = context::reference_at(Path::new("a.php"), CONTROLLER, at).unwrap();
    assert_eq!(reference.kind, RefKind::Route);
    let yaml = "services:\n    a:\n        arguments: ['@app.greeter.formal', '%app.formal_greeting%', '@@escaped']\n";
    let yaml_refs = context::yaml_references(yaml);
    let found: Vec<(RefKind, &str)> = yaml_refs
        .iter()
        .map(|r| (r.kind, r.name.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (RefKind::Service, "app.greeter.formal"),
            (RefKind::Parameter, "app.formal_greeting")
        ]
    );
    let mut project = SymfonyProject::default();
    let mut sources = scan::Sources::default();
    scan::scan_php(
        Path::new("/p/src/Controller/BlogController.php"),
        CONTROLLER,
        &mut sources,
    );
    project.routes = sources.routes;
    project.services.push(Service {
        id: "app.greeter.formal".into(),
        class: "App\\Service\\Greeter".into(),
        ..Default::default()
    });
    let labels: Vec<String> = context::candidates(&project, RefKind::Route)
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    assert!(labels.contains(&"blog_show".to_string()));
    let location = context::declaration(&project, Path::new("/p/templates"), &reference).unwrap();
    assert_eq!(location.line, 16);
    let unknown = context::unknown_references(
        Path::new("a.php"),
        CONTROLLER,
        &project,
        Path::new("/nonexistent"),
    );
    let messages: Vec<&str> = unknown.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        messages,
        [
            "Symfony: unknown template 'blog/index.html.twig'",
            "Symfony: unknown route 'blog_missing'"
        ]
    );
}

#[test]
fn detection_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(!detect(root));
    std::fs::write(
        root.join("composer.json"),
        r#"{"require":{"symfony/framework-bundle":"^8"}}"#,
    )
    .unwrap();
    assert!(detect(root));
    let mut settings = SymfonySettings::load(root);
    assert!(enabled(root, &settings));
    settings.enabled = Some(false);
    settings.console = "app/console".into();
    settings.save(root).unwrap();
    let loaded = SymfonySettings::load(root);
    assert_eq!(loaded, settings);
    assert!(!enabled(root, &loaded));
    assert_eq!(loaded.console_path(root), root.join("app/console"));
}

#[test]
fn callback_console_is_explicit_and_rejects_partial_json() {
    let dir = tempfile::tempdir().unwrap();
    let mut calls = Vec::new();
    let settings = SymfonySettings {
        use_console: false,
        ..Default::default()
    };
    load_with_console(dir.path(), &settings, &[], |args| {
        calls.push(args.join(" "));
        Err("automatic refresh must not run PHP".into())
    });
    assert!(calls.is_empty());
    let settings = SymfonySettings {
        use_console: true,
        ..settings
    };
    let project = load_with_console(dir.path(), &settings, &[], |args| {
        calls.push(args.join(" "));
        Ok(if args[0] == "debug:router" {
            "{\"partial\":".into()
        } else {
            "{\"commands\":[]}".into()
        })
    });
    assert_eq!(
        calls,
        runtime::refresh_commands()
            .iter()
            .map(|args| args.join(" "))
            .collect::<Vec<_>>()
    );
    assert!(project
        .errors
        .iter()
        .any(|error| error.contains("Invalid Symfony router JSON")));
    assert!(project.routes.is_empty());
}
