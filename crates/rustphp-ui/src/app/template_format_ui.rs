//! Native Blade/Twig Reformat Code/File and save candidates share one engine.
use super::*;
use std::io::Read as _;
impl IdeApp {
    fn template_format_outer(&self, path: Option<&Path>) -> Result<String, String> {
        let Some(project) = &self.project else {
            return Ok(crate::editor::state::template_data_language(path));
        };
        let file = project.root.join(".rustphp/template-data-languages.json");
        let mut reader = match std::fs::File::open(&file) {
            Ok(file) => file.take(64 * 1024 + 1),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(crate::editor::state::template_data_language(path))
            }
            Err(e) => return Err(e.to_string()),
        };
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        if text.len() > 64 * 1024 {
            return Err("Template data-language settings exceed 64 KiB".into());
        }
        let config: super::frontend_ui::TemplateDataLanguages =
            serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if config.mappings.len() > 256 {
            return Err("Too many template data-language mappings".into());
        }
        let selected = config
            .mappings
            .iter()
            .filter(|(prefix, _)| path.is_some_and(|p| p.starts_with(project.root.join(prefix))))
            .max_by_key(|(prefix, _)| Path::new(prefix).components().count())
            .map(|(_, language)| language)
            .unwrap_or(&config.project);
        Ok(selected.to_ascii_lowercase())
    }
    pub(super) fn template_candidate_edits(
        &self,
        source: &str,
        path: Option<&Path>,
        language: Language,
        range: Option<TextRange>,
    ) -> Result<Vec<rustphp_format::php::PhpEdit>, String> {
        let language = match language {
            Language::Blade => rustphp_format::template::Language::Blade,
            Language::Twig => rustphp_format::template::Language::Twig,
            _ => return Ok(Vec::new()),
        };
        let mut style = match language {
            rustphp_format::template::Language::Blade => self.settings.code_style.blade.clone(),
            _ => self.settings.code_style.twig.clone(),
        };
        if let Some(path) = path {
            let props = self.settings.editor.editorconfig_for(path);
            if props.ide.formatter_enabled == Some(false) {
                return Ok(Vec::new());
            }
            if let Some(margin) = props.max_line_length {
                style.right_margin = margin;
            }
            if let Some(indent) = props.indent_size {
                style.continuation_indent = indent;
            }
            for (key, value) in &props.unsupported_ide {
                style.import_editorconfig(
                    if language == rustphp_format::template::Language::Blade {
                        "blade"
                    } else {
                        "twig"
                    },
                    key,
                    value,
                );
            }
        }
        let php = self.php_style_for(path);
        let outer = self.template_format_outer(path)?;
        let mut php_directives = Vec::new();
        let mut custom_directives = Vec::new();
        if language == rustphp_format::template::Language::Blade {
            if let Some(project) = &self.project {
                custom_directives =
                    rustphp_project::php::blade::BladeSettings::read(&project.root)?
                        .custom_directives;
                for directive in &custom_directives {
                    if directive.php_arguments {
                        php_directives.push(directive.name.clone());
                        if let Some(branch) = &directive.branch {
                            php_directives.push(branch.clone());
                        }
                    }
                }
            }
        }
        let options = rustphp_format::template::Options {
            language,
            style: &style,
            php: &php,
            outer_language: &outer,
            range,
            php_directives: &php_directives,
            custom_directives: &custom_directives,
        };
        rustphp_format::template::edits(source, &options).map_err(|e| e.to_string())
    }
    pub(super) fn template_reformat_active(&mut self, use_selection: bool) -> bool {
        let Some(index) = self.active.filter(|&i| i < self.tabs.len()) else {
            return false;
        };
        let language = self.tabs[index].state.language;
        if !matches!(language, Language::Blade | Language::Twig) {
            return false;
        }
        if !self.refresh_file_permissions(index) || self.tabs[index].state.doc.is_read_only() {
            return true;
        }
        self.sync_template_data_languages();
        let tab = &self.tabs[index];
        let source = tab.state.doc.text();
        let path = tab.state.path.as_deref();
        if let Some(path) = path {
            match self.code_style_excludes(path) {
                Ok(true) => {
                    self.set_status("Formatting disabled for this file or scope");
                    return true;
                }
                Err(e) => {
                    self.set_status(e);
                    return true;
                }
                _ => {}
            }
        }
        let range = (use_selection && tab.state.primary().has_selection())
            .then(|| tab.state.primary().range());
        match self.template_candidate_edits(&source, path, language, range) {
            Ok(edits) => {
                if edits.is_empty() {
                    self.set_status("Already formatted");
                } else {
                    self.tabs[index].state.apply_text_edits(
                        edits.into_iter().map(|e| (e.range, e.text)).collect(),
                        "Reformat Code",
                    );
                    self.reconcile_document_markers();
                    self.editor_format_notification("Code reformatted");
                }
            }
            Err(error) => self.set_status(format!("Cannot reformat: {error}")),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_template_reformat_handles_disabled_templates_and_undo() {
        let mut app = IdeApp::new(Settings::default(), None);
        app.push_tab(EditorState::from_text("{{name}}", Language::Twig));
        app.active = Some(0);
        assert!(app.template_reformat_active(true));
        assert_eq!(app.tabs[0].state.doc.text(), "{{ name }}");
        assert!(app.tabs[0].state.doc.can_undo());
        app.settings.code_style.twig.enabled = false;
        let length = app.tabs[0].state.doc.len();
        app.tabs[0].state.apply_text_edits(
            vec![(TextRange::new(TextSize::from(0), length), "{{name}}".into())],
            "Replace",
        );
        assert!(app.template_reformat_active(true));
        assert_eq!(app.tabs[0].state.doc.text(), "{{name}}");
    }
    #[test]
    fn candidate_route_obeys_template_data_language_and_explicit_php_style() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir(root.join(".rustphp")).unwrap();
        std::fs::write(
            root.join(".rustphp/template-data-languages.json"),
            r#"{"project":"JSON","mappings":[]}"#,
        )
        .unwrap();
        let mut app = IdeApp::new(Settings::default(), None);
        app.project = Some(Project {
            tree: ProjectTree::new(root.to_path_buf()),
            #[cfg(feature = "python")]
            analysis: Arc::new(Analysis::for_project(root)),
            root: root.to_path_buf(),
            run_configs: RunConfigStore::default(),
            interpreters: vec![],
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        let source = "<div  class = 'x'>{{name}}</div>";
        let edits = app
            .template_candidate_edits(source, Some(&root.join("view.twig")), Language::Twig, None)
            .unwrap();
        let result = rustphp_format::php::apply(source, &edits);
        assert!(result.contains("class = 'x'"));
        assert!(result.contains("{{ name }}"));
        app.settings
            .code_style
            .php
            .set("SPACE_AROUND_ADDITIVE_OPERATORS", "false");
        let source = "{{ $x + 1 }}";
        let edits = app
            .template_candidate_edits(
                source,
                Some(&root.join("view.blade.php")),
                Language::Blade,
                None,
            )
            .unwrap();
        assert!(rustphp_format::php::apply(source, &edits).contains("$x+1"));
    }
}
