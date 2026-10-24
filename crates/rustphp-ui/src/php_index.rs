//! The project's PHP symbol index (roadmap "Autoload-aware project index",
//! "PHP runtime stubs", "Phar support"): which roots Composer autoload, the
//! include path, Phar archives and the bundled/custom stubs contribute, built
//! off the UI thread, persisted under the index directory and refreshed by
//! file stamps after file-system changes.

use rustphp_core::{TaskHandle, TaskManager};
use rustphp_index::php::{
    stubs, NamespaceRule, ParserScanner, PhpIndex, PhpIndexFilter, PhpIndexInput, PhpIndexStats,
    PhpOrigin, PhpRoot,
};
use rustphp_project::php::composer_autoload::{AutoloadOrigin, ProjectAutoload};
use rustphp_project::php::PhpProjectSettings;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// Extensions with bundled rustphp-stubs (unpacked once per process).
pub fn stub_extensions() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(stubs::extensions)
}

/// Whether `root` looks like a PHP project worth indexing.
pub fn is_php_project(root: &Path) -> bool {
    root.join("composer.json").is_file()
        || rustphp_project::php::project_settings::settings_path(root).is_file()
        || ["", "src", "public", "app"].iter().any(|dir| {
            std::fs::read_dir(root.join(dir))
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| rustphp_index::php::index::is_php_path(&entry.path()))
        })
}

fn version_of(level: rustphp_project::php::PhpLanguageLevel) -> (u8, u8) {
    let (major, minor) = level.version();
    (major as u8, minor as u8)
}

/// Roots, filter and rules for `root` (reads composer.json, installed.json,
/// generated autoload maps and `.rustphp/php.xml`; unpacks the stubs into
/// `stub_cache` once).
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
        let origin = if dir
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("phar"))
        {
            PhpOrigin::Phar(dir.clone())
        } else {
            PhpOrigin::IncludePath
        };
        roots.push(PhpRoot { path: dir, origin });
    }
    // Phar archives shipped in the project (tools/, bin/, the root).
    for dir in ["", "tools", "bin", "build"] {
        for entry in std::fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("phar"))
                && path.is_file()
            {
                roots.push(PhpRoot {
                    origin: PhpOrigin::Phar(path.clone()),
                    path,
                });
            }
        }
    }
    match stubs::materialize(stub_cache) {
        Ok(dir) => roots.extend(stubs::stub_roots(&dir)),
        Err(error) => log::warn!("rustphp-stubs: {error}"),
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
                .effective_extensions(&detected)
                .into_iter()
                .collect(),
        ),
        language_level: Some(version_of(settings.effective_level(root))),
    };
    PhpIndexPlan {
        input: PhpIndexInput {
            roots,
            excluded,
            max_file_size: None,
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
}

/// Plans, refreshes (reusing `previous` or the persisted index) and saves.
pub fn build(
    root: &Path,
    excluded: &[PathBuf],
    cache_dir: &Path,
    previous: Option<&PhpIndex>,
) -> PhpIndexBuild {
    let started = Instant::now();
    let plan = plan(root, excluded, &cache_dir.join("stubs"));
    let file = cache_file(cache_dir, root);
    let loaded = if previous.is_none() {
        PhpIndex::load(&file)
    } else {
        None
    };
    let (index, stats) = PhpIndex::build(&plan.input, &ParserScanner, previous.or(loaded.as_ref()));
    // Persist what changed (or a first index); an unchanged refresh skips the write.
    if stats.scanned > 0 || (previous.is_none() && loaded.is_none()) {
        if let Err(error) = index.save(&file) {
            log::warn!("Cannot save the PHP index {}: {error}", file.display());
        }
    }
    PhpIndexBuild {
        index,
        stats,
        plan,
        elapsed: started.elapsed(),
    }
}

/// `<cache>/php/<hash of the project root>.json.gz`.
pub fn cache_file(cache_dir: &Path, root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    cache_dir
        .join("php")
        .join(format!("{:016x}.json.gz", hasher.finish()))
}

/// The index for the open project, kept current in the background.
#[derive(Default)]
pub struct PhpIndexService {
    root: Option<PathBuf>,
    excluded: Vec<PathBuf>,
    current: Option<Arc<PhpIndexBuild>>,
    job: Option<(PathBuf, TaskHandle<PhpIndexBuild>)>,
    dirty_since: Option<Instant>,
    generation: u64,
    /// Modification times of `.rustphp/php.xml` and `composer.json`: Settings ›
    /// PHP (include path, PHP Runtime, language level) and Composer changes.
    inputs: Vec<Option<std::time::SystemTime>>,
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

impl PhpIndexService {
    /// Follows the open project; a new root starts a build.
    pub fn sync(&mut self, root: Option<&Path>, excluded: impl Iterator<Item = PathBuf>) {
        let root = root
            .filter(|root| is_php_project(root))
            .map(Path::to_path_buf);
        let excluded: Vec<PathBuf> = excluded.collect();
        if root != self.root {
            self.root = root;
            self.current = None;
            self.job = None;
            self.inputs = Vec::new();
            self.generation += 1;
            self.dirty_since = self.root.as_ref().map(|_| Instant::now() - DEBOUNCE);
        } else if excluded != self.excluded {
            self.dirty_since = Some(Instant::now());
        }
        self.excluded = excluded;
        if let Some(root) = &self.root {
            let inputs = input_stamps(root);
            if inputs != self.inputs {
                if !self.inputs.is_empty() {
                    self.dirty_since = Some(Instant::now());
                }
                self.inputs = inputs;
            }
        }
    }

    /// File-system changes in the project: refresh after a short pause.
    pub fn files_changed(&mut self) {
        if self.root.is_some() {
            self.dirty_since = Some(Instant::now());
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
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
                    if let Ok(build) = result {
                        log::info!(
                            "PHP index: {} files ({} scanned), {} symbols in {:?}",
                            build.stats.files,
                            build.stats.scanned,
                            build.stats.symbols,
                            build.elapsed
                        );
                        self.current = Some(Arc::new(build));
                        self.generation += 1;
                        updated = true;
                    }
                }
            }
        }
        let due = self
            .dirty_since
            .is_some_and(|since| since.elapsed() >= DEBOUNCE);
        if due && self.job.is_none() {
            if let Some(root) = self.root.clone() {
                self.dirty_since = None;
                let excluded = self.excluded.clone();
                let cache = cache_dir.to_path_buf();
                let previous = self.current.clone();
                let job_root = root.clone();
                let handle =
                    TaskManager::global()
                        .task("Indexing PHP sources")
                        .spawn(move |progress| {
                            let build = build(
                                &job_root,
                                &excluded,
                                &cache,
                                previous.as_ref().map(|build| &build.index),
                            );
                            progress.check()?;
                            Ok(build)
                        });
                self.job = Some((root, handle));
            }
        }
        updated
    }

    pub fn current(&self) -> Option<Arc<PhpIndexBuild>> {
        self.current.clone()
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
        assert!(origin("Memcached").is_none(), "memcached is not enabled");
        assert!(build.plan.rules.iter().any(|rule| rule.prefix == "App"));
        // The persisted index makes the next session's first build cheap.
        let again = super::build(&root, &[root.join("legacy")], &cache, None);
        assert_eq!(again.stats.scanned, 0);
        assert_eq!(again.stats.symbols, build.stats.symbols);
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
}
