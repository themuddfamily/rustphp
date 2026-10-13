//! Accessibility (roadmap §1.6 Accessibility): names and roles for screen
//! readers (AccessKit, enabled through eframe) on widgets that egui cannot
//! describe by itself: rows and tabs drawn with the painter, and buttons that
//! show only an icon.

use egui::accesskit::Role;

/// Accessible names for icon-only widgets.
pub trait Accessible {
    /// Shows `hint` as the tooltip and makes it the widget's accessible name;
    /// a trailing `(shortcut)` becomes the keyboard shortcut instead
    /// ("Run (Shift+F10)": name "Run", shortcut "Shift+F10").
    fn icon_hint(self, hint: &str) -> Self;
}

impl Accessible for egui::Response {
    fn icon_hint(self, hint: &str) -> Self {
        let (label, shortcut) = split_hint(hint);
        self.ctx.accesskit_node_builder(self.id, |node| {
            node.set_label(label);
            if let Some(s) = shortcut {
                node.set_keyboard_shortcut(s);
            }
        });
        self.on_hover_text(hint)
    }
}

/// `"Run (Shift+F10)"` → `("Run", Some("Shift+F10"))`; a hint without a
/// trailing parenthesis is all name.
pub fn split_hint(hint: &str) -> (String, Option<String>) {
    let hint = hint.trim();
    if let Some(open) = hint.rfind(" (") {
        if let Some(inner) = hint[open + 2..].strip_suffix(')') {
            if !inner.is_empty() && !hint[..open].trim().is_empty() {
                return (hint[..open].trim().to_string(), Some(inner.to_string()));
            }
        }
    }
    (hint.to_string(), None)
}

/// A button drawn with the painter (the × that closes a tab).
pub fn button(resp: &egui::Response, label: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
}

/// A tab drawn with the painter: role Tab, selected when it is the active one.
pub fn tab(resp: &egui::Response, title: &str, selected: bool, modified: bool) {
    let label = if modified {
        format!("{title}, modified")
    } else {
        title.to_string()
    };
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &label)
    });
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_role(Role::Tab);
        node.clear_toggled();
        node.set_selected(selected);
    });
}

/// A row of a tree drawn with the painter: role TreeItem, its level (1 for
/// the root), expanded or collapsed for folders, and selected.
pub fn tree_item(
    resp: &egui::Response,
    label: &str,
    level: usize,
    expanded: Option<bool>,
    selected: bool,
) {
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
    });
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_role(Role::TreeItem);
        node.clear_toggled();
        node.set_level(level);
        node.set_selected(selected);
        match expanded {
            Some(e) => node.set_expanded(e),
            None => node.clear_expanded(),
        }
    });
}

/// The `Ui` (or widget) `id` holding tree items: role Tree, named `label`, with
/// the selected row as its active descendant, so a screen reader announces
/// the selection as it moves while the tree itself keeps the keyboard focus.
pub fn tree(ctx: &egui::Context, id: egui::Id, label: &str, active: Option<egui::Id>) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(Role::Tree);
        node.set_label(label);
        match active {
            Some(a) => node.set_active_descendant(a.accesskit_id()),
            None => node.clear_active_descendant(),
        }
    });
}

/// A stable non-focusable polite live region, linked to its actual owner.
pub fn announce(ctx: &egui::Context, owner: egui::Id, text: &str) {
    let id = owner.with("announcement");
    ctx.accesskit_node_builder(owner, |node| node.push_child(id.accesskit_id()));
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(Role::Status);
        node.set_label(text);
        node.set_live(egui::accesskit::Live::Polite);
        node.set_live_atomic();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_split_into_name_and_shortcut() {
        assert_eq!(
            split_hint("Run (Shift+F10)"),
            ("Run".to_string(), Some("Shift+F10".to_string()))
        );
        assert_eq!(
            split_hint("Hide (Shift+Escape)"),
            ("Hide".to_string(), Some("Shift+Escape".to_string()))
        );
        assert_eq!(
            split_hint("Collapse All"),
            ("Collapse All".to_string(), None)
        );
        assert_eq!(
            split_hint("Next Occurrence (F3)"),
            ("Next Occurrence".to_string(), Some("F3".to_string()))
        );
        // Parentheses that are not a trailing shortcut stay in the name.
        assert_eq!(
            split_hint("Open (in a new window) now"),
            ("Open (in a new window) now".to_string(), None)
        );
        assert_eq!(split_hint("(F3)"), ("(F3)".to_string(), None));
        assert_eq!(split_hint("Stop ()"), ("Stop ()".to_string(), None));
    }

    #[test]
    fn tree_rows_and_tabs_get_roles_and_states() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut row_id = None;
        let mut tab_id = None;
        let tree_id = egui::Id::new("test-tree");
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let resp = ui.scope_builder(
                egui::UiBuilder::new()
                    .id(tree_id)
                    .sense(egui::Sense::FOCUSABLE),
                |ui| {
                    let (_, row) =
                        ui.allocate_exact_size(egui::vec2(100.0, 20.0), egui::Sense::CLICK);
                    tree_item(&row, "pkg", 2, Some(false), true);
                    row_id = Some(row.id);
                    let (_, t) =
                        ui.allocate_exact_size(egui::vec2(100.0, 20.0), egui::Sense::click());
                    tab(&t, "main.py", true, true);
                    tab_id = Some(t.id);
                },
            );
            tree(ui.ctx(), resp.response.id, "Project", row_id);
        });
        output.textures_delta.clear();
        let update = output
            .platform_output
            .accesskit_update
            .expect("accesskit is enabled");
        let node = |id: egui::Id| {
            update
                .nodes
                .iter()
                .find(|(n, _)| *n == id.accesskit_id())
                .map(|(_, node)| node.clone())
                .expect("node")
        };
        let row = node(row_id.unwrap());
        assert_eq!(row.role(), Role::TreeItem);
        assert_eq!(row.label(), Some("pkg"));
        assert_eq!(
            (
                row.level(),
                row.is_expanded(),
                row.is_selected(),
                row.toggled()
            ),
            (Some(2), Some(false), Some(true), None)
        );
        let tree_node = node(tree_id);
        assert_eq!(tree_node.role(), Role::Tree);
        assert_eq!(tree_node.label(), Some("Project"));
        assert_eq!(
            tree_node.active_descendant(),
            Some(row_id.unwrap().accesskit_id())
        );
        let t = node(tab_id.unwrap());
        assert_eq!(
            (t.role(), t.label(), t.is_selected()),
            (Role::Tab, Some("main.py, modified"), Some(true))
        );
    }
}
