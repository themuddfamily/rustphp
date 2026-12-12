//! The autoload-aware PHP symbol index: which files the project, its Composer
//! packages, the include path, the bundled runtime stubs and Phar archives
//! contribute, and what each declares.
//!
//! Roots are chosen by the caller (the project model knows `composer.json`);
//! this module walks them, scans each file once ([`super::extract`]), keeps
//! per-file size/mtime stamps so a refresh re-scans only what changed, and
//! answers lookups by fully qualified name with duplicate handling (project
//! declarations win over vendor ones, vendor over stubs).

use super::extract::{DeclarationScanner, PhpDocTypeRef, PhpFileSymbols, PhpSymbol, PhpSymbolKind};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where a file comes from. The order is the lookup priority.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PhpOrigin {
    /// Project sources.
    Project,
    /// An installed Composer package (`vendor/name`).
    Vendor(String),
    /// Settings › PHP › Include Path.
    IncludePath,
    /// A Phar archive (its path).
    Phar(PathBuf),
    /// Runtime stubs for an extension (`standard`, `mbstring`) or a custom
    /// stub directory (`custom`).
    Stub(String),
}

/// A directory or file to index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpRoot {
    pub path: PathBuf,
    pub origin: PhpOrigin,
}

/// What [`PhpIndex::build`] walks.
#[derive(Clone, Debug, Default)]
pub struct PhpIndexInput {
    pub roots: Vec<PhpRoot>,
    /// Directories never indexed (project excludes, `node_modules`, the
    /// vendor directory when it is indexed per package).
    pub excluded: Vec<PathBuf>,
    /// Files larger than this are listed but not scanned (default 5 MiB).
    pub max_file_size: Option<u64>,
    /// Shared index bundles: files whose content they hold are not scanned.
    pub shared: Option<std::sync::Arc<super::shared::PhpSharedSet>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpFile {
    pub path: PathBuf,
    pub origin: PhpOrigin,
    pub size: u64,
    pub mtime: u64,
    pub symbols: Vec<PhpSymbol>,
    /// Explicit namespace declarations, including files without symbols.
    pub namespaces: Vec<String>,
    /// See [`PhpFileSymbols::refs`] (project files; empty for libraries
    /// read from shared bundles).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// PHPDoc type references for project sources (not shared/vendor bundles).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_types: Vec<PhpDocTypeRef>,
    /// See [`PhpFileSymbols::todos`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<(u32, String)>,
}

/// The files of an index, read like a slice of [`PhpFile`] (the entries
/// are shared between index snapshots).
#[derive(Clone, Copy)]
pub struct PhpFiles<'a>(&'a [Arc<PhpFile>]);

/// The iterator of [`PhpFiles`].
pub type PhpFilesIter<'a> =
    std::iter::Map<std::slice::Iter<'a, Arc<PhpFile>>, fn(&'a Arc<PhpFile>) -> &'a PhpFile>;

impl<'a> PhpFiles<'a> {
    pub fn iter(self) -> PhpFilesIter<'a> {
        fn entry(file: &Arc<PhpFile>) -> &PhpFile {
            file
        }
        self.0
            .iter()
            .map(entry as fn(&'a Arc<PhpFile>) -> &'a PhpFile)
    }

    pub fn len(self) -> usize {
        self.0.len()
    }

    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    pub fn get(self, index: usize) -> Option<&'a PhpFile> {
        self.0.get(index).map(|file| &**file)
    }
}

impl<'a> IntoIterator for PhpFiles<'a> {
    type Item = &'a PhpFile;
    type IntoIter = PhpFilesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl PartialEq for PhpFiles<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl std::fmt::Debug for PhpFiles<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Statistics of a build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpIndexStats {
    pub files: usize,
    /// Files scanned in this build (the rest were reused).
    pub scanned: usize,
    /// Files whose declarations came from a shared index bundle.
    pub from_shared: usize,
    pub symbols: usize,
}

/// A declaration with the file declaring it.
#[derive(Clone, Copy, Debug)]
pub struct PhpHit<'a> {
    pub symbol: &'a PhpSymbol,
    pub file: &'a PhpFile,
}

/// What lookups see: enabled stub extensions and the language level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpIndexFilter {
    /// Stub extensions to include (None: all).
    pub extensions: Option<BTreeSet<String>>,
    /// `(major, minor)`: hides stub declarations not available in it.
    pub language_level: Option<(u8, u8)>,
}

fn version(text: &str) -> Option<(u8, u8)> {
    let mut parts = text.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ))
}

impl PhpIndexFilter {
    pub fn admits(&self, hit: &PhpHit) -> bool {
        if let PhpOrigin::Stub(extension) = &hit.file.origin {
            if extension != "custom"
                && !super::stubs::ALWAYS_ENABLED
                    .iter()
                    .any(|always| always.eq_ignore_ascii_case(extension))
                && self.extensions.as_ref().is_some_and(|enabled| {
                    !enabled.iter().any(|e| e.eq_ignore_ascii_case(extension))
                })
            {
                return false;
            }
        }
        if let Some(level) = self.language_level {
            let symbol = hit.symbol;
            let attribute_from = symbol.available_from.as_deref().and_then(version);
            let attribute_to = symbol.available_to.as_deref().and_then(version);
            // PHPDoc @since / @removed name PHP versions only in stubs.
            let stub = matches!(hit.file.origin, PhpOrigin::Stub(_));
            let since = stub
                .then(|| symbol.since.as_deref().and_then(version))
                .flatten();
            let removed = stub
                .then(|| symbol.removed.as_deref().and_then(version))
                .flatten();
            if attribute_from.or(since).is_some_and(|from| level < from)
                || attribute_to.is_some_and(|to| level > to)
                || removed.is_some_and(|removed| level >= removed)
            {
                return false;
            }
        }
        true
    }
}

/// The index. Lookups are case-insensitive for classes and functions (as in
/// PHP) and case-sensitive for constants.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PhpIndex {
    /// Shared entries: a refreshed index holds the unchanged files of the
    /// index it was made from, not copies of them.
    files: Vec<Arc<PhpFile>>,
    #[serde(skip)]
    by_fqn: FxHashMap<String, Vec<(u32, u32)>>,
    #[serde(skip)]
    by_namespace: FxHashMap<String, Vec<u32>>,
}

// Earlier readers could persist only the supported subset of an archive
// (e.g. omit bzip2 entries). Those caches must not hide newly supported PHP.
const FORMAT: &str = "rustphp-php-index-9";

fn key(symbol: &PhpSymbol) -> String {
    match symbol.kind {
        PhpSymbolKind::Constant => symbol.fqn.clone(),
        // `Class::CONST` keeps the constant's case; class part folds.
        PhpSymbolKind::ClassConstant | PhpSymbolKind::EnumCase | PhpSymbolKind::Property => {
            match symbol.fqn.split_once("::") {
                Some((class, member)) => format!("{}::{member}", class.to_ascii_lowercase()),
                None => symbol.fqn.clone(),
            }
        }
        _ => symbol.fqn.to_ascii_lowercase(),
    }
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos() as u64);
    Some((meta.len(), mtime))
}

/// Whether a path names PHP source.
pub fn is_php_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(rustphp_syntax::php::is_php_file)
}

/// Lists PHP files below `root`, not descending into `excluded` directories
/// (a root inside an excluded directory is still walked: it was chosen).
pub(super) fn walk(root: &Path, excluded: &[PathBuf], out: &mut Vec<PathBuf>) {
    let Ok(meta) = std::fs::metadata(root) else {
        return;
    };
    if meta.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if skipped_directory(name.as_ref()) || excluded.iter().any(|dir| &path == dir) {
                    continue;
                }
                stack.push(path);
            } else if kind.is_file() && is_php_path(&path) {
                out.push(path);
            }
        }
    }
}

/// Scans one listed file (or takes its declarations from a shared bundle).
fn scan_listed(
    path: &Path,
    origin: &PhpOrigin,
    (size, mtime): (u64, u64),
    max: u64,
    shared: Option<&super::shared::PhpSharedSet>,
    scanner: &dyn DeclarationScanner,
    (scanned, from_shared): (
        &std::sync::atomic::AtomicUsize,
        &std::sync::atomic::AtomicUsize,
    ),
) -> Option<PhpFile> {
    let scanned_file = if size <= max {
        let bytes = std::fs::read(path).ok()?;
        // Project files need exact PHPDoc references and mention/TODO
        // metadata; shared bundles carry declarations only.
        match shared
            .filter(|_| !matches!(origin, PhpOrigin::Project))
            .and_then(|set| set.declarations(&bytes))
        {
            Some(declarations) => {
                from_shared.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                declarations.clone()
            }
            None => {
                scanned.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                scanner.scan(&String::from_utf8_lossy(&bytes))
            }
        }
    } else {
        PhpFileSymbols::default()
    };
    // Mentions and TODOs matter for project code only (memory).
    let project = matches!(origin, PhpOrigin::Project);
    Some(PhpFile {
        path: path.to_path_buf(),
        origin: origin.clone(),
        size,
        mtime,
        symbols: scanned_file.symbols,
        namespaces: scanned_file.namespaces,
        refs: if project {
            scanned_file.refs
        } else {
            Vec::new()
        },
        doc_types: if project {
            scanned_file.doc_types
        } else {
            Vec::new()
        },
        todos: if project {
            scanned_file.todos
        } else {
            Vec::new()
        },
    })
}

/// Directory names [`walk`] never descends into.
fn skipped_directory(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".hg" | ".svn" | "node_modules" | ".idea" | ".rustphp"
    )
}

impl PhpIndexInput {
    /// Whether a build of this input could list `path` or files below it (a
    /// cheap test without file-system access, for watcher events).
    pub fn may_list(&self, path: &Path) -> bool {
        origin_in(self, &path.join("x")).is_some()
    }
}

/// The origin [`PhpIndex::build`] would give `path`: the highest-priority
/// root whose walk reaches it (no skipped or excluded directory in between).
fn origin_in(input: &PhpIndexInput, path: &Path) -> Option<PhpOrigin> {
    let mut roots: Vec<&PhpRoot> = input.roots.iter().collect();
    roots.sort_by(|a, b| a.origin.cmp(&b.origin));
    roots.into_iter().find_map(|root| {
        if root.path == path {
            return Some(root.origin.clone());
        }
        let below = path.strip_prefix(&root.path).ok()?;
        let mut dir = root.path.clone();
        for part in below.parent()?.components() {
            dir.push(part);
            if skipped_directory(&part.as_os_str().to_string_lossy())
                || input.excluded.iter().any(|excluded| excluded == &dir)
            {
                return None;
            }
        }
        Some(root.origin.clone())
    })
}

/// A path a file watcher reported; see [`PhpIndex::update_paths`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PhpChangedPath {
    pub path: PathBuf,
    /// Created, removed or renamed (not only written).
    pub structural: bool,
}

/// The outcome of [`PhpIndex::update_paths`].
#[derive(Debug)]
pub enum PhpIndexUpdate {
    /// Nothing the index holds changed.
    Unchanged,
    Updated(PhpIndex, PhpIndexStats),
    /// The changes cannot be applied path by path (a directory appeared, a
    /// Phar changed): [`PhpIndex::build`] has to walk the roots.
    Full,
}

/// Declaration order: by origin, then real declarations before IDE-helper
/// stubs (`_ide_helper.php`, `_ide_helper_models.php` redeclare models and
/// facades as `extends \Eloquent`), then by path.
fn file_order(a: &PhpFile, b: &PhpFile) -> std::cmp::Ordering {
    let helper = |file: &PhpFile| {
        file.path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("_ide_helper"))
    };
    (&a.origin, helper(a), &a.path).cmp(&(&b.origin, helper(b), &b.path))
}

impl PhpIndex {
    /// Indexes `input`, reusing the entries of `previous` whose size and
    /// modification time are unchanged. Phar roots go through
    /// [`super::phar`]; their entries' paths are `phar://` paths.
    pub fn build(
        input: &PhpIndexInput,
        scanner: &dyn DeclarationScanner,
        previous: Option<&PhpIndex>,
    ) -> (PhpIndex, PhpIndexStats) {
        let max = input.max_file_size.unwrap_or(5 * 1024 * 1024);
        // Collect files; a file reached from several roots keeps the first
        // (highest-priority) origin.
        let mut seen = rustc_hash::FxHashSet::default();
        let mut listed: Vec<(PathBuf, PhpOrigin)> = Vec::new();
        let mut phars: Vec<(PathBuf, PhpOrigin)> = Vec::new();
        let mut roots = input.roots.clone();
        roots.sort_by(|a, b| a.origin.cmp(&b.origin));
        for root in &roots {
            if super::phar::is_phar_path(&root.path) && root.path.is_file() {
                if seen.insert(root.path.clone()) {
                    phars.push((root.path.clone(), root.origin.clone()));
                }
                continue;
            }
            let mut files = Vec::new();
            walk(&root.path, &input.excluded, &mut files);
            files.sort();
            for file in files {
                if seen.insert(file.clone()) {
                    if super::phar::is_phar_path(&file) {
                        let origin = if root.origin == PhpOrigin::Project {
                            PhpOrigin::Phar(file.clone())
                        } else {
                            root.origin.clone()
                        };
                        phars.push((file, origin));
                    } else {
                        listed.push((file, root.origin.clone()));
                    }
                }
            }
        }
        let reuse: FxHashMap<&Path, &Arc<PhpFile>> = previous
            .map(|index| {
                index
                    .files
                    .iter()
                    .map(|file| (file.path.as_path(), file))
                    .collect()
            })
            .unwrap_or_default();
        let scanned = std::sync::atomic::AtomicUsize::new(0);
        let from_shared = std::sync::atomic::AtomicUsize::new(0);
        let shared = input.shared.as_deref().filter(|set| !set.is_empty());
        let mut files: Vec<Arc<PhpFile>> = listed
            .par_iter()
            .filter_map(|(path, origin)| {
                let (size, mtime) = stamp(path)?;
                if let Some(old) = reuse.get(path.as_path()) {
                    if old.size == size && old.mtime == mtime {
                        if old.origin == *origin {
                            return Some(Arc::clone(old));
                        }
                        let mut file = PhpFile::clone(old);
                        file.origin = origin.clone();
                        return Some(Arc::new(file));
                    }
                }
                scan_listed(
                    path,
                    origin,
                    (size, mtime),
                    max,
                    shared,
                    scanner,
                    (&scanned, &from_shared),
                )
                .map(Arc::new)
            })
            .collect();
        for (phar, origin) in phars {
            let Some((size, mtime)) = stamp(&phar) else {
                continue;
            };
            let prefix = super::phar::phar_url(&phar, "");
            let reused: Vec<Arc<PhpFile>> = reuse
                .iter()
                .filter(|(path, file)| {
                    path.to_string_lossy().starts_with(&prefix)
                        && file.size == size
                        && file.mtime == mtime
                })
                .map(|(_, file)| (*file).clone())
                .collect();
            if !reused.is_empty() {
                files.extend(reused);
                continue;
            }
            let Ok(archive) = super::phar::PharArchive::open(&phar) else {
                continue;
            };
            let entries: Vec<_> = archive
                .entries()
                .iter()
                .filter(|entry| is_php_path(Path::new(&entry.name)) && entry.size as u64 <= max)
                .cloned()
                .collect();
            let mut scanned_phar: Vec<Arc<PhpFile>> = entries
                .par_iter()
                .filter_map(|entry| {
                    let bytes = archive.read(entry).ok()?;
                    scanned.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let scanned_file = scanner.scan(&String::from_utf8_lossy(&bytes));
                    Some(Arc::new(PhpFile {
                        path: PathBuf::from(super::phar::phar_url(&phar, &entry.name)),
                        origin: origin.clone(),
                        // The archive's stamp: all entries change with it.
                        size,
                        mtime,
                        symbols: scanned_file.symbols,
                        namespaces: scanned_file.namespaces,
                        refs: Vec::new(),
                        doc_types: Vec::new(),
                        todos: Vec::new(),
                    }))
                })
                .collect();
            files.append(&mut scanned_phar);
        }
        files.sort_by(|a, b| file_order(a, b));
        let mut index = PhpIndex {
            files,
            by_fqn: FxHashMap::default(),
            by_namespace: FxHashMap::default(),
        };
        index.rebuild_lookup();
        let stats = PhpIndexStats {
            files: index.files.len(),
            scanned: scanned.into_inner(),
            from_shared: from_shared.into_inner(),
            symbols: index.files.iter().map(|file| file.symbols.len()).sum(),
        };
        (index, stats)
    }

    /// Applies watcher-reported changes without walking the roots: only the
    /// reported files are read again; everything else is taken from `self`
    /// (the previous index, built from the same `input`).
    pub fn update_paths(
        &self,
        input: &PhpIndexInput,
        scanner: &dyn DeclarationScanner,
        changes: &[PhpChangedPath],
    ) -> PhpIndexUpdate {
        let max = input.max_file_size.unwrap_or(5 * 1024 * 1024);
        let shared = input.shared.as_deref().filter(|set| !set.is_empty());
        let scanned = std::sync::atomic::AtomicUsize::new(0);
        let from_shared = std::sync::atomic::AtomicUsize::new(0);
        let known: FxHashMap<&Path, &Arc<PhpFile>> = self
            .files
            .iter()
            .map(|file| (file.path.as_path(), file))
            .collect();
        // Paths leaving the index, directories whose files leave it, and
        // files entering or replacing an entry.
        let mut gone: rustc_hash::FxHashSet<&Path> = Default::default();
        let mut gone_below: Vec<&Path> = Vec::new();
        let mut fresh: FxHashMap<&Path, PhpFile> = FxHashMap::default();
        let mut seen = rustc_hash::FxHashSet::default();
        for change in changes {
            let path = change.path.as_path();
            if !seen.insert(path) {
                continue;
            }
            if super::phar::is_phar_path(path) {
                return PhpIndexUpdate::Full;
            }
            match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() => {
                    // A new or renamed directory may bring files; a
                    // directory that only reports a change inside it does not.
                    if change.structural && origin_in(input, &path.join("x.php")).is_some() {
                        return PhpIndexUpdate::Full;
                    }
                }
                Ok(meta) if meta.is_file() && is_php_path(path) => {
                    let Some(origin) = origin_in(input, path) else {
                        continue;
                    };
                    let Some((size, mtime)) = stamp(path) else {
                        continue;
                    };
                    if known.get(path).is_some_and(|old| {
                        old.size == size && old.mtime == mtime && old.origin == origin
                    }) {
                        continue;
                    }
                    match scan_listed(
                        path,
                        &origin,
                        (size, mtime),
                        max,
                        shared,
                        scanner,
                        (&scanned, &from_shared),
                    ) {
                        Some(file) => {
                            fresh.insert(path, file);
                        }
                        None if known.contains_key(path) => {
                            gone.insert(path);
                        }
                        None => {}
                    }
                }
                // Other files and links are never listed.
                Ok(_) => {
                    if known.contains_key(path) {
                        gone.insert(path);
                    }
                }
                Err(_) => {
                    if known.contains_key(path) {
                        gone.insert(path);
                    } else if !is_php_path(path) {
                        // Possibly a removed or renamed directory.
                        gone_below.push(path);
                    }
                }
            }
        }
        let leaves = |file: &PhpFile| {
            gone.contains(file.path.as_path())
                || gone_below.iter().any(|dir| file.path.starts_with(dir))
        };
        if fresh.is_empty() && !self.files.iter().any(|file| leaves(file)) {
            return PhpIndexUpdate::Unchanged;
        }
        let mut files: Vec<Arc<PhpFile>> = self
            .files
            .iter()
            .filter(|file| !leaves(file) && !fresh.contains_key(file.path.as_path()))
            .cloned()
            .collect();
        files.extend(fresh.into_values().map(Arc::new));
        files.sort_by(|a, b| file_order(a, b));
        let mut index = PhpIndex {
            files,
            by_fqn: FxHashMap::default(),
            by_namespace: FxHashMap::default(),
        };
        index.rebuild_lookup();
        let stats = PhpIndexStats {
            files: index.files.len(),
            scanned: scanned.into_inner(),
            from_shared: from_shared.into_inner(),
            symbols: index.files.iter().map(|file| file.symbols.len()).sum(),
        };
        PhpIndexUpdate::Updated(index, stats)
    }

    /// Whether both indexes hold the same files with the same declarations.
    pub fn same_files(&self, other: &PhpIndex) -> bool {
        self.files.len() == other.files.len()
            && self
                .files
                .iter()
                .zip(&other.files)
                .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }

    /// Adds files scanned elsewhere (bundled stubs, unsaved editors). The
    /// file replaces an indexed file with the same path.
    pub fn insert(&mut self, path: PathBuf, origin: PhpOrigin, symbols: PhpFileSymbols) {
        self.files.retain(|file| file.path != path);
        self.files.push(Arc::new(PhpFile {
            path,
            origin,
            size: 0,
            mtime: 0,
            symbols: symbols.symbols,
            namespaces: symbols.namespaces,
            refs: symbols.refs,
            doc_types: symbols.doc_types,
            todos: symbols.todos,
        }));
        self.files.sort_by(|a, b| file_order(a, b));
        self.rebuild_lookup();
    }

    /// Appends another index's files (for example the stub index).
    pub fn merge(&mut self, other: &PhpIndex) {
        let present: rustc_hash::FxHashSet<&Path> =
            self.files.iter().map(|file| file.path.as_path()).collect();
        let extra: Vec<Arc<PhpFile>> = other
            .files
            .iter()
            .filter(|file| !present.contains(file.path.as_path()))
            .cloned()
            .collect();
        self.files.extend(extra);
        self.files.sort_by(|a, b| file_order(a, b));
        self.rebuild_lookup();
    }

    fn rebuild_lookup(&mut self) {
        let mut by_fqn: FxHashMap<String, Vec<(u32, u32)>> = FxHashMap::default();
        for (f, file) in self.files.iter().enumerate() {
            for (s, symbol) in file.symbols.iter().enumerate() {
                by_fqn
                    .entry(key(symbol))
                    .or_default()
                    .push((f as u32, s as u32));
            }
        }
        self.by_fqn = by_fqn;
        let mut by_namespace: FxHashMap<String, Vec<u32>> = FxHashMap::default();
        for (file_id, file) in self.files.iter().enumerate() {
            let mut prefixes = BTreeSet::from([String::new()]);
            // Explicit declarations preserve namespace-only files. Global
            // symbol FQNs also prove their prefixes for caller-built indexes.
            let inferred = file
                .symbols
                .iter()
                .filter(|symbol| {
                    symbol.kind.is_class_like()
                        || matches!(
                            symbol.kind,
                            PhpSymbolKind::Function | PhpSymbolKind::Constant
                        )
                })
                .filter_map(|symbol| symbol.fqn.rsplit_once('\\').map(|(namespace, _)| namespace));
            for namespace in file.namespaces.iter().map(String::as_str).chain(inferred) {
                let mut end = namespace.trim_matches('\\').to_ascii_lowercase();
                while !end.is_empty() {
                    prefixes.insert(end.clone());
                    if let Some((parent, _)) = end.rsplit_once('\\') {
                        end = parent.into();
                    } else {
                        break;
                    }
                }
            }
            for prefix in prefixes {
                by_namespace.entry(prefix).or_default().push(file_id as u32);
            }
        }
        self.by_namespace = by_namespace;
    }

    /// Files declaring this namespace or a descendant (case insensitive).
    /// Prefixes are built once with the index; namespace-only files participate.
    pub fn namespace_files(&self, namespace: &str, filter: &PhpIndexFilter) -> Vec<&PhpFile> {
        let key = namespace.trim_matches('\\').to_ascii_lowercase();
        self.by_namespace
            .get(&key)
            .into_iter()
            .flatten()
            .filter_map(|id| self.files.get(*id as usize).map(|file| &**file))
            .filter(|file| match &file.origin {
                PhpOrigin::Stub(extension) => {
                    extension == "custom"
                        || super::stubs::ALWAYS_ENABLED
                            .iter()
                            .any(|e| e.eq_ignore_ascii_case(extension))
                        || filter.extensions.as_ref().is_none_or(|extensions| {
                            extensions.iter().any(|e| e.eq_ignore_ascii_case(extension))
                        })
                }
                _ => true,
            })
            .collect()
    }

    pub fn files(&self) -> PhpFiles<'_> {
        PhpFiles(&self.files)
    }

    /// Project files that may mention `name` (a short class / function /
    /// constant / member name, case-insensitive): files declaring it or
    /// listing it among their mentions. Files without mention data (not
    /// scanned by the parser scanner) are included.
    pub fn files_mentioning(&self, name: &str) -> Vec<&Path> {
        let lower = name.trim_start_matches('$').to_ascii_lowercase();
        self.files
            .iter()
            .filter(|f| matches!(f.origin, PhpOrigin::Project))
            .filter(|f| {
                f.refs.is_empty()
                    || f.refs.binary_search(&lower).is_ok()
                    || f.symbols
                        .iter()
                        .any(|s| s.name.trim_start_matches('$').eq_ignore_ascii_case(&lower))
            })
            .map(|f| f.path.as_path())
            .collect()
    }

    /// Resolved class types from project PHPDoc (vendor/stub comments are not
    /// project usages). Source ranges name the final class segment.
    pub fn doc_type_references<'a>(
        &'a self,
        fqn: &'a str,
    ) -> impl Iterator<Item = (&'a Path, &'a PhpDocTypeRef)> + 'a {
        self.files
            .iter()
            .filter(|file| file.origin == PhpOrigin::Project)
            .flat_map(move |file| {
                file.doc_types
                    .iter()
                    .filter(move |reference| reference.fqn.eq_ignore_ascii_case(fqn))
                    .map(move |reference| (file.path.as_path(), reference))
            })
    }

    /// Exact references from a project file only while its disk stamp still
    /// matches the index. Open editor overlays must be scanned from their text.
    pub fn current_doc_types(&self, path: &Path) -> Option<&[PhpDocTypeRef]> {
        let file = self
            .files
            .iter()
            .find(|file| file.origin == PhpOrigin::Project && file.path == path)?;
        let (size, mtime) = stamp(path)?;
        (file.size == size && file.mtime == mtime).then_some(file.doc_types.as_slice())
    }

    /// `TODO` / `FIXME` comments of project files: (path, 0-based line, text).
    pub fn todos(&self) -> impl Iterator<Item = (&Path, u32, &str)> {
        self.files.iter().flat_map(|f| {
            f.todos
                .iter()
                .map(move |(line, text)| (f.path.as_path(), *line, text.as_str()))
        })
    }

    pub fn file(&self, path: &Path) -> Option<&PhpFile> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| &**file)
    }

    fn hits<'a>(
        &'a self,
        key: &str,
        kinds: impl Fn(PhpSymbolKind) -> bool,
        filter: &PhpIndexFilter,
    ) -> Vec<PhpHit<'a>> {
        self.by_fqn
            .get(key)
            .into_iter()
            .flatten()
            .map(|(f, s)| {
                let file: &PhpFile = &self.files[*f as usize];
                PhpHit {
                    symbol: &file.symbols[*s as usize],
                    file,
                }
            })
            .filter(|hit| kinds(hit.symbol.kind) && filter.admits(hit))
            .collect()
    }

    /// Every declaration of class-like `fqn` (leading `\` optional), best
    /// first: project, vendor (by package), include path, Phar, stubs.
    pub fn classes(&self, fqn: &str, filter: &PhpIndexFilter) -> Vec<PhpHit<'_>> {
        self.hits(
            &fqn.trim_start_matches('\\').to_ascii_lowercase(),
            PhpSymbolKind::is_class_like,
            filter,
        )
    }

    /// The declaration Go to Declaration uses (see [`Self::classes`]).
    pub fn class(&self, fqn: &str, filter: &PhpIndexFilter) -> Option<PhpHit<'_>> {
        self.classes(fqn, filter).into_iter().next()
    }

    pub fn functions(&self, fqn: &str, filter: &PhpIndexFilter) -> Vec<PhpHit<'_>> {
        self.hits(
            &fqn.trim_start_matches('\\').to_ascii_lowercase(),
            |kind| kind == PhpSymbolKind::Function,
            filter,
        )
    }

    pub fn constants(&self, fqn: &str, filter: &PhpIndexFilter) -> Vec<PhpHit<'_>> {
        self.hits(
            fqn.trim_start_matches('\\'),
            |kind| kind == PhpSymbolKind::Constant,
            filter,
        )
    }

    /// Members declared directly in class `fqn` (its best declaration).
    pub fn members(&self, fqn: &str, filter: &PhpIndexFilter) -> Vec<PhpHit<'_>> {
        let Some(class) = self.class(fqn, filter) else {
            return Vec::new();
        };
        let prefix = format!("{}::", class.symbol.fqn);
        class
            .file
            .symbols
            .iter()
            .filter(|symbol| symbol.kind.is_member() && symbol.fqn.starts_with(&prefix))
            .map(|symbol| PhpHit {
                symbol,
                file: class.file,
            })
            .filter(|hit| filter.admits(hit))
            .collect()
    }

    /// Declarations whose short name matches `query` (case-insensitive
    /// substring, prefix and exact matches first), for Go to Class / Symbol.
    /// Duplicates of one FQN keep only their best declaration.
    pub fn search(
        &self,
        query: &str,
        kinds: impl Fn(PhpSymbolKind) -> bool,
        filter: &PhpIndexFilter,
        limit: usize,
    ) -> Vec<PhpHit<'_>> {
        let needle = query.trim().trim_start_matches('\\').to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let qualified = needle.contains('\\');
        let mut best: FxHashMap<String, (u8, PhpHit)> = FxHashMap::default();
        for file in self.files.iter().map(|file| &**file) {
            for symbol in &file.symbols {
                if !kinds(symbol.kind) {
                    continue;
                }
                let haystack = if qualified {
                    symbol.fqn.to_ascii_lowercase()
                } else {
                    symbol.name.trim_start_matches('$').to_ascii_lowercase()
                };
                let rank = if haystack == needle {
                    0
                } else if haystack.starts_with(&needle) {
                    1
                } else if haystack.contains(&needle) {
                    2
                } else {
                    continue;
                };
                let hit = PhpHit { symbol, file };
                if !filter.admits(&hit) {
                    continue;
                }
                // Files are sorted by origin, so the first one seen wins.
                best.entry(key(symbol)).or_insert((rank, hit));
            }
        }
        let mut hits: Vec<(u8, PhpHit)> = best.into_values().collect();
        hits.sort_by(|(a, x), (b, y)| {
            (a, &x.file.origin, x.symbol.name.len(), &x.symbol.fqn).cmp(&(
                b,
                &y.file.origin,
                y.symbol.name.len(),
                &y.symbol.fqn,
            ))
        });
        hits.truncate(limit);
        hits.into_iter().map(|(_, hit)| hit).collect()
    }

    pub fn symbol_count(&self) -> usize {
        self.files.iter().map(|file| file.symbols.len()).sum()
    }

    /// Writes the index (gzip JSON) atomically.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("tmp");
        {
            let file = std::fs::File::create(&temp)?;
            let mut encoder = flate2::write::GzEncoder::new(
                std::io::BufWriter::new(file),
                flate2::Compression::fast(),
            );
            encoder.write_all(FORMAT.as_bytes())?;
            encoder.write_all(b"\n")?;
            serde_json::to_writer(&mut encoder, &self.files)?;
            encoder.finish()?.flush()?;
        }
        std::fs::rename(temp, path)
    }

    /// Reads an index written by [`Self::save`]; None when it is missing,
    /// damaged or of another format.
    pub fn load(path: &Path) -> Option<PhpIndex> {
        let file = std::fs::File::open(path).ok()?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::io::BufReader::new(file))
            .read_to_string(&mut text)
            .ok()?;
        let (format, body) = text.split_once('\n')?;
        if format != FORMAT {
            return None;
        }
        let files: Vec<PhpFile> = serde_json::from_str(body).ok()?;
        let mut files: Vec<Arc<PhpFile>> = files.into_iter().map(Arc::new).collect();
        files.sort_by(|a, b| file_order(a, b));
        let mut index = PhpIndex {
            files,
            by_fqn: FxHashMap::default(),
            by_namespace: FxHashMap::default(),
        };
        index.rebuild_lookup();
        Some(index)
    }
}

/// A PSR-4 / PSR-0 rule for [`expected_class_paths`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespaceRule {
    /// Namespace prefix without trailing `\` (`` matches every class).
    pub prefix: String,
    pub dir: PathBuf,
    /// PSR-0 (`_` in the class name maps to directories, prefix kept in the path).
    pub psr0: bool,
}

/// Files the autoloader would load for class `fqn`, by the most specific
/// prefixes first: how Go to Declaration finds a class whose file is not
/// indexed yet, and how "Move class" knows its target directory.
pub fn expected_class_paths(fqn: &str, rules: &[NamespaceRule]) -> Vec<PathBuf> {
    let fqn = fqn.trim_start_matches('\\');
    let mut matching: Vec<&NamespaceRule> = rules
        .iter()
        .filter(|rule| {
            rule.prefix.is_empty()
                || fqn.len() > rule.prefix.len()
                    && fqn[..rule.prefix.len()].eq_ignore_ascii_case(&rule.prefix)
                    && (rule.psr0 || fqn.as_bytes()[rule.prefix.len()] == b'\\')
        })
        .collect();
    matching.sort_by_key(|rule| std::cmp::Reverse(rule.prefix.len()));
    matching
        .into_iter()
        .map(|rule| {
            let mut path = rule.dir.clone();
            let relative = if rule.psr0 {
                let (namespace, class) = fqn.rsplit_once('\\').unwrap_or(("", fqn));
                let mut parts: Vec<String> = namespace
                    .split('\\')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect();
                parts.extend(class.split('_').map(str::to_owned));
                parts
            } else {
                fqn[rule.prefix.len()..]
                    .trim_start_matches('\\')
                    .split('\\')
                    .map(str::to_owned)
                    .collect()
            };
            let count = relative.len();
            for (index, part) in relative.into_iter().enumerate() {
                if index + 1 == count {
                    path.push(format!("{part}.php"));
                } else {
                    path.push(part);
                }
            }
            path
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::extract::TokenScanner;
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn real_declarations_rank_before_ide_helper_redeclarations() {
        let mut index = PhpIndex::default();
        index.insert(
            "/p/_ide_helper_models.php".into(),
            PhpOrigin::Project,
            super::super::scan("<?php namespace App\\Models { class User extends \\Eloquent {} }"),
        );
        index.insert(
            "/p/app/Models/User.php".into(),
            PhpOrigin::Project,
            super::super::scan("<?php namespace App\\Models; class User extends Base {}"),
        );
        let filter = PhpIndexFilter::default();
        let hits = index.classes("App\\Models\\User", &filter);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].file.path, Path::new("/p/app/Models/User.php"));
    }

    #[test]
    fn project_phpdoc_type_references_survive_cache_and_refresh_without_vendor_leakage() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let usage = root.join("src/Usage.php");
        write(
            &root.join("src/Model.php"),
            "<?php namespace App; class Model {}",
        );
        write(
            &usage,
            "<?php namespace App; /** @mixin Model */ class UsesModel {}",
        );
        write(
            &root.join("vendor/acme/Note.php"),
            "<?php /** @var \\App\\Model */ class Note {}",
        );
        let input = PhpIndexInput {
            roots: vec![
                PhpRoot {
                    path: root.to_path_buf(),
                    origin: PhpOrigin::Project,
                },
                PhpRoot {
                    path: root.join("vendor/acme"),
                    origin: PhpOrigin::Vendor("acme/lib".into()),
                },
            ],
            excluded: vec![root.join("vendor")],
            ..Default::default()
        };
        let (index, _) = PhpIndex::build(&input, &super::super::parse_scan::ParserScanner, None);
        let references: Vec<_> = index.doc_type_references("App\\Model").collect();
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].0, usage);
        let cached = root.join("index.json.gz");
        index.save(&cached).unwrap();
        let restored = PhpIndex::load(&cached).unwrap();
        let (warm, stats) = PhpIndex::build(
            &input,
            &super::super::parse_scan::ParserScanner,
            Some(&restored),
        );
        assert_eq!(stats.scanned, 0);
        assert_eq!(warm.doc_type_references("App\\Model").count(), 1);
        write(
            &usage,
            "<?php namespace App; /** @property-read Model $value */ class UsesModel {}\n",
        );
        let (changed, stats) = PhpIndex::build(
            &input,
            &super::super::parse_scan::ParserScanner,
            Some(&warm),
        );
        assert_eq!(stats.scanned, 1);
        assert_eq!(changed.doc_type_references("App\\Model").count(), 1);
    }

    #[test]
    fn path_updates_match_a_full_build() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/A.php"), "<?php namespace App; class A {}");
        write(
            &root.join("src/sub/B.php"),
            "<?php namespace App; class B {}",
        );
        write(
            &root.join("src/old/C.php"),
            "<?php namespace App; class C {}",
        );
        write(
            &root.join("vendor/acme/lib/src/V.php"),
            "<?php namespace Acme; class V {}",
        );
        write(&root.join("notes.txt"), "text");
        let input = PhpIndexInput {
            roots: vec![
                PhpRoot {
                    path: root.join("vendor/acme/lib/src"),
                    origin: PhpOrigin::Vendor("acme/lib".into()),
                },
                PhpRoot {
                    path: root.to_path_buf(),
                    origin: PhpOrigin::Project,
                },
            ],
            excluded: vec![root.join("vendor")],
            max_file_size: None,
            shared: None,
        };
        assert!(input.may_list(&root.join("src/A.php")));
        assert!(input.may_list(&root.join("vendor/acme/lib/src/V.php")));
        assert!(!input.may_list(&root.join("vendor/other/x.php")));
        assert!(!input.may_list(&root.join(".rustphp/workspace.json")));
        assert!(!input.may_list(&root.join("node_modules/x/a.php")));
        assert!(!input.may_list(&root.parent().unwrap().join("config/settings.json")));
        let (index, _) = PhpIndex::build(&input, &TokenScanner, None);
        let change = |path: &str, structural: bool| PhpChangedPath {
            path: root.join(path),
            structural,
        };
        let unchanged = [
            change("src/A.php", false),
            change("notes.txt", false),
            change("src", false),
            change(".rustphp/tasks.json", true),
            change("vendor/other/x.php", true),
            change("gone.tmp", true),
        ];
        assert!(matches!(
            index.update_paths(&input, &TokenScanner, &unchanged),
            PhpIndexUpdate::Unchanged
        ));

        // One file rewritten, one created, one removed, one directory
        // removed, changes in vendor code and in ignored places.
        write(
            &root.join("src/A.php"),
            "<?php namespace App; class A {} class A2 {}",
        );
        write(
            &root.join("src/New.php"),
            "<?php namespace App; class Fresh {}",
        );
        std::fs::remove_file(root.join("src/sub/B.php")).unwrap();
        std::fs::remove_dir_all(root.join("src/old")).unwrap();
        write(
            &root.join("vendor/acme/lib/src/V.php"),
            "<?php namespace Acme; class V {} class W {}",
        );
        write(&root.join("vendor/other/x.php"), "<?php class Unlisted {}");
        write(&root.join("node_modules/x/a.php"), "<?php class Ignored {}");
        let changes = [
            change("src/A.php", false),
            change("src/New.php", true),
            change("src/sub/B.php", true),
            change("src/old", true),
            change("vendor/acme/lib/src/V.php", false),
            change("vendor/other/x.php", true),
            change("node_modules/x/a.php", true),
        ];
        let PhpIndexUpdate::Updated(updated, stats) =
            index.update_paths(&input, &TokenScanner, &changes)
        else {
            panic!("the changes apply by path");
        };
        let (full, full_stats) = PhpIndex::build(&input, &TokenScanner, Some(&index));
        assert!(updated.same_files(&full));
        assert_eq!(stats, full_stats);
        assert_eq!(stats.scanned, 3);
        let filter = PhpIndexFilter::default();
        assert!(updated.class("App\\A2", &filter).is_some());
        assert!(updated.class("App\\Fresh", &filter).is_some());
        assert!(updated.class("Acme\\W", &filter).is_some());
        assert!(updated.class("App\\B", &filter).is_none());
        assert!(updated.class("App\\C", &filter).is_none());
        assert!(updated.class("Unlisted", &filter).is_none());

        // A new directory may bring any number of files: walk.
        write(
            &root.join("src/added/D.php"),
            "<?php namespace App; class D {}",
        );
        assert!(matches!(
            updated.update_paths(&input, &TokenScanner, &[change("src/added", true)]),
            PhpIndexUpdate::Full
        ));
        // ... but not a directory that only reports a change inside it, or
        // a new directory no root lists.
        assert!(matches!(
            updated.update_paths(
                &input,
                &TokenScanner,
                &[change("src/added", false), change("node_modules/x", true)]
            ),
            PhpIndexUpdate::Unchanged
        ));
    }

    #[test]
    fn duplicate_classes_prefer_project_then_vendor_and_refresh_rescans_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("src/Model.php"),
            "<?php\nnamespace App;\nclass Model {}\nfunction helper() {}\n",
        );
        write(
            &root.join("vendor/acme/lib/src/Model.php"),
            "<?php\nnamespace App;\nclass Model { public function vendored() {} }\n",
        );
        write(
            &root.join("vendor/acme/lib/src/Other.php"),
            "<?php\nnamespace Acme;\nclass Other {}\nconst LIMIT = 3;\n",
        );
        write(&root.join("node_modules/x/a.php"), "<?php class Ignored {}");
        let input = PhpIndexInput {
            roots: vec![
                PhpRoot {
                    path: root.join("vendor/acme/lib/src"),
                    origin: PhpOrigin::Vendor("acme/lib".into()),
                },
                PhpRoot {
                    path: root.to_path_buf(),
                    origin: PhpOrigin::Project,
                },
            ],
            excluded: vec![root.join("vendor")],
            max_file_size: None,
            shared: None,
        };
        let (index, stats) = PhpIndex::build(&input, &TokenScanner, None);
        assert_eq!((stats.files, stats.scanned), (3, 3));
        let filter = PhpIndexFilter::default();
        let models = index.classes("\\app\\MODEL", &filter);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].file.origin, PhpOrigin::Project);
        assert_eq!(models[1].file.origin, PhpOrigin::Vendor("acme/lib".into()));
        assert_eq!(index.functions("App\\Helper", &filter).len(), 1);
        assert_eq!(index.constants("Acme\\LIMIT", &filter).len(), 1);
        assert!(index.constants("Acme\\limit", &filter).is_empty());
        assert!(index.class("Ignored", &filter).is_none());
        assert!(
            index.members("App\\Model", &filter).is_empty(),
            "the project declaration wins"
        );
        let found = index.search("mod", PhpSymbolKind::is_class_like, &filter, 10);
        assert_eq!(found.len(), 1, "one row per FQN");
        assert_eq!(found[0].file.origin, PhpOrigin::Project);

        // Persist, change one file, refresh: only that file is scanned.
        let saved = root.join("cache/index.gz");
        index.save(&saved).unwrap();
        let loaded = PhpIndex::load(&saved).unwrap();
        assert_eq!(loaded.symbol_count(), index.symbol_count());
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(
            &root.join("vendor/acme/lib/src/Other.php"),
            "<?php\nnamespace Acme;\nclass Renamed {}\n",
        );
        let (index, stats) = PhpIndex::build(&input, &TokenScanner, Some(&loaded));
        assert_eq!(stats.scanned, 1);
        assert!(index.class("Acme\\Renamed", &filter).is_some());
        assert!(index.class("Acme\\Other", &filter).is_none());
    }

    #[test]
    fn stub_filters_hide_disabled_extensions_and_unavailable_versions() {
        let mut index = PhpIndex::default();
        index.insert(
            PathBuf::from("stubs/standard/a.php"),
            PhpOrigin::Stub("standard".into()),
            super::super::extract::scan(
                &crate::php::stubs::expand_stub_names("<?php\n#[@AVAILABLE@(from: '8.0')]\nfunction str_contains() {}\n#[@AVAILABLE@(to: '7.4')]\nfunction each() {}\n"),
            ),
        );
        index.insert(
            PathBuf::from("stubs/redis/r.php"),
            PhpOrigin::Stub("redis".into()),
            super::super::extract::scan("<?php class Redis {}"),
        );
        let php74 = PhpIndexFilter {
            extensions: Some(["standard".to_string()].into()),
            language_level: Some((7, 4)),
        };
        assert!(index.functions("str_contains", &php74).is_empty());
        assert_eq!(index.functions("each", &php74).len(), 1);
        assert!(index.class("Redis", &php74).is_none());
        let php84 = PhpIndexFilter {
            extensions: Some(["standard".to_string(), "redis".to_string()].into()),
            language_level: Some((8, 4)),
        };
        assert_eq!(index.functions("str_contains", &php84).len(), 1);
        assert!(index.functions("each", &php84).is_empty());
        assert!(index.class("redis", &php84).is_some());
    }

    #[test]
    fn php_src_until_is_exclusive_and_selects_the_correct_variant() {
        let mut index = PhpIndex::default();
        index.insert(
            PathBuf::from("stubs/standard/variants.php"),
            PhpOrigin::Stub("standard".into()),
            super::super::extract::scan(
                r"<?php
#[\Since('8.0')]
#[\Until('8.4')]
function variant(int $old) {}
#[\Since('8.4')]
function variant(string $new) {}
",
            ),
        );
        for (level, line) in [((8, 3), 3), ((8, 4), 5), ((8, 5), 5)] {
            let hits = index.functions(
                "variant",
                &PhpIndexFilter {
                    extensions: None,
                    language_level: Some(level),
                },
            );
            assert_eq!(hits.len(), 1, "{level:?}");
            assert_eq!(hits[0].symbol.line, line);
        }
    }

    #[test]
    fn psr4_and_psr0_rules_give_expected_files() {
        let rules = vec![
            NamespaceRule {
                prefix: "App".into(),
                dir: PathBuf::from("/p/app"),
                psr0: false,
            },
            NamespaceRule {
                prefix: "App\\Tests".into(),
                dir: PathBuf::from("/p/tests"),
                psr0: false,
            },
            NamespaceRule {
                prefix: "Twig_".into(),
                dir: PathBuf::from("/p/lib"),
                psr0: true,
            },
        ];
        assert_eq!(
            expected_class_paths("\\App\\Tests\\Unit\\FooTest", &rules),
            [
                PathBuf::from("/p/tests/Unit/FooTest.php"),
                PathBuf::from("/p/app/Tests/Unit/FooTest.php")
            ]
        );
        assert_eq!(
            expected_class_paths("Twig_Node_Expression", &rules),
            [PathBuf::from("/p/lib/Twig/Node/Expression.php")]
        );
        assert!(expected_class_paths("Application\\X", &rules).is_empty());
    }
    #[test]
    fn nested_compound_phars_are_discovered_once_cached_and_respect_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let archive = root.join("nested/packages/tools.phar.tar");
        let excluded = root.join("ignored");
        std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&excluded).unwrap();
        std::fs::write(
            &archive,
            super::super::phar::tests_support::build_tar_phar(&[(
                "src/Runner.php",
                "<?php namespace Tool; class Runner {}",
            )]),
        )
        .unwrap();
        std::fs::write(
            excluded.join("skip.phar.tar"),
            super::super::phar::tests_support::build_tar_phar(&[(
                "src/Skipped.php",
                "<?php class Skipped {}",
            )]),
        )
        .unwrap();
        let input = PhpIndexInput {
            roots: vec![
                PhpRoot {
                    path: root.into(),
                    origin: PhpOrigin::Project,
                },
                PhpRoot {
                    path: archive.clone(),
                    origin: PhpOrigin::Phar(archive.clone()),
                },
            ],
            excluded: vec![excluded],
            ..Default::default()
        };
        let (index, _) = PhpIndex::build(&input, &super::super::parse_scan::ParserScanner, None);
        let filter = PhpIndexFilter::default();
        let hits = index.classes("Tool\\Runner", &filter);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].file.path,
            PathBuf::from(super::super::phar::phar_url(&archive, "src/Runner.php"))
        );
        assert!(matches!(&hits[0].file.origin, PhpOrigin::Phar(path) if path == &archive));
        assert!(index.class("Skipped", &filter).is_none());
        let cache = root.join("index.cache.json.gz");
        index.save(&cache).unwrap();
        let restored = PhpIndex::load(&cache).unwrap();
        let (warm, stats) = PhpIndex::build(
            &input,
            &super::super::parse_scan::ParserScanner,
            Some(&restored),
        );
        assert_eq!(stats.scanned, 0);
        assert!(warm.class("Tool\\Runner", &filter).is_some());
    }
}

#[cfg(test)]
#[path = "namespace_tests.rs"]
mod namespace_tests;
