//! Indexed Drupal YAML class/callback intelligence, behind CMS enable policy.
use super::*;
use rustphp_semantic::php::cms::drupal_native;
impl IdeApp {
    pub(super) fn open_drupal_native_yaml_completion(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active.filter(|i| *i < self.tabs.len()) else {
            return false;
        };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        let caret = usize::from(self.tabs[i].state.primary().head());
        if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.ends_with(".services.yml")
                || n.ends_with(".services.yaml")
                || n.ends_with(".routing.yml")
                || n.ends_with(".routing.yaml")
        }) {
            return false;
        }
        let Some(project) = self.drupal_project() else {
            return false;
        };
        let Some(context) = drupal_native::yaml_context(&project, &path, &text, caret) else {
            return false;
        };
        let db = self.php_db();
        let items: Vec<_> = drupal_native::candidates(&db, &project, &context)
            .into_iter()
            .map(|item| CompletionItem {
                label: item.label.into(),
                insert: item.insert,
                detail: item.detail,
                kind: match item.kind {
                    drupal_native::CandidateKind::Method => CompletionKind::Method,
                    drupal_native::CandidateKind::Alias | drupal_native::CandidateKind::Service => {
                        CompletionKind::Variable
                    }
                    _ => CompletionKind::Class,
                },
                caret_offset: None,
                priority: 0,
            })
            .collect();
        if items.is_empty() {
            self.completion.visible = false;
            self.completion_ui.due = None;
            return true;
        }
        let tab = &self.tabs[i];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: context.range.start(),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = false;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }
    pub(super) fn drupal_native_yaml_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active.filter(|i| *i < self.tabs.len()) else {
            return false;
        };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.ends_with(".services.yml")
                || n.ends_with(".services.yaml")
                || n.ends_with(".routing.yml")
                || n.ends_with(".routing.yaml")
        }) {
            return false;
        }
        let Some(project) = self.drupal_project() else {
            return false;
        };
        let Some(context) =
            drupal_native::yaml_context(&project, &path, &text, usize::from(offset))
        else {
            return false;
        };
        let db = self.php_db();
        if let Some(location) = drupal_native::declaration(&db, &context) {
            self.navigate_to(&location.path, location.range);
        }
        true
    }
}
