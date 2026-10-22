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

/// Directories of the packages Composer installed (`vendor/composer/installed.json`,
/// Composer 1 array or Composer 2 `{"packages": [...]}` format).
pub fn installed_package_dirs(vendor_dir: &Path) -> Vec<(String, PathBuf)> {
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
    let mut out: Vec<(String, PathBuf)> = packages
        .into_iter()
        .flatten()
        .filter_map(|package| {
            let name = package["name"].as_str()?.to_string();
            let path = match package["install-path"].as_str() {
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
            Some((name, path))
        })
        .collect();
    out.sort();
    out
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
}
