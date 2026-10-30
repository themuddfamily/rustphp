//! Mapped PHP/Blade Rename snapshots. The dialog and preview retain original
//! host baselines; projected offsets never enter FileOps or in-place sessions.
use super::*;
use rustphp_refactor::php::blade::{CheckedRename, Workspace};
impl IdeApp {
    pub(in crate::app) fn php_projected_workspace(
        &mut self,
        model: &PhpProjectModel,
    ) -> Result<Workspace, String> {
        let root = self.project.as_ref().map(|project| project.root.clone());
        let editable = |path: &Path| {
            !path.components().any(|part| {
                matches!(
                    part.as_os_str().to_str(),
                    Some("vendor" | "node_modules" | ".git")
                )
            })
        };
        let files: Vec<_> = model
            .files
            .iter()
            .filter(|path| editable(path))
            .cloned()
            .collect();
        let overlays: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| matches!(tab.state.language, Language::Php | Language::Blade))
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                (editable(path)
                    && (files.contains(path)
                        || root.as_ref().is_some_and(|root| path.starts_with(root))))
                .then(|| (path.clone(), tab.state.doc.text()))
            })
            .collect();
        let ws = PhpWorkspace {
            db: &model.db,
            files: &files,
            roots: &model.roots,
        };
        let root = self.project_root();
        let (settings, baseline) =
            rustphp_project::php::blade::BladeSettings::read_with_baseline(&root)?;
        let mut captured = Workspace::capture_with_directives(
            &ws,
            &overlays,
            self.php_framework_extensions(),
            &settings.custom_directives,
            None,
        )?;
        let config = rustphp_project::php::blade::BladeSettings::path(&root);
        captured.inputs.insert(config, baseline);
        Ok(captured)
    }
    pub(in crate::app) fn php_mapped_rename_action(&mut self) -> bool {
        let Some(index) = self.active.filter(|i| {
            matches!(
                self.tabs[*i].state.language,
                Language::Php | Language::Blade
            )
        }) else {
            return false;
        };
        let Some(path) = self.tabs[index].state.path.clone() else {
            self.set_status("Save the file before refactoring");
            return true;
        };
        let mut offset = self.tabs[index].state.primary().head();
        let mut selection = self.tabs[index].state.primary().range();
        let previous = if self.inplace_rename_in(index) {
            self.inplace_rename
                .take()
                .map(|mut session| session.revert(&mut self.tabs[index].state))
        } else {
            None
        };
        if previous.is_some() {
            offset =
                TextSize::new(u32::from(self.tabs[index].state.primary().head()).saturating_sub(1));
            selection = TextRange::empty(offset);
        }
        let Some(model) = self.php_project_model() else {
            self.set_status("Open a project to refactor PHP code");
            return true;
        };
        let view = match self.php_projected_workspace(&model) {
            Ok(view) => view,
            Err(error) => {
                self.set_status(error);
                return true;
            }
        };
        let target = match view.target(&path, offset) {
            Ok(target) => target,
            Err(error) => {
                self.set_status(error);
                return true;
            }
        };
        if previous.is_none()
            && self.tabs[index].state.language == Language::Php
            && self.settings.refactoring.rename_in_place
            && self.settings.refactoring.rename_variables_in_place
            && matches!(
                &target.symbol,
                php_refactor::occurrences::Symbol::Variable { param_of: None, .. }
            )
        {
            let text = self.tabs[index].state.doc.text();
            let ranges = view
                .occurrences(&path, offset, Default::default())
                .map(|(_, found)| {
                    found
                        .into_iter()
                        .filter(|o| o.path == path)
                        .map(|o| {
                            TextRange::new(
                                o.range.start()
                                    + TextSize::from(u32::from(text[o.range].starts_with('$'))),
                                o.range.end(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let old = target.old_name.trim_start_matches('$').to_string();
            self.start_inplace_rename(
                index,
                ranges,
                offset,
                inplace_rename::InplaceKind::Rename,
                inplace_rename::RenameCheck::identifier_only(&old),
            );
            return true;
        }
        let name = previous
            .filter(|name| !name.trim().is_empty())
            .map(|name| format!("${}", name.trim_start_matches('$')))
            .unwrap_or_else(|| target.old_name.clone());
        self.dialog = Dialog::PhpRefactor(Box::new(PhpRefactorState {
            kind: PhpRefactorKind::Rename(Box::new(target)),
            path,
            offset,
            selection,
            name,
            params: String::new(),
            signature_rows: None,
            return_type: String::new(),
            options: RenameOptions::default(),
            replace_all: true,
            flag: false,
            error: None,
            focused: false,
            rename_inputs: Some(view.inputs),
        }));
        true
    }
    pub(super) fn php_mapped_rename_plan(
        &mut self,
        st: &PhpRefactorState,
    ) -> Result<CheckedRename, String> {
        let model = self.php_project_model().ok_or("No project")?;
        let view = self.php_projected_workspace(&model)?;
        if st
            .rename_inputs
            .as_ref()
            .is_some_and(|inputs| *inputs != view.inputs)
        {
            return Err(
                "PHP/Blade source changed since Rename opened; reopen Rename before applying"
                    .into(),
            );
        }
        if let PhpRefactorKind::Rename(expected) = &st.kind {
            let current = view.target(&st.path, st.offset)?;
            if current.symbol != expected.symbol || current.old_name != expected.old_name {
                return Err("The PHP/Blade rename target changed; reopen Rename".into());
            }
        }
        view.rename(&st.path, st.offset, &st.name, st.options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (IdeApp, tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let php = dir.path().join("User.php");
        let blade = dir.path().join("view.blade.php");
        std::fs::write(
            &php,
            "<?php namespace App;class User{public function greet():string{return '';}}",
        )
        .unwrap();
        std::fs::write(
            &blade,
            "<h1>greet</h1>\n@php $user=new \\App\\User; @endphp\n{{ $user->greet() }}",
        )
        .unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&php);
        app.open_file(&blade);
        (app, dir, php, blade)
    }
    fn caret(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }
    #[test]
    fn php_origin_rename_captures_host_baselines_and_rejects_changed_blade_before_apply() {
        let (mut app, _dir, php, blade) = fixture();
        app.open_file(&php);
        let text = app.tabs[app.active.unwrap()].state.doc.text();
        caret(&mut app, text.find("greet").unwrap() + 1);
        assert!(app.php_refactor_action(Action::Rename));
        let Dialog::PhpRefactor(mut state) = std::mem::replace(&mut app.dialog, Dialog::None)
        else {
            panic!("rename dialog")
        };
        state.name = "welcome".into();
        let (plan, inputs) = app.php_plan_checked(&state).unwrap();
        let original = std::fs::read_to_string(&blade).unwrap();
        assert_eq!(inputs[&blade].as_deref(), Some(original.as_str()));
        assert!(plan
            .edits_for(&blade)
            .iter()
            .all(|(range, _)| &original[*range] == "greet"));
        app.open_file(&blade);
        let i = app.active.unwrap();
        app.tabs[i].state.apply_text_edits(
            vec![(TextRange::empty(TextSize::new(0)), "changed ".into())],
            "edit",
        );
        assert!(app.php_plan_checked(&state).is_err());
        let errors = app.apply_file_ops_atomically_with_inputs(plan.ops, "Rename", &inputs);
        assert!(!errors.is_empty());
        assert!(std::fs::read_to_string(&php).unwrap().contains("greet"));
    }
    #[test]
    fn usages_from_php_and_blade_show_original_lines_and_preserve_host_targets() {
        let (mut app, _dir, php, blade) = fixture();
        app.open_file(&php);
        let text = app.tabs[app.active.unwrap()].state.doc.text();
        caret(&mut app, text.find("greet").unwrap() + 1);
        assert!(app.php_native_find_usages());
        assert!(app.usages.iter().any(|usage| usage.path == blade
            && usage.line_text == "{{ $user->greet() }}"
            && usage.line == 2));
        assert!(!app
            .usages
            .iter()
            .any(|usage| usage.path == blade && usage.line == 0));
        app.open_file(&blade);
        let text = app.tabs[app.active.unwrap()].state.doc.text();
        let offset = text.find("->greet").unwrap() + 3;
        caret(&mut app, offset);
        assert!(app.php_native_find_usages());
        assert_eq!(
            app.usage_ui.target.as_ref().unwrap().offset,
            TextSize::new(offset as u32)
        );
        assert!(app.php_refactor_action(Action::Rename));
        assert!(matches!(app.dialog, Dialog::PhpRefactor(_)));
        assert!(app.inplace_rename.is_none());
    }
}

#[cfg(test)]
mod service_binding_guard_tests {
    use super::*;
    #[test]
    fn binding_name_rename_rejects_stale_host_before_checked_apply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("view.blade.php");
        let host = "@inject('user','App\\User') {{ $user }}";
        std::fs::write(&path, host).unwrap();
        std::fs::write(
            dir.path().join("User.php"),
            "<?php namespace App;class User{}",
        )
        .unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(
                (host.find("user'").unwrap() + 1) as u32,
            ))]);
        assert!(app.php_refactor_action(Action::Rename));
        let Dialog::PhpRefactor(mut state) = std::mem::replace(&mut app.dialog, Dialog::None)
        else {
            panic!("binding dialog")
        };
        state.name = "account".into();
        let (plan, inputs) = app.php_plan_checked(&state).unwrap();
        assert_eq!(inputs[&path].as_deref(), Some(host));
        app.tabs[i].state.apply_text_edits(
            vec![(
                TextRange::empty(TextSize::new(host.len() as u32)),
                " stale".into(),
            )],
            "edit",
        );
        assert!(app.php_plan_checked(&state).is_err());
        assert!(!app
            .apply_file_ops_atomically_with_inputs(plan.ops, "Rename", &inputs)
            .is_empty());
        assert!(app.tabs[i].state.doc.text().contains("@inject('user'"));
    }
}
