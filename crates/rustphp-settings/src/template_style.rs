//! Native Blade/Twig styles are part of code-style scheme snapshots.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateStyle {
    pub enabled: bool,
    pub spaces_inside_delimiters: bool,
    /// Twig expression spacing; Blade delegates operators to PhpStyle.
    pub space_around_operators: bool,
    /// Twig only; Blade uses the PHP comma style.
    pub space_after_comma: bool,
    /// Twig only; Blade uses PhpStyle KEEP_LINE_BREAKS.
    pub keep_line_breaks: bool,
    pub wrap_expressions: bool,
    pub right_margin: usize,
    pub continuation_indent: usize,
    pub format_embedded_php: bool,
    pub format_outer_data: bool,
    /// Opt-in: reindent existing markup/data lines and template block bodies.
    /// Preserve remains the default because markup whitespace is rendered data.
    pub reindent_outer: bool,
    pub outer_indent: usize,
}
impl Default for TemplateStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            spaces_inside_delimiters: true,
            space_around_operators: true,
            space_after_comma: true,
            keep_line_breaks: true,
            wrap_expressions: false,
            right_margin: 120,
            continuation_indent: 4,
            format_embedded_php: true,
            format_outer_data: true,
            reindent_outer: false,
            outer_indent: 2,
        }
    }
}
impl TemplateStyle {
    pub fn import_editorconfig(&mut self, language: &str, key: &str, value: &str) -> bool {
        let Some(key) = key.strip_prefix(&format!("ij_{language}_")) else {
            return false;
        };
        if language == "blade"
            && matches!(
                key,
                "space_around_operators" | "space_after_comma" | "keep_line_breaks"
            )
            || language == "twig" && key == "format_embedded_php"
        {
            return false;
        }
        let flag = match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        let target = match key {
            "enabled" => Some(&mut self.enabled),
            "spaces_inside_delimiters" => Some(&mut self.spaces_inside_delimiters),
            "space_around_operators" => Some(&mut self.space_around_operators),
            "space_after_comma" => Some(&mut self.space_after_comma),
            "keep_line_breaks" => Some(&mut self.keep_line_breaks),
            "wrap_expressions" => Some(&mut self.wrap_expressions),
            "format_embedded_php" => Some(&mut self.format_embedded_php),
            "format_outer_data" => Some(&mut self.format_outer_data),
            "reindent_outer" => Some(&mut self.reindent_outer),
            _ => None,
        };
        if let Some(target) = target {
            if let Some(flag) = flag {
                *target = flag;
                return true;
            }
            return false;
        }
        match key {
            "outer_indent" => {
                if let Ok(value) = value.parse::<usize>() {
                    self.outer_indent = value.clamp(1, 16);
                    return true;
                }
            }
            "right_margin" => {
                if let Ok(value) = value.parse::<usize>() {
                    self.right_margin = value.clamp(20, 4096);
                    return true;
                }
            }
            "continuation_indent" => {
                if let Ok(value) = value.parse::<usize>() {
                    self.continuation_indent = value.clamp(1, 16);
                    return true;
                }
            }
            _ => {}
        }
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn styles_persist_in_schemes_and_import_language_specific_keys() {
        let mut settings = crate::Settings::default();
        settings.code_style.blade.spaces_inside_delimiters = false;
        settings.code_style.twig.right_margin = 72;
        let scheme = crate::code_style_schemes::Scheme::capture(&settings);
        let encoded = serde_json::to_string(&scheme).unwrap();
        let decoded: crate::code_style_schemes::Scheme = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.style.blade, settings.code_style.blade);
        assert_eq!(decoded.style.twig, settings.code_style.twig);
        let mut style = TemplateStyle::default();
        assert!(style.import_editorconfig("twig", "ij_twig_wrap_expressions", "true"));
        assert!(style.wrap_expressions);
        assert!(!style.import_editorconfig("blade", "ij_twig_wrap_expressions", "false"));
    }
}
