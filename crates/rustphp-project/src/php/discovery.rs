//! Local PHP interpreter discovery (Settings › PHP › CLI Interpreter › "…").
//!
//! Discovery only looks at file names; nothing is executed. Locations are
//! data, so the Windows (XAMPP, WAMP, Laragon, …) and macOS (Homebrew, Herd,
//! MAMP) layouts are tested from any host through [`FileSystem`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The host conventions a discovery run follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    Linux,
    MacOs,
    Windows,
}

impl HostOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
    fn separator(self) -> char {
        if self == Self::Windows {
            '\\'
        } else {
            '/'
        }
    }
    fn exe(self) -> &'static str {
        if self == Self::Windows {
            "php.exe"
        } else {
            "php"
        }
    }
}

/// The read-only file system view discovery needs.
pub trait FileSystem {
    fn is_file(&self, path: &Path) -> bool;
    /// Entry names of a directory (empty when it is missing).
    fn list_dir(&self, path: &Path) -> Vec<String>;
    /// The resolved path used to drop duplicates (`/usr/bin/php` → `php8.4`).
    fn canonical(&self, path: &Path) -> PathBuf {
        path.to_path_buf()
    }
}

/// The real file system.
pub struct RealFileSystem;

impl FileSystem for RealFileSystem {
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn list_dir(&self, path: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .take(4096)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
    fn canonical(&self, path: &Path) -> PathBuf {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }
}

/// An in-memory file system for tests: a set of file paths.
#[derive(Default)]
pub struct FakeFileSystem {
    files: BTreeSet<String>,
    links: BTreeMap<String, String>,
    separator: char,
}

impl FakeFileSystem {
    pub fn new(os: HostOs) -> Self {
        Self {
            separator: os.separator(),
            ..Default::default()
        }
    }
    pub fn file(mut self, path: &str) -> Self {
        self.files.insert(path.to_string());
        self
    }
    /// `link` is a file resolving to `target`.
    pub fn link(mut self, link: &str, target: &str) -> Self {
        self.files.insert(link.to_string());
        self.files.insert(target.to_string());
        self.links.insert(link.to_string(), target.to_string());
        self
    }
}

impl FileSystem for FakeFileSystem {
    fn is_file(&self, path: &Path) -> bool {
        self.files.contains(&*path.to_string_lossy())
    }
    fn list_dir(&self, path: &Path) -> Vec<String> {
        let dir = path.to_string_lossy();
        let prefix = format!("{}{}", dir.trim_end_matches(self.separator), self.separator);
        let names: BTreeSet<String> = self
            .files
            .iter()
            .filter_map(|file| file.strip_prefix(&prefix))
            .filter_map(|rest| rest.split(self.separator).next())
            .map(str::to_string)
            .collect();
        names.into_iter().collect()
    }
    fn canonical(&self, path: &Path) -> PathBuf {
        let text = path.to_string_lossy();
        PathBuf::from(self.links.get(&*text).cloned().unwrap_or(text.into_owned()))
    }
}

/// Environment inputs of a discovery run.
#[derive(Clone, Debug)]
pub struct DiscoveryContext {
    pub os: HostOs,
    pub home: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

impl DiscoveryContext {
    pub fn current() -> Self {
        Self {
            os: HostOs::current(),
            home: dirs::home_dir(),
            env: std::env::vars().collect(),
        }
    }
    fn var(&self, key: &str) -> Option<&str> {
        self.env
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
    fn join(&self, base: &str, parts: &[&str]) -> String {
        let sep = self.os.separator();
        let mut out = base.trim_end_matches(['/', '\\']).to_string();
        for part in parts {
            out.push(sep);
            out.push_str(part);
        }
        out
    }
    fn home(&self) -> Option<String> {
        self.home
            .as_ref()
            .map(|home| home.to_string_lossy().into_owned())
            .or_else(|| {
                self.var(if self.os == HostOs::Windows {
                    "USERPROFILE"
                } else {
                    "HOME"
                })
                .map(str::to_string)
            })
    }
}

/// A PHP binary found on disk, before probing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPhp {
    pub path: PathBuf,
    /// Where it was found: `PATH`, `system`, `Homebrew`, `phpenv`, `XAMPP`, …
    pub origin: String,
}

/// `php`, `php8.4`, `php84`, `php-8.4` (`php-cgi`, `phpize`, `php-config`
/// are not interpreters).
fn is_php_binary_name(name: &str, os: HostOs) -> bool {
    let name = if os == HostOs::Windows {
        match name
            .strip_suffix(".exe")
            .or_else(|| name.strip_suffix(".EXE"))
        {
            Some(stem) => stem,
            None => return false,
        }
    } else {
        name
    };
    let Some(rest) = name.strip_prefix("php") else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    rest.chars().all(|c| c.is_ascii_digit() || c == '.')
        && (rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Every local PHP candidate on this machine.
pub fn discover_local() -> Vec<DiscoveredPhp> {
    discover_with(&RealFileSystem, &DiscoveryContext::current())
}

/// Pure discovery against an explicit file system and environment.
pub fn discover_with(fs: &dyn FileSystem, ctx: &DiscoveryContext) -> Vec<DiscoveredPhp> {
    let mut out: Vec<DiscoveredPhp> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut push = |path: String, origin: &str| {
        let path = PathBuf::from(path);
        if fs.is_file(&path) && seen.insert(fs.canonical(&path)) {
            out.push(DiscoveredPhp {
                path,
                origin: origin.to_string(),
            });
        }
    };
    let exe = ctx.os.exe();
    // PATH first: it is what a terminal would run.
    if let Some(path) = ctx.var("PATH").or_else(|| ctx.var("Path")) {
        let separator = if ctx.os == HostOs::Windows { ';' } else { ':' };
        for dir in path.split(separator).filter(|d| !d.is_empty()) {
            push(ctx.join(dir, &[exe]), "PATH");
        }
    }
    // Versioned names in a directory (`php8.3`, `php84`): every name matching.
    let versioned = |dir: &str| -> Vec<String> {
        fs.list_dir(Path::new(dir))
            .into_iter()
            .filter(|name| is_php_binary_name(name, ctx.os))
            .map(|name| ctx.join(dir, &[&name]))
            .collect()
    };
    // `<root>/<version>/<sub…>/php` for every version directory under `root`.
    let per_version = |root: &str, filter: &dyn Fn(&str) -> bool, sub: &[&str]| -> Vec<String> {
        fs.list_dir(Path::new(root))
            .into_iter()
            .filter(|name| filter(name))
            .map(|name| {
                let mut parts = vec![name.as_str()];
                parts.extend_from_slice(sub);
                ctx.join(root, &parts)
            })
            .collect()
    };
    let any = |_: &str| true;
    let php_prefixed = |name: &str| name.to_ascii_lowercase().starts_with("php");
    let home = ctx.home();
    if ctx.os == HostOs::Windows {
        let drive = ctx.var("SystemDrive").unwrap_or("C:").to_string();
        let root = |parts: &[&str]| ctx.join(&drive, parts);
        push(root(&["xampp", "php", "php.exe"]), "XAMPP");
        for wamp in ["wamp64", "wamp"] {
            for path in per_version(&root(&[wamp, "bin", "php"]), &php_prefixed, &["php.exe"]) {
                push(path, "WAMP");
            }
        }
        for path in per_version(
            &root(&["laragon", "bin", "php"]),
            &php_prefixed,
            &["php.exe"],
        ) {
            push(path, "Laragon");
        }
        for path in per_version(&root(&["MAMP", "bin", "php"]), &php_prefixed, &["php.exe"]) {
            push(path, "MAMP");
        }
        if let Some(home) = &home {
            for path in per_version(
                &ctx.join(home, &[".config", "herd", "bin"]),
                &php_prefixed,
                &["php.exe"],
            ) {
                push(path, "Herd");
            }
            let scoop = ctx
                .var("SCOOP")
                .map(str::to_string)
                .unwrap_or_else(|| ctx.join(home, &["scoop"]));
            for path in per_version(
                &ctx.join(&scoop, &["apps"]),
                &php_prefixed,
                &["current", "php.exe"],
            ) {
                push(path, "Scoop");
            }
        }
        let tools = ctx
            .var("ChocolateyToolsLocation")
            .map(str::to_string)
            .unwrap_or_else(|| root(&["tools"]));
        for path in per_version(&tools, &php_prefixed, &["php.exe"]) {
            push(path, "Chocolatey");
        }
        // `C:\php`, `C:\php8.3`, `C:\php-8.2.12` (windows.php.net zips).
        for path in per_version(&drive, &php_prefixed, &["php.exe"]) {
            push(path, "system");
        }
        for program_files in [ctx.var("ProgramFiles"), ctx.var("ProgramFiles(x86)")]
            .into_iter()
            .flatten()
        {
            push(ctx.join(program_files, &["PHP", "php.exe"]), "system");
            for path in per_version(&ctx.join(program_files, &["PHP"]), &any, &["php.exe"]) {
                push(path, "system");
            }
        }
        return out;
    }
    for dir in ["/usr/bin", "/usr/local/bin", "/bin", "/opt/homebrew/bin"] {
        let origin = if dir.contains("homebrew") {
            "Homebrew"
        } else {
            "system"
        };
        for path in versioned(dir) {
            push(path, origin);
        }
    }
    // Homebrew `php`, `php@8.2` kegs (Apple silicon, Intel, Linuxbrew).
    for prefix in ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"] {
        for path in per_version(&format!("{prefix}/opt"), &php_prefixed, &["bin", "php"]) {
            push(path, "Homebrew");
        }
    }
    // Remi SCL (`/opt/remi/php83/root/usr/bin/php`).
    for path in per_version("/opt/remi", &php_prefixed, &["root", "usr", "bin", "php"]) {
        push(path, "Remi");
    }
    if let Some(home) = &home {
        let managed: [(&str, &str, &[&str], &[&str]); 4] = [
            ("phpenv", "PHPENV_ROOT", &[".phpenv"], &["versions"]),
            ("phpbrew", "PHPBREW_ROOT", &[".phpbrew"], &["php"]),
            ("asdf", "ASDF_DATA_DIR", &[".asdf"], &["installs", "php"]),
            (
                "mise",
                "MISE_DATA_DIR",
                &[".local", "share", "mise"],
                &["installs", "php"],
            ),
        ];
        for (origin, variable, default_root, versions) in managed {
            let root = ctx
                .var(variable)
                .map(str::to_string)
                .unwrap_or_else(|| ctx.join(home, default_root));
            for path in per_version(&ctx.join(&root, versions), &any, &["bin", "php"]) {
                push(path, origin);
            }
        }
        if ctx.os == HostOs::MacOs {
            // Laravel Herd ships `php`, `php83`, … shims; Valet uses Homebrew.
            for path in
                versioned(&ctx.join(home, &["Library", "Application Support", "Herd", "bin"]))
            {
                push(path, "Herd");
            }
            for path in versioned(&ctx.join(home, &[".config", "herd-lite", "bin"])) {
                push(path, "Herd");
            }
        }
    }
    if ctx.os == HostOs::MacOs {
        for path in per_version("/Applications/MAMP/bin/php", &php_prefixed, &["bin", "php"]) {
            push(path, "MAMP");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(os: HostOs, home: &str, env: &[(&str, &str)]) -> DiscoveryContext {
        DiscoveryContext {
            os,
            home: Some(PathBuf::from(home)),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn found(fs: &FakeFileSystem, ctx: &DiscoveryContext) -> Vec<(String, String)> {
        discover_with(fs, ctx)
            .into_iter()
            .map(|d| (d.path.to_string_lossy().into_owned(), d.origin))
            .collect()
    }

    #[test]
    fn linux_path_versioned_names_and_version_managers() {
        let fs = FakeFileSystem::new(HostOs::Linux)
            .link("/usr/bin/php", "/usr/bin/php8.4")
            .file("/usr/bin/php8.3")
            .file("/usr/bin/php-config")
            .file("/usr/bin/phpize")
            .file("/usr/bin/php-cgi8.3")
            .file("/usr/local/bin/php")
            .file("/home/u/.phpenv/versions/8.1.2/bin/php")
            .file("/home/u/.phpbrew/php/php-7.4.33/bin/php")
            .file("/home/u/.asdf/installs/php/8.2.0/bin/php")
            .file("/data/mise/installs/php/8.3.1/bin/php")
            .file("/home/linuxbrew/.linuxbrew/opt/php@8.2/bin/php")
            .file("/opt/remi/php83/root/usr/bin/php");
        let ctx = ctx(
            HostOs::Linux,
            "/home/u",
            &[
                ("PATH", "/usr/bin:/nowhere"),
                ("MISE_DATA_DIR", "/data/mise"),
            ],
        );
        assert_eq!(
            found(&fs, &ctx),
            [
                ("/usr/bin/php", "PATH"),
                ("/usr/bin/php8.3", "system"),
                ("/usr/local/bin/php", "system"),
                ("/home/linuxbrew/.linuxbrew/opt/php@8.2/bin/php", "Homebrew"),
                ("/opt/remi/php83/root/usr/bin/php", "Remi"),
                ("/home/u/.phpenv/versions/8.1.2/bin/php", "phpenv"),
                ("/home/u/.phpbrew/php/php-7.4.33/bin/php", "phpbrew"),
                ("/home/u/.asdf/installs/php/8.2.0/bin/php", "asdf"),
                ("/data/mise/installs/php/8.3.1/bin/php", "mise"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn macos_homebrew_kegs_herd_and_mamp() {
        let fs = FakeFileSystem::new(HostOs::MacOs)
            .file("/opt/homebrew/bin/php")
            .file("/opt/homebrew/opt/php@8.2/bin/php")
            .file("/opt/homebrew/opt/php/bin/php")
            .file("/opt/homebrew/opt/postgresql/bin/php")
            .file("/Users/u/Library/Application Support/Herd/bin/php83")
            .file("/Applications/MAMP/bin/php/php8.2.0/bin/php");
        let ctx = ctx(HostOs::MacOs, "/Users/u", &[("PATH", "/usr/bin")]);
        let paths: Vec<_> = found(&fs, &ctx);
        assert_eq!(
            paths,
            [
                ("/opt/homebrew/bin/php", "Homebrew"),
                ("/opt/homebrew/opt/php/bin/php", "Homebrew"),
                ("/opt/homebrew/opt/php@8.2/bin/php", "Homebrew"),
                (
                    "/Users/u/Library/Application Support/Herd/bin/php83",
                    "Herd"
                ),
                ("/Applications/MAMP/bin/php/php8.2.0/bin/php", "MAMP"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn windows_stacks_are_found_as_data() {
        let fs = FakeFileSystem::new(HostOs::Windows)
            .file(r"C:\tools\bin\php.exe")
            .file(r"C:\xampp\php\php.exe")
            .file(r"C:\wamp64\bin\php\php8.2.13\php.exe")
            .file(r"C:\laragon\bin\php\php-8.3.0-Win32-vs16-x64\php.exe")
            .file(r"C:\MAMP\bin\php\php8.1.0\php.exe")
            .file(r"C:\Users\u\.config\herd\bin\php84\php.exe")
            .file(r"C:\Users\u\scoop\apps\php82\current\php.exe")
            .file(r"C:\tools\php83\php.exe")
            .file(r"C:\php\php.exe")
            .file(r"C:\php-8.2.12\php.exe")
            .file(r"C:\Program Files\PHP\v8.3\php.exe");
        let ctx = ctx(
            HostOs::Windows,
            r"C:\Users\u",
            &[
                ("PATH", r"C:\Windows;C:\tools\bin"),
                ("ProgramFiles", r"C:\Program Files"),
            ],
        );
        let origins: Vec<(String, String)> = found(&fs, &ctx);
        let expected = [
            (r"C:\tools\bin\php.exe", "PATH"),
            (r"C:\xampp\php\php.exe", "XAMPP"),
            (r"C:\wamp64\bin\php\php8.2.13\php.exe", "WAMP"),
            (
                r"C:\laragon\bin\php\php-8.3.0-Win32-vs16-x64\php.exe",
                "Laragon",
            ),
            (r"C:\MAMP\bin\php\php8.1.0\php.exe", "MAMP"),
            (r"C:\Users\u\.config\herd\bin\php84\php.exe", "Herd"),
            (r"C:\Users\u\scoop\apps\php82\current\php.exe", "Scoop"),
            (r"C:\tools\php83\php.exe", "Chocolatey"),
            (r"C:\php\php.exe", "system"),
            (r"C:\php-8.2.12\php.exe", "system"),
            (r"C:\Program Files\PHP\v8.3\php.exe", "system"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(origins, expected);
    }

    #[test]
    fn binary_names() {
        for name in ["php", "php8.4", "php84", "php-8.3"] {
            assert!(is_php_binary_name(name, HostOs::Linux), "{name}");
        }
        for name in ["php-cgi", "phpize", "php-config", "phpunit", "php-fpm8.3"] {
            assert!(!is_php_binary_name(name, HostOs::Linux), "{name}");
        }
        assert!(is_php_binary_name("php.exe", HostOs::Windows));
        assert!(!is_php_binary_name("php", HostOs::Windows));
    }

    #[test]
    #[cfg(unix)]
    fn real_discovery_finds_the_installed_php() {
        if !Path::new("/usr/bin/php").is_file() {
            return;
        }
        let found = discover_local();
        assert!(
            found.iter().any(|d| d.path.starts_with("/usr/bin")),
            "{found:?}"
        );
    }
}
