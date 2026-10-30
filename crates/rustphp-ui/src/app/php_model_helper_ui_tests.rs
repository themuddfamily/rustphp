use super::*;
use rustphp_semantic::php::laravel::LaravelSettings;

fn generated(ty: &str) -> String {
    format!("<?php\n/** A helper file for your Eloquent Models */\nnamespace App;\n/** @property {ty} $generated */\nclass User extends \\Eloquent {{}}\n")
}
fn seed(db: &PhpDb, root: &Path, ty: &str) {
    db.set_overlay(
        root.join("Base.php"),
        "<?php namespace Illuminate\\Database\\Eloquent; class Model {}",
    );
    db.set_overlay(root.join("User.php"), "<?php namespace App; class User extends \\Illuminate\\Database\\Eloquent\\Model { public int $id; }");
    db.set_overlay(root.join("_ide_helper_models.php"), &generated(ty));
}
fn project() -> (IdeApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    LaravelSettings {
        enabled: Some(true),
        ..Default::default()
    }
    .save(dir.path())
    .unwrap();
    let mut settings = Settings::default();
    settings.trust_project(dir.path());
    settings.php_language_server.automatic = false;
    let app = IdeApp::new(settings, Some(dir.path().into()));
    (app, dir)
}
#[test]
fn native_entry_policy_preserves_real_model_identity_and_refreshes_external_settings() {
    let (mut app, _dir) = project();
    let root = app.project.as_ref().unwrap().root.clone();
    let db = app.php_db();
    seed(&db, &root, "string");
    assert!(db.model_helper_policy().unwrap().admitted);
    let class = db.class("App\\User").unwrap();
    assert_eq!(class.location.path, root.join("User.php"));
    assert!(class.properties.iter().any(|p| p.name == "generated"));
    let native = root.join("User.php");
    let diagnostics = rustphp_analysis::php::inspect(&db, &native);
    assert!(!diagnostics
        .iter()
        .any(|p| p.diagnostic.code == "PhpMultipleClassDeclarationsInspection"));
    assert!(
        !rustphp_analysis::php::inspect(&db, &root.join("_ide_helper_models.php"))
            .iter()
            .any(|p| p.diagnostic.code == "PhpUndefinedClassInspection"
                && p.diagnostic.message.contains("Eloquent"))
    );

    let mut settings = LaravelSettings::load(&root);
    settings.use_ide_helpers = false;
    settings.save(&root).unwrap();
    // A queued filesystem event invalidates policy before index work finishes.
    app.fs_revision
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let next = app.php_db();
    seed(&next, &root, "int");
    assert!(!next.model_helper_policy().unwrap().admitted);
    assert!(!next
        .class("App\\User")
        .unwrap()
        .properties
        .iter()
        .any(|p| p.name == "generated"));
    assert!(rustphp_analysis::php::inspect(&next, &native)
        .iter()
        .any(|p| p.diagnostic.code == "PhpMultipleClassDeclarationsInspection"));

    settings.use_ide_helpers = true;
    settings.save(&root).unwrap();
    app.fs_revision
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let enabled = app.php_db();
    seed(&enabled, &root, "int");
    let field = enabled
        .class("App\\User")
        .unwrap()
        .properties
        .iter()
        .find(|p| p.name == "generated")
        .unwrap()
        .ty
        .clone();
    assert_eq!(field, rustphp_semantic::php::PhpType::Int);
}
#[test]
fn ordinary_duplicate_models_are_never_suppressed_by_an_admitted_helper() {
    let (mut app, _dir) = project();
    let root = app.project.as_ref().unwrap().root.clone();
    let db = app.php_db();
    seed(&db, &root, "string");
    db.set_overlay(
        root.join("Duplicate.php"),
        "<?php namespace App; class User extends \\Illuminate\\Database\\Eloquent\\Model {}",
    );
    assert_eq!(db.class_declaration_files("App\\User").len(), 3);
    assert!(rustphp_analysis::php::inspect(&db, &root.join("User.php"))
        .iter()
        .any(|p| p.diagnostic.code == "PhpMultipleClassDeclarationsInspection"));
}
#[test]
fn trust_owner_replacement_removes_helper_admission() {
    let (mut app, _dir) = project();
    let root = app.project.as_ref().unwrap().root.clone();
    let original = app.php_model_helper_policy().unwrap();
    assert!(original.admitted);
    app.settings.trusted_projects.clear();
    app.settings.trusted_locations.clear();
    assert!(!app.php_model_helper_policy().unwrap().admitted);
    assert_eq!(app.php_model_helper_policy().unwrap().root, root);
}
