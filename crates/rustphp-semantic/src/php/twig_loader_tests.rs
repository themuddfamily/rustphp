use super::*;
use crate::php::db::MemorySource;
use std::sync::Arc;
fn project(
    php: &str,
    configs: &[(&str, &str)],
    environment: Option<&str>,
    run: impl FnOnce(&LoaderProject<'_>),
) {
    let root = Path::new("/project");
    let source = Arc::new(MemorySource::new());
    let file = root.join("bootstrap.php");
    source.insert(file.clone(), php);
    let db = PhpDb::new(source);
    let configs: Vec<_> = configs
        .iter()
        .map(|(p, t)| ConfigInput {
            path: root.join(p),
            text: (*t).into(),
        })
        .collect();
    run(&LoaderProject {
        root,
        db: &db,
        php_files: &[file],
        configs: &configs,
        environment,
        cancellation: None,
    });
}
#[test]
fn symfony_namespaces_main_and_custom_default_keep_declared_precedence() {
    project(
        "<?php",
        &[(
            "config/packages/twig.yaml",
            r#"twig:
  default_path: '%kernel.project_dir%/views'
  paths:
    'overrides': Admin
    '%kernel.project_dir%/admin': Admin
    'emails': ~
"#,
        )],
        Some("dev"),
        |p| {
            let loader = discover(p);
            assert_eq!(
                loader.roots("Admin").unwrap(),
                [
                    PathBuf::from("/project/overrides"),
                    PathBuf::from("/project/admin")
                ]
            );
            assert_eq!(
                loader.roots("__main__").unwrap(),
                [
                    PathBuf::from("/project/emails"),
                    PathBuf::from("/project/views")
                ]
            );
            assert!(loader.roots("admin").is_none());
            let templates = vec![
                (PathBuf::from("/project/admin/home.twig"), "fallback".into()),
                (
                    PathBuf::from("/project/overrides/home.twig"),
                    "first".into(),
                ),
            ];
            assert_eq!(
                loader.resolve("@Admin/home.twig", &templates).unwrap().1,
                "first"
            );
            assert_eq!(loader.template_names(&templates), ["@Admin/home.twig"]);
        },
    );
}
#[test]
fn selected_environment_and_when_overrides_are_applied_without_mixing_prod() {
    let configs=[(".env","APP_ENV=dev\n"),("config/packages/twig.yaml","twig:\n  paths:\n    base: Admin\nwhen@dev:\n  twig:\n    default_path: dev_views\nwhen@prod:\n  twig:\n    default_path: prod_views\n"),("config/packages/dev/twig.yml","twig:\n  paths:\n    dev: Admin\n"),("config/packages/prod/twig.yaml","twig:\n  paths:\n    prod: Admin\n")];
    project("<?php", &configs, None, |p| {
        let loader = discover(p);
        assert_eq!(
            loader.roots("Admin").unwrap(),
            [
                PathBuf::from("/project/base"),
                PathBuf::from("/project/dev")
            ]
        );
        assert_eq!(
            loader.roots("__main__").unwrap(),
            [PathBuf::from("/project/dev_views")]
        );
    });
    project("<?php", &configs, Some("prod"), |p| {
        let loader = discover(p);
        assert_eq!(
            loader.roots("__main__").unwrap(),
            [PathBuf::from("/project/prod_views")]
        );
        assert!(!loader.all_roots().contains(&PathBuf::from("/project/dev")));
    });
}
#[test]
fn unknown_environment_never_chooses_an_arbitrary_override() {
    project(
        "<?php",
        &[
            (
                "config/packages/twig.yaml",
                "twig:\n  paths: {base: Shared}\n",
            ),
            (
                "config/packages/prod/twig.yaml",
                "twig:\n  default_path: prod\n  paths: {private: ProdOnly}\n",
            ),
        ],
        None,
        |p| {
            let loader = discover(p);
            assert!(loader.roots("__main__").is_none());
            assert!(loader.roots("ProdOnly").is_none());
            assert_eq!(
                loader.roots("Shared").unwrap(),
                [PathBuf::from("/project/base")]
            );
        },
    );
}
#[test]
fn literal_php_loader_aliases_add_prepend_and_set_paths_follow_object_identity() {
    let php = r#"<?php
use Twig\Loader\FilesystemLoader as Loader;
$loader = new Loader(['fallback'], __DIR__);
$loader->addPath(__DIR__.'/admin', 'Admin');
$alias = $loader;
$alias->prependPath(__DIR__.'/override', 'Admin');
$loader->setPaths([__DIR__.'/final',__DIR__.'/last'], 'Admin');
$alias->addPath('extra', 'Admin');
"#;
    project(php, &[], None, |p| {
        let loader = discover(p);
        assert_eq!(
            loader.roots("__main__").unwrap(),
            [PathBuf::from("/project/fallback")]
        );
        assert_eq!(
            loader.roots("Admin").unwrap(),
            [
                PathBuf::from("/project/final"),
                PathBuf::from("/project/last"),
                PathBuf::from("/project/extra")
            ]
        );
    });
}
#[test]
fn loader_relative_paths_require_a_proven_root_not_host_cwd() {
    project("<?php $loader=new \\Twig\\Loader\\FilesystemLoader('relative');$loader->addPath(__DIR__.'/admin','Admin');",&[],None,|p|{let loader=discover(p);assert!(loader.roots("__main__").is_none());assert_eq!(loader.roots("Admin").unwrap(),[PathBuf::from("/project/admin")]);});
}
#[test]
fn typed_loader_mutations_and_inline_constructor_are_discovered() {
    project(
        r#"<?php function configure(\Twig\Loader\FilesystemLoader $loader) {$loader->addPath(__DIR__.'/admin','Admin');} $twig=new \Twig\Environment(new \Twig\Loader\FilesystemLoader(__DIR__.'/views'));"#,
        &[],
        None,
        |p| {
            let loader = discover(p);
            assert_eq!(
                loader.roots("Admin").unwrap(),
                [PathBuf::from("/project/admin")]
            );
            assert_eq!(
                loader.roots("__main__").unwrap(),
                [PathBuf::from("/project/views")]
            );
        },
    );
}
#[test]
fn unknown_dynamic_registration_only_poisons_affected_namespace() {
    project(
        r#"<?php $loader=new \Twig\Loader\FilesystemLoader([],__DIR__);$loader->addPath($dynamic,'Unknown');$loader->addPath(__DIR__.'/known','Known');"#,
        &[],
        None,
        |p| {
            let loader = discover(p);
            assert!(loader.roots("Unknown").is_none());
            assert!(loader.roots("Known").is_some());
        },
    );
    project(
        r#"<?php $loader=new \Twig\Loader\FilesystemLoader([],__DIR__);$loader->addPath(__DIR__.'/path',$dynamic);"#,
        &[],
        None,
        |p| assert!(discover(p).all_roots().is_empty()),
    );
}
#[test]
fn unrelated_loader_orders_and_conditional_mutations_are_ambiguous() {
    project(
        r#"<?php $one=new \Twig\Loader\FilesystemLoader([],__DIR__);$one->addPath('one','Admin');$two=new \Twig\Loader\FilesystemLoader([],__DIR__);$two->addPath('two','Admin');"#,
        &[],
        None,
        |p| assert!(discover(p).roots("Admin").is_none()),
    );
    project(
        r#"<?php $loader=new \Twig\Loader\FilesystemLoader([],__DIR__);if ($flag) {$loader->addPath('conditional','Admin');}"#,
        &[],
        None,
        |p| assert!(discover(p).roots("Admin").is_none()),
    );
}
#[test]
fn yaml_scalar_types_aliases_and_dynamic_parameters_are_conservative() {
    project("<?php",&[("config/packages/twig.yaml","twig:\n  paths:\n    views: 'null'\n    '%env(TWIG_DIR)%': Dynamic\n    other: false\n")],Some("dev"),|p|{let loader=discover(p);assert!(loader.roots("null").is_some());assert!(loader.roots("Dynamic").is_none());assert!(loader.roots("__main__").unwrap().contains(&PathBuf::from("/project/other")));});
    project(
        "<?php",
        &[(
            "config/packages/twig.yaml",
            "paths: &paths {views: Alias}\ntwig:\n  paths: *paths\n",
        )],
        None,
        |p| assert!(discover(p).all_roots().is_empty()),
    );
}
#[test]
fn static_yaml_imports_globs_and_sequence_paths_are_bounded() {
    project(
        "<?php",
        &[
            (
                "config/packages/twig.yaml",
                "imports:\n  - {resource: '../twig/*.yaml'}\ntwig:\n  paths: [last]\n",
            ),
            ("config/twig/a.yaml", "twig:\n  paths: {first: Admin}\n"),
            ("config/twig/b.yaml", "twig:\n  paths: {second: Admin}\n"),
        ],
        Some("dev"),
        |p| {
            let loader = discover(p);
            assert_eq!(
                loader.roots("Admin").unwrap(),
                [
                    PathBuf::from("/project/first"),
                    PathBuf::from("/project/second")
                ]
            );
            assert_eq!(
                loader.roots("__main__").unwrap(),
                [
                    PathBuf::from("/project/last"),
                    PathBuf::from("/project/templates")
                ]
            );
        },
    );
}
#[test]
fn explicit_external_roots_are_valid_but_template_traversal_and_streams_are_refused() {
    project(
        "<?php",
        &[(
            "config/packages/twig.yaml",
            "twig:\n  paths: {'../escape': Bad, 'php://stream': Stream, 'safe': Safe}\n",
        )],
        None,
        |p| {
            let loader = discover(p);
            assert_eq!(loader.roots("Bad").unwrap(), [PathBuf::from("/escape")]);
            assert!(loader.roots("Stream").is_none());
            assert!(loader.roots("Safe").is_some());
        },
    );
    assert!(TwigLoader::name_parts("@Admin/../other.twig").is_none());
    assert!(TwigLoader::name_parts("@Admin/../../secret").is_none());
    #[cfg(unix)]
    {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        assert_eq!(
            safe_path(root.path(), root.path(), "escape/missing"),
            Some(outside.path().join("missing"))
        );
    }
}
#[test]
fn loader_config_overlays_and_php_overlays_are_fresh() {
    project(
        r#"<?php $loader=new \Twig\Loader\FilesystemLoader([],__DIR__);$loader->addPath('first','Admin');"#,
        &[],
        None,
        |p| {
            assert_eq!(
                discover(p).roots("Admin").unwrap(),
                [PathBuf::from("/project/first")]
            );
            p.db.set_overlay(p.root.join("bootstrap.php"),r#"<?php $loader=new \Twig\Loader\FilesystemLoader([],__DIR__);$loader->addPath('changed','Admin');"#);
            assert_eq!(
                discover(p).roots("Admin").unwrap(),
                [PathBuf::from("/project/changed")]
            );
        },
    );
}
#[test]
fn named_templates_drive_completion_navigation_render_context_and_macro_imports() {
    let php = r#"<?php namespace Twig {class Environment {}} namespace App {class User {public string $name;} function page(\Twig\Environment $twig,User $user){$twig->render('@Admin/child.twig',['user'=>$user]);}}"#;
    project(
        php,
        &[(
            "config/packages/twig.yaml",
            "twig:\n  paths: {admin: Admin}\n",
        )],
        Some("dev"),
        |p| {
            let loader = discover(p);
            let templates=vec![(p.root.join("admin/base.twig"),"{% block body %}{{ user. }}{% endblock %}".into()),(p.root.join("admin/child.twig"),"{% extends '@Admin/base.twig' %}{% import '@Admin/macros.twig' as ui %}{{ ui.badge() }}".into()),(p.root.join("admin/macros.twig"),"{% macro badge() %}ok{% endmacro %}".into())];
            let query = TwigProject {
                db: p.db,
                php_files: p.php_files,
                templates: &templates,
                roots: &[],
                loader: Some(&loader),
                cancellation: None,
            };
            let text = &templates[0].1;
            let offset = text.find("user.").unwrap() + 5;
            assert!(complete(&query, &templates[0].0, text, offset)
                .unwrap()
                .items
                .iter()
                .any(|s| s.name == "name"));
            let text = &templates[1].1;
            let offset = text.find("@Admin/base").unwrap() + 5;
            assert!(resolve_at(&query, &templates[1].0, text, offset)
                .unwrap()
                .locations[0]
                .path
                .ends_with("admin/base.twig"));
            let complete_text = "{% include '@Admin/ba' %}";
            let at = complete_text.find("ba").unwrap() + 2;
            assert!(complete(&query, &templates[1].0, complete_text, at)
                .unwrap()
                .items
                .iter()
                .any(|s| s.name == "@Admin/base.twig"));
            let macro_at = text.find("badge").unwrap() + 2;
            assert!(resolve_at(&query, &templates[1].0, text, macro_at)
                .unwrap()
                .locations[0]
                .path
                .ends_with("admin/macros.twig"));
        },
    );
}

#[test]
fn environment_imports_default_namespace_constant_and_cancellation() {
    project(
        "<?php",
        &[
            (
                "config/packages/twig.yaml",
                "when@dev:\n  imports:\n    - {resource: '../dev_twig.yaml'}\n",
            ),
            ("config/dev_twig.yaml", "twig:\n  paths: {dev: Admin}\n"),
        ],
        Some("dev"),
        |p| {
            assert_eq!(
                discover(p).roots("Admin").unwrap(),
                [PathBuf::from("/project/dev")]
            )
        },
    );
    project(
        r#"<?php use Twig\Loader\FilesystemLoader as L; $loader=new L([],__DIR__);$loader->addPath('views',L::MAIN_NAMESPACE);"#,
        &[],
        None,
        |p| {
            assert_eq!(
                discover(p).roots("__main__").unwrap(),
                [PathBuf::from("/project/views")]
            );
            let cancel = CancellationToken::new();
            cancel.cancel();
            let cancelled = LoaderProject {
                cancellation: Some(&cancel),
                ..*p
            };
            assert!(discover(&cancelled).all_roots().is_empty());
        },
    );
}
#[test]
fn default_loader_replacement_does_not_fall_back_and_closed_tags_do_not_leak() {
    project(
        "<?php",
        &[("config/packages/twig.yaml", "twig: {default_path: views}\n")],
        Some("dev"),
        |p| {
            let loader = discover(p);
            let templates = vec![
                (p.root.join("templates/stale.twig"), String::new()),
                (p.root.join("views/fresh.twig"), String::new()),
            ];
            let query = TwigProject {
                db: p.db,
                php_files: p.php_files,
                templates: &templates,
                roots: &[p.root.join("templates")],
                loader: Some(&loader),
                cancellation: None,
            };
            assert!(query.template("stale.twig", &templates[0].0).is_none());
            assert!(query.template("fresh.twig", &templates[0].0).is_some());
            let text = "{% extends 'fresh.twig' %}{{ 'fresh.twig' }}";
            let offset = text.rfind("fresh").unwrap() + 3;
            assert!(complete(&query, &templates[0].0, text, offset).is_none());
        },
    );
}

#[test]
fn canonical_literal_external_roots_are_discovered_from_yaml_and_php() {
    let dir = tempfile::tempdir().unwrap();
    let external = dir.path().join("shared-templates");
    std::fs::create_dir(&external).unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let source = Arc::new(MemorySource::new());
    let php = root.join("loader.php");
    source.insert(php.clone(),&format!("<?php $loader=new \\Twig\\Loader\\FilesystemLoader([],__DIR__);$loader->addPath('{}','PhpExternal');",external.display()));
    let db = PhpDb::new(source);
    let config = ConfigInput {
        path: root.join("config/packages/twig.yaml"),
        text: format!(
            "twig:\n  paths:\n    '{}': YamlExternal\n",
            external.display()
        ),
    };
    let loader = discover(&LoaderProject {
        root: &root,
        db: &db,
        php_files: &[php],
        configs: &[config],
        environment: Some("dev"),
        cancellation: None,
    });
    assert_eq!(
        loader.roots("YamlExternal").unwrap(),
        std::slice::from_ref(&external)
    );
    assert_eq!(
        loader.roots("PhpExternal").unwrap(),
        std::slice::from_ref(&external)
    );
    let templates = vec![(external.join("home.twig"), "shared".into())];
    assert!(loader
        .resolve("@YamlExternal/home.twig", &templates)
        .is_some());
    assert!(loader
        .resolve("@PhpExternal/../escape.twig", &templates)
        .is_none());
}
