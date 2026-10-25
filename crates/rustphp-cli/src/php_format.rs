//! `rustphp format` for PHP files: the native PHP formatter
//! (`rustphp_format::php`) with the project's PHP code style
//! (`code_style.php` of the project or `-s` settings, a rustphp code-style
//! XML or an `.editorconfig` given with `-s`), `.editorconfig` overrides
//! (`indent_*`, `tab_width`, `max_line_length`, `ij_php_*`) and the project's
//! "do not format" scopes.

use std::path::Path;

use rustphp_settings::php_style::PhpStyle;
use rustphp_settings::Settings;

use crate::style::project_root_of;

/// A `-s` file for PHP: a full rustphp / RustPHP code-style export, an
/// `.editorconfig`, or RustPHP settings (their `code_style.php`).
pub fn load_php_style_file(path: &Path) -> Result<Option<PhpStyle>, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let read = || std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()));
    if ext == "xml" {
        let text = read()?;
        let mut style = PhpStyle::default();
        return match style.import_intellij_xml(&text) {
            Ok(_) => Ok(Some(style)),
            // A scheme without PHP options: the Python formatter's business.
            Err(_) => Ok(None),
        };
    }
    if name == ".editorconfig" || ext == "editorconfig" {
        let text = read()?;
        let mut style = PhpStyle::default();
        style.import_editorconfig(&text);
        return Ok(Some(style));
    }
    if ext == "json" {
        if let Ok(settings) = crate::style::load_settings_file(path) {
            return Ok(Some(settings.code_style.php.clone()));
        }
    }
    Ok(None)
}

/// The style for one PHP file, or why it is not formatted.
pub fn php_style_for(
    file: &Path,
    settings: &Settings,
    style_file: Option<&PhpStyle>,
    allow_defaults: bool,
) -> Result<PhpStyle, String> {
    if let Some(style) = style_file {
        return Ok(style.clone());
    }
    let Some(root) = project_root_of(file) else {
        if !allow_defaults {
            return Err("not in a project (no .rustphp, .idea, .git or composer.json above it); use -allowDefaults".into());
        }
        return Ok(PhpStyle::default());
    };
    let mut effective = settings.clone();
    effective.load_project_code_style(&root)?;
    let context = rustphp_settings::scopes::ScopeContext {
        root: root.clone(),
        ..Default::default()
    };
    match effective.formatting_excluded(file, &context) {
        Ok(true) => return Err("Excluded by Code Style".into()),
        Err(error) => return Err(format!("Invalid do-not-format scope: {error}")),
        _ => {}
    }
    let mut style = effective.code_style.php.clone();
    let props = effective.editor.editorconfig_for(file);
    if props.ide.formatter_enabled == Some(false) {
        return Err("Formatting disabled by EditorConfig".into());
    }
    if let Some(indent) = &props.indent_style {
        style.import_editorconfig_property("indent_style", indent);
    }
    if let Some(size) = props.indent_size {
        style.import_editorconfig_property("indent_size", &size.to_string());
    }
    if let Some(width) = props.tab_width {
        style.import_editorconfig_property("tab_width", &width.to_string());
    }
    if let Some(length) = props.max_line_length {
        style.import_editorconfig_property("max_line_length", &length.to_string());
    }
    for (key, value) in &props.unsupported_ide {
        if key.starts_with("ij_php_") {
            style.import_editorconfig_property(key, value);
        }
    }
    Ok(style)
}

/// Formats PHP text; `Ok(None)` when it is already formatted.
pub fn format_php_text(text: &str, style: &PhpStyle) -> Result<Option<String>, String> {
    let formatted = rustphp_format::php::format_php(text, style).map_err(|e| e.to_string())?;
    Ok((formatted != text).then_some(formatted))
}

/// Whether a path is a PHP source file.
pub fn is_php(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(rustphp_syntax::php::is_php_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editorconfig_style_file_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let ec = dir.path().join(".editorconfig");
        std::fs::write(
            &ec,
            "[*.php]\nindent_style = tab\nij_php_space_after_type_cast = false\n",
        )
        .unwrap();
        let style = load_php_style_file(&ec).unwrap().unwrap();
        assert!(style.flag("USE_TAB_CHARACTER"));
        assert!(!style.flag("SPACE_AFTER_TYPE_CAST"));
        let out = format_php_text("<?php\nif($a){\n$b=(int)$c;\n}\n", &style)
            .unwrap()
            .unwrap();
        assert_eq!(out, "<?php\nif ($a) {\n\t$b = (int)$c;\n}\n");
        assert_eq!(format_php_text(&out, &style).unwrap(), None);
        // Outside a project only with -allowDefaults.
        let loose = dir.path().join("x.php");
        if project_root_of(&loose).is_none() {
            assert!(php_style_for(&loose, &Settings::default(), None, false).is_err());
        }
        assert!(php_style_for(&loose, &Settings::default(), None, true).is_ok());
    }
}
