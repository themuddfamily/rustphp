//! Additional actions share the prepared, checked save transaction.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebTool {
    pub enabled: bool,
    /// Empty uses the project-local node_modules/.bin tool, then PATH.
    pub executable: String,
    pub arguments: String,
    pub masks: String,
}
impl Default for WebTool {
    fn default() -> Self {
        Self {
            enabled: false,
            executable: String::new(),
            arguments: String::new(),
            masks: "*.js;*.jsx;*.mjs;*.cjs;*.ts;*.tsx;*.vue;*.svelte".into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub masks: String,
    pub on_auto_save: bool,
    pub update_copyright: bool,
    pub run_file_watchers: bool,
    pub upload: bool,
    pub prettier: WebTool,
    pub eslint: WebTool,
    pub stylelint: WebTool,
    /// Also run Prettier / ESLint on the `<script>` blocks of Blade, Twig,
    /// PHP and HTML templates (blocks with template code are skipped).
    pub web_tools_in_templates: bool,
    /// PHP files: the quality-tool fixer run on save (`php-cs-fixer`,
    /// `phpcs` for phpcbf, `pint`); empty runs none.
    pub php_fixer: String,
    /// PHP files: remove unused and sort `use` imports on save.
    pub php_optimize_imports: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            masks: "*".into(), on_auto_save: true, update_copyright: false,
            run_file_watchers: true, upload: true,
            prettier: WebTool { masks: "*.js;*.jsx;*.mjs;*.cjs;*.ts;*.tsx;*.vue;*.svelte;*.html;*.css;*.scss;*.less;*.json;*.yaml;*.yml;*.md;*.markdown".into(), ..WebTool::default() },
            eslint: WebTool::default(),
            stylelint: WebTool { masks: "*.css;*.scss;*.sass;*.less".into(), ..WebTool::default() },
            web_tools_in_templates: false,
            php_fixer: String::new(),
            php_optimize_imports: false,
        }
    }
}
