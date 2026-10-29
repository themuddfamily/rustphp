//! Settings › Editor › General › Smart Keys › PHP (roadmap §1.2 "PHP smart
//! keys" / "PHP comments").

use super::IdeApp;

impl IdeApp {
    pub(super) fn page_smart_keys_php(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        let keys = &mut self.settings.editor.preferences.php_smart_keys;
        ui.heading(crate::i18n::tr_static("PHP"));
        ui.label(egui::RichText::new(crate::i18n::tr_static("Enter")).strong());
        ui.checkbox(
            &mut keys.phpdoc_stub_on_enter,
            crate::i18n::tr_static(
                "Insert PHPDoc stub (@param, @return, @throws) after /** + Enter",
            ),
        );
        let doc = &mut self.settings.editor.preferences.php_doc;
        ui.indent("phpdoc_generation", |ui| {
            ui.checkbox(
                &mut doc.native_types,
                crate::i18n::tr_static(
                    "Add @param/@return/@var for declarations with native types",
                ),
            );
            ui.checkbox(
                &mut doc.throws,
                crate::i18n::tr_static("Add @throws (thrown and from called @throws)"),
            );
        });
        let keys = &mut self.settings.editor.preferences.php_smart_keys;
        ui.checkbox(
            &mut keys.continue_comments,
            crate::i18n::tr_static("Continue '*' in PHPDoc and block comments"),
        );
        ui.checkbox(
            &mut keys.indent_alternative_syntax,
            crate::i18n::tr_static("Indent after alternative syntax (if (…):) and case / default"),
        );
        ui.label(egui::RichText::new(crate::i18n::tr_static("Typing")).strong());
        ui.checkbox(
            &mut keys.reindent_closing,
            crate::i18n::tr_static(
                "Re-indent '}', 'endif;', 'else:' … when typed on their own line",
            ),
        );
        ui.checkbox(
            &mut keys.auto_close_php_tags,
            crate::i18n::tr_static("Auto-close '<?' with '?>' in HTML"),
        );
        ui.checkbox(
            &mut keys.wrap_interpolation_braces,
            crate::i18n::tr_static(
                "Typing '{' before $variable in a double-quoted string inserts '{$variable}'",
            ),
        );
        ui.label(
            egui::RichText::new(
                "Typing $ in a single-quoted string never changes the quotes: \
                 Alt+Enter offers 'Convert to double-quoted string'.",
            )
            .color(dim)
            .small(),
        );
        ui.label(egui::RichText::new(crate::i18n::tr_static("Code completion")).strong());
        ui.checkbox(
            &mut keys.completion_insert_parentheses,
            crate::i18n::tr_static(
                "Insert '()' (and ';' at the end of a statement) when completing calls",
            ),
        );
        ui.checkbox(
            &mut keys.completion_insert_dollar,
            crate::i18n::tr_static("Insert '$' before variable names when completing"),
        );
        ui.label(egui::RichText::new(crate::i18n::tr_static("Comments")).strong());
        ui.checkbox(
            &mut keys.line_comment_hash,
            crate::i18n::tr_static("Use '#' for line comments (instead of '//')"),
        );
        ui.checkbox(
            &mut keys.html_comments_in_html,
            crate::i18n::tr_static("Comment HTML regions (outside <?php … ?>) with <!-- -->"),
        );
        ui.label(
            egui::RichText::new(
                "Comment with Block Comment (Ctrl+Shift+/) on a function, class or property line \
                 inserts a PHPDoc comment.",
            )
            .color(dim)
            .small(),
        );
    }
}
