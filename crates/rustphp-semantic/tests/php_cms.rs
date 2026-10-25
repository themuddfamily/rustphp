//! WordPress and Drupal analyses against real installations: a WordPress
//! release with a demo plugin, and `composer create-project
//! drupal/recommended-project` with a demo module (paths from
//! `RUSTPHP_WORDPRESS_PROJECT` / `RUSTPHP_DRUPAL_PROJECT`; skipped when absent).
use std::path::{Path, PathBuf};

use rustphp_semantic::php::cms::{drupal, wordpress};

fn fixture(var: &str, default: &str, marker: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default));
    dir.join(marker).exists().then_some(dir)
}

fn php_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            php_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "php") {
            out.push(path);
        }
    }
}

#[test]
fn wordpress_core_and_plugin_hooks() {
    let Some(root) = fixture(
        "RUSTPHP_WORDPRESS_PROJECT",
        "/tmp/rustpy-work/tmp/p9cms/wordpress",
        "wp-includes/version.php",
    ) else {
        return;
    };
    let plugin = root.join("wp-content/plugins/rustphp-demo");
    assert!(wordpress::detect(&plugin));
    assert_eq!(
        wordpress::installation(&plugin).as_deref(),
        Some(root.as_path())
    );
    assert!(wordpress::version(&root).is_some_and(|v| v.split('.').count() >= 2));
    let mut files = Vec::new();
    php_files(&root, &mut files);
    let started = std::time::Instant::now();
    let index = wordpress::HookIndex::build(&files);
    eprintln!(
        "{} hook sites in {} files, {:?}",
        index.sites.len(),
        files.len(),
        started.elapsed()
    );
    assert!(index.sites.len() > 3000);
    // `init` is fired in wp-settings.php and handled by the plugin.
    let fired: Vec<_> = index.declarations("init");
    assert!(
        fired.iter().any(|s| s.path.ends_with("wp-settings.php")),
        "{fired:?}"
    );
    let handlers = index.handlers("init");
    assert!(handlers
        .iter()
        .any(|s| s.path.ends_with("rustphp-demo.php") && s.callback.is_some()));
    // The plugin's own action, and a dynamic core hook.
    let fired = index.declarations("rustphp_demo_ready");
    assert_eq!(fired.len(), 1, "{fired:#?}");
    assert_eq!(index.handlers("rustphp_demo_ready").len(), 1);
    assert!(index
        .declarations("save_post_page")
        .iter()
        .any(|s| s.dynamic && s.path.ends_with("wp-includes/post.php")));
    let filters: Vec<String> = index
        .names(Some(wordpress::HookKind::Filter))
        .into_iter()
        .map(|n| n.0)
        .collect();
    assert!(filters.contains(&"the_title".to_string()));
    assert!(!filters.contains(&"init".to_string()));
}

#[test]
fn drupal_site_hooks_routes_and_services() {
    let Some(root) = fixture(
        "RUSTPHP_DRUPAL_PROJECT",
        "/tmp/rustpy-work/tmp/p9cms/drupal",
        "web/core/lib/Drupal.php",
    ) else {
        return;
    };
    assert!(drupal::detect(&root));
    let drupal_root = drupal::drupal_root(&root).unwrap();
    assert_eq!(drupal_root, root.join("web"));
    let started = std::time::Instant::now();
    let project = drupal::load(&root, Some(&drupal_root));
    eprintln!(
        "{} hooks, {} implementations, {} services, {} routes in {:?}",
        project.hooks.len(),
        project.implementations.len(),
        project.services.len(),
        project.routes.len(),
        started.elapsed()
    );
    assert!(project.version.starts_with("11.") || project.version.starts_with("10."));
    assert!(project.hooks.len() > 200);
    let form_alter = project.hook("form_alter").expect("hook_form_alter");
    assert!(form_alter.path.ends_with("form.api.php"));
    assert!(form_alter.params.contains("$form_id"));
    let impls = project.implementations_of("form_alter");
    assert!(impls.iter().any(|i| i.module == "rustphp_demo"));
    // install, theme and the #[Hook('help')] method.
    assert!(project
        .implementations_of("install")
        .iter()
        .any(|i| i.path.ends_with("rustphp_demo.install")));
    assert!(project
        .implementations_of("help")
        .iter()
        .any(|i| i.function == "DemoHooks::help"));
    let service = project.service("current_user").expect("current_user");
    assert!(service.path.ends_with("core.services.yml"));
    assert_eq!(
        project
            .service("rustphp_demo.greeter")
            .map(|s| s.class.as_str()),
        Some("Drupal\\rustphp_demo\\Greeter")
    );
    let route = project.route("rustphp_demo.hello").expect("route");
    assert_eq!(route.path, "/rustphp/hello/{name}");
    assert!(project
        .class_file("Drupal\\rustphp_demo\\Controller\\DemoController")
        .is_some());
    assert!(project
        .class_file("Drupal\\Core\\Controller\\ControllerBase")
        .is_some());
}
