//! Keyboard navigation of a menu bar built like the main menu.
use egui::{Event, Id, Key, Modifiers, Pos2, Rect, Vec2};

#[derive(Default)]
struct Ids {
    file: Option<Id>,
    file_rect: Option<Rect>,
    edit: Option<Id>,
    save: Option<Id>,
    power: Option<Id>,
    recent: Option<Id>,
    demo: Option<Id>,
    other: Option<Id>,
    exit: Option<Id>,
    undo: Option<Id>,
    behind: Option<Id>,
}

struct Harness {
    ctx: egui::Context,
    power: bool,
    saved: usize,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut h = Self {
            ctx,
            power: false,
            saved: 0,
        };
        h.frame(vec![]);
        h
    }

    fn frame(&mut self, events: Vec<Event>) -> (Ids, egui::accesskit::NodeId) {
        let mut ids = Ids::default();
        let (power, saved) = (&mut self.power, &mut self.saved);
        let output = self.ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0))),
                ..Default::default()
            },
            |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    crate::a11y::menu_bar(ui, "Main menu", true);
                    let ui = &mut crate::i18n::LocalizedUi::new(ui);
                    let file = ui.menu_button("File", |ui| {
                        let save = ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S"));
                        crate::a11y::menu_item(ui, &save, Some("Ctrl+S"));
                        if save.clicked() {
                            *saved += 1;
                            ui.close();
                        }
                        ids.save = Some(save.id);
                        ids.power = Some(ui.checkbox(power, "Power Save Mode").id);
                        let recent = ui.menu_button("Recent Projects", |ui| {
                            ids.demo = Some(ui.button("demo").id);
                            ids.other = Some(ui.button("other").id);
                        });
                        ids.recent = Some(recent.response.id);
                        ids.exit = Some(ui.button("Exit").id);
                    });
                    ids.file = Some(file.response.id);
                    ids.file_rect = Some(file.response.rect);
                    let edit = ui.menu_button("Edit", |ui| {
                        ids.undo = Some(ui.button("Undo").id);
                        ui.button("Redo");
                    });
                    ids.edit = Some(edit.response.id);
                });
                // Something focusable behind the menus, like the editor.
                ids.behind = Some(ui.button("behind").id);
            },
        );
        let focus = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("AccessKit on")
            .focus;
        output.drop_without_applying_deltas();
        (ids, focus)
    }

    /// A key press and the repaint it requests (focus moves apply on the next pass).
    fn key(&mut self, key: Key, modifiers: Modifiers) -> (Ids, egui::accesskit::NodeId) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frame(vec![])
    }

    fn press(&mut self, key: Key) -> (Ids, egui::accesskit::NodeId) {
        self.key(key, Modifiers::NONE)
    }

    fn focused(&self) -> Option<Id> {
        self.ctx.memory(|m| m.focused())
    }
}

fn assert_focus(h: &Harness, state: &(Ids, egui::accesskit::NodeId), id: Option<Id>, what: &str) {
    let id = id.unwrap_or_else(|| panic!("{what} not shown"));
    assert_eq!(h.focused(), Some(id), "egui focus on {what}");
    assert_eq!(state.1, id.accesskit_id(), "AccessKit focus on {what}");
}

#[test]
fn f10_opens_the_first_menu_on_its_first_entry_and_arrows_wrap() {
    let mut h = Harness::new();
    let s = h.press(Key::F10);
    assert_focus(&h, &s, s.0.save, "Save");
    let s = h.press(Key::ArrowDown);
    assert_focus(&h, &s, s.0.power, "Power Save Mode");
    let s = h.press(Key::ArrowDown);
    assert_focus(&h, &s, s.0.recent, "Recent Projects");
    let s = h.press(Key::ArrowDown);
    assert_focus(&h, &s, s.0.exit, "Exit");
    let s = h.press(Key::ArrowDown);
    assert_focus(&h, &s, s.0.save, "Save (wrapped)");
    let s = h.press(Key::ArrowUp);
    assert_focus(&h, &s, s.0.exit, "Exit (wrapped back)");
    let s = h.press(Key::Home);
    assert_focus(&h, &s, s.0.save, "Save (Home)");
    let s = h.press(Key::End);
    assert_focus(&h, &s, s.0.exit, "Exit (End)");
    let s = h.press(Key::Tab);
    assert_focus(&h, &s, s.0.save, "Save (Tab)");
    let s = h.key(Key::Tab, Modifiers::SHIFT);
    assert_focus(&h, &s, s.0.exit, "Exit (Shift+Tab)");
    assert!(!h.power, "navigation never toggles entries");
}

#[test]
fn right_enters_a_submenu_left_and_escape_close_only_the_innermost_menu() {
    let mut h = Harness::new();
    h.press(Key::F10);
    h.press(Key::ArrowDown);
    h.press(Key::ArrowDown);
    h.press(Key::ArrowRight);
    let s = h.frame(vec![]);
    assert_focus(&h, &s, s.0.demo, "first submenu entry");
    let s = h.press(Key::ArrowDown);
    assert_focus(&h, &s, s.0.other, "second submenu entry");
    let s = h.press(Key::ArrowLeft);
    assert_focus(&h, &s, s.0.recent, "submenu opener after Left");
    let s = h.frame(vec![]);
    assert!(s.0.demo.is_none(), "Left closed the submenu");
    assert!(s.0.save.is_some(), "File stays open");
    // Enter on a submenu opener also moves into the submenu.
    h.press(Key::Enter);
    let s = h.frame(vec![]);
    assert_focus(&h, &s, s.0.demo, "submenu entry after Enter");
    let s = h.press(Key::Escape);
    assert_focus(&h, &s, s.0.recent, "submenu opener after Escape");
    let s = h.frame(vec![]);
    assert!(
        s.0.demo.is_none() && s.0.save.is_some(),
        "only the submenu closed"
    );
    let s = h.press(Key::Escape);
    assert_focus(&h, &s, s.0.file, "File after the second Escape");
    let s = h.frame(vec![]);
    assert!(s.0.save.is_none(), "File menu closed");
    assert_eq!(h.saved, 0);
}

#[test]
fn left_and_right_move_between_top_level_menus() {
    let mut h = Harness::new();
    h.press(Key::F10);
    let s = h.press(Key::ArrowRight);
    let s = if s.0.undo.is_some() && h.focused() == s.0.undo {
        s
    } else {
        h.frame(vec![])
    };
    assert_focus(&h, &s, s.0.undo, "first Edit entry");
    assert!(s.0.save.is_none(), "File closed when Edit opened");
    let s = h.press(Key::ArrowLeft);
    let s = if h.focused() == s.0.save && s.0.save.is_some() {
        s
    } else {
        h.frame(vec![])
    };
    assert_focus(&h, &s, s.0.save, "Save after moving back to File");
    // Wraps from the first menu to the last.
    let s = h.press(Key::ArrowLeft);
    let s = if h.focused() == s.0.undo && s.0.undo.is_some() {
        s
    } else {
        h.frame(vec![])
    };
    assert_focus(&h, &s, s.0.undo, "Edit after wrapping left");
}

#[test]
fn enter_activates_and_an_accessibility_click_opens_with_focus_inside() {
    let mut h = Harness::new();
    let file = h.frame(vec![]).0.file.unwrap();
    let s = h.frame(vec![Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: file.accesskit_id(),
            data: None,
        },
    )]);
    let s = if s.0.save.is_some() && h.focused() == s.0.save {
        s
    } else {
        h.frame(vec![])
    };
    let s = if s.0.save.is_some() && h.focused() == s.0.save {
        s
    } else {
        h.frame(vec![])
    };
    assert_focus(&h, &s, s.0.save, "Save after an AT click on File");
    h.press(Key::Enter);
    assert_eq!(h.saved, 1, "Enter activated Save");
    let s = h.frame(vec![]);
    assert!(s.0.save.is_none(), "activating closed the menu");
}

#[test]
fn a_pointer_opened_menu_leaves_the_focus_alone() {
    let mut h = Harness::new();
    let at = h.frame(vec![]).0.file_rect.unwrap().center();
    h.frame(vec![
        Event::PointerMoved(at),
        Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    let s = h.frame(vec![]);
    assert!(s.0.save.is_some(), "menu open");
    let entries = [s.0.save, s.0.power, s.0.recent, s.0.exit];
    assert!(
        !entries.contains(&h.focused()),
        "focus not moved into the menu"
    );
}

fn focus_behind(h: &mut Harness) -> Id {
    let behind = h.frame(vec![]).0.behind.unwrap();
    h.ctx.memory_mut(|m| m.request_focus(behind));
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.focused(), Some(behind));
    behind
}

#[test]
fn escape_from_the_menu_bar_returns_the_focus_to_where_it_was() {
    let mut h = Harness::new();
    let behind = focus_behind(&mut h);
    let s = h.press(Key::F10);
    assert_focus(&h, &s, s.0.save, "Save");
    h.press(Key::ArrowDown);
    let s = h.press(Key::Escape);
    assert_focus(&h, &s, s.0.file, "File after closing its menu");
    let s = h.press(Key::Escape);
    assert_focus(&h, &s, Some(behind), "the widget focused before the menu");
}

#[test]
fn activating_an_entry_returns_the_focus_to_where_it_was() {
    let mut h = Harness::new();
    let behind = focus_behind(&mut h);
    h.press(Key::F10);
    h.press(Key::Enter);
    assert_eq!(h.saved, 1, "Enter activated Save");
    let s = h.frame(vec![]);
    let s = if h.focused() == Some(behind) {
        s
    } else {
        h.frame(vec![])
    };
    assert!(s.0.save.is_none(), "menu closed");
    assert_focus(&h, &s, Some(behind), "the widget focused before the menu");
}
