//! Framework wizards of New Project (the reference IDE's Laravel / Symfony / Drupal
//! generators): the options beyond `composer create-project` and the setup
//! steps they turn into. Laravel picks a starter kit (React, Vue, Livewire),
//! a database and Pest or PHPUnit; Symfony a release (latest, LTS), the
//! `webapp` pack, Docker recipes and a Doctrine database; a Drupal site is
//! `drupal/recommended-project` plus Drush and an optional `drush site:install`.
//!
//! Every step runs through Composer, PHP or npm in the new project (see
//! [`run_setup`]); nothing is installed globally.

use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Laravel starter kits (`laravel new`'s first question).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaravelStarterKit {
    #[default]
    None,
    React,
    Vue,
    Livewire,
}

impl LaravelStarterKit {
    pub const ALL: [LaravelStarterKit; 4] = [
        LaravelStarterKit::None,
        LaravelStarterKit::React,
        LaravelStarterKit::Vue,
        LaravelStarterKit::Livewire,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LaravelStarterKit::None => "None",
            LaravelStarterKit::React => "React",
            LaravelStarterKit::Vue => "Vue",
            LaravelStarterKit::Livewire => "Livewire",
        }
    }

    /// The Packagist template `composer create-project` installs.
    pub fn template(self) -> &'static str {
        match self {
            LaravelStarterKit::None => "laravel/laravel",
            LaravelStarterKit::React => "laravel/react-starter-kit",
            LaravelStarterKit::Vue => "laravel/vue-starter-kit",
            LaravelStarterKit::Livewire => "laravel/livewire-starter-kit",
        }
    }
}

/// Laravel's `DB_CONNECTION` choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaravelDatabase {
    #[default]
    Sqlite,
    MySql,
    MariaDb,
    PostgreSql,
    SqlServer,
}

impl LaravelDatabase {
    pub const ALL: [LaravelDatabase; 5] = [
        LaravelDatabase::Sqlite,
        LaravelDatabase::MySql,
        LaravelDatabase::MariaDb,
        LaravelDatabase::PostgreSql,
        LaravelDatabase::SqlServer,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LaravelDatabase::Sqlite => "SQLite",
            LaravelDatabase::MySql => "MySQL",
            LaravelDatabase::MariaDb => "MariaDB",
            LaravelDatabase::PostgreSql => "PostgreSQL",
            LaravelDatabase::SqlServer => "SQL Server",
        }
    }

    /// The `DB_CONNECTION` value.
    pub fn driver(self) -> &'static str {
        match self {
            LaravelDatabase::Sqlite => "sqlite",
            LaravelDatabase::MySql => "mysql",
            LaravelDatabase::MariaDb => "mariadb",
            LaravelDatabase::PostgreSql => "pgsql",
            LaravelDatabase::SqlServer => "sqlsrv",
        }
    }

    fn port(self) -> &'static str {
        match self {
            LaravelDatabase::Sqlite => "",
            LaravelDatabase::MySql | LaravelDatabase::MariaDb => "3306",
            LaravelDatabase::PostgreSql => "5432",
            LaravelDatabase::SqlServer => "1433",
        }
    }
}

/// Laravel's testing framework question.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaravelTesting {
    #[default]
    Pest,
    PhpUnit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaravelOptions {
    pub starter_kit: LaravelStarterKit,
    pub database: LaravelDatabase,
    pub testing: LaravelTesting,
    /// `npm install` and `npm run build` (starter kits need built assets).
    pub npm_build: bool,
}

/// Symfony release presets written into the version constraint.
pub const SYMFONY_RELEASES: &[(&str, &str)] = &[
    ("", "Latest stable"),
    ("7.4.*", "7.4 (LTS)"),
    ("6.4.*", "6.4 (LTS)"),
];

/// Doctrine databases of the Symfony wizard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SymfonyDatabase {
    #[default]
    None,
    Sqlite,
    MySql,
    PostgreSql,
}

impl SymfonyDatabase {
    pub const ALL: [SymfonyDatabase; 4] = [
        SymfonyDatabase::None,
        SymfonyDatabase::Sqlite,
        SymfonyDatabase::MySql,
        SymfonyDatabase::PostgreSql,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SymfonyDatabase::None => "None",
            SymfonyDatabase::Sqlite => "SQLite",
            SymfonyDatabase::MySql => "MySQL",
            SymfonyDatabase::PostgreSql => "PostgreSQL",
        }
    }

    /// The `DATABASE_URL` the Doctrine recipe documents for this server.
    pub fn url(self) -> Option<&'static str> {
        match self {
            SymfonyDatabase::None => None,
            SymfonyDatabase::Sqlite => {
                Some("\"sqlite:///%kernel.project_dir%/var/data_%kernel.environment%.db\"")
            }
            SymfonyDatabase::MySql => Some(
                "\"mysql://app:!ChangeMe!@127.0.0.1:3306/app?serverVersion=8.0.32&charset=utf8mb4\"",
            ),
            SymfonyDatabase::PostgreSql => Some(
                "\"postgresql://app:!ChangeMe!@127.0.0.1:5432/app?serverVersion=16&charset=utf8\"",
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SymfonyOptions {
    /// `composer require webapp` (the full web application pack).
    pub webapp: bool,
    /// Keep the Docker Compose recipes Flex adds (off: `extra.symfony.docker=false`).
    pub docker: bool,
    pub database: SymfonyDatabase,
}

/// Install profiles of `drush site:install`.
pub const DRUPAL_PROFILES: &[(&str, &str)] = &[
    ("standard", "Standard"),
    ("minimal", "Minimal"),
    ("demo_umami", "Demo: Umami Food Magazine"),
];

/// The database of a Drupal site install.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrupalDatabase {
    #[default]
    Sqlite,
    MySql,
    PostgreSql,
}

impl DrupalDatabase {
    pub const ALL: [DrupalDatabase; 3] = [
        DrupalDatabase::Sqlite,
        DrupalDatabase::MySql,
        DrupalDatabase::PostgreSql,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DrupalDatabase::Sqlite => "SQLite",
            DrupalDatabase::MySql => "MySQL / MariaDB",
            DrupalDatabase::PostgreSql => "PostgreSQL",
        }
    }

    /// The `--db-url` template shown as a hint (and used when the URL is empty).
    pub fn default_url(self) -> &'static str {
        match self {
            // Drupal's form: `localhost/` then a path relative to the web root.
            DrupalDatabase::Sqlite => "sqlite://localhost/sites/default/files/.ht.sqlite",
            DrupalDatabase::MySql => "mysql://drupal:drupal@127.0.0.1:3306/drupal",
            DrupalDatabase::PostgreSql => "pgsql://drupal:drupal@127.0.0.1:5432/drupal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrupalSiteOptions {
    /// `composer require drush/drush`.
    pub drush: bool,
    /// `drush site:install` (needs Drush).
    pub site_install: bool,
    pub profile: String,
    pub database: DrupalDatabase,
    /// `--db-url`; empty uses [`DrupalDatabase::default_url`].
    pub db_url: String,
    pub admin_user: String,
    /// Empty lets Drush generate (and print) one.
    pub admin_password: String,
}

impl Default for DrupalSiteOptions {
    fn default() -> Self {
        Self {
            drush: true,
            site_install: true,
            profile: "standard".into(),
            database: DrupalDatabase::Sqlite,
            db_url: String::new(),
            admin_user: "admin".into(),
            admin_password: String::new(),
        }
    }
}

/// The program a setup step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepProgram {
    Composer,
    Php,
    Npm,
}

/// One step of a framework wizard, after or instead of plain create-project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupStep {
    /// Runs a program; in the project root, or in its parent for
    /// `composer create-project` (whose target does not exist yet).
    Run {
        program: StepProgram,
        args: Vec<String>,
        in_parent: bool,
    },
    /// Sets `KEY=value` lines in a dotenv file of the project: replaces the
    /// active line, else uncomments a `# KEY=` line, else appends.
    SetEnv {
        file: PathBuf,
        values: Vec<(String, String)>,
    },
}

impl SetupStep {
    fn run(program: StepProgram, args: &[&str]) -> Self {
        SetupStep::Run {
            program,
            args: args.iter().map(|a| a.to_string()).collect(),
            in_parent: false,
        }
    }

    /// The command line shown in the wizard output (`$ composer require …`).
    pub fn describe(&self) -> String {
        match self {
            SetupStep::Run { program, args, .. } => {
                let name = match program {
                    StepProgram::Composer => "composer",
                    StepProgram::Php => "php",
                    StepProgram::Npm => "npm",
                };
                format!("$ {name} {}", args.join(" "))
            }
            SetupStep::SetEnv { file, values } => format!(
                "Set {} in {}",
                values
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                file.display()
            ),
        }
    }
}

/// The `create-project` step of a template.
pub fn create_project_step(args: Vec<String>) -> SetupStep {
    SetupStep::Run {
        program: StepProgram::Composer,
        args,
        in_parent: true,
    }
}

/// A database name from the project name (`My Blog` → `my_blog`).
fn database_name(project: &str) -> String {
    let mut out = String::new();
    for c in project.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_').to_string();
    if out.is_empty() {
        "laravel".into()
    } else {
        out
    }
}

/// Steps after `composer create-project` of a Laravel template.
pub fn laravel_steps(options: &LaravelOptions, project: &str) -> Vec<SetupStep> {
    let mut steps = Vec::new();
    if options.database != LaravelDatabase::Sqlite {
        let db = options.database;
        let mut values = vec![
            ("DB_CONNECTION".to_string(), db.driver().to_string()),
            ("DB_HOST".into(), "127.0.0.1".into()),
            ("DB_PORT".into(), db.port().into()),
            ("DB_DATABASE".into(), database_name(project)),
            (
                "DB_USERNAME".into(),
                if db == LaravelDatabase::PostgreSql {
                    "postgres".into()
                } else if db == LaravelDatabase::SqlServer {
                    "sa".into()
                } else {
                    "root".into()
                },
            ),
        ];
        values.push(("DB_PASSWORD".into(), String::new()));
        for file in [".env", ".env.example"] {
            steps.push(SetupStep::SetEnv {
                file: file.into(),
                values: values.clone(),
            });
        }
    }
    if options.testing == LaravelTesting::Pest {
        steps.push(SetupStep::run(
            StepProgram::Composer,
            &[
                "remove",
                "phpunit/phpunit",
                "--dev",
                "--no-update",
                "--no-interaction",
            ],
        ));
        steps.push(SetupStep::run(
            StepProgram::Composer,
            &[
                "require",
                "pestphp/pest",
                "pestphp/pest-plugin-laravel",
                "--dev",
                "--with-all-dependencies",
                "--no-interaction",
            ],
        ));
        steps.push(SetupStep::run(
            StepProgram::Php,
            &["vendor/bin/pest", "--init"],
        ));
    }
    if options.npm_build {
        steps.push(SetupStep::run(StepProgram::Npm, &["install"]));
        steps.push(SetupStep::run(StepProgram::Npm, &["run", "build"]));
    }
    steps
}

/// Steps after `composer create-project symfony/skeleton`.
pub fn symfony_steps(options: &SymfonyOptions) -> Vec<SetupStep> {
    let mut steps = Vec::new();
    let installs_recipes = options.webapp || options.database != SymfonyDatabase::None;
    if installs_recipes && !options.docker {
        steps.push(SetupStep::run(
            StepProgram::Composer,
            &["config", "--json", "extra.symfony.docker", "false"],
        ));
    }
    if options.webapp {
        steps.push(SetupStep::run(
            StepProgram::Composer,
            &["require", "webapp", "--no-interaction"],
        ));
    }
    if let Some(url) = options.database.url() {
        if !options.webapp {
            steps.push(SetupStep::run(
                StepProgram::Composer,
                &["require", "symfony/orm-pack", "--no-interaction"],
            ));
        }
        steps.push(SetupStep::SetEnv {
            file: ".env".into(),
            values: vec![("DATABASE_URL".into(), url.into())],
        });
        if options.database == SymfonyDatabase::Sqlite {
            steps.push(SetupStep::run(
                StepProgram::Php,
                // Connecting creates the SQLite file (DBAL 4 cannot
                // `doctrine:database:create --if-not-exists` on SQLite).
                &[
                    "bin/console",
                    "dbal:run-sql",
                    "SELECT 1",
                    "--no-interaction",
                ],
            ));
        }
    }
    steps
}

/// Steps after `composer create-project drupal/recommended-project`.
pub fn drupal_site_steps(options: &DrupalSiteOptions, site_name: &str) -> Vec<SetupStep> {
    let mut steps = Vec::new();
    if options.drush || options.site_install {
        steps.push(SetupStep::run(
            StepProgram::Composer,
            &["require", "drush/drush", "--no-interaction"],
        ));
    }
    if options.site_install {
        let profile = if options.profile.trim().is_empty() {
            "standard"
        } else {
            options.profile.trim()
        };
        let url = if options.db_url.trim().is_empty() {
            options.database.default_url()
        } else {
            options.db_url.trim()
        };
        let user = if options.admin_user.trim().is_empty() {
            "admin"
        } else {
            options.admin_user.trim()
        };
        let mut args = vec![
            "vendor/bin/drush.php".to_string(),
            "site:install".into(),
            profile.into(),
            format!("--db-url={url}"),
            format!("--site-name={site_name}"),
            format!("--account-name={user}"),
        ];
        if !options.admin_password.is_empty() {
            args.push(format!("--account-pass={}", options.admin_password));
        }
        args.push("--yes".into());
        steps.push(SetupStep::Run {
            program: StepProgram::Php,
            args,
            in_parent: false,
        });
    }
    steps
}

/// Validates wizard input before anything runs.
pub fn drupal_problem(options: &DrupalSiteOptions) -> Option<String> {
    let url = options.db_url.trim();
    if !url.is_empty() {
        let scheme_ok = match options.database {
            DrupalDatabase::Sqlite => url.starts_with("sqlite://"),
            DrupalDatabase::MySql => url.starts_with("mysql://"),
            DrupalDatabase::PostgreSql => url.starts_with("pgsql://"),
        };
        if !scheme_ok {
            return Some(format!(
                "The database URL must look like {}",
                options.database.default_url()
            ));
        }
    }
    if !options.profile.trim().is_empty()
        && !options
            .profile
            .trim()
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Some("An install profile is a machine name (standard, minimal, …)".into());
    }
    None
}

/// Sets dotenv keys in `text` (see [`SetupStep::SetEnv`]).
pub fn set_env_values(text: &str, values: &[(String, String)]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (key, value) in values {
        let assignment = format!("{key}={value}");
        let is_key = |line: &str| {
            line.trim_start()
                .strip_prefix(key.as_str())
                .is_some_and(|rest| rest.starts_with('='))
        };
        let commented = |line: &str| line.trim_start().strip_prefix('#').is_some_and(is_key);
        if let Some(line) = lines.iter_mut().find(|l| is_key(l)) {
            *line = assignment;
        } else if let Some(line) = lines.iter_mut().find(|l| commented(l)) {
            *line = assignment;
        } else {
            lines.push(assignment);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Where the wizard programs live.
#[derive(Clone, Debug)]
pub struct StepTools {
    pub composer: PathBuf,
    pub php: PathBuf,
    pub npm: Option<PathBuf>,
}

impl StepTools {
    /// `composer`, `php` and `npm` from `PATH`.
    pub fn from_path() -> Option<Self> {
        Some(Self {
            composer: super::project_types::find_composer(None)?,
            php: which::which("php").ok()?,
            npm: which::which("npm").ok(),
        })
    }
}

/// Runs `steps` in order for the project at `root` (created by the first
/// step when it is `create-project`). Output lines go to `output`; the
/// running process is kept in `child` so the caller can kill it, and
/// `cancel` stops before the next step.
pub fn run_setup(
    steps: &[SetupStep],
    root: &Path,
    tools: &StepTools,
    child: &Arc<Mutex<Option<Child>>>,
    cancel: &AtomicBool,
    output: &(dyn Fn(String) + Sync),
) -> Result<(), String> {
    for step in steps {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        output(step.describe());
        match step {
            SetupStep::SetEnv { file, values } => {
                let path = root.join(file);
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                std::fs::write(&path, set_env_values(&text, values))
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
            SetupStep::Run {
                program,
                args,
                in_parent,
            } => {
                let executable = match program {
                    StepProgram::Composer => tools.composer.clone(),
                    StepProgram::Php => tools.php.clone(),
                    StepProgram::Npm => tools
                        .npm
                        .clone()
                        .ok_or("npm was not found on PATH; install Node.js")?,
                };
                let cwd = if *in_parent {
                    root.parent().unwrap_or(root).to_path_buf()
                } else {
                    root.to_path_buf()
                };
                std::fs::create_dir_all(&cwd).map_err(|e| e.to_string())?;
                let mut command = Command::new(&executable);
                command
                    .args(args)
                    .current_dir(&cwd)
                    .env("COMPOSER_NO_INTERACTION", "1")
                    // The wizard asked for Flex recipes and framework plugins:
                    // Composer disables plugins for root in non-interactive runs
                    // (a no-op for other users).
                    .env("COMPOSER_ALLOW_SUPERUSER", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                run_one(command, &executable, child, output).map_err(|e| {
                    format!("{} failed: {e}", step.describe().trim_start_matches("$ "))
                })?;
            }
        }
    }
    Ok(())
}

fn run_one(
    mut command: Command,
    executable: &Path,
    slot: &Arc<Mutex<Option<Child>>>,
    output: &(dyn Fn(String) + Sync),
) -> Result<(), String> {
    let mut spawned = command
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", executable.display()))?;
    let streams: Vec<Box<dyn Read + Send>> = [
        spawned
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        spawned
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(spawned);
    std::thread::scope(|scope| {
        for stream in streams {
            scope.spawn(move || {
                for line in std::io::BufReader::new(stream)
                    .lines()
                    .map_while(Result::ok)
                {
                    output(strip_ansi(&line));
                }
            });
        }
        loop {
            let status = {
                let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                match guard.as_mut().map(|c| c.try_wait()) {
                    Some(Ok(Some(status))) => Some(Ok(status)),
                    Some(Err(e)) => Some(Err(e.to_string())),
                    Some(Ok(None)) => None,
                    None => Some(Err("cancelled".into())),
                }
            };
            match status {
                Some(Ok(status)) if status.success() => return Ok(()),
                Some(Ok(status)) => return Err(status.to_string()),
                Some(Err(e)) => return Err(e),
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    })
}

/// Drops ANSI colour sequences (`--ansi` output) from a line.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
#[path = "framework_wizards_tests.rs"]
mod tests;
