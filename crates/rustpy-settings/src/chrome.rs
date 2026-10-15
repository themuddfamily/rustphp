//! Portable window chrome and toolbar preferences, independent of project state.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Element {
    Project,
    Vcs,
    Run,
    Action { id: String },
    Group { label: String, actions: Vec<String> },
    Separator,
}
impl Element {
    pub fn label(&self) -> &str {
        match self {
            Self::Project => "Project widget",
            Self::Vcs => "VCS widget",
            Self::Run => "Run widget",
            Self::Action { id } => id,
            Self::Group { label, .. } => label,
            Self::Separator => "Separator",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub new_ui: bool,
    pub native_header: bool,
    pub separate_main_menu: bool,
    pub scale: f32,
    pub title_project: bool,
    pub title_file: bool,
    pub title_full_path: bool,
    pub title_branch: bool,
    pub toolbar: Vec<Element>,
    pub hidden_status_widgets: BTreeSet<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            new_ui: true,
            native_header: true,
            separate_main_menu: true,
            scale: 1.0,
            title_project: true,
            title_file: true,
            title_full_path: true,
            title_branch: true,
            toolbar: vec![
                Element::Project,
                Element::Vcs,
                Element::Run,
                Element::Action {
                    id: "SearchEverywhere".into(),
                },
                Element::Action {
                    id: "ShowSettings".into(),
                },
            ],
            hidden_status_widgets: BTreeSet::new(),
        }
    }
}
impl Settings {
    pub fn effective_scale(&self) -> f32 {
        if self.scale.is_finite() {
            self.scale.clamp(0.5, 3.0)
        } else {
            1.0
        }
    }
    pub fn status_visible(&self, id: &str) -> bool {
        !self.hidden_status_widgets.contains(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn customized_toolbar_round_trips_order_groups_and_visibility() {
        let mut settings = Settings::default();
        settings.toolbar = vec![
            Element::Group {
                label: "Inspect".into(),
                actions: vec!["InspectCode".into(), "ReformatCode".into()],
            },
            Element::Separator,
            Element::Project,
        ];
        settings.hidden_status_widgets.insert("encoding".into());
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        assert!(!restored.status_visible("encoding"));
        assert!(restored.status_visible("new-widget"));
        assert_eq!(
            Settings {
                scale: f32::NAN,
                ..Default::default()
            }
            .effective_scale(),
            1.0
        );
    }
}
