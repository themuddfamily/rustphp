//! One frozen workspace graph per explicit/profile-enabled inspection batch.
use super::*;
use rustphp_analysis::{
    inspections::{infrastructure::Policy, Problem},
    php::{project_unused as graph, project_unused_capture as capture},
};
use rustphp_core::CancellationToken;
use rustphp_project::ProjectScope;
use std::collections::BTreeMap;

/// Main-thread ownership guard. Disk and directory baselines are checked on the
/// worker; watcher epochs and editor identities close the publication window.
pub(super) struct Owner {
    scope: ProjectScope,
    documents: Vec<(PathBuf, rustphp_text::DocumentId, u64)>,
    epoch: u64,
    watcher_epoch: u64,
    watcher_session: u64,
}
impl Owner {
    pub(super) fn capture(app: &IdeApp, scope: ProjectScope) -> Self {
        Self {
            scope,
            documents: documents(app),
            epoch: app.bg.problems.source_epoch,
            watcher_epoch: app.fs_revision.load(std::sync::atomic::Ordering::Acquire),
            watcher_session: app.file_session,
        }
    }
    pub(super) fn current(&self, app: &IdeApp) -> bool {
        app.project_scope().as_ref() == Some(&self.scope)
            && app.bg.problems.source_epoch == self.epoch
            && app.file_session == self.watcher_session
            && app.fs_revision.load(std::sync::atomic::Ordering::Acquire) == self.watcher_epoch
            && documents(app) == self.documents
    }
}
fn documents(app: &IdeApp) -> Vec<(PathBuf, rustphp_text::DocumentId, u64)> {
    let mut docs: Vec<_> = app
        .tabs
        .iter()
        .filter_map(|tab| {
            Some((
                tab.state.path.clone()?,
                tab.state.doc.identity(),
                tab.state.doc.version(),
            ))
        })
        .collect();
    docs.sort_by(|a, b| a.0.cmp(&b.0));
    docs
}
pub(super) fn enabled(policy: Option<&Policy>, explicit: &str) -> bool {
    explicit == graph::ID
        || (explicit == "*"
            && policy
                .and_then(|p| p.rule(graph::ID))
                .is_some_and(|rule| rule.enabled))
}
pub(super) struct Prepared {
    captured: capture::Capture,
    overlays: BTreeMap<PathBuf, Arc<str>>,
    by_path: BTreeMap<PathBuf, Vec<Problem>>,
}
impl Prepared {
    pub(super) fn prepare(
        scope: &ProjectScope,
        open: &BTreeMap<PathBuf, String>,
        token: &CancellationToken,
    ) -> Result<Self, String> {
        let overlays: BTreeMap<_, Arc<str>> = open
            .iter()
            .map(|(p, t)| (p.clone(), Arc::from(t.as_str())))
            .collect();
        let captured =
            capture::capture(scope, overlays.clone(), token).map_err(|e| e.to_string())?;
        let analysis = graph::inspect_snapshot_detailed(&captured.snapshot, token).map_err(|reason| {
            match reason {
                graph::UnavailableReason::IncompleteAuthority => "Unused declaration analysis requires a complete inventory of PHP sources and external entry points",
                graph::UnavailableReason::InvalidSnapshot => "The project source snapshot is invalid; refresh the project and run the inspection again",
                graph::UnavailableReason::ParseErrors => "Unused declaration analysis requires all captured PHP sources to parse successfully",
                graph::UnavailableReason::Cancelled => "Unused declaration analysis cancelled",
                graph::UnavailableReason::Budget => "The project exceeds the current unused declaration analysis limits",
                graph::UnavailableReason::DynamicExposure => "Dynamic PHP execution prevents proving declarations unused in this project",
            }.to_string()
        })?;
        let mut by_path = BTreeMap::<_, Vec<_>>::new();
        for (path, problem) in analysis.problems {
            by_path.entry(path).or_default().push(problem);
        }
        Ok(Self {
            captured,
            overlays,
            by_path,
        })
    }
    pub(super) fn text(&self, path: &Path) -> Option<String> {
        self.captured.texts.get(path).map(|text| text.to_string())
    }
    pub(super) fn take(&mut self, path: &Path) -> Vec<Problem> {
        self.by_path.remove(path).unwrap_or_default()
    }
    pub(super) fn paths(&self) -> Vec<PathBuf> {
        self.captured
            .snapshot
            .files
            .iter()
            .filter(|file| file.origin == graph::Origin::Project)
            .map(|file| file.path.clone())
            .collect()
    }
    pub(super) fn validate(
        &self,
        scope: &ProjectScope,
        token: &CancellationToken,
    ) -> Result<(), String> {
        self.captured
            .validate(scope, &self.overlays, token)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_owner_rejects_watcher_changes_and_changed_scope() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let scope = app.project_scope().unwrap();
        let owner = Owner::capture(&app, scope.clone());
        assert!(owner.current(&app));
        app.bg.problems.note_source_change();
        assert!(!owner.current(&app));
        let mut different = scope;
        different.excluded.push(root.join("src"));
        assert!(!Owner::capture(&app, different).current(&app));
    }
    #[test]
    fn queued_watcher_event_invalidates_publication_before_main_thread_drain() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let app = super::super::php_run_ui::tests::app_with_project(&root);
        let owner = Owner::capture(&app, app.project_scope().unwrap());
        app.fs_revision
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        // source_epoch is unchanged: the event has not reached poll_fs_events.
        assert_eq!(app.bg.problems.source_epoch, owner.epoch);
        assert!(!owner.current(&app));
    }
    #[test]
    fn publication_owner_rejects_new_unsaved_editor() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("entry.php");
        std::fs::write(&path, "<?php function kept() {} kept();").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let owner = Owner::capture(&app, app.project_scope().unwrap());
        app.open_file(&path);
        assert!(!owner.current(&app));
    }
    #[test]
    fn batch_keeps_cross_file_callers_and_handles_blade_as_external_input() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        std::fs::create_dir(root.join(".rustphp")).unwrap();
        std::fs::write(
            root.join(".rustphp/unused-code.json"),
            r#"{
            "version":1,"closed_world":true,"entries":[],"externally_exposed":[],
            "external_exposure":{"reviewed":true,"files":{}}
        }"#,
        )
        .unwrap();
        let declarations = root.join("declarations.php");
        std::fs::write(
            &declarations,
            "<?php function liveFromAnotherFile() {} function unusedForBatch() {}",
        )
        .unwrap();
        std::fs::write(root.join("entry.php"), "<?php liveFromAnotherFile();").unwrap();
        std::fs::write(root.join("page.blade.php"), "<p>Static template</p>").unwrap();
        std::fs::write(root.join("quiet.phtml"), "<?php $value = 1;").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        for boundary in [Some(declarations.clone()), None] {
            let expected_files = if boundary.is_some() { 1 } else { 3 };
            app.run_selected_inspection_for(graph::ID.into(), boundary);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while app.bg.problems.job.is_some() {
                app.poll_project_problems();
                assert!(
                    std::time::Instant::now() < deadline,
                    "unused batch did not finish"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(app.bg.problems.summary.is_some(), "{:?}", app.status);
            assert_eq!(app.bg.problems.summary.as_ref().unwrap().0, expected_files);
            let rows: Vec<_> = app
                .bg
                .problems
                .results
                .iter()
                .flat_map(|(path, rows)| {
                    rows.iter()
                        .map(move |(_, _, diagnostic)| (path, diagnostic))
                })
                .collect();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].0, &declarations);
            assert_eq!(rows[0].1.code.as_str(), graph::ID);
            assert!(rows[0].1.message.contains("unusedForBatch"));
        }
    }
    #[test]
    fn graph_is_not_enabled_by_an_unrelated_explicit_inspection() {
        assert!(!enabled(None, "*"));
        assert!(!enabled(None, "PhpUnusedLocalVariableInspection"));
        assert!(enabled(None, graph::ID));
    }
}
