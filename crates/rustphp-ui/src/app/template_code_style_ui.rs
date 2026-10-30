use super::*;
impl IdeApp {
    pub(super) fn template_code_style_page(&mut self, ui: &mut egui::Ui, language: &str) {
        let style = if language == "Blade" {
            &mut self.settings.code_style.blade
        } else {
            &mut self.settings.code_style.twig
        };
        ui.checkbox(
            &mut style.enabled,
            crate::i18n::tr_static("Enable native template formatting"),
        );
        ui.checkbox(
            &mut style.spaces_inside_delimiters,
            crate::i18n::tr_static("Spaces inside template delimiters"),
        );
        if language == "Twig" {
            ui.checkbox(
                &mut style.space_around_operators,
                crate::i18n::tr_static("Spaces around Twig operators"),
            );
            ui.checkbox(
                &mut style.space_after_comma,
                crate::i18n::tr_static("Space after Twig commas"),
            );
            ui.checkbox(
                &mut style.keep_line_breaks,
                crate::i18n::tr_static("Keep line breaks inside template code"),
            );
        }
        ui.checkbox(
            &mut style.wrap_expressions,
            crate::i18n::tr_static("Wrap template expressions at commas"),
        );
        ui.add(
            egui::Slider::new(&mut style.right_margin, 20..=240)
                .text(crate::i18n::tr_static("Template right margin")),
        );
        ui.add(
            egui::Slider::new(&mut style.continuation_indent, 1..=16)
                .text(crate::i18n::tr_static("Template continuation indent")),
        );
        if language == "Blade" {
            ui.checkbox(
                &mut style.format_embedded_php,
                crate::i18n::tr_static("Format embedded PHP with PHP code style"),
            );
        }
        ui.checkbox(
            &mut style.format_outer_data,
            crate::i18n::tr_static("Format configured outer data language"),
        );
        ui.checkbox(
            &mut style.reindent_outer,
            crate::i18n::tr_static(
                "Reindent existing markup and template block lines (changes rendered whitespace)",
            ),
        );
        ui.add(
            egui::Slider::new(&mut style.outer_indent, 1..=16)
                .text(crate::i18n::tr_static("Outer data indent")),
        );
        ui.label(crate::i18n::tr_static("Preserve mode keeps rendered text whitespace. Raw, verbatim and trim-marker regions always stay protected."));
        let sample = if language == "Blade" {
            "<div class = \"panel\">\n@if($active)\n{{ $name.'!' }}\n@endif\n</div>"
        } else {
            "<div class = \"panel\">\n{%if active%}\n{{name|upper}}\n{%endif%}\n</div>"
        };
        let options = rustphp_format::template::Options {
            language: if language == "Blade" {
                rustphp_format::template::Language::Blade
            } else {
                rustphp_format::template::Language::Twig
            },
            style,
            php: &self.settings.code_style.php,
            outer_language: "html",
            range: None,
            php_directives: &[],
            custom_directives: &[],
        };
        ui.separator();
        ui.label(crate::i18n::tr_static("Native template preview"));
        let preview =
            rustphp_format::template::format(sample, &options).unwrap_or_else(|_| sample.into());
        ui.code(preview);
    }
}
