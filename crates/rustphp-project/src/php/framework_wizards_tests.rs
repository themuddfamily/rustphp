use super::*;
use crate::php::project_types::{plan, PhpProjectOptions, PhpProjectType};

fn options(name: &str) -> PhpProjectOptions {
    PhpProjectOptions {
        name: name.into(),
        ..Default::default()
    }
}

fn run_args(step: &SetupStep) -> Option<(StepProgram, Vec<&str>)> {
    match step {
        SetupStep::Run { program, args, .. } => {
            Some((*program, args.iter().map(String::as_str).collect()))
        }
        SetupStep::SetEnv { .. } => None,
    }
}

#[test]
fn laravel_wizard_starter_kit_database_and_pest() {
    let root = Path::new("/work/My Blog");
    let mut opts = options("My Blog");
    opts.laravel = LaravelOptions {
        starter_kit: LaravelStarterKit::React,
        database: LaravelDatabase::PostgreSql,
        testing: LaravelTesting::Pest,
        npm_build: true,
    };
    let p = plan(PhpProjectType::Laravel, &opts, root).unwrap();
    assert_eq!(
        p.create_project.as_ref().unwrap()[3],
        "laravel/react-starter-kit"
    );
    let SetupStep::SetEnv { file, values } = &p.steps[0] else {
        panic!("{:?}", p.steps[0]);
    };
    assert_eq!(file, Path::new(".env"));
    assert!(values.contains(&("DB_CONNECTION".into(), "pgsql".into())));
    assert!(values.contains(&("DB_PORT".into(), "5432".into())));
    assert!(values.contains(&("DB_DATABASE".into(), "my_blog".into())));
    let runs: Vec<_> = p.steps.iter().filter_map(run_args).collect();
    assert_eq!(runs[0].1[..2], ["remove", "phpunit/phpunit"]);
    assert_eq!(
        runs[1].1[..3],
        ["require", "pestphp/pest", "pestphp/pest-plugin-laravel"]
    );
    assert_eq!(
        runs[2],
        (StepProgram::Php, vec!["vendor/bin/pest", "--init"])
    );
    assert_eq!(runs[3], (StepProgram::Npm, vec!["install"]));
    assert_eq!(runs[4], (StepProgram::Npm, vec!["run", "build"]));
    assert_eq!(p.open.as_deref(), Some(Path::new("routes/web.php")));

    // Defaults: plain skeleton, SQLite (the skeleton migrates it), PHPUnit kept.
    let mut plain = options("blog");
    plain.laravel.testing = LaravelTesting::PhpUnit;
    let p = plan(PhpProjectType::Laravel, &plain, root).unwrap();
    assert_eq!(p.create_project.unwrap()[3], "laravel/laravel");
    assert!(p.steps.is_empty());
    for kit in LaravelStarterKit::ALL {
        assert!(kit.template().starts_with("laravel/"));
    }
}

#[test]
fn symfony_wizard_webapp_docker_and_database() {
    let root = Path::new("/work/shop");
    let mut opts = options("shop");
    opts.template_version = SYMFONY_RELEASES[1].0.into();
    opts.symfony = SymfonyOptions {
        webapp: true,
        docker: false,
        database: SymfonyDatabase::Sqlite,
    };
    let p = plan(PhpProjectType::Symfony, &opts, root).unwrap();
    let create = p.create_project.unwrap();
    assert_eq!(create[3], "symfony/skeleton");
    assert_eq!(create.last().unwrap(), "7.4.*");
    let runs: Vec<_> = p.steps.iter().filter_map(run_args).collect();
    assert_eq!(
        runs[0].1,
        ["config", "--json", "extra.symfony.docker", "false"]
    );
    assert_eq!(runs[1].1, ["require", "webapp", "--no-interaction"]);
    assert!(runs.iter().all(|(_, a)| !a.contains(&"symfony/orm-pack")));
    assert_eq!(runs.last().unwrap().1[..2], ["bin/console", "dbal:run-sql"]);
    assert!(p
        .steps
        .iter()
        .any(|s| matches!(s, SetupStep::SetEnv { values, .. }
        if values[0].0 == "DATABASE_URL" && values[0].1.contains("sqlite:///"))));

    // A microservice skeleton with MySQL gets the ORM pack and no console step.
    opts.symfony = SymfonyOptions {
        webapp: false,
        docker: true,
        database: SymfonyDatabase::MySql,
    };
    let p = plan(PhpProjectType::Symfony, &opts, root).unwrap();
    let runs: Vec<_> = p.steps.iter().filter_map(run_args).collect();
    assert_eq!(
        runs,
        [(
            StepProgram::Composer,
            vec!["require", "symfony/orm-pack", "--no-interaction"]
        )]
    );
    // No options: plain create-project.
    let p = plan(PhpProjectType::Symfony, &options("api"), root).unwrap();
    assert!(p.steps.is_empty());
}

#[test]
fn drupal_site_wizard_drush_and_site_install() {
    let root = Path::new("/work/portal");
    let mut opts = options("Portal");
    opts.drupal.admin_password = "secret".into();
    opts.drupal.profile = "minimal".into();
    let p = plan(PhpProjectType::DrupalSite, &opts, root).unwrap();
    assert_eq!(p.create_project.unwrap()[3], "drupal/recommended-project");
    let runs: Vec<_> = p.steps.iter().filter_map(run_args).collect();
    assert_eq!(runs[0].1, ["require", "drush/drush", "--no-interaction"]);
    assert_eq!(
        runs[1].1,
        [
            "vendor/bin/drush.php",
            "site:install",
            "minimal",
            "--db-url=sqlite://localhost/sites/default/files/.ht.sqlite",
            "--site-name=Portal",
            "--account-name=admin",
            "--account-pass=secret",
            "--yes"
        ]
    );
    assert!(PhpProjectType::ALL.contains(&PhpProjectType::DrupalSite));
    assert!(PhpProjectType::DrupalSite.uses_create_project());

    opts.drupal.database = DrupalDatabase::MySql;
    opts.drupal.db_url = "sqlite://wrong".into();
    assert!(plan(PhpProjectType::DrupalSite, &opts, root).is_err());
    opts.drupal.db_url = String::new();
    opts.drupal.profile = "Bad Profile".into();
    assert!(plan(PhpProjectType::DrupalSite, &opts, root).is_err());

    opts.drupal = DrupalSiteOptions {
        drush: false,
        site_install: false,
        ..Default::default()
    };
    opts.drupal.profile = "standard".into();
    assert!(plan(PhpProjectType::DrupalSite, &opts, root)
        .unwrap()
        .steps
        .is_empty());
}

#[test]
fn dotenv_values_replace_uncomment_or_append() {
    let text = "APP_NAME=Laravel\nDB_CONNECTION=sqlite\n# DB_HOST=127.0.0.1\n#DB_PORT=3306\n# DB_HOSTNAME=x\n";
    let out = set_env_values(
        text,
        &[
            ("DB_CONNECTION".into(), "mysql".into()),
            ("DB_HOST".into(), "db".into()),
            ("DB_PORT".into(), "3307".into()),
            ("NEW_KEY".into(), "1".into()),
        ],
    );
    assert_eq!(
        out,
        "APP_NAME=Laravel\nDB_CONNECTION=mysql\nDB_HOST=db\nDB_PORT=3307\n# DB_HOSTNAME=x\nNEW_KEY=1\n"
    );
    // Active Symfony line wins over the commented alternatives.
    let symfony = "# DATABASE_URL=\"sqlite:///x\"\nDATABASE_URL=\"postgresql://a\"\n";
    assert_eq!(
        set_env_values(symfony, &[("DATABASE_URL".into(), "\"mysql://b\"".into())]),
        "# DATABASE_URL=\"sqlite:///x\"\nDATABASE_URL=\"mysql://b\"\n"
    );
}

#[test]
fn steps_run_in_order_and_stop_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(".env"), "A=1\n").unwrap();
    // `true`/`false` stand in for the tools (Unix only).
    if !Path::new("/bin/sh").exists() {
        return;
    }
    let script = dir.path().join("tool.sh");
    std::fs::write(&script, "#!/bin/sh\necho \"ran $*\"\n[ \"$1\" != fail ]\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let tools = StepTools {
        composer: script.clone(),
        php: script.clone(),
        npm: None,
    };
    let steps = vec![
        SetupStep::run(StepProgram::Composer, &["first"]),
        SetupStep::SetEnv {
            file: ".env".into(),
            values: vec![("A".into(), "2".into())],
        },
        SetupStep::run(StepProgram::Php, &["fail"]),
        SetupStep::run(StepProgram::Php, &["never"]),
    ];
    let lines = Mutex::new(Vec::new());
    let child = Arc::new(Mutex::new(None));
    let result = run_setup(
        &steps,
        &root,
        &tools,
        &child,
        &AtomicBool::new(false),
        &|l| lines.lock().unwrap().push(l),
    );
    assert!(result.unwrap_err().contains("php fail failed"));
    let lines = lines.into_inner().unwrap();
    assert!(lines.contains(&"ran first".to_string()), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("never")), "{lines:?}");
    assert_eq!(std::fs::read_to_string(root.join(".env")).unwrap(), "A=2\n");
    // npm steps need npm.
    let npm = run_setup(
        &[SetupStep::run(StepProgram::Npm, &["install"])],
        &root,
        &tools,
        &child,
        &AtomicBool::new(false),
        &|_| {},
    );
    assert!(npm.unwrap_err().contains("npm was not found"));
    // A cancelled run starts nothing.
    let cancelled = run_setup(
        &steps,
        &root,
        &tools,
        &child,
        &AtomicBool::new(true),
        &|_| {},
    );
    assert_eq!(cancelled, Err("cancelled".into()));
}

/// Real wizard runs (network, Composer, PHP): `RUSTPHP_WIZARD_TESTS=1`.
/// Projects are created under `RUSTPHP_WIZARD_DIR` (default
/// `~/.local/share/rustphp-tools/wizard-tmp`) and deleted afterwards.
/// `RUSTPHP_WIZARD_ONLY=laravel|symfony|drupal` limits the run;
/// `RUSTPHP_WIZARD_KEEP=1` keeps the created projects for inspection.
mod real {
    use super::*;

    fn enabled(which: &str) -> Option<(PathBuf, StepTools)> {
        std::env::var_os("RUSTPHP_WIZARD_TESTS")?;
        if let Ok(only) = std::env::var("RUSTPHP_WIZARD_ONLY") {
            if !only.split(',').any(|o| o == which) {
                return None;
            }
        }
        let base = std::env::var_os("RUSTPHP_WIZARD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap()
                    .join(".local/share/rustphp-tools/wizard-tmp")
            });
        std::fs::create_dir_all(&base).unwrap();
        Some((
            base,
            StepTools::from_path().expect("composer and php on PATH"),
        ))
    }

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if std::env::var_os("RUSTPHP_WIZARD_KEEP").is_some() {
                return;
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn create(kind: PhpProjectType, opts: &PhpProjectOptions, root: &Path, tools: &StepTools) {
        let _ = std::fs::remove_dir_all(root);
        let p = plan(kind, opts, root).unwrap();
        let mut steps = vec![create_project_step(p.create_project.unwrap())];
        steps.extend(p.steps);
        let child = Arc::new(Mutex::new(None));
        let log = Mutex::new(Vec::<String>::new());
        let result = run_setup(&steps, root, tools, &child, &AtomicBool::new(false), &|l| {
            eprintln!("{l}");
            log.lock().unwrap().push(l);
        });
        if let Err(e) = result {
            let log = log.into_inner().unwrap();
            panic!("{e}\n{}", log[log.len().saturating_sub(40)..].join("\n"));
        }
    }

    fn composer_json(root: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("composer.json")).unwrap()).unwrap()
    }

    #[test]
    fn real_laravel_wizard() {
        let Some((base, tools)) = enabled("laravel") else {
            return;
        };
        let root = base.join("laravel-wizard");
        let _cleanup = Cleanup(root.clone());
        let mut opts = options("laravel-wizard");
        opts.laravel = LaravelOptions {
            starter_kit: LaravelStarterKit::Livewire,
            database: LaravelDatabase::MySql,
            testing: LaravelTesting::Pest,
            npm_build: false,
        };
        create(PhpProjectType::Laravel, &opts, &root, &tools);
        let json = composer_json(&root);
        assert_eq!(json["name"], "laravel/livewire-starter-kit");
        assert!(json["require-dev"].get("pestphp/pest").is_some(), "{json}");
        assert!(
            json["require-dev"].get("phpunit/phpunit").is_none(),
            "{json}"
        );
        assert!(root.join("tests/Pest.php").is_file());
        let env = std::fs::read_to_string(root.join(".env")).unwrap();
        assert!(env.lines().any(|l| l == "DB_CONNECTION=mysql"), "{env}");
        assert!(
            env.lines().any(|l| l == "DB_DATABASE=laravel_wizard"),
            "{env}"
        );
        let version = Command::new(&tools.php)
            .args(["artisan", "--version"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(version.status.success());
        assert!(String::from_utf8_lossy(&version.stdout).contains("Laravel Framework"));
    }

    #[test]
    fn real_symfony_wizard() {
        let Some((base, tools)) = enabled("symfony") else {
            return;
        };
        let root = base.join("symfony-wizard");
        let _cleanup = Cleanup(root.clone());
        let mut opts = options("symfony-wizard");
        opts.template_version = "7.4.*".into();
        opts.symfony = SymfonyOptions {
            webapp: true,
            docker: false,
            database: SymfonyDatabase::Sqlite,
        };
        create(PhpProjectType::Symfony, &opts, &root, &tools);
        let json = composer_json(&root);
        assert!(
            json["require"].get("symfony/twig-bundle").is_some(),
            "{json}"
        );
        assert!(json["require"].get("doctrine/orm").is_some(), "{json}");
        assert!(json["require"]["symfony/framework-bundle"]
            .as_str()
            .unwrap()
            .starts_with("7.4"));
        assert!(
            !root.join("compose.yaml").exists(),
            "docker recipes disabled"
        );
        assert!(
            root.join("var/data_dev.db").is_file(),
            "dbal:run-sql created the SQLite database"
        );
        let about = Command::new(&tools.php)
            .args(["bin/console", "about"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(about.status.success());
    }

    #[test]
    fn real_drupal_site_wizard() {
        let Some((base, tools)) = enabled("drupal") else {
            return;
        };
        let root = base.join("drupal-wizard");
        let _cleanup = Cleanup(root.clone());
        let mut opts = options("Wizard Site");
        opts.drupal.profile = "minimal".into();
        opts.drupal.admin_password = "wizard-pass".into();
        create(PhpProjectType::DrupalSite, &opts, &root, &tools);
        assert!(root.join("web/core/lib/Drupal.php").is_file());
        assert!(root.join("vendor/bin/drush").exists());
        assert!(root.join("web/sites/default/files/.ht.sqlite").is_file());
        let status = Command::new(&tools.php)
            .args(["vendor/bin/drush.php", "status", "--field=bootstrap"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(status.status.success());
        assert!(String::from_utf8_lossy(&status.stdout).contains("Successful"));
        let name = Command::new(&tools.php)
            .args([
                "vendor/bin/drush.php",
                "config:get",
                "system.site",
                "name",
                "--format=string",
            ])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&name.stdout).contains("Wizard Site"));
    }
}
