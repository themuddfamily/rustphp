//! Typed Change Signature rows retain declaration identity while names move.
use super::ParamSpec;

pub(in crate::app) struct ParameterTable {
    original: Vec<ParamSpec>,
    pub(super) rows: Vec<ParamSpec>,
}

impl ParameterTable {
    pub(super) fn new(original: Vec<ParamSpec>) -> Self {
        Self {
            rows: original.clone(),
            original,
        }
    }

    pub(super) fn parameters(&self, current: &[ParamSpec]) -> Result<Vec<ParamSpec>, String> {
        if current != self.original {
            return Err(crate::i18n::tr_static(
                "The signature changed while this dialog was open. Reopen Change Signature.",
            )
            .into());
        }
        Ok(self.rows.clone())
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::tr_static as tr;
        ui.strong(tr("Parameters"));
        let mut movement = None;
        let mut remove = None;
        egui::ScrollArea::horizontal()
            .id_salt("php_signature_columns")
            .show(ui, |ui| {
                egui::Grid::new("php_signature_parameter_table")
                    .striped(true)
                    .show(ui, |ui| {
                        for label in [
                            "Name",
                            "Type",
                            "Default",
                            "Value for existing calls",
                            "By reference",
                            "Variadic",
                        ] {
                            ui.label(tr(label));
                        }
                        ui.label("");
                        ui.end_row();
                        let count = self.rows.len();
                        for (index, param) in self.rows.iter_mut().enumerate() {
                            let existing = param.old_index.is_some();
                            for (column, (value, width, label)) in [
                                (&mut param.name, 95.0, "Name"),
                                (&mut param.ty, 115.0, "Type"),
                                (&mut param.default, 120.0, "Default"),
                                (&mut param.call_value, 145.0, "Value for existing calls"),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                ui.add_enabled(
                                    column != 3 || !existing,
                                    egui::TextEdit::singleline(value)
                                        .id_salt(("php_signature_cell", index, column))
                                        .desired_width(width)
                                        .hint_text(tr(label)),
                                );
                            }
                            ui.checkbox(&mut param.by_ref, tr("By reference"))
                                .on_hover_text(tr("By reference"));
                            ui.checkbox(&mut param.variadic, tr("Variadic"))
                                .on_hover_text(tr("Variadic"));
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(index > 0, egui::Button::new("↑"))
                                    .on_hover_text(tr("Move up"))
                                    .clicked()
                                {
                                    movement = Some((index, index.saturating_sub(1)));
                                }
                                if ui
                                    .add_enabled(index + 1 < count, egui::Button::new("↓"))
                                    .on_hover_text(tr("Move down"))
                                    .clicked()
                                {
                                    movement = Some((index, index + 1));
                                }
                                if ui.button(tr("Remove")).clicked() {
                                    remove = Some(index);
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some(index) = remove {
            self.rows.remove(index);
        } else if let Some((from, to)) = movement {
            self.rows.swap(from, to);
        }
        if ui.button(tr("Add parameter")).clicked() {
            let mut suffix = 1;
            let name = loop {
                let candidate = if suffix == 1 {
                    "parameter".to_string()
                } else {
                    format!("parameter{suffix}")
                };
                if !self.rows.iter().any(|param| param.name == candidate) {
                    break candidate;
                }
                suffix += 1;
            };
            self.rows.push(ParamSpec {
                name,
                ..Default::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_core::TextSize;
    use rustphp_refactor::php::{change_signature, PhpWorkspace};
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
    };

    #[test]
    fn table_preserves_origins_through_multiple_renames_and_reordering() {
        let path = Path::new("/project/signature.php");
        let text = "<?php function pair($a, $b) { return [$a, $b]; } pair(1, 2);";
        let source = MemorySource::new();
        source.insert(path, text);
        let db = PhpDb::new(Arc::new(source));
        let files = [PathBuf::from(path)];
        let ws = PhpWorkspace {
            db: &db,
            files: &files,
            roots: &[],
        };
        let offset = TextSize::new(text.find("pair(").unwrap() as u32);
        let signature = change_signature::signature_at(&ws, path, offset).unwrap();
        let mut table = ParameterTable::new(signature.params.clone());
        table.rows[0].name = "left".into();
        table.rows[1].name = "right".into();
        table.rows.swap(0, 1);
        let params = table.parameters(&signature.params).unwrap();
        assert_eq!(
            params.iter().map(|p| p.old_index).collect::<Vec<_>>(),
            [Some(1), Some(0)]
        );
        let plan =
            change_signature::change_signature(&ws, path, offset, "pair", &params, "").unwrap();
        let result =
            rustphp_syntax::printer::apply_text_edits(text, &plan.edits_for(path)).unwrap();
        assert!(result.contains("function pair($right, $left)"), "{result}");
        assert!(result.contains("return [$left, $right]"), "{result}");
        assert!(result.contains("pair(2, 1)"), "{result}");
    }

    #[test]
    fn stale_source_signature_requires_reopening_the_dialog() {
        let old = vec![ParamSpec {
            old_index: Some(0),
            name: "before".into(),
            ..Default::default()
        }];
        let table = ParameterTable::new(old.clone());
        let mut current = old;
        current[0].name = "external_change".into();
        assert!(table.parameters(&current).is_err());
    }
}
