//! Source fixtures: final verification owns execution.
use super::*;
#[test]
fn canonical_facet_reaches_project_settings_and_all_launch_environment_consumers() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("site")).unwrap();
    std::fs::write(
        root.path().join("manage.py"),
        "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE','site.settings')\n",
    )
    .unwrap();
    std::fs::write(root.path().join("site/settings.py"),"DEBUG=False\nDATABASES={'default':{'ENGINE':'django.db.backends.sqlite3','NAME':'local.sqlite3'}}\n").unwrap();
    let mut settings = Settings::default();
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
    app.open_frameworks();
    assert!(matches!(app.dialog, Dialog::Frameworks));
    assert_eq!(app.frameworks.facet.settings(root.path()), "site.settings");
    app.frameworks.facet.django = true;
    app.frameworks.facet.use_django_test_runner = false;
    app.frameworks.facet.settings_module = "site.custom_settings".into();
    assert!(app.save_framework_facet());
    let persisted = rustpy_project::ProjectModel::load(root.path());
    assert_eq!(persisted.frameworks.settings_module, "site.custom_settings");
    let mut cfg = RunConfig::default();
    app.framework_run_policy(&mut cfg);
    assert_eq!(cfg.env["DJANGO_SETTINGS_MODULE"], "site.custom_settings");
    cfg.env
        .insert("DJANGO_SETTINGS_MODULE".into(), "explicit.settings".into());
    app.framework_run_policy(&mut cfg);
    assert_eq!(cfg.env["DJANGO_SETTINGS_MODULE"], "explicit.settings");
}
#[test]
fn create_template_fix_uses_new_file_transaction_and_refuses_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let mut app = IdeApp::new(Settings::default(), Some(root.path().to_path_buf()));
    app.framework_create_template("pages/example.html");
    let path = root.path().join("templates/pages/example.html");
    let before = std::fs::read_to_string(&path).unwrap();
    app.framework_create_template("pages/example.html");
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    app.framework_create_template("../outside.html");
    assert!(!root.path().join("outside.html").exists());
}
