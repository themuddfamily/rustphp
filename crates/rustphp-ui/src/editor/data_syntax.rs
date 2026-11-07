//! Version-bound non-Python syntax diagnostics; no document/history mutations.
use super::Language;
use rustphp_core::{Diagnostic, TextRange, TextSize};
use rustphp_text::{Document, DocumentId};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IniInterpreter {
    pub root: PathBuf,
    pub name: String,
    pub info: rustphp_project::php::probe::PhpInfo,
}

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 128;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    document: DocumentId,
    version: u64,
    language: Language,
    path: Option<PathBuf>,
    framework: u64,
    composer_schema: u64,
    ini_interpreter: Option<Arc<IniInterpreter>>,
}
#[derive(Debug, Default)]
pub(super) struct Cache {
    blade_custom: Vec<rustphp_syntax::blade::CustomDirective>,
    value: Option<(Key, Vec<Diagnostic>)>,
    pub(super) fixes: Vec<(TextRange, Vec<rustphp_analysis::inspections::QuickFix>)>,
}
pub(super) fn supports(language: Language) -> bool {
    // Plain text has no parser. Keep it on the language-neutral route when
    // Python syntax is unavailable, rather than parsing it as Python code.
    if cfg!(not(feature = "python")) && language == Language::PlainText {
        return true;
    }
    matches!(
        language,
        Language::Json
            | Language::Toml
            | Language::Ini
            | Language::Yaml
            | Language::Template
            | Language::Rst
            | Language::Requirements
            | Language::Dockerfile
            | Language::Markdown
            | Language::GitIgnore
            | Language::DockerIgnore
            | Language::DotEnv
            | Language::Shell
            | Language::Html
            | Language::Css
            | Language::JavaScript
            | Language::Sql
            | Language::Http
            | Language::Neon
            | Language::Blade
            | Language::Twig
            | Language::Smarty
            | Language::Latte
    )
}
fn composer_schema_revision(path: Option<&Path>) -> u64 {
    if path
        .and_then(Path::file_name)
        .is_some_and(|name| name == "composer.json")
    {
        rustphp_packages::composer::editing::remote_schema::revision()
            .wrapping_add(crate::app::composer_unused_revision(path))
    } else {
        0
    }
}

fn ini_file(language: Language, path: Option<&Path>) -> bool {
    language == Language::Ini && path.is_some_and(rustphp_project::php_config::ini::is_php_ini)
}

impl Cache {
    pub(super) fn current(
        &self,
        doc: &Document,
        language: Language,
        path: Option<&Path>,
        inputs: &rustphp_analysis::inspections::framework_tools::Inputs,
        ini_interpreter: Option<&Arc<IniInterpreter>>,
    ) -> bool {
        self.value.as_ref().is_some_and(|(key, diagnostics)| {
            key.framework == inputs_key(inputs)
                && key.composer_schema == composer_schema_revision(path)
                && key.ini_interpreter.as_deref()
                    == ini_interpreter
                        .filter(|_| ini_file(language, path))
                        .map(Arc::as_ref)
                && key.document == doc.identity()
                && key.version == doc.version()
                && key.language == language
                && key.path.as_deref() == path
                && !diagnostics.iter().any(|diagnostic| {
                    diagnostic.code.as_str() == "data-syntax-limit"
                        || diagnostic.code.as_str() == "data-syntax-pending"
                })
        })
    }
    pub(super) fn diagnostics_with_blade(
        &mut self,
        doc: &Document,
        language: Language,
        path: Option<&Path>,
        inputs: &rustphp_analysis::inspections::framework_tools::Inputs,
        ini_interpreter: Option<&Arc<IniInterpreter>>,
        custom: &[rustphp_syntax::blade::CustomDirective],
    ) -> Vec<Diagnostic> {
        if self.blade_custom != custom {
            self.value = None;
            self.blade_custom = custom.to_vec();
        }
        let key = Key {
            document: doc.identity(),
            version: doc.version(),
            language,
            path: path.map(Path::to_path_buf),
            framework: inputs_key(inputs),
            composer_schema: composer_schema_revision(path),
            ini_interpreter: ini_interpreter
                .filter(|_| ini_file(language, path))
                .cloned(),
        };
        if let Some((old, diagnostics)) = &self.value {
            if old == &key {
                return diagnostics.clone();
            }
        }
        // Every new authority replaces the old fix payload, including limit
        // and pending results that cannot publish any actionable ranges.
        self.fixes.clear();
        // Refuse before rope flattening; large-file and binary/viewer presentation
        // must not cause synchronous parsing of arbitrary source sizes.
        let diagnostics = if language == Language::PlainText {
            Vec::new()
        } else if usize::from(doc.len()) > MAX_BYTES {
            vec![Diagnostic::warning(
                TextRange::empty(TextSize::new(0)),
                "data-syntax-limit",
                "Syntax checking skipped: document exceeds 2 MiB",
            )]
        } else {
            let source = doc.text();
            if source.len() > MAX_BYTES {
                return vec![Diagnostic::warning(
                    TextRange::empty(TextSize::new(0)),
                    "data-syntax-limit",
                    "Syntax checking skipped: document exceeds 2 MiB",
                )];
            }
            let composer_document = language == Language::Json
                && path
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == "composer.json");
            // Composer's local schema path is handled offline below. Do not
            // schedule a generic schema-store network request for this file.
            if matches!(language, Language::Json | Language::Yaml | Language::Toml)
                && !composer_document
            {
                if let Some(resource) = path.and_then(|path| {
                    rustphp_project::data_schemas::resource(
                        &source,
                        path,
                        &inputs.schema_mappings,
                        inputs.root.as_deref(),
                    )
                }) {
                    rustphp_project::schema_store::request_resource(&resource, inputs.trusted);
                }
                if let Some(url) =
                    path.and_then(|path| rustphp_project::schema_store::schema_url(&source, path))
                {
                    rustphp_project::schema_store::request(&url, inputs.trusted);
                }
            }
            let mut diagnostics = if language == Language::Blade {
                let tokens = rustphp_syntax::blade::tokenize_with(&source, custom);
                rustphp_syntax::blade::blocks_with(&source, &tokens, custom)
                    .1
                    .into_iter()
                    .take(MAX_DIAGNOSTICS + 1)
                    .map(|problem| {
                        Diagnostic::error(
                            range(&source, problem.range),
                            "blade-syntax",
                            problem.message,
                        )
                    })
                    .collect()
            } else {
                #[cfg(feature = "python")]
                let django_templates = inputs.django_template_engine;
                #[cfg(not(feature = "python"))]
                let django_templates = false;
                parse(
                    &source,
                    language,
                    path,
                    django_templates,
                    key.ini_interpreter.as_deref(),
                )
            };
            if composer_document {
                diagnostics.extend(crate::app::composer_json_diagnostics(
                    &source,
                    path.and_then(Path::parent),
                    inputs.trusted
                        && path.is_some_and(|path| {
                            inputs
                                .root
                                .as_deref()
                                .is_some_and(|root| path.starts_with(root))
                        }),
                ));
            }
            if language == Language::Json
                && path
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == "composer.lock")
                && diagnostics.is_empty()
            {
                // .lock has no JSON extension, so generic schema inspection
                // does not run. Reuse its offline validator for this exact file.
                if let Some(path) = path {
                    if let Some(resource) = rustphp_project::data_schemas::resource(
                        &source,
                        path,
                        &inputs.schema_mappings,
                        inputs.root.as_deref(),
                    ) {
                        let values = if inputs.schemas.values.is_empty() {
                            rustphp_project::data_schemas::builtin_values()
                        } else {
                            inputs.schemas.values.clone()
                        };
                        if let Some(schema) =
                            rustphp_project::data_schemas::schema(&resource, &values)
                        {
                            diagnostics.extend(
                                rustphp_analysis::inspections::framework_tools::documents::inspect_json_schema(
                                    &source, &schema,
                                )
                                .into_iter()
                                .map(|problem| problem.diagnostic),
                            );
                        }
                    }
                }
            }
            if let Some(path) = path {
                for issue in rustphp_project::document_tools::inspect(
                    &source,
                    path,
                    inputs.interpreter.as_deref(),
                    inputs.sql_dialect.as_deref(),
                    inputs.check_unused_ignore_patterns,
                    inputs.trusted,
                    inputs.project_revision,
                ) {
                    diagnostics.push(Diagnostic::warning(
                        at(
                            &source,
                            line_offset(&source, issue.line, issue.column, true),
                        ),
                        &issue.code,
                        issue.message,
                    ));
                }
            }

            if let Some(path) = path {
                for problem in
                    rustphp_analysis::inspections::framework_tools::documents::inspect_with_inputs(
                        &source, path, inputs,
                    )
                {
                    if !problem.fixes.is_empty() {
                        self.fixes.push((problem.diagnostic.range, problem.fixes));
                    }
                    diagnostics.push(problem.diagnostic);
                }
            }
            diagnostics
        };
        if doc.identity() != key.document || doc.version() != key.version {
            // A shared editor changed during snapshot/parse: never publish an old
            // result as diagnostics for its new version, or cache it.
            self.fixes.clear();
            return vec![Diagnostic::warning(
                TextRange::empty(TextSize::new(0)),
                "data-syntax-pending",
                "Document changed during syntax checking; retry on the next frame",
            )];
        }
        self.value = Some((key, diagnostics.clone()));
        diagnostics
    }
}
fn range(source: &str, requested: Range<usize>) -> TextRange {
    let start = rustphp_core::floor_char_boundary(source, requested.start);
    let mut end = requested.end.min(source.len()).max(start);
    while !source.is_char_boundary(end) {
        end += 1;
    }
    TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
}
fn at(source: &str, offset: usize) -> TextRange {
    let start = rustphp_core::floor_char_boundary(source, offset);
    let end = source[start..]
        .chars()
        .next()
        .map_or(start, |ch| start + ch.len_utf8());
    range(source, start..end)
}
// JSON reports one-based byte columns; YAML reports one-based character columns.
fn line_offset(source: &str, line: usize, column: usize, character_column: bool) -> usize {
    let mut start = 0;
    for _ in 1..line.max(1) {
        let Some(next) = source[start..].find('\n') else {
            return source.len();
        };
        start += next + 1;
    }
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |n| start + n);
    let text = &source[start..end];
    let column = column.saturating_sub(1);
    start
        + if character_column {
            text.char_indices()
                .nth(column)
                .map_or(text.len(), |(index, _)| index)
        } else {
            column.min(text.len())
        }
}
fn parse(
    source: &str,
    language: Language,
    path: Option<&Path>,
    _django_project: bool,
    ini_interpreter: Option<&IniInterpreter>,
) -> Vec<Diagnostic> {
    let mut result = match language {
        Language::Json => match rustphp_project::data_formats::parse_json(
            source,
            path.map(rustphp_project::data_formats::mode)
                .unwrap_or(rustphp_project::data_formats::JsonMode::Strict),
        ) {
            Ok(_) => vec![],
            Err(error) => vec![Diagnostic::error(
                at(source, error.offset),
                "json-syntax",
                error.message,
            )],
        },
        Language::Toml => match toml::from_str::<toml::Value>(source) {
            Ok(_) => vec![],
            Err(error) => vec![Diagnostic::error(
                range(source, error.span().unwrap_or(0..0)),
                "toml-syntax",
                error.message(),
            )],
        },
        Language::Ini if path.is_some_and(rustphp_project::php_config::ini::is_php_ini) => {
            // php.ini: PHP's own syntax and values, restricted to the cached
            // interpreter when its probe is available.
            let path = path.expect("PHP ini branch requires a path");
            let context = ini_interpreter.map_or_else(
                || rustphp_project::php_config::ini::DirectiveContext::for_path(path),
                |snapshot| {
                    rustphp_project::php_config::ini::DirectiveContext::for_probe(
                        &snapshot.info,
                        path,
                    )
                },
            );
            rustphp_project::php_config::ini::validate_for(source, context)
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|p| {
                    if p.error {
                        Diagnostic::error(range(source, p.range), "php-ini", p.message)
                    } else {
                        Diagnostic::warning(range(source, p.range), "php-ini", p.message)
                    }
                })
                .collect()
        }
        Language::DotEnv if path.is_some_and(rustphp_project::php_config::dotenv::is_dotenv) => {
            rustphp_project::php_config::dotenv::validate(source)
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|p| Diagnostic::error(range(source, p.range), "dotenv-syntax", p.message))
                .collect()
        }
        Language::Blade => {
            let tokens = rustphp_syntax::blade::tokenize(source);
            rustphp_syntax::blade::blocks(source, &tokens)
                .1
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|p| Diagnostic::error(range(source, p.range), "blade-syntax", p.message))
                .collect()
        }
        Language::Twig => {
            let tokens = rustphp_syntax::twig::tokenize(source);
            rustphp_syntax::twig::blocks(source, &tokens)
                .1
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|p| Diagnostic::error(range(source, p.range), "twig-syntax", p.message))
                .collect()
        }
        Language::Smarty | Language::Latte => {
            let opts = if language == Language::Latte {
                rustphp_syntax::smarty::Options::latte()
            } else {
                crate::editor::state::smarty_options()
            };
            let tokens = rustphp_syntax::smarty::tokenize(source, &opts);
            rustphp_syntax::smarty::blocks(source, &tokens, opts.dialect)
                .1
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|(r, message)| Diagnostic::error(range(source, r), "smarty-syntax", message))
                .collect()
        }
        Language::Neon => {
            let path = path.unwrap_or(Path::new("config.neon"));
            let problems = if rustphp_project::php_config::nette::is_nette_config(path) {
                rustphp_project::php_config::nette::validate(source)
            } else {
                rustphp_project::php_config::phpstan::validate(source, path)
            };
            problems
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|p| {
                    if p.error {
                        Diagnostic::error(range(source, p.range), "neon", p.message)
                    } else {
                        Diagnostic::warning(range(source, p.range), "neon", p.message)
                    }
                })
                .collect()
        }
        Language::Ini => {
            let editorconfig = path
                .and_then(Path::file_name)
                .is_some_and(|name| name == ".editorconfig");
            if editorconfig {
                return rustphp_settings::editorconfig::document::parse(source)
                    .issues
                    .into_iter()
                    .filter(|issue| issue.error)
                    .take(MAX_DIAGNOSTICS + 1)
                    .map(|issue| {
                        Diagnostic::error(range(source, issue.range), "ini-syntax", issue.message)
                    })
                    .collect();
            }
            let dialect = rustphp_syntax::ini::Dialect::ConfigParser;
            rustphp_syntax::ini::parse(source, dialect)
                .diagnostics
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|error| {
                    Diagnostic::error(
                        range(source, error.range),
                        "ini-syntax",
                        format!("{:?}", error.kind),
                    )
                })
                .collect()
        }
        Language::Yaml => match rustphp_syntax::yaml::parse(source) {
            Ok(_) => vec![],
            Err(error) => vec![Diagnostic::error(
                at(source, line_offset(source, error.line, error.column, true)),
                "yaml-syntax",
                error.message,
            )],
        },
        #[cfg(feature = "python")]
        Language::Template => {
            // .djhtml is explicitly Django; remaining existing Template file types
            // use Jinja's default-delimiter structure. No engine execution occurs.
            let django = path
                .and_then(Path::extension)
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("djhtml")
                        || (_django_project && !matches!(ext, "j2" | "jinja" | "jinja2"))
                });
            let dialect = if django {
                rustphp_syntax::template::Dialect::Django
            } else {
                rustphp_syntax::template::Dialect::Jinja
            };
            rustphp_syntax::template::parse(source, dialect)
                .diagnostics
                .into_iter()
                .take(MAX_DIAGNOSTICS + 1)
                .map(|error| {
                    Diagnostic::error(
                        range(source, error.range),
                        "template-syntax",
                        format!("{:?}", error.error),
                    )
                })
                .collect()
        }
        #[cfg(not(feature = "python"))]
        Language::Template => Vec::new(),
        Language::Rst => rustphp_syntax::rst::parse(source)
            .diagnostics
            .into_iter()
            .take(MAX_DIAGNOSTICS + 1)
            .map(|error| {
                let diagnostic_range = range(source, error.range);
                let message = format!("{:?}", error.kind);
                if error.kind == rustphp_syntax::rst::ErrorKind::ShortAdornment {
                    // The lightweight block inventory counts scalars rather than
                    // display cells; combining marks can make this a valid title.
                    Diagnostic::warning(diagnostic_range, "rst-syntax", message)
                } else {
                    Diagnostic::error(diagnostic_range, "rst-syntax", message)
                }
            })
            .collect(),
        _ => vec![],
    };
    if result.len() > MAX_DIAGNOSTICS {
        result.truncate(MAX_DIAGNOSTICS - 1);
        result.push(Diagnostic::warning(
            TextRange::empty(TextSize::new(0)),
            "data-syntax-limit",
            "Additional syntax diagnostics omitted (limit 128)",
        ));
    }
    result
}

fn inputs_key(inputs: &rustphp_analysis::inspections::framework_tools::Inputs) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    inputs.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::super::{Caret, EditorState};
    use super::*;
    use rustphp_text::{Edit, EditGroup};
    #[test]
    fn dotenv_editor_reports_parser_errors_with_byte_ranges_and_recovers_on_edit() {
        let source = "APP_ENV=local\nAPP_KEY='secret' trailing\nBAD NAME=one\n";
        let mut state =
            EditorState::new(Document::new(source), Some(PathBuf::from("/p/.env.local")));
        assert_eq!(state.language, Language::DotEnv);
        let issues = state.diagnostics();
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(issues.iter().all(|d| d.code.as_str() == "dotenv-syntax"));
        assert_eq!(
            &source[usize::from(issues[0].range.start())..usize::from(issues[0].range.end())],
            "APP_KEY='secret' trailing"
        );
        assert_eq!(
            &source[usize::from(issues[1].range.start())..usize::from(issues[1].range.end())],
            "BAD NAME"
        );
        state.doc = Document::new("APP_ENV=local\nAPP_KEY='secret'\nDB_HOST=localhost\n");
        assert!(state.diagnostics().is_empty());
        state.path = Some(PathBuf::from("/p/unrelated.env"));
        assert!(state.diagnostics().is_empty());
    }
    #[test]
    fn composer_lock_offline_schema_reports_nested_types_without_rejecting_extra_metadata() {
        let path = Some(PathBuf::from("/project/composer.lock"));
        let valid = r#"{"packages":[{"name":"vendor/library","version":"1.0.0","extra":{"custom":true},"dist":{"url":"https://example.test/archive.zip"}}],"packages-dev":[],"plugin-api-version":"2.6.0"}"#;
        let mut state = EditorState::new(Document::new(valid), path.clone());
        assert_eq!(state.language, Language::Json);
        assert!(state.diagnostics().is_empty());
        state.doc = Document::new(
            r#"{"packages":[{"name":"vendor/library","version":4}],"packages-dev":[]}"#,
        );
        assert!(state.diagnostics().iter().any(|issue| {
            issue.code.as_str() == "JsonSchema" && issue.message.contains("version")
        }));
        state.doc = Document::new(r#"{"packages":[],"packages-dev":{}}"#);
        assert!(state.diagnostics().iter().any(|issue| {
            issue.code.as_str() == "JsonSchema" && issue.message.contains("packages-dev")
        }));
        state.doc = Document::new("{invalid");
        let errors = state.diagnostics();
        assert!(errors
            .iter()
            .any(|issue| issue.code.as_str() == "json-syntax"));
        assert!(!errors
            .iter()
            .any(|issue| issue.code.as_str() == "JsonSchema"));
        state.path = Some(PathBuf::from("/project/other.lock"));
        state.doc = Document::new(r#"{"packages-dev":{}}"#);
        assert!(!state
            .diagnostics()
            .iter()
            .any(|issue| issue.code.as_str() == "JsonSchema"));
    }
    #[cfg(feature = "python")]
    #[test]
    fn template_statement_errors_follow_real_file_edit_and_undo() {
        let source = "{% for π in rows %}🙂{% endfor %}";
        let mut state = EditorState::new(
            Document::new(source),
            Some(PathBuf::from("templates/list.j2")),
        );
        assert_eq!(state.language, Language::Template);
        assert!(state.diagnostics().is_empty());
        let offset = TextSize::new(source.find("in rows").unwrap() as u32);
        assert!(state.apply(
            vec![Edit::delete(TextRange::new(
                offset,
                offset + TextSize::new(3)
            ))],
            vec![Caret::at(offset)],
            EditGroup::Separate,
            Some("remove loop clause")
        ));
        let version = state.doc.version();
        let errors = state.diagnostics();
        assert!(errors
            .iter()
            .any(|d| { d.code.as_str() == "template-syntax" && d.message == "InvalidStatement" }));
        assert_eq!(state.doc.version(), version);
        assert!(state.data_syntax_current());
        for error in errors {
            assert!(state
                .doc
                .text()
                .get(usize::from(error.range.start())..usize::from(error.range.end()))
                .is_some());
        }
        assert!(state.undo());
        assert_eq!(state.doc.text(), source);
        assert!(state.diagnostics().is_empty());
        assert!(!state.doc.can_undo());
    }
    #[test]
    fn combining_mark_rst_title_width_hint_is_not_a_strong_syntax_error() {
        let source = "e\u{301}\n=\n";
        let mut state = EditorState::from_text(source, Language::Rst);
        let diagnostics = state.diagnostics();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].message, "ShortAdornment");
        assert_eq!(diagnostics[0].severity, rustphp_core::Severity::Warning);
        assert_eq!(state.doc.text(), source);
        assert!(!state.doc.can_undo());
    }
    #[test]
    fn actual_editor_json_edit_undo_and_language_change_recompute_diagnostics_without_extra_history(
    ) {
        let mut state = EditorState::from_text("{\"π\": 1}", Language::Json);
        let identity = state.doc.identity();
        let version = state.doc.version();
        let carets = state.carets.clone();
        assert!(state.diagnostics().is_empty());
        assert_eq!(state.doc.identity(), identity);
        assert_eq!(state.doc.version(), version);
        assert_eq!(state.carets, carets);
        assert!(!state.doc.can_undo());
        let end = state.doc.len();
        assert!(state.apply(
            vec![Edit::delete(TextRange::new(end - TextSize::new(1), end))],
            vec![Caret::at(end - TextSize::new(1))],
            EditGroup::Separate,
            Some("invalid JSON")
        ));
        let invalid_version = state.doc.version();
        assert!(!state.data_syntax_current());
        let errors = state.diagnostics();
        assert!(state.data_syntax_current());
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code.as_str(), "json-syntax");
        assert!(state
            .doc
            .text()
            .get(usize::from(errors[0].range.start())..usize::from(errors[0].range.end()))
            .is_some());
        assert_eq!(state.doc.version(), invalid_version);
        assert!(state.undo());
        assert!(!state.data_syntax_current());
        assert!(state.diagnostics().is_empty());
        assert!(state.data_syntax_current());
        assert_eq!(state.doc.text(), "{\"π\": 1}");
        assert!(!state.doc.can_undo());
        state.set_language(Language::Toml);
        assert!(!state.diagnostics().is_empty());
        state.set_language(Language::Json);
        assert!(state.diagnostics().is_empty());
    }
    #[test]
    fn exact_editorconfig_path_changes_dialect_even_at_same_version() {
        assert_eq!(
            Language::from_path(Path::new(".editorconfig")),
            Language::Ini
        );
        let mut state = EditorState::new(
            Document::new("root=true\n[*.py]\nindent_size=2\n[*.py]\nindent_size=4\n"),
            Some(PathBuf::from(".editorconfig")),
        );
        assert!(state.diagnostics().is_empty());
        let version = state.doc.version();
        state.path = Some(PathBuf::from("setup.cfg"));
        assert!(state
            .diagnostics()
            .iter()
            .any(|d| d.message == "MissingSection"));
        assert_eq!(state.doc.version(), version);
        state.path = Some(PathBuf::from(".editorconfig"));
        assert!(state.diagnostics().is_empty());
        assert!(!state.doc.can_undo());
    }
    #[test]
    fn all_supported_languages_route_to_real_structural_parser_errors() {
        for (language, valid, invalid, code) in [
            (Language::Toml, "\"π\"=1\n", "x=[\n", "toml-syntax"),
            (Language::Yaml, "name: π\n", "name: [\n", "yaml-syntax"),
            (Language::Ini, "[x]\na=π\n", "[broken\n", "ini-syntax"),
            #[cfg(feature = "python")]
            (
                Language::Template,
                "{% if ready %}π{% endif %}",
                "{% if ready %}π",
                "template-syntax",
            ),
            (Language::Rst, "Title\n=====\n", "Title\n==\n", "rst-syntax"),
        ] {
            let mut state = EditorState::from_text(valid, language);
            assert!(state.diagnostics().is_empty(), "{language:?}");
            state.doc = Document::new(invalid);
            assert!(
                state.diagnostics().iter().any(|d| d.code.as_str() == code),
                "{language:?}"
            );
            assert_eq!(state.doc.text(), invalid);
            assert!(!state.doc.can_undo());
        }
    }
    #[test]
    fn markdown_structural_frames_preserve_current_prose_fixes_without_accumulating() {
        use rustphp_analysis::inspections::QuickFix;
        let source = "the the π\n# First\n### Third\n";
        let mut state = EditorState::from_text(source, Language::Markdown);
        state.path = Some(PathBuf::from("notes.md"));
        let range = TextRange::new(TextSize::new(0), TextSize::new(7));
        state.set_prose_diagnostics(
            vec![Diagnostic::warning(range, "Grammar", "Repeated word")],
            vec![(
                range,
                vec![QuickFix {
                    title: "Replace with 'the'".into(),
                    edits: vec![(range, "the".into())],
                }],
            )],
        );
        for _ in 0..3 {
            let diagnostics = state.diagnostics();
            assert!(
                diagnostics.iter().any(|d| d.code == "Markdown"),
                "{diagnostics:?}"
            );
            assert_eq!(
                diagnostics.iter().filter(|d| d.code == "Grammar").count(),
                1
            );
            assert_eq!(state.quick_fixes.len(), 1);
        }
        // Read-only documents retain discoverable fixes, but refuse their edits.
        state.doc.set_read_only(true);
        state.diagnostics();
        let edits = state.quick_fixes[0].1[0].edits.clone();
        state.apply_text_edits(edits, "Grammar correction");
        assert_eq!(state.doc.text(), source);
        assert!(!state.doc.can_undo());
        // Replacing a document at the same numeric version is a new authority.
        state.doc = Document::new(source);
        let diagnostics = state.diagnostics();
        assert!(!diagnostics.iter().any(|d| d.code == "Grammar"));
        assert!(state.quick_fixes.is_empty());
        // A fresh publication can be hidden by Syntax mode and restored without
        // destroying its separately owned fixes or reviving a replaced snapshot.
        state.set_prose_diagnostics(
            vec![Diagnostic::warning(range, "Grammar", "Repeated word")],
            vec![(
                range,
                vec![QuickFix {
                    title: "Fix repeat".into(),
                    edits: vec![],
                }],
            )],
        );
        state.inspection_level = rustphp_settings::inspection_profiles::HighlightingLevel::Syntax;
        assert!(!state.diagnostics().iter().any(|d| d.code == "Grammar"));
        assert!(state.quick_fixes.is_empty());
        state.inspection_level = rustphp_settings::inspection_profiles::HighlightingLevel::All;
        assert!(state.diagnostics().iter().any(|d| d.code == "Grammar"));
        assert_eq!(state.quick_fixes.len(), 1);
        state.semantic_version = None;
        assert!(!state.diagnostics().iter().any(|d| d.code == "Grammar"));
        assert!(state.quick_fixes.is_empty());
        state.set_language(Language::PlainText);
        assert!(state.diagnostics().is_empty());
    }

    #[test]
    fn semantic_result_for_same_version_cannot_hide_nonpython_syntax_errors() {
        let mut state = EditorState::from_text("[", Language::Json);
        state.semantic_version = Some(state.doc.version());
        state.extra_diagnostics.clear();
        assert_eq!(state.diagnostics()[0].code.as_str(), "json-syntax");
        state.set_language(Language::PlainText);
        assert!(state.diagnostics().is_empty());
    }
    #[cfg(not(feature = "python"))]
    #[test]
    fn php_composer_json_errors_survive_plain_text_switch_without_python_diagnostics() {
        let mut state = EditorState::new(
            Document::new("{invalid"),
            Some(PathBuf::from("/project/composer.json")),
        );
        assert_eq!(state.language, Language::Json);
        assert!(state
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "json-syntax"));
        state.set_language(Language::PlainText);
        assert!(state.diagnostics().is_empty());
        assert!(state.data_syntax_current());
        state.set_language(Language::Json);
        assert!(state
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "json-syntax"));
    }
    #[test]
    fn source_limit_precedes_flattening_and_reports_instead_of_false_clean_result() {
        let mut state = EditorState::from_text(&" ".repeat(MAX_BYTES + 1), Language::Json);
        let version = state.doc.version();
        assert_eq!(state.diagnostics()[0].code.as_str(), "data-syntax-limit");
        assert_eq!(state.doc.version(), version);
        assert!(!state.doc.can_undo());
    }
    #[test]
    fn unicode_line_columns_and_malformed_byte_ranges_never_split_scalars() {
        let source = "first\nπ🙂x\n";
        assert_eq!(line_offset(source, 2, 2, true), 8);
        assert_eq!(
            at(source, 7),
            TextRange::new(TextSize::new(6), TextSize::new(8))
        );
        assert_eq!(
            range(source, 7..10),
            TextRange::new(TextSize::new(6), TextSize::new(12))
        );
    }
}

#[cfg(all(test, not(feature = "python")))]
mod disabled_python_template_tests {
    use super::*;
    #[test]
    fn template_documents_never_receive_disabled_python_grammar_errors() {
        let source = "{% for broken %}{{ value + }}<% if python: %>";
        assert!(parse(
            source,
            Language::Template,
            Some(Path::new("templates/test.j2")),
            true,
            None
        )
        .is_empty());
        let ini = parse(
            "[broken",
            Language::Ini,
            Some(Path::new("php.ini")),
            false,
            None,
        );
        assert_eq!(ini.len(), 1);
        assert_eq!(ini[0].code.as_str(), "php-ini");
        assert_eq!(
            ini[0].range,
            TextRange::new(TextSize::new(0), TextSize::new(7))
        );
        assert_eq!(ini[0].message, "Missing `]`");
    }
}
