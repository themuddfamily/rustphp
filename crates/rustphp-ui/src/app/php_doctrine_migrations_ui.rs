//! Explicit migration actions reuse the selected PHP interpreter and Run console.
use super::*;
use crate::a11y::{AccessibleCombo, DialogWindow};
use crate::i18n::tr_static;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::doctrine_migrations::{self as migrations, Action, Inventory, Overlays};
pub(super) struct State {
    open: bool,
    root: Option<PathBuf>,
    key: u64,
    job: Option<TaskHandle<Inventory>>,
    inventory: Option<Inventory>,
    error: Option<String>,
    filter: String,
    selected: Option<String>,
    workflow: usize,
    target: String,
    dry_run: bool,
    down: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            root: None,
            key: 0,
            job: None,
            inventory: None,
            error: None,
            filter: String::new(),
            selected: None,
            workflow: 2,
            target: "latest".into(),
            dry_run: true,
            down: false,
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}
fn action(state: &State) -> Result<Action, String> {
    Ok(match state.workflow {
        0 => Action::Generate,
        1 => Action::Diff,
        2 => Action::Status,
        3 => Action::Migrate {
            version: state.target.clone(),
            dry_run: state.dry_run,
        },
        _ => Action::Execute {
            class: state.selected.clone().ok_or("Select a migration class")?,
            down: state.down,
            dry_run: state.dry_run,
        },
    })
}
impl IdeApp {
    fn doctrine_migration_snapshot(&self) -> Result<(PathBuf, PathBuf, Overlays, u64), String> {
        use std::hash::{Hash, Hasher};
        let root = self
            .project
            .as_ref()
            .ok_or("Open a project to use Doctrine migrations")?
            .root
            .canonicalize_plain()
            .map_err(|e| e.to_string())?;
        let console = rustphp_run::php::symfony::SymfonySettings::load(&root).console_path(&root);
        let mut overlays = Overlays::new();
        for tab in &self.tabs {
            if tab.state.doc.is_modified() {
                if let Some(path) = &tab.state.path {
                    let path = path.canonicalize_plain().unwrap_or_else(|_| path.clone());
                    if path.starts_with(&root) {
                        overlays.insert(path, tab.state.doc.text());
                    }
                }
            }
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        root.hash(&mut hash);
        console.hash(&mut hash);
        overlays.hash(&mut hash);
        Ok((root, console, overlays, hash.finish()))
    }
    pub(super) fn open_doctrine_migrations(&mut self) {
        self.doctrine_migrations.open = true;
        self.refresh_doctrine_migrations();
    }
    fn refresh_doctrine_migrations(&mut self) {
        let (root, console, overlays, key) = match self.doctrine_migration_snapshot() {
            Ok(v) => v,
            Err(e) => {
                self.doctrine_migrations.error = Some(e);
                return;
            }
        };
        if let Some(job) = self.doctrine_migrations.job.take() {
            job.cancel();
        }
        self.doctrine_migrations.root = Some(root.clone());
        self.doctrine_migrations.key = key;
        self.doctrine_migrations.error = None;
        self.doctrine_migrations.inventory = None;
        self.doctrine_migrations.job = Some(
            TaskManager::global()
                .task(tr_static("Loading Doctrine migrations"))
                .spawn(move |progress| {
                    let result =
                        migrations::discover(&root, Some(&console), &overlays, progress.token());
                    if progress.token().is_cancelled() {
                        return Err(TaskError::Cancelled);
                    }
                    result.map_err(TaskError::Failed)
                }),
        );
    }
    /// Root calls this each frame; inventory work itself stays off the UI thread.
    pub(super) fn doctrine_migrations_ui(&mut self, ctx: &egui::Context) {
        if !self.doctrine_migrations.open {
            return;
        }
        let current = self.doctrine_migration_snapshot();
        if let Err(error) = &current {
            if let Some(job) = self.doctrine_migrations.job.take() {
                job.cancel();
            }
            self.doctrine_migrations.inventory = None;
            self.doctrine_migrations.error = Some(error.clone());
        }
        if current.as_ref().is_ok_and(|(root, _, _, key)| {
            self.doctrine_migrations.root.as_ref() != Some(root)
                || self.doctrine_migrations.key != *key
        }) {
            self.refresh_doctrine_migrations();
        }
        let mut state = std::mem::take(&mut self.doctrine_migrations);
        if let Some(job) = state.job.as_mut() {
            if let Some(result) = job.try_result() {
                state.job = None;
                match result {
                    Ok(inventory) => state.inventory = Some(inventory),
                    Err(TaskError::Failed(e)) => state.error = Some(e),
                    Err(TaskError::Cancelled) => {}
                }
            }
        }
        let mut opened = state.open;
        let mut refresh = false;
        let mut launch = None;
        let mut navigation = None;
        egui::Window::new(tr_static("Doctrine Migrations"))
            .open(&mut opened)
            .default_width(700.0)
            .show_modeless(ctx, |ui| {
                ui.label(tr_static(
                    "Static source inventory; use Status to query the database.",
                ));
                if ui.button(tr_static("Refresh")).clicked() {
                    refresh = true;
                }
                if state.job.is_some() {
                    ui.spinner();
                }
                if let Some(error) = &state.error {
                    ui.colored_label(self.theme.error, error);
                }
                let Some(inventory) = state.inventory.as_ref() else {
                    return;
                };
                for warning in &inventory.warnings {
                    ui.label(warning);
                }
                ui.horizontal(|ui| {
                    ui.label(tr_static("Filter migration classes"));
                    ui.text_edit_singleline(&mut state.filter);
                });
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for migration in inventory.migrations.iter().filter(|m| {
                            m.class
                                .to_ascii_lowercase()
                                .contains(&state.filter.to_ascii_lowercase())
                        }) {
                            let response = ui.selectable_label(
                                state.selected.as_ref() == Some(&migration.class),
                                &migration.class,
                            );
                            if response.clicked() {
                                state.selected = Some(migration.class.clone());
                            }
                            if response.double_clicked() {
                                navigation = Some((migration.path.clone(), migration.range));
                            }
                        }
                    });
                if ui.button(tr_static("Open declaration")).clicked() {
                    if let Some(migration) = inventory
                        .migrations
                        .iter()
                        .find(|m| Some(&m.class) == state.selected.as_ref())
                    {
                        navigation = Some((migration.path.clone(), migration.range));
                    }
                }
                let labels = [
                    tr_static("Generate migration"),
                    tr_static("Generate schema diff"),
                    tr_static("Status"),
                    tr_static("Migrate"),
                    tr_static("Execute migration"),
                ];
                egui::ComboBox::from_id_salt("doctrine-migration-workflow")
                    .selected_text(labels[state.workflow])
                    .show_ui(ui, |ui| {
                        for (i, label) in labels.iter().enumerate() {
                            ui.selectable_value(&mut state.workflow, i, *label);
                        }
                    })
                    .combo_named(tr_static("Action"));
                if state.workflow == 3 {
                    egui::ComboBox::from_id_salt("doctrine-migration-target")
                        .selected_text(&state.target)
                        .show_ui(ui, |ui| {
                            for target in ["latest", "first", "prev", "next", "current"] {
                                ui.selectable_value(
                                    &mut state.target,
                                    target.into(),
                                    tr_static(target),
                                );
                            }
                            for migration in &inventory.migrations {
                                ui.selectable_value(
                                    &mut state.target,
                                    migration.class.clone(),
                                    &migration.class,
                                );
                            }
                        })
                        .combo_named(tr_static("Migration"));
                }
                if state.workflow >= 3 {
                    ui.checkbox(
                        &mut state.dry_run,
                        tr_static("Dry run (do not execute SQL)"),
                    );
                    if !state.dry_run {
                        ui.colored_label(
                            self.theme.error,
                            tr_static("This command changes the configured database."),
                        );
                    }
                }
                if state.workflow == 4 {
                    ui.checkbox(
                        &mut state.down,
                        tr_static("Execute down (revert selected migration)"),
                    );
                }
                let prepared = action(&state).and_then(|a| migrations::arguments(inventory, a));
                match &prepared {
                    Ok(args) => {
                        ui.monospace(format!(
                            "{} {}",
                            inventory.script.display(),
                            args.iter()
                                .map(|a| format!("{a:?}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        ));
                    }
                    Err(e) => {
                        ui.label(e);
                    }
                }
                if ui
                    .add_enabled(
                        prepared.is_ok() && !inventory.unsaved && !self.project_safe_mode(),
                        egui::Button::new(tr_static("Run Doctrine command")),
                    )
                    .clicked()
                {
                    launch = Some(action(&state).and_then(|a| migrations::plan(inventory, a)));
                }
            });
        state.open = opened;
        if !opened {
            if let Some(job) = state.job.take() {
                job.cancel();
            }
        }
        self.doctrine_migrations = state;
        if let Some((path, range)) = navigation {
            self.navigate_to(&path, range);
        }
        if refresh {
            self.refresh_doctrine_migrations();
        }
        if let Some(result) = launch {
            match result {
                Ok(cfg) => {
                    if self.project_safe_mode() {
                        self.set_status(tr_static(
                            "Trust the project before running Doctrine migrations",
                        ));
                    } else if self
                        .doctrine_migration_snapshot()
                        .is_ok_and(|(root, _, _, key)| {
                            self.doctrine_migrations.root.as_ref() == Some(&root)
                                && self.doctrine_migrations.key == key
                        })
                    {
                        self.launch_context(cfg, crate::run_context::RunMode::Run);
                    } else {
                        self.set_status(tr_static(
                            "Migration inputs changed; refresh before running",
                        ));
                    }
                }
                Err(e) => self.set_status(e),
            }
        }
    }
}
