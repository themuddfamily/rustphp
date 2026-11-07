//! PHP console (roadmap "PHP console (P5, opt)"): the PHP Console tool
//! window (`crate::php_console_panel`) running `php -a`, PsySH (the project's
//! `vendor/bin/psysh` or the bundled phar) or Laravel Tinker with the
//! project's local or remote interpreter and autoloader, plus "Execute
//! Selection in PHP Console" from the editor. The panel keeps a per-project
//! input history; completion comes from PsySH's completion engine or, for
//! `php -a`, from the PHP index and the session's `$variables`.
//!
//! Also "Import Data Sources from .env / DATABASE_URL" for SQL injected in
//! PHP (Laravel `DB_*`, Doctrine/Symfony `DATABASE_URL`).

use super::*;
use crate::php_console_panel::PhpConsoleRequest;

fn wordpress_data_source(
    config: rustphp_project::php::wordpress_config::DatabaseConfig,
    path: &Path,
) -> rustphp_db::injection::DetectedSource {
    let mut options = std::collections::BTreeMap::new();
    // Retain the declared transport in the editable ODBC draft. Never turn a
    // Unix socket into an implicit TCP connection to localhost.
    if let Some(socket) = config.socket {
        options.insert("SOCKET".into(), socket.display().to_string());
    }
    if let Some(charset) = config.charset.filter(|value| !value.is_empty()) {
        options.insert("CHARSET".into(), charset);
    }
    rustphp_db::injection::DetectedSource {
        source: rustphp_db::workspace::Source {
            name: format!("WordPress ({})", config.database),
            dialect: rustphp_db::workspace::Dialect::Mysql,
            host: config.host,
            port: config.port.unwrap_or(3306),
            database: config.database,
            user: config.user,
            options,
            ..Default::default()
        },
        secret: config.password,
        origin: path.display().to_string(),
    }
}

impl IdeApp {
    /// The bundled PsySH phar, if installed.
    fn psysh_phar(&self) -> Option<PathBuf> {
        rustphp_console::php::psysh_phar_path()
    }

    /// Binds the console panel to the current project (history, preferences,
    /// interpreter list) and reports the chosen interpreter.
    fn sync_php_console_project(&mut self) -> PathBuf {
        let root = self.project_root();
        let phar = self.psysh_phar();
        self.php_console.bind_project(
            self.project.as_ref().map(|p| p.root.as_path()),
            phar.as_deref(),
        );
        self.php_console.interpreters = rustphp_project::php::PhpInterpreters::load(Some(&root))
            .interpreters
            .iter()
            .map(|interpreter| interpreter.name.clone())
            .collect();
        root
    }

    /// The interpreter the console runs on: the panel's choice, else the
    /// project's configured interpreter, else `php` on PATH.
    fn php_console_interpreter(
        &self,
        root: &Path,
    ) -> (Option<rustphp_project::php::PhpInterpreter>, String) {
        let interpreters = rustphp_project::php::PhpInterpreters::load(Some(root));
        let selected = self.php_console.interpreter.clone().or_else(|| {
            rustphp_project::php::project_settings::PhpProjectSettings::load(root).interpreter
        });
        match selected.and_then(|name| interpreters.find(&name).cloned()) {
            Some(interpreter) => {
                let label = interpreter.name.clone();
                (Some(interpreter), label)
            }
            None => (None, "php".into()),
        }
    }

    /// Starts (or restarts) the console backend with the panel's choices.
    pub(super) fn start_php_console(&mut self) {
        if self.project_safe_mode() {
            self.notify_safe_mode("PHP console");
            return;
        }
        let root = self.sync_php_console_project();
        let phar = self.psysh_phar();
        let backend = self.php_console.effective_backend(&root, phar.as_deref());
        let (interpreter, label) = self.php_console_interpreter(&root);
        match crate::php_console_panel::build_launch(
            backend,
            interpreter.as_ref(),
            &root,
            phar.as_deref(),
        )
        .and_then(|launch| {
            rustphp_console::php::PhpConsoleSession::start(launch).map_err(|e| e.to_string())
        }) {
            Ok(session) => {
                self.php_console.attach(session, backend, &label);
                self.set_status(format!("PHP console: {} on {label}", backend.label()));
            }
            Err(error) => {
                self.php_console.report_start_error(&error);
                self.set_status(error);
            }
        }
    }

    /// Opens the PHP Console tool window, starting the backend.
    pub(super) fn open_php_console(&mut self) {
        if self.project_safe_mode() {
            self.notify_safe_mode("PHP console");
            return;
        }
        self.sync_php_console_project();
        self.bottom = Some(BottomTool::PhpConsole);
        if !self.php_console.is_running() {
            self.php_console.request_start();
        }
        self.php_console.request_focus();
    }

    /// Sends the editor selection (or the caret line) to the PHP console.
    pub(super) fn execute_in_php_console(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else {
            return;
        };
        let caret = tab.state.primary();
        let text = if caret.has_selection() {
            tab.state.doc.slice(caret.range())
        } else {
            let line = tab.state.doc.line_of(caret.head());
            tab.state.doc.line_text(line)
        };
        let code = text.trim().trim_start_matches("<?php").trim().to_string();
        if code.is_empty() {
            return;
        }
        if self.project_safe_mode() {
            self.notify_safe_mode("PHP console");
            return;
        }
        self.sync_php_console_project();
        self.bottom = Some(BottomTool::PhpConsole);
        self.php_console.execute(&code);
        self.php_console.request_focus();
    }

    /// Completion candidates from the PHP index (classes, functions,
    /// constants) for the `php -a` backend.
    fn php_console_index_completions(&self, prefix: &str) -> Vec<String> {
        let Some(build) = self.php_index.current() else {
            return Vec::new();
        };
        let kinds = |kind: rustphp_index::php::PhpSymbolKind| {
            matches!(
                kind,
                rustphp_index::php::PhpSymbolKind::Class
                    | rustphp_index::php::PhpSymbolKind::Interface
                    | rustphp_index::php::PhpSymbolKind::Trait
                    | rustphp_index::php::PhpSymbolKind::Enum
                    | rustphp_index::php::PhpSymbolKind::Function
                    | rustphp_index::php::PhpSymbolKind::Constant
            )
        };
        let lower = prefix.to_ascii_lowercase();
        let mut items: Vec<String> = build
            .index
            .search(prefix, kinds, &build.plan.filter, 200)
            .into_iter()
            .filter(|hit| hit.symbol.name.to_ascii_lowercase().starts_with(&lower))
            .map(|hit| hit.symbol.name.clone())
            .collect();
        items.sort();
        items.dedup();
        items.truncate(50);
        items
    }

    /// The PHP Console tool window.
    pub(super) fn php_console_tool_ui(&mut self, ui: &mut egui::Ui, theme: &crate::theme::UiTheme) {
        let mono = egui::FontId::new(
            self.settings.run_console.font_size.max(10.0),
            crate::theme::mono_family(false, false),
        );
        if self.project_safe_mode() {
            ui.label(
                egui::RichText::new(
                    "Safe mode: trust the project (File → Trust Project) to start the PHP console.",
                )
                .color(theme.warning),
            );
            return;
        }
        if self.php_console.interpreters.is_empty() && self.php_console.available.is_empty() {
            self.sync_php_console_project();
        }
        self.php_console.ui(ui, theme, mono);
        for request in self.php_console.take_requests() {
            match request {
                PhpConsoleRequest::Start => self.start_php_console(),
                PhpConsoleRequest::FallbackCompletion { prefix, id } => {
                    let items = self.php_console_index_completions(&prefix);
                    self.php_console.offer_completions(id, items);
                }
                PhpConsoleRequest::SavePrefs => {
                    if let Some(project) = &self.project {
                        let dir = project.root.join(".rustphp");
                        if let Err(error) = self.php_console.prefs().save(&dir) {
                            self.set_status(format!("Could not save console preferences: {error}"));
                        }
                    }
                }
            }
        }
    }

    /// Imports the data sources the PHP project declares into the Database
    /// tool window (the first opens in its properties; the rest are listed).
    pub(super) fn import_php_data_sources(&mut self) {
        self.php_data_source_choices = None;
        if self
            .choice
            .as_ref()
            .is_some_and(|choice| choice.kind == ChoiceKind::PhpDataSources)
        {
            self.choice = None;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let found = self.detect_php_data_sources(&root);
        if found.is_empty() {
            self.set_status(crate::i18n::tr_static(
                "No static data source in .env, config/database.php or wp-config.php",
            ));
            return;
        }
        if found.len() == 1 {
            self.open_detected_php_source(&root, found.into_iter().next().unwrap());
            return;
        }
        let items = found
            .iter()
            .map(|detected| (detected.source.name.clone(), detected.origin.clone()))
            .collect::<Vec<_>>();
        self.php_data_source_choices = Some((root, items.clone()));
        self.choice = Some(ChoicePopup::new(
            ChoiceKind::PhpDataSources,
            crate::i18n::tr_static("Choose a PHP data source").into(),
            items,
        ));
    }

    fn detect_php_data_sources(
        &mut self,
        root: &Path,
    ) -> Vec<rustphp_db::injection::DetectedSource> {
        // `.env`, `.env.local` and Symfony's `.env.$APP_ENV[.local]` files.
        let config = root.join("config/database.php");
        let relevant = |path: &Path| {
            path == config
                || (path.parent() == Some(root)
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name == ".env" || name.starts_with(".env.")))
        };
        let mut documents = Vec::new();
        for tab in &self.tabs {
            let Some(path) = tab.state.path.as_ref().filter(|path| relevant(path)) else {
                continue;
            };
            if usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
                return Vec::new();
            }
            documents.push((path.clone(), tab.state.doc.text()));
        }
        let mut sources = rustphp_db::injection::php_data_sources_with_documents(root, &documents);
        if let Some(config) = self.wp_config_snapshot() {
            if let Ok(database) = config.database() {
                sources.push(wordpress_data_source(database, &config.path));
            }
        }
        sources
    }

    pub(super) fn php_data_source_chosen(&mut self, index: usize) {
        let Some((root, choices)) = self.php_data_source_choices.take() else {
            return;
        };
        if self.project.as_ref().map(|project| &project.root) != Some(&root) {
            return;
        }
        let Some((name, origin)) = choices.get(index) else {
            return;
        };
        // Re-read current documents after the user chooses. The popup retains
        // labels only, never credentials or stale connection settings.
        let selected = self
            .detect_php_data_sources(&root)
            .into_iter()
            .find(|source| &source.source.name == name && &source.origin == origin);
        if let Some(source) = selected {
            self.open_detected_php_source(&root, source);
        } else {
            self.set_status(crate::i18n::tr_static(
                "The data source changed; import again",
            ));
        }
    }

    fn open_detected_php_source(
        &mut self,
        root: &Path,
        detected: rustphp_db::injection::DetectedSource,
    ) {
        self.db_panel.load(root);
        self.db_panel
            .import_database_source(detected.source, detected.secret);
        self.bottom = Some(BottomTool::Database);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_console::php::PhpConsoleBackend;

    /// An app on a trusted project (the console is off in safe mode).
    fn trusted_app(root: &Path) -> IdeApp {
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.safe_mode = false;
        app
    }

    #[test]
    fn wordpress_import_preserves_declared_transport_and_separates_credentials() {
        let config = rustphp_project::php::wordpress_config::DatabaseConfig {
            host: "localhost".into(),
            port: Some(3307),
            socket: Some("/run/mysql/site.sock".into()),
            database: "site".into(),
            user: "site_user".into(),
            password: "fixture-private-password".into(),
            table_prefix: Some("site_".into()),
            charset: Some("utf8mb4".into()),
            collation: None,
        };
        let found = wordpress_data_source(config, Path::new("/site/wp-config.php"));
        assert_eq!(found.source.host, "localhost");
        assert_eq!(found.source.port, 3307);
        assert_eq!(found.source.options["SOCKET"], "/run/mysql/site.sock");
        assert_eq!(found.source.options["CHARSET"], "utf8mb4");
        assert_eq!(found.source.database, "site");
        assert_eq!(found.secret, "fixture-private-password");
        assert!(!format!("{:?}", found.source).contains("fixture-private-password"));
        assert!(
            found.source.driver.is_empty(),
            "import requires explicit driver selection"
        );
    }

    /// "Execute Selection in PHP Console" opens the tool window, records the
    /// history and queues the code for the backend that starts on the next
    /// frame; the project's backend is detected from `artisan`.
    #[test]
    fn execute_selection_opens_the_console_and_queues_the_code() {
        let root = tempfile::tempdir().unwrap();
        let mut app = trusted_app(root.path());
        let mut state = EditorState::from_text("<?php\n$x = 1 + 2;\necho $x;\n", Language::Php);
        state.path = Some(root.path().join("a.php"));
        app.push_tab(state);
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(8u32.into())]);
        app.handle_action(Action::ExecuteInPhpConsole, &egui::Context::default());
        assert!(app.bottom == Some(BottomTool::PhpConsole));
        // The docking framework knows the tool window (it renders only ids
        // that resolve to a tool).
        assert!(app.framework_visible().iter().any(|id| {
            super::super::layout::tool_ref_by_id(id)
                == Some(super::super::layout::ToolRef::Bottom(
                    BottomTool::PhpConsole,
                ))
        }));
        assert_eq!(app.php_console.history.entries(), ["$x = 1 + 2;"]);
        assert!(app
            .php_console
            .take_requests()
            .contains(&PhpConsoleRequest::Start));
        assert_eq!(app.php_console.seen_variables(), ["x"]);
        assert_eq!(
            app.php_console.effective_backend(root.path(), None),
            PhpConsoleBackend::Interactive
        );
        std::fs::write(root.path().join("artisan"), "").unwrap();
        assert_eq!(
            app.php_console.effective_backend(root.path(), None),
            PhpConsoleBackend::Tinker
        );
        // The history is persisted per project.
        assert!(
            std::fs::read_to_string(root.path().join(".rustphp/php-console-history.txt"))
                .unwrap()
                .contains("$x = 1 + 2;")
        );
        let mut again = trusted_app(root.path());
        again.sync_php_console_project();
        assert_eq!(again.php_console.history.entries(), ["$x = 1 + 2;"]);
    }

    /// Real `php -a` through the tool window: the queued selection runs
    /// once the backend starts and its dump lands in the transcript.
    #[test]
    fn php_interactive_backend_evaluates_queued_input() {
        if which::which("php").is_err() {
            eprintln!("no php; skipping");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut app = trusted_app(root.path());
        app.sync_php_console_project();
        app.php_console.backend = Some(PhpConsoleBackend::Interactive);
        app.php_console.execute("$n = 20;");
        app.php_console.execute("$n + 1");
        app.start_php_console();
        assert!(app.php_console.is_running());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            app.php_console.poll();
            if app.php_console.transcript().contains("int(21)") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.php_console.transcript().contains("int(21)"),
            "{}",
            app.php_console.transcript()
        );
        app.php_console.stop();
        assert!(!app.php_console.is_running());
    }

    /// Real PsySH (bundled phar) through the tool window: `= 3`, PsySH
    /// completion of a session variable.
    #[test]
    fn psysh_backend_evaluates_and_completes() {
        let Some(phar) = rustphp_console::php::psysh_phar_path() else {
            eprintln!("no PsySH phar; skipping");
            return;
        };
        if which::which("php").is_err() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut app = trusted_app(root.path());
        app.sync_php_console_project();
        app.php_console.backend = Some(PhpConsoleBackend::PsySh);
        assert!(PhpConsoleBackend::PsySh.available(root.path(), Some(&phar)));
        app.php_console.execute("$alpha = 1 + 2;");
        app.php_console.execute("$alpha");
        app.start_php_console();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while std::time::Instant::now() < deadline {
            app.php_console.poll();
            if app.php_console.transcript().contains("= 3") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.php_console.transcript().contains("= 3"),
            "{}",
            app.php_console.transcript()
        );
        app.php_console.input = "count($al".into();
        app.php_console.request_completion();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            app.php_console.poll();
            if app.php_console.completion_visible() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(app.php_console.completions(), ["alpha"]);
        app.php_console.stop();
    }

    /// `RUSTPHP_DOCKER_TESTS=1`: `php -a` on a Docker interpreter
    /// (`php:8.3-cli`, project mounted at `/opt/project`) through the
    /// interpreter's command wrapping.
    #[test]
    fn docker_remote_interpreter_runs_the_console() {
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        use rustphp_project::php::{
            project_store_path, DockerTarget, PhpInterpreter, PhpInterpreterList, PhpTarget,
        };
        let root = tempfile::tempdir().unwrap();
        let name = "Docker php:8.3-cli";
        PhpInterpreterList {
            interpreters: vec![PhpInterpreter::remote(
                name,
                PhpTarget::Docker(DockerTarget {
                    image: "php:8.3-cli".into(),
                    ..Default::default()
                }),
                "php",
            )],
        }
        .save(&project_store_path(root.path()))
        .unwrap();
        let mut app = trusted_app(root.path());
        app.sync_php_console_project();
        app.php_console.interpreter = Some(name.into());
        app.php_console.backend = Some(PhpConsoleBackend::Interactive);
        app.php_console
            .execute("PHP_MAJOR_VERSION . '.' . PHP_MINOR_VERSION");
        app.start_php_console();
        assert!(
            app.php_console.is_running(),
            "{}",
            app.php_console.transcript()
        );
        assert!(
            app.php_console.transcript().contains("docker run"),
            "{}",
            app.php_console.transcript()
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while std::time::Instant::now() < deadline {
            app.php_console.poll();
            if app.php_console.transcript().contains("string(3) \"8.3\"") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            app.php_console.transcript().contains("string(3) \"8.3\""),
            "{}",
            app.php_console.transcript()
        );
        app.php_console.stop();
    }

    #[test]
    fn detected_connections_offer_a_choice_without_retaining_credentials() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        let path = root.path().join("config/database.php");
        std::fs::write(&path, "<?php return ['connections'=>['one'=>['driver'=>'mysql','database'=>'one','password'=>'secret-fixture'],'two'=>['driver'=>'pgsql','database'=>'two']]];").unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(root.path().into()));
        app.bottom = None;
        app.import_php_data_sources();
        let choice = app.choice.as_ref().unwrap();
        assert!(choice.kind == ChoiceKind::PhpDataSources);
        assert_eq!(choice.items.len(), 2);
        assert!(!format!("{:?}", choice.items).contains("secret-fixture"));
        app.apply_choice(1);
        assert!(app.php_data_source_choices.is_none());
        assert!(app.bottom == Some(BottomTool::Database));
    }

    #[test]
    fn datasource_choice_revalidates_unsaved_config_and_project_identity() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        let path = root.path().join("config/database.php");
        std::fs::write(&path, "<?php return ['connections'=>['one'=>['driver'=>'mysql','database'=>'one'],'two'=>['driver'=>'pgsql','database'=>'two']]];").unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(root.path().into()));
        app.bottom = None;
        app.import_php_data_sources();
        let mut state = EditorState::from_text("<?php return ['connections'=>[]];", Language::Php);
        state.path = Some(path);
        app.push_tab(state);
        app.apply_choice(0);
        assert!(app.bottom != Some(BottomTool::Database));
        app.php_data_source_choices = Some((
            root.path().join("other-project"),
            vec![("one".into(), "old".into())],
        ));
        app.php_data_source_chosen(0);
        assert!(app.bottom != Some(BottomTool::Database));
    }

    /// SQL in a PHP string: injected (highlighted as SQL), completed with
    /// keywords, runnable text decoded from the literal.
    #[test]
    fn sql_injected_into_php_strings_highlights_and_completes() {
        let source = "<?php\n$rows = $pdo->query('SELECT id FROM users WHERE name = \\'x\\'');\n$pdo->query('SELECT * FROM users WH');\n";
        let mut app = IdeApp::new(Settings::default(), None);
        let mut state = EditorState::from_text(source, Language::Php);
        state.path = Some("/project/index.php".into());
        let at = source.find("SELECT").unwrap() + 2;
        state.set_carets(vec![crate::editor::Caret::at((at as u32).into())]);
        app.push_tab(state);
        let i = app.active.unwrap();
        let injection = app.tabs[i]
            .state
            .current_injection()
            .expect("SQL injection");
        assert_eq!(
            injection.language,
            crate::editor::language_injections::Language::Sql
        );
        let fragment =
            crate::editor::language_injections::Fragment::open(&app.tabs[i].state, injection)
                .unwrap();
        assert_eq!(fragment.text, "SELECT id FROM users WHERE name = 'x'");
        let spans = app.tabs[i].state.highlight_spans().to_vec();
        let select = source.find("SELECT").unwrap();
        assert!(
            spans.iter().any(|s| usize::from(s.range.start()) == select
                && s.tag == rustphp_highlight::HighlightTag::Keyword),
            "SELECT is highlighted as an SQL keyword: {spans:?}"
        );
        // Completion of `WH` in the second query.
        let caret = source.find("WH')").unwrap() + 2;
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at((caret as u32).into())]);
        assert!(app.open_database_completion(true));
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| item.insert == "WHERE"));
    }
}
