//! A real Symfony skeleton application (`composer create-project
//! symfony/skeleton` plus a controller, a service and a command; set
//! `RUSTPHP_SYMFONY_PROJECT`, default `/tmp/rustpy-work/tmp/p8sf/app`).
use std::path::{Path, PathBuf};

use rustphp_run::php::symfony::{self, context, SymfonySettings};

fn project() -> Option<PathBuf> {
    let dir = std::env::var_os("RUSTPHP_SYMFONY_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p8sf/app"));
    dir.join("bin/console").is_file().then_some(dir)
}

#[test]
fn routes_services_parameters_and_commands_of_a_real_app() {
    let Some(root) = project() else { return };
    assert!(symfony::detect(&root));
    let mut settings = SymfonySettings::default();
    // Static route imports require an explicit bundle alias. Derive its root
    // from Composer's installed PSR-4 metadata, including custom vendor dirs.
    let autoload = rustphp_project::php::composer_autoload::ProjectAutoload::load(&root)
        .expect("installed Symfony Composer metadata");
    let bundles: Vec<_> = autoload
        .packages
        .iter()
        .filter(|package| package.name == "symfony/framework-bundle")
        .collect();
    assert_eq!(bundles.len(), 1, "unambiguous installed FrameworkBundle");
    let roots: Vec<_> = bundles[0]
        .autoload
        .psr4
        .iter()
        .filter(|mapping| mapping.prefix == "Symfony\\Bundle\\FrameworkBundle")
        .collect();
    assert_eq!(roots.len(), 1, "unambiguous FrameworkBundle PSR-4 root");
    assert!(roots[0].path.join("FrameworkBundle.php").is_file());
    settings.route_import_roots.insert(
        "FrameworkBundle".into(),
        roots[0].path.to_string_lossy().into_owned(),
    );
    let app = symfony::load(&root, &settings, Path::new("php"));
    assert!(app.errors.is_empty(), "{:?}", app.errors);
    // Routes from debug:router, located in the attributes / YAML.
    let show = app.route("blog_show").expect("blog_show");
    assert_eq!(
        (show.path.as_str(), show.methods.as_str()),
        ("/blog/{slug}", "GET|HEAD")
    );
    let location = show.location.as_ref().unwrap();
    assert!(location.path.ends_with("src/Controller/BlogController.php"));
    assert_eq!(location.line, 19);
    let legacy = app.route("legacy_home").unwrap();
    assert!(legacy
        .location
        .as_ref()
        .unwrap()
        .path
        .ends_with("config/routes.yaml"));
    assert!(
        app.route("_preview_error").is_some(),
        "framework routes too"
    );
    // Services and parameters from the container dump, located in services.yaml.
    let formal = app
        .service("app.greeter.formal")
        .expect("service from the container");
    assert_eq!(formal.class, "App\\Service\\Greeter");
    assert_eq!(formal.tags, ["app.greeter"]);
    assert!(formal
        .location
        .as_ref()
        .unwrap()
        .path
        .ends_with("config/services.yaml"));
    assert!(app.service("router").is_some());
    assert_eq!(
        app.parameters
            .get("app.formal_greeting")
            .map(String::as_str),
        Some("Good day")
    );
    // Commands from `bin/console list`, the project's one located.
    let greet = app.command("app:greet").expect("app:greet");
    assert_eq!(greet.description, "Greets someone");
    assert!(greet
        .location
        .as_ref()
        .unwrap()
        .path
        .ends_with("src/Command/GreetCommand.php"));
    assert!(app.command("cache:clear").is_some());
    // References in the controller resolve; nothing unknown.
    let controller = root.join("src/Controller/BlogController.php");
    let text = std::fs::read_to_string(&controller).unwrap();
    let at = text.find("'blog_show'").unwrap() + 2;
    let reference = context::reference_at(&controller, &text, at).unwrap();
    let target = context::declaration(&app, &settings.templates_dir(&root), &reference).unwrap();
    assert_eq!(target.line, 19);
    assert!(
        context::unknown_references(&controller, &text, &app, &settings.templates_dir(&root))
            .is_empty()
    );
    // Running a command through the console.
    let output = symfony::console(Path::new("php"), &root, &settings, &["app:greet"]).unwrap();
    assert_eq!(output.trim(), "Hello, console!");
}
