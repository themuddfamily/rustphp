//! Read-only view of the parts of `composer.json` the project model uses:
//! `autoload` / `autoload-dev` (PSR-4, PSR-0, classmap, files), the vendor
//! directory, `include-path`, required `ext-*` extensions and the packages
//! installed under `vendor/`. Composer itself (running it, editing the file)
//! lives elsewhere; this module never writes.

use std::path::{Path, PathBuf};

/// One PSR-4 / PSR-0 mapping: a namespace prefix and a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoloadRoot {
    /// Namespace prefix without the trailing `\` (`App`, `App\Tests`, `` for the global namespace).
    pub prefix: String,
    /// Absolute directory.
    pub path: PathBuf,
    /// From `autoload-dev` (test code).
    pub dev: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerAutoload {
    pub psr4: Vec<AutoloadRoot>,
    pub psr0: Vec<AutoloadRoot>,
    pub classmap: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    /// `config.vendor-dir`, `vendor` by default (absolute).
    pub vendor_dir: PathBuf,
    /// Legacy `include-path` entries (absolute).
    pub include_path: Vec<PathBuf>,
    /// `ext-*` names from `require` and `require-dev` (`mbstring`, `intl`).
    pub required_extensions: Vec<String>,
}

fn normalize_prefix(prefix: &str) -> String {
    prefix.trim().trim_matches('\\').to_string()
}

fn join(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative
        .split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != ".")
    {
        path.push(part);
    }
    path
}

fn dirs_of(value: &serde_json::Value) -> Vec<&str> {
    match value {
        serde_json::Value::String(s) => vec![s.as_str()],
        serde_json::Value::Array(items) => items.iter().filter_map(|v| v.as_str()).collect(),
        _ => Vec::new(),
    }
}

impl ComposerAutoload {
    /// Parses `composer.json` text; paths resolve against `root`.
    pub fn parse(root: &Path, text: &str) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        Self::from_json(root, &json)
    }

    /// [`Self::parse`] for an already parsed object (a `composer.json`, or a
    /// package entry of `vendor/composer/installed.json`).
    pub fn from_json(root: &Path, json: &serde_json::Value) -> Option<Self> {
        if !json.is_object() {
            return None;
        }
        let mut out = ComposerAutoload {
            vendor_dir: join(
                root,
                json["config"]["vendor-dir"].as_str().unwrap_or("vendor"),
            ),
            ..Default::default()
        };
        for (section, dev) in [("autoload", false), ("autoload-dev", true)] {
            let autoload = &json[section];
            for (key, target) in [("psr-4", &mut out.psr4), ("psr-0", &mut out.psr0)] {
                if let Some(map) = autoload[key].as_object() {
                    for (prefix, dirs) in map {
                        for dir in dirs_of(dirs) {
                            target.push(AutoloadRoot {
                                prefix: normalize_prefix(prefix),
                                path: join(root, dir),
                                dev,
                            });
                        }
                    }
                }
            }
            out.classmap.extend(
                dirs_of(&autoload["classmap"])
                    .into_iter()
                    .map(|d| join(root, d)),
            );
            out.files.extend(
                dirs_of(&autoload["files"])
                    .into_iter()
                    .map(|d| join(root, d)),
            );
        }
        out.include_path = dirs_of(&json["include-path"])
            .into_iter()
            .map(|d| join(root, d))
            .collect();
        for section in ["require", "require-dev"] {
            if let Some(map) = json[section].as_object() {
                for name in map.keys() {
                    if let Some(ext) = name.strip_prefix("ext-") {
                        let ext = ext.to_ascii_lowercase();
                        if !out.required_extensions.contains(&ext) {
                            out.required_extensions.push(ext);
                        }
                    }
                }
            }
        }
        for roots in [&mut out.psr4, &mut out.psr0] {
            roots.sort_by(|a, b| (a.dev, &a.prefix, &a.path).cmp(&(b.dev, &b.prefix, &b.path)));
        }
        out.required_extensions.sort();
        Some(out)
    }

    /// Reads `<root>/composer.json`.
    pub fn load(root: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(root.join("composer.json")).ok()?;
        Self::parse(root, &text)
    }
}

/// A package Composer installed, from `vendor/composer/installed.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    /// `vendor/name`.
    pub name: String,
    /// `version` as Composer recorded it (`v11.3.1`, `dev-main`).
    pub version: Option<String>,
    /// Absolute install directory.
    pub dir: PathBuf,
    /// The package's own `autoload` / `autoload-dev`, resolved against `dir`
    /// (`installed.json` copies them; the package's `composer.json` otherwise).
    pub autoload: ComposerAutoload,
}

/// Packages Composer installed (`vendor/composer/installed.json`, Composer 1
/// array or Composer 2 `{"packages": [...]}` format), sorted by name.
pub fn installed_packages(vendor_dir: &Path) -> Vec<InstalledPackage> {
    let Ok(text) = std::fs::read_to_string(vendor_dir.join("composer").join("installed.json"))
    else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let packages = json
        .get("packages")
        .and_then(|p| p.as_array())
        .or_else(|| json.as_array());
    let mut out: Vec<InstalledPackage> = packages
        .into_iter()
        .flatten()
        .filter_map(|package| {
            let name = package["name"].as_str()?.to_string();
            let dir = match package["install-path"].as_str() {
                // Relative to vendor/composer.
                Some(install) => {
                    let mut path = vendor_dir.join("composer");
                    for part in install.split(['/', '\\']).filter(|p| !p.is_empty()) {
                        if part == ".." {
                            path.pop();
                        } else if part != "." {
                            path.push(part);
                        }
                    }
                    path
                }
                None => join(vendor_dir, &name),
            };
            let autoload =
                if package.get("autoload").is_some() || package.get("autoload-dev").is_some() {
                    ComposerAutoload::from_json(&dir, package)
                } else {
                    ComposerAutoload::load(&dir)
                }
                .unwrap_or_default();
            Some(InstalledPackage {
                name,
                version: package["version"].as_str().map(str::to_owned),
                dir,
                autoload,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Directories of the packages Composer installed, as `(name, dir)`.
pub fn installed_package_dirs(vendor_dir: &Path) -> Vec<(String, PathBuf)> {
    installed_packages(vendor_dir)
        .into_iter()
        .map(|package| (package.name, package.dir))
        .collect()
}

/// The maps Composer generated in `vendor/composer/autoload_*.php`: the
/// authoritative result of `composer dump-autoload` (including an optimized
/// class map), read without running PHP.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeneratedAutoload {
    /// `autoload_psr4.php`: namespace prefix (without the trailing `\`) → dirs.
    pub psr4: Vec<(String, Vec<PathBuf>)>,
    /// `autoload_namespaces.php` (PSR-0).
    pub psr0: Vec<(String, Vec<PathBuf>)>,
    /// `autoload_classmap.php`: fully qualified class → file.
    pub classmap: Vec<(String, PathBuf)>,
    /// `autoload_files.php`.
    pub files: Vec<PathBuf>,
}

impl GeneratedAutoload {
    /// Reads the generated maps of `vendor_dir`; missing files are empty.
    pub fn load(vendor_dir: &Path) -> Self {
        let read = |name: &str| {
            std::fs::read_to_string(vendor_dir.join("composer").join(name))
                .ok()
                .and_then(|text| generated_php::evaluate(&text, vendor_dir))
        };
        let dirs = |value: generated_php::Value| -> Vec<(String, Vec<PathBuf>)> {
            value
                .entries()
                .into_iter()
                .filter_map(|(key, value)| Some((normalize_prefix(&key?), value.paths())))
                .collect()
        };
        let mut out = GeneratedAutoload::default();
        if let Some(value) = read("autoload_psr4.php") {
            out.psr4 = dirs(value);
        }
        if let Some(value) = read("autoload_namespaces.php") {
            out.psr0 = dirs(value);
        }
        if let Some(value) = read("autoload_classmap.php") {
            out.classmap = value
                .entries()
                .into_iter()
                .filter_map(|(key, value)| Some((key?, value.paths().into_iter().next()?)))
                .collect();
        }
        if let Some(value) = read("autoload_files.php") {
            out.files = value
                .entries()
                .into_iter()
                .flat_map(|(_, value)| value.paths())
                .collect();
        }
        out
    }
    pub fn is_empty(&self) -> bool {
        self.psr4.is_empty()
            && self.psr0.is_empty()
            && self.classmap.is_empty()
            && self.files.is_empty()
    }
}

/// Evaluates the restricted PHP Composer writes into `autoload_*.php`:
/// `return array(<string> => <path>|array(<path>, …), …);` where a path is a
/// concatenation of string literals, `$vendorDir`, `$baseDir` and `__DIR__`.
mod generated_php {
    use rustphp_syntax::php::{tokenize, PhpTokenKind as K};
    use std::path::{Path, PathBuf};

    #[derive(Clone, Debug)]
    pub enum Value {
        Str(String),
        Array(Vec<(Option<String>, Value)>),
    }
    impl Value {
        pub fn entries(self) -> Vec<(Option<String>, Value)> {
            match self {
                Value::Array(entries) => entries,
                Value::Str(_) => Vec::new(),
            }
        }
        pub fn paths(self) -> Vec<PathBuf> {
            match self {
                Value::Str(path) => vec![PathBuf::from(path)],
                Value::Array(entries) => entries
                    .into_iter()
                    .filter_map(|(_, value)| match value {
                        Value::Str(path) => Some(PathBuf::from(path)),
                        Value::Array(_) => None,
                    })
                    .collect(),
            }
        }
    }

    /// Unescapes a single- or double-quoted literal (no interpolation).
    fn literal(text: &str) -> Option<String> {
        let quote = text.chars().next()?;
        let body = text.get(1..text.len().checked_sub(1)?)?;
        let mut out = String::with_capacity(body.len());
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match (quote, chars.next()) {
                (_, Some('\\')) => out.push('\\'),
                ('\'', Some('\'')) => out.push('\''),
                ('"', Some(next @ ('"' | '$'))) => out.push(next),
                ('"', Some('n')) => out.push('\n'),
                ('"', Some('t')) => out.push('\t'),
                (_, Some(next)) => {
                    out.push('\\');
                    out.push(next);
                }
                (_, None) => out.push('\\'),
            }
        }
        Some(out)
    }

    pub fn evaluate(src: &str, vendor_dir: &Path) -> Option<Value> {
        let (tokens, _) = tokenize(src);
        let tokens: Vec<_> = tokens
            .into_iter()
            .filter(|t| !t.kind.is_trivia() && t.kind != K::OpenTag)
            .collect();
        let vendor = vendor_dir.to_string_lossy().replace('\\', "/");
        let base = vendor_dir
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let composer = format!("{vendor}/composer");
        let start = tokens.iter().position(|t| t.kind == K::Return)? + 1;
        let mut parser = Parser {
            src,
            tokens: &tokens,
            at: start,
            vendor: &vendor,
            base: &base,
            dir: &composer,
        };
        parser.value(0)
    }

    struct Parser<'a> {
        src: &'a str,
        tokens: &'a [rustphp_syntax::php::PhpToken],
        at: usize,
        vendor: &'a str,
        base: &'a str,
        dir: &'a str,
    }
    impl Parser<'_> {
        fn peek(&self) -> Option<K> {
            self.tokens.get(self.at).map(|t| t.kind)
        }
        fn text(&self) -> &str {
            self.tokens[self.at].text(self.src)
        }
        fn eat(&mut self, kind: K) -> bool {
            let ok = self.peek() == Some(kind);
            if ok {
                self.at += 1;
            }
            ok
        }
        fn value(&mut self, depth: usize) -> Option<Value> {
            if depth > 8 {
                return None;
            }
            match self.peek()? {
                K::Array => {
                    self.at += 1;
                    if !self.eat(K::LParen) {
                        return None;
                    }
                    self.array(K::RParen, depth)
                }
                K::LBracket => {
                    self.at += 1;
                    self.array(K::RBracket, depth)
                }
                _ => self.concat().map(Value::Str),
            }
        }
        fn array(&mut self, close: K, depth: usize) -> Option<Value> {
            let mut entries = Vec::new();
            loop {
                if self.eat(close) {
                    return Some(Value::Array(entries));
                }
                let first = self.value(depth + 1)?;
                let entry = if self.eat(K::DoubleArrow) {
                    let Value::Str(key) = first else { return None };
                    (Some(key), self.value(depth + 1)?)
                } else {
                    (None, first)
                };
                entries.push(entry);
                if !self.eat(K::Comma) && self.peek() != Some(close) {
                    return None;
                }
            }
        }
        fn concat(&mut self) -> Option<String> {
            let mut out = self.atom()?;
            while self.eat(K::Dot) {
                out.push_str(&self.atom()?);
            }
            Some(out)
        }
        fn atom(&mut self) -> Option<String> {
            let value = match self.peek()? {
                K::ConstantEncapsedString => literal(self.text())?,
                K::Variable => match self.text() {
                    "$vendorDir" => self.vendor.to_owned(),
                    "$baseDir" => self.base.to_owned(),
                    _ => return None,
                },
                K::Dir => self.dir.to_owned(),
                _ => return None,
            };
            self.at += 1;
            Some(value)
        }
    }
}

/// Where an autoload rule (and so an indexed source root) comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AutoloadOrigin {
    /// The project's own `composer.json`.
    Project,
    /// An installed package (`vendor/name`).
    Package(String),
}

/// The project's autoload rules together with those of every installed
/// package and Composer's generated maps: what the index needs to know which
/// directories hold which namespaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectAutoload {
    pub project: ComposerAutoload,
    pub packages: Vec<InstalledPackage>,
    pub generated: GeneratedAutoload,
}

impl ProjectAutoload {
    /// Reads `<root>/composer.json`, `vendor/composer/installed.json` and the
    /// generated `autoload_*.php`. None without a `composer.json`.
    pub fn load(root: &Path) -> Option<Self> {
        let project = ComposerAutoload::load(root)?;
        let packages = installed_packages(&project.vendor_dir);
        let generated = GeneratedAutoload::load(&project.vendor_dir);
        Some(ProjectAutoload {
            project,
            packages,
            generated,
        })
    }

    /// Every autoload source, project first, then packages by name.
    pub fn sources(&self) -> impl Iterator<Item = (AutoloadOrigin, &ComposerAutoload)> {
        std::iter::once((AutoloadOrigin::Project, &self.project)).chain(self.packages.iter().map(
            |package| {
                (
                    AutoloadOrigin::Package(package.name.clone()),
                    &package.autoload,
                )
            },
        ))
    }

    /// The package owning `path`, if it lies inside an installed package.
    pub fn package_of(&self, path: &Path) -> Option<&InstalledPackage> {
        self.packages
            .iter()
            .filter(|package| path.starts_with(&package.dir))
            .max_by_key(|package| package.dir.components().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoload_sections_are_read() {
        let root = Path::new("/p");
        let text = r#"{
            "require": {"php": "^8.2", "ext-mbstring": "*", "ext-Intl": "*", "laravel/framework": "^11"},
            "require-dev": {"ext-xdebug": "*"},
            "autoload": {
                "psr-4": {"App\\": "app/", "Database\\Factories\\": ["database/factories/", "lib/factories"], "": "src"},
                "psr-0": {"Legacy_": "legacy/"},
                "classmap": ["database/seeds"],
                "files": "helpers.php"
            },
            "autoload-dev": {"psr-4": {"Tests\\": "tests/"}},
            "config": {"vendor-dir": "libs/vendor"},
            "include-path": ["lib/"]
        }"#;
        let autoload = ComposerAutoload::parse(root, text).unwrap();
        let psr4: Vec<_> = autoload
            .psr4
            .iter()
            .map(|r| {
                (
                    r.prefix.as_str(),
                    r.path.to_string_lossy().into_owned(),
                    r.dev,
                )
            })
            .collect();
        assert_eq!(
            psr4,
            [
                ("", "/p/src".to_string(), false),
                ("App", "/p/app".to_string(), false),
                (
                    "Database\\Factories",
                    "/p/database/factories".to_string(),
                    false
                ),
                ("Database\\Factories", "/p/lib/factories".to_string(), false),
                ("Tests", "/p/tests".to_string(), true),
            ]
        );
        assert_eq!(autoload.psr0[0].prefix, "Legacy_");
        assert_eq!(autoload.classmap, [PathBuf::from("/p/database/seeds")]);
        assert_eq!(autoload.files, [PathBuf::from("/p/helpers.php")]);
        assert_eq!(autoload.vendor_dir, PathBuf::from("/p/libs/vendor"));
        assert_eq!(autoload.include_path, [PathBuf::from("/p/lib")]);
        assert_eq!(autoload.required_extensions, ["intl", "mbstring", "xdebug"]);
        assert!(ComposerAutoload::parse(root, "[1]").is_none());
        assert_eq!(
            ComposerAutoload::parse(root, "{}").unwrap().vendor_dir,
            PathBuf::from("/p/vendor")
        );
    }

    #[test]
    fn installed_packages_in_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        let vendor = dir.path().join("vendor");
        std::fs::create_dir_all(vendor.join("composer")).unwrap();
        std::fs::write(
            vendor.join("composer/installed.json"),
            r#"{"packages":[{"name":"psr/log","install-path":"../psr/log"},{"name":"a/b"}]}"#,
        )
        .unwrap();
        assert_eq!(
            installed_package_dirs(&vendor),
            [
                ("a/b".to_string(), vendor.join("a/b")),
                ("psr/log".to_string(), vendor.join("psr/log")),
            ]
        );
        std::fs::write(
            vendor.join("composer/installed.json"),
            r#"[{"name":"x/y"}]"#,
        )
        .unwrap();
        assert_eq!(
            installed_package_dirs(&vendor),
            [("x/y".to_string(), vendor.join("x/y"))]
        );
    }

    #[test]
    fn installed_package_autoload_and_generated_maps_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"app/"}}}"#,
        )
        .unwrap();
        let composer = root.join("vendor/composer");
        std::fs::create_dir_all(&composer).unwrap();
        std::fs::create_dir_all(root.join("vendor/b/own")).unwrap();
        std::fs::write(
            root.join("vendor/b/own/composer.json"),
            r#"{"autoload":{"classmap":["lib/"]}}"#,
        )
        .unwrap();
        std::fs::write(
            composer.join("installed.json"),
            r#"{"packages":[
                {"name":"psr/log","version":"3.0.2","install-path":"../psr/log",
                 "autoload":{"psr-4":{"Psr\\Log\\":"src"}}},
                {"name":"b/own","install-path":"../b/own"}
            ]}"#,
        )
        .unwrap();
        std::fs::write(
            composer.join("autoload_psr4.php"),
            "<?php\n\n// autoload_psr4.php @generated by Composer\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n    'Psr\\\\Log\\\\' => array($vendorDir . '/psr/log/src'),\n    'App\\\\' => array($baseDir . '/app'),\n);\n",
        )
        .unwrap();
        std::fs::write(
            composer.join("autoload_classmap.php"),
            "<?php\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\nreturn array(\n    'Composer\\\\InstalledVersions' => $vendorDir . '/composer/InstalledVersions.php',\n    'It\\'s' => __DIR__ . '/x.php',\n);\n",
        )
        .unwrap();
        std::fs::write(
            composer.join("autoload_files.php"),
            "<?php\n$vendorDir = dirname(__DIR__);\nreturn array('0e6d' => $vendorDir . '/symfony/polyfill-mbstring/bootstrap.php');\n",
        )
        .unwrap();
        let autoload = ProjectAutoload::load(root).unwrap();
        let names: Vec<_> = autoload.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["b/own", "psr/log"]);
        let log = &autoload.packages[1];
        assert_eq!(log.version.as_deref(), Some("3.0.2"));
        assert_eq!(log.autoload.psr4[0].prefix, "Psr\\Log");
        assert_eq!(log.autoload.psr4[0].path, root.join("vendor/psr/log/src"));
        // Without an autoload entry, the package's own composer.json is read.
        assert_eq!(
            autoload.packages[0].autoload.classmap,
            [root.join("vendor/b/own/lib")]
        );
        let vendor = root.join("vendor").to_string_lossy().into_owned();
        let generated = &autoload.generated;
        assert_eq!(
            generated.psr4,
            [
                (
                    "Psr\\Log".to_string(),
                    vec![PathBuf::from(format!("{vendor}/psr/log/src"))]
                ),
                (
                    "App".to_string(),
                    vec![PathBuf::from(format!("{}/app", root.display()))]
                ),
            ]
        );
        assert_eq!(generated.classmap[0].0, "Composer\\InstalledVersions");
        assert_eq!(generated.classmap[1].0, "It's");
        assert_eq!(
            generated.classmap[1].1,
            PathBuf::from(format!("{vendor}/composer/x.php"))
        );
        assert_eq!(generated.files.len(), 1);
        assert_eq!(
            autoload
                .package_of(&root.join("vendor/psr/log/src/Logger.php"))
                .map(|p| p.name.as_str()),
            Some("psr/log")
        );
        let origins: Vec<_> = autoload.sources().map(|(origin, _)| origin).collect();
        assert_eq!(origins[0], AutoloadOrigin::Project);
        assert_eq!(origins.len(), 3);
    }
}
