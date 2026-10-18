//! The real Settings dialog in the AccessKit tree: every combo box has a name
//! (Orca read the Appearance combos as just "combo box"), and Tab / Shift+Tab
//! stay inside the dialog instead of wandering into the main window.
use super::*;
use egui::accesskit::{NodeId, Role, TreeUpdate};

struct Fixture {
    app: IdeApp,
    ctx: egui::Context,
    _root: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.py");
    std::fs::write(&path, "value = 1\n").unwrap();
    let mut settings = Settings::default();
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().into()));
    app.open_file(&path);
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx.enable_accesskit();
    let mut f = Fixture {
        app,
        ctx,
        _root: root,
    };
    frame(&mut f, vec![]);
    f.app.dialog = Dialog::Settings;
    frame(&mut f, vec![]);
    frame(&mut f, vec![]);
    f
}

/// One frame of the main window (editor and tool windows) with the dialogs on top.
fn frame(f: &mut Fixture, events: Vec<egui::Event>) -> TreeUpdate {
    let output = f.ctx.run_ui(
        egui::RawInput {
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1300.0, 900.0))),
            ..Default::default()
        },
        |ui| {
            f.app.global_shortcuts(ui);
            egui::CentralPanel::default().show(ui, |ui| {
                f.app.editor_area(ui);
                f.app.bottom_panel(ui);
            });
            f.app.dialogs(ui.ctx());
        },
    );
    let update = output.platform_output.accesskit_update.clone().unwrap();
    output.drop_without_applying_deltas();
    update
}

fn tab(shift: bool) -> Vec<egui::Event> {
    let modifiers = if shift {
        egui::Modifiers::SHIFT
    } else {
        egui::Modifiers::NONE
    };
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

/// The name a screen reader reads for `node`: its label, or the text of the
/// nodes it is labelled by.
fn accessible_name(update: &TreeUpdate, node: &egui::accesskit::Node) -> String {
    if let Some(label) = node.label().filter(|l| !l.trim().is_empty()) {
        return label.to_string();
    }
    let by_id = |id: &NodeId| update.nodes.iter().find(|(n, _)| n == id).map(|(_, n)| n);
    node.labelled_by()
        .iter()
        .filter_map(by_id)
        .filter_map(|label| label.label().or(label.value()).map(str::to_string))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// `(name, value)` of every combo box in the tree.
fn combo_boxes(update: &TreeUpdate) -> Vec<(String, String)> {
    update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::ComboBox)
        .map(|(_, n)| {
            (
                accessible_name(update, n),
                n.value().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

#[test]
fn every_settings_combo_box_has_an_accessible_name() {
    let mut f = fixture();
    let mut unnamed = Vec::new();
    let mut seen = 0;
    for (_, pages) in TREE {
        for (title, page) in *pages {
            f.app.settings_ui.page = *page;
            f.app.dialog = Dialog::Settings;
            frame(&mut f, vec![]);
            f.app.dialog = Dialog::Settings;
            let update = frame(&mut f, vec![]);
            for (name, value) in combo_boxes(&update) {
                seen += 1;
                if name.is_empty() {
                    unnamed.push(format!("{title}: combo box showing {value:?}"));
                }
            }
        }
    }
    assert!(seen > 20, "the Settings pages show combo boxes ({seen})");
    assert!(
        unnamed.is_empty(),
        "Settings combo boxes without an accessible name:\n{}",
        unnamed.join("\n")
    );
}

#[test]
fn appearance_combo_boxes_are_named_by_their_labels() {
    let mut f = fixture();
    f.app.settings_ui.page = SettingsPage::Appearance;
    frame(&mut f, vec![]);
    let names: Vec<String> = combo_boxes(&frame(&mut f, vec![]))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert!(
        names.len() >= 2,
        "Appearance shows its combo boxes: {names:?}"
    );
    assert!(
        names.iter().all(|n| !n.is_empty()),
        "every Appearance combo box is named: {names:?}"
    );
    assert!(
        names.iter().any(|n| n.contains("Language")),
        "the UI language combo box is named after its label: {names:?}"
    );
}

/// The focused widget is on the Settings window's layer.
fn focus_in_settings(f: &Fixture) -> Option<egui::Id> {
    let settings = egui::LayerId::new(egui::Order::Middle, egui::Id::new("Settings"));
    let focused = f.ctx.memory(|m| m.focused())?;
    let layer = f.ctx.read_response(focused).map(|r| r.layer_id);
    assert_eq!(
        layer,
        Some(settings),
        "Tab moved the keyboard focus out of the modal Settings dialog"
    );
    Some(focused)
}

#[test]
fn tab_and_shift_tab_cycle_inside_the_settings_dialog() {
    let mut f = fixture();
    // Few pages in the tree, so the cycle wraps around within the test.
    f.app.settings_ui.search = "appearance".into();
    f.app.settings_ui.page = SettingsPage::Appearance;
    frame(&mut f, vec![]);
    frame(&mut f, vec![]);
    for shift in [false, true] {
        let mut order = Vec::new();
        let mut wrapped = false;
        for _ in 0..250 {
            frame(&mut f, tab(shift));
            frame(&mut f, vec![]);
            assert!(
                matches!(f.app.dialog, Dialog::Settings),
                "Tab keeps Settings open"
            );
            let Some(id) = focus_in_settings(&f) else {
                continue;
            };
            if order.first() == Some(&id) && order.len() > 3 {
                wrapped = true;
                break;
            }
            if order.last() != Some(&id) {
                order.push(id);
            }
        }
        assert!(
            wrapped,
            "{} cycles back to the first Settings control ({} visited)",
            if shift { "Shift+Tab" } else { "Tab" },
            order.len()
        );
    }
}
