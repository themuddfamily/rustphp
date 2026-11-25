//! `rustphp inspect` for PHP files: the project index (Composer autoload,
//! vendor packages, reference-ide-stubs; persisted in the IDE's index cache), the
//! native PHP inspections (`rustphp_analysis::php`) with the inspection
//! profile, PHP syntax errors, and a per-file result cache keyed by the
//! file's content hash, the declarations of the whole index and the profile
//! (reruns of an unchanged project reuse every result).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use rustphp_analysis::inspections::infrastructure::Policy;
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};
use rustphp_semantic::php::PhpDb;
use serde::{Deserialize, Serialize};

// Bump when native inspection behavior changes without a package-version bump.
// Legacy caches must not hide newly implemented native rules on unchanged files.
const INSPECTION_CACHE_SCHEMA: &str = "php-native-inspections-2026-11-07";

/// The PHP side of an inspection run.
pub struct PhpInspector {
    pub project: ProjectIndex,
    pub db: PhpDb,
    pub policy: Option<Policy>,
    /// The effective PHP language level of the project.
    level: (u8, u8),
    unchecked_exceptions: Option<Vec<String>>,
    throws_depth: Option<u32>,
    cache: Option<ResultCache>,
}

/// PSR-4 roots of Project Structure (Sources roots with a package prefix),
/// as the IDE passes them; a project without Composer or prefixes is one
/// root without a prefix.
fn root_prefixes(root: &Path, has_composer: bool) -> Vec<(String, PathBuf)> {
    let model = rustphp_project::project::ProjectModel::load(root);
    let prefixes: Vec<(String, PathBuf)> = model
        .package_prefixes
        .iter()
        .map(|(dir, prefix)| (prefix.clone(), dir.clone()))
        .collect();
    if prefixes.is_empty() && !has_composer {
        return vec![(String::new(), root.to_path_buf())];
    }
    prefixes
}

/// Composer's vendor directory is library code (as in the IDE), whether or
/// not a `.gitignore` in a Git repository hides it from the walk.
pub fn exclude_composer_vendor(project: &Path, scope: &mut rustphp_project::ProjectScope) {
    if let Some(facts) = rustphp_analysis::php::composer::ComposerFacts::load(project) {
        if !scope.excluded.contains(&facts.vendor_dir) {
            scope.excluded.push(facts.vendor_dir.clone());
            scope.excluded.sort();
        }
    }
}

/// Cached diagnostics of one file.
#[derive(Serialize, Deserialize)]
struct CachedDiagnostic {
    start: u32,
    end: u32,
    severity: String,
    code: String,
    message: String,
}

struct ResultCache {
    dir: PathBuf,
    /// Index declarations + profile.
    context: String,
}

fn severity_name(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::WeakWarning => "weak",
        Severity::Info => "info",
        _ => "typo",
    }
}

fn severity_of(name: &str) -> Severity {
    match name {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        "weak" => Severity::WeakWarning,
        "info" => Severity::Info,
        _ => Severity::Typo,
    }
}

impl ResultCache {
    fn key(&self, text: &str) -> PathBuf {
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.context.as_bytes());
        hasher.update(&[0]);
        hasher.update(text.as_bytes());
        self.dir
            .join(format!("{}.json", &hasher.finalize().to_hex()[..32]))
    }

    fn get(&self, text: &str) -> Option<Vec<Diagnostic>> {
        let bytes = std::fs::read(self.key(text)).ok()?;
        let cached: Vec<CachedDiagnostic> = serde_json::from_slice(&bytes).ok()?;
        Some(
            cached
                .into_iter()
                .filter(|d| d.code != rustphp_analysis::php::project_unused::ID)
                .map(|c| {
                    Diagnostic::new(
                        TextRange::new(TextSize::new(c.start), TextSize::new(c.end)),
                        severity_of(&c.severity),
                        c.code.as_str(),
                        c.message,
                    )
                })
                .collect(),
        )
    }

    fn put(&self, text: &str, diagnostics: &[Diagnostic]) {
        let cached: Vec<CachedDiagnostic> = diagnostics
            .iter()
            .filter(|d| d.code != rustphp_analysis::php::project_unused::ID)
            .map(|d| CachedDiagnostic {
                start: d.range.start().into(),
                end: d.range.end().into(),
                severity: severity_name(d.severity).into(),
                code: d.code.to_string(),
                message: d.message.clone(),
            })
            .collect();
        if let Ok(json) = serde_json::to_vec(&cached) {
            let _ = std::fs::create_dir_all(&self.dir);
            let _ = std::fs::write(self.key(text), json);
        }
    }
}

impl PhpInspector {
    /// Indexes `project` (cache under `cache_dir`, `None`: no persistence
    /// and no result cache). `profile_key` identifies the profile settings.
    pub fn new(
        project: &Path,
        cache_dir: Option<&Path>,
        policy: Option<Policy>,
        profile_key: &str,
    ) -> PhpInspector {
        let index = ProjectIndex::build(project, cache_dir, None);
        let db = index.db();
        let cache = cache_dir.map(|dir| ResultCache {
            dir: dir.join("inspect-results"),
            context: format!(
                "{}:{}:{:016x}:{}:{}:{:?}",
                INSPECTION_CACHE_SCHEMA,
                env!("CARGO_PKG_VERSION"),
                index.declarations_fingerprint(),
                profile_key,
                project.display(),
                db.model_helper_policy()
            ),
        });
        let settings = rustphp_project::php::project_settings::PhpProjectSettings::load(project);
        let (major, minor) = settings.effective_level(project).version();
        PhpInspector {
            level: (major as u8, minor as u8),
            project: index,
            db,
            policy,
            unchecked_exceptions: None,
            throws_depth: None,
            cache,
        }
    }

    /// Applies persisted unchecked exception classes and separates cache entries
    /// even when the source, index declarations and named profile are unchanged.
    pub fn with_unchecked_exceptions(mut self, classes: Vec<String>) -> Self {
        if let Some(cache) = &mut self.cache {
            cache.context.push_str(":unchecked:");
            cache
                .context
                .push_str(&serde_json::to_string(&classes).expect("string list serializes"));
        }
        self.unchecked_exceptions = Some(classes);
        self
    }

    /// Separate persisted result caches by the effective PHPDoc call-tree depth.
    pub fn with_throws_depth(mut self, depth: u32) -> Self {
        let depth = depth.min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH);
        if let Some(cache) = &mut self.cache {
            cache.context.push_str(&format!(":throws-depth:{depth}"));
        }
        self.throws_depth = Some(depth);
        self
    }

    /// The diagnostics of one PHP file (syntax errors, then inspections,
    /// filtered by the policy).
    pub fn diagnostics(&self, path: &Path, text: &str) -> Vec<Diagnostic> {
        if let Some(cached) = self.cache.as_ref().and_then(|c| c.get(text)) {
            return cached;
        }
        let parse = rustphp_syntax::php::parse(text);
        let mut out: Vec<Diagnostic> = parse
            .errors()
            .iter()
            .map(|d| {
                let mut d = d.clone();
                d.code = "PhpSyntaxError".into();
                d
            })
            .collect();
        if out.is_empty() {
            let composer = rustphp_analysis::php::composer::ComposerFacts::load(&self.project.root)
                .map(std::sync::Arc::new);
            let mut problems = rustphp_analysis::php::inspect_with(
                &self.db,
                path,
                &rustphp_analysis::php::Options {
                    unchecked_exceptions: self.unchecked_exceptions.clone(),
                    throws_depth: self.throws_depth,
                    // The project's language level, as in the IDE (explode()
                    // returns `array` from PHP 8.0, not `array|false`).
                    level: Some(self.level),
                    root_prefixes: root_prefixes(&self.project.root, composer.is_some()),
                    composer,
                    ..Default::default()
                },
            );
            problems.retain(|p| {
                rustphp_analysis::php::registry::enabled_by_default(p.diagnostic.code.as_str())
                    || self
                        .policy
                        .as_ref()
                        .is_some_and(|policy| policy.rule(p.diagnostic.code.as_str()).is_some())
            });
            if let Some(policy) = &self.policy {
                policy.apply(path, &mut problems);
            }
            out.extend(problems.into_iter().map(|p| p.diagnostic));
        }
        out.retain(|d| d.code != rustphp_analysis::php::project_unused::ID);
        if let Some(cache) = &self.cache {
            cache.put(text, &out);
        }
        out
    }
}

/// A whole-workspace declaration graph belongs to one CLI batch. It is never
/// attached to diagnostics() or its per-file ResultCache.
pub struct ProjectUnusedBatch {
    capture: rustphp_analysis::php::project_unused_capture::Capture,
    scope: rustphp_project::ProjectScope,
    problems: Vec<(PathBuf, rustphp_analysis::inspections::Problem)>,
}
impl ProjectUnusedBatch {
    pub fn prepare(
        workspace: &rustphp_project::WorkspaceSnapshot,
        policy: Option<&Policy>,
        token: &rustphp_core::CancellationToken,
    ) -> Result<Option<Self>, String> {
        use rustphp_analysis::php::{project_unused, project_unused_capture};
        let scope = workspace.scope();
        if !project_unused_capture::enabled(policy, &scope.root) {
            return Ok(None);
        }
        if !workspace.warnings.is_empty() {
            return Err(format!("Project-wide unused declaration analysis unavailable: workspace roots are incomplete: {}",workspace.warnings.join("; ")));
        }
        let capture = project_unused_capture::capture(&scope, BTreeMap::new(), token)
            .map_err(|e| format!("Project-wide unused declaration analysis unavailable: {e}"))?;
        let analysis = project_unused::inspect_snapshot_detailed(&capture.snapshot, token)
            .map_err(|reason| {
                format!(
                    "Project-wide unused declaration analysis unavailable: {}",
                    match reason {
                        project_unused::UnavailableReason::IncompleteAuthority =>
                            "incomplete project or external-reference authority",
                        project_unused::UnavailableReason::InvalidSnapshot =>
                            "invalid captured project inputs",
                        project_unused::UnavailableReason::ParseErrors =>
                            "PHP parse errors prevent a complete declaration graph",
                        project_unused::UnavailableReason::Cancelled => "cancelled",
                        project_unused::UnavailableReason::Budget =>
                            "project graph budget exceeded",
                        project_unused::UnavailableReason::DynamicExposure =>
                            "dynamic references prevent a complete declaration graph",
                    }
                )
            })?;
        Ok(Some(Self {
            capture,
            scope,
            problems: analysis.problems,
        }))
    }
    pub fn texts(&self) -> &BTreeMap<PathBuf, Arc<str>> {
        &self.capture.texts
    }
    pub fn validate_selected(&self, files: &[PathBuf]) -> Result<(), String> {
        for path in files.iter().filter(|p| crate::php_format::is_php(p)) {
            if !self.capture.texts.contains_key(path) {
                return Err(format!("Project-wide unused declaration analysis unavailable: selected PHP source was not captured: {}",path.display()));
            }
        }
        Ok(())
    }
    /// Other PHP inspections must see the same source values as the graph.
    /// Per-file caches lack full workspace/external-input identities, so this
    /// explicitly opted-in batch bypasses that cache for local diagnostics.
    pub fn freeze_inspector(&self, inspector: &mut PhpInspector) {
        inspector.cache = None;
        for file in &self.capture.snapshot.files {
            inspector.db.set_overlay(&file.path, &file.text);
        }
    }
    pub fn diagnostics(
        &self,
        selected: &[PathBuf],
        policy: Option<&Policy>,
    ) -> Vec<(PathBuf, Diagnostic)> {
        let selected: BTreeSet<_> = selected.iter().cloned().collect();
        let mut out = Vec::new();
        for (path, problem) in &self.problems {
            if !selected.contains(path) {
                continue;
            }
            let mut problems = vec![problem.clone()];
            if let Some(policy) = policy {
                policy.apply(path, &mut problems)
            }
            out.extend(problems.into_iter().map(|p| (path.clone(), p.diagnostic)));
        }
        out
    }
    /// Run immediately before report publication, after workers complete.
    pub fn validate(&self, token: &rustphp_core::CancellationToken) -> Result<(), String> {
        self.capture.validate(&self.scope,&BTreeMap::new(),token).map_err(|e|format!("Project-wide unused declaration analysis became unavailable before publication: {e}"))
    }
}

/// Display name and group of a PHP inspection id.
pub fn describe(id: &str) -> Option<(String, &'static str)> {
    if id == "PhpSyntaxError" {
        return Some(("Syntax errors".into(), "PHP"));
    }
    rustphp_analysis::php::registry::PHP_REGISTRY
        .iter()
        .find(|i| i.id == id)
        .map(|i| (i.name.to_string(), i.group))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_php_with_stubs_and_caches_results() {
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(project.path().join("src")).unwrap();
        let file = project.path().join("src/A.php");
        let text = "<?php\nnamespace App;\n\nclass A\n{\n    public function f(): void\n    {\n        $x = new \\Exception('x');\n        new Missing();\n        throw $x;\n    }\n}\n";
        std::fs::write(&file, text).unwrap();
        let inspector = PhpInspector::new(project.path(), Some(cache.path()), None, "default");
        let found = inspector.diagnostics(&file, text);
        let codes: Vec<&str> = found.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"PhpUndefinedClassInspection"), "{codes:?}");
        assert!(
            found.iter().all(|d| !d.message.contains("Exception")),
            "stubs resolve \\Exception: {found:?}"
        );
        // The second run reads the cache (same results).
        let again = PhpInspector::new(project.path(), Some(cache.path()), None, "default");
        assert_eq!(again.diagnostics(&file, text).len(), found.len());
        assert!(
            cache
                .path()
                .join("inspect-results")
                .read_dir()
                .unwrap()
                .count()
                >= 1
        );
        // Syntax errors are reported as PhpSyntaxError.
        let broken = inspector.diagnostics(&file, "<?php\nif (\n");
        assert_eq!(broken[0].code.as_str(), "PhpSyntaxError");
        assert_eq!(
            describe("PhpUndefinedClassInspection").unwrap().1,
            "PHP|Undefined symbols"
        );
    }

    /// A namespaced helper at the root of a Composer project (Laravel's
    /// `_ide_helper_models.php`) is outside every PSR-4 root, as in the IDE.
    #[test]
    fn psr4_roots_follow_composer_and_project_structure() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join("composer.json"),
            r#"{"require":{"php":"^8.2"},"autoload":{"psr-4":{"App\\":"app/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(project.path().join("app/Models")).unwrap();
        let helper = project.path().join("_ide_helper_models.php");
        let text = "<?php\nnamespace App\\Models;\n\nclass User\n{\n}\n";
        std::fs::write(&helper, text).unwrap();
        let inspector = PhpInspector::new(project.path(), None, None, "default");
        assert!(inspector
            .diagnostics(&helper, text)
            .iter()
            .all(|d| d.code.as_str() != "PhpPsr4MismatchInspection"));
        // Inside the PSR-4 root the check still applies.
        let wrong = project.path().join("app/Models/Wrong.php");
        let text = "<?php\nnamespace App\\Other;\n\nclass Wrong\n{\n}\n";
        std::fs::write(&wrong, text).unwrap();
        assert!(inspector
            .diagnostics(&wrong, text)
            .iter()
            .any(|d| d.code.as_str() == "PhpPsr4MismatchInspection"));
        assert_eq!(inspector.level, (8, 2));
    }

    #[test]
    fn namespace_only_dependency_changes_invalidate_unchanged_file_results() {
        let project = tempfile::tempdir().unwrap();
        let cache = project.path().join(".cache");
        let source = project.path().join("main.php");
        let declarations = project.path().join("namespaces.php");
        let code = "<?php use Missing\\Thing; function target() {}";
        std::fs::write(&source, code).unwrap();
        std::fs::write(&declarations, "<?php namespace Existing;").unwrap();
        let first = PhpInspector::new(project.path(), Some(&cache), None, "namespace-cache");
        assert!(first
            .diagnostics(&source, code)
            .iter()
            .any(|d| d.code == "PhpUndefinedNamespaceInspection"));
        // Main source and profile stay identical; the other file has no symbols.
        std::fs::write(&declarations, "<?php namespace Missing;").unwrap();
        let next = PhpInspector::new(project.path(), Some(&cache), None, "namespace-cache");
        assert!(!next
            .diagnostics(&source, code)
            .iter()
            .any(|d| d.code == "PhpUndefinedNamespaceInspection"));
        assert_ne!(
            first.project.declarations_fingerprint(),
            next.project.declarations_fingerprint()
        );
    }

    #[test]
    fn model_helper_policy_separates_cached_duplicate_findings() {
        use rustphp_semantic::php::laravel::LaravelSettings;
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let cache = root.join(".cache");
        let source = root.join("User.php");
        let text =
            "<?php namespace App; class User extends \\Illuminate\\Database\\Eloquent\\Model {}";
        std::fs::write(&source, text).unwrap();
        std::fs::write(root.join("_ide_helper_models.php"), "<?php /** A helper file for your Eloquent Models */ namespace App; /** @property string $generated */ class User extends \\Eloquent {}").unwrap();
        let mut settings = LaravelSettings {
            enabled: Some(true),
            ..Default::default()
        };
        settings.save(root).unwrap();
        let enabled = PhpInspector::new(root, Some(&cache), None, "model-policy");
        assert!(!enabled
            .diagnostics(&source, text)
            .iter()
            .any(|d| d.code == "PhpMultipleClassDeclarationsInspection"));
        assert_eq!(
            enabled
                .db
                .declared_class("App\\User")
                .unwrap()
                .location
                .path,
            source
        );
        settings.use_ide_helpers = false;
        settings.save(root).unwrap();
        let disabled = PhpInspector::new(root, Some(&cache), None, "model-policy");
        assert!(disabled
            .diagnostics(&source, text)
            .iter()
            .any(|d| d.code == "PhpMultipleClassDeclarationsInspection"));
        // Re-enable with unchanged sources/profile: the policy has its own cache identity.
        settings.use_ide_helpers = true;
        settings.save(root).unwrap();
        let restored = PhpInspector::new(root, Some(&cache), None, "model-policy");
        assert!(!restored
            .diagnostics(&source, text)
            .iter()
            .any(|d| d.code == "PhpMultipleClassDeclarationsInspection"));
    }

    #[test]
    fn unchecked_policy_separates_cached_results_for_unchanged_php() {
        let project = tempfile::tempdir().unwrap();
        let cache = project.path().join(".cache");
        let path = project.path().join("main.php");
        let text = "<?php\nnamespace App;\nclass Base extends \\Exception {}\nclass Child extends Base {}\nfunction run() { throw new Child(); }\n";
        std::fs::write(&path, text).unwrap();
        let configured = PhpInspector::new(project.path(), Some(&cache), None, "same-profile")
            .with_unchecked_exceptions(vec!["\\App\\Base".into()]);
        let unchecked = configured.diagnostics(&path, text);
        assert!(
            !unchecked
                .iter()
                .any(|d| d.code == "PhpUnhandledExceptionInspection"),
            "{unchecked:?}"
        );
        let checked = PhpInspector::new(project.path(), Some(&cache), None, "same-profile")
            .with_unchecked_exceptions(Vec::new())
            .diagnostics(&path, text);
        assert!(
            checked
                .iter()
                .any(|d| d.code == "PhpUnhandledExceptionInspection"),
            "{checked:?}"
        );
        let repeated = PhpInspector::new(project.path(), Some(&cache), None, "same-profile")
            .with_unchecked_exceptions(vec!["\\App\\Base".into()])
            .diagnostics(&path, text);
        assert!(
            !repeated
                .iter()
                .any(|d| d.code == "PhpUnhandledExceptionInspection"),
            "{repeated:?}"
        );
        assert!(cache.join("inspect-results").read_dir().unwrap().count() >= 2);
    }
    #[test]
    fn phpdoc_depth_separates_cached_results_for_unchanged_php() {
        let project = tempfile::tempdir().unwrap();
        let cache = project.path().join(".cache");
        let path = project.path().join("main.php");
        let text = r"<?php namespace Depth; class Checked extends \Exception {} /** @throws Checked */ function leaf() { throw new Checked(); } function one() { leaf(); } function two() { one(); }";
        std::fs::write(&path, text).unwrap();
        for (depth, expected) in [(0, 0), (1, 1), (2, 2), (0, 0)] {
            let inspector = PhpInspector::new(project.path(), Some(&cache), None, "same-profile")
                .with_throws_depth(depth);
            let found = inspector.diagnostics(&path, text);
            let count = found
                .iter()
                .filter(|diagnostic| diagnostic.code == "PhpUnhandledExceptionInspection")
                .count();
            assert_eq!(count, expected, "depth={depth}: {found:?}");
        }
        assert!(cache.join("inspect-results").read_dir().unwrap().count() >= 3);
    }
}

#[cfg(test)]
#[path = "php_unused_batch_tests.rs"]
mod unused_batch_tests;
