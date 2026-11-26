//! Settings › Editor › Code Style › PHP: the reference IDE's tabs (Tabs and Indents,
//! Spaces, Wrapping and Braces, Blank Lines, PHPDoc, Code Conversion,
//! Arrangement, Other), "Set from…" presets, IntelliJ code-style XML and
//! EditorConfig import/export, and a highlighted preview. The options live
//! in the selected code-style scheme (`settings.code_style.php`).

use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_settings::php_style::{
    ArrangementRule, Kind, MemberKind, PhpStyle, Tab, OPTIONS, PRESETS,
};

/// Page state that is not stored in the settings.
#[derive(Default)]
pub(super) struct PhpCodeStylePage {
    tab: Option<Tab>,
    /// Path of the IntelliJ XML / EditorConfig file to import or export.
    path: String,
    message: Option<String>,
    /// The preview of the last `(style, tab)` shown; re-rendered through the
    /// formatter whenever an option, a preset or the tab changes.
    preview: Option<(PhpStyle, Tab, String)>,
}

impl PhpCodeStylePage {
    /// The preview text for `style` on `tab` (cached until either changes).
    pub(super) fn preview(&mut self, style: &PhpStyle, tab: Tab) -> String {
        if let Some((cached_style, cached_tab, text)) = &self.preview {
            if cached_style == style && *cached_tab == tab {
                return text.clone();
            }
        }
        let text = rustphp_format::php_preview::php_style_preview_formatted(style, tab);
        self.preview = Some((style.clone(), tab, text.clone()));
        text
    }
}

impl IdeApp {
    pub(super) fn page_code_style_php(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        ui.heading(crate::i18n::tr_static("PHP"));
        ui.label(
            egui::RichText::new(format!(
                "Scheme: {} (choose and copy schemes on the Code Style page)",
                self.settings.code_style_schemes.selected
            ))
            .color(dim)
            .small(),
        );
        let tab = self
            .settings_ui
            .php_code_style
            .tab
            .unwrap_or(Tab::TabsAndIndents);
        ui.horizontal(|ui| {
            ui.menu_button(crate::i18n::tr_static("Set from…"), |ui| {
                for name in PRESETS {
                    if ui.button(*name).clicked() {
                        if let Some(mut style) = PhpStyle::preset(name) {
                            // Presets keep the scheme's arrangement.
                            style.arrangement = self.settings.code_style.php.arrangement.clone();
                            self.settings.code_style.php = style;
                            self.settings_ui.php_code_style.message =
                                Some(format!("Set from {name}"));
                        }
                        ui.close();
                    }
                }
            });
            if ui.button(crate::i18n::tr_static("Reset")).clicked() {
                self.settings.code_style.php = PhpStyle::default();
            }
        });
        ui.horizontal(|ui| {
            let page = &mut self.settings_ui.php_code_style;
            ui.add(
                egui::TextEdit::singleline(&mut page.path)
                    .hint_text(crate::i18n::tr_static(
                        "IntelliJ code style .xml or .editorconfig",
                    ))
                    .desired_width(320.0),
            );
            let path = PathBuf::from(page.path.trim());
            let editorconfig = path.file_name().is_some_and(|n| n == ".editorconfig")
                || path.extension().is_some_and(|e| e == "editorconfig");
            if ui.button(crate::i18n::tr_static("Import")).clicked() {
                let style = &mut self.settings.code_style.php;
                page.message = Some(
                    match std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|text| {
                            if editorconfig {
                                Ok(style.import_editorconfig(&text))
                            } else {
                                style.import_intellij_xml(&text)
                            }
                        }) {
                        Ok(count) => {
                            format!("Imported {count} PHP options from {}", path.display())
                        }
                        Err(error) => format!("Cannot import {}: {error}", path.display()),
                    },
                );
            }
            if ui.button(crate::i18n::tr_static("Export")).clicked() {
                let style = &self.settings.code_style.php;
                let text = if editorconfig {
                    format!("root = true\n\n{}", style.editorconfig())
                } else {
                    style.to_intellij_xml(&self.settings.code_style_schemes.selected)
                };
                page.message = Some(match std::fs::write(&path, text) {
                    Ok(()) => format!("Exported to {}", path.display()),
                    Err(error) => format!("Cannot export {}: {error}", path.display()),
                });
            }
        });
        if let Some(message) = &self.settings_ui.php_code_style.message {
            ui.label(egui::RichText::new(message).color(dim).small());
        }
        ui.horizontal_wrapped(|ui| {
            for t in Tab::ALL {
                if ui
                    .selectable_label(tab == *t, crate::i18n::tr_static(t.label()))
                    .clicked()
                {
                    self.settings_ui.php_code_style.tab = Some(*t);
                }
            }
        });
        ui.separator();
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt("php-code-style-options")
                .max_height(460.0)
                .show(&mut cols[0], |ui| {
                    if tab == Tab::Arrangement {
                        Self::php_arrangement_tab(ui, &mut self.settings.code_style.php);
                    } else {
                        Self::php_style_options(ui, &mut self.settings.code_style.php, tab);
                    }
                    if tab == Tab::Other {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::tr_static(
                                "Reformat Code (Ctrl+Alt+L) also",
                            ))
                            .strong(),
                        );
                        ui.checkbox(
                            &mut self.settings.code_style.php_reformat_optimize_imports,
                            crate::i18n::tr_static("Optimize imports"),
                        );
                        ui.checkbox(
                            &mut self.settings.code_style.php_reformat_rearrange,
                            crate::i18n::tr_static("Rearrange code"),
                        );
                    }
                });
            // Options changed above: the preview re-renders in the same frame.
            let preview = self
                .settings_ui
                .php_code_style
                .preview(&self.settings.code_style.php, tab);
            let spans = rustphp_highlight::highlight_php(&preview);
            egui::ScrollArea::both()
                .id_salt("php-code-style-preview")
                .max_height(460.0)
                .show(&mut cols[1], |ui| {
                    // Code keeps its lines (and indentation): scroll, never wrap.
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    self.scheme_preview_of(ui, &preview, spans);
                });
        });
    }

    fn php_style_options(ui: &mut egui::Ui, style: &mut PhpStyle, tab: Tab) {
        let mut group = None;
        for option in OPTIONS.iter().filter(|o| o.tab == tab) {
            if group != Some(option.group) {
                group = Some(option.group);
                if !option.group.is_empty() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(crate::i18n::tr_static(option.group)).strong());
                }
            }
            let label = crate::i18n::tr_static(option.label);
            match option.kind {
                Kind::Flag(_) => {
                    let mut value = style.flag(option.name);
                    if ui.checkbox(&mut value, label).changed() {
                        style.set(option.name, if value { "true" } else { "false" });
                    }
                }
                Kind::Number { max, .. } => {
                    ui.horizontal(|ui| {
                        let mut value = style.number(option.name);
                        let response = ui.add(egui::DragValue::new(&mut value).range(0..=max));
                        ui.label(label);
                        if response.changed() {
                            style.set(option.name, &value.to_string());
                        }
                    });
                }
                Kind::Choice { choices, .. } => {
                    let current = style.choice(option.name);
                    let mut selected = current.clone();
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt(option.name)
                            .selected_text(choice_label(&selected))
                            .show_ui(ui, |ui| {
                                for (name, _) in choices {
                                    ui.selectable_value(
                                        &mut selected,
                                        name.to_string(),
                                        choice_label(name),
                                    );
                                }
                            })
                            .combo_named(label);
                        ui.label(label);
                    });
                    if selected != current {
                        style.set(option.name, &selected);
                    }
                }
            }
        }
    }

    fn php_arrangement_tab(ui: &mut egui::Ui, style: &mut PhpStyle) {
        let arrangement = &mut style.arrangement;
        ui.label(egui::RichText::new(crate::i18n::tr_static("Grouping rules")).strong());
        ui.checkbox(
            &mut arrangement.group_getters_setters,
            crate::i18n::tr_static("Keep getters and setters together"),
        );
        ui.checkbox(
            &mut arrangement.keep_overridden_together,
            crate::i18n::tr_static("Keep overridden methods together"),
        );
        ui.checkbox(
            &mut arrangement.trait_uses_first,
            crate::i18n::tr_static("Keep trait 'use' statements first"),
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(crate::i18n::tr_static(
                "Matching rules (members are placed in this order)",
            ))
            .strong(),
        );
        let mut action: Option<(usize, i32)> = None;
        let count = arrangement.rules.len();
        for (i, rule) in arrangement.rules.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{:>2}.", i + 1));
                egui::ComboBox::from_id_salt(("php-rule-kind", i))
                    .selected_text(kind_label(rule.kind))
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for kind in [
                            None,
                            Some(MemberKind::TraitUse),
                            Some(MemberKind::Constant),
                            Some(MemberKind::EnumCase),
                            Some(MemberKind::Property),
                            Some(MemberKind::Constructor),
                            Some(MemberKind::Method),
                        ] {
                            ui.selectable_value(&mut rule.kind, kind, kind_label(kind));
                        }
                    })
                    .combo_named(crate::i18n::tr_static("Member kind"));
                egui::ComboBox::from_id_salt(("php-rule-visibility", i))
                    .selected_text(
                        crate::i18n::tr(rule.visibility.as_deref().unwrap_or("any")).into_owned(),
                    )
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for v in [None, Some("public"), Some("protected"), Some("private")] {
                            ui.selectable_value(
                                &mut rule.visibility,
                                v.map(str::to_string),
                                crate::i18n::tr_static(v.unwrap_or("any")),
                            );
                        }
                    })
                    .combo_named(crate::i18n::tr_static("Visibility"));
                egui::ComboBox::from_id_salt(("php-rule-static", i))
                    .selected_text(crate::i18n::tr_static(match rule.is_static {
                        Some(true) => "static",
                        Some(false) => "instance",
                        None => "any",
                    }))
                    .width(80.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut rule.is_static,
                            None,
                            crate::i18n::tr_static("any"),
                        );
                        ui.selectable_value(
                            &mut rule.is_static,
                            Some(true),
                            crate::i18n::tr_static("static"),
                        );
                        ui.selectable_value(
                            &mut rule.is_static,
                            Some(false),
                            crate::i18n::tr_static("instance"),
                        );
                    })
                    .combo_named(crate::i18n::tr_static("Static"));
                ui.add(
                    egui::TextEdit::singleline(&mut rule.name)
                        .hint_text(crate::i18n::tr_static("name"))
                        .desired_width(70.0),
                );
                ui.checkbox(&mut rule.sort_by_name, "A→Z");
                if ui
                    .add_enabled(i > 0, egui::Button::new("▲").small())
                    .clicked()
                {
                    action = Some((i, -1));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("▼").small())
                    .clicked()
                {
                    action = Some((i, 1));
                }
                if ui.small_button("✕").clicked() {
                    action = Some((i, 0));
                }
            });
        }
        match action {
            Some((i, 0)) => {
                arrangement.rules.remove(i);
            }
            Some((i, d)) => {
                let j = (i as i32 + d) as usize;
                arrangement.rules.swap(i, j);
            }
            None => {}
        }
        ui.horizontal(|ui| {
            if ui.button(crate::i18n::tr_static("Add rule")).clicked() {
                arrangement.rules.push(ArrangementRule::default());
            }
            if ui
                .button(crate::i18n::tr_static("Restore default order"))
                .clicked()
            {
                *arrangement = Default::default();
            }
        });
    }
}

fn choice_label(name: &str) -> String {
    let source = match name {
        "end_of_line" => "End of line",
        "next_line" => "Next line",
        "next_line_shifted" => "Next line shifted",
        "next_line_shifted2" => "Next line, each shifted",
        "next_line_if_wrapped" => "Next line if wrapped",
        "off" => "Do not wrap",
        "normal" => "Wrap if long",
        "on_every_item" => "Chop down if long",
        "split_into_lines" => "Wrap always",
        "never" => "Do not force",
        "if_multiline" => "When multiline",
        "always" => "Always",
        "as_is" => "As is",
        "combine" => "Combine ('elseif')",
        "separate" => "Separate ('else if')",
        "mixed" => "Mixed",
        "camel_case" => "camelCase",
        "snake_case" => "Snake case (snake_case)",
        "alphabetic" => "Alphabetically",
        "length" => "By length",
        "none" => "Do not sort",
        other => other,
    };
    crate::i18n::tr(source).into_owned()
}

fn kind_label(kind: Option<MemberKind>) -> &'static str {
    crate::i18n::tr_static(match kind {
        None => "any member",
        Some(MemberKind::TraitUse) => "trait use",
        Some(MemberKind::Constant) => "constant",
        Some(MemberKind::EnumCase) => "enum case",
        Some(MemberKind::Property) => "property",
        Some(MemberKind::Constructor) => "constructor",
        Some(MemberKind::Method) => "method",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_re_renders_when_options_or_presets_change() {
        let mut page = PhpCodeStylePage::default();
        let mut style = PhpStyle::preset("PSR-12").unwrap();
        let psr12 = page.preview(&style, Tab::Spaces);
        assert_eq!(page.preview(&style, Tab::Spaces), psr12, "cached");
        style.set("CONCAT_SPACES", "false");
        let changed = page.preview(&style, Tab::Spaces);
        assert_ne!(changed, psr12);
        assert!(changed.contains("'Total: '.$sum"), "{changed}");
        let laravel = page.preview(&PhpStyle::preset("Laravel").unwrap(), Tab::Spaces);
        assert!(laravel.contains("! $round"), "{laravel}");
        assert_ne!(
            page.preview(&style, Tab::PhpDoc),
            changed,
            "tab changes the sample"
        );
    }

    #[test]
    fn every_choice_has_a_label() {
        for option in rustphp_settings::php_style::OPTIONS {
            if let rustphp_settings::php_style::Kind::Choice { choices, .. } = option.kind {
                for (name, _) in choices {
                    assert_ne!(super::choice_label(name), *name, "{name}");
                }
            }
        }
    }
}
