//! `phpstan.neon` (and `phpstan.neon.dist`, `phpstan.dist.neon`): the known
//! configuration keys with documentation, completion of keys and values,
//! and validation (NEON syntax, `level`, paths that do not exist).

use std::ops::Range;
use std::path::Path;

use serde_json::Value;

use super::neon::{self, NeonDocument};

/// Whether `path` is a NEON file, and whether it is PHPStan's.
pub fn is_neon(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("neon"))
        || path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with(".neon.dist"))
}

pub fn is_phpstan_config(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.starts_with("phpstan") && (n.ends_with(".neon") || n.ends_with(".neon.dist"))
    })
}

/// Top-level sections.
pub const SECTIONS: &[(&str, &str)] = &[
    (
        "includes",
        "Other configuration files to include (extensions, baseline).",
    ),
    (
        "parameters",
        "PHPStan parameters: level, paths, ignored errors, …",
    ),
    ("services", "Custom rules, extensions and services."),
    ("rules", "Rule classes to register."),
    (
        "parametersSchema",
        "Schema of custom parameters (for extensions).",
    ),
    ("conditionalTags", "Tags applied when a parameter is set."),
];

/// `parameters` keys.
pub const PARAMETERS: &[(&str, &str)] = &[
    ("level", "Rule level 0 (loosest) to 10 (strictest), or max."),
    ("paths", "Files and directories to analyse."),
    (
        "excludePaths",
        "Paths excluded from analysis (list, or analyse / analyseAndScan).",
    ),
    (
        "bootstrapFiles",
        "PHP files run before the analysis (autoloaders, constants).",
    ),
    ("scanFiles", "Files scanned for symbols but not analysed."),
    (
        "scanDirectories",
        "Directories scanned for symbols but not analysed.",
    ),
    ("stubFiles", "Stub files overriding PHPDoc of vendor code."),
    (
        "ignoreErrors",
        "Errors to ignore: messages/patterns with optional path, count, identifier.",
    ),
    (
        "reportUnmatchedIgnoredErrors",
        "Report ignoreErrors entries that matched nothing.",
    ),
    ("tmpDir", "Directory for the result cache."),
    (
        "phpVersion",
        "PHP version to analyse for (e.g. 80300, or {min, max}).",
    ),
    (
        "treatPhpDocTypesAsCertain",
        "Whether PHPDoc types are trusted like native types.",
    ),
    (
        "checkMissingCallableSignature",
        "Require callable signatures in PHPDoc.",
    ),
    (
        "checkUninitializedProperties",
        "Report typed properties not initialized in the constructor.",
    ),
    (
        "checkImplicitMixed",
        "Treat values without a type as mixed (strict).",
    ),
    ("checkExplicitMixed", "Report operations on explicit mixed."),
    (
        "checkBenevolentUnionTypes",
        "Check benevolent union types strictly.",
    ),
    (
        "checkTooWideReturnTypesInProtectedAndPublicMethods",
        "Report too wide return types of non-private methods.",
    ),
    (
        "rememberPossiblyImpureFunctionValues",
        "Remember return values of possibly impure functions.",
    ),
    (
        "polluteScopeWithLoopInitialAssignments",
        "Keep loop variables in scope after the loop.",
    ),
    (
        "polluteScopeWithAlwaysIterableForeach",
        "Keep foreach variables in scope after the loop.",
    ),
    (
        "inferPrivatePropertyTypeFromConstructor",
        "Infer private property types from the constructor.",
    ),
    (
        "universalObjectCratesClasses",
        "Classes allowing any property access.",
    ),
    (
        "dynamicConstantNames",
        "Constants whose value differs between environments.",
    ),
    (
        "earlyTerminatingMethodCalls",
        "Methods that never return (by class).",
    ),
    (
        "earlyTerminatingFunctionCalls",
        "Functions that never return.",
    ),
    ("exceptions", "Checked exceptions configuration."),
    (
        "parallel",
        "Parallel processing (maximumNumberOfProcesses, processTimeout, …).",
    ),
    (
        "editorUrl",
        "Editor URL for clickable error output (%%file%%, %%line%%).",
    ),
    ("editorUrlTitle", "Title of editor links."),
    (
        "errorFormat",
        "Default error formatter (table, raw, json, github, …).",
    ),
    ("tipsOfTheDay", "Show tips in the output."),
    ("featureToggles", "Opt-in to upcoming behavior."),
    ("strictRules", "Configuration of phpstan-strict-rules."),
    ("additionalConstructors", "Methods treated as constructors."),
    (
        "reportMaybesInMethodSignatures",
        "Report partial signature compatibility.",
    ),
    (
        "reportStaticMethodSignatures",
        "Check static method signatures against parents.",
    ),
    (
        "reportWrongPhpDocTypeInVarTag",
        "Report @var types not matching the native type.",
    ),
    (
        "reportAlwaysTrueInLastCondition",
        "Report always-true last conditions.",
    ),
    (
        "reportPossiblyNonexistentGeneralArrayOffset",
        "Report possibly missing array offsets.",
    ),
    (
        "checkFunctionNameCase",
        "Report wrong case in function names.",
    ),
    (
        "checkInternalClassCaseSensitivity",
        "Report wrong case in internal class names.",
    ),
];

const LEVELS: [&str; 12] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "max",
];

/// A completion proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeonCompletion {
    pub label: String,
    pub insert: String,
    pub detail: String,
    pub start: usize,
}

/// Completion at `offset` in a PHPStan configuration.
pub fn complete(text: &str, offset: usize) -> Vec<NeonCompletion> {
    let (path, prefix, in_key, start) = neon::context_at(text, offset);
    let lower = prefix.to_ascii_lowercase();
    let keys: &[(&str, &str)] = match (in_key, path.as_slice()) {
        (true, []) => SECTIONS,
        (true, [p]) if p == "parameters" => PARAMETERS,
        (false, [p, l]) if p == "parameters" && l == "level" => {
            return LEVELS
                .iter()
                .filter(|v| v.starts_with(&lower))
                .map(|v| NeonCompletion {
                    label: v.to_string(),
                    insert: v.to_string(),
                    detail: "rule level".into(),
                    start,
                })
                .collect();
        }
        (false, [p, b])
            if p == "parameters"
                && PARAMETERS.iter().any(|(k, _)| k == b)
                && is_bool_parameter(b) =>
        {
            return ["true", "false"]
                .iter()
                .filter(|v| v.starts_with(&lower))
                .map(|v| NeonCompletion {
                    label: v.to_string(),
                    insert: v.to_string(),
                    detail: String::new(),
                    start,
                })
                .collect();
        }
        _ => return Vec::new(),
    };
    // Keys already present in that mapping are skipped.
    let doc = neon::parse(text);
    keys.iter()
        .filter(|(k, _)| k.to_ascii_lowercase().starts_with(&lower))
        .filter(|(k, _)| {
            let mut p: Vec<&str> = path.iter().map(String::as_str).collect();
            p.push(k);
            *k == prefix || doc.member(&p).is_none()
        })
        .map(|(k, d)| NeonCompletion {
            label: k.to_string(),
            insert: format!("{k}: "),
            detail: d.to_string(),
            start,
        })
        .collect()
}

fn is_bool_parameter(name: &str) -> bool {
    name.starts_with("check")
        || name.starts_with("report")
        || name.starts_with("treat")
        || name.starts_with("remember")
        || name.starts_with("pollute")
        || name.starts_with("infer")
        || name == "tipsOfTheDay"
}

/// Documentation of the key at `offset`.
pub fn documentation_at(text: &str, offset: usize) -> Option<String> {
    let doc = neon::parse(text);
    let member = doc
        .members
        .iter()
        .find(|m| m.key_range.start <= offset && offset <= m.key_range.end)?;
    let key = member.path.last()?;
    let table = match member.path.len() {
        1 => SECTIONS,
        2 if member.path[0] == "parameters" => PARAMETERS,
        _ => return None,
    };
    table
        .iter()
        .find(|(k, _)| k == key)
        .map(|(k, d)| format!("**{k}**\n\n{d}"))
}

/// A problem in a NEON / PHPStan file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeonProblem {
    pub range: Range<usize>,
    pub message: String,
    pub error: bool,
}

/// Validates a NEON file: syntax for every `.neon`; for PHPStan
/// configurations also `level`, boolean parameters and the existence of
/// `includes`, `paths`, `bootstrapFiles`, `scanFiles`, `scanDirectories`
/// and `stubFiles` entries (relative to `dir`; entries with `%param%` or
/// wildcards are not checked).
pub fn validate(text: &str, path: &Path) -> Vec<NeonProblem> {
    let doc = neon::parse(text);
    let mut problems: Vec<NeonProblem> = doc
        .errors
        .iter()
        .map(|e| NeonProblem {
            range: e.range.clone(),
            message: e.message.clone(),
            error: true,
        })
        .collect();
    if !is_phpstan_config(path) {
        return problems;
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    if let (Some(level), Some(member)) = (
        doc.get(&["parameters", "level"]),
        doc.member(&["parameters", "level"]),
    ) {
        let ok = match level {
            Value::Number(n) => n.as_u64().is_some_and(|l| l <= 10),
            Value::String(s) => s == "max" || s.starts_with('%'),
            _ => false,
        };
        if !ok {
            problems.push(NeonProblem {
                range: member.value_range.clone(),
                message: "level must be 0 to 10 or max".into(),
                error: true,
            });
        }
    }
    for (key, _) in PARAMETERS.iter().filter(|(k, _)| is_bool_parameter(k)) {
        if let (Some(v), Some(m)) = (
            doc.get(&["parameters", key]),
            doc.member(&["parameters", key]),
        ) {
            if !v.is_boolean() && !v.as_str().is_some_and(|s| s.starts_with('%')) {
                problems.push(NeonProblem {
                    range: m.value_range.clone(),
                    message: format!("{key} must be true or false"),
                    error: true,
                });
            }
        }
    }
    let mut check_paths = |path_keys: &[&str], is_file: bool| {
        let Some(Value::Array(items)) = doc.get(path_keys) else {
            return;
        };
        for item in items {
            let Some(p) = item.as_str() else { continue };
            if p.contains('%') || p.contains('*') || p.contains('?') {
                continue;
            }
            let target = dir.join(p);
            let exists = if is_file {
                target.is_file()
            } else {
                target.exists()
            };
            if !exists {
                let range = value_range_of_item(text, &doc, path_keys, p);
                problems.push(NeonProblem {
                    range,
                    message: format!("`{p}` does not exist"),
                    error: false,
                });
            }
        }
    };
    check_paths(&["includes"], true);
    check_paths(&["parameters", "paths"], false);
    check_paths(&["parameters", "bootstrapFiles"], true);
    check_paths(&["parameters", "scanFiles"], true);
    check_paths(&["parameters", "scanDirectories"], false);
    check_paths(&["parameters", "stubFiles"], true);
    problems.sort_by_key(|p| p.range.start);
    problems
}

/// The range of a list item's text, found after its parent key.
fn value_range_of_item(
    text: &str,
    doc: &NeonDocument,
    parent: &[&str],
    item: &str,
) -> Range<usize> {
    let from = doc.member(parent).map_or(0, |m| m.key_range.end);
    match text[from..].find(item) {
        Some(i) => from + i..from + i + item.len(),
        None => from..from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_files() {
        assert!(is_phpstan_config(Path::new("/p/phpstan.neon")));
        assert!(is_phpstan_config(Path::new("/p/phpstan.neon.dist")));
        assert!(is_phpstan_config(Path::new("/p/phpstan.dist.neon")));
        assert!(!is_phpstan_config(Path::new("/p/config.neon")));
        assert!(is_neon(Path::new("/p/config.neon")));
        assert!(is_neon(Path::new("/p/phpstan.neon.dist")));
        assert!(!is_neon(Path::new("/p/x.yaml")));
    }

    #[test]
    fn completes_sections_parameters_and_values() {
        let labels = |text: &str| -> Vec<String> {
            complete(text, text.len())
                .into_iter()
                .map(|c| c.label)
                .collect()
        };
        assert_eq!(labels("par"), ["parameters", "parametersSchema"]);
        assert_eq!(
            labels("parameters:\n    level: 5\n    lev"),
            Vec::<String>::new()
        );
        assert_eq!(labels("parameters:\n    excl"), ["excludePaths"]);
        assert_eq!(labels("parameters:\n    level: m"), ["max"]);
        assert_eq!(
            labels("parameters:\n    reportUnmatchedIgnoredErrors: f"),
            ["false"]
        );
        let c = complete("parameters:\n    tmp", 19);
        assert_eq!(c[0].insert, "tmpDir: ");
        assert_eq!(c[0].start, 16);
        assert!(documentation_at("parameters:\n    level: 5\n", 18)
            .unwrap()
            .contains("Rule level"));
    }

    #[test]
    fn validates_levels_booleans_and_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("baseline.neon"), "").unwrap();
        let file = dir.path().join("phpstan.neon");
        let text = "includes:\n    - baseline.neon\n    - missing.neon\nparameters:\n    level: 11\n    paths:\n        - src\n        - tests\n        - %rootDir%/x\n    checkMissingCallableSignature: sometimes\n";
        let problems = validate(text, &file);
        let found: Vec<(&str, &str)> = problems
            .iter()
            .map(|p| (&text[p.range.clone()], p.message.as_str()))
            .collect();
        assert_eq!(found.len(), 4, "{found:#?}");
        assert_eq!(found[0], ("missing.neon", "`missing.neon` does not exist"));
        assert_eq!(found[1].0, "11");
        assert_eq!(found[2].0, "tests");
        assert_eq!(found[3].0, "sometimes");
        // Other NEON files get syntax checks only.
        assert!(validate("level: 99\n", &dir.path().join("config.neon")).is_empty());
        assert_eq!(validate("a: [\n", &dir.path().join("config.neon")).len(), 1);
    }
}
