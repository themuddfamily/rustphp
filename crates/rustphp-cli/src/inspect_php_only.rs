//! PHP-only `rustphp inspect` when Python semantic queries are disabled.
//!
//! This retains native PHP inspections and the existing report formats without
//! constructing a Python interpreter, module resolver or inference database.
use rustphp_core::vfs::PlainCanonicalize as _;

use std::io::Write;
use std::path::{Path, PathBuf};

use rustphp_core::Severity;
use rustphp_settings::Settings;

use crate::args::{InspectArgs, ReportFormat};
use crate::profile::{self, Profile};
use crate::report;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub inspection: String,
    pub severity: Severity,
    pub path: PathBuf,
    pub rel: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub length: usize,
    pub message: String,
    pub snippet: String,
}

/// No Python inspections are registered in the PHP-only report catalog.
pub const CATALOG: &[(&str, &str, &str, Severity)] = &[];

pub fn describe(id: &str) -> (String, &'static str) {
    crate::php_inspect::describe(id).unwrap_or_else(|| (id.to_string(), "PHP"))
}

fn collect_php(
    project: &Path,
    scope: &rustphp_project::ProjectScope,
    changes: bool,
) -> Result<Vec<PathBuf>, String> {
    let paths = if changes {
        let repo = rustphp_vcs::GitRepo::discover(project)
            .ok_or_else(|| format!("-changes needs a Git repository in {}", project.display()))?;
        repo.status()
            .map_err(|e| format!("git status: {e}"))?
            .into_iter()
            .filter(|e| {
                !matches!(
                    e.status,
                    rustphp_vcs::FileStatus::Deleted | rustphp_vcs::FileStatus::Ignored
                )
            })
            .map(|e| e.path.canonicalize_plain().unwrap_or(e.path))
            .collect()
    } else {
        rustphp_project::files::project_files_in(scope)
    };
    let mut paths: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| scope.contains(path) && path.is_file() && crate::php_format::is_php(path))
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn position(text: &str, byte: usize) -> (usize, usize) {
    let byte = rustphp_core::floor_char_boundary(text, byte.min(text.len()));
    let prefix = &text[..byte];
    (
        prefix.bytes().filter(|b| *b == b'\n').count() + 1,
        prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

fn finding(
    project: &Path,
    path: &Path,
    text: &str,
    diagnostic: &rustphp_core::Diagnostic,
    profile: &Profile,
) -> Option<Finding> {
    let id = diagnostic.code.to_string();
    if !profile.is_enabled(&id) || profile.ignores(&id, &diagnostic.message) {
        return None;
    }
    let start = usize::from(diagnostic.range.start()).min(text.len());
    let end = usize::from(diagnostic.range.end()).clamp(start, text.len());
    let first = rustphp_core::floor_char_boundary(text, start);
    let last = rustphp_core::floor_char_boundary(text, end);
    let highlighted = &text[first..last];
    let (line, column) = position(text, start);
    let (end_line, end_column) = position(text, end);
    Some(Finding {
        inspection: id.clone(),
        severity: profile.severity_of(&id, diagnostic.severity),
        path: path.to_path_buf(),
        rel: path
            .strip_prefix(project)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/"),
        line,
        column,
        end_line,
        end_column,
        length: highlighted.chars().count(),
        message: diagnostic.message.clone(),
        snippet: highlighted
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect(),
    })
}

/// Run native PHP inspections and write reports in the requested format.
pub fn run(
    args: &InspectArgs,
    settings: &Settings,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let project = match args.project.canonicalize_plain() {
        Ok(project) if project.is_dir() => project,
        Ok(project) => {
            let _ = writeln!(
                err,
                "rustphp inspect: {} is not a folder",
                project.display()
            );
            return 2;
        }
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {}: {error}", args.project.display());
            return 2;
        }
    };
    let profile = match profile::resolve(&args.profile, &project, settings) {
        Ok(profile) => profile,
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    };
    let scope = match &args.dir {
        Some(dir) => {
            let path = if dir.is_absolute() || dir.exists() {
                dir.clone()
            } else {
                project.join(dir)
            };
            match path.canonicalize_plain() {
                Ok(path) if path.is_dir() && path.starts_with(&project) => path,
                Ok(path) => {
                    let _ = writeln!(
                        err,
                        "rustphp inspect: -d {}: not a folder inside {}",
                        path.display(),
                        project.display()
                    );
                    return 2;
                }
                Err(error) => {
                    let _ = writeln!(err, "rustphp inspect: -d {}: {error}", dir.display());
                    return 2;
                }
            }
        }
        None => project.clone(),
    };
    let workspace = match rustphp_project::WorkspaceSnapshot::try_load(vec![project.clone()]) {
        Ok(workspace) => workspace,
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    };
    let scope = if args.dir.is_some() {
        rustphp_project::ProjectScope::new(scope).with_excluded(workspace.excluded.iter().cloned())
    } else {
        workspace.scope()
    };
    let mut scope = scope;
    crate::php_inspect::exclude_composer_vendor(&project, &mut scope);
    let files = match collect_php(&project, &scope, args.changes) {
        Ok(files) => files,
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    };
    let policy = match rustphp_analysis::inspections::infrastructure::Policy::from_settings(
        &profile.groups.profiles,
        Some(&project),
        true,
    ) {
        Ok(policy) => Some(policy),
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    };
    let batch_token = rustphp_core::CancellationToken::new();
    let unused_batch = match crate::php_inspect::ProjectUnusedBatch::prepare(
        &workspace,
        policy.as_ref(),
        &batch_token,
    ) {
        Ok(batch) => batch,
        Err(error) => {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    };
    if let Some(batch) = &unused_batch {
        if let Err(error) = batch.validate_selected(&files) {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    }
    let cache = rustphp_analysis::php::project::default_cache_dir();
    let mut php = (!files.is_empty()).then(|| {
        crate::php_inspect::PhpInspector::new(
            &project,
            cache.as_deref(),
            policy.clone(),
            &format!("{}:{:?}", profile.name, profile.source),
        )
    });
    if let (Some(batch), Some(php)) = (&unused_batch, php.as_mut()) {
        batch.freeze_inspector(php);
    }
    let dictionary = profile.groups.spelling.then(|| {
        let words = rustphp_spell::load_user_words(Settings::config_dir().join("dictionary.txt"))
            .unwrap_or_default();
        rustphp_spell::Dictionary::bundled().with_user_words(&words)
    });
    let mut findings = Vec::new();
    for path in &files {
        if args.verbosity >= 2 {
            let _ = writeln!(
                out,
                "Inspecting {}",
                path.strip_prefix(&project).unwrap_or(path).display()
            );
        }
        let text = unused_batch
            .as_ref()
            .and_then(|b| b.texts().get(path))
            .map(|t| Ok(t.to_string()))
            .unwrap_or_else(|| std::fs::read_to_string(path));
        let Ok(text) = text else {
            continue;
        };
        if let Some(php) = &php {
            let mut diagnostics = php.diagnostics(path, &text);
            if let Some(dictionary) = &dictionary {
                let mut problems = rustphp_analysis::file_analysis::php_spelling_problems(
                    &text,
                    dictionary,
                    rustphp_analysis::file_analysis::DictionaryActionPolicy::ReplacementsOnly,
                );
                if let Some(policy) = &policy {
                    policy.apply(path, &mut problems);
                }
                diagnostics.extend(problems.into_iter().map(|problem| problem.diagnostic));
            }
            findings.extend(
                diagnostics
                    .iter()
                    .filter_map(|d| finding(&project, path, &text, d, &profile)),
            );
        }
    }
    if let Some(batch) = &unused_batch {
        for (path, diagnostic) in batch.diagnostics(&files, policy.as_ref()) {
            let text = &batch.texts()[&path];
            if let Some(mut item) = finding(&project, &path, text, &diagnostic, &profile) {
                item.severity = diagnostic.severity;
                findings.push(item);
            }
        }
        if let Err(error) = batch.validate(&batch_token) {
            let _ = writeln!(err, "rustphp inspect: {error}");
            return 2;
        }
    }
    findings.sort_by(|a, b| {
        (&a.rel, a.line, a.column, &a.inspection, &a.message).cmp(&(
            &b.rel,
            b.line,
            b.column,
            &b.inspection,
            &b.message,
        ))
    });
    findings.dedup();
    if let Err(error) = report::write(
        args.format,
        &args.output,
        &project,
        &profile,
        &findings,
        files.len(),
    ) {
        let _ = writeln!(
            err,
            "rustphp inspect: cannot write the results to {}: {error}",
            args.output.display()
        );
        return 2;
    }
    if args.format == ReportFormat::Plain && args.verbosity >= 1 {
        let _ = out.write_all(report::plain_text(&findings).as_bytes());
    }
    if args.verbosity >= 1 {
        let errors = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        let _ = writeln!(
            out,
            "{} PHP file(s) inspected, {} problem(s): {} error(s).",
            files.len(),
            findings.len(),
            errors
        );
    }
    if findings.iter().any(|f| f.severity == Severity::Error) {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_only_inspection_preserves_native_diagnostics_and_reports() {
        let project = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
        let output = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
        let source = project.path().join("Broken.php");
        std::fs::write(
            &source,
            "<?php class Broken { public function f() { new Missing(); } }",
        )
        .unwrap();
        let args = InspectArgs {
            project: project.path().to_path_buf(),
            profile: "Default".into(),
            output: output.path().to_path_buf(),
            dir: None,
            changes: false,
            format: ReportFormat::Plain,
            verbosity: 0,
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(&args, &Settings::default(), &mut out, &mut err);
        assert_ne!(code, 2, "{}", String::from_utf8_lossy(&err));
        let report = std::fs::read_to_string(output.path().join("inspections.txt")).unwrap();
        assert!(report.contains("PhpUndefinedClassInspection"), "{report}");
    }

    /// A Composer project outside Git: vendor/ is library code, not inspected.
    #[test]
    fn composer_vendor_is_not_inspected_without_git() {
        let project = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
        let output = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
        std::fs::write(project.path().join("composer.json"), "{}").unwrap();
        std::fs::create_dir_all(project.path().join("vendor/acme/lib")).unwrap();
        std::fs::write(
            project.path().join("vendor/acme/lib/Lib.php"),
            "<?php\nnew VendorMissing();\n",
        )
        .unwrap();
        std::fs::write(project.path().join("app.php"), "<?php\nnew AppMissing();\n").unwrap();
        let args = InspectArgs {
            project: project.path().to_path_buf(),
            profile: "Default".into(),
            output: output.path().to_path_buf(),
            dir: None,
            changes: false,
            format: ReportFormat::Plain,
            verbosity: 0,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_ne!(run(&args, &Settings::default(), &mut out, &mut err), 2);
        let report = std::fs::read_to_string(output.path().join("inspections.txt")).unwrap();
        assert!(report.contains("AppMissing"), "{report}");
        assert!(!report.contains("VendorMissing"), "{report}");
    }
}
