//! The AccessKit tree of a menu bar built like the main menu.
use egui::accesskit::{HasPopup, Role, TreeUpdate};
use egui::{Pos2, Rect, Vec2};

fn run(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    file_rect: &mut Option<Rect>,
    checked: &mut bool,
) -> TreeUpdate {
    let output = ctx.run_ui(
        egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        },
        |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                super::menu_bar(ui, "Main menu", true);
                let ui = &mut crate::i18n::LocalizedUi::new(ui);
                let file = ui.menu_button("File", |ui| {
                    let save = ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S"));
                    super::menu_item(ui, &save, Some("Ctrl+S"));
                    ui.checkbox(checked, "Power Save Mode");
                    let exit = ui.add(egui::Button::new("Exit").shortcut_text(""));
                    super::menu_item(ui, &exit, Some(""));
                    ui.menu_button("Recent Projects", |ui| {
                        ui.button("demo");
                    });
                });
                *file_rect = Some(file.response.rect);
                ui.menu_button("Edit", |ui| {
                    ui.button("Undo");
                });
            });
        },
    );
    let update = output
        .platform_output
        .accesskit_update
        .clone()
        .expect("enabled AccessKit");
    output.drop_without_applying_deltas();
    update
}

fn find<'a>(update: &'a TreeUpdate, role: Role, label: &str) -> Option<&'a egui::accesskit::Node> {
    update
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == role && n.label() == Some(label))
}

fn id_of(update: &TreeUpdate, role: Role, label: &str) -> egui::accesskit::NodeId {
    update
        .nodes
        .iter()
        .find(|(_, n)| n.role() == role && n.label() == Some(label))
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("{role:?} {label:?}"))
}

fn click(at: Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        },
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        },
    ]
}

#[test]
fn main_menu_is_a_menu_bar_of_collapsed_menu_items() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut rect, mut checked) = (None, false);
    let update = run(&ctx, vec![], &mut rect, &mut checked);
    let bar = find(&update, Role::MenuBar, "Main menu").expect("menu bar");
    for label in ["File", "Edit"] {
        let item = find(&update, Role::MenuItem, label).expect("top-level menu item");
        assert_eq!(item.has_popup(), Some(HasPopup::Menu));
        assert_eq!(item.is_expanded(), Some(false));
        assert!(item.controls().is_empty());
        let id = id_of(&update, Role::MenuItem, label);
        // The items are inside the bar (possibly through layout containers).
        let mut parent_of = std::collections::HashMap::new();
        for (pid, n) in &update.nodes {
            for c in n.children() {
                parent_of.insert(*c, *pid);
            }
        }
        let bar_id = id_of(&update, Role::MenuBar, "Main menu");
        let mut at = id;
        let mut inside = false;
        while let Some(p) = parent_of.get(&at) {
            if *p == bar_id {
                inside = true;
                break;
            }
            at = *p;
        }
        assert!(inside, "{label} is not under the menu bar");
    }
    assert!(bar.orientation().is_some());
    assert!(!update
        .nodes
        .iter()
        .any(|(_, n)| n.role() == Role::Button && matches!(n.label(), Some("File" | "Edit"))));
}

#[test]
fn open_menu_is_expanded_controls_a_named_menu_of_items_with_shortcuts() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut rect, mut checked) = (None, false);
    run(&ctx, vec![], &mut rect, &mut checked);
    let at = rect.expect("File button").center();
    run(&ctx, click(at), &mut rect, &mut checked);
    let update = run(&ctx, vec![], &mut rect, &mut checked);
    let file = find(&update, Role::MenuItem, "File").expect("File");
    assert_eq!(file.is_expanded(), Some(true));
    let menu = id_of(&update, Role::Menu, "File");
    assert_eq!(file.controls(), &[menu]);
    let save = find(&update, Role::MenuItem, "Save").expect("Save item");
    assert_eq!(save.keyboard_shortcut(), Some("Ctrl+S"));
    assert!(find(&update, Role::MenuItemCheckBox, "Power Save Mode").is_some());
    // No trailing space where an empty shortcut would go.
    assert!(find(&update, Role::MenuItem, "Exit").is_some());
    assert!(!update
        .nodes
        .iter()
        .any(|(_, n)| n.role() == Role::MenuItem && n.label().is_some_and(|l| l != l.trim())));
    let recent = find(&update, Role::MenuItem, "Recent Projects").expect("submenu opener");
    assert_eq!(recent.has_popup(), Some(HasPopup::Menu));
    assert_eq!(recent.is_expanded(), Some(false));
    // Edit stays collapsed; no node is listed under two parents.
    assert_eq!(
        find(&update, Role::MenuItem, "Edit").unwrap().is_expanded(),
        Some(false)
    );
    let mut seen = std::collections::HashSet::new();
    for (_, n) in &update.nodes {
        for c in n.children() {
            assert!(seen.insert(*c), "duplicate child {c:?}");
        }
    }
}

#[test]
fn menu_buttons_outside_a_menu_bar_stay_buttons_with_a_menu_popup() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let output = ctx.run_ui(Default::default(), |ui| {
        let ui = &mut crate::i18n::LocalizedUi::new(ui);
        ui.menu_button("More…", |ui| {
            ui.button("x");
        });
        ui.button("Plain");
    });
    let update = output.platform_output.accesskit_update.clone().unwrap();
    output.drop_without_applying_deltas();
    let more = find(&update, Role::Button, "More…").expect("button opener");
    assert_eq!(more.has_popup(), Some(HasPopup::Menu));
    assert_eq!(more.is_expanded(), Some(false));
    let plain = find(&update, Role::Button, "Plain").expect("plain button");
    assert_eq!(plain.has_popup(), None);
}
