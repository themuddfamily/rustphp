//! AI Assistant for PHP (roadmap "AI for PHP"): the project context sent
//! with PHP requests (namespace, current class with parent/interfaces, the
//! PHPDoc at the caret, Composer packages, PHP version) and the PHP variants
//! of the AI actions: Generate Unit Tests (PHPUnit or Pest), Generate PHPDoc
//! and Explain PHPStan error.

use super::*;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};

/// `name constraint` lines of a composer.json's `require`/`require-dev`.
pub(super) fn composer_packages(root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(root.join("composer.json")) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in ["require", "require-dev"] {
        if let Some(map) = json[key].as_object() {
            for (name, version) in map {
                out.push(format!("{name} {}", version.as_str().unwrap_or("*")));
            }
        }
    }
    out
}

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

impl IdeApp {
    /// The project facts for an AI request about the PHP editor `i`.
    pub(super) fn php_ai_context(&mut self, i: usize) -> String {
        let text = self.tabs[i].state.doc.text();
        let caret = self.tabs[i].state.primary().head();
        let root = rustphp_syntax::php::parse(&text).syntax_node();
        let names = rustphp_semantic::php::names::NameContext::at(&root, caret);
        let mut lines = Vec::new();
        if !names.namespace.is_empty() {
            lines.push(format!("Namespace: {}", names.namespace));
        }
        if let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, caret) {
            if let Some(class) = token.parent_ancestors().find(|a| {
                matches!(
                    kind(a),
                    Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
                )
            }) {
                let header: String = class
                    .children_with_tokens()
                    .take_while(kind_is_not_members)
                    .map(|e| e.to_string())
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                lines.push(format!("Current class: {header}"));
            }
            if let Some(func) = token
                .parent_ancestors()
                .find(|a| matches!(kind(a), Some(N::MethodDecl | N::FunctionDecl)))
            {
                if let Some(doc) = rustphp_syntax::php::query::doc_comment(&func) {
                    lines.push(format!("PHPDoc at the caret:\n{}", doc.text()));
                }
            }
        }
        if let Some(root_dir) = self.project.as_ref().map(|p| p.root.clone()) {
            let packages = composer_packages(&root_dir);
            if !packages.is_empty() {
                lines.push(format!("Composer packages: {}", packages.join(", ")));
            }
        }
        if let Some(level) = self
            .php_index
            .current()
            .and_then(|b| b.plan.filter.language_level)
        {
            lines.push(format!("PHP: {}.{}", level.0, level.1));
        }
        lines.join("\n")
    }

    /// The function/method/class at the caret of PHP editor `i` (source text).
    fn php_enclosing_source(&self, i: usize) -> Option<String> {
        let text = self.tabs[i].state.doc.text();
        let caret = self.tabs[i].state.primary().head();
        let root = rustphp_syntax::php::parse(&text).syntax_node();
        let token = rustphp_syntax::php::query::significant_token_at(&root, caret)?;
        let decl = token.parent_ancestors().find(|a| {
            matches!(
                kind(a),
                Some(N::MethodDecl | N::FunctionDecl | N::ClassDecl | N::PropertyDecl)
            )
        })?;
        Some(text[decl.text_range()].to_string())
    }

    /// The PHP variants of the AI actions; false for other editors.
    pub(super) fn php_ai_action(&mut self, action: Action) -> bool {
        let Some(i) = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Php)
        else {
            return false;
        };
        let cfg = self.ai_config();
        let Some((code, name, _, selection)) = self.ai_editor_context() else {
            return false;
        };
        let context = self.php_ai_context(i);
        let scope = if selection { "selection" } else { "file" };
        let (req, label) = match action {
            Action::AiWriteTests => {
                let pest = self
                    .project
                    .as_ref()
                    .map(|p| composer_packages(&p.root))
                    .unwrap_or_default()
                    .iter()
                    .any(|p| p.starts_with("pestphp/pest "));
                let framework = if pest { "pest" } else { "phpunit" };
                (
                    rustphp_ai::php_tests(&code, framework, &context),
                    format!(
                        "Generate {} Tests ({name}, {scope})",
                        if pest { "Pest" } else { "PHPUnit" }
                    ),
                )
            }
            Action::AiGenerateDocstring => {
                let source = self.php_enclosing_source(i).unwrap_or(code);
                (
                    rustphp_ai::generate_phpdoc(&source, &context),
                    format!("Generate PHPDoc ({name})"),
                )
            }
            Action::AiFixError => {
                let line = self.tabs[i]
                    .state
                    .doc
                    .line_of(self.tabs[i].state.primary().head());
                let diagnostics: Vec<rustphp_core::Diagnostic> = self.tabs[i]
                    .state
                    .diagnostics()
                    .into_iter()
                    .filter(|d| self.tabs[i].state.doc.line_of(d.range.start()) == line)
                    .collect();
                let phpstan: Vec<String> = diagnostics
                    .iter()
                    .filter(|d| d.code.to_ascii_lowercase().contains("phpstan"))
                    .map(|d| format!("line {}: {} [{}]", line + 1, d.message, d.code))
                    .collect();
                if phpstan.is_empty() {
                    return false;
                }
                (
                    rustphp_ai::explain_phpstan(&code, &phpstan.join("\n"), &context),
                    format!("Explain PHPStan error ({name})"),
                )
            }
            Action::AiExplainCode | Action::AiSuggestRefactoring => return false,
            _ => return false,
        };
        self.ai_panel.redirect = None;
        self.ai_panel.start(&cfg, req, String::new(), Some(label));
        true
    }
}

fn kind_is_not_members(e: &rustphp_syntax::php::PhpSyntaxElement) -> bool {
    e.as_node()
        .is_none_or(|n| n.kind().node() != Some(N::MemberList))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_context_names_class_phpdoc_packages() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"php": ">=8.2", "symfony/mailer": "^7.1"}, "require-dev": {"pestphp/pest": "^2"}}"#,
        )
        .unwrap();
        let code = "<?php\nnamespace App\\Service;\n\nfinal class Mailer extends Base implements Sender\n{\n    /** Sends it. */\n    public function send(string $to): void\n    {\n        $x = 1;\n    }\n}\n";
        let path = dir.path().join("Mailer.php");
        std::fs::write(&path, code).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                code.find("$x").unwrap() as u32,
            ))]);
        let context = app.php_ai_context(i);
        assert!(context.contains("Namespace: App\\Service"), "{context}");
        assert!(
            context.contains("Current class: final class Mailer extends Base implements Sender"),
            "{context}"
        );
        assert!(
            context.contains("PHPDoc at the caret:\n/** Sends it. */"),
            "{context}"
        );
        assert!(
            context.contains("symfony/mailer ^7.1") && context.contains("pestphp/pest ^2"),
            "{context}"
        );
        assert_eq!(
            app.php_enclosing_source(i).unwrap().lines().next(),
            Some("public function send(string $to): void")
        );
    }

    #[test]
    fn prompt_preview_renders_the_php_chat_request_without_sending() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"php": "^8.3", "laravel/framework": "^11.0"}}"#,
        )
        .unwrap();
        let code = "<?php\nnamespace App\\Models;\n\nclass Post extends Model\n{\n    public function title(): string\n    {\n        return $this->title;\n    }\n}\n";
        let path = dir.path().join("Post.php");
        std::fs::write(&path, code).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                code.find("return").unwrap() as u32,
            ))]);
        let preview = crate::ai_panel::render_request(&app.ai_chat_request("Explain this method"));
        assert!(preview.starts_with("System:\n"), "{preview}");
        assert!(preview.contains("\nUser:\n"), "{preview}");
        assert!(preview.contains("Namespace: App\\Models"), "{preview}");
        assert!(preview.contains("class Post extends Model"), "{preview}");
        assert!(preview.contains("laravel/framework ^11.0"), "{preview}");
        assert!(preview.contains("Explain this method"), "{preview}");
        assert!(!app.ai_panel.is_busy(), "the preview starts no request");
        app.ai_panel.include_context = false;
        let bare = crate::ai_panel::render_request(&app.ai_chat_request("Hi"));
        assert!(!bare.contains("laravel/framework"), "{bare}");
    }
}
