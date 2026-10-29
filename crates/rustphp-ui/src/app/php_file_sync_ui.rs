//! Route eligible explorer PHP file renames through the shared checked preview.
use super::*;
use std::collections::BTreeMap;

impl IdeApp {
    /// True means handled (preview or explicit refusal), false is a plain rename.
    pub(super) fn php_file_rename_preview(&mut self, path: &Path, target: &Path) -> bool {
        if path.extension().is_none_or(|e| e != "php")
            || target.extension().is_none_or(|e| e != "php")
            || path.is_dir()
        {
            return false;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return false;
        };
        let unsaved = self
            .tabs
            .iter()
            .any(|tab| tab.state.path.as_deref() == Some(path) && tab.state.doc.is_modified());
        let Some(model) = self.php_project_model() else {
            self.set_status("Cannot inspect the PHP project for filename/class synchronization");
            return true;
        };
        let ws = model.ws();
        // Retain exact semantic inputs, including unchanged usage files: typing,
        // disk writes and new destination files invalidate the shared preview.
        let mut inputs: BTreeMap<PathBuf, Option<String>> = ws
            .files
            .iter()
            .map(|p| (p.clone(), ws.db.text(p).map(|text| text.to_string())))
            .collect();
        inputs.insert(target.to_path_buf(), None);
        match rustphp_refactor::php::other::rename_file_with_class(
            &ws, &root, path, target, unsaved,
        ) {
            Ok(Some(plan)) => {
                self.preview_file_ops_with_inputs(plan.ops, &plan.title, &inputs);
                true
            }
            Ok(None) => false,
            Err(error) => {
                self.set_status(format!("Cannot rename: {error}"));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(root: &Path) -> IdeApp {
        let mut app = IdeApp::new(Settings::default(), None);
        app.project = Some(Project {
            tree: ProjectTree::new(root.to_path_buf()),
            #[cfg(feature = "python")]
            analysis: Arc::new(Analysis::for_project(root)),
            root: root.to_path_buf(),
            run_configs: RunConfigStore::default(),
            interpreters: vec![],
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        app
    }

    #[test]
    fn explorer_filename_input_opens_preview_and_never_publishes_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Before.php");
        let target = dir.path().join("After.php");
        std::fs::write(&file, "<?php class Before {}").unwrap();
        let mut app = app(dir.path());
        assert!(app.php_file_rename_preview(&file, &target));
        assert!(matches!(app.dialog, Dialog::RefactoringPreview(_)));
        assert!(file.exists() && !target.exists());
        assert!(!app.php_file_rename_preview(&file, &dir.path().join("After.txt")));
        assert!(app.php_file_rename_preview(&file, &dir.path().join("bad-name.php")));
    }

    #[test]
    fn mismatch_keeps_plain_rename_and_modified_matching_editor_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mismatch = dir.path().join("Mismatch.php");
        let file = dir.path().join("Before.php");
        std::fs::write(&mismatch, "<?php class Different {}").unwrap();
        std::fs::write(&file, "<?php class Before {}").unwrap();
        let mut app = app(dir.path());
        assert!(!app.php_file_rename_preview(&mismatch, &dir.path().join("Other.php")));
        let mut editor = EditorState::from_text("<?php class Before {}", Language::Php);
        editor.path = Some(file.clone());
        app.push_tab(editor);
        app.tabs.last_mut().unwrap().state.apply_text_edits(
            vec![(TextRange::empty(TextSize::from(6)), "/* changed */ ".into())],
            "Typing",
        );
        assert!(app.php_file_rename_preview(&file, &dir.path().join("After.php")));
        assert!(!matches!(app.dialog, Dialog::RefactoringPreview(_)));
        assert!(file.exists());
    }

    #[test]
    fn retained_filename_plan_inputs_refuse_later_disk_changes_and_destination_creation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Before.php");
        let target = dir.path().join("After.php");
        let code = "<?php class Before {}";
        std::fs::write(&file, code).unwrap();
        let mut app = app(dir.path());
        let model = app.php_project_model().unwrap();
        let ws = model.ws();
        let plan = rustphp_refactor::php::other::rename_file_with_class(
            &ws,
            dir.path(),
            &file,
            &target,
            false,
        )
        .unwrap()
        .unwrap();
        let inputs = BTreeMap::from([
            (file.clone(), Some(code.to_string())),
            (target.clone(), None),
        ]);
        std::fs::write(&file, "<?php class Before { public $changed; }").unwrap();
        assert!(!app
            .apply_file_ops_atomically_with_inputs(plan.ops.clone(), &plan.title, &inputs)
            .is_empty());
        assert!(!target.exists());
        std::fs::write(&file, code).unwrap();
        std::fs::write(&target, "keep destination").unwrap();
        assert!(!app
            .apply_file_ops_atomically_with_inputs(plan.ops, &plan.title, &inputs)
            .is_empty());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "keep destination"
        );
    }
    #[test]
    fn filename_class_and_usage_changes_share_one_filesystem_undo() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Before.php");
        let target = dir.path().join("After.php");
        let usage = dir.path().join("usage.php");
        let code = "<?php class Before {}";
        let uses = "<?php new Before();";
        std::fs::write(&file, code).unwrap();
        std::fs::write(&usage, uses).unwrap();
        let mut app = app(dir.path());
        app.settings.refactoring.confirm_undo = false;
        let model = app.php_project_model().unwrap();
        let ws = model.ws();
        let plan = rustphp_refactor::php::other::rename_file_with_class(
            &ws,
            dir.path(),
            &file,
            &target,
            false,
        )
        .unwrap()
        .unwrap();
        let inputs = BTreeMap::from([
            (file.clone(), Some(code.into())),
            (usage.clone(), Some(uses.into())),
            (target.clone(), None),
        ]);
        assert!(app
            .apply_file_ops_atomically_with_inputs(plan.ops, &plan.title, &inputs)
            .is_empty());
        assert!(!file.exists());
        assert!(std::fs::read_to_string(&target)
            .unwrap()
            .contains("class After"));
        assert!(std::fs::read_to_string(&usage)
            .unwrap()
            .contains("new After"));
        assert!(app.request_workspace_refactoring_undo());
        assert!(file.exists() && !target.exists());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), code);
        assert_eq!(std::fs::read_to_string(&usage).unwrap(), uses);
    }
}
