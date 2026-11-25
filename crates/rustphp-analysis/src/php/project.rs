//! The PHP project model for headless use (`rustphp inspect`, `rustphp
//! lsp`, the quality corpus): which roots Composer autoload, the include
//! path, Phar archives and the bundled reference-ide-stubs contribute, the index
//! built from them (persisted per project and refreshed by file stamps), and
//! a [`PhpDb`] over it. The IDE keeps its own background service with the
//! same plan (`rustphp_ui::php_index`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustphp_index::php::{
    stubs, NamespaceRule, ParserScanner, PhpIndex, PhpIndexFilter, PhpIndexInput, PhpIndexStats,
    PhpOrigin, PhpRoot,
};
use rustphp_project::php::composer_autoload::{AutoloadOrigin, ProjectAutoload};
use rustphp_project::php::PhpProjectSettings;
use rustphp_semantic::php::db::{IndexHandle, IndexSource};
use rustphp_semantic::php::PhpDb;

/// Roots, filter and namespace rules of a project.
#[derive(Clone, Debug, Default)]
pub struct ProjectPlan {
    pub input: PhpIndexInput,
    pub filter: PhpIndexFilter,
    /// PSR-4 / PSR-0 rules, project first.
    pub rules: Vec<NamespaceRule>,
}

/// Plans the index of `root` (composer.json, installed packages, generated
/// autoload maps, `.rustphp/php.xml`, Phar archives, stubs unpacked into
/// `stub_cache`). `shared_dirs` hold shared index bundles.
pub fn plan(
    root: &Path,
    excluded: &[PathBuf],
    stub_cache: &Path,
    shared_dirs: &[PathBuf],
) -> ProjectPlan {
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
        Err(error) => log::warn!("reference-ide-stubs: {error}"),
    }
    for dir in settings.stub_dir_paths(root) {
        roots.push(PhpRoot {
            path: dir,
            origin: PhpOrigin::Stub("custom".into()),
        });
    }
    let (major, minor) = settings.effective_level(root).version();
    let filter = PhpIndexFilter {
        extensions: Some(
            settings
                .effective_extensions(bundled_extensions(), &detected)
                .into_iter()
                .collect(),
        ),
        language_level: Some((major as u8, minor as u8)),
    };
    let level = filter.language_level.map(|(a, b)| format!("{a}.{b}"));
    let shared = rustphp_index::php::PhpSharedSet::load(shared_dirs, level.as_deref());
    ProjectPlan {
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

/// Extensions with bundled reference-ide-stubs (read from the bundle once).
fn bundled_extensions() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(stubs::extensions)
}

/// A built project index.
pub struct ProjectIndex {
    pub root: PathBuf,
    pub index: Arc<PhpIndex>,
    pub plan: ProjectPlan,
    pub stats: PhpIndexStats,
    pub elapsed: Duration,
}

/// `<cache>/php/<hash of the project root>.json.gz` (the IDE's location).
pub fn cache_file(cache_dir: &Path, root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    cache_dir
        .join("php")
        .join(format!("{:016x}.json.gz", hasher.finish()))
}

impl ProjectIndex {
    /// Builds (or refreshes the persisted) index of `root` with the cache
    /// under `cache_dir` (`None`: in memory only, stubs in a temporary dir).
    pub fn build(
        root: &Path,
        cache_dir: Option<&Path>,
        previous: Option<&PhpIndex>,
    ) -> ProjectIndex {
        let started = Instant::now();
        let fallback = std::env::temp_dir().join("rustphp-php-stubs");
        let stub_cache = cache_dir.map_or(fallback, |d| d.join("stubs"));
        let shared_dirs: Vec<PathBuf> = cache_dir
            .map(|d| d.join("shared-php"))
            .into_iter()
            .collect();
        let plan = plan(root, &[], &stub_cache, &shared_dirs);
        let file = cache_dir.map(|d| cache_file(d, root));
        let loaded = match (&file, previous) {
            (Some(f), None) => PhpIndex::load(f),
            _ => None,
        };
        let (index, stats) =
            PhpIndex::build(&plan.input, &ParserScanner, previous.or(loaded.as_ref()));
        if let Some(file) = &file {
            if stats.scanned > 0 || loaded.is_none() && previous.is_none() {
                if let Err(error) = index.save(file) {
                    log::warn!("Cannot save the PHP index {}: {error}", file.display());
                }
            }
        }
        ProjectIndex {
            root: root.to_path_buf(),
            index: Arc::new(index),
            plan,
            stats,
            elapsed: started.elapsed(),
        }
    }

    /// A semantic database over the index.
    pub fn db(&self) -> PhpDb {
        let handle: Arc<dyn IndexHandle> = self.index.clone();
        let db = PhpDb::new(Arc::new(IndexSource {
            index: handle,
            filter: self.plan.filter.clone(),
        }));
        // Headless analysis is an explicit read-only project request; helper
        // metadata still requires its persisted Laravel admission policy.
        db.set_model_helper_policy(
            rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy::from_project(
                &self.root, true,
            ),
        );
        db
    }

    /// The project's own PHP files (not vendor, stubs or include paths).
    pub fn project_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .index
            .files()
            .iter()
            .filter(|f| matches!(f.origin, PhpOrigin::Project))
            .map(|f| f.path.clone())
            .collect();
        files.sort();
        files
    }

    /// A fingerprint of every declaration in the index: cached analysis
    /// results of a file stay valid while it and this fingerprint match.
    pub fn declarations_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = rustc_hash::FxHasher::default();
        for file in self.index.files() {
            file.path.hash(&mut hasher);
            file.namespaces.hash(&mut hasher);
            for symbol in &file.symbols {
                symbol.fqn.hash(&mut hasher);
                symbol.extends.hash(&mut hasher);
                symbol.implements.hash(&mut hasher);
                symbol.uses.hash(&mut hasher);
            }
            file.mtime.hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// The default cache directory of headless runs: `RUSTPHP_CONFIG_DIR/index`
/// when set, else `<platform cache>/rustphp/index` (shared with the IDE).
pub fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUSTPHP_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("index"));
    }
    dirs::cache_dir().map(|d| d.join("rustphp").join("index"))
}
