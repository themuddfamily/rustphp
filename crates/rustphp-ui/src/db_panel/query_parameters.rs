//! Query-specific values are kept only while the captured console is current.
use super::workspace::*;
use rustphp_db::{
    injection::query_parameters::QueryParameters,
    session::Request,
    workspace::{Dialect, Source},
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct PendingQuery {
    sql: String,
    source: Source,
    owner: u64,
    parameters: QueryParameters,
    values: BTreeMap<String, String>,
    questions: BTreeSet<usize>,
    labels: BTreeMap<String, String>,
}
impl PendingQuery {
    pub(super) fn set_labels(&mut self, labels: BTreeMap<String, String>) {
        self.labels = labels;
    }
    pub(super) fn capture(sql: String, source: Source, owner: u64) -> Result<Option<Self>, String> {
        let questions = !matches!(source.dialect, Dialect::Postgres | Dialect::Redshift);
        let parameters =
            QueryParameters::parse(&sql, source.dialect, questions).map_err(|e| e.to_string())?;
        if parameters.names.is_empty() && !parameters.question_marks {
            return Ok(None);
        }
        let values = parameters
            .names
            .iter()
            .map(|name| (name.clone(), String::new()))
            .collect();
        Ok(Some(Self {
            sql,
            source,
            owner,
            parameters,
            values,
            questions: BTreeSet::new(),
            labels: BTreeMap::new(),
        }))
    }
    fn matches(&self, admitted: bool, source: &Source, owner: u64, sql: &str) -> bool {
        admitted && self.owner == owner && &self.source == source && self.sql == sql
    }
    fn reparse(&mut self) -> Result<(), String> {
        self.parameters =
            QueryParameters::parse_selected(&self.sql, self.source.dialect, &self.questions)
                .map_err(|e| e.to_string())?;
        self.values
            .retain(|name, _| self.parameters.names.contains(name));
        for name in &self.parameters.names {
            self.values.entry(name.clone()).or_default();
        }
        Ok(())
    }
}
impl DatabaseWorkspace {
    pub(super) fn query_parameters_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut pending) = self.pending_query.take() else {
            return;
        };
        let current = self.owners.iter().find(|console| {
            console.owner.id == pending.owner && console.owner.alive() && !console.owner.stopping
        });
        let valid = current.is_some_and(|console| {
            pending.matches(
                self.admitted,
                &console.owner.source,
                console.owner.id,
                &console.sql,
            )
        }) && self.model.sources.contains(&pending.source);
        if !valid {
            self.last_error = crate::i18n::tr_static(
                "The captured SQL query or data source changed; run it again",
            )
            .into();
            return;
        }
        let mut execute = false;
        let mut cancel = false;
        ui.group(|ui| {
            ui.strong(crate::i18n::tr_static("SQL query parameters"));
            ui.label(&pending.source.name);
            if pending.parameters.question_marks
                && matches!(
                    pending.source.dialect,
                    Dialect::Postgres | Dialect::Redshift
                )
            {
                ui.label(crate::i18n::tr_static(
                    "Choose which question marks are positional parameters",
                ));
                let mut changed = false;
                for (index, position) in pending
                    .parameters
                    .question_positions
                    .clone()
                    .into_iter()
                    .enumerate()
                {
                    let mut selected = pending.questions.contains(&position);
                    if ui
                        .checkbox(&mut selected, format!("? #{}", index + 1))
                        .changed()
                    {
                        if selected {
                            pending.questions.insert(position);
                        } else {
                            pending.questions.remove(&position);
                        }
                        changed = true;
                    }
                }
                if changed {
                    if let Err(error) = pending.reparse() {
                        self.last_error = error;
                        cancel = true;
                    }
                }
                egui::CollapsingHeader::new(crate::i18n::tr_static("Captured SQL")).show(
                    ui,
                    |ui| {
                        ui.monospace(pending.sql.chars().take(2000).collect::<String>());
                    },
                );
            }
            ui.label(crate::i18n::tr_static(
                "Enter SQL literals: 'text', 42, TRUE, FALSE or NULL",
            ));
            for name in pending.parameters.names.clone() {
                ui.horizontal(|ui| {
                    ui.label(pending.labels.get(&name).unwrap_or(&name));
                    if let Some(value) = pending.values.get_mut(&name) {
                        ui.text_edit_singleline(value);
                    }
                });
            }
            ui.horizontal(|ui| {
                execute = ui
                    .button(crate::i18n::tr_static("Execute captured query"))
                    .clicked();
                cancel |= ui.button(crate::i18n::tr_static("Cancel")).clicked();
            });
        });
        if cancel {
            return;
        }
        if execute {
            match pending.parameters.bind(&pending.values) {
                Ok(sql) => {
                    // Route to the captured owner, never whichever tab is active
                    // when the user finishes entering values. Do not run the
                    // general parameter substitution a second time on literals.
                    self.active = Some(pending.owner);
                    self.selected = Some(pending.source.id);
                    self.table = None;
                    self.send(Request::Query {
                        sql,
                        limit: self.model.settings.result_limit.clamp(1, 100_000),
                    });
                    return;
                }
                Err(error) => self.last_error = error.to_string(),
            }
        }
        self.pending_query = Some(pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_values_are_scoped_to_exact_console_configuration_and_sql() {
        let source = Source {
            id: 7,
            name: "captured".into(),
            ..Default::default()
        };
        let pending = PendingQuery::capture("SELECT :name, ?".into(), source.clone(), 12)
            .unwrap()
            .unwrap();
        assert_eq!(pending.parameters.names, [":name", "?2"]);
        assert!(pending.matches(true, &source, 12, "SELECT :name, ?"));
        assert!(!pending.matches(false, &source, 12, "SELECT :name, ?"));
        assert!(!pending.matches(true, &source, 13, "SELECT :name, ?"));
        assert!(!pending.matches(true, &source, 12, "SELECT :other"));
        let edited = Source {
            name: "edited".into(),
            ..source.clone()
        };
        assert!(!pending.matches(true, &edited, 12, "SELECT :name, ?"));
        assert!(pending.values.values().all(String::is_empty));
    }
    #[test]
    fn postgres_question_mark_interpretation_is_an_explicit_query_choice() {
        let source = Source {
            dialect: Dialect::Postgres,
            ..Default::default()
        };
        let mut pending = PendingQuery::capture("SELECT data ? :key".into(), source, 1)
            .unwrap()
            .unwrap();
        assert_eq!(pending.parameters.names, [":key"]);
        pending.values.insert(":key".into(), "'name'".into());
        pending
            .questions
            .insert(pending.parameters.question_positions[0]);
        pending.reparse().unwrap();
        assert_eq!(pending.parameters.names, ["?1", ":key"]);
        assert_eq!(pending.values[":key"], "'name'");
        assert_eq!(pending.values["?1"], "");
        pending.questions.clear();
        pending.reparse().unwrap();
        assert!(!pending.values.contains_key("?1"));
        assert!(
            PendingQuery::capture("SELECT 1".into(), Source::default(), 1)
                .unwrap()
                .is_none()
        );
    }
}
