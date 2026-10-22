//! PHP project types of New Project and the Welcome screen: an empty PHP
//! project, a Composer package (what `composer init` writes), a project from a
//! Packagist template through `composer create-project` (Laravel, Symfony,
//! Slim, …), a WordPress plugin and a Drupal module skeleton.

use std::path::{Path, PathBuf};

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
    pub const ALL: [PhpProjectType; 7] = [
        PhpProjectType::Empty,
        PhpProjectType::ComposerPackage,
        PhpProjectType::ComposerProject,
        PhpProjectType::Laravel,
        PhpProjectType::Symfony,
        PhpProjectType::WordPressPlugin,
        PhpProjectType::DrupalModule,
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
        }
    }

    /// The type a Welcome-screen entry (`rustphp_core::identity::PHP_PROJECT_TYPES`) opens.
    pub fn from_welcome_name(name: &str) -> Self {
        match name {
            "Composer Project" => PhpProjectType::ComposerPackage,
            "Laravel" => PhpProjectType::Laravel,
            "Symfony" => PhpProjectType::Symfony,
            "WordPress" => PhpProjectType::WordPressPlugin,
            "Drupal" => PhpProjectType::DrupalModule,
            _ => PhpProjectType::Empty,
        }
    }

    /// The Packagist template `composer create-project` uses, if any.
    pub fn fixed_template(self) -> Option<&'static str> {
        match self {
            PhpProjectType::Laravel => Some("laravel/laravel"),
            PhpProjectType::Symfony => Some("symfony/skeleton"),
            _ => None,
        }
    }

    pub fn uses_create_project(self) -> bool {
        matches!(
            self,
            PhpProjectType::ComposerProject | PhpProjectType::Laravel | PhpProjectType::Symfony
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
    pub files: Vec<GeneratedFile>,
    /// Opened in the editor once the project is open.
    pub open: Option<PathBuf>,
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
        files: Vec::new(),
        open: None,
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
        PhpProjectType::ComposerProject | PhpProjectType::Laravel | PhpProjectType::Symfony => {
            let template = kind
                .fixed_template()
                .unwrap_or(options.template.trim())
                .to_string();
            if let Some(problem) = package_problem(&template) {
                return Err(problem);
            }
            plan.create_project = Some(create_project_args(
                &template,
                &options.template_version,
                root,
            ));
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
