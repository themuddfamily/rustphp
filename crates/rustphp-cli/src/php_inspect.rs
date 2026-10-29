//! `rustphp inspect` for PHP files: the project index (Composer autoload,
//! vendor packages, rustphp-stubs; persisted in the IDE's index cache), the
//! native PHP inspections (`rustphp_analysis::php`) with the inspection
//! profile, PHP syntax errors, and a per-file result cache keyed by the
//! file's content hash, the declarations of the whole index and the profile
//! (reruns of an unchanged project reuse every result).

use std::path::{Path, PathBuf};

use rustphp_analysis::inspections::infrastructure::Policy;
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};
use rustphp_semantic::php::PhpDb;
use serde::{Deserialize, Serialize};

/// The PHP side of an inspection run.
pub struct PhpInspector {
    pub project: ProjectIndex,
    pub db: PhpDb,
    pub policy: Option<Policy>,
    unchecked_exceptions: Option<Vec<String>>,
    throws_depth: Option<u32>,
    cache: Option<ResultCache>,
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
                "{}:{:016x}:{}:{}",
                env!("CARGO_PKG_VERSION"),
                index.declarations_fingerprint(),
                profile_key,
                project.display()
            ),
        });
        PhpInspector {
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
            let mut problems = rustphp_analysis::php::inspect_with(
                &self.db,
                path,
                &rustphp_analysis::php::Options {
                    unchecked_exceptions: self.unchecked_exceptions.clone(),
                    throws_depth: self.throws_depth,
                    composer: rustphp_analysis::php::composer::ComposerFacts::load(
                        &self.project.root,
                    )
                    .map(std::sync::Arc::new),
                    root_prefixes: vec![(String::new(), self.project.root.clone())],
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
        if let Some(cache) = &self.cache {
            cache.put(text, &out);
        }
        out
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
