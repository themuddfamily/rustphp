//! Run under both default (PHP-only) and `--features python` configurations.
//! Neither case starts an interpreter or makes a network request.

use rustphp_packages::{composer, vuln};

#[test]
fn composer_and_packagist_remain_available_in_both_feature_sets() {
    let manifest = include_str!("../fixtures/composer/tiny/composer.json");
    assert!(composer::editing::validate(manifest, None).is_empty());
    assert_eq!(
        vuln::Ecosystem::Packagist.normalize(" Symfony/HTTP_Kernel "),
        "symfony/http_kernel"
    );
    assert!(
        vuln::check_vulnerabilities_in(vuln::Ecosystem::Packagist, &[])
            .unwrap()
            .is_empty()
    );
    let task = rustphp_packages::task::PackageTaskKind::Command {
        label: "Composer install".into(),
    };
    assert_eq!(task.label(), "Composer install");
    let _spawn: fn(
        &composer::executable::ComposerExecutable,
        &std::path::Path,
        &str,
        &[String],
    ) -> anyhow::Result<rustphp_packages::task::PackageTask> =
        composer::executable::ComposerExecutable::spawn;
}

#[cfg(feature = "python")]
#[test]
fn python_opt_in_exposes_manager_and_project_implementations() {
    use rustphp_packages::{project, pypi, requirements_file, PipTaskKind};

    let args = rustphp_packages::uv_pip_args(
        std::path::Path::new("/project/.venv/bin/python"),
        &["install".into(), "requests".into()],
    );
    assert_eq!(
        args,
        [
            "pip",
            "install",
            "--python",
            "/project/.venv/bin/python",
            "requests"
        ]
    );
    assert_eq!(
        PipTaskKind::Install {
            spec: "requests".into()
        }
        .label(),
        "Installing requests"
    );
    assert!(!requirements_file::parse("requests>=2\n").records.is_empty());
    assert_eq!(
        rustphp_packages::requirements::normalize_name("Zope_Interface"),
        rustphp_packages::normalize_name("Zope_Interface")
    );
    assert_eq!(
        pypi::rank_search_names("requests", &["requests".into()], 1),
        ["requests"]
    );
    let prefs = project::Preferences::default();
    assert_eq!(prefs.manager, project::Manager::Auto);
    let old_api: rustphp_packages::pip::PipTaskKind =
        rustphp_packages::task::PackageTaskKind::Install {
            spec: "requests".into(),
        };
    assert_eq!(old_api.label(), "Installing requests");
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_keeps_shared_osv_and_composer_task_support() {
    assert_eq!(
        vuln::Ecosystem::PyPI.normalize("Zope.Interface"),
        "zope-interface"
    );
    assert_eq!(
        rustphp_packages::normalize_name("Zope_Interface"),
        "zope-interface"
    );
    let task = rustphp_packages::task::PackageTaskKind::Command {
        label: "Composer update".into(),
    };
    assert_eq!(task.label(), "Composer update");
}
