//! Recorded producer metrics for profiles that may not contain function times.
use super::*;
use crate::a11y::AccessibleCombo;

impl ProfilerPanel {
    pub(super) fn metric_stats_ui(
        &mut self,
        ui: &mut egui::Ui,
        report: &ProfileReport,
        root: &Path,
        events: &mut Vec<ProfilerEvent>,
    ) -> bool {
        if report.metrics.is_empty() {
            return false;
        }
        if self
            .metric_key
            .as_ref()
            .is_some_and(|key| !report.metrics.iter().any(|m| &m.key == key))
        {
            self.metric_key = None;
        }
        if !report.has_timing() && self.metric_key.is_none() {
            self.metric_key = report.metrics.first().map(|m| m.key.clone());
        }
        ui.horizontal(|ui| {
            let metric_label = ui.label(crate::i18n::tr_static("Recorded metric"));
            egui::ComboBox::from_id_salt("profile_metric")
                .selected_text(
                    self.metric_key
                        .as_deref()
                        .unwrap_or(crate::i18n::tr_static("Time")),
                )
                .show_ui(ui, |ui| {
                    if report.has_timing() {
                        ui.selectable_value(
                            &mut self.metric_key,
                            None,
                            crate::i18n::tr_static("Time"),
                        );
                    }
                    for metric in &report.metrics {
                        ui.selectable_value(
                            &mut self.metric_key,
                            Some(metric.key.clone()),
                            format!("{} ({})", metric.key, metric.unit),
                        );
                    }
                })
                .combo_labelled(&metric_label);
            if self.metric_key.is_some() {
                if ui
                    .selectable_value(
                        &mut self.metric_inclusive,
                        false,
                        crate::i18n::tr_static("Exclusive"),
                    )
                    .clicked()
                {
                    self.sort = SortBy::TotTime;
                }
                if ui
                    .selectable_value(
                        &mut self.metric_inclusive,
                        true,
                        crate::i18n::tr_static("Inclusive"),
                    )
                    .clicked()
                {
                    self.sort = SortBy::CumTime;
                }
            }
        });
        let Some(metric) = self
            .metric_key
            .as_ref()
            .and_then(|key| report.metrics.iter().find(|m| &m.key == key))
        else {
            return false;
        };
        let values = if self.metric_inclusive {
            &metric.inclusive
        } else {
            &metric.own
        };
        let mut order: Vec<_> = (0..report.functions.len())
            .filter(|&i| {
                let function = &report.functions[i];
                (!self.project_only || Path::new(&function.file).starts_with(root))
                    && function
                        .display_name()
                        .to_lowercase()
                        .contains(&self.filter.to_lowercase())
            })
            .collect();
        order.sort_by(|&a, &b| match self.sort {
            SortBy::Name => report.functions[b]
                .display_name()
                .cmp(&report.functions[a].display_name()),
            SortBy::Calls => report.functions[b].ncalls.cmp(&report.functions[a].ncalls),
            _ => values
                .get(b)
                .copied()
                .unwrap_or(0.0)
                .total_cmp(&values.get(a).copied().unwrap_or(0.0)),
        });
        if !self.descending {
            order.reverse();
        }
        egui::ScrollArea::both()
            .id_salt("profile_recorded_metrics")
            .show(ui, |ui| {
                egui::Grid::new("profile_metric_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        for label in ["Function", "Calls", "Exclusive", "Inclusive"] {
                            ui.label(crate::i18n::tr_static(label));
                        }
                        ui.end_row();
                        for i in order {
                            let function = &report.functions[i];
                            let response = ui.selectable_label(
                                self.selected == Some(i),
                                function.display_name(),
                            );
                            if response.clicked() {
                                self.selected = Some(i);
                            }
                            if response.double_clicked() && !function.is_builtin() {
                                events.push(ProfilerEvent::Navigate(
                                    function.file.clone().into(),
                                    function.line,
                                ));
                            }
                            ui.label(function.ncalls.to_string());
                            for value in [metric.own.get(i), metric.inclusive.get(i)] {
                                ui.label(value.filter(|value| value.is_finite()).map_or_else(
                                    || "—".into(),
                                    |value| format!("{value:.4} {}", metric.unit),
                                ));
                            }
                            ui.end_row();
                        }
                    });
            });
        true
    }
}

impl ProfilerPanel {
    pub(super) fn metric_comparison_ui(
        &mut self,
        ui: &mut egui::Ui,
        report: &ProfileReport,
        baseline: &ProfileReport,
        root: &Path,
        events: &mut Vec<ProfilerEvent>,
    ) -> bool {
        let common: Vec<_> = report
            .metrics
            .iter()
            .filter(|a| {
                baseline
                    .metrics
                    .iter()
                    .any(|b| a.key == b.key && a.unit == b.unit)
            })
            .collect();
        if common.is_empty() {
            return false;
        }
        if !common
            .iter()
            .any(|metric| self.metric_key.as_deref() == Some(metric.key.as_str()))
        {
            self.metric_key = common.first().map(|metric| metric.key.clone());
        }
        ui.horizontal(|ui| {
            let metric_label = ui.label(crate::i18n::tr_static("Recorded metric"));
            egui::ComboBox::from_id_salt("profile_compare_metric")
                .selected_text(self.metric_key.as_deref().unwrap_or_default())
                .show_ui(ui, |ui| {
                    for metric in &common {
                        ui.selectable_value(
                            &mut self.metric_key,
                            Some(metric.key.clone()),
                            format!("{} ({})", metric.key, metric.unit),
                        );
                    }
                })
                .combo_labelled(&metric_label);
        });
        let Some(key) = self.metric_key.as_deref() else {
            return false;
        };
        let Some(rows) = rustphp_run::profile_tools::compare_metric(report, baseline, key) else {
            return false;
        };
        if report.flat || baseline.flat {
            ui.label(crate::i18n::tr_static(
                "SPX flat reports may include only the highest-ranked functions.",
            ));
        }
        egui::ScrollArea::both()
            .id_salt("profile_metric_comparison")
            .show(ui, |ui| {
                egui::Grid::new("profile_metric_delta_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        for label in ["Function", "Count Δ", "Exclusive Δ", "Inclusive Δ"] {
                            ui.label(crate::i18n::tr_static(label));
                        }
                        ui.end_row();
                        for row in rows {
                            let function = &row.function;
                            if self.project_only && !Path::new(&function.file).starts_with(root)
                                || !function
                                    .display_name()
                                    .to_lowercase()
                                    .contains(&self.filter.to_lowercase())
                            {
                                continue;
                            }
                            let response = ui.selectable_label(false, function.display_name());
                            if response.double_clicked() && !function.is_builtin() {
                                events.push(ProfilerEvent::Navigate(
                                    function.file.clone().into(),
                                    function.line,
                                ));
                            }
                            ui.label(row.calls.map_or_else(|| "—".into(), |n| format!("{n:+}")));
                            ui.label(row.own.map_or_else(|| "—".into(), |n| format!("{n:+.4}")));
                            ui.label(
                                row.inclusive
                                    .map_or_else(|| "—".into(), |n| format!("{n:+.4}")),
                            );
                            ui.end_row();
                        }
                    });
            });
        true
    }
}
