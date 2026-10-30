//! Native template routing; never hand Blade or Twig text to PHP/Python.
use rustphp_format::template::{Language, Options};
use rustphp_settings::{php_style::PhpStyle, template_style::TemplateStyle, Settings};
use std::path::Path;

pub fn language(path: &Path) -> Option<Language> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".blade.php") {
        Some(Language::Blade)
    } else if name.ends_with(".twig") {
        Some(Language::Twig)
    } else {
        None
    }
}

pub struct Configuration {
    pub language: Language,
    pub style: TemplateStyle,
    pub php: PhpStyle,
    pub outer_language: String,
    pub directives: Vec<String>,
}
impl Configuration {
    pub fn format(&self, source: &str) -> Result<String, String> {
        rustphp_format::template::format(
            source,
            &Options {
                language: self.language,
                style: &self.style,
                php: &self.php,
                outer_language: &self.outer_language,
                range: None,
                php_directives: &self.directives,
            },
        )
        .map_err(|error| error.to_string())
    }
}

pub fn configuration(
    file: &Path,
    settings: &Settings,
    fixed: Option<&Settings>,
    explicit: Option<&Path>,
    allow_defaults: bool,
) -> Result<Configuration, String> {
    let language = language(file).ok_or("Not a Blade or Twig template")?;
    let root = crate::style::project_root_of(file);
    if root.is_none() && fixed.is_none() && explicit.is_none() && !allow_defaults {
        return Err("not in a project; use -allowDefaults".into());
    }
    let mut effective = settings.clone();
    if let Some(root) = &root {
        effective.load_project_code_style(root)?;
    }
    if let Some(fixed) = fixed {
        effective = fixed.clone();
    }
    let context = rustphp_settings::scopes::ScopeContext {
        root: root
            .clone()
            .unwrap_or_else(|| file.parent().unwrap_or(file).to_path_buf()),
        ..Default::default()
    };
    if effective.formatting_excluded(file, &context)? {
        return Err("Excluded by Code Style".into());
    }
    // The template API admits one contiguous source range. Do not silently
    // broaden a changed-lines-only policy into formatting the entire file.
    if matches!(
        effective.code_style.reformat_scope.as_str(),
        "changed" | "vcs"
    ) {
        return Err("Template CLI formatting requires the whole-file reformat scope".into());
    }
    let id = match language {
        Language::Blade => "blade",
        Language::Twig => "twig",
    };
    let mut style = match language {
        Language::Blade => effective.code_style.blade.clone(),
        Language::Twig => effective.code_style.twig.clone(),
    };
    let mut php = effective.code_style.php.clone();
    let properties = if fixed.is_some() {
        Default::default()
    } else if let Some(path) = explicit {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name != ".editorconfig"
            && path.extension().and_then(|n| n.to_str()) != Some("editorconfig")
        {
            return Err("Blade/Twig -s requires RustPHP settings JSON or EditorConfig".into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        // Give a standalone -s file the same basename matching semantics
        // as an EditorConfig next to the target, without inheriting others.
        let overlay = format!("root = true\n{text}");
        let at = file
            .parent()
            .unwrap_or(Path::new("."))
            .join(".editorconfig");
        let resolved =
            rustphp_settings::editorconfig::resolve_with_overlay(file, Some((&at, &overlay)));
        if !resolved.errors.is_empty() {
            return Err(resolved.errors.join("; "));
        }
        resolved.props
    } else {
        effective.editor.editorconfig_for(file)
    };
    if properties.ide.formatter_enabled == Some(false) {
        return Err("Formatting disabled by EditorConfig".into());
    }
    if let Some(value) = properties.indent_style {
        php.import_editorconfig_property("indent_style", &value);
    }
    if let Some(value) = properties.indent_size {
        php.import_editorconfig_property("indent_size", &value.to_string());
    }
    if let Some(value) = properties.tab_width {
        php.import_editorconfig_property("tab_width", &value.to_string());
    }
    if let Some(value) = properties.max_line_length {
        style.right_margin = value;
        php.import_editorconfig_property("max_line_length", &value.to_string());
    }
    for (key, value) in &properties.unsupported_ide {
        style.import_editorconfig(id, key, value);
        if key.starts_with("ij_php_") {
            php.import_editorconfig_property(key, value);
        }
    }
    if !style.enabled {
        return Err("Template formatting is disabled by Code Style".into());
    }
    let (outer_language, directives) = if let Some(root) = &root {
        let directives = if language == Language::Blade {
            let settings = rustphp_project::php::blade::BladeSettings::read(root)?;
            settings
                .custom_directives
                .into_iter()
                .filter(|d| d.php_arguments)
                .flat_map(|d| std::iter::once(d.name).chain(d.branch))
                .collect()
        } else {
            Vec::new()
        };
        (outer_language(root, file)?, directives)
    } else {
        ("html".into(), Vec::new())
    };
    Ok(Configuration {
        language,
        style,
        php,
        outer_language,
        directives,
    })
}

fn outer_language(root: &Path, file: &Path) -> Result<String, String> {
    #[derive(serde::Deserialize)]
    #[serde(default)]
    struct Mapping {
        project: String,
        mappings: Vec<(String, String)>,
    }
    impl Default for Mapping {
        fn default() -> Self {
            Self {
                project: "HTML".into(),
                mappings: Vec::new(),
            }
        }
    }
    let path = root.join(".rustphp/template-data-languages.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("html".into()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if bytes.len() > 1024 * 1024 {
        return Err("Template data language settings exceed 1 MiB".into());
    }
    let mut mapping: Mapping =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    mapping
        .mappings
        .sort_by_key(|(p, _)| std::cmp::Reverse(Path::new(p).components().count()));
    let name = mapping
        .mappings
        .iter()
        .find(|(p, _)| file.starts_with(root.join(p)))
        .map_or(mapping.project.as_str(), |(_, name)| name);
    Ok(match name.to_ascii_lowercase().as_str() {
        "plain text" => "text".into(),
        other => other.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routes_templates_before_php_and_uses_language_styles() {
        assert_eq!(language(Path::new("view.BLADE.PHP")), Some(Language::Blade));
        assert_eq!(language(Path::new("view.html.twig")), Some(Language::Twig));
        assert_eq!(language(Path::new("view.php")), None);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("view.twig");
        let mut fixed = Settings::default();
        fixed.code_style.twig.spaces_inside_delimiters = false;
        fixed.code_style.blade.spaces_inside_delimiters = true;
        let config = configuration(&file, &Settings::default(), Some(&fixed), None, true).unwrap();
        assert!(!config.style.spaces_inside_delimiters);
        assert_eq!(config.format("{{ value }}").unwrap(), "{{value}}");
    }
    #[test]
    fn standalone_editorconfig_and_project_mapping_are_respected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".rustphp")).unwrap();
        let file = dir.path().join("view.twig");
        let explicit = dir.path().join("style.editorconfig");
        std::fs::write(
            &explicit,
            "[*.twig]\nij_twig_spaces_inside_delimiters = false\nmax_line_length = 88\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".rustphp/template-data-languages.json"),
            r#"{"project":"HTML","mappings":[["view.twig","Plain text"]]}"#,
        )
        .unwrap();
        let config =
            configuration(&file, &Settings::default(), None, Some(&explicit), false).unwrap();
        assert_eq!(config.outer_language, "text");
        assert_eq!(config.style.right_margin, 88);
        assert!(!config.style.spaces_inside_delimiters);
        std::fs::write(&explicit, "[*]\nij_formatter_enabled = false\n").unwrap();
        assert!(
            configuration(&file, &Settings::default(), None, Some(&explicit), false)
                .err()
                .unwrap()
                .contains("EditorConfig")
        );
    }
    #[test]
    fn template_dry_run_preserves_encoding_and_source_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("view.blade.php");
        let original = b"\xef\xbb\xbf{{  $value  }}";
        std::fs::write(&path, original).unwrap();
        let mut resolver = crate::style::StyleResolver::new(Settings::default(), None, true);
        assert!(matches!(
            crate::format::format_file(&path, None, &mut resolver, true),
            crate::format::Outcome::NeedsReformatting
        ));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(matches!(
            crate::format::format_file(&path, None, &mut resolver, false),
            crate::format::Outcome::Formatted
        ));
        assert!(std::fs::read(&path).unwrap().starts_with(b"\xef\xbb\xbf"));
    }
}
