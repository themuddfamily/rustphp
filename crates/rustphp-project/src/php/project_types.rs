//! PHP project types of New Project and the Welcome screen: an empty PHP
//! project, a Composer package (what `composer init` writes), a project from a
//! Packagist template through `composer create-project` (Laravel, Symfony,
//! Slim, …), a WordPress plugin and a Drupal module skeleton. The Laravel,
//! Symfony and Drupal site wizards add the steps of [`super::framework_wizards`].

use std::path::{Path, PathBuf};

use super::framework_wizards::{
    self as wizards, DrupalSiteOptions, LaravelOptions, SetupStep, SymfonyOptions,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhpProjectType {
    #[default]
    Empty,
    ComposerPackage,
    /// `composer create-project <template>`.
    ComposerProject,
    Laravel,
    Symfony,
    WordPressPlugin,
    DrupalModule,
    /// `drupal/recommended-project`, Drush and `drush site:install`.
    DrupalSite,
    /// "PHP Project from Existing Files": open a folder, optionally with
    /// its web server / deployment setup.
    ExistingFiles,
    /// WordPress core, downloaded from wordpress.org.
    WordPress,
    /// The web project types inherited from RustPy.
    Html5,
    React,
    Vue,
    Angular,
}

/// Packagist project templates offered for [`PhpProjectType::ComposerProject`].
pub const COMPOSER_TEMPLATES: &[(&str, &str)] = &[
    ("laravel/laravel", "Laravel application"),
    (
        "symfony/skeleton",
        "Symfony microservice / console skeleton",
    ),
    (
        "symfony/website-skeleton",
        "Symfony web application (Symfony ≤ 6.3)",
    ),
    ("slim/slim-skeleton", "Slim 4 application"),
    ("cakephp/app", "CakePHP application"),
    ("yiisoft/yii2-app-basic", "Yii 2 basic application"),
    ("laminas/laminas-mvc-skeleton", "Laminas MVC application"),
    ("roots/bedrock", "WordPress with Composer (Bedrock)"),
    ("drupal/recommended-project", "Drupal site"),
];

impl PhpProjectType {
    pub const ALL: [PhpProjectType; 14] = [
        PhpProjectType::Empty,
        PhpProjectType::ComposerPackage,
        PhpProjectType::ComposerProject,
        PhpProjectType::Laravel,
        PhpProjectType::Symfony,
        PhpProjectType::WordPressPlugin,
        PhpProjectType::DrupalModule,
        PhpProjectType::DrupalSite,
        PhpProjectType::WordPress,
        PhpProjectType::ExistingFiles,
        PhpProjectType::Html5,
        PhpProjectType::React,
        PhpProjectType::Vue,
        PhpProjectType::Angular,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PhpProjectType::Empty => "Empty PHP Project",
            PhpProjectType::ComposerPackage => "Composer Package",
            PhpProjectType::ComposerProject => "Composer Project",
            PhpProjectType::Laravel => "Laravel",
            PhpProjectType::Symfony => "Symfony",
            PhpProjectType::WordPressPlugin => "WordPress Plugin",
            PhpProjectType::DrupalModule => "Drupal Module",
            PhpProjectType::DrupalSite => "Drupal Site",
            PhpProjectType::ExistingFiles => "PHP Project from Existing Files",
            PhpProjectType::WordPress => "WordPress",
            PhpProjectType::Html5 => "HTML5 Boilerplate",
            PhpProjectType::React => "React",
            PhpProjectType::Vue => "Vue.js",
            PhpProjectType::Angular => "Angular",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PhpProjectType::Empty => "A folder with an index.php",
            PhpProjectType::ComposerPackage => {
                "composer.json with PSR-4 autoloading (composer init)"
            }
            PhpProjectType::ComposerProject => "composer create-project from a Packagist template",
            PhpProjectType::Laravel => "composer create-project laravel/laravel",
            PhpProjectType::Symfony => "composer create-project symfony/skeleton",
            PhpProjectType::WordPressPlugin => "A WordPress plugin skeleton",
            PhpProjectType::DrupalModule => "A Drupal module skeleton",
            PhpProjectType::DrupalSite => {
                "composer create-project drupal/recommended-project, Drush and site install"
            }
            PhpProjectType::ExistingFiles => {
                "Open existing sources, optionally with their web server and deployment"
            }
            PhpProjectType::WordPress => {
                "The latest WordPress, downloaded from wordpress.org (checksum verified)"
            }
            PhpProjectType::Html5 => "A static HTML5 site with Vite",
            PhpProjectType::React => "A React application with Vite",
            PhpProjectType::Vue => "A Vue.js application with Vite",
            PhpProjectType::Angular => "An Angular application",
        }
    }

    /// The type a Welcome-screen entry (`rustphp_core::identity::PHP_PROJECT_TYPES`) opens.
    pub fn from_welcome_name(name: &str) -> Self {
        match name {
            "Composer Project" => PhpProjectType::ComposerPackage,
            "Laravel" => PhpProjectType::Laravel,
            "Symfony" => PhpProjectType::Symfony,
            "WordPress" => PhpProjectType::WordPress,
            "Drupal" => PhpProjectType::DrupalModule,
            _ => PhpProjectType::Empty,
        }
    }

    /// The Packagist template `composer create-project` uses, if any.
    pub fn fixed_template(self) -> Option<&'static str> {
        match self {
            PhpProjectType::Laravel => Some("laravel/laravel"),
            PhpProjectType::Symfony => Some("symfony/skeleton"),
            PhpProjectType::DrupalSite => Some("drupal/recommended-project"),
            _ => None,
        }
    }

    pub fn uses_create_project(self) -> bool {
        matches!(
            self,
            PhpProjectType::ComposerProject
                | PhpProjectType::Laravel
                | PhpProjectType::Symfony
                | PhpProjectType::DrupalSite
        )
    }
}

/// What the New Project dialog collected for a PHP project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpProjectOptions {
    /// Directory name; also the package and plugin name.
    pub name: String,
    /// Composer `vendor/package` name (derived from `name` when empty).
    pub package: String,
    /// Root namespace of `src/` (`App`).
    pub namespace: String,
    /// `require.php` constraint.
    pub php_constraint: String,
    /// `composer create-project` template and optional version constraint.
    pub template: String,
    pub template_version: String,
    /// Wizard options of the framework project types.
    pub laravel: LaravelOptions,
    pub symfony: SymfonyOptions,
    pub drupal: DrupalSiteOptions,
}

impl Default for PhpProjectOptions {
    fn default() -> Self {
        Self {
            name: "untitled".into(),
            package: String::new(),
            namespace: "App".into(),
            php_constraint: ">=8.2".into(),
            template: "laravel/laravel".into(),
            template_version: String::new(),
            laravel: LaravelOptions::default(),
            symfony: SymfonyOptions::default(),
            drupal: DrupalSiteOptions::default(),
        }
    }
}

/// A file a generator writes, relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedFile {
    pub path: PathBuf,
    pub contents: String,
}

/// How a PHP project is created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpProjectPlan {
    /// `composer create-project …` run first (in the parent directory, with the
    /// project directory as its target); `None` for generated skeletons.
    pub create_project: Option<Vec<String>>,
    /// Wizard steps run in the new project after `create_project`.
    pub steps: Vec<SetupStep>,
    pub files: Vec<GeneratedFile>,
    /// Opened in the editor once the project is open.
    pub open: Option<PathBuf>,
    /// Download WordPress core into the project directory first.
    pub download_wordpress: bool,
    /// Run configurations of the web project types (npm scripts).
    pub runs: Vec<crate::project_templates::TemplateRun>,
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn studly(text: &str) -> String {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// `vendor/package` for a project name ("My Shop" → `app/my-shop`).
pub fn package_name(options: &PhpProjectOptions) -> String {
    let package = options.package.trim();
    if !package.is_empty() {
        return package.to_ascii_lowercase();
    }
    let name = slug(&options.name);
    format!("app/{}", if name.is_empty() { "project" } else { &name })
}

/// Composer package names: `vendor/name`, lower case, `[a-z0-9_.-]`.
pub fn package_problem(package: &str) -> Option<String> {
    let valid_part = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c))
            && p.starts_with(|c: char| c.is_ascii_alphanumeric())
    };
    match package.split_once('/') {
        Some((vendor, name)) if valid_part(vendor) && valid_part(name) => None,
        _ => Some(format!("{package} is not a valid vendor/package name")),
    }
}

/// The `composer create-project` arguments (after the Composer executable).
pub fn create_project_args(template: &str, version: &str, target: &Path) -> Vec<String> {
    let mut args = vec![
        "create-project".to_string(),
        "--no-interaction".into(),
        "--ansi".into(),
        template.trim().to_string(),
        target.to_string_lossy().into_owned(),
    ];
    if !version.trim().is_empty() {
        args.push(version.trim().to_string());
    }
    args
}

/// Plans a project at `root` (which does not exist yet or is empty).
pub fn plan(
    kind: PhpProjectType,
    options: &PhpProjectOptions,
    root: &Path,
) -> Result<PhpProjectPlan, String> {
    let name = options.name.trim();
    if name.is_empty() {
        return Err("Enter a project name".into());
    }
    let namespace = super::new_class::normalize_namespace(&options.namespace);
    if let Some(problem) = super::new_class::namespace_problem(&namespace) {
        return Err(problem);
    }
    let file = |path: &str, contents: String| GeneratedFile {
        path: PathBuf::from(path),
        contents,
    };
    let mut plan = PhpProjectPlan {
        create_project: None,
        steps: Vec::new(),
        files: Vec::new(),
        open: None,
        download_wordpress: false,
        runs: Vec::new(),
    };
    match kind {
        PhpProjectType::Empty => {
            plan.files.push(file(
                "index.php",
                "<?php\n\necho 'Hello from PHP!', PHP_EOL;\n".into(),
            ));
            plan.open = Some("index.php".into());
        }
        PhpProjectType::ComposerPackage => {
            let package = package_name(options);
            if let Some(problem) = package_problem(&package) {
                return Err(problem);
            }
            let composer = serde_json::json!({
                "name": package,
                "description": "",
                "type": "library",
                "license": "proprietary",
                "require": { "php": options.php_constraint.trim() },
                "autoload": { "psr-4": { format!("{namespace}\\"): "src/" } },
                "autoload-dev": { "psr-4": { format!("{namespace}\\Tests\\"): "tests/" } },
                "minimum-stability": "stable",
            });
            let mut text = serde_json::to_string_pretty(&composer).map_err(|e| e.to_string())?;
            text.push('\n');
            plan.files.push(file("composer.json", text));
            let ns_line = if namespace.is_empty() {
                String::new()
            } else {
                format!("namespace {namespace};\n\n")
            };
            plan.files.push(file(
                "src/Example.php",
                format!("<?php\n\n{ns_line}final class Example\n{{\n    public function greet(string $name): string\n    {{\n        return \"Hello, {{$name}}!\";\n    }}\n}}\n"),
            ));
            plan.files.push(file("tests/.gitkeep", String::new()));
            plan.files.push(file(".gitignore", "/vendor/\n".into()));
            plan.open = Some("src/Example.php".into());
        }
        PhpProjectType::ComposerProject
        | PhpProjectType::Laravel
        | PhpProjectType::Symfony
        | PhpProjectType::DrupalSite => {
            let template = match kind {
                PhpProjectType::Laravel => options.laravel.starter_kit.template(),
                _ => kind.fixed_template().unwrap_or(options.template.trim()),
            }
            .to_string();
            if let Some(problem) = package_problem(&template) {
                return Err(problem);
            }
            plan.create_project = Some(create_project_args(
                &template,
                &options.template_version,
                root,
            ));
            plan.steps = match kind {
                PhpProjectType::Laravel => wizards::laravel_steps(&options.laravel, name),
                PhpProjectType::Symfony => wizards::symfony_steps(&options.symfony),
                PhpProjectType::DrupalSite => {
                    if let Some(problem) = wizards::drupal_problem(&options.drupal) {
                        return Err(problem);
                    }
                    wizards::drupal_site_steps(&options.drupal, name)
                }
                _ => Vec::new(),
            };
            plan.open = match kind {
                PhpProjectType::Laravel => Some("routes/web.php".into()),
                PhpProjectType::DrupalSite => Some("composer.json".into()),
                _ => None,
            };
        }
        PhpProjectType::WordPressPlugin => {
            let slug = slug(name);
            let slug = if slug.is_empty() {
                "plugin".into()
            } else {
                slug
            };
            let prefix = slug.replace('-', "_");
            plan.files.push(file(
                &format!("{slug}.php"),
                format!("<?php\n/**\n * Plugin Name:       {name}\n * Description:       \n * Version:           0.1.0\n * Requires at least: 6.4\n * Requires PHP:      8.1\n * Text Domain:       {slug}\n */\n\nif ( ! defined( 'ABSPATH' ) ) {{\n\texit;\n}}\n\nfunction {prefix}_init() {{\n}}\nadd_action( 'init', '{prefix}_init' );\n"),
            ));
            plan.files.push(file(
                "readme.txt",
                format!("=== {name} ===\nRequires at least: 6.4\nTested up to: 6.6\nRequires PHP: 8.1\nStable tag: 0.1.0\nLicense: GPLv2 or later\n\n== Description ==\n\n"),
            ));
            plan.open = Some(format!("{slug}.php").into());
        }
        // The folder exists; only the server setup (UI) is written.
        PhpProjectType::ExistingFiles => {}
        PhpProjectType::WordPress => {
            plan.download_wordpress = true;
            plan.open = Some("wp-config-sample.php".into());
        }
        PhpProjectType::Html5
        | PhpProjectType::React
        | PhpProjectType::Vue
        | PhpProjectType::Angular => {
            use crate::setup::ProjectKind;
            let web = match kind {
                PhpProjectType::Html5 => ProjectKind::Html5,
                PhpProjectType::React => ProjectKind::React,
                PhpProjectType::Vue => ProjectKind::Vue,
                _ => ProjectKind::Angular,
            };
            let template = crate::project_templates::plan(
                web,
                &crate::project_templates::TemplateOptions {
                    project_name: name.to_string(),
                    ..Default::default()
                },
            )?;
            plan.open = template
                .entry_files
                .first()
                .cloned()
                .or_else(|| Some("package.json".into()));
            plan.files = template
                .files
                .into_iter()
                .map(|f| GeneratedFile {
                    path: f.path,
                    contents: f.contents,
                })
                .collect();
            plan.runs = template.runs;
        }
        PhpProjectType::DrupalModule => {
            let machine = slug(name).replace('-', "_");
            let machine = if machine.is_empty() {
                "module".into()
            } else {
                machine
            };
            plan.files.push(file(
                &format!("{machine}.info.yml"),
                format!("name: '{name}'\ntype: module\ndescription: ''\ncore_version_requirement: ^10 || ^11\npackage: Custom\n"),
            ));
            plan.files.push(file(
                &format!("{machine}.module"),
                format!("<?php\n\n/**\n * @file\n * Primary module hooks for {name}.\n */\n"),
            ));
            let class = studly(name);
            plan.files.push(file(
                &format!("src/Controller/{class}Controller.php"),
                format!("<?php\n\nnamespace Drupal\\{machine}\\Controller;\n\nuse Drupal\\Core\\Controller\\ControllerBase;\n\nfinal class {class}Controller extends ControllerBase\n{{\n    public function build(): array\n    {{\n        return ['#markup' => $this->t('Hello')];\n    }}\n}}\n"),
            ));
            plan.open = Some(format!("{machine}.module").into());
        }
    }
    Ok(plan)
}

/// The web server questions of "PHP Project from Existing Files"
/// (the reference IDE's five scenarios).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ExistingFilesServer {
    /// Source files are in a local directory, no web server is configured yet.
    #[default]
    None,
    /// A local web server serves the project folder itself (document root).
    LocalInPlace { url: String },
    /// A local web server; files are copied to its document root `folder`.
    LocalCopy { folder: PathBuf, url: String },
    /// A remote web server whose files are reachable through a mounted
    /// drive or network share at `folder`.
    Mounted { folder: PathBuf, url: String },
    /// A remote web server reached through SFTP (`sftp: true`) or FTP.
    Remote {
        sftp: bool,
        host: String,
        port: u16,
        user: String,
        root_path: String,
        url: String,
    },
}

impl ExistingFilesServer {
    pub const LABELS: [&'static str; 5] = [
        "No web server is configured yet",
        "Web server is installed locally, sources are under its document root",
        "Web server is installed locally, sources are elsewhere locally",
        "Web server is on a remote host, files are on a mounted drive or share",
        "Web server is on a remote host, files are reachable via FTP/SFTP",
    ];

    pub fn index(&self) -> usize {
        match self {
            ExistingFilesServer::None => 0,
            ExistingFilesServer::LocalInPlace { .. } => 1,
            ExistingFilesServer::LocalCopy { .. } => 2,
            ExistingFilesServer::Mounted { .. } => 3,
            ExistingFilesServer::Remote { .. } => 4,
        }
    }

    /// The scenario at `index` of [`Self::LABELS`] with empty fields.
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => ExistingFilesServer::LocalInPlace {
                url: "http://localhost/".into(),
            },
            2 => ExistingFilesServer::LocalCopy {
                folder: PathBuf::new(),
                url: "http://localhost/".into(),
            },
            3 => ExistingFilesServer::Mounted {
                folder: PathBuf::new(),
                url: "http://".into(),
            },
            4 => ExistingFilesServer::Remote {
                sftp: true,
                host: String::new(),
                port: 22,
                user: String::new(),
                root_path: "/var/www/html".into(),
                url: "http://".into(),
            },
            _ => ExistingFilesServer::None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            ExistingFilesServer::LocalCopy { folder, .. }
            | ExistingFilesServer::Mounted { folder, .. }
                if !folder.is_absolute() =>
            {
                Err("Choose the absolute folder the web server serves".into())
            }
            ExistingFilesServer::Remote { host, .. } if host.trim().is_empty() => {
                Err("Enter the remote host".into())
            }
            _ => Ok(()),
        }
    }
}

/// Validates the folder of "PHP Project from Existing Files".
pub fn existing_folder_problem(folder: &Path) -> Option<String> {
    if !folder.is_absolute() {
        return Some("Choose an absolute project folder".into());
    }
    if !folder.is_dir() {
        return Some(format!("{} is not a folder", folder.display()));
    }
    None
}

/// Writes the generated files under `root` (never replacing an existing file).
pub fn write_files(plan: &PhpProjectPlan, root: &Path) -> std::io::Result<()> {
    use std::io::Write;
    for generated in &plan.files {
        let path = root.join(&generated.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(generated.contents.as_bytes())?;
    }
    Ok(())
}

/// The Composer executable: `composer` on `PATH`, else `composer.phar` in
/// `dir`.
pub fn find_composer(dir: Option<&Path>) -> Option<PathBuf> {
    which::which("composer")
        .ok()
        .or_else(|| dir.map(|d| d.join("composer.phar")).filter(|p| p.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(name: &str) -> PhpProjectOptions {
        PhpProjectOptions {
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn generated_skeletons() {
        let root = Path::new("/tmp/x");
        let empty = plan(PhpProjectType::Empty, &options("demo"), root).unwrap();
        assert_eq!(empty.files[0].path, PathBuf::from("index.php"));
        assert!(empty.create_project.is_none());

        let package = plan(PhpProjectType::ComposerPackage, &options("My Shop"), root).unwrap();
        let composer: serde_json::Value = serde_json::from_str(&package.files[0].contents).unwrap();
        assert_eq!(composer["name"], "app/my-shop");
        assert_eq!(composer["autoload"]["psr-4"]["App\\"], "src/");
        assert_eq!(composer["autoload-dev"]["psr-4"]["App\\Tests\\"], "tests/");
        assert_eq!(composer["require"]["php"], ">=8.2");
        assert!(package.files[1].contents.contains("namespace App;"));

        let wp = plan(
            PhpProjectType::WordPressPlugin,
            &options("Shop Tools"),
            root,
        )
        .unwrap();
        assert_eq!(wp.files[0].path, PathBuf::from("shop-tools.php"));
        assert!(wp.files[0]
            .contents
            .contains("Plugin Name:       Shop Tools"));
        assert!(wp.files[0].contents.contains("function shop_tools_init()"));

        let drupal = plan(PhpProjectType::DrupalModule, &options("Shop Tools"), root).unwrap();
        assert_eq!(drupal.files[0].path, PathBuf::from("shop_tools.info.yml"));
        assert!(drupal.files[2]
            .contents
            .contains("namespace Drupal\\shop_tools\\Controller;"));

        let bad = PhpProjectOptions {
            package: "Not Valid".into(),
            ..options("x")
        };
        assert!(plan(PhpProjectType::ComposerPackage, &bad, root).is_err());
        assert!(plan(PhpProjectType::Empty, &options(" "), root).is_err());
    }

    #[test]
    fn create_project_command_lines() {
        let root = Path::new("/work/blog");
        let laravel = plan(PhpProjectType::Laravel, &options("blog"), root).unwrap();
        assert_eq!(
            laravel.create_project.unwrap(),
            [
                "create-project",
                "--no-interaction",
                "--ansi",
                "laravel/laravel",
                "/work/blog"
            ]
        );
        let custom = PhpProjectOptions {
            template: "slim/slim-skeleton".into(),
            template_version: "^4.0".into(),
            ..options("api")
        };
        let slim = plan(PhpProjectType::ComposerProject, &custom, root).unwrap();
        assert_eq!(slim.create_project.unwrap().last().unwrap(), "^4.0");
        assert_eq!(
            PhpProjectType::from_welcome_name("Symfony"),
            PhpProjectType::Symfony
        );
        assert_eq!(
            PhpProjectType::from_welcome_name("Empty PHP Project"),
            PhpProjectType::Empty
        );
        let bad = PhpProjectOptions {
            template: "nonsense".into(),
            ..options("x")
        };
        assert!(plan(PhpProjectType::ComposerProject, &bad, root).is_err());
    }

    #[test]
    fn existing_files_scenarios() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(existing_folder_problem(dir.path()), None);
        assert!(existing_folder_problem(&dir.path().join("missing")).is_some());
        let plan = plan(PhpProjectType::ExistingFiles, &options("x"), dir.path()).unwrap();
        assert!(plan.files.is_empty() && plan.create_project.is_none());
        for index in 0..ExistingFilesServer::LABELS.len() {
            assert_eq!(ExistingFilesServer::from_index(index).index(), index);
        }
        assert!(ExistingFilesServer::from_index(2).validate().is_err());
        assert!(ExistingFilesServer::from_index(4).validate().is_err());
        assert_eq!(ExistingFilesServer::from_index(1).validate(), Ok(()));
    }

    #[test]
    fn wordpress_and_web_project_types() {
        let root = Path::new("/tmp/x");
        let wp = plan(PhpProjectType::WordPress, &options("blog"), root).unwrap();
        assert!(wp.download_wordpress && wp.files.is_empty());
        assert_eq!(
            PhpProjectType::from_welcome_name("WordPress"),
            PhpProjectType::WordPress
        );
        for kind in [
            PhpProjectType::Html5,
            PhpProjectType::React,
            PhpProjectType::Vue,
            PhpProjectType::Angular,
        ] {
            let web = plan(kind, &options("My Site"), root).unwrap();
            assert!(
                web.files
                    .iter()
                    .any(|f| f.path == Path::new("package.json")),
                "{kind:?}"
            );
            assert!(!web.runs.is_empty(), "{kind:?}");
            assert!(web.open.is_some(), "{kind:?}");
        }
    }

    #[test]
    fn files_are_written_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let p = plan(PhpProjectType::ComposerPackage, &options("lib"), dir.path()).unwrap();
        write_files(&p, dir.path()).unwrap();
        assert!(dir.path().join("src/Example.php").is_file());
        assert!(write_files(&p, dir.path()).is_err());
    }

    /// `RUSTPHP_COMPOSER_TESTS=1`: a real `composer create-project` of a small
    /// package from Packagist (network).
    #[test]
    fn real_composer_create_project() {
        if std::env::var_os("RUSTPHP_COMPOSER_TESTS").is_none() {
            return;
        }
        let composer = find_composer(None).expect("composer on PATH");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("log");
        let options = PhpProjectOptions {
            template: "psr/log".into(),
            template_version: "^3.0".into(),
            ..options("log")
        };
        let plan = plan(PhpProjectType::ComposerProject, &options, &root).unwrap();
        let status = std::process::Command::new(composer)
            .args(plan.create_project.unwrap())
            .env("COMPOSER_HOME", dir.path().join("composer-home"))
            .current_dir(dir.path())
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let composer_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("composer.json")).unwrap())
                .unwrap();
        assert_eq!(composer_json["name"], "psr/log");
        assert!(root.join("src/LoggerInterface.php").is_file());
    }
}
