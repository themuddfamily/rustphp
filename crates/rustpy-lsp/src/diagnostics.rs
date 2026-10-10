//! Diagnostics: syntax errors and the IDE's inspections (the same set the
//! editor shows for the active file: `inspections::inspect`, docstring /
//! signature mismatches, regex errors, grammar and spelling), with their quick
//! fixes kept for code actions.

use std::sync::Arc;

use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString};
use rustpy_core::{Severity, TextRange, TextSize};
use rustpy_semantic::inspections::{self, QuickFix};

use crate::snapshot::{DocView, Snapshot};

/// One problem of a file: the IDE diagnostic and its quick fixes.
#[derive(Clone, Debug)]
pub struct Problem {
    pub diagnostic: rustpy_core::Diagnostic,
    pub fixes: Vec<QuickFix>,
}

pub type FileProblems = Vec<Problem>;

/// All problems of `doc`, in text order.
pub fn problems(snap: &Snapshot, doc: &DocView) -> FileProblems {
    let file = &doc.file;
    let settings = &snap.config.settings;
    // "Add import" fixes only concern names the file uses.
    let referenced: std::collections::HashSet<&str> = file.scopes.references.iter().map(|r| r.name.as_str()).collect();
    let opts = snap.config.inspection_options(snap.index.project_symbols(|n| referenced.contains(n)), snap.python_version);
    let mut out: FileProblems = inspections::inspect(&snap.analysis, file, &opts).into_iter().map(|p| Problem { diagnostic: p.diagnostic, fixes: p.fixes }).collect();
    if file.is_stub {
        return out;
    }
    let text: &str = &file.text;
    if settings.inspections.grammar {
        for i in rustpy_grammar::check_python(text) {
            let range = TextRange::new(TextSize::new(i.range.start as u32), TextSize::new(i.range.end as u32));
            let fixes = i.replacements.iter().map(|r| QuickFix { title: format!("Replace with '{r}'"), edits: vec![(range, r.clone())] }).collect();
            out.push(Problem { diagnostic: rustpy_core::Diagnostic { range, severity: Severity::Typo, message: format!("Grammar: {}", i.message), code: "Grammar".into() }, fixes });
        }
    }
    if settings.inspections.spelling {
        for t in rustpy_spell::check_text(text, &spell_dictionary(), rustpy_spell::CheckOptions::default()) {
            let fixes = t.suggestions.iter().take(5).map(|s| QuickFix { title: format!("Change to '{s}'"), edits: vec![(t.range, s.clone())] }).collect();
            out.push(Problem { diagnostic: rustpy_core::Diagnostic { range: t.range, severity: Severity::Typo, message: format!("Typo: In word '{}'", t.word), code: "SpellCheckingInspection".into() }, fixes });
        }
    }
    // Docstring / signature mismatches (weak warnings).
    for (range, message) in rustpy_semantic::docstrings::docstring_problems(&snap.analysis, file) {
        out.push(Problem { diagnostic: rustpy_core::Diagnostic { range, severity: Severity::WeakWarning, message, code: "PyDocstring".into() }, fixes: Vec::new() });
    }
    // Regex injection errors.
    for inj in rustpy_regex::injections(text, &file.parse) {
        for e in rustpy_regex::check(&inj.pattern, inj.verbose) {
            let raw = text.get(usize::from(inj.string_range.start())..).is_some_and(|s| s.starts_with(['r', 'R']));
            let range = if raw { TextRange::new(inj.value_range.start() + e.range.start(), (inj.value_range.start() + e.range.end()).min(inj.value_range.end())) } else { inj.value_range };
            out.push(Problem { diagnostic: rustpy_core::Diagnostic { range, severity: Severity::Error, message: format!("Regular expression: {}", e.message), code: "PyRegex".into() }, fixes: Vec::new() });
        }
    }
    out.sort_by_key(|p| p.diagnostic.range.start());
    out
}

/// The dictionary with the user's words, and the dictionary file's modification time.
type CachedDictionary = Option<(Option<std::time::SystemTime>, Arc<rustpy_spell::Dictionary>)>;

/// The user dictionary the IDE's spell checker uses (`<config>/dictionary.txt`).
fn spell_dictionary() -> Arc<rustpy_spell::Dictionary> {
    static DICT: std::sync::OnceLock<parking_lot::Mutex<CachedDictionary>> = std::sync::OnceLock::new();
    let path = rustpy_settings::Settings::config_dir().join("dictionary.txt");
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let mut cell = DICT.get_or_init(Default::default).lock();
    if let Some((stamp, d)) = &*cell {
        if *stamp == mtime {
            return d.clone();
        }
    }
    let words = rustpy_spell::load_user_words(&path).unwrap_or_default();
    let d = Arc::new(rustpy_spell::Dictionary::bundled().with_user_words(&words));
    *cell = Some((mtime, d.clone()));
    d
}

pub fn severity(s: Severity) -> DiagnosticSeverity {
    match s {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::WeakWarning | Severity::Typo => DiagnosticSeverity::INFORMATION,
        Severity::Info => DiagnosticSeverity::HINT,
    }
}

/// The LSP form of an IDE diagnostic: severity, inspection id as the code,
/// and the "unnecessary" tag for code PyCharm greys out.
pub fn to_lsp(d: &rustpy_core::Diagnostic, doc: &DocView, snap: &Snapshot) -> Diagnostic {
    let unnecessary = matches!(d.code.as_str(), "PyUnusedImports" | "PyUnusedLocal" | "PyUnreachableCode" | "PyRedundantParentheses");
    let tags = (unnecessary && snap.caps.diagnostic_tags).then(|| vec![DiagnosticTag::UNNECESSARY]);
    Diagnostic {
        range: doc.index.range(d.range, snap.enc),
        severity: Some(severity(d.severity)),
        code: Some(NumberOrString::String(d.code.to_string())),
        code_description: None,
        source: Some("RustPy".into()),
        message: d.message.clone(),
        related_information: None,
        tags,
        data: None,
    }
}

pub fn compute(snap: &Snapshot, doc: &DocView) -> (Vec<Diagnostic>, Arc<FileProblems>) {
    let problems = problems(snap, doc);
    let diags = problems.iter().map(|p| to_lsp(&p.diagnostic, doc, snap)).collect();
    (diags, Arc::new(problems))
}
