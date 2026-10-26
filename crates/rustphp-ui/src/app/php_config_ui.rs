//! Editor support for PHP configuration files: completion popups and
//! Quick Documentation for `php.ini` directives and `phpstan.neon` keys,
//! and the php.ini toolbar ("Insert Xdebug section"). NEON's structure
//! outline is in `editor::data_documents`. The language support itself is in `rustphp_project::php_config`.

use rustphp_project::php_config::{dotenv, ini, php_files, phpstan};

use super::*;

/// What kind of PHP configuration a tab holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhpConfig {
    DotEnv,
    Ini,
    Phpstan,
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
    match kind {
        PhpConfig::DotEnv => dotenv::complete(text, offset)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Ini => ini::complete(text, offset)
            .into_iter()
            .map(|c| (c.label, c.insert, c.detail, c.start))
            .collect(),
        PhpConfig::Phpstan => phpstan::complete(text, offset)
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
    match kind {
        PhpConfig::DotEnv => dotenv::documentation_at(text, offset),
        PhpConfig::Ini => ini::directive_at(text, offset).map(|d| d.documentation()),
        PhpConfig::Phpstan => phpstan::documentation_at(text, offset),
        PhpConfig::Neon | PhpConfig::PhpFile(_) => None,
    }
}

impl IdeApp {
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
            _ => php_config_documentation(kind, &text, usize::from(offset))?,
        };
        let origin = match kind {
            PhpConfig::DotEnv => "PHP project environment variable",
            PhpConfig::Ini => "php.ini directive",
            PhpConfig::PhpFile(php_files::Kind::CsFixer) => "PHP CS Fixer configuration",
            PhpConfig::PhpFile(php_files::Kind::rustphpMeta) => "rustphp metadata",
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
            php_config_kind(Some(Path::new("/p/.rustphp.meta.php")), Language::Php),
            Some(PhpConfig::PhpFile(php_files::Kind::rustphpMeta))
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
