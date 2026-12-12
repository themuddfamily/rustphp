//! The project's PHP symbol index (roadmap "Autoload-aware project index",
//! "PHP runtime stubs", "Phar support"): which roots Composer autoload, the
//! include path, Phar archives and the bundled/custom stubs contribute, built
//! off the UI thread, persisted under the index directory and refreshed by
//! file stamps after file-system changes.

use rustphp_core::{TaskHandle, TaskManager};
use rustphp_index::php::{
    stubs, NamespaceRule, ParserScanner, PhpChangedPath, PhpIndex, PhpIndexFilter, PhpIndexInput,
    PhpIndexStats, PhpIndexUpdate, PhpOrigin, PhpRoot,
};
use rustphp_project::php::composer_autoload::{AutoloadOrigin, ProjectAutoload};
use rustphp_project::php::PhpProjectSettings;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `<index dir>/shared-php`: PHP shared index bundles generated locally.
pub const SHARED_DIR: &str = "shared-php";

/// A burst of file changes is indexed this long after its last change.
const DEBOUNCE: Duration = Duration::from_millis(800);

/// Everything one build needs, collected on the worker.
#[derive(Clone, Debug, Default)]
pub struct PhpIndexPlan {
    pub input: PhpIndexInput,
    pub filter: PhpIndexFilter,
    /// PSR-4 / PSR-0 rules, project first (for expected class locations).
    pub rules: Vec<NamespaceRule>,
}

/// Extensions with bundled PHP stubs (unpacked once per process).
pub fn stub_extensions() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(stubs::extensions)
}

/// Whether `root` looks like a PHP project worth indexing.
pub fn is_php_project(root: &Path) -> bool {
    const DIRS: [&str; 4] = ["", "src", "public", "app"];
    if root.join("composer.json").is_file()
        || rustphp_project::php::project_settings::settings_path(root).is_file()
    {
        return true;
    }
    // Listing the directories is the slow part, and this is asked every
    // frame: the answer stands while none of them changed (adding or
    // removing an entry updates a directory's modification time).
    type Scanned = (PathBuf, Vec<Option<std::time::SystemTime>>, bool);
    static SCANNED: std::sync::Mutex<Vec<Scanned>> = std::sync::Mutex::new(Vec::new());
    let stamps: Vec<_> = DIRS
        .iter()
        .map(|dir| {
            std::fs::metadata(root.join(dir))
                .and_then(|m| m.modified())
                .ok()
        })
        .collect();
    let mut scanned = SCANNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, php)) = scanned
        .iter()
        .find(|(scanned_root, scanned_stamps, _)| scanned_root == root && *scanned_stamps == stamps)
    {
        return *php;
    }
    let php = DIRS.iter().any(|dir| {
        std::fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| rustphp_index::php::index::is_php_path(&entry.path()))
    });
    scanned.retain(|(scanned_root, _, _)| scanned_root != root);
    // A coarse timestamp (a second on some file systems) misses a change in
    // the same tick: recently changed directories are listed again.
    let settled = std::time::SystemTime::now() - std::time::Duration::from_secs(2);
    if stamps.iter().flatten().any(|stamp| *stamp > settled) {
        return php;
    }
    if scanned.len() >= 16 {
        scanned.remove(0);
    }
    scanned.push((root.to_path_buf(), stamps, php));
    php
}

fn version_of(level: rustphp_project::php::PhpLanguageLevel) -> (u8, u8) {
    let (major, minor) = level.version();
    (major as u8, minor as u8)
}

/// Roots, filter and rules for `root` (reads composer.json, installed.json,
/// generated autoload maps and `.rustphp/php.xml`; unpacks the stubs into
/// `stub_cache` once).
/// The wp-config.php of an enabled WordPress integration when no root
/// already covers it (installation outside the project, or the config in the
/// parent directory of a project that is the installation).
fn wordpress_config_root(root: &Path, roots: &[PhpRoot]) -> Option<PhpRoot> {
    let cms = rustphp_semantic::php::cms::CmsSettings::load(root);
    if !cms.wordpress_enabled(root) {
        return None;
    }
    let install = cms.wordpress_install(root)?;
    let config = rustphp_project::php::wordpress_config::locate(
        &install,
        &std::collections::BTreeMap::new(),
    )?;
    (!roots.iter().any(|r| config.starts_with(&r.path))).then_some(PhpRoot {
        path: config,
        origin: PhpOrigin::IncludePath,
    })
}

pub fn plan(root: &Path, excluded: &[PathBuf], stub_cache: &Path) -> PhpIndexPlan {
    let settings = PhpProjectSettings::load(root);
    let autoload = ProjectAutoload::load(root);
    let mut roots = vec![PhpRoot {
        path: root.to_path_buf(),
        origin: PhpOrigin::Project,
    }];
    let mut excluded = excluded.to_vec();
    let mut rules = Vec::new();
    let mut detected = Vec::new();
    if let Some(autoload) = &autoload {
        // Vendor code is indexed per package, by its autoload rules (not its
        // tests or tooling); the project walk skips the vendor directory.
        excluded.push(autoload.project.vendor_dir.clone());
        detected.extend(autoload.project.required_extensions.iter().cloned());
        for (origin, rules_of) in autoload.sources() {
            let origin = match origin {
                AutoloadOrigin::Project => PhpOrigin::Project,
                AutoloadOrigin::Package(name) => PhpOrigin::Vendor(name),
            };
            for (list, psr0) in [(&rules_of.psr4, false), (&rules_of.psr0, true)] {
                for rule in list {
                    rules.push(NamespaceRule {
                        prefix: rule.prefix.clone(),
                        dir: rule.path.clone(),
                        psr0,
                    });
                    if origin != PhpOrigin::Project {
                        roots.push(PhpRoot {
                            path: rule.path.clone(),
                            origin: origin.clone(),
                        });
                    }
                }
            }
            if origin != PhpOrigin::Project {
                for path in rules_of.classmap.iter().chain(&rules_of.files) {
                    roots.push(PhpRoot {
                        path: path.clone(),
                        origin: origin.clone(),
                    });
                }
            }
        }
        // `composer dump-autoload --optimize` class maps and files outside
        // the declared rules (merge plugins, path repositories).
        for path in autoload
            .generated
            .classmap
            .iter()
            .map(|(_, path)| path)
            .chain(&autoload.generated.files)
        {
            let origin = match autoload.package_of(path) {
                Some(package) => PhpOrigin::Vendor(package.name.clone()),
                None if path.starts_with(root) => PhpOrigin::Project,
                None => continue,
            };
            roots.push(PhpRoot {
                path: path.clone(),
                origin,
            });
        }
        for dir in &autoload.project.include_path {
            roots.push(PhpRoot {
                path: dir.clone(),
                origin: PhpOrigin::IncludePath,
            });
        }
    }
    for dir in settings.include_path_dirs(root) {
        let origin = if rustphp_index::php::phar::is_phar_path(&dir) {
            PhpOrigin::Phar(dir.clone())
        } else {
            PhpOrigin::IncludePath
        };
        roots.push(PhpRoot { path: dir, origin });
    }
    // WordPress loads wp-config.php from the installation or the directory
    // above it: index it when it is outside every root so its `define()`
    // constants (DB_*, WP_DEBUG, …) are declared for completion, navigation
    // and the undefined-constant inspection.
    if let Some(config) = wordpress_config_root(root, &roots) {
        roots.push(config);
    }
    // Phar archives shipped in the project (tools/, bin/, the root).
    for dir in ["", "tools", "bin", "build"] {
        for entry in std::fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if rustphp_index::php::phar::is_phar_path(&path) && path.is_file() {
                roots.push(PhpRoot {
                    origin: PhpOrigin::Phar(path.clone()),
                    path,
                });
            }
        }
    }
    if let Some(policy) =
        rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy::from_project(root, false)
    {
        for path in policy.files {
            if path.is_file() && !roots.iter().any(|r| r.path == path) {
                roots.push(PhpRoot {
                    path,
                    origin: PhpOrigin::Project,
                });
            }
        }
    }
    match stubs::materialize(stub_cache) {
        Ok(dir) => roots.extend(stubs::stub_roots(&dir)),
        Err(error) => log::warn!("bundled PHP stubs: {error}"),
    }
    for dir in settings.stub_dir_paths(root) {
        roots.push(PhpRoot {
            path: dir,
            origin: PhpOrigin::Stub("custom".into()),
        });
    }
    let filter = PhpIndexFilter {
        extensions: Some(
            settings
                .effective_extensions(stub_extensions(), &detected)
                .into_iter()
                .collect(),
        ),
        language_level: Some(version_of(settings.effective_level(root))),
    };
    // Shared index bundles for this PHP version (stubs) and any packages.
    let level = filter
        .language_level
        .map(|(major, minor)| format!("{major}.{minor}"));
    let mut shared_dirs = vec![stub_cache.parent().unwrap_or(stub_cache).join(SHARED_DIR)];
    shared_dirs.extend(crate::symbol_index::builtin_bundle_dirs());
    let shared = rustphp_index::php::PhpSharedSet::load(&shared_dirs, level.as_deref());
    PhpIndexPlan {
        input: PhpIndexInput {
            roots,
            excluded,
            max_file_size: None,
            shared: (!shared.is_empty()).then(|| Arc::new(shared)),
        },
        filter,
        rules,
    }
}

/// A finished build.
pub struct PhpIndexBuild {
    pub index: PhpIndex,
    pub stats: PhpIndexStats,
    pub plan: PhpIndexPlan,
    pub elapsed: Duration,
    /// Subtype edges, built on first use (hierarchies, gutter icons).
    graph: std::sync::OnceLock<rustphp_index::php::TypeGraph>,
}

impl PhpIndexBuild {
    pub fn graph(&self) -> &rustphp_index::php::TypeGraph {
        self.graph
            .get_or_init(|| rustphp_index::php::TypeGraph::build(&self.index, &self.plan.filter))
    }
}

/// Composer packages "Generate PHP shared indexes" bundles by default
/// (`vendor/*` patterns allowed).
pub const POPULAR_PACKAGES: &[&str] = &[
    "laravel/framework",
    "symfony/*",
    "doctrine/*",
    "phpunit/phpunit",
    "nesbot/carbon",
    "guzzlehttp/guzzle",
    "monolog/monolog",
];

fn popular(name: &str) -> bool {
    POPULAR_PACKAGES
        .iter()
        .any(|pattern| match pattern.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => name == *pattern,
        })
}

/// Generates PHP shared index bundles into `<cache>/shared-php`: the stubs
/// for each of `php_versions` and the project's installed packages (only the
/// popular ones unless `all_packages`). Returns `(file, files indexed)`.
pub fn export_shared(
    root: &Path,
    cache_dir: &Path,
    php_versions: &[String],
    all_packages: bool,
) -> Result<Vec<(PathBuf, usize)>, String> {
    export_shared_with_excludes(root, cache_dir, php_versions, all_packages, &[])
}

pub fn export_shared_with_excludes(
    root: &Path,
    cache_dir: &Path,
    php_versions: &[String],
    all_packages: bool,
    excluded: &[PathBuf],
) -> Result<Vec<(PathBuf, usize)>, String> {
    let out_dir = cache_dir.join(SHARED_DIR);
    let mut written = Vec::new();
    let stubs_dir = stubs::materialize(&cache_dir.join("stubs")).map_err(|e| e.to_string())?;
    for version in php_versions {
        let bundle = rustphp_index::php::PhpSharedIndex::export(
            rustphp_core::php_names::BUNDLED_STUBS,
            stubs::BUNDLE_ID.trim(),
            Some(version),
            &stubs_dir,
            &ParserScanner,
        );
        let count = bundle.entries.len();
        written.push((bundle.save(&out_dir).map_err(|e| e.to_string())?, count));
    }
    let autoload = ProjectAutoload::load(root);
    let project_name = std::fs::read_to_string(root.join("composer.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json["name"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "project".into())
        });
    let mut project_excluded = excluded.to_vec();
    project_excluded.push(
        autoload
            .as_ref()
            .map(|autoload| autoload.project.vendor_dir.clone())
            .unwrap_or_else(|| root.join("vendor")),
    );
    let bundle = rustphp_index::php::PhpSharedIndex::export_project(
        &format!("{project_name}/project"),
        "local",
        root,
        &project_excluded,
        &ParserScanner,
    );
    if !bundle.entries.is_empty() {
        let count = bundle.entries.len();
        written.push((
            bundle.save(&out_dir).map_err(|error| error.to_string())?,
            count,
        ));
    }
    if let Some(autoload) = autoload {
        for package in &autoload.packages {
            if !all_packages && !popular(&package.name) {
                continue;
            }
            let version = package.version.clone().unwrap_or_else(|| "unknown".into());
            let bundle = rustphp_index::php::PhpSharedIndex::export(
                &package.name,
                &version,
                None,
                &package.dir,
                &ParserScanner,
            );
            if bundle.entries.is_empty() {
                continue;
            }
            let count = bundle.entries.len();
            written.push((bundle.save(&out_dir).map_err(|e| e.to_string())?, count));
        }
    }
    Ok(written)
}

/// Plans, refreshes (reusing `previous` or the persisted index) and saves.
pub fn build(
    root: &Path,
    excluded: &[PathBuf],
    cache_dir: &Path,
    previous: Option<&PhpIndex>,
) -> PhpIndexBuild {
    let (build, persist) = build_unsaved(root, excluded, cache_dir, previous);
    if persist {
        save(&build, cache_dir, root);
    }
    build
}

/// [`build`] without the write; the flag tells whether the cache file is
/// older than the result (something was scanned, or there was no cache).
fn build_unsaved(
    root: &Path,
    excluded: &[PathBuf],
    cache_dir: &Path,
    previous: Option<&PhpIndex>,
) -> (PhpIndexBuild, bool) {
    let started = Instant::now();
    let plan = plan(root, excluded, &cache_dir.join("stubs"));
    let loaded = if previous.is_none() {
        PhpIndex::load(&cache_file(cache_dir, root))
    } else {
        None
    };
    let (index, stats) = PhpIndex::build(&plan.input, &ParserScanner, previous.or(loaded.as_ref()));
    // Persist what changed (or a first index); an unchanged refresh skips the write.
    let persist = stats.scanned > 0 || (previous.is_none() && loaded.is_none());
    (
        PhpIndexBuild {
            index,
            stats,
            plan,
            elapsed: started.elapsed(),
            graph: Default::default(),
        },
        persist,
    )
}

fn save(build: &PhpIndexBuild, cache_dir: &Path, root: &Path) {
    let file = cache_file(cache_dir, root);
    if let Err(error) = build.index.save(&file) {
        log::warn!("Cannot save the PHP index {}: {error}", file.display());
    }
}

/// Whether two plans list, filter and resolve the same way.
fn same_plan(a: &PhpIndexPlan, b: &PhpIndexPlan) -> bool {
    let shared = |plan: &PhpIndexPlan| plan.input.shared.as_ref().map(|set| set.names.clone());
    a.input.roots == b.input.roots
        && a.input.excluded == b.input.excluded
        && a.input.max_file_size == b.input.max_file_size
        && shared(a) == shared(b)
        && a.filter == b.filter
        && a.rules == b.rules
}

/// What a background refresh found.
enum Refresh {
    /// The published index is still exact: nothing is published, so no
    /// consumer recomputes what it derived from the index.
    Unchanged,
    /// A new index, and whether the cache file is older than it.
    Built(Box<PhpIndexBuild>, bool),
}

/// A refresh after file-system changes: only the reported paths when that is
/// enough (`changes`), otherwise a walk of the roots. The subtype graph of
/// a new index is built here, not by the first frame that draws gutter icons
/// from it (tens of milliseconds for a large project).
fn refresh(
    root: &Path,
    excluded: &[PathBuf],
    cache_dir: &Path,
    previous: Option<&PhpIndexBuild>,
    changes: Option<&[PhpChangedPath]>,
) -> Refresh {
    let result = refresh_index(root, excluded, cache_dir, previous, changes);
    if let Refresh::Built(build, _) = &result {
        build.graph();
    }
    result
}

fn refresh_index(
    root: &Path,
    excluded: &[PathBuf],
    cache_dir: &Path,
    previous: Option<&PhpIndexBuild>,
    changes: Option<&[PhpChangedPath]>,
) -> Refresh {
    let started = Instant::now();
    if let (Some(previous), Some(changes)) = (previous, changes) {
        match previous
            .index
            .update_paths(&previous.plan.input, &ParserScanner, changes)
        {
            PhpIndexUpdate::Unchanged => return Refresh::Unchanged,
            PhpIndexUpdate::Updated(index, stats) => {
                return Refresh::Built(
                    Box::new(PhpIndexBuild {
                        index,
                        stats,
                        plan: previous.plan.clone(),
                        elapsed: started.elapsed(),
                        graph: Default::default(),
                    }),
                    true,
                )
            }
            PhpIndexUpdate::Full => {}
        }
    }
    let (build, persist) = build_unsaved(
        root,
        excluded,
        cache_dir,
        previous.map(|build| &build.index),
    );
    match previous {
        Some(previous)
            if build.stats.scanned == 0
                && build.stats.from_shared == 0
                && same_plan(&build.plan, &previous.plan)
                && build.index.same_files(&previous.index) =>
        {
            crate::deferred_drop::drop_in_background(build);
            Refresh::Unchanged
        }
        // Files came or went without a scan: the cache is stale as well.
        Some(_) => Refresh::Built(Box::new(build), true),
        None => Refresh::Built(Box::new(build), persist),
    }
}

/// More reported paths than this in one burst: walk the roots instead.
const MAX_PENDING_PATHS: usize = 512;

/// `<cache>/php/<hash of the project root>.json.gz`.
pub fn cache_file(cache_dir: &Path, root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    cache_dir
        .join("php")
        .join(format!("{:016x}.json.gz", hasher.finish()))
}

/// Bundles written by [`export_shared`] (`(file, files indexed)`) or an error.
type ExportResult = Result<Vec<(PathBuf, usize)>, String>;

/// The index for the open project, kept current in the background.
#[derive(Default)]
pub struct PhpIndexService {
    root: Option<PathBuf>,
    excluded: Vec<PathBuf>,
    current: Option<Arc<PhpIndexBuild>>,
    job: Option<(PathBuf, TaskHandle<Refresh>)>,
    dirty_since: Option<Instant>,
    /// The pending refresh has to walk the roots (settings, Composer or
    /// exclusions changed, a caller asked); otherwise only `pending_paths`.
    pending_full: bool,
    /// Watcher-reported paths the pending refresh reads again.
    pending_paths: Vec<PhpChangedPath>,
    /// The published index being written to the cache, off the build job: a
    /// large index takes seconds to serialize, and consumers need not wait.
    save: Option<TaskHandle<()>>,
    /// The published index is newer than the cache file.
    unsaved: bool,
    generation: u64,
    /// Modification times of `.rustphp/php.xml` and `composer.json`: Settings ›
    /// PHP (include path, PHP Runtime, language level) and Composer changes.
    inputs: Vec<Option<std::time::SystemTime>>,
    /// "Generate PHP shared indexes" running in the background.
    export: Option<TaskHandle<ExportResult>>,
    /// Outcome of the last export, for Settings › Tools › Shared Indexes.
    pub export_message: Option<String>,
}

fn input_stamps(root: &Path) -> Vec<Option<std::time::SystemTime>> {
    [
        rustphp_project::php::project_settings::settings_path(root),
        root.join("composer.json"),
        root.join("vendor/composer/installed.json"),
    ]
    .iter()
    .map(|path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    })
    .collect()
}

/// `path` is below `root` when letter case is ignored (and not otherwise).
fn below_ignoring_case(path: &Path, root: &Path) -> bool {
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    !path.starts_with(root) && lower(path).starts_with(lower(root))
}

impl PhpIndexService {
    /// Follows the open project; a new root starts a build.
    pub fn sync(&mut self, root: Option<&Path>, excluded: impl Iterator<Item = PathBuf>) {
        let root = root
            .filter(|root| is_php_project(root))
            .map(Path::to_path_buf);
        let excluded: Vec<PathBuf> = excluded.collect();
        if root != self.root {
            self.root = root;
            if let Some(old) = self.current.take() {
                crate::deferred_drop::drop_in_background(old);
            }
            // The previous project's build is never published; stop it at its
            // next check instead of leaving it to compete with the new build.
            if let Some((_, job)) = self.job.take() {
                job.cancel();
            }
            self.inputs = Vec::new();
            self.generation += 1;
            self.dirty_since = self.root.as_ref().map(|_| Instant::now() - DEBOUNCE);
            self.pending_full = true;
            self.pending_paths.clear();
            self.unsaved = false;
        } else if excluded != self.excluded {
            self.dirty_since = Some(Instant::now());
            self.pending_full = true;
        }
        self.excluded = excluded;
        if let Some(root) = &self.root {
            let inputs = input_stamps(root);
            if inputs != self.inputs {
                if !self.inputs.is_empty() {
                    self.dirty_since = Some(Instant::now());
                    self.pending_full = true;
                }
                self.inputs = inputs;
            }
        }
    }

    /// Something the index depends on changed in a way not described by
    /// paths (settings, bundles, a watcher that lost events): walk the roots
    /// again after a short pause.
    pub fn files_changed(&mut self) {
        if self.root.is_some() {
            self.dirty_since = Some(Instant::now());
            self.pending_full = true;
        }
    }

    /// The file watcher reported these paths (`true`: created, removed or
    /// renamed). Paths no index root can list (the IDE's settings directory,
    /// `.rustphp`, `.git`) start nothing; the others are read again after a
    /// short pause, without walking the roots.
    pub fn paths_changed(&mut self, changes: impl IntoIterator<Item = (PathBuf, bool)>) {
        let Some(root) = &self.root else {
            return;
        };
        let mut relevant = false;
        for (path, structural) in changes {
            let path = rustphp_core::vfs::without_verbatim_prefix(path);
            // Before the first index the roots are unknown: decided when the
            // refresh starts.
            if let Some(current) = &self.current {
                if !current.plan.input.may_list(&path) {
                    // Windows compares names without case; a differently
                    // spelled path below the project is not applied by path.
                    if cfg!(windows) && below_ignoring_case(&path, root) {
                        self.pending_full = true;
                        relevant = true;
                    }
                    continue;
                }
            }
            relevant = true;
            if self.pending_paths.len() < MAX_PENDING_PATHS {
                self.pending_paths.push(PhpChangedPath { path, structural });
            } else {
                self.pending_full = true;
            }
        }
        if relevant {
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Whether the published index is still being written to the cache.
    pub fn saving(&self) -> bool {
        self.save.is_some() || self.unsaved
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Pending refreshes are dumb mode too: the last published snapshot is
    /// usable for partial queries but may be stale until the job completes.
    pub fn is_dumb(&self) -> bool {
        self.root.is_some() && (self.job.is_some() || self.dirty_since.is_some())
    }

    pub fn is_stale(&self) -> bool {
        self.current.is_some() && self.is_dumb()
    }

    /// Starts a due build and collects a finished one; true when a new index
    /// is available.
    pub fn maintain(&mut self, cache_dir: &Path) -> bool {
        let mut updated = false;
        if let Some((root, job)) = self.job.as_mut() {
            if let Some(result) = job.try_result() {
                let root = root.clone();
                self.job = None;
                if Some(&root) == self.root.as_ref() {
                    if let Ok(Refresh::Built(build, persist)) = result {
                        log::info!(
                            "PHP index: {} files ({} scanned, {} from shared indexes), {} symbols in {:?}",
                            build.stats.files,
                            build.stats.scanned,
                            build.stats.from_shared,
                            build.stats.symbols,
                            build.elapsed
                        );
                        // The old build is often freed with this: off the
                        // UI thread (a large project's index is huge).
                        if let Some(old) = self.current.replace(Arc::from(build)) {
                            crate::deferred_drop::drop_in_background(old);
                        }
                        self.unsaved |= persist;
                        self.generation += 1;
                        updated = true;
                    }
                }
            }
        }
        if self
            .save
            .as_mut()
            .is_some_and(|save| save.try_result().is_some())
        {
            self.save = None;
        }
        if self.unsaved && self.save.is_none() && self.job.is_none() {
            if let (Some(root), Some(build)) = (self.root.clone(), self.current.clone()) {
                self.unsaved = false;
                let cache = cache_dir.to_path_buf();
                self.save = Some(
                    TaskManager::global()
                        .task("Saving the PHP index")
                        .hidden()
                        .cancellable(false)
                        .spawn(move |_| {
                            save(&build, &cache, &root);
                            Ok(())
                        }),
                );
            }
        }
        let due = self
            .dirty_since
            .is_some_and(|since| since.elapsed() >= DEBOUNCE);
        if due && self.job.is_none() {
            if let Some(root) = self.root.clone() {
                self.dirty_since = None;
                let previous = self.current.clone();
                let full = std::mem::take(&mut self.pending_full) || previous.is_none();
                let mut changes = std::mem::take(&mut self.pending_paths);
                if let Some(previous) = &previous {
                    changes.retain(|change| previous.plan.input.may_list(&change.path));
                }
                // Paths reported before the first index that no root lists.
                if !full && changes.is_empty() {
                    return updated;
                }
                let excluded = self.excluded.clone();
                let cache = cache_dir.to_path_buf();
                let job_root = root.clone();
                let handle =
                    TaskManager::global()
                        .task("Indexing PHP sources")
                        .spawn(move |progress| {
                            let result = refresh(
                                &job_root,
                                &excluded,
                                &cache,
                                previous.as_deref(),
                                (!full).then_some(changes.as_slice()),
                            );
                            progress.check()?;
                            Ok(result)
                        });
                self.job = Some((root, handle));
            }
        }
        updated
    }

    /// Starts generating shared bundles (stubs for `php_versions`, the
    /// project's popular or all packages) into `<cache>/shared-php`.
    pub fn start_export(
        &mut self,
        cache_dir: &Path,
        php_versions: Vec<String>,
        all_packages: bool,
    ) {
        let Some(root) = self.root.clone() else {
            self.export_message = Some("Open a PHP project first".into());
            return;
        };
        if self.export.is_some() {
            return;
        }
        let cache = cache_dir.to_path_buf();
        let excluded = self
            .current
            .as_ref()
            .map(|build| build.plan.input.excluded.clone())
            .unwrap_or_default();
        self.export_message = Some("Generating PHP shared indexes…".into());
        self.export = Some(
            TaskManager::global()
                .task("Generating PHP shared indexes")
                .spawn(move |_| {
                    Ok(export_shared_with_excludes(
                        &root,
                        &cache,
                        &php_versions,
                        all_packages,
                        &excluded,
                    ))
                }),
        );
    }

    pub fn exporting(&self) -> bool {
        self.export.is_some()
    }

    /// Collects a finished export; the next build uses the new bundles.
    pub fn poll_export(&mut self) {
        let Some(result) = self.export.as_mut().and_then(|job| job.try_result()) else {
            return;
        };
        self.export = None;
        self.export_message = Some(match result {
            Ok(Ok(written)) => {
                self.dirty_since = Some(Instant::now() - DEBOUNCE);
                format!(
                    "Wrote {} PHP shared index bundle(s), {} files",
                    written.len(),
                    written.iter().map(|(_, files)| files).sum::<usize>()
                )
            }
            Ok(Err(error)) => error,
            Err(error) => format!("{error:?}"),
        });
    }

    pub fn current(&self) -> Option<Arc<PhpIndexBuild>> {
        self.current.clone()
    }

    /// Never hand a snapshot to a query for another just-opened project,
    /// even before the next UI index tick has called [`Self::sync`].
    pub fn current_for(&self, root: Option<&Path>) -> Option<Arc<PhpIndexBuild>> {
        (self.root.as_deref() == root)
            .then(|| self.current())
            .flatten()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The directory listing behind the answer is kept while the listed
    /// directories are unchanged; adding a PHP file is seen at once.
    #[test]
    fn php_project_detection_follows_directory_changes() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("readme.txt"), "").unwrap();
        let backdate = |dir: &Path| {
            let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            // Windows opens a directory handle only with backup semantics, and setting
            // its times needs attribute-write access.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
                options
                    .read(false)
                    .access_mode(FILE_WRITE_ATTRIBUTES)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            }
            options.open(dir).unwrap().set_modified(past).unwrap();
        };
        backdate(root.path());
        assert!(!is_php_project(root.path()));
        assert!(!is_php_project(root.path()), "cached answer");
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/index.php"), "<?php").unwrap();
        backdate(root.path());
        backdate(&root.path().join("src"));
        assert!(is_php_project(root.path()), "src changed: listed again");
        std::fs::remove_file(root.path().join("src/index.php")).unwrap();
        assert!(!is_php_project(root.path()));
    }

    #[test]
    fn cold_canceled_and_warm_php_projects_never_publish_the_previous_root() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        for (root, class) in [(&first, "First"), (&second, "Second")] {
            write(
                &root.join("composer.json"),
                "{\"autoload\":{\"psr-4\":{\"App\\\\\":\"src/\"}}}",
            );
            write(
                &root.join("src/Type.php"),
                &format!("<?php namespace App; class {class} {{}}"),
            );
        }
        let cache = dir.path().join("cache");
        let mut service = PhpIndexService::default();
        service.sync(Some(&first), std::iter::empty());
        assert!(service.is_dumb());
        assert!(!service.is_stale());
        assert!(service.current().is_none());
        service.maintain(&cache);
        assert!(service.busy());
        service.sync(Some(&second), std::iter::empty());
        assert!(service.current().is_none());
        assert!(service.is_dumb());
        // Two cold builds (the canceled one may still be unpacking stubs) on a
        // loaded host: bound the wait generously; publication order is what
        // this test checks, not build speed.
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            service.maintain(&cache);
            if service.current().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "PHP index did not publish the new project"
            );
            std::thread::yield_now();
        }
        let build = service.current().unwrap();
        assert!(service.current_for(Some(&first)).is_none());
        assert!(service.current_for(Some(&second)).is_some());
        assert!(build
            .index
            .class("App\\Second", &build.plan.filter)
            .is_some());
        assert!(build
            .index
            .class("App\\First", &build.plan.filter)
            .is_none());
        assert!(!service.is_dumb());
        // The cache is written after publication, off the build job.
        let deadline = Instant::now() + Duration::from_secs(120);
        while service.saving() {
            service.maintain(&cache);
            assert!(Instant::now() < deadline, "PHP index was not saved");
            std::thread::yield_now();
        }

        let mut warm = PhpIndexService::default();
        warm.sync(Some(&second), std::iter::empty());
        let deadline = Instant::now() + Duration::from_secs(120);
        while warm.current().is_none() {
            warm.maintain(&cache);
            assert!(Instant::now() < deadline, "warm PHP index did not load");
            std::thread::yield_now();
        }
        assert_eq!(warm.current().unwrap().stats.scanned, 0);
        warm.files_changed();
        assert!(warm.is_stale());
        assert!(warm
            .current()
            .unwrap()
            .index
            .class("App\\Second", &build.plan.filter)
            .is_some());
        warm.sync(None, std::iter::empty());
        assert!(warm.current().is_none());
        assert!(!warm.is_dumb());
    }

    /// Runs the service until it is neither refreshing nor waiting to.
    fn settle(service: &mut PhpIndexService, cache: &Path) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while service.is_dumb() {
            service.maintain(cache);
            assert!(Instant::now() < deadline, "PHP index did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn refreshes_follow_reported_paths_and_publish_only_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        write(
            &root.join("composer.json"),
            "{\"autoload\":{\"psr-4\":{\"App\\\\\":\"src/\"}}}",
        );
        write(
            &root.join("src/Type.php"),
            "<?php namespace App; class Type {}",
        );
        let cache = dir.path().join("cache");
        let mut service = PhpIndexService::default();
        service.sync(Some(&root), std::iter::empty());
        settle(&mut service, &cache);
        let generation = service.generation();
        let first = service.current().unwrap();

        // The IDE's own state, its settings directory and version-control
        // data are not index input: nothing starts.
        write(&root.join(".rustphp/tasks.json"), "{}");
        write(&dir.path().join("config/settings.json"), "{}");
        service.paths_changed([
            (root.join(".rustphp/tasks.json"), true),
            (root.join(".rustphp"), false),
            (dir.path().join("config/settings.json"), true),
            (root.join(".git/index.lock"), true),
        ]);
        assert!(!service.is_dumb());

        // A reported file whose content is what the index holds, and a walk
        // that finds nothing new, publish nothing: consumers keep what they
        // derived from this generation.
        service.paths_changed([(root.join("src/Type.php"), false)]);
        assert!(service.is_dumb());
        settle(&mut service, &cache);
        service.files_changed();
        settle(&mut service, &cache);
        assert_eq!(service.generation(), generation);
        assert!(Arc::ptr_eq(&first, &service.current().unwrap()));

        // A changed file is read again without a walk of the roots.
        write(
            &root.join("src/Type.php"),
            "<?php namespace App; class Type {} class Other {}",
        );
        write(
            &root.join("src/Unreported.php"),
            "<?php namespace App; class Unreported {}",
        );
        service.paths_changed([(root.join("src/Type.php"), false)]);
        settle(&mut service, &cache);
        let build = service.current().unwrap();
        assert_eq!(service.generation(), generation + 1);
        assert_eq!(build.stats.scanned, 1);
        assert!(build
            .index
            .class("App\\Other", &build.plan.filter)
            .is_some());
        assert!(
            build
                .index
                .class("App\\Unreported", &build.plan.filter)
                .is_none(),
            "only the reported path was read"
        );

        // A new directory is walked.
        write(
            &root.join("src/Sub/Deep.php"),
            "<?php namespace App\\Sub; class Deep {}",
        );
        service.paths_changed([(root.join("src/Sub"), true)]);
        settle(&mut service, &cache);
        let build = service.current().unwrap();
        assert!(build
            .index
            .class("App\\Sub\\Deep", &build.plan.filter)
            .is_some());
        assert!(build
            .index
            .class("App\\Unreported", &build.plan.filter)
            .is_some());

        // The refreshed index reaches the cache.
        let deadline = Instant::now() + Duration::from_secs(120);
        while service.saving() {
            service.maintain(&cache);
            assert!(Instant::now() < deadline, "PHP index was not saved");
            std::thread::yield_now();
        }
        let saved = PhpIndex::load(&cache_file(&cache, &root)).unwrap();
        assert!(saved.same_files(&service.current().unwrap().index));
    }

    #[test]
    fn plan_indexes_wp_config_outside_a_wordpress_plugin_project() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("wp");
        write(
            &install.join("wp-includes/version.php"),
            "<?php\n$wp_version = '7.1';\n",
        );
        // WordPress also reads wp-config.php one directory above the core.
        write(
            &dir.path().join("wp-config.php"),
            "<?php\ndefine( 'DB_NAME', 'site' );\ndefine( 'WP_DEBUG', true );\n$table_prefix = 'wp_';\n",
        );
        let root = install.join("wp-content/plugins/demo");
        write(
            &root.join("demo.php"),
            "<?php\n/*\n * Plugin Name: Demo\n */\necho DB_NAME;\n",
        );
        let cache = dir.path().join("cache");
        let constants = |build: &PhpIndexBuild| {
            build
                .index
                .constants("DB_NAME", &build.plan.filter)
                .iter()
                .map(|hit| hit.file.origin.clone())
                .collect::<Vec<_>>()
        };
        let enabled = build(&root, &[], &cache, None);
        assert_eq!(constants(&enabled), vec![PhpOrigin::IncludePath]);
        assert_eq!(
            enabled
                .index
                .constants("WP_DEBUG", &enabled.plan.filter)
                .len(),
            1
        );
        // A disabled integration does not reach outside the project.
        let mut cms = rustphp_semantic::php::cms::CmsSettings::default();
        cms.wordpress.enabled = Some(false);
        cms.save(&root).unwrap();
        let disabled = build(&root, &[], &cache, None);
        assert!(constants(&disabled).is_empty());
    }

    #[test]
    fn plan_indexes_project_vendor_autoload_include_path_phar_and_stubs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        write(
            &root.join("composer.json"),
            r#"{"require":{"ext-redis":"*"},"autoload":{"psr-4":{"App\\":"app/"}}}"#,
        );
        write(
            &root.join("app/Models/User.php"),
            "<?php\nnamespace App\\Models;\nclass User {}\n",
        );
        write(
            &root.join("vendor/composer/installed.json"),
            r#"{"packages":[{"name":"acme/lib","install-path":"../acme/lib","autoload":{"psr-4":{"Acme\\":"src/"},"files":["helpers.php"]}}]}"#,
        );
        write(
            &root.join("vendor/acme/lib/src/Client.php"),
            "<?php\nnamespace Acme;\nclass Client {}\n",
        );
        write(
            &root.join("vendor/acme/lib/helpers.php"),
            "<?php\nfunction acme_helper() {}\n",
        );
        write(
            &root.join("vendor/acme/lib/tests/ClientTest.php"),
            "<?php\nclass ClientTest {}\n",
        );
        write(&root.join("legacy/Old.php"), "<?php\nclass Old {}\n");
        std::fs::write(
            root.join("tools.phar"),
            rustphp_index::php::phar::tests_support::build_phar(&[(
                "src/Tool.php",
                "<?php namespace Tool; class Runner {}",
                true,
            )]),
        )
        .unwrap();
        let mut settings = PhpProjectSettings::default();
        settings.add_include_path(&root, &dir.path().join("shared"));
        settings.save(&root).unwrap();
        write(
            &dir.path().join("shared/Pear.php"),
            "<?php\nclass Pear_Thing {}\n",
        );
        let cache = dir.path().join("cache");
        let build = build(&root, &[root.join("legacy")], &cache, None);
        let index = &build.index;
        let filter = &build.plan.filter;
        let origin = |fqn: &str| index.class(fqn, filter).map(|hit| hit.file.origin.clone());
        assert_eq!(origin("App\\Models\\User"), Some(PhpOrigin::Project));
        assert_eq!(
            origin("Acme\\Client"),
            Some(PhpOrigin::Vendor("acme/lib".into()))
        );
        assert_eq!(index.functions("acme_helper", filter).len(), 1);
        assert_eq!(
            origin("ClientTest"),
            None,
            "vendor tests are not autoloaded"
        );
        assert_eq!(origin("Old"), None, "excluded");
        assert_eq!(origin("Pear_Thing"), Some(PhpOrigin::IncludePath));
        assert!(matches!(origin("Tool\\Runner"), Some(PhpOrigin::Phar(_))));
        assert!(matches!(origin("ArrayIterator"), Some(PhpOrigin::Stub(_))));
        assert!(
            origin("Redis").is_some(),
            "ext-redis is required by composer.json"
        );
        // Every bundled stub extension is on by default:
        // PDO resolves on a project without `ext-pdo` (Laravel).
        assert!(matches!(origin("PDO"), Some(PhpOrigin::Stub(_))));
        assert!(
            origin("Memcached").is_some(),
            "bundled extensions are enabled"
        );
        assert!(build.plan.rules.iter().any(|rule| rule.prefix == "App"));
        // The persisted index makes the next session's first build cheap.
        let again = super::build(&root, &[root.join("legacy")], &cache, None);
        assert_eq!(again.stats.scanned, 0);
        assert_eq!(again.stats.symbols, build.stats.symbols);
        // PHP Runtime can switch a bundled extension off.
        let mut runtime = PhpProjectSettings::load(&root);
        runtime.extensions.insert("memcached".into(), false);
        runtime.save(&root).unwrap();
        let disabled = super::plan(&root, &[root.join("legacy")], &cache);
        assert!(again.index.class("Memcached", &disabled.filter).is_none());
        assert!(again.index.class("PDO", &disabled.filter).is_some());
        assert!(again.index.files().iter().any(|file| {
            file.origin == PhpOrigin::Project && file.path == root.join("app/Models/User.php")
        }));
    }

    #[test]
    fn shared_index_export_includes_the_project_sources() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        write(
            &root.join("composer.json"),
            r#"{"name": "demo/app", "autoload": {"psr-4": {"App\\": "src/"}}}"#,
        );
        write(
            &root.join("src/User.php"),
            "<?php\nnamespace App;\nclass User {}\n",
        );
        let cache = tempfile::tempdir().unwrap();
        let written = export_shared(&root, cache.path(), &[], false).unwrap();
        let names: Vec<String> = written
            .iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(
            written.iter().any(|(p, files)| *files == 1
                && p.file_name().unwrap().to_string_lossy().contains("project")),
            "{names:?}"
        );
    }

    #[test]
    fn shared_export_includes_plain_projects_and_honors_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plain");
        write(&root.join("entry.php"), "<?php function entry() {}");
        write(&root.join("legacy/Plain.inc"), "<?php class Plain {}");
        write(&root.join("skip/Skipped.php"), "<?php class Skipped {}");
        write(
            &root.join("vendor/acme/Library.php"),
            "<?php class Library {}",
        );
        let cache = tempfile::tempdir().unwrap();
        let written =
            export_shared_with_excludes(&root, cache.path(), &[], false, &[root.join("skip")])
                .unwrap();
        assert_eq!(written.len(), 1);
        let bundle = rustphp_index::php::PhpSharedIndex::load(&written[0].0).unwrap();
        let paths: Vec<_> = bundle
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(paths, ["entry.php", "legacy/Plain.inc"]);
    }

    /// Indexes a real Composer project and reports the timing:
    /// `RUSTPHP_PHP_INDEX_PROJECT=<laravel app> cargo test -p rustphp-ui real_composer_project -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a real Composer project (RUSTPHP_PHP_INDEX_PROJECT)"]
    fn real_composer_project_index_and_timing() {
        let root = PathBuf::from(std::env::var_os("RUSTPHP_PHP_INDEX_PROJECT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let cold = build(&root, &[], cache.path(), None);
        eprintln!(
            "cold: {} files, {} scanned, {} symbols, {:?}",
            cold.stats.files, cold.stats.scanned, cold.stats.symbols, cold.elapsed
        );
        let warm = build(&root, &[], cache.path(), None);
        eprintln!(
            "warm (persisted): {} files, {} scanned, {:?}",
            warm.stats.files, warm.stats.scanned, warm.elapsed
        );
        let refresh = build(&root, &[], cache.path(), Some(&warm.index));
        eprintln!("refresh (in memory): {:?}", refresh.elapsed);
        assert_eq!(warm.stats.scanned, 0);
        let index = &cold.index;
        let filter = &cold.plan.filter;
        for class in [
            "Illuminate\\Support\\Collection",
            "Illuminate\\Foundation\\Application",
            "Illuminate\\Http\\Request",
            "Symfony\\Component\\HttpFoundation\\Request",
            "App\\Models\\User",
            "Carbon\\Carbon",
        ] {
            let hit = index
                .class(class, filter)
                .unwrap_or_else(|| panic!("{class} not indexed"));
            eprintln!(
                "{class}: {} ({:?})",
                hit.file.path.display(),
                hit.file.origin
            );
        }
        assert!(
            !index.functions("collect", filter).is_empty(),
            "helpers.php via autoload files"
        );
        assert!(!index.functions("str_contains", filter).is_empty(), "stubs");
        let started = Instant::now();
        let found = index.search("Collection", |kind| kind.is_class_like(), filter, 50);
        eprintln!(
            "search 'Collection': {} hits in {:?}",
            found.len(),
            started.elapsed()
        );
        assert!(found.len() > 3);
        let expected = rustphp_index::php::expected_class_paths(
            "Illuminate\\Support\\Collection",
            &cold.plan.rules,
        );
        assert!(expected.iter().any(|path| path.is_file()), "{expected:?}");
    }

    /// Hierarchies, diagrams and shared indexes on a real Laravel project:
    /// `RUSTPHP_PHP_INDEX_PROJECT=<laravel app> cargo test -p rustphp-ui real_composer_hierarchies -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a real Composer project (RUSTPHP_PHP_INDEX_PROJECT)"]
    fn real_composer_hierarchies_diagrams_and_shared_indexes() {
        let root = PathBuf::from(std::env::var_os("RUSTPHP_PHP_INDEX_PROJECT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let cold = build(&root, &[], cache.path(), None);
        let (index, filter) = (&cold.index, &cold.plan.filter);
        let started = Instant::now();
        let graph = cold.graph();
        eprintln!("type graph: {:?}", started.elapsed());
        let model = graph
            .subtypes(index, filter, "Illuminate\\Database\\Eloquent\\Model")
            .unwrap();
        fn contains(item: &rustphp_index::php::HierarchyItem, fqn: &str) -> bool {
            item.fqn == fqn || item.children.iter().any(|child| contains(child, fqn))
        }
        assert!(
            contains(&model, "App\\Models\\User"),
            "User is an Eloquent model"
        );
        let up = graph
            .supertypes(index, filter, "Illuminate\\Support\\Collection")
            .unwrap();
        for parent in [
            "Illuminate\\Support\\Enumerable",
            "Illuminate\\Support\\Traits\\Macroable",
            "ArrayAccess",
        ] {
            assert!(contains(&up, parent), "{parent} above Collection");
        }
        let started = Instant::now();
        let methods =
            graph.method_hierarchy(index, filter, "Illuminate\\Support\\Collection", "map");
        eprintln!(
            "method hierarchy of Collection::map: {:?} in {:?}",
            methods.as_ref().map(|m| &m.fqn),
            started.elapsed()
        );
        assert!(methods.is_some());
        let overrides =
            graph.overriding_methods(index, filter, "Illuminate\\Support\\Collection", "map");
        eprintln!("overrides of Collection::map: {}", overrides.len());
        assert!(
            !overrides.is_empty(),
            "Eloquent\\Collection overrides map()"
        );
        let (classes, implementations, dependencies, _) = crate::app::php_diagram_for_tests(
            index,
            filter,
            &["Illuminate\\Support\\Collection".to_string()],
            60,
        );
        eprintln!(
            "diagram: {} classes, {} implementation and {} trait edges",
            classes.len(),
            implementations.len(),
            dependencies.len()
        );
        assert!(classes.len() > 3 && !implementations.is_empty() && !dependencies.is_empty());
        // Shared indexes: stubs for this PHP version and laravel/framework.
        let level = filter
            .language_level
            .map(|(a, b)| format!("{a}.{b}"))
            .unwrap();
        let started = Instant::now();
        let written = export_shared(&root, cache.path(), &[level], false).unwrap();
        eprintln!(
            "exported {} bundles in {:?}",
            written.len(),
            started.elapsed()
        );
        for (path, files) in &written {
            eprintln!(
                "  {} ({files} files, {} KB)",
                path.file_name().unwrap().to_string_lossy(),
                std::fs::metadata(path).unwrap().len() / 1024
            );
        }
        let fresh = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(fresh.path().join(SHARED_DIR)).unwrap();
        for (path, _) in &written {
            std::fs::copy(
                path,
                fresh
                    .path()
                    .join(SHARED_DIR)
                    .join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let shared = build(&root, &[], fresh.path(), None);
        eprintln!(
            "cold with shared indexes: {} files, {} scanned, {} from shared, {:?} (without: {:?})",
            shared.stats.files,
            shared.stats.scanned,
            shared.stats.from_shared,
            shared.elapsed,
            cold.elapsed
        );
        assert!(shared.stats.from_shared > 1000);
        // The stubs bundle holds only what PHP {level} has; everything a
        // lookup can see is the same as without bundles.
        let visible = |build: &PhpIndexBuild| -> usize {
            build
                .index
                .files()
                .iter()
                .map(|file| {
                    file.symbols
                        .iter()
                        .filter(|symbol| {
                            build
                                .plan
                                .filter
                                .admits(&rustphp_index::php::PhpHit { symbol, file })
                        })
                        .count()
                })
                .sum()
        };
        assert_eq!(visible(&shared), visible(&cold));
    }

    /// Library and runtime bundle acceptance on a real Composer project: the
    /// `laravel/framework` bundle and the runtime stubs bundle for the
    /// project's PHP version are each generated, loaded on their own and
    /// consumed by a cold build, which then reports the same declarations as
    /// a scan for the files they cover.
    /// `RUSTPHP_PHP_INDEX_PROJECT=<laravel app> cargo test -p rustphp-ui real_shared_library_and_runtime -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a real Composer project (RUSTPHP_PHP_INDEX_PROJECT)"]
    fn real_shared_library_and_runtime_stub_bundles() {
        let root = PathBuf::from(std::env::var_os("RUSTPHP_PHP_INDEX_PROJECT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let cold = build(&root, &[], cache.path(), None);
        let (index, filter) = (&cold.index, &cold.plan.filter);
        let level = filter
            .language_level
            .map(|(a, b)| format!("{a}.{b}"))
            .unwrap();
        let written =
            export_shared(&root, cache.path(), std::slice::from_ref(&level), false).unwrap();
        let bundle_named = |prefix: &str| {
            written
                .iter()
                .map(|(path, _)| path)
                .find(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(prefix)
                })
                .unwrap_or_else(|| panic!("no {prefix} bundle in {written:?}"))
                .clone()
        };
        let library = bundle_named("laravel+framework@");
        let runtime = bundle_named(&format!("{}@", rustphp_core::php_names::BUNDLED_STUBS));
        assert!(runtime
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&format!("-php{level}.")));
        let symbols_of = |path: &Path| {
            let file = index
                .files()
                .iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("{} not indexed", path.display()));
            let mut names: Vec<String> = file
                .symbols
                .iter()
                .filter(|symbol| filter.admits(&rustphp_index::php::PhpHit { symbol, file }))
                .map(|symbol| symbol.fqn.clone())
                .collect();
            names.sort();
            names
        };
        let collection = index
            .class("Illuminate\\Support\\Collection", filter)
            .unwrap()
            .file
            .path
            .clone();
        // The runtime declaration (vendor polyfills declare it too).
        let str_contains = index
            .functions("str_contains", filter)
            .into_iter()
            .find(|hit| matches!(hit.file.origin, PhpOrigin::Stub(_)))
            .unwrap()
            .file
            .path
            .clone();
        for (bundle, sample, fqn) in [
            (&library, &collection, "Illuminate\\Support\\Collection"),
            (&runtime, &str_contains, "str_contains"),
        ] {
            let loaded = rustphp_index::php::PhpSharedIndex::load(bundle).unwrap();
            let entries = loaded.entries.len();
            let set = rustphp_index::php::PhpSharedSet::new(vec![loaded], Some(&level));
            assert!(
                set.declarations(&std::fs::read(sample).unwrap()).is_some(),
                "{} covers {}",
                bundle.display(),
                sample.display()
            );
            // A fresh cache holding only this bundle.
            let fresh = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(fresh.path().join(SHARED_DIR)).unwrap();
            std::fs::copy(
                bundle,
                fresh
                    .path()
                    .join(SHARED_DIR)
                    .join(bundle.file_name().unwrap()),
            )
            .unwrap();
            let shared = build(&root, &[], fresh.path(), None);
            eprintln!(
                "{}: {entries} entries; cold build took {} files from it, scanned {}",
                bundle.file_name().unwrap().to_string_lossy(),
                shared.stats.from_shared,
                shared.stats.scanned
            );
            assert!(
                shared.stats.from_shared * 2 > entries,
                "most bundle files are used"
            );
            assert!(
                shared.index.class(fqn, &shared.plan.filter).is_some()
                    || !shared.index.functions(fqn, &shared.plan.filter).is_empty(),
                "{fqn}"
            );
            // Runtime stubs are materialized inside the (fresh) cache.
            let expected = sample
                .strip_prefix(cache.path())
                .map(|relative| fresh.path().join(relative))
                .unwrap_or_else(|_| sample.to_path_buf());
            let file = shared
                .index
                .files()
                .iter()
                .find(|file| file.path == expected)
                .unwrap_or_else(|| panic!("{} not indexed", expected.display()));
            let mut names: Vec<String> = file
                .symbols
                .iter()
                .filter(|symbol| {
                    shared
                        .plan
                        .filter
                        .admits(&rustphp_index::php::PhpHit { symbol, file })
                })
                .map(|symbol| symbol.fqn.clone())
                .collect();
            names.sort();
            assert_eq!(names, symbols_of(sample), "{}", sample.display());
        }
    }
}
