//! Editor support for PHP configuration files: completion popups and
//! Quick Documentation for `php.ini` directives and `phpstan.neon` keys,
//! and the php.ini toolbar ("Insert Xdebug section"). NEON's structure
//! outline is in `editor::data_documents`. The language support itself is in `rustphp_project::php_config`.

use rustphp_project::php_config::{dotenv, ini, nette, php_files, phpstan};
use rustphp_search::usages::results::{Hit, Kind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use super::*;

#[derive(Clone, Copy)]
pub(super) enum DotenvAction {
    Declaration,
    Usages,
}

pub(super) struct DotenvJob {
    root: PathBuf,
    source: PathBuf,
    offset: TextSize,
    key: String,
    action: DotenvAction,
    versions: Vec<(PathBuf, u64)>,
    cancelled: Arc<AtomicBool>,
    receiver: Receiver<Vec<Hit>>,
}

/// What kind of PHP configuration a tab holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhpConfig {
    DotEnv,
    Ini,
    Phpstan,
    Nette,
    Neon,
    PhpFile(php_files::Kind),
}

pub(super) fn php_config_kind(path: Option<&Path>, language: Language) -> Option<PhpConfig> {
    let path = path?;
    if language == Language::DotEnv && dotenv::is_dotenv(path) {
        return Some(PhpConfig::DotEnv);
    }
    if language == Language::Ini && ini::is_php_ini(path) {
        return Some(PhpConfig::Ini);
    }
    if language == Language::Neon {
        return Some(if phpstan::is_phpstan_config(path) {
            PhpConfig::Phpstan
        } else if nette::is_nette_config(path) {
            PhpConfig::Nette
        } else {
            PhpConfig::Neon
        });
    }
    if language == Language::Php {
        return php_files::kind(path).map(PhpConfig::PhpFile);
    }
    None
}

/// `(label, insert, detail, start)` completion proposals for `text` at
/// `offset` in a configuration of `kind`.
pub(super) fn php_config_completions(
    kind: PhpConfig,
    text: &str,
    offset: usize,
) -> Vec<(String, String, String, usize)> {
    php_config_completions_for(kind, text, offset, ini::DirectiveContext::default())
}

fn php_config_completions_for(
    kind: PhpConfig,
    text: &str,
    offset: usize,
    ini_context: ini::DirectiveContext<'_>,
) -> Vec<(String, String, String, usize)> {
    match kind {
        PhpConfig::DotEnv => dotenv::complete(text, offset)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Ini => ini::complete_for(text, offset, ini_context)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Phpstan => phpstan::complete(text, offset)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Nette => nette::complete(text, offset)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Neon | PhpConfig::PhpFile(_) => Vec::new(),
    }
}

/// Markdown documentation of the directive / key at `offset`.
pub(super) fn php_config_documentation(
    kind: PhpConfig,
    text: &str,
    offset: usize,
) -> Option<String> {
    php_config_documentation_for(kind, text, offset, ini::DirectiveContext::default())
}

fn php_config_documentation_for(
    kind: PhpConfig,
    text: &str,
    offset: usize,
    ini_context: ini::DirectiveContext<'_>,
) -> Option<String> {
    match kind {
        PhpConfig::DotEnv => dotenv::documentation_at(text, offset),
        PhpConfig::Ini => ini::directive_at_for(text, offset, ini_context)
            .map(|directive| directive.documentation_for(ini_context)),
        PhpConfig::Phpstan => phpstan::documentation_at(text, offset),
        PhpConfig::Nette => nette::documentation_at(text, offset),
        PhpConfig::Neon | PhpConfig::PhpFile(_) => None,
    }
}

fn dotenv_hits(
    root: &Path,
    key: &str,
    snapshots: &[(PathBuf, String)],
    cancelled: &AtomicBool,
) -> Vec<Hit> {
    let mut references =
        dotenv::project_references(root, key, || cancelled.load(Ordering::Relaxed));
    if cancelled.load(Ordering::Relaxed) {
        return Vec::new();
    }
    for (path, text) in snapshots {
        references.retain(|reference| reference.path != *path);
        references.extend(dotenv::document_references(text, path, key));
    }
    let mut hits = Vec::new();
    let mut texts = std::collections::HashMap::<PathBuf, String>::new();
    for reference in references {
        if cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let text = texts.entry(reference.path.clone()).or_insert_with(|| {
            snapshots
                .iter()
                .find(|(path, _)| *path == reference.path)
                .map(|(_, text)| text.clone())
                .unwrap_or_else(|| std::fs::read_to_string(&reference.path).unwrap_or_default())
        });
        let start = reference.range.start;
        if !text.is_char_boundary(start)
            || !text.is_char_boundary(reference.range.end)
            || reference.range.end > text.len()
        {
            continue;
        }
        let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
        let line_end = text[start..]
            .find('\n')
            .map_or(text.len(), |index| start + index);
        let usage = rustphp_semantic::usages::Usage {
            path: reference.path,
            range: TextRange::new(
                TextSize::new(start as u32),
                TextSize::new(reference.range.end as u32),
            ),
            line: text[..start].bytes().filter(|byte| *byte == b'\n').count(),
            column: text[line_start..start].chars().count(),
            line_text: text[line_start..line_end].to_string(),
            is_write: reference.declaration,
            is_definition: reference.declaration,
            dynamic: false,
            non_code: false,
        };
        let mut hit = Hit::from_usage(usage);
        hit.kind = if reference.declaration {
            Kind::Definition
        } else {
            Kind::Read
        };
        hit.class = "Environment".into();
        hits.push(hit);
    }
    hits.sort_by(|a, b| {
        a.usage
            .path
            .cmp(&b.usage.path)
            .then(a.usage.range.start().cmp(&b.usage.range.start()))
    });
    hits
}

impl IdeApp {
    /// Start a cancellable background lookup of literal PHP environment reads.
    pub(super) fn start_dotenv_references(
        &mut self,
        action: DotenvAction,
        offset: TextSize,
    ) -> bool {
        let Some(path) = self
            .active
            .and_then(|index| self.tabs.get(index))
            .and_then(|tab| tab.state.path.clone())
        else {
            return false;
        };
        self.start_dotenv_references_at(action, &path, offset, None)
    }

    /// Re-run at the original source without switching tabs or moving the caret.
    pub(super) fn start_dotenv_references_at(
        &mut self,
        action: DotenvAction,
        path: &Path,
        offset: TextSize,
        expected_key: Option<&str>,
    ) -> bool {
        let Some(root) = self.project.as_ref().map(|project| project.root.clone()) else {
            return false;
        };
        if !path.starts_with(&root) {
            return false;
        }
        let text = if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.state.path.as_deref() == Some(path))
        {
            if usize::from(tab.state.doc.len()) > 1024 * 1024 {
                return false;
            }
            tab.state.doc.text()
        } else {
            if !std::fs::metadata(path).is_ok_and(|meta| meta.len() <= 1024 * 1024) {
                return false;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                return false;
            };
            text
        };
        let Some(key) = dotenv::key_at(&text, path, usize::from(offset)) else {
            return false;
        };
        if expected_key.is_some_and(|expected| expected != key) {
            return false;
        }
        if let Some(old) = self.dotenv_job.take() {
            old.cancelled.store(true, Ordering::Relaxed);
        }
        let snapshots: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                (path.starts_with(&root) && usize::from(tab.state.doc.len()) <= 1024 * 1024)
                    .then(|| (path.clone(), tab.state.doc.text(), tab.state.doc.version()))
            })
            .collect();
        let versions = snapshots
            .iter()
            .map(|(path, _, version)| (path.clone(), *version))
            .collect();
        let documents: Vec<_> = snapshots
            .into_iter()
            .map(|(path, text, _)| (path, text))
            .collect();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let scan_root = root.clone();
        let scan_key = key.clone();
        let scan_cancelled = cancelled.clone();
        std::thread::spawn(move || {
            let hits = dotenv_hits(&scan_root, &scan_key, &documents, &scan_cancelled);
            let _ = sender.send(hits);
        });
        self.dotenv_job = Some(DotenvJob {
            root,
            source: path.to_path_buf(),
            offset,
            key,
            action,
            versions,
            cancelled,
            receiver,
        });
        self.set_status("Finding project environment variable references…");
        true
    }

    pub(super) fn poll_dotenv_references(&mut self, ctx: &egui::Context) {
        let Some(job) = self.dotenv_job.as_ref() else {
            return;
        };
        let stale = self.project.as_ref().map(|project| &project.root) != Some(&job.root)
            || job.versions.iter().any(|(path, version)| {
                !self.tabs.iter().any(|tab| {
                    tab.state.path.as_ref() == Some(path) && tab.state.doc.version() == *version
                })
            });
        if stale {
            if let Some(job) = self.dotenv_job.take() {
                job.cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        let result = match job.receiver.try_recv() {
            Ok(hits) => hits,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(75));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.dotenv_job = None;
                self.set_status("Environment variable search ended without results");
                return;
            }
        };
        let job = self.dotenv_job.take().unwrap();
        match job.action {
            DotenvAction::Declaration => {
                if let Some(definition) = result.iter().find(|hit| hit.kind == Kind::Definition) {
                    let usage = &definition.usage;
                    let (path, line, column) = (usage.path.clone(), usage.line, usage.column);
                    self.mark_nav_jump();
                    self.open_at(&path, line, column);
                } else {
                    self.set_status(format!("No .env declaration found for '{}'", job.key));
                }
            }
            DotenvAction::Usages => {
                let count = result.iter().filter(|hit| hit.kind == Kind::Read).count();
                self.usages_title =
                    format!("Usages of environment variable '{}' ({count})", job.key);
                self.usages = result.iter().map(|hit| hit.usage.clone()).collect();
                self.usage_ui.adopt(self.usages_title.clone(), result);
                self.usage_ui.target = Some(super::usage_results_ui::Target {
                    path: job.source,
                    offset: job.offset,
                    name: job.key,
                });
                self.bottom = Some(BottomTool::Find);
                self.set_status(format!("{count} environment variable usage(s)"));
            }
        }
    }
}

impl IdeApp {
    fn php_ini_context(&self, path: &Path) -> ini::DirectiveContext<'_> {
        let root = self.project.as_ref().map(|project| project.root.as_path());
        self.settings_ui.php.selected_probe(root).map_or_else(
            || ini::DirectiveContext::for_path(path),
            |(_, info)| ini::DirectiveContext::for_probe(info, path),
        )
    }

    /// Completion in php.ini and phpstan.neon editors.
    pub(super) fn open_php_config_completion(&mut self, explicit: bool) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        let tab = &self.tabs[index];
        let Some(kind) = php_config_kind(tab.state.path.as_deref(), tab.state.language) else {
            return false;
        };
        if usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
            return false;
        }
        let text = tab.state.doc.text();
        let caret = usize::from(tab.state.primary().head());
        let ini_context =
            self.php_ini_context(tab.state.path.as_deref().unwrap_or(Path::new("php.ini")));
        let mut items = if matches!(kind, PhpConfig::PhpFile(_)) {
            php_files::complete(&text, tab.state.path.as_deref().unwrap(), caret)
                .into_iter()
                .map(|c| {
                    (
                        c.label.to_string(),
                        c.insert.to_string(),
                        c.detail.to_string(),
                        c.start,
                    )
                })
                .collect()
        } else if kind == PhpConfig::Ini {
            php_config_completions_for(kind, &text, caret, ini_context)
        } else {
            php_config_completions(kind, &text, caret)
        };
        // Automatic popups need something typed.
        if !explicit
            && items
                .first()
                .is_some_and(|(_, _, _, start)| *start == caret)
        {
            return false;
        }
        items.truncate(200);
        if items.is_empty() {
            return false;
        }
        let start = items.iter().map(|i| i.3).min().unwrap_or(caret).min(caret);
        let found: Vec<CompletionItem> = items
            .into_iter()
            .map(|(label, insert, detail, _)| CompletionItem {
                label: label.into(),
                insert,
                detail,
                kind: CompletionKind::Property,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; found.len()],
            items: found,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: TextSize::new(start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = true;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Quick Documentation for a php.ini directive / phpstan.neon key:
    /// `(markdown, origin)`.
    pub(super) fn php_config_doc(&self, i: usize, offset: TextSize) -> Option<(String, String)> {
        let tab = &self.tabs[i];
        let kind = php_config_kind(tab.state.path.as_deref(), tab.state.language)?;
        let text = tab.state.doc.text();
        let doc = match kind {
            PhpConfig::PhpFile(_) => {
                php_files::documentation_at(&text, tab.state.path.as_deref()?, usize::from(offset))?
            }
            PhpConfig::Ini => php_config_documentation_for(
                kind,
                &text,
                usize::from(offset),
                self.php_ini_context(tab.state.path.as_deref()?),
            )?,
            _ => php_config_documentation(kind, &text, usize::from(offset))?,
        };
        let origin = match kind {
            PhpConfig::DotEnv => "PHP project environment variable",
            PhpConfig::Ini => "php.ini directive",
            PhpConfig::PhpFile(php_files::Kind::CsFixer) => "PHP CS Fixer configuration",
            PhpConfig::PhpFile(php_files::Kind::RustphpMeta) => "rustphp metadata",
            PhpConfig::Nette => "Nette configuration",
            _ => "PHPStan configuration",
        };
        Some((doc, origin.to_string()))
    }

    /// The php.ini toolbar: insert an Xdebug section template.
    pub(super) fn php_ini_toolbar(&mut self, ui: &mut egui::Ui, index: usize) {
        let tab = &self.tabs[index];
        if php_config_kind(tab.state.path.as_deref(), tab.state.language) != Some(PhpConfig::Ini) {
            return;
        }
        let root = self.project.as_ref().map(|project| project.root.as_path());
        let selected = self.settings_ui.php.selected_probe(root);
        self.tabs[index].state.set_php_ini_probe(
            selected.and_then(|(name, info)| root.map(|root| (root, name, info))),
        );
        let mut insert: Option<String> = None;
        ui.horizontal(|ui| {
            ui.menu_button(crate::i18n::tr_static("Insert Xdebug section"), |ui| {
                for (title, text) in ini::xdebug_templates() {
                    if ui.button(crate::i18n::tr_static(title)).clicked() {
                        insert = Some(text);
                        ui.close();
                    }
                }
            });
        });
        if let Some(section) = insert {
            self.insert_xdebug_section(index, &section);
        }
    }

    /// Appends `section` at the end of the php.ini in tab `index`.
    pub(super) fn insert_xdebug_section(&mut self, index: usize, section: &str) {
        let state = &mut self.tabs[index].state;
        let text = state.doc.text();
        let mut insert = String::new();
        if !text.is_empty() && !text.ends_with('\n') {
            insert.push('\n');
        }
        if !text.trim().is_empty() {
            insert.push('\n');
        }
        insert.push_str(section);
        let end = TextSize::new(text.len() as u32);
        if state.apply_text_edits(
            vec![(TextRange::empty(end), insert)],
            "Insert Xdebug Section",
        ) {
            self.set_status("Xdebug section inserted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php85_ini_documentation_uses_the_selected_runtime_default() {
        let source = "opcache.jit_hot_loop=61";
        let mut info = rustphp_project::php::probe::PhpInfo {
            version_id: 80500,
            extensions: vec!["Core".into(), "opcache".into()],
            ..Default::default()
        };
        let context = ini::DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert!(
            php_config_documentation_for(PhpConfig::Ini, source, 3, context)
                .unwrap()
                .contains("Default: `61`")
        );
        info.version_id = 80499;
        let context = ini::DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert!(
            php_config_documentation_for(PhpConfig::Ini, source, 3, context)
                .unwrap()
                .contains("Default: `64`")
        );
    }

    #[test]
    fn dotenv_find_usages_replaces_disk_hits_with_unsaved_editor_snapshots() {
        let project = tempfile::tempdir().unwrap();
        let env_path = project.path().join(".env");
        let php_path = project.path().join("config.php");
        std::fs::write(&env_path, "DB_HOST=disk\n").unwrap();
        std::fs::write(&php_path, "<?php env('WRONG');").unwrap();
        let snapshots = [
            (env_path.clone(), "DB_HOST=unsaved\n".to_string()),
            (php_path.clone(), "<?php env('DB_HOST');".to_string()),
        ];
        let cancelled = AtomicBool::new(false);
        let hits = dotenv_hits(project.path(), "DB_HOST", &snapshots, &cancelled);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(
            hits.iter()
                .filter(|hit| hit.kind == Kind::Definition)
                .count(),
            1
        );
        assert_eq!(hits.iter().filter(|hit| hit.kind == Kind::Read).count(), 1);
        assert!(hits.iter().any(|hit| hit.usage.path == php_path));
        cancelled.store(true, Ordering::Relaxed);
        assert!(dotenv_hits(project.path(), "DB_HOST", &snapshots, &cancelled).is_empty());
    }

    #[test]
    fn cached_interpreter_changes_ini_completion_docs_and_editor_diagnostics() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("php.ini");
        std::fs::write(&path, "opcache.jit=tracing\nmemory_limit=128M\n").unwrap();
        let mut settings = Settings::default();
        settings.trust_project(project.path());
        let mut app = IdeApp::new(settings, Some(project.path().to_path_buf()));
        app.open_file(&path);
        let index = app.active.unwrap();
        let ini_problems = |app: &mut IdeApp| {
            app.tabs[index]
                .state
                .diagnostics()
                .into_iter()
                .filter(|diagnostic| diagnostic.code.as_str() == "php-ini")
                .collect::<Vec<_>>()
        };
        assert!(ini_problems(&mut app).is_empty());
        let ctx = egui::Context::default();
        let refresh = |app: &mut IdeApp| {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.php_ini_toolbar(ui, index)
            });
            output.drop_without_applying_deltas();
        };
        let older = rustphp_project::php::probe::PhpInfo {
            version_id: 70433,
            extensions: vec!["Core".into(), "standard".into(), "opcache".into()],
            ..Default::default()
        };
        app.settings_ui
            .php
            .cache_probe_for_test(project.path(), "Project PHP", older);
        refresh(&mut app);
        assert!(!app.tabs[index].state.data_syntax_current());
        let problems = ini_problems(&mut app);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].message.contains("requires PHP 8.0"));
        let ini_context = app.php_ini_context(&path);
        assert!(php_config_completions_for(PhpConfig::Ini, "opcache.j", 9, ini_context).is_empty());
        assert!(php_config_documentation_for(
            PhpConfig::Ini,
            "opcache.jit=tracing",
            2,
            ini_context
        )
        .is_none());
        let user = app.php_ini_context(&project.path().join(".user.ini"));
        assert!(php_config_completions_for(PhpConfig::Ini, "extension", 9, user).is_empty());
        assert!(
            php_config_documentation_for(PhpConfig::Ini, "extension=mbstring", 2, user).is_none()
        );

        let newer = rustphp_project::php::probe::PhpInfo {
            version_id: 80401,
            extensions: vec!["Core".into(), "standard".into(), "opcache".into()],
            ..Default::default()
        };
        app.settings_ui
            .php
            .cache_probe_for_test(project.path(), "Project PHP", newer);
        refresh(&mut app);
        assert!(!app.tabs[index].state.data_syntax_current());
        assert!(ini_problems(&mut app).is_empty());
        assert!(!php_config_completions_for(
            PhpConfig::Ini,
            "opcache.j",
            9,
            app.php_ini_context(&path)
        )
        .is_empty());
        assert!(php_config_documentation_for(
            PhpConfig::Ini,
            "opcache.jit=tracing",
            2,
            app.php_ini_context(&path)
        )
        .is_some());
        app.project = None;
        refresh(&mut app);
        assert!(!app.tabs[index].state.data_syntax_current());
        assert!(ini_problems(&mut app).is_empty());
    }

    #[test]
    fn cs_fixer_constructor_chain_uses_config_completion_before_generic_php() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join(".php-cs-fixer.php");
        let source = "<?php\nreturn (new PhpCsFixer\\Config())->set";
        std::fs::write(&path, source).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(project.path());
        app.open_file(&path);
        let index = app.active.unwrap();
        app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                source.len() as u32
            ))]);
        app.open_completion(true);
        assert!(app.completion.visible);
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| item.label == "setRules"));
    }

    #[test]
    fn kinds_completions_docs_and_outline() {
        assert_eq!(
            php_config_kind(Some(Path::new("/p/.env.testing")), Language::DotEnv),
            Some(PhpConfig::DotEnv)
        );
        let c = php_config_completions(PhpConfig::DotEnv, "APP_DE", 6);
        assert_eq!(c[0].0, "APP_DEBUG");
        assert!(c[0].2.contains("Laravel"));
        assert!(
            php_config_documentation(PhpConfig::DotEnv, "COMPOSER_HOME=/tmp", 2)
                .unwrap()
                .contains("Composer")
        );
        let ini_path = Path::new("/etc/php/8.4/cli/php.ini");
        assert_eq!(
            php_config_kind(Some(ini_path), Language::Ini),
            Some(PhpConfig::Ini)
        );
        assert_eq!(
            php_config_kind(Some(Path::new("setup.cfg")), Language::Ini),
            None
        );
        assert_eq!(
            php_config_kind(Some(Path::new("/p/phpstan.neon")), Language::Neon),
            Some(PhpConfig::Phpstan)
        );
        let c = php_config_completions(PhpConfig::Ini, "memory_l", 8);
        assert_eq!(c[0].0, "memory_limit");
        let doc = php_config_documentation(PhpConfig::Ini, "memory_limit = 1M", 2).unwrap();
        assert!(doc.contains("memory_limit"));
        let c = php_config_completions(PhpConfig::Phpstan, "parameters:\n    lev", 19);
        assert_eq!(c[0].0, "level");
        assert_eq!(
            php_config_kind(Some(Path::new("/p/config/common.neon")), Language::Neon),
            Some(PhpConfig::Nette)
        );
        assert_eq!(
            php_config_kind(Some(Path::new("/p/config/other.neon")), Language::Neon),
            Some(PhpConfig::Neon)
        );
        let nette = "services:\n    mailer:\n        inj";
        assert_eq!(
            php_config_completions(PhpConfig::Nette, nette, nette.len())[0].0,
            "inject"
        );
        assert!(php_config_documentation(
            PhpConfig::Nette,
            "services:\n    mailer:\n        inject: true",
            31
        )
        .unwrap()
        .contains("injection"));
        assert_eq!(
            php_config_kind(Some(Path::new("/p/.reference-ide.meta.php")), Language::Php),
            Some(PhpConfig::PhpFile(php_files::Kind::RustphpMeta))
        );
        assert_eq!(
            php_config_kind(Some(Path::new("/p/.php-cs-fixer.dist.php")), Language::Php),
            Some(PhpConfig::PhpFile(php_files::Kind::CsFixer))
        );
        assert_eq!(
            php_config_kind(Some(Path::new("/p/index.php")), Language::Php),
            None
        );
        let source = "<?php $config->setFinder";
        assert_eq!(
            php_files::complete(source, Path::new("/p/.php-cs-fixer.php"), source.len())[0].label,
            "setFinder"
        );
    }
}
