//! PHP shared indexes: pre-scanned declarations for the bundled stubs (per
//! PHP version) and for Composer packages by `name@version`, keyed by file
//! content hash ([`crate::ContentHash`], as the Python shared bundles are).
//! A build that finds a file's hash in a loaded bundle takes its symbols from
//! there instead of scanning, wherever the file lives. Bundles are generated
//! and consumed locally (`<index dir>/shared-php`, or `shared-indexes/` next
//! to the executable); nothing is uploaded.

use super::extract::{DeclarationScanner, PhpFileSymbols, PhpSymbol};
use super::index::{is_php_path, PhpIndexFilter};
use crate::hash::ContentHash;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const FORMAT: &str = "rustphp-php-shared-2";
/// File name suffix of PHP shared index bundles.
pub const SUFFIX: &str = ".php-shared.json.gz";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedEntry {
    /// Path relative to the exported directory (for display and debugging).
    pub path: String,
    /// [`ContentHash`] as 32 hex digits.
    pub hash: String,
    pub symbols: Vec<PhpSymbol>,
    pub namespaces: Vec<String>,
}

/// One bundle: a package (or the stubs) at one version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpSharedIndex {
    /// `laravel/framework`, `php-runtime-stubs` (`rustphp_core::php_names::BUNDLED_STUBS`).
    pub name: String,
    /// `v11.3.1`, a stubs commit.
    pub version: String,
    /// Stubs bundles hold the declarations of one PHP version (`8.3`);
    /// package bundles are version independent.
    pub php_version: Option<String>,
    pub entries: Vec<SharedEntry>,
}

/// Every PHP file below `dir` with its path relative to `dir`.
fn php_files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if entry.file_name() != ".git" {
                        stack.push(path);
                    }
                }
                Ok(kind) if kind.is_file() && is_php_path(&path) => {
                    let relative = path
                        .strip_prefix(dir)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.push((path, relative));
                }
                _ => {}
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

impl PhpSharedIndex {
    /// Scans `dir` (a package directory or a stub tree). With `php_version`
    /// the declarations not available in that PHP version are left out
    /// (stub bundles).
    pub fn export(
        name: &str,
        version: &str,
        php_version: Option<&str>,
        dir: &Path,
        scanner: &dyn DeclarationScanner,
    ) -> PhpSharedIndex {
        Self::export_paths(name, version, php_version, php_files(dir), scanner)
    }

    /// Export every project PHP source, including classmaps, autoload files
    /// and projects without Composer. Use the same exclusions as the index.
    pub fn export_project(
        name: &str,
        version: &str,
        dir: &Path,
        excluded: &[PathBuf],
        scanner: &dyn DeclarationScanner,
    ) -> PhpSharedIndex {
        let mut paths = Vec::new();
        super::index::walk(dir, excluded, &mut paths);
        paths.sort();
        paths.dedup();
        let paths = paths
            .into_iter()
            .filter_map(|path| {
                if excluded.iter().any(|excluded| path.starts_with(excluded))
                    || std::fs::metadata(&path).ok()?.len() > 5 * 1024 * 1024
                {
                    return None;
                }
                let relative = path
                    .strip_prefix(dir)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/");
                Some((path, relative))
            })
            .collect();
        Self::export_paths(name, version, None, paths, scanner)
    }

    fn export_paths(
        name: &str,
        version: &str,
        php_version: Option<&str>,
        paths: Vec<(PathBuf, String)>,
        scanner: &dyn DeclarationScanner,
    ) -> PhpSharedIndex {
        let level = php_version.and_then(|v| {
            let mut parts = v.split('.');
            Some((
                parts.next()?.parse().ok()?,
                parts.next().unwrap_or("0").parse().ok()?,
            ))
        });
        let filter = PhpIndexFilter {
            extensions: None,
            language_level: level,
        };
        let stub = super::index::PhpOrigin::Stub(String::new());
        let entries = paths
            .into_iter()
            .filter_map(|(path, relative)| {
                let bytes = std::fs::read(&path).ok()?;
                let scanned = scanner.scan(&String::from_utf8_lossy(&bytes));
                let mut symbols = scanned.symbols;
                if level.is_some() {
                    // Applies stub @since/@removed: these bundles are stubs.
                    let file = super::index::PhpFile {
                        path: path.clone(),
                        origin: stub.clone(),
                        size: 0,
                        mtime: 0,
                        symbols: Vec::new(),
                        namespaces: Vec::new(),
                        refs: Vec::new(),
                        doc_types: Vec::new(),
                        todos: Vec::new(),
                    };
                    symbols.retain(|symbol| {
                        filter.admits(&super::index::PhpHit {
                            symbol,
                            file: &file,
                        })
                    });
                }
                Some(SharedEntry {
                    path: relative,
                    hash: ContentHash::of(&bytes).to_hex(),
                    symbols,
                    namespaces: scanned.namespaces,
                })
            })
            .collect();
        PhpSharedIndex {
            name: name.to_owned(),
            version: version.to_owned(),
            php_version: php_version.map(str::to_owned),
            entries,
        }
    }

    /// `laravel+framework@v11.3.1.php-shared.json.gz`,
    /// `php-runtime-stubs@912ae721-php8.3.php-shared.json.gz`.
    pub fn file_name(&self) -> String {
        let name = self.name.replace('/', "+");
        let version: String = self
            .version
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || ".-_".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        match &self.php_version {
            Some(php) => format!("{name}@{version}-php{php}{SUFFIX}"),
            None => format!("{name}@{version}{SUFFIX}"),
        }
    }

    /// Writes the bundle into `dir` (atomically) and returns its path.
    pub fn save(&self, dir: &Path) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(self.file_name());
        let temp = path.with_extension("tmp");
        {
            let file = std::fs::File::create(&temp)?;
            let mut encoder = flate2::write::GzEncoder::new(
                std::io::BufWriter::new(file),
                flate2::Compression::default(),
            );
            encoder.write_all(FORMAT.as_bytes())?;
            encoder.write_all(b"\n")?;
            serde_json::to_writer(&mut encoder, self)?;
            encoder.finish()?.flush()?;
        }
        std::fs::rename(temp, &path)?;
        Ok(path)
    }

    pub fn load(path: &Path) -> Option<PhpSharedIndex> {
        let file = std::fs::File::open(path).ok()?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::io::BufReader::new(file))
            .read_to_string(&mut text)
            .ok()?;
        let (format, body) = text.split_once('\n')?;
        (format == FORMAT).then(|| serde_json::from_str(body).ok())?
    }
}

/// Bundles found in `dirs` (sorted by file name).
pub fn bundles_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with(SUFFIX))
        .collect();
    out.sort();
    out
}

/// The bundles one build consults: content hash → declarations.
#[derive(Debug, Default)]
pub struct PhpSharedSet {
    by_hash: FxHashMap<u128, PhpFileSymbols>,
    /// `name@version` of the bundles in the set.
    pub names: Vec<String>,
}

impl PhpSharedSet {
    /// Package bundles always apply; stubs bundles only for `level` (`8.3`).
    pub fn new(bundles: Vec<PhpSharedIndex>, level: Option<&str>) -> PhpSharedSet {
        let mut set = PhpSharedSet::default();
        for bundle in bundles {
            if bundle
                .php_version
                .as_deref()
                .is_some_and(|php| Some(php) != level)
            {
                continue;
            }
            set.names.push(format!(
                "{}@{}{}",
                bundle.name,
                bundle.version,
                bundle
                    .php_version
                    .as_deref()
                    .map(|php| format!(" (PHP {php})"))
                    .unwrap_or_default()
            ));
            for entry in bundle.entries {
                if let Ok(hash) = u128::from_str_radix(&entry.hash, 16) {
                    set.by_hash.entry(hash).or_insert(PhpFileSymbols {
                        symbols: entry.symbols,
                        namespaces: entry.namespaces,
                        ..Default::default()
                    });
                }
            }
        }
        set
    }

    /// Loads every bundle in `dirs` that applies to `level`.
    pub fn load(dirs: &[PathBuf], level: Option<&str>) -> PhpSharedSet {
        let bundles = bundles_in(dirs)
            .iter()
            .filter_map(|path| PhpSharedIndex::load(path))
            .collect();
        PhpSharedSet::new(bundles, level)
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }

    pub fn symbols(&self, bytes: &[u8]) -> Option<&Vec<PhpSymbol>> {
        self.declarations(bytes).map(|entry| &entry.symbols)
    }

    pub fn declarations(&self, bytes: &[u8]) -> Option<&PhpFileSymbols> {
        self.by_hash.get(&ContentHash::of(bytes).0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::extract::TokenScanner;
    use super::super::index::{PhpIndex, PhpIndexFilter, PhpIndexInput, PhpOrigin, PhpRoot};
    use super::*;
    use std::sync::Arc;

    #[test]
    fn package_bundles_replace_scanning_by_content_hash() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("vendor/acme/lib");
        std::fs::create_dir_all(package.join("src")).unwrap();
        std::fs::write(
            package.join("src/Client.php"),
            "<?php namespace Acme; class Client {}",
        )
        .unwrap();
        std::fs::write(
            package.join("src/Other.php"),
            "<?php namespace Acme; class Other {}",
        )
        .unwrap();
        let bundle = PhpSharedIndex::export("acme/lib", "v1.0.0", None, &package, &TokenScanner);
        assert_eq!(bundle.entries.len(), 2);
        let saved = bundle.save(&dir.path().join("shared")).unwrap();
        assert!(saved.ends_with("acme+lib@v1.0.0.php-shared.json.gz"));
        let set = PhpSharedSet::load(&[dir.path().join("shared")], Some("8.3"));
        assert_eq!(set.names, ["acme/lib@v1.0.0"]);
        // The same content elsewhere (another project) comes from the bundle;
        // an edited file is scanned.
        let other = dir.path().join("other/vendor/acme/lib/src");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::copy(package.join("src/Client.php"), other.join("Client.php")).unwrap();
        std::fs::write(
            other.join("Other.php"),
            "<?php namespace Acme; class Changed {}",
        )
        .unwrap();
        let input = PhpIndexInput {
            roots: vec![PhpRoot {
                path: other.clone(),
                origin: PhpOrigin::Vendor("acme/lib".into()),
            }],
            shared: Some(Arc::new(set)),
            ..Default::default()
        };
        let (index, stats) = PhpIndex::build(&input, &TokenScanner, None);
        assert_eq!((stats.from_shared, stats.scanned), (1, 1));
        let filter = PhpIndexFilter::default();
        assert!(index.class("Acme\\Client", &filter).is_some());
        assert!(index.class("Acme\\Changed", &filter).is_some());
        assert!(index.class("Acme\\Other", &filter).is_none());
    }

    #[test]
    fn stub_bundles_are_per_php_version() {
        let dir = tempfile::tempdir().unwrap();
        let stubs = dir.path().join("stubs/standard");
        std::fs::create_dir_all(&stubs).unwrap();
        std::fs::write(
            stubs.join("a.php"),
            "<?php\n/** @since 8.0 */\nfunction str_contains() {}\n/** @removed 8.0 */\nfunction each() {}\n",
        )
        .unwrap();
        let php74 = PhpSharedIndex::export(
            rustphp_core::php_names::BUNDLED_STUBS,
            "abc",
            Some("7.4"),
            &dir.path().join("stubs"),
            &TokenScanner,
        );
        let php83 = PhpSharedIndex::export(
            rustphp_core::php_names::BUNDLED_STUBS,
            "abc",
            Some("8.3"),
            &dir.path().join("stubs"),
            &TokenScanner,
        );
        let names = |bundle: &PhpSharedIndex| {
            bundle.entries[0]
                .symbols
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&php74), ["each"]);
        assert_eq!(names(&php83), ["str_contains"]);
        assert_eq!(
            php83.file_name(),
            format!(
                "{}@abc-php8.3.php-shared.json.gz",
                rustphp_core::php_names::BUNDLED_STUBS
            )
        );
        let set = PhpSharedSet::new(vec![php74, php83], Some("8.3"));
        assert_eq!(
            set.names,
            [format!(
                "{}@abc (PHP 8.3)",
                rustphp_core::php_names::BUNDLED_STUBS
            )]
        );
    }

    #[test]
    fn project_export_uses_index_walk_and_keeps_non_psr_sources() {
        let dir = tempfile::tempdir().unwrap();
        for (file, code) in [
            ("src/Model.php", "<?php class Model {}"),
            ("legacy/classmap.inc", "<?php class Legacy {}"),
            ("bootstrap.php", "<?php function boot() {}"),
            ("tests/Test.php", "<?php class Test {}"),
            ("vendor/hidden/Dependency.php", "<?php class Dependency {}"),
            ("excluded/Skipped.php", "<?php class Skipped {}"),
            ("node_modules/Skipped.php", "<?php class NodeSkipped {}"),
            (".git/Skipped.php", "<?php class GitSkipped {}"),
        ] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, code).unwrap();
        }
        let excluded = [dir.path().join("vendor"), dir.path().join("excluded")];
        let bundle = PhpSharedIndex::export_project(
            "demo/project",
            "local",
            dir.path(),
            &excluded,
            &TokenScanner,
        );
        let paths: Vec<_> = bundle
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "bootstrap.php",
                "legacy/classmap.inc",
                "src/Model.php",
                "tests/Test.php"
            ]
        );
        // A different checkout can reuse declarations by content, independently
        // of Composer and the original project path.
        let set = PhpSharedSet::new(vec![bundle], None);
        let symbols = set.symbols(b"<?php function boot() {}").unwrap();
        assert!(symbols.iter().any(|symbol| symbol.name == "boot"));
    }
}
