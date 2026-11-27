use super::*;
fn fixture(config: &str, text: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
    std::fs::create_dir_all(root.join("migrations")).unwrap();
    std::fs::write(
        root.join("vendor/bin/doctrine-migrations"),
        "<?php // never executed",
    )
    .unwrap();
    std::fs::write(root.join(config), text).unwrap();
    std::fs::write(root.join("migrations/Version001.php"),r"<?php namespace App\Migrations; use Doctrine\Migrations\AbstractMigration as MigrationBase;
abstract class BaseMigration extends MigrationBase {} class Version001 extends BaseMigration {}
class Unrelated {} ").unwrap();
    dir
}
fn inventory(root: &Path) -> Inventory {
    discover(root, None, &Overlays::new(), &CancellationToken::new()).unwrap()
}
#[test]
fn standalone_static_config_formats_and_class_declarations() {
    for (name, text) in [
        (
            "migrations.yaml",
            "migrations_paths:\n  'App\\Migrations': migrations\n",
        ),
        (
            "migrations.xml",
            r#"<doctrine-migrations><migrations-paths><path namespace="App\Migrations">migrations</path></migrations-paths></doctrine-migrations>"#,
        ),
        (
            "migrations.php",
            r#"<?php return ['extra'=>['migrations_paths'=>['Wrong'=>'ignored']], 'migrations_paths'=>['App\\Migrations'=>__DIR__.'/migrations']];"#,
        ),
        (
            "migrations.json",
            r#"{"migrations_paths":{"App\\Migrations":"migrations"}}"#,
        ),
    ] {
        let dir = fixture(name, text);
        let inv = inventory(dir.path());
        assert_eq!(inv.flavor, Flavor::Standalone);
        assert_eq!(inv.migrations.len(), 1, "{name}: {:?}", inv.warnings);
        let migration = &inv.migrations[0];
        assert_eq!(migration.class, r"App\Migrations\Version001");
        assert_eq!(
            &std::fs::read_to_string(&migration.path).unwrap()[migration.range],
            "Version001"
        );
        let cfg = plan(&inv, Action::Status).unwrap();
        assert_eq!(
            cfg.working_dir.as_deref(),
            Some(canonical(dir.path()).unwrap().as_path())
        );
        assert_eq!(
            cfg.type_options.unwrap().arguments,
            vec![
                "status",
                "--show-versions",
                &format!("--configuration={name}")
            ]
        );
    }
}
#[test]
fn symfony_config_console_and_exact_command_argv() {
    let dir = fixture(
        "migrations.yaml",
        "migrations_paths:\n  'App\\Migrations': migrations\n",
    );
    let root = &canonical(dir.path()).unwrap();
    std::fs::remove_file(root.join("migrations.yaml")).unwrap();
    std::fs::create_dir_all(root.join("config/packages")).unwrap();
    std::fs::write(root.join("config/packages/doctrine_migrations.yaml"),"doctrine_migrations:\n  migrations_paths:\n    'App\\Migrations': '%kernel.project_dir%/migrations'\n").unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::write(root.join("app/console"), "<?php").unwrap();
    let inv = discover(
        root,
        Some(Path::new("app/console")),
        &Overlays::new(),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(inv.flavor, Flavor::Symfony);
    assert_eq!(inv.script, root.join("app/console"));
    assert_eq!(
        arguments(&inv, Action::Generate).unwrap(),
        vec!["doctrine:migrations:generate"]
    );
    assert_eq!(
        arguments(&inv, Action::Diff).unwrap(),
        vec!["doctrine:migrations:diff"]
    );
    assert_eq!(
        arguments(
            &inv,
            Action::Migrate {
                version: "latest".into(),
                dry_run: true
            }
        )
        .unwrap(),
        vec![
            "doctrine:migrations:migrate",
            "latest",
            "--no-interaction",
            "--dry-run"
        ]
    );
    assert_eq!(
        arguments(
            &inv,
            Action::Execute {
                class: r"App\Migrations\Version001".into(),
                down: true,
                dry_run: true
            }
        )
        .unwrap(),
        vec![
            "doctrine:migrations:execute",
            r"App\Migrations\Version001",
            "--down",
            "--no-interaction",
            "--dry-run"
        ]
    );
    assert!(arguments(
        &inv,
        Action::Execute {
            class: "--help".into(),
            down: false,
            dry_run: false
        }
    )
    .is_err());
    assert!(arguments(
        &inv,
        Action::Migrate {
            version: "--help".into(),
            dry_run: false
        }
    )
    .is_err());
}
#[test]
fn composer_bin_dir_and_explicit_class_inventory() {
    let dir = fixture(
        "migrations.php",
        r#"<?php use App\Migrations\Version001 as V; return ['migrations'=>[V::class]];"#,
    );
    let root = &canonical(dir.path()).unwrap();
    std::fs::write(root.join("composer.json"),r#"{"config":{"bin-dir":"tools"},"autoload":{"psr-4":{"App\\Migrations\\":"migrations/"}}}"#).unwrap();
    std::fs::create_dir(root.join("tools")).unwrap();
    std::fs::write(root.join("tools/doctrine-migrations"), "<?php").unwrap();
    let inv = inventory(root);
    assert_eq!(inv.script, root.join("tools/doctrine-migrations"));
    assert_eq!(inv.migrations.len(), 1);
    assert!(plan(&inv, Action::Status).is_ok());
}
#[test]
fn dynamic_ambiguous_unsaved_stale_and_cancelled_inputs_fail_closed() {
    let dir = fixture(
        "migrations.php",
        "<?php return ['migrations_paths'=>getPaths()];",
    );
    assert!(discover(
        dir.path(),
        None,
        &Overlays::new(),
        &CancellationToken::new()
    )
    .is_err());
    let dir = fixture(
        "migrations.yaml",
        "migrations_paths:\n  'App\\Migrations': migrations\n",
    );
    // The un-canonicalized temporary root (an 8.3 short name on Windows CI): overlays keyed
    // by the editor's spelling still apply.
    let root = dir.path();
    let inv = inventory(root);
    std::fs::write(
        root.join("migrations/Version001.php"),
        "<?php // changed source of different length",
    )
    .unwrap();
    assert!(plan(&inv, Action::Status).unwrap_err().contains("stale"));
    let mut overlays = Overlays::new();
    overlays.insert(root.join("migrations/Version001.php"),r"<?php namespace App\Migrations; class Version002 extends \Doctrine\Migrations\AbstractMigration {}".into());
    let inv = discover(root, None, &overlays, &CancellationToken::new()).unwrap();
    assert!(inv.unsaved);
    assert_eq!(inv.migrations[0].class, r"App\Migrations\Version002");
    assert!(plan(&inv, Action::Status).is_err());
    let token = CancellationToken::new();
    token.cancel();
    assert!(discover(root, None, &Overlays::new(), &token).is_err());
    std::fs::write(root.join("migrations.xml"), "<doctrine-migrations/>").unwrap();
    assert!(
        discover(root, None, &Overlays::new(), &CancellationToken::new())
            .unwrap_err()
            .contains("Multiple")
    );
}
#[cfg(unix)]
#[test]
fn symlink_inventory_is_explicitly_incomplete_and_never_follows_external_root() {
    let dir = fixture(
        "migrations.yaml",
        "migrations_paths:\n  'App\\Migrations': migrations\n",
    );
    std::os::unix::fs::symlink(
        "/definitely-outside-project",
        dir.path().join("migrations/external"),
    )
    .unwrap();
    let inv = inventory(dir.path());
    assert_eq!(inv.migrations.len(), 1);
    assert!(inv.warnings.iter().any(|w| w.contains("symlink")));
}
