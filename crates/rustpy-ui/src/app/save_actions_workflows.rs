//! Save actions produce one isolated candidate; no tool receives --write/--fix.
use super::*;
use rustpy_settings::save_actions::WebTool;
use std::process::Command;

fn tool_command(
    name: &str,
    options: &WebTool,
    path: &Path,
    root: &Path,
) -> anyhow::Result<Command> {
    let local = root.join("node_modules/.bin").join(if cfg!(windows) {
        format!("{name}.cmd")
    } else {
        name.into()
    });
    let program = if !options.executable.trim().is_empty() {
        PathBuf::from(&options.executable)
    } else if local.is_file() {
        local
    } else {
        PathBuf::from(name)
    };
    let mut command = Command::new(program);
    command.current_dir(root);
    let args = rustpy_format::candidate::parse_arguments(&options.arguments)?;
    // The save transaction owns publication; tool options cannot opt into an
    // independent write of the source file while a candidate is prepared.
    if args.iter().any(|arg| {
        matches!(arg.as_str(), "--write" | "-w" | "--fix")
            || arg.starts_with("--write=")
            || arg.starts_with("--fix=")
    }) {
        anyhow::bail!(
            "Save actions use stdin candidates; remove --write/--fix from {name} arguments"
        );
    }
    command.args(args);
    if name == "prettier" {
        // https://prettier.io/docs/cli#--stdin-filepath
        command.arg("--stdin-filepath").arg(path);
    } else {
        // https://eslint.org/docs/latest/use/command-line-interface#--fix-dry-run
        command
            .args([
                "--stdin",
                "--fix-dry-run",
                "--format",
                "json",
                "--stdin-filename",
            ])
            .arg(path);
    }
    Ok(command)
}
fn eslint_candidate(source: &str, bytes: &[u8]) -> anyhow::Result<String> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    if rows.len() != 1 {
        anyhow::bail!("ESLint returned {} results for one input", rows.len());
    }
    let row = &rows[0];
    if row
        .get("fatalErrorCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        > 0
    {
        anyhow::bail!(
            "ESLint could not parse the save candidate: {}",
            row.get("messages").unwrap_or(&serde_json::Value::Null)
        );
    }
    match row.get("output") {
        None | Some(serde_json::Value::Null) => Ok(source.into()),
        Some(serde_json::Value::String(output)) => Ok(output.clone()),
        _ => anyhow::bail!("ESLint output must be text"),
    }
}
impl IdeApp {
    pub(super) fn save_actions_apply(&self, path: &Path) -> bool {
        (!self.save_synchronization.automatic || self.settings.save_actions.on_auto_save)
            && super::formatter_tools::matches_masks(
                &self.settings.save_actions.masks,
                path,
                self.project.as_ref().map(|project| project.root.as_path()),
            )
    }
    pub(super) fn prepare_web_save_candidate(
        &self,
        path: &Path,
        source: &str,
    ) -> anyhow::Result<String> {
        let project_safe_mode = self.project_safe_mode();
        let root = self
            .project
            .as_ref()
            .map(|project| project.root.as_path())
            .or_else(|| path.parent())
            .unwrap_or(Path::new("."));
        let mut candidate = source.to_owned();
        let token = rustpy_core::CancellationToken::new();
        for (name, options) in [
            ("prettier", &self.settings.save_actions.prettier),
            ("eslint", &self.settings.save_actions.eslint),
        ] {
            if !options.enabled
                || !super::formatter_tools::matches_masks(&options.masks, path, Some(root))
            {
                continue;
            }
            if project_safe_mode {
                anyhow::bail!("Trust the project before running {name} on save");
            }
            let command = tool_command(name, options, path, root)?;
            let output = rustpy_format::candidate::external_command_output(
                &candidate,
                command,
                rustpy_format::candidate::FormatterLimits::default(),
                name == "eslint",
                &token,
            )?;
            candidate = if name == "eslint" {
                eslint_candidate(&candidate, &output)?
            } else {
                let output = String::from_utf8(output)?;
                if !candidate.is_empty() && output.is_empty() {
                    anyhow::bail!("Prettier returned empty output");
                }
                output
            };
            candidate = rustpy_text::LineEnding::normalize_to_lf(&candidate).into_owned();
        }
        Ok(candidate)
    }
    pub(super) fn prepare_save_copyright(
        &self,
        path: &Path,
        source: &str,
    ) -> anyhow::Result<Option<rustpy_text::Edit>> {
        use rustpy_settings::copyright::{self, CopyrightProfile, Variables};
        if !self.settings.save_actions.update_copyright
            || !self.settings.copyright.enabled
            || !copyright::supports_comments(path)
        {
            return Ok(None);
        }
        let legacy = CopyrightProfile::from_legacy(&self.settings.copyright.text);
        let profile = if self.settings.copyright_profiles.is_unconfigured() {
            Some(&legacy)
        } else {
            self.settings
                .copyright_profiles
                .validate()
                .map_err(anyhow::Error::msg)?;
            self.settings
                .copyright_profiles
                .profile_for(
                    path,
                    self.project.as_ref().map(|project| project.root.as_path()),
                )
                .map_err(anyhow::Error::msg)?
        };
        let Some(profile) = profile else {
            return Ok(None);
        };
        let now = chrono::Local::now();
        let year = now.format("%Y").to_string();
        let date = now.format("%Y-%m-%d").to_string();
        let project = self
            .project
            .as_ref()
            .and_then(|project| project.root.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".into());
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let vars = Variables {
            year: &year,
            date: &date,
            project: &project,
            user: &user,
            file: &file,
        };
        let edit =
            copyright::plan_update(source, path, profile, &vars).map_err(anyhow::Error::msg)?;
        Ok(edit.map(|edit| {
            rustpy_text::Edit::replace(
                TextRange::new(
                    TextSize::new(edit.start as u32),
                    TextSize::new(edit.end as u32),
                ),
                edit.replacement,
            )
        }))
    }
    pub(super) fn save_action_settings(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Actions on Save", |ui| {
            let actions = &mut self.settings.save_actions;
            ui.horizontal(|ui| { ui.label("File masks (; separated)"); ui.text_edit_singleline(&mut actions.masks); });
            ui.checkbox(&mut actions.on_auto_save, "Run actions during automatic saves");
            ui.checkbox(&mut actions.update_copyright, "Update copyright using configured profiles");
            ui.checkbox(&mut actions.run_file_watchers, "Run enabled File Watchers after changes are saved");
            ui.checkbox(&mut actions.upload, "Upload to default deployment server when automatic upload is enabled");
            for (name, tool) in [("Prettier", &mut actions.prettier), ("ESLint fix", &mut actions.eslint)] {
                ui.group(|ui| {
                    ui.checkbox(&mut tool.enabled, format!("Run {name} on save"));
                    ui.horizontal(|ui| { ui.label("Executable (empty: project tool or PATH)"); ui.text_edit_singleline(&mut tool.executable); });
                    ui.horizontal(|ui| { ui.label("Arguments"); ui.text_edit_singleline(&mut tool.arguments); });
                    ui.horizontal(|ui| { ui.label("File masks"); ui.text_edit_singleline(&mut tool.masks); });
                });
            }
            ui.label("Reformat / Optimize imports / Rearrange / Cleanup use the code-style controls above. Black, Ruff and isort use the selected formatter's save trigger and masks. Auto-save timing is configured in Saving and Synchronization.");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, IdeApp, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.py");
        std::fs::write(&path, "#!/bin/python\n# coding: utf-8\nvalue=1\n").unwrap();
        let mut settings = Settings::default();
        settings.copyright.enabled = true;
        settings.copyright.text = "Copyright $today.year Acme".into();
        settings.save_actions.update_copyright = true;
        let mut app = IdeApp::new_welcome(settings);
        app.open_file(&path);
        (dir, app, path)
    }
    #[test]
    fn save_copyright_preserves_python_preamble_and_publishes_one_undo_unit() {
        let (_dir, mut app, path) = fixture();
        let before = app.tabs[0].state.doc.text();
        assert!(app.save_tab(0));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("#!/bin/python\n# coding: utf-8\n"));
        assert!(saved.contains("Copyright"));
        assert!(saved.ends_with("value=1\n"));
        assert_eq!(app.tabs[0].state.doc.text(), saved);
        assert!(!app.tabs[0].state.doc.is_modified());
        assert!(app.tabs[0].state.doc.undo().is_some());
        assert_eq!(app.tabs[0].state.doc.text(), before);
    }
    #[test]
    fn failed_external_stage_does_not_publish_prior_copyright_candidate_or_touch_disk() {
        let (dir, mut app, path) = fixture();
        app.safe_mode = false;
        app.settings.save_actions.prettier.enabled = true;
        app.settings.save_actions.prettier.masks = "*.py".into();
        app.settings.save_actions.prettier.executable =
            dir.path().join("missing-formatter").display().to_string();
        let before = app.tabs[0].state.doc.text();
        let version = app.tabs[0].state.doc.version();
        let history = format!("{:?}", app.tabs[0].state.doc.undo_history());
        assert!(!app.save_tab(0));
        assert_eq!(app.tabs[0].state.doc.text(), before);
        assert_eq!(app.tabs[0].state.doc.version(), version);
        assert_eq!(
            format!("{:?}", app.tabs[0].state.doc.undo_history()),
            history
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }
    #[test]
    fn masks_and_automatic_save_policy_control_actual_prepared_save_actions() {
        let (_dir, mut app, path) = fixture();
        let original = std::fs::read_to_string(&path).unwrap();
        app.settings.save_actions.on_auto_save = false;
        app.save_synchronization.automatic = true;
        assert!(app.save_tab(0));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        app.save_synchronization.automatic = false;
        app.settings.save_actions.masks = "*.js".into();
        assert!(app.save_tab(0));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        app.settings.save_actions.masks = "*.py".into();
        assert!(app.save_tab(0));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("Copyright"));
    }
    #[test]
    fn eslint_retains_unfixed_source_applies_returned_fix_and_rejects_fatal_or_multiple_results() {
        assert_eq!(
            eslint_candidate("x", br#"[{"fatalErrorCount":0,"messages":[]}]"#).unwrap(),
            "x"
        );
        assert_eq!(
            eslint_candidate(
                "x",
                br#"[{"fatalErrorCount":0,"output":"fixed","messages":[]}]"#
            )
            .unwrap(),
            "fixed"
        );
        assert!(eslint_candidate(
            "x",
            br#"[{"fatalErrorCount":1,"messages":[{"fatal":true}]}]"#
        )
        .is_err());
        assert!(eslint_candidate("x", b"[]").is_err());
        assert!(eslint_candidate("x", b"not-json").is_err());
    }
    #[test]
    fn web_tool_receives_whole_filename_and_cannot_request_its_own_source_write() {
        let mut options = WebTool {
            executable: "configured-prettier".into(),
            arguments: "--tab-width '4'".into(),
            ..Default::default()
        };
        let path = Path::new("/project with spaces/my file.js");
        let command = tool_command(
            "prettier",
            &options,
            path,
            Path::new("/project with spaces"),
        )
        .unwrap();
        assert_eq!(command.get_args().last(), Some(path.as_os_str()));
        options.arguments = "--write".into();
        assert!(tool_command("prettier", &options, path, Path::new(".")).is_err());
        options.arguments = "--fix".into();
        assert!(tool_command("eslint", &options, path, Path::new(".")).is_err());
    }
}
