//! PHP console (roadmap "PHP console (P5, opt)"): a terminal tab running
//! Laravel Tinker (`php artisan tinker`), PsySH (`vendor/bin/psysh`) or the
//! interactive shell (`php -a`) with the project's interpreter, plus
//! "Execute Selection in PHP Console". The terminal keeps the input
//! history; PsySH and Tinker complete on Tab themselves.
//!
//! Also "Import Data Sources from .env / DATABASE_URL" for SQL injected in
//! PHP (Laravel `DB_*`, Doctrine/Symfony `DATABASE_URL`).

use super::*;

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

/// The console command line for a project (`php` stands for the interpreter).
pub(super) fn php_console_command(root: &Path, php: &str) -> (String, &'static str) {
    if root.join("artisan").is_file() {
        (format!("{php} artisan tinker"), "Laravel Tinker")
    } else if root.join("vendor/bin/psysh").is_file() {
        (format!("{php} vendor/bin/psysh"), "PsySH")
    } else {
        (format!("{php} -a"), "php -a")
    }
}

fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-=:@+".contains(c))
    {
        word.to_string()
    } else if cfg!(windows) {
        format!("\"{}\"", word.replace('"', "\\\""))
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

impl IdeApp {
    /// The project interpreter's command (program and fixed arguments), or `php`.
    fn php_console_interpreter(&self, root: &Path) -> String {
        let selected =
            rustphp_project::php::project_settings::PhpProjectSettings::load(root).interpreter;
        let interpreters = rustphp_project::php::PhpInterpreters::load(Some(root));
        selected
            .and_then(|name| interpreters.find(&name).cloned())
            .and_then(|interpreter| interpreter.command_line(root, &[], Some(root)).ok())
            .map(|line| {
                std::iter::once(line.program.display().to_string())
                    .chain(line.args)
                    .map(|w| shell_quote(&w))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| "php".into())
    }

    /// Opens a terminal tab running the PHP console of the project.
    pub(super) fn open_php_console(&mut self) {
        if !self.builtin_plugin_enabled("terminal") {
            self.set_status("The bundled Terminal plugin is disabled");
            return;
        }
        if self.project_safe_mode() {
            self.notify_safe_mode("PHP console");
            return;
        }
        let root = self.project_root();
        let php = self.php_console_interpreter(&root);
        let (command, label) = php_console_command(&root, &php);
        self.terminal_panel.preferences = self.settings.terminal.preferences.clone();
        if let Err(error) = self.terminal_panel.open(&root, &[]) {
            self.set_status(error.to_string());
            return;
        }
        self.terminal_panel.send_selection(&format!("{command}\n"));
        self.php_console_tab = Some(self.terminal_panel.tabs.len().saturating_sub(1));
        self.bottom = Some(BottomTool::Terminal);
        self.set_status(format!("PHP console: {label}"));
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
        let open = self
            .php_console_tab
            .is_some_and(|i| i < self.terminal_panel.tabs.len());
        if !open {
            self.open_php_console();
            if self.php_console_tab.is_none() {
                return;
            }
        }
        self.terminal_panel.send_selection(&format!("{code}\n"));
        self.bottom = Some(BottomTool::Terminal);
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
        let paths = [
            root.join(".env"),
            root.join(".env.local"),
            root.join("config/database.php"),
        ];
        let mut documents = Vec::new();
        for tab in &self.tabs {
            let Some(path) = tab.state.path.as_ref().filter(|path| paths.contains(path)) else {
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

    #[test]
    fn console_command_prefers_tinker_then_psysh() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(php_console_command(dir.path(), "php").0, "php -a");
        std::fs::create_dir_all(dir.path().join("vendor/bin")).unwrap();
        std::fs::write(dir.path().join("vendor/bin/psysh"), "").unwrap();
        assert_eq!(
            php_console_command(dir.path(), "/usr/bin/php").0,
            "/usr/bin/php vendor/bin/psysh"
        );
        std::fs::write(dir.path().join("artisan"), "").unwrap();
        assert_eq!(
            php_console_command(dir.path(), "php"),
            ("php artisan tinker".into(), "Laravel Tinker")
        );
        assert_eq!(
            shell_quote("a b"),
            if cfg!(windows) { "\"a b\"" } else { "'a b'" }
        );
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
