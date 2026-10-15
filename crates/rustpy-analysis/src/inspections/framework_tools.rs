//! Framework/tool diagnostics. Context is captured by clients; inspections never
//! execute project code, package managers or network vulnerability queries.
use super::{InspectionOptions, QuickFix, Sink};
use rustpy_core::{Severity, TextRange, TextSize};
use rustpy_semantic::{db::FileInfo, infer::Inferer};
use rustpy_syntax::{
    SyntaxNode,
    ast::{self, AstNode},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
pub mod documents;
mod packages;
mod pytest;
mod web;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Inputs {
    pub root: Option<PathBuf>,
    pub trusted: bool,
    pub schemas: Vec<(String, String)>,
    pub django_complete: bool,
    pub template_tags: Vec<String>,
    pub template_libraries: Vec<(String, Vec<String>, Vec<String>)>,
    pub template_filters: Vec<String>,
    pub url_names: Vec<String>,
    pub settings_keys: Vec<String>,
    pub pending_migrations: Vec<String>,
    pub model_issues: Vec<(String, String, String)>,
    pub document_policy: Option<super::infrastructure::Policy>,
    pub disabled: Vec<String>,
    /// False for library/CLI callers which did not capture interpreter selection.
    pub interpreter_checked: bool,
    pub interpreter: Option<PathBuf>,
    /// None means not loaded; an empty captured catalogue means no distributions.
    pub installed: Option<Vec<(String, String)>>,
    /// Already fetched advisories (package, affected installed version, advisory).
    pub vulnerabilities: Vec<(String, String, String)>,
    pub registered_marks: Vec<String>,
    pub plugin_fixtures: Vec<String>,
    /// Complete plugin fixture inventory; without it unknown plugin fixtures are
    /// not diagnosed simply because a plugin is unavailable to static discovery.
    pub fixtures_complete: bool,
    pub copyright_template: Option<String>,
    pub copyright_year: String,
    pub copyright_user: String,
}
pub(super) fn run(
    inf: &Inferer<'_>,
    file: &Arc<FileInfo>,
    options: &InspectionOptions,
    sink: &mut Sink,
) {
    if file.text.len() > 2 * 1024 * 1024 {
        return;
    }
    let mut inputs = (*options.framework).clone();
    if let Some(policy) = &options.policy {
        if let Some(rule) = policy.rule("PytestUnknownFixture") {
            inputs.fixtures_complete |= rule
                .options
                .get("check_unknown_fixtures")
                .is_some_and(|v| v == "true");
            if let Some(names) = rule.options.get("known_fixtures") {
                inputs.plugin_fixtures.extend(
                    names
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
            }
        }
        if inputs.root.as_ref().is_some_and(|r| {
            !r.join("requirements.txt").is_file() && !r.join("pyproject.toml").is_file()
        }) && policy
            .rule("PyPackageRequirements")
            .and_then(|r| r.options.get("require_requirements_file"))
            .is_some_and(|v| v == "true")
        {
            sink.push(
                TextRange::empty(TextSize::new(0)),
                Severity::Warning,
                "PyPackageRequirements",
                "Package requirements file not found",
                vec![],
            );
        }
    }
    packages::python(inf, file, &inputs, sink);
    pytest::run(inf, file, &inputs, sink);
    for problem in documents::inspect_with_inputs(&file.text, &file.path, &inputs) {
        sink.push(
            problem.diagnostic.range,
            problem.diagnostic.severity,
            problem.diagnostic.code.as_str(),
            problem.diagnostic.message,
            problem.fixes,
        );
    }
    copyright(file, &inputs, sink);
    web::run(inf, file, &inputs, sink);
}
fn identity(inf: &Inferer<'_>, file: &Arc<FileInfo>, expr: &ast::Expr) -> Option<String> {
    super::security::authority::identity(inf, file, expr)
}
fn warn(
    node: &SyntaxNode,
    code: &str,
    message: impl Into<String>,
    fixes: Vec<QuickFix>,
    sink: &mut Sink,
) {
    sink.push(node.text_range(), Severity::Warning, code, message, fixes);
}
fn literal(expr: &ast::Expr) -> Option<String> {
    super::security::calls_text(expr)
}
fn own(node: &SyntaxNode, owner: &SyntaxNode) -> bool {
    !node
        .ancestors()
        .skip(1)
        .take_while(|n| n != owner)
        .any(|n| {
            matches!(
                n.kind(),
                rustpy_syntax::SyntaxKind::FUNC_DEF
                    | rustpy_syntax::SyntaxKind::CLASS_DEF
                    | rustpy_syntax::SyntaxKind::LAMBDA_EXPR
            )
        })
}
fn read(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut source = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(262145)
        .read_to_string(&mut source)
        .ok()?;
    (source.len() <= 262144).then_some(source)
}
fn position(source: &str, line: usize) -> TextRange {
    let start = source
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    let end = source[start.min(source.len())..]
        .find('\n')
        .map_or(source.len(), |n| start + n);
    TextRange::new(
        TextSize::new(start.min(source.len()) as u32),
        TextSize::new(end as u32),
    )
}

fn copyright(file: &FileInfo, inputs: &Inputs, sink: &mut Sink) {
    use rustpy_settings::copyright::{CopyrightProfile, Variables, plan_update};
    let Some(template) = &inputs.copyright_template else {
        return;
    };
    let profile = CopyrightProfile::from_legacy(template);
    let name = file.path.file_name().and_then(|v| v.to_str()).unwrap_or("");
    let project = inputs
        .root
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|v| v.to_str())
        .unwrap_or("");
    let variables = Variables {
        year: &inputs.copyright_year,
        date: &inputs.copyright_year,
        project,
        user: &inputs.copyright_user,
        file: name,
    };
    if let Ok(Some(edit)) = plan_update(&file.text, &file.path, &profile, &variables) {
        sink.push(
            TextRange::new(
                TextSize::new(edit.start as u32),
                TextSize::new(edit.end as u32),
            ),
            Severity::WeakWarning,
            "Copyright",
            "Copyright notice is missing or outdated",
            vec![QuickFix {
                title: "Update copyright notice".into(),
                edits: vec![(
                    TextRange::new(
                        TextSize::new(edit.start as u32),
                        TextSize::new(edit.end as u32),
                    ),
                    edit.replacement,
                )],
            }],
        );
    }
}
