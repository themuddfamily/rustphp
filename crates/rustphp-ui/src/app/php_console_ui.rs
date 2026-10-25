//! PHP console (roadmap "PHP console (P5, opt)"): a terminal tab running
//! Laravel Tinker (`php artisan tinker`), PsySH (`vendor/bin/psysh`) or the
//! interactive shell (`php -a`) with the project's interpreter, plus
//! "Execute Selection in PHP Console". The terminal keeps the input
//! history; PsySH and Tinker complete on Tab themselves.
//!
//! Also "Import Data Sources from .env / DATABASE_URL" for SQL injected in
//! PHP (Laravel `DB_*`, Doctrine/Symfony `DATABASE_URL`).

use super::*;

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
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let found = rustphp_db::injection::php_data_sources(&root);
        let Some(first) = found.first().cloned() else {
            self.set_status("No data source in .env (DB_* / DATABASE_URL) or config/database.php");
            return;
        };
        self.db_panel.load(&root);
        self.db_panel
            .import_database_source(first.source.clone(), first.secret.clone());
        self.bottom = Some(BottomTool::Database);
        let names: Vec<String> = found
            .iter()
            .map(|d| format!("{} from {}", d.source.name, d.origin))
            .collect();
        self.set_status(format!("Detected data sources: {}", names.join("; ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
