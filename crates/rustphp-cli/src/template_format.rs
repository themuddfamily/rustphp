//! Native template routing; never hand Blade or Twig text to PHP/Python.
use rustphp_core::{TextRange, TextSize};
use rustphp_format::template::{Language, Options};
use rustphp_settings::{php_style::PhpStyle, template_style::TemplateStyle, Settings};
use std::path::{Path, PathBuf};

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
    pub registry: Vec<rustphp_syntax::blade::CustomDirective>,
    file: PathBuf,
    scope: String,
}
impl Configuration {
    pub fn format(&self, source: &str) -> Result<String, String> {
        let ranges = match self.scope.as_str() {
            "changed" => Some(Vec::new()),
            "vcs" => {
                let git = rustphp_vcs::GitRepo::discover(&self.file)
                    .ok_or("VCS changed text requires Git")?;
                let lines = git
                    .line_changes(&self.file, source)
                    .into_iter()
                    .map(|change| (change.start, change.count))
                    .collect::<Vec<_>>();
                Some(line_ranges(source, &lines))
            }
            _ => None,
        };
        self.format_ranges(source, ranges.as_deref())
    }
    fn format_ranges(&self, source: &str, ranges: Option<&[TextRange]>) -> Result<String, String> {
        let options = |range| Options {
            language: self.language,
            style: &self.style,
            php: &self.php,
            outer_language: &self.outer_language,
            range,
            php_directives: &self.directives,
            custom_directives: &self.registry,
        };
        let Some(ranges) = ranges else {
            return rustphp_format::template::format(source, &options(None))
                .map_err(|e| e.to_string());
        };
        let mut edits = Vec::new();
        // Every invocation sees the same captured source and original offsets.
        for range in ranges {
            let selected = rustphp_format::template::edits(source, &options(Some(*range)))
                .map_err(|e| e.to_string())?;
            for edit in selected {
                if edit.range.start() < range.start() || edit.range.end() > range.end() {
                    return Err("Template formatter edit escaped its captured range".into());
                }
                edits.push(edit);
            }
        }
        edits.sort_by_key(|edit| edit.range.start());
        if edits
            .windows(2)
            .any(|pair| pair[0].range.end() > pair[1].range.start())
        {
            return Err("Template formatter returned overlapping edits".into());
        }
        let mut result = source.to_owned();
        for edit in edits.into_iter().rev() {
            result.replace_range(
                usize::from(edit.range.start())..usize::from(edit.range.end()),
                &edit.text,
            );
        }
        Ok(result)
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
            if language == Language::Blade
                && path
                    .extension()
                    .and_then(|n| n.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
            {
                php = crate::php_format::load_php_style_file(path)?
                    .ok_or("XML scheme contains no supported PHP style for Blade")?;
            } else {
                return Err("Blade/Twig -s requires RustPHP settings JSON, EditorConfig or a Blade PHP XML style".into());
            }
            Default::default()
        } else {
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
        }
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
    let registry = if let Some(root) = &root {
        if language == Language::Blade {
            rustphp_project::php::blade::BladeSettings::read(root)?.custom_directives
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let directives = registry
        .iter()
        .filter(|d| d.php_arguments)
        .flat_map(|d| std::iter::once(d.name.clone()).chain(d.branch.clone()))
        .collect();
    let outer_language = if let Some(root) = &root {
        outer_language(root, file)?
    } else {
        "html".into()
    };
    Ok(Configuration {
        language,
        style,
        php,
        outer_language,
        directives,
        registry,
        file: file.to_path_buf(),
        scope: effective.code_style.reformat_scope.clone(),
    })
}

fn line_ranges(source: &str, lines: &[(usize, usize)]) -> Vec<TextRange> {
    let mut starts = vec![0];
    starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
    let mut ranges = lines
        .iter()
        .filter(|(_, count)| *count > 0)
        .filter_map(|(start, count)| {
            let from = *starts.get(*start)?;
            let end = starts
                .get(start.saturating_add(*count))
                .copied()
                .unwrap_or(source.len());
            (from < end).then_some((from, end))
        })
        .collect::<Vec<_>>();
    ranges.sort_unstable();
    let mut merged = Vec::<(usize, usize)>::new();
    for (start, end) in ranges {
        if let Some(previous) = merged.last_mut().filter(|last| last.1 >= start) {
            previous.1 = previous.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
        .into_iter()
        .map(|(start, end)| {
            TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
        })
        .collect()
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
    #[test]
    fn changed_scopes_combine_original_ranges_without_touching_other_islands() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("view.twig");
        let config = configuration(&file, &Settings::default(), None, None, true).unwrap();
        let source = "{{a}}\n{{b}}\n{{c}}\n";
        let ranges = line_ranges(source, &[(0, 1), (2, 1)]);
        assert_eq!(ranges.len(), 2);
        assert_eq!(
            config.format_ranges(source, Some(&ranges)).unwrap(),
            "{{ a }}\n{{b}}\n{{ c }}\n"
        );
        let partial = [TextRange::new(1.into(), 4.into())];
        assert_eq!(
            config.format_ranges(source, Some(&partial)).unwrap(),
            source
        );
        assert_eq!(config.format_ranges(source, Some(&[])).unwrap(), source);
        assert_eq!(line_ranges(source, &[(0, 1), (1, 1)]).len(), 1);
        let mut settings = Settings::default();
        settings.code_style.reformat_scope = "changed".into();
        let config = configuration(&file, &settings, None, None, true).unwrap();
        assert_eq!(config.format(source).unwrap(), source);
    }
    #[test]
    fn blade_accepts_php_xml_without_resetting_template_style() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("view.blade.php");
        let xml = dir.path().join("php.xml");
        std::fs::write(&xml, r#"<code_scheme name="Test"><PHPCodeStyleSettings><option name="SPACE_AFTER_TYPE_CAST" value="false" /></PHPCodeStyleSettings></code_scheme>"#).unwrap();
        let mut settings = Settings::default();
        settings.code_style.blade.spaces_inside_delimiters = false;
        let config = configuration(&file, &settings, None, Some(&xml), true).unwrap();
        assert!(!config.style.spaces_inside_delimiters);
        assert!(!config.php.flag("SPACE_AFTER_TYPE_CAST"));
    }
}
