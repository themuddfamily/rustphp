//! Golden tests: each `tests/fixtures/php-inspections/<name>.php` is
//! inspected with the bundled PHP runtime stubs available, and the problems are
//! compared with `<name>.expected` (`line:column Code: message`, one per
//! line; `RUSTPHP_UPDATE_GOLDEN=1` rewrites them). `clean.php` must have none.

use super::*;
use rustphp_semantic::php::MemorySource;
use std::path::PathBuf;
use std::sync::OnceLock;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-inspections")
}

/// The runtime stubs, parsed once. They share the one temporary stub cache of
/// in-memory project indexes (`ProjectIndex::build` without a cache dir):
/// unpacked once per stubs commit and reused by later runs, instead of a new
/// 12 MB copy per test process.
fn stub_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        rustphp_index::php::stubs::materialize(&std::env::temp_dir().join("rustphp-php-stubs"))
            .unwrap()
    })
}

// The fixture owns these exact inserted texts, so stub provenance is explicit
// rather than inferred from a directory spelling (including project overrides).
struct FixtureSource {
    source: MemorySource,
    project_paths: std::collections::BTreeSet<PathBuf>,
}
impl rustphp_semantic::php::PhpSource for FixtureSource {
    fn origin(&self, path: &Path) -> Option<rustphp_semantic::php::db::SymbolScope> {
        self.source.read(path)?;
        Some(if self.project_paths.contains(path) {
            rustphp_semantic::php::db::SymbolScope::Project
        } else {
            rustphp_semantic::php::db::SymbolScope::Runtime
        })
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.source.class_files(fqn)
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.source.function_files(fqn)
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.source.constant_files(fqn)
    }
    fn namespace_files(
        &self,
        namespace: &str,
    ) -> Option<rustphp_semantic::php::db::NamespaceFiles> {
        self.source.namespace_files(namespace)
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        self.source.read(path)
    }
    fn symbols(&self, first: &str, limit: usize) -> Vec<rustphp_semantic::php::db::SymbolEntry> {
        self.source.symbols(first, limit)
    }
    fn direct_subtypes(&self, fqn: &str) -> Vec<String> {
        self.source.direct_subtypes(fqn)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        self.source.meta_files()
    }
}

fn db_with(files: &[(PathBuf, String)]) -> PhpDb {
    let source = MemorySource::new();
    for dir in [
        "Core", "standard", "SPL", "date", "pcre", "json", "random", "curl", "mbstring",
    ] {
        source.insert_dir(&stub_dir().join(dir));
    }
    for (path, text) in files {
        source.insert(path.clone(), text);
    }
    PhpDb::new(Arc::new(FixtureSource {
        source,
        project_paths: files.iter().map(|(path, _)| path.clone()).collect(),
    }))
}

#[test]
fn deprecation_fixture_provenance_and_replacement_targets_are_explicit() {
    use rustphp_semantic::php::db::SymbolScope;
    let path = PathBuf::from("/project/deprecated.php");
    let source = "<?php utf8_encode('value');";
    let db = db_with(&[(path.clone(), source.into())]);
    let deprecated = db.first_function(&["utf8_encode".into()]).unwrap();
    assert_eq!(
        db.source().origin(&deprecated.location.path),
        Some(SymbolScope::Runtime)
    );
    assert!(db.first_function(&["mb_convert_encoding".into()]).is_some());
    let problems = inspect_with(
        &db,
        &path,
        &Options {
            level: Some((8, 4)),
            ..Default::default()
        },
    );
    let problem = problems
        .iter()
        .find(|p| p.diagnostic.code == DEPRECATED)
        .unwrap();
    assert!(problem.diagnostic.message.contains("since PHP 8.2"));
    assert!(problem.fixes.iter().any(|fix| fix
        .edits
        .iter()
        .any(|(_, value)| value == "\\mb_convert_encoding('value', 'UTF-8', 'ISO-8859-1')")));

    let override_path = deprecated.location.path.clone();
    let overridden = db_with(&[(
        override_path.clone(),
        "<?php function utf8_encode($value) {}".into(),
    )]);
    assert_eq!(
        overridden.source().origin(&override_path),
        Some(SymbolScope::Project)
    );
}

fn render(text: &str, problems: &[Problem]) -> String {
    let mut out = String::new();
    for p in problems {
        let start = usize::from(p.diagnostic.range.start());
        let line = text[..start].matches('\n').count() + 1;
        let column = start - text[..start].rfind('\n').map_or(0, |i| i + 1) + 1;
        let fix = p
            .fixes
            .first()
            .map(|f| format!(" [fix: {}]", f.title))
            .unwrap_or_default();
        out.push_str(&format!(
            "{line}:{column} {}: {}{fix}\n",
            p.diagnostic.code, p.diagnostic.message
        ));
    }
    out
}

/// Fixture directives in `// key: value` comment lines: `level: 7.4`,
/// `enable: CodeA, CodeB` (or `all`) for inspections off by default,
/// `composer: {json}` (a `composer.json` at `/project`).
fn directives(text: &str) -> (Options, Vec<String>) {
    let mut options = Options::default();
    let mut enabled = Vec::new();
    for line in text.lines().take(12) {
        let Some(rest) = line.trim().strip_prefix("// ") else {
            continue;
        };
        if let Some(level) = rest.strip_prefix("level:") {
            options.level = signature::parse_version(level);
        } else if let Some(list) = rest.strip_prefix("enable:") {
            enabled.extend(list.split(',').map(|s| s.trim().to_string()));
        } else if let Some(json) = rest.strip_prefix("composer:") {
            options.composer =
                composer::ComposerFacts::parse(Path::new("/project"), json.trim()).map(Arc::new);
        }
    }
    (options, enabled)
}

#[test]
fn metadata_insights_use_indexed_files_and_resolved_attributes() {
    let code = &rustphp_index::php::stubs::expand_stub_names(include_str!(
        "../../tests/fixtures/php-metadata-insights/metadata_insights.php"
    ));
    let path = PathBuf::from("/project/metadata_insights.php");
    let meta = PathBuf::from("/project/.rustphp.meta.php");
    let metadata = "<?php namespace RUSTPHP_META { expectedReturnValues(\\Fixture\\status(), 'ok', 'error'); exitPoint(\\Fixture\\abort()); }";
    let db = db_with(&[(path.clone(), code.into()), (meta, metadata.into())]);
    let problems = inspect(&db, &path);
    let matching = |id| problems.iter().filter(|p| p.diagnostic.code == id).count();
    assert_eq!(
        matching(UNEXPECTED_RETURN_VALUE),
        2,
        "{}",
        render(code, &problems)
    );
    assert_eq!(matching(UNREACHABLE), 1, "{}", render(code, &problems));

    // Attribute aliases work independently of the .rustphp.meta.php file.
    let only_attributes = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&only_attributes, &path);
    assert_eq!(
        problems
            .iter()
            .filter(|p| p.diagnostic.code == UNEXPECTED_RETURN_VALUE)
            .count(),
        1
    );
    assert_eq!(
        problems
            .iter()
            .filter(|p| p.diagnostic.code == UNREACHABLE)
            .count(),
        1
    );
}

#[test]
fn metadata_insights_ignore_unknown_values_and_unresolved_calls() {
    let path = PathBuf::from("/project/unknown.php");
    let code = "<?php namespace Fixture; function status() {} if (status() === 'other') {} missing(); echo 1;";
    let meta = "<?php namespace RUSTPHP_META { expectedReturnValues(\\Fixture\\status(), SOME_DYNAMIC_CONSTANT); exitPoint(\\Fixture\\missing()); }";
    let db = db_with(&[
        (path.clone(), code.into()),
        (PathBuf::from("/project/.rustphp.meta.php"), meta.into()),
    ]);
    let problems = inspect(&db, &path);
    assert!(!problems.iter().any(|p| matches!(
        p.diagnostic.code.as_str(),
        UNEXPECTED_RETURN_VALUE | UNREACHABLE
    )));
}

#[test]
fn expected_parameter_values_and_flag_masks() {
    let code = &rustphp_index::php::stubs::expand_stub_names(include_str!(
        "../../tests/fixtures/php-metadata-insights/expected_parameters.php"
    ));
    let path = PathBuf::from("/project/expected_parameters.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let diagnostics: Vec<_> = problems
        .iter()
        .filter(|p| p.diagnostic.code == UNEXPECTED_ARGUMENT_VALUE)
        .map(|p| {
            let start = usize::from(p.diagnostic.range.start());
            code[start..usize::from(p.diagnostic.range.end())].to_string()
        })
        .collect();
    assert_eq!(
        diagnostics,
        ["'other'", "GREEN", "4"],
        "{}",
        render(code, &problems)
    );
}

#[test]
fn pure_attribute_reports_only_discarded_resolved_results() {
    let code = &rustphp_index::php::stubs::expand_stub_names(include_str!(
        "../../tests/fixtures/php-metadata-insights/pure_calls.php"
    ));
    let path = PathBuf::from("/project/pure_calls.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let found: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == PURE_RESULT_UNUSED)
        .map(|problem| {
            let range = problem.diagnostic.range;
            code[usize::from(range.start())..usize::from(range.end())].to_string()
        })
        .collect();
    assert_eq!(
        found,
        ["calculate()", "Calculator::compute()"],
        "{}",
        render(code, &problems)
    );
}

#[test]
fn immutable_property_writes_match_golden_and_respect_write_scope() {
    let code = &rustphp_index::php::stubs::expand_stub_names(include_str!(
        "../../tests/fixtures/php-metadata-insights/immutable_property.php"
    ));
    let expected =
        include_str!("../../tests/fixtures/php-metadata-insights/immutable_property.expected");
    let path = PathBuf::from("/project/immutable_property.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let immutable: Vec<_> = problems
        .into_iter()
        .filter(|problem| problem.diagnostic.code == IMMUTABLE_PROPERTY_WRITE)
        .collect();
    assert_eq!(render(code, &immutable), expected);
}

#[test]
fn expected_parameter_values_ignore_unresolved_constants_and_unpacked_calls() {
    let path = PathBuf::from("/project/uncertain.php");
    let code = &rustphp_index::php::stubs::expand_stub_names("<?php namespace Fixture; use @STUBNS@\\ExpectedValues; function f(#[ExpectedValues(values: [UNKNOWN, 'yes'])] $v): void {} f('no'); f(...$args);");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    assert!(!problems
        .iter()
        .any(|p| p.diagnostic.code == UNEXPECTED_ARGUMENT_VALUE));
}

#[test]
fn php_85_pipe_reports_only_below_its_language_level() {
    let path = PathBuf::from("/project/pipe.php");
    let source = "<?php\n$result = $value |> strtoupper(...);\n$flags = 1 | 2;\n";
    let db = db_with(&[(path.clone(), source.into())]);
    for (level, expected) in [((8, 4), 1), ((8, 5), 0)] {
        let problems = inspect_with(
            &db,
            &path,
            &Options {
                level: Some(level),
                ..Default::default()
            },
        );
        let pipe: Vec<_> = problems
            .iter()
            .filter(|problem| problem.diagnostic.code == LANGUAGE_LEVEL)
            .collect();
        assert_eq!(pipe.len(), expected, "{}", render(source, &problems));
        if let Some(problem) = pipe.first() {
            let range = problem.diagnostic.range;
            assert_eq!(&source[std::ops::Range::<usize>::from(range)], "|>");
            assert!(problem
                .diagnostic
                .message
                .contains("available since PHP 8.5"));
            assert!(problem.fixes.iter().any(|fix| {
                fix.title == "Switch to PHP 8.5 language level" && fix.edits.is_empty()
            }));
        }
    }
}

#[test]
fn php_85_clone_with_reports_only_for_call_like_clone() {
    let path = PathBuf::from("/project/clone.php");
    let source = "<?php\n$copy = clone($source, ['name' => 'new']);\n$old = clone $source;\n$parenthesized = clone ($source);\n$also_old = clone($source);\n";
    let db = db_with(&[(path.clone(), source.into())]);
    for (level, expected) in [((8, 4), 1), ((8, 5), 0)] {
        let problems = inspect_with(
            &db,
            &path,
            &Options {
                level: Some(level),
                ..Default::default()
            },
        );
        let clone: Vec<_> = problems
            .iter()
            .filter(|problem| {
                problem.diagnostic.code == LANGUAGE_LEVEL
                    && problem.diagnostic.message.contains("clone()")
            })
            .collect();
        assert_eq!(clone.len(), expected, "{}", render(source, &problems));
        if let Some(problem) = clone.first() {
            let range = problem.diagnostic.range;
            assert_eq!(&source[std::ops::Range::<usize>::from(range)], "clone");
            assert!(problem
                .diagnostic
                .message
                .contains("available since PHP 8.5"));
            assert!(problem.fixes.iter().any(|fix| {
                fix.title == "Switch to PHP 8.5 language level" && fix.edits.is_empty()
            }));
        }
    }
}

#[test]
fn golden_fixtures() {
    let mut names: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "php"))
        .collect();
    names.sort();
    let update = std::env::var_os("RUSTPHP_UPDATE_GOLDEN").is_some();
    let mut failures = Vec::new();
    for path in names {
        let text =
            rustphp_index::php::stubs::expand_stub_names(&std::fs::read_to_string(&path).unwrap());
        let virtual_path = PathBuf::from(format!(
            "/project/{}",
            path.file_name().unwrap().to_string_lossy()
        ));
        let db = db_with(&[(virtual_path.clone(), text.clone())]);
        let (options, enabled) = directives(&text);
        let mut problems = inspect_with(&db, &virtual_path, &options);
        problems.retain(|p| {
            let code = p.diagnostic.code.as_str();
            registry::enabled_by_default(code) || enabled.iter().any(|e| e == code || e == "all")
        });
        let actual = render(&text, &problems);
        let expected_path = path.with_extension("expected");
        if update {
            std::fs::write(&expected_path, &actual).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&expected_path).unwrap_or_default();
        if actual != expected {
            failures.push(format!(
                "{}:\n--- expected\n{expected}--- actual\n{actual}",
                path.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_php_inspection_is_registered_with_a_description() {
    let ids: HashSet<&str> = PHP_REGISTRY.iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), PHP_REGISTRY.len(), "unique ids");
    for entry in PHP_REGISTRY {
        assert!(entry.description_html.starts_with("<p>"), "{}", entry.id);
        assert!(entry.group.starts_with("PHP|"), "{}", entry.id);
        assert!(
            crate::inspections::infrastructure::inspection(entry.id).is_some(),
            "{}",
            entry.id
        );
    }
    let presets = profile_presets();
    assert_eq!(presets[0].name, "rustphp default");
    assert!(!presets[0].inspections[LOOSE_COMPARISON].enabled);
    assert_eq!(
        presets[1].inspections[UNDEFINED_CLASS].severity.as_deref(),
        Some("Error")
    );
}

#[test]
fn parenthesized_checked_throw_adds_phpdoc_without_rewriting_the_method() {
    let text = include_str!("../../tests/fixtures/php-inspections/phpdoc_parenthesized_throws.php");
    let path = PathBuf::from("/project/phpdoc_parenthesized_throws.php");
    let db = db_with(&[(path.clone(), text.into())]);
    let problems = inspect(&db, &path);
    let throws: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
        .collect();
    assert_eq!(throws.len(), 1, "{}", render(text, &problems));
    assert_eq!(
        PHP_REGISTRY
            .iter()
            .find(|inspection| inspection.id == UNHANDLED_EXCEPTION)
            .unwrap()
            .default_severity,
        rustphp_core::Severity::WeakWarning
    );
    let fixed = rustphp_refactor::php::apply_edits(text, &throws[0].fixes[0].edits);
    assert!(
        fixed.contains("/**\n * Existing description.\n * @throws BusinessException\n */"),
        "{fixed}"
    );
    assert!(fixed.contains("throw (new BusinessException('broken'));"));
    let fixed_db = db_with(&[(path.clone(), fixed)]);
    assert!(inspect(&fixed_db, &path)
        .iter()
        .all(|problem| problem.diagnostic.code != UNHANDLED_EXCEPTION));
}

#[test]
fn local_call_throws_fix_documents_only_the_callers_missing_the_tag() {
    let text = include_str!("../../tests/fixtures/php-inspections/phpdoc_called_throws.php");
    let path = PathBuf::from("/project/phpdoc_called_throws.php");
    let db = db_with(&[(path.clone(), text.into())]);
    let problems = inspect(&db, &path);
    let throws: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
        .collect();
    assert_eq!(throws.len(), 3, "{}", render(text, &problems));
    let fixed = rustphp_refactor::php::apply_edits(text, &throws[0].fixes[0].edits);
    assert!(fixed.contains("/**\n * Existing description.\n * @throws Checked\n */"));
    let corrected = db_with(&[(path.clone(), fixed)]);
    assert_eq!(
        inspect(&corrected, &path)
            .iter()
            .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
            .count(),
        2,
        "the method and newly documented caller each have an undocumented direct caller"
    );
}

#[test]
fn multihop_documented_exceptions_stop_at_catches_and_fix_only_one_caller() {
    let text = include_str!("../../tests/fixtures/php-inspections/phpdoc_multihop_throws.php");
    let path = PathBuf::from("/project/phpdoc_multihop_throws.php");
    let db = db_with(&[(path.clone(), text.into())]);
    let problems = inspect(&db, &path);
    let throws: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
        .collect();
    assert_eq!(throws.len(), 4, "{}", render(text, &problems));
    let fixed = rustphp_refactor::php::apply_edits(text, &throws[1].fixes[0].edits);
    assert!(fixed.contains("/**\n * Another caller.\n * @throws Checked\n */"));
    let corrected = db_with(&[(path.clone(), fixed)]);
    assert_eq!(
        inspect(&corrected, &path)
            .iter()
            .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
            .count(),
        3
    );
}

#[test]
fn propagation_crosses_old_four_edge_limit_and_stops_on_unseeded_cycles() {
    let text = "<?php\nclass Checked extends \\Exception {}\n/** @throws Checked */\nfunction f0(): void { throw new Checked(); }\nfunction f1(): void { f0(); }\nfunction f2(): void { f1(); }\nfunction f3(): void { f2(); }\nfunction f4(): void { f3(); }\nfunction f5(): void { f4(); }\nfunction cycleA(): void { cycleB(); }\nfunction cycleB(): void { cycleA(); }\n";
    let path = PathBuf::from("/project/throw_depth.php");
    let db = db_with(&[(path.clone(), text.into())]);
    let problems = inspect(&db, &path);
    let rendered = render(text, &problems);
    let throws: Vec<_> = rendered
        .lines()
        .filter(|line| line.contains(UNHANDLED_EXCEPTION))
        .collect();
    assert_eq!(throws.len(), 5, "{rendered}");
    assert!(throws.iter().any(|line| line.starts_with("8:")));
    assert!(throws.iter().any(|line| line.starts_with("9:")));
}

#[test]
fn unknown_and_dynamic_calls_do_not_claim_propagated_exceptions() {
    let text = "<?php\nnamespace CallDocs;\nfunction dynamic(callable $callback): void { $callback(); }\nfunction missing(): void { unknownLocalFunction(); }\n";
    let path = PathBuf::from("/project/phpdoc_dynamic_calls.php");
    let db = db_with(&[(path.clone(), text.into())]);
    assert!(inspect(&db, &path)
        .iter()
        .all(|problem| problem.diagnostic.code != UNHANDLED_EXCEPTION));
    let external = PathBuf::from("/project/external_throw.php");
    let external_text = "<?php namespace CallDocs; /** @throws \\Exception */ function external(): void { throw new \\Exception(); }";
    let local = "<?php namespace CallDocs; function local(): void { external(); }";
    let db = db_with(&[
        (path.clone(), local.into()),
        (external, external_text.into()),
    ]);
    assert!(!db.function("CallDocs\\external").unwrap().throws.is_empty());
    assert!(inspect(&db, &path)
        .iter()
        .all(|problem| problem.diagnostic.code != UNHANDLED_EXCEPTION));
}

#[test]
fn unknown_and_dynamic_thrown_classes_do_not_claim_a_phpdoc_type() {
    let text = "<?php\nfunction existing(\\Throwable $error): void { throw $error; }\nfunction dynamic(string $class): void { throw new $class(); }\nfunction unknown(): void { throw (new NotIndexedException()); }\n";
    let path = PathBuf::from("/project/dynamic_throws.php");
    let db = db_with(&[(path.clone(), text.into())]);
    assert!(inspect(&db, &path)
        .iter()
        .all(|problem| problem.diagnostic.code != UNHANDLED_EXCEPTION));
}

#[test]
fn quick_fixes_apply_cleanly() {
    let text = "<?php\nnamespace A;\n\nuse B\\Unused;\n\nfunction f(int $a): bool\n{\n    return $a == 1;\n}\n";
    let path = PathBuf::from("/project/fix.php");
    let db = db_with(&[(path.clone(), text.to_string())]);
    let problems = inspect(&db, &path);
    let apply = |code: &str| {
        let fix = problems
            .iter()
            .find(|p| p.diagnostic.code == code)
            .and_then(|p| p.fixes.first())
            .unwrap();
        rustphp_refactor::php::apply_edits(text, &fix.edits)
    };
    assert_eq!(
        apply(UNUSED_IMPORT),
        "<?php\nnamespace A;\n\n\nfunction f(int $a): bool\n{\n    return $a == 1;\n}\n"
    );
    assert!(apply(LOOSE_COMPARISON).contains("$a === 1"));
}

/// Counts per inspection over a Composer corpus (laravel/framework and
/// symfony/symfony with their dependencies), for the false-positive budget:
/// `RUSTPHP_PHP_CORPUS=/tmp/rustpy-work/tmp/phpcorpus/frameworks cargo test -p rustphp-analysis php_corpus -- --ignored --nocapture`
#[test]
#[ignore = "needs a Composer corpus (RUSTPHP_PHP_CORPUS)"]
fn php_corpus_counts() {
    use rustphp_index::php::{
        stubs, PhpIndex, PhpIndexFilter, PhpIndexInput, PhpOrigin, PhpRoot, TokenScanner,
    };
    let root = PathBuf::from(std::env::var_os("RUSTPHP_PHP_CORPUS").unwrap());
    let started = std::time::Instant::now();
    let mut roots = vec![PhpRoot {
        path: root.join("vendor"),
        origin: PhpOrigin::Project,
    }];
    roots.extend(stubs::stub_roots(stub_dir()));
    let (index, stats) = PhpIndex::build(
        &PhpIndexInput {
            roots,
            ..Default::default()
        },
        &TokenScanner,
        None,
    );
    eprintln!("index: {} files in {:?}", stats.files, started.elapsed());
    let source = rustphp_semantic::php::db::IndexSource {
        index: Arc::new(index),
        filter: PhpIndexFilter {
            extensions: None,
            language_level: Some((8, 4)),
        },
    };
    let db = PhpDb::new(Arc::new(source));
    let targets: Vec<PathBuf> = ["vendor/laravel/framework/src", "vendor/symfony/symfony/src"]
        .iter()
        .flat_map(|dir| {
            let mut files = Vec::new();
            let mut stack = vec![root.join(dir)];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let text = p.to_string_lossy();
                    if text.contains("/Tests/")
                        || text.contains("/Fixtures/")
                        || text.contains("/Resources/stubs")
                    {
                        continue;
                    }
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "php") {
                        files.push(p);
                    }
                }
            }
            files
        })
        .collect();
    let samples: usize = std::env::var("RUSTPHP_PHP_CORPUS_SAMPLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let started = std::time::Instant::now();
    let mut counts: std::collections::BTreeMap<String, (usize, usize, Vec<String>)> =
        Default::default();
    let options = Options {
        level: Some((8, 4)),
        composer: None,
        ..Default::default()
    };
    for path in &targets {
        let laravel = path.to_string_lossy().contains("laravel");
        for p in inspect_with(&db, path, &options) {
            let entry = counts.entry(p.diagnostic.code.to_string()).or_default();
            if laravel {
                entry.0 += 1
            } else {
                entry.1 += 1
            }
            if entry.2.len() < samples {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                let line = text[..usize::from(p.diagnostic.range.start()).min(text.len())]
                    .matches('\n')
                    .count()
                    + 1;
                entry.2.push(format!(
                    "{}:{line} {}",
                    path.strip_prefix(&root).unwrap_or(path).display(),
                    p.diagnostic.message
                ));
            }
        }
    }
    eprintln!(
        "inspected {} files in {:?}",
        targets.len(),
        started.elapsed()
    );
    eprintln!("{:<45} {:>8} {:>8}", "inspection", "laravel", "symfony");
    for (code, (laravel, symfony, samples)) in &counts {
        eprintln!("{code:<45} {laravel:>8} {symfony:>8}");
        for s in samples {
            eprintln!("    {s}");
        }
    }
}

/// Applies non-overlapping edits (any order).
fn apply(text: &str, edits: &[(rustphp_core::TextRange, String)]) -> String {
    let mut edits = edits.to_vec();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
    let mut out = text.to_string();
    for (range, new) in edits {
        out.replace_range(usize::from(range.start())..usize::from(range.end()), &new);
    }
    out
}

/// The intention titled `title` at the `<|>` marker, applied.
fn intention(source: &str, title: &str, level: Option<(u8, u8)>) -> Option<String> {
    let at = source.find("<|>").expect("caret marker");
    let text = source.replace("<|>", "");
    let path = PathBuf::from("/project/intention.php");
    let db = db_with(&[(path.clone(), text.clone())]);
    let options = Options {
        level,
        ..Default::default()
    };
    let candidates = |short: &str| -> Vec<String> {
        if short == "Carbon" {
            vec!["Carbon\\Carbon".into()]
        } else {
            Vec::new()
        }
    };
    let found = intentions::intentions_at(
        &db,
        &path,
        rustphp_core::TextSize::from(at as u32),
        &options,
        &candidates,
    );
    let titles: Vec<String> = found.iter().map(|i| i.title.clone()).collect();
    let chosen = found.into_iter().find(|i| i.title == title);
    if chosen.is_none() {
        eprintln!("available at caret: {titles:?}");
    }
    chosen.map(|i| apply(&text, &i.edits))
}

#[test]
fn php_intentions_transform_code() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "<?php\nnamespace App;\n\nuse Foo\\Bar;\n\nfunction f() { return new Car<|>bon(); }\n",
            "Import class 'Carbon\\Carbon'",
            "<?php\nnamespace App;\n\nuse Foo\\Bar;\nuse Carbon\\Carbon;\n\nfunction f() { return new Carbon(); }\n",
        ),
        (
            "<?php\n$x = arr<|>ay(1, 2);\n",
            "Convert to short array syntax",
            "<?php\n$x = [1, 2];\n",
        ),
        (
            "<?php\n$f = func<|>tion ($x) { return $x * 2; };\n",
            "Convert to arrow function",
            "<?php\n$f = fn($x) => $x * 2;\n",
        ),
        (
            "<?php\n$f = function ($x) { return str<|>len($x); };\n",
            "Convert to first-class callable",
            "<?php\n$f = strlen(...);\n",
        ),
        (
            "<?php\n$y = 2;\n$f = f<|>n ($x) => $x * $y;\n",
            "Convert to closure",
            "<?php\n$y = 2;\n$f = function ($x) use ($y) { return $x * $y; };\n",
        ),
        (
            "<?php\n$v = iss<|>et($a) ? $a : 'd';\n",
            "Replace with '??'",
            "<?php\n$v = $a ?? 'd';\n",
        ),
        (
            "<?php\n$a = $<|>a ?? 'x';\n",
            "Replace with '??='",
            "<?php\n$a ??= 'x';\n",
        ),
        (
            "<?php\n$c = get_c<|>lass($o);\n",
            "Replace with '$o::class'",
            "<?php\n$c = $o::class;\n",
        ),
        (
            "<?php\nif (strpos($h, 'n') !=<|>= false) {}\n",
            "Replace with 'str_contains()'",
            "<?php\nif (str_contains($h, 'n')) {}\n",
        ),
        (
            "<?php\n$s = 'a' .<|> $b . 'c';\n",
            "Convert concatenation to interpolation",
            "<?php\n$s = \"a{$b}c\";\n",
        ),
        (
            "<?php\ndef<|>ine('LIMIT', 10);\n",
            "Replace 'define()' with 'const'",
            "<?php\nconst LIMIT = 10;\n",
        ),
        (
            "<?php\nfunction f($v) {\n    swi<|>tch ($v) {\n        case 1:\n        case 2:\n            return 'low';\n        default:\n            return 'high';\n    }\n}\n",
            "Convert 'switch' to 'match'",
            "<?php\nfunction f($v) {\n    {\n        $__rustphp_switch_subject = $v;\n        try {\n            return match (true) {\n            ($__rustphp_switch_subject == (1)), ($__rustphp_switch_subject == (2)) => 'low',\n            default => 'high',\n            };\n        } finally {\n            unset($__rustphp_switch_subject);\n        }\n    }\n}\n",
        ),
        (
            "<?php\nfunction f($a) {\n    i<|>f ($a > 1) {\n        echo 1;\n    } else {\n        echo 2;\n    }\n}\n",
            "Invert 'if' condition",
            "<?php\nfunction f($a) {\n    if ($a <= 1) {\n        echo 2;\n    } else {\n        echo 1;\n    }\n}\n",
        ),
        (
            "<?php\nfunction g<|>o($a) {\n    echo $a;\n}\n",
            "Add ': void' return type",
            "<?php\nfunction go($a): void {\n    echo $a;\n}\n",
        ),
        (
            "<?php\nclass A {\n    public function run(): void\n    {\n        $this->mis<|>sing($x);\n    }\n}\n",
            "Create method 'missing'",
            "<?php\nclass A {\n    public function run(): void\n    {\n        $this->missing($x);\n    }\n\n    private function missing($x)\n    {\n    }\n}\n",
        ),
        (
            "<?php\nclass P {\n    private int $x;\n\n    public function __construct(int $<|>x)\n    {\n        $this->x = $x;\n    }\n}\n",
            "Convert '$x' to a promoted property",
            "<?php\nclass P {\n\n    public function __construct(private int $x)\n    {\n    }\n}\n",
        ),
        (
            "<?php\nfunction f(?int $a, $b) { return $a <<|>= $b; }\n",
            "Flip '<='",
            "<?php\nfunction f(?int $a, $b) { return $b >= $a; }\n",
        ),
    ];
    let mut failures = Vec::new();
    for (source, title, expected) in cases {
        match intention(source, title, None) {
            Some(actual) if actual == *expected => {}
            Some(actual) => failures.push(format!(
                "{title}:\n--- expected\n{expected}--- actual\n{actual}"
            )),
            None => failures.push(format!("{title}: not offered for {source:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn composer_json_reports_lock_and_install_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = r#"{
    "require": {
        "php": "^8.2",
        "acme/locked": "^1.0",
        "acme/missing": "^1.0"
    }
}"#;
    std::fs::write(root.join("composer.json"), manifest).unwrap();
    std::fs::write(
        root.join("composer.lock"),
        r#"{"packages": [{"name": "acme/locked"}], "packages-dev": []}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("vendor")).unwrap();
    let problems = composer::inspect_composer_json(root, manifest);
    let rendered = render(manifest, &problems);
    assert_eq!(
        rendered,
        "4:9 ComposerPackageNotInstalledInspection: 'acme/locked' is not installed [fix: Run 'composer install']\n\
         5:9 ComposerLockOutOfSyncInspection: 'acme/missing' is not in composer.lock: the lock file is out of date [fix: Run 'composer update acme/missing']\n"
    );
}

#[test]
fn composer_dependencies_of_php_code() {
    let source = "<?php\nnamespace App;\n\nfunction f() {\n    new \\Dev\\Tool();\n    new \\Trans\\Thing();\n    new \\Main\\Lib();\n    return mb_strlen('x');\n}\n";
    let path = PathBuf::from("/project/src/f.php");
    let files = vec![
        (path.clone(), source.to_string()),
        (
            PathBuf::from("/project/vendor/dev/tool/src/Tool.php"),
            "<?php\nnamespace Dev;\nclass Tool {}\n".into(),
        ),
        (
            PathBuf::from("/project/vendor/trans/thing/src/Thing.php"),
            "<?php\nnamespace Trans;\nclass Thing {}\n".into(),
        ),
        (
            PathBuf::from("/project/vendor/main/lib/src/Lib.php"),
            "<?php\nnamespace Main;\nclass Lib {}\n".into(),
        ),
    ];
    let source_db = MemorySource::new();
    source_db.insert_dir(&stub_dir().join("mbstring"));
    for (p, t) in &files {
        source_db.insert(p.clone(), t);
    }
    let db = PhpDb::new(Arc::new(source_db));
    let facts = composer::ComposerFacts::parse(
        Path::new("/project"),
        r#"{"require": {"main/lib": "*"}, "require-dev": {"dev/tool": "*"}, "autoload": {"psr-4": {"App\\": "src/"}}}"#,
    )
    .unwrap();
    let options = Options {
        level: None,
        composer: Some(Arc::new(facts)),
        ..Default::default()
    };
    let problems: Vec<String> = inspect_with(&db, &path, &options)
        .into_iter()
        .filter(|p| p.diagnostic.code.starts_with("PhpComposer"))
        .map(|p| p.diagnostic.message)
        .collect();
    assert_eq!(
        problems,
        [
            "'dev/tool' is a require-dev package but is used in production code",
            "'trans/thing' is not required in composer.json (it is installed only as a dependency of another package)",
            "The 'mbstring' extension is used but 'ext-mbstring' is not required in composer.json",
        ]
    );
}

#[test]
fn php_intentions_sweep_additions() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "<?php\nnamespace App;\n\nuse Foo\\Bar;\n\nfunction f() { return new Car<|>bon(); }\n",
            "Import class 'Carbon\\Carbon' as 'CarbonAlias'",
            "<?php\nnamespace App;\n\nuse Foo\\Bar;\nuse Carbon\\Carbon as CarbonAlias;\n\nfunction f() { return new CarbonAlias(); }\n",
        ),
        (
            "<?php\nnamespace App;\n\nuse App\\Models\\U<|>ser;\nuse App\\Models\\Post as P;\nuse Other\\Thing;\n\nnew User(); new P(); new Thing();\n",
            "Group 'use' statements of 'App\\Models'",
            "<?php\nnamespace App;\n\nuse App\\Models\\{User, Post as P};\nuse Other\\Thing;\n\nnew User(); new P(); new Thing();\n",
        ),
        (
            "<?php\nfunction f($a) {\n    i<|>f ($a) {\n        return 1;\n    }\n    $b = 2;\n    return $b;\n}\n",
            "Introduce 'else'",
            "<?php\nfunction f($a) {\n    if ($a) {\n        return 1;\n    } else {\n        $b = 2;\n        return $b;\n    }\n}\n",
        ),
        (
            "<?php\n$s = \"Hello <|>$name, {$user->title}!\";\n",
            "Convert interpolation to concatenation",
            "<?php\n$s = 'Hello ' . $name . ', ' . $user->title . '!';\n",
        ),
        (
            "<?php\n$s = 'it\\'s <|>fine';\n",
            "Convert to nowdoc",
            "<?php\n$s = <<<'TEXT'\n    it's fine\n    TEXT;\n",
        ),
        (
            "<?php\nfunction f() {\n    return $<|>missing;\n}\n",
            "Add parameter '$missing'",
            "<?php\nfunction f($missing) {\n    return $missing;\n}\n",
        ),
        (
            "<?php\nfunction t<|>wice(int $a) {\n    return $a * 2;\n}\n",
            "Add declared return type 'int' (inferred)",
            "<?php\nfunction twice(int $a): int {\n    return $a * 2;\n}\n",
        ),
        (
            "<?php\nclass P {\n    public function __construct(private int $<|>x)\n    {\n    }\n}\n",
            "Convert promoted '$x' to a regular property",
            "<?php\nclass P {\n    private int $x;\n\n    public function __construct(int $x)\n    {\n        $this->x = $x;\n    }\n}\n",
        ),
        (
            "<?php\n/**\n * @param int|string $id\n */\nfunction f($<|>id) {}\n",
            "Add declared type 'int|string' from PHPDoc",
            "<?php\n/**\n * @param int|string $id\n */\nfunction f(int|string $id) {}\n",
        ),
    ];
    let mut failures = Vec::new();
    for (source, title, expected) in cases {
        match intention(source, title, Some((8, 3))) {
            Some(actual) if actual == *expected => {}
            Some(actual) => failures.push(format!(
                "{title}:\n--- expected\n{expected}--- actual\n{actual}"
            )),
            None => failures.push(format!("{title}: not offered for {source:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn php_intentions_reverse_conversions() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "<?php\nfunction g(int $a, int $b) {}\ng(b: 2, a<|>: 1);\n",
            "Use positional arguments",
            "<?php\nfunction g(int $a, int $b) {}\ng(1, 2);\n",
        ),
        (
            "<?php\n$f = str<|>len(...);\n",
            "Convert first-class callable to a closure",
            "<?php\n$f = fn(...$args) => strlen(...$args);\n",
        ),
        (
            "<?php\nfunction greeting(string $name, int $age): string {\n    $s = spr<|>intf('Hi %s, you are %d', $name, $age);\n    return $s;\n}\n",
            "Convert 'sprintf()' to interpolation",
            "<?php\nfunction greeting(string $name, int $age): string {\n    $s = \"Hi {$name}, you are {$age}\";\n    return $s;\n}\n",
        ),
        (
            "<?php\n[$a, $<|>b] = f();\n",
            "Convert '[]' to 'list()'",
            "<?php\nlist($a, $b) = f();\n",
        ),
    ];
    let mut failures = Vec::new();
    for (source, title, expected) in cases {
        match intention(source, title, Some((8, 3))) {
            Some(actual) if actual == *expected => {}
            Some(actual) => failures.push(format!(
                "{title}:\n--- expected\n{expected}--- actual\n{actual}"
            )),
            None => failures.push(format!("{title}: not offered for {source:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn sprintf_conversion_rejects_unknown_integers_and_complex_expressions() {
    for source in [
        "<?php\n$s = spr<|>intf('%d', $age);\n",
        "<?php\n$s = spr<|>intf('%s', $a + $b);\n",
        "<?php\n$s = spr<|>intf('%s', strtoupper($name));\n",
    ] {
        assert!(
            intention(source, "Convert 'sprintf()' to interpolation", Some((8, 3))).is_none(),
            "unsafe conversion offered for {source:?}"
        );
    }
}

#[test]
fn create_member_in_another_project_file() {
    let main = PathBuf::from("/project/src/Main.php");
    let user = PathBuf::from("/project/src/User.php");
    let user_text = "<?php\nnamespace App;\n\nclass User\n{\n    public function name(): string { return ''; }\n}\n";
    let code = "<?php\nnamespace App;\n\nfunction f(User $u) {\n    $u->ac<|>tivate();\n}\n";
    let at = code.find("<|>").unwrap();
    let text = code.replace("<|>", "");
    let db = db_with(&[(main.clone(), text), (user.clone(), user_text.to_string())]);
    let found = intentions::intentions_at(
        &db,
        &main,
        rustphp_core::TextSize::from(at as u32),
        &Options::default(),
        &|_: &str| Vec::new(),
    );
    let create = found
        .iter()
        .find(|i| i.title == "Create method 'activate' in User.php")
        .unwrap_or_else(|| panic!("{:?}", found.iter().map(|i| &i.title).collect::<Vec<_>>()));
    let (path, edits) = create.other_file.clone().unwrap();
    assert_eq!(path, user);
    assert!(create.edits.is_empty());
    let applied = apply(user_text, &edits);
    assert!(
        applied.contains("    public function activate()\n    {\n    }\n}\n"),
        "{applied}"
    );
}

#[test]
fn create_from_usage_respects_project_ownership_and_unsaved_targets() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let external = scratch.path().join("external");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let main = root.join("src/Main.php");
    let user = root.join("src/User.php");
    let outside = external.join("External.php");
    let code = "<?php\nnamespace App;\nfunction run(User $u, \\External $e) { $u->missing(); $e->missing(); }\n";
    let source = MemorySource::new();
    source.insert(&main, code);
    source.insert(&user, "<?php\nnamespace App;\nclass User {}\n");
    source.insert(&outside, "<?php\nclass External {}\n");
    let db = PhpDb::new(Arc::new(source));
    let unsaved = "<?php\nnamespace App;\nclass User { // unsaved member\n}\n";
    db.set_overlay(user.clone(), unsaved);
    let composer =
        composer::ComposerFacts::parse(&root, r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#)
            .unwrap();
    let options = Options {
        composer: Some(Arc::new(composer)),
        ..Default::default()
    };
    let at = |first: bool| {
        let offset = if first {
            code.find("$u->missing").unwrap() + 5
        } else {
            code.find("$e->missing").unwrap() + 5
        };
        rustphp_core::TextSize::from(offset as u32)
    };
    let proposed = intentions::intentions_at(&db, &main, at(true), &options, &|_| Vec::new());
    let create = proposed
        .iter()
        .find(|intent| intent.title.contains("Create method 'missing'"))
        .unwrap();
    let (target, edits) = create.other_file.as_ref().unwrap();
    assert_eq!(target, &user);
    assert!(apply(unsaved, edits).contains("// unsaved member"));
    assert!(apply(unsaved, edits).contains("function missing()"));
    let external_intentions =
        intentions::intentions_at(&db, &main, at(false), &options, &|_| Vec::new());
    assert!(!external_intentions
        .iter()
        .any(|intent| intent.other_file.is_some()));

    #[cfg(unix)]
    {
        let linked = root.join("src/Linked.php");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        let source = MemorySource::new();
        source.insert(
            &main,
            "<?php namespace App; function run(Linked $item) { $item->missing(); }",
        );
        source.insert(&linked, "<?php namespace App; class Linked {}\n");
        let linked_db = PhpDb::new(Arc::new(source));
        let text = linked_db.text(&main).unwrap();
        let at = text.find("missing").unwrap();
        let found = intentions::intentions_at(
            &linked_db,
            &main,
            rustphp_core::TextSize::from(at as u32),
            &options,
            &|_| Vec::new(),
        );
        assert!(!found.iter().any(|intent| intent.other_file.is_some()));
        // The first check covers a dangling external destination represented
        // only by source texts; an existing external file must also stay owned
        // by its physical location, irrespective of the lexical project path.
        std::fs::write(&outside, "<?php class External {}\n").unwrap();
        let existing = intentions::intentions_at(
            &linked_db,
            &main,
            rustphp_core::TextSize::from(at as u32),
            &options,
            &|_| Vec::new(),
        );
        assert!(!existing.iter().any(|intent| intent.other_file.is_some()));
    }
}

#[test]
fn create_class_prefers_configured_in_project_psr4_root() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let main = root.join("src/Main.php");
    let code = "<?php namespace Shop; new Missing();";
    let source = MemorySource::new();
    source.insert(&main, code);
    let db = PhpDb::new(Arc::new(source));
    let composer =
        composer::ComposerFacts::parse(&root, r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#)
            .unwrap();
    let options = Options {
        composer: Some(Arc::new(composer)),
        root_prefixes: vec![("Shop".into(), root.join("src"))],
        ..Default::default()
    };
    let at = rustphp_core::TextSize::from(code.find("Missing").unwrap() as u32);
    let proposals = intentions::intentions_at(&db, &main, at, &options, &|_| Vec::new());
    assert!(proposals.iter().any(|intent| {
        intent
            .new_file
            .as_ref()
            .is_some_and(|(path, _)| path == &root.join("src/Missing.php"))
    }));
    db.set_overlay(root.join("src/Missing.php"), "<?php class Unsaved {}\n");
    let occupied = intentions::intentions_at(&db, &main, at, &options, &|_| Vec::new());
    assert!(!occupied.iter().any(|intent| intent.new_file.is_some()));

    #[cfg(unix)]
    {
        let external = scratch.path().join("external");
        std::fs::create_dir_all(&external).unwrap();
        std::os::unix::fs::symlink(&external, root.join("linked")).unwrap();
        let linked = Options {
            root_prefixes: vec![("Shop".into(), root.join("linked"))],
            ..options
        };
        let proposals = intentions::intentions_at(&db, &main, at, &linked, &|_| Vec::new());
        assert!(!proposals.iter().any(|intent| intent.new_file.is_some()));
    }
}

#[test]
fn psr4_filename_mismatch_offers_a_safe_move_alongside_class_rename() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let original = src.join("Old.php");
    let target = src.join("Box.php");
    let text = "<?php namespace App; class Box {}\n";
    std::fs::write(&original, text).unwrap();
    let source = MemorySource::new();
    source.insert(&original, text);
    let db = PhpDb::new(Arc::new(source));
    let options = Options {
        root_prefixes: vec![("App".into(), src)],
        ..Default::default()
    };
    let fixes = || {
        inspect_with(&db, &original, &options)
            .into_iter()
            .find(|problem| {
                problem.diagnostic.code == PSR4_MISMATCH
                    && problem.diagnostic.message.contains("must be declared")
            })
            .unwrap()
            .fixes
            .into_iter()
            .map(|fix| fix.title)
            .collect::<Vec<_>>()
    };
    assert!(fixes()
        .iter()
        .any(|title| title.contains("Rename the class")));
    assert!(fixes().iter().any(|title| title == "Move file to Box.php"));
    db.set_overlay(target.clone(), "<?php class OpenBuffer {}\n");
    assert!(!fixes().iter().any(|title| title == "Move file to Box.php"));
    db.remove_overlay(&target);
    std::fs::write(&target, "<?php class Existing {}\n").unwrap();
    assert!(!fixes().iter().any(|title| title == "Move file to Box.php"));
}

#[test]
fn psr4_checks_use_source_root_prefixes_without_composer() {
    let source = "<?php\nnamespace Shop\\Wrong;\n\nfinal class Cart\n{\n}\n";
    let path = PathBuf::from("/project/lib/Billing/Cart.php");
    let db = db_with(&[(path.clone(), source.to_string())]);
    let options = Options {
        root_prefixes: vec![("Shop".into(), PathBuf::from("/project/lib"))],
        ..Default::default()
    };
    let messages: Vec<String> = inspect_with(&db, &path, &options)
        .into_iter()
        .filter(|p| p.diagnostic.code == PSR4_MISMATCH)
        .map(|p| p.diagnostic.message)
        .collect();
    assert_eq!(
        messages,
        ["Namespace 'Shop\\Wrong' does not match the directory: PSR-4 expects 'Shop\\Billing'"]
    );
}

#[test]
fn psr4_inspection_prefers_edited_source_prefix_over_composer() {
    let source = include_str!("../../tests/fixtures/php-psr4/Cart.php");
    let path = PathBuf::from("/project/src/Billing/Cart.php");
    let db = db_with(&[(path.clone(), source.to_string())]);
    let composer = composer::ComposerFacts::parse(
        Path::new("/project"),
        r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
    )
    .unwrap();
    let options = Options {
        composer: Some(Arc::new(composer)),
        root_prefixes: vec![("Shop".into(), PathBuf::from("/project/src"))],
        ..Default::default()
    };
    let messages: Vec<String> = inspect_with(&db, &path, &options)
        .into_iter()
        .filter(|p| p.diagnostic.code == PSR4_MISMATCH)
        .map(|p| p.diagnostic.message)
        .collect();
    assert_eq!(
        messages,
        ["Namespace 'Shop\\Wrong' does not match the directory: PSR-4 expects 'Shop\\Billing'"]
    );
}

#[test]
fn project_wide_inspections_without_golden_fixtures() {
    let files = vec![
        (
            PathBuf::from("/project/src/Dup.php"),
            "<?php\nnamespace App;\nclass Dup {}\n".to_string(),
        ),
        (
            PathBuf::from("/project/src/Copy.php"),
            "<?php\nnamespace App;\nclass Dup {}\nclass Extra {}\n".to_string(),
        ),
        (
            PathBuf::from("/project/vendor/acme/lib/src/Hidden.php"),
            "<?php\nnamespace Acme;\n/** @internal */\nclass Hidden {}\n".to_string(),
        ),
        (
            PathBuf::from("/project/src/Use.php"),
            "<?php\nnamespace App;\nfunction f() {\n    return new \\Acme\\Hidden();\n}\n"
                .to_string(),
        ),
    ];
    let db = db_with(&files);
    let codes = |path: &str| -> Vec<String> {
        inspect_with(&db, Path::new(path), &Options::default())
            .into_iter()
            .map(|p| p.diagnostic.code.to_string())
            .collect()
    };
    let copy = codes("/project/src/Copy.php");
    assert!(
        copy.iter()
            .any(|c| c == registry::MULTIPLE_CLASS_DECLARATIONS),
        "{copy:?}"
    );
    assert!(
        copy.iter().any(|c| c == registry::MULTIPLE_CLASSES_IN_FILE),
        "{copy:?}"
    );
    let uses = codes("/project/src/Use.php");
    assert!(
        uses.iter().any(|c| c == registry::INTERNAL_USAGE),
        "{uses:?}"
    );
    // Inside its own package the @internal class is fine.
    assert!(!codes("/project/vendor/acme/lib/src/Hidden.php")
        .iter()
        .any(|c| c == registry::INTERNAL_USAGE));
}

/// Members of a class whose ancestor is not declared (an uninstalled dev
/// dependency such as PHPUnit's `TestCase`) are not reported undefined;
/// a complete hierarchy still is.
#[test]
fn incomplete_hierarchies_do_not_report_undefined_members() {
    let path = PathBuf::from("/p/src/FooTest.php");
    let text = "<?php\nnamespace App\\Tests;\n\nuse PHPUnit\\Framework\\TestCase;\n\nabstract class Base extends TestCase {}\n\nfinal class FooTest extends Base\n{\n    public function testIt(): void\n    {\n        $this->assertSame(1, 1);\n        self::assertTrue(true);\n        $this->helper->x;\n    }\n}\n\nfinal class Known\n{\n    public function run(): void\n    {\n        $this->missing();\n    }\n}\n";
    let db = db_with(&[(path.clone(), text.to_string())]);
    let problems = super::inspect(&db, &path);
    let methods: Vec<String> = problems
        .iter()
        .filter(|p| {
            p.diagnostic.code.as_str() == UNDEFINED_METHOD
                || p.diagnostic.code.as_str() == UNDEFINED_FIELD
        })
        .map(|p| p.diagnostic.message.clone())
        .collect();
    assert_eq!(
        methods,
        ["Method 'missing' not found in 'Known'"],
        "{}",
        render(text, &problems)
    );

    let path = PathBuf::from("/p/src/External.php");
    let text = r#"<?php
namespace App\Tests;
class ViaTrait {
    use \Optional\MissingTrait;
    public function run(): void { $this->unknown(); }
}
class ViaInterface implements \Optional\MissingInterface {
    public function run(): void { $this->unknown(); }
}
"#;
    let db = db_with(&[(path.clone(), text.to_string())]);
    let problems = super::inspect(&db, &path);
    assert!(
        !problems
            .iter()
            .any(|p| p.diagnostic.code.as_str() == UNDEFINED_METHOD),
        "{}",
        render(text, &problems)
    );
}

#[test]
fn unresolved_mixins_do_not_report_undefined_members() {
    let path = PathBuf::from("/p/src/Mixins.php");
    let text = r#"<?php
namespace App;
/** @mixin \Optional\Extension */
class WithMixin {
    public function run(): void {
        $this->providedByExtension();
        $this->providedProperty->run();
    }
}
/** @mixin \Optional\Extension */
class ParentWithMixin {}
class ChildWithMixin extends ParentWithMixin {
    public function run(): void { $this->inheritedExtensionMethod(); }
}
class KnownMixin {
    public function provided(): void {}
}
/** @mixin KnownMixin */
class WithKnownMixin {
    public function run(): void {
        $this->provided();
        $this->missingFromKnownMixin();
    }
}
class Complete {
    public function run(): void { $this->missing(); }
}
"#;
    let db = db_with(&[(path.clone(), text.to_string())]);
    let problems = super::inspect(&db, &path);
    let members: Vec<String> = problems
        .iter()
        .filter(|p| {
            p.diagnostic.code.as_str() == UNDEFINED_METHOD
                || p.diagnostic.code.as_str() == UNDEFINED_FIELD
        })
        .map(|p| p.diagnostic.message.clone())
        .collect();
    assert_eq!(
        members,
        [
            "Method 'missingFromKnownMixin' not found in 'WithKnownMixin'",
            "Method 'missing' not found in 'Complete'",
        ],
        "{}",
        render(text, &problems)
    );
}

#[test]
fn compact_extract_symbol_evidence_keeps_variable_inspections_enabled() {
    let path = Path::new("/project/symbols.php");
    let check = |text: &str| {
        let files = MemorySource::new();
        files.insert(path, text);
        let db = PhpDb::new(Arc::new(files));
        inspect(&db, path)
            .into_iter()
            .filter(|p| {
                matches!(
                    p.diagnostic.code.as_str(),
                    UNDEFINED_VARIABLE | UNUSED_PARAMETER | UNUSED_LOCAL
                )
            })
            .map(|p| p.diagnostic.message)
            .collect::<Vec<_>>()
    };
    let messages = check(
        "<?php function f($used,$unused) {$kept=1; $dead=2; compact('used',['kept','missing']);}",
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Undefined variable '$missing'")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Parameter '$unused'")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Local variable '$dead'")),
        "{messages:?}"
    );
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("'$used'") || m.contains("'$kept'")),
        "{messages:?}"
    );
    let messages=check("<?php function f($unused) {extract(['name'=>'Ada'],EXTR_PREFIX_ALL,'p'); echo $p_name; echo $missing;}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Undefined variable '$missing'")),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("'$p_name'")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Parameter '$unused'")),
        "{messages:?}"
    );
    // Unknown names can read any local, but cannot define an ordinary missing variable.
    let messages = check("<?php function f($name,$maybe) {compact($name); echo $missing;}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Undefined variable '$missing'")),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("Parameter '$maybe'")),
        "{messages:?}"
    );
    // Unknown extraction may introduce locals, yet does not read every parameter.
    let messages = check("<?php function f($data,$unused) {extract($data); echo $maybe;}");
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("Undefined variable '$maybe'")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Parameter '$unused'")),
        "{messages:?}"
    );
}

#[test]
fn custom_compact_extract_functions_do_not_get_builtin_variable_privileges() {
    let files = MemorySource::new();
    let path = Path::new("/project/custom-symbols.php");
    files.insert(path,"<?php namespace App; function compact($name): array {return [];} function extract($data): void {} function f($unused) {compact('unused'); extract(['created'=>1]); echo $created;}");
    let db = PhpDb::new(Arc::new(files));
    let messages = inspect(&db, path)
        .into_iter()
        .map(|p| p.diagnostic.message)
        .collect::<Vec<_>>();
    assert!(
        messages.iter().any(|m| m.contains("Parameter '$unused'")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Undefined variable '$created'")),
        "{messages:?}"
    );
}

#[test]
fn immutable_class_scopes_and_storage_mutations() {
    let code = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php
use @STUBNS@\Immutable as Frozen;
#[Frozen]
class FrozenDto {
    public int $id = 0;
    public array $items = [];
    public object $child;
    public function __construct() { $this->id = 1; }
    public function change() {
        $this->id += 1;
        ++$this->id;
        $this->id--;
        $this->items[] = 1;
        unset($this->items[0]);
        $alias =& $this->id;
        $array = [&$this->id];
        foreach ($this->items as &$value) {}
        foreach ([1] as $this->id) {}
        $readKey = [$this->id => &$value];
        mutate($this->id);
        mutate(value: $this->id);
        read($this->id);
        $this->child->field = 1;
    }
}
function mutate(&$value) {}
function read($value) {}
#[Frozen(Frozen::PRIVATE_WRITE_SCOPE)]
class PrivateDto {
    public int $own = 0;
    public function change(PrivateDto $other) { $other->own += 1; }
}
#[Frozen(allowedWriteScope: Frozen::PROTECTED_WRITE_SCOPE)]
class ProtectedDto { public int $protectedValue = 0; }
class ChildDto extends ProtectedDto {
    public function change() { $this->protectedValue++; }
}
function outside(PrivateDto $private, ProtectedDto $protected) {
    $private->own = 1;
    $protected->protectedValue = 1;
}
"#,
    );
    let path = PathBuf::from("/project/immutable_scopes.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let names: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == IMMUTABLE_PROPERTY_WRITE)
        .map(|problem| {
            let range = problem.diagnostic.range;
            &code[usize::from(range.start())..usize::from(range.end())]
        })
        .collect();
    assert_eq!(
        names,
        [
            "id",
            "id",
            "id",
            "items",
            "items",
            "id",
            "id",
            "items",
            "id",
            "id",
            "id",
            "own",
            "protectedValue"
        ],
        "{}",
        render(code, &problems)
    );
}

#[test]
fn immutable_property_policy_overrides_class_and_ignores_unresolved_contracts() {
    let code = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php
use @STUBNS@\Immutable as Frozen;
#[Frozen]
class Dto {
    #[Frozen('private')]
    public int $relaxed = 0;
    #[Frozen(UNKNOWN_SCOPE)]
    public int $unknown = 0;
    public function change() { $this->relaxed++; $this->unknown++; }
}
#[Attribute] class Immutable {}
class Ordinary {
    #[Immutable] public int $value = 0;
    public function change() { $this->value++; }
}
trait Fields { #[Frozen] public int $traitValue = 0; }
class UsesFields {
    use Fields;
    public function __construct() { $this->traitValue = 1; }
    public function change() { $this->traitValue++; }
}
trait PlainFields { public int $plainTrait = 0; }
#[Frozen]
class FrozenConsumer {
    use PlainFields;
    public function __construct() { $this->plainTrait = 1; }
    public function change() { $this->plainTrait++; }
}
#[Frozen]
class Promoted {
    public function __construct(public int $promoted = 0) { $this->promoted = 1; }
    public function change() { $this->promoted++; }
}
"#,
    );
    let path = PathBuf::from("/project/immutable_policies.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let names: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == IMMUTABLE_PROPERTY_WRITE)
        .map(|problem| {
            let range = problem.diagnostic.range;
            &code[usize::from(range.start())..usize::from(range.end())]
        })
        .collect();
    assert_eq!(
        names,
        ["traitValue", "plainTrait", "promoted"],
        "{}",
        render(code, &problems)
    );
}

#[test]
fn immutable_static_storage_and_reference_arguments() {
    let code = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php
use @STUBNS@\Immutable;
#[Immutable(Immutable::PRIVATE_WRITE_SCOPE)]
class Shared {
    public static int $counter = 0;
    public static function own() { self::$counter++; }
}
function &referenceEscape() { return Shared::$counter; }
function mutateStatic() {
    Shared::$counter += 1;
    unset(Shared::$counter);
    reference(Shared::$counter);
    $alias =& Shared::$counter;
}
function reference(&$value) {}
"#,
    );
    let path = PathBuf::from("/project/immutable_static.php");
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let writes: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == IMMUTABLE_PROPERTY_WRITE)
        .collect();
    assert_eq!(writes.len(), 5, "{}", render(code, &problems));
    for problem in writes {
        let range = problem.diagnostic.range;
        assert_eq!(
            &code[usize::from(range.start())..usize::from(range.end())],
            "$counter"
        );
    }
}

#[test]
fn redundant_casts_preserve_literal_kinds_and_collection_facts() {
    let path = PathBuf::from("/redundant-literal-casts.php");
    let code = "<?php $a=(int) 42; $b=(float) 1.5; $c=(string) 'text'; $d=(bool) true; $e=(array) [1]; $f=(float) 42; $g=(int) '42';";
    let db = db_with(&[(path.clone(), code.into())]);
    let problems = inspect(&db, &path);
    let casts: Vec<_> = problems
        .iter()
        .filter(|problem| problem.diagnostic.code == REDUNDANT_CAST)
        .collect();
    assert_eq!(casts.len(), 5, "{}", render(code, &problems));
    let replacements: Vec<_> = casts
        .iter()
        .map(|problem| {
            assert_eq!(problem.fixes.len(), 1);
            assert_eq!(problem.fixes[0].title, "Remove the cast");
            let (range, replacement) = &problem.fixes[0].edits[0];
            let original = &code[usize::from(range.start())..usize::from(range.end())];
            assert!(original.ends_with(replacement.as_str()));
            replacement.as_str()
        })
        .collect();
    assert_eq!(replacements, ["42", "1.5", "'text'", "true", "[1]"]);
}

#[path = "generic_collection_contract_tests.rs"]
mod generic_collection_contract_tests;

#[path = "generic_defaults_variance_tests.rs"]
mod generic_defaults_variance_tests;

#[test]
fn runtime_methods_introduced_after_the_level_are_reported() {
    let path = PathBuf::from("/project/lazy.php");
    let source = "<?php\n$d = new \\DateTimeImmutable();\n$micro = $d->getMicrosecond();\n$stamp = $d->getTimestamp();\n";
    let db = db_with(&[(path.clone(), source.into())]);
    for (level, expected) in [((8, 3), 1), ((8, 4), 0)] {
        let problems = inspect_with(
            &db,
            &path,
            &Options {
                level: Some(level),
                ..Default::default()
            },
        );
        let unavailable: Vec<_> = problems
            .iter()
            .filter(|problem| problem.diagnostic.code == UNAVAILABLE_ELEMENT)
            .collect();
        assert_eq!(unavailable.len(), expected, "{}", render(source, &problems));
        if let Some(problem) = unavailable.first() {
            assert!(
                problem.diagnostic.message.contains("getMicrosecond")
                    && problem.diagnostic.message.contains("since PHP 8.4"),
                "{}",
                problem.diagnostic.message
            );
        }
    }
}

/// Every registered PHP inspection has a golden fixture under
/// `tests/fixtures/php-inspections`, except the project-wide ones (several
/// files, `composer.json`, `vendor/` or `.rustphp.meta.php` inputs), which
/// list their unit tests here instead.
#[test]
fn every_php_inspection_has_a_golden_fixture_or_a_project_wide_test() {
    const PROJECT_WIDE: &[(&str, &str)] = &[
        (METADATA_DIRECTIVE, "meta_editor"),
        (
            MULTIPLE_CLASS_DECLARATIONS,
            "project_wide_inspections_without_golden_fixtures",
        ),
        (
            MULTIPLE_CLASSES_IN_FILE,
            "project_wide_inspections_without_golden_fixtures",
        ),
        (
            INTERNAL_USAGE,
            "project_wide_inspections_without_golden_fixtures",
        ),
        (UNUSED_DECLARATION, "project_unused_tests"),
        (
            UNDEFINED_NAMESPACE,
            "namespaces_tests (needs a complete namespace inventory)",
        ),
        (COMPOSER_DEV_DEPENDENCY, "composer_dependencies_of_php_code"),
        (COMPOSER_UNDECLARED, "composer_dependencies_of_php_code"),
        (
            COMPOSER_LOCK_SYNC,
            "composer_json_reports_lock_and_install_state",
        ),
        (
            COMPOSER_NOT_INSTALLED,
            "composer_json_reports_lock_and_install_state",
        ),
        (COMPOSER_UNUSED, "composer_unused_tests"),
        (IMMUTABLE_PROPERTY_WRITE, "metadata_insights"),
        (UNEXPECTED_ARGUMENT_VALUE, "metadata_insights"),
        (UNEXPECTED_RETURN_VALUE, "metadata_insights"),
        (PROPERTY_HOOK, "declaration_rules_tests"),
        (INFINITE_RECURSION, "probable_bugs_tests"),
        (TEMPLATE_VARIANCE, "generic_defaults_variance_tests"),
    ];
    let mut expected = String::new();
    for entry in std::fs::read_dir(fixtures()).unwrap().flatten() {
        if entry.path().extension().is_some_and(|e| e == "expected") {
            expected.push_str(&std::fs::read_to_string(entry.path()).unwrap());
        }
    }
    let missing: Vec<&str> = PHP_REGISTRY
        .iter()
        .map(|e| e.id)
        .filter(|id| !expected.contains(id) && !PROJECT_WIDE.iter().any(|(p, _)| p == id))
        .collect();
    assert!(
        missing.is_empty(),
        "inspections without a golden fixture: {missing:?}"
    );
}
