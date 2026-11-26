//! Keyboard navigation inside menus, following desktop conventions.
//!
//! egui opens menus from the keyboard (Enter/Space on a focused opener, an
//! AccessKit click, the Alt+letter mnemonics) but leaves the focus where it
//! was, so arrow keys moved the editor caret behind an open menu. Every menu
//! opener and entry of the IDE goes through [`crate::a11y`], which records them
//! here; this module then:
//!
//! - moves the focus to the first entry when a menu opens from the keyboard,
//!   an assistive technology or F10 (pointer-opened menus keep the focus);
//! - Up/Down (and Tab/Shift+Tab) move between entries, wrapping; Home/End go
//!   to the first/last entry;
//! - Right opens a focused submenu (focus on its first entry), otherwise moves
//!   to the next top-level menu; Left closes a submenu back to its opener,
//!   otherwise moves to the previous top-level menu;
//! - Enter/Space activate the entry (egui's click), and on a submenu opener
//!   also move into the submenu;
//! - Escape closes only the innermost menu and focuses its opener.
//!
//! AccessKit focus follows egui's focus, so screen readers announce each entry.
//! Entries are recorded per pass; navigation uses the previous pass where the
//! current one is not complete yet (top-level order, Escape).
use egui::containers::menu::{find_menu_root, MenuState, SubMenu};
use egui::{Context, FocusDirection, Id, Key, Modifiers, Popup};
use std::collections::HashMap;

/// One open menu (a popup), keyed by its menu root id.
#[derive(Clone, Debug, Default)]
struct Menu {
    /// The entry that opened it.
    opener: Option<Id>,
    /// The menu holding the opener; `None` for a top-level menu.
    parent: Option<Id>,
    /// The popup id of a top-level menu.
    popup: Option<Id>,
    /// Focusable entries in order.
    entries: Vec<Id>,
    /// Entries that open a submenu, with that submenu's id in egui's menu state.
    submenus: Vec<(Id, Id)>,
}

#[derive(Clone, Debug, Default)]
struct Pass {
    menus: HashMap<Id, Menu>,
    /// Top-level openers of the menu bar with their popup ids, in order.
    bar: Vec<(Id, Id)>,
    /// The focus seen while menus were drawn.
    focus: Option<Id>,
}

#[derive(Clone, Debug, Default)]
struct Nav {
    pass: u64,
    prev: Pass,
    cur: Pass,
    /// Move the focus into the menu of this opener once it is shown.
    focus_into: Option<Id>,
    /// The last focus outside the menus (the editor), restored when the
    /// keyboard leaves the menus.
    outside: Option<Id>,
    /// Whether the last recorded focus was in a menu or on a bar opener.
    menu_focus: bool,
    /// Entries and bar openers of the pass before `prev` (a closed menu's
    /// entry can keep the focus for one pass after it closed).
    older: Vec<Id>,
}

fn nav_id() -> Id {
    Id::new("rustphp-menu-keyboard")
}

fn with_nav<R>(ctx: &Context, f: impl FnOnce(&mut Nav) -> R) -> R {
    let pass = ctx.cumulative_pass_nr();
    let mut nav: Nav = ctx.data_mut(|d| d.get_temp(nav_id())).unwrap_or_default();
    if nav.pass != pass {
        nav.prev = std::mem::take(&mut nav.cur);
        nav.pass = pass;
        let in_menu = nav
            .prev
            .focus
            .is_some_and(|f| nav.prev.menus.values().any(|m| m.entries.contains(&f)));
        if in_menu {
            // egui would move the focus out of the menu while widgets
            // register (Tab) or at the end of the pass (arrows); the entries
            // handle these keys themselves.
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        }
        let known: Vec<Id> = nav
            .prev
            .menus
            .values()
            .flat_map(|m| m.entries.iter().copied())
            .chain(nav.prev.bar.iter().map(|(o, _)| *o))
            .collect();
        if let Some(f) = nav.prev.focus {
            if known.contains(&f) || nav.older.contains(&f) {
                nav.menu_focus = true;
            } else {
                nav.menu_focus = false;
                nav.outside = Some(f);
            }
        }
        if !escape(ctx, &mut nav) {
            restore_after_close(ctx, &mut nav);
        }
        nav.older = known;
    }
    let r = f(&mut nav);
    ctx.data_mut(|d| d.insert_temp(nav_id(), nav));
    r
}

/// Focuses `id`; the move shows on the next pass, so one is requested.
fn focus(ctx: &Context, id: Id) {
    ctx.memory_mut(|m| {
        m.request_focus(id);
        m.move_focus(FocusDirection::None);
    });
    ctx.request_repaint();
}

/// When the keyboard was in the menus and nothing has the focus any more (an
/// entry was activated and its menu closed), the focus returns to where it
/// was before the menus ([`Nav::outside`]).
fn restore_after_close(ctx: &Context, nav: &mut Nav) {
    if nav.menu_focus && ctx.memory(|m| m.focused()).is_none() {
        if let Some(outside) = nav.outside {
            focus(ctx, outside);
        }
        nav.menu_focus = false;
    }
}

/// Escape at the start of a pass, before any popup sees it: closes only the
/// innermost menu that held the focus and focuses its opener; on a menu bar
/// opener (all menus closed) it returns the focus to where it was before the
/// menus. Returns whether it handled the key.
fn escape(ctx: &Context, nav: &mut Nav) -> bool {
    let Some(focused) = nav.prev.focus else {
        return false;
    };
    let menu = nav
        .prev
        .menus
        .values()
        .find(|m| m.entries.contains(&focused))
        .cloned();
    let Some(menu) = menu else {
        let on_bar = nav.prev.bar.iter().any(|(o, _)| *o == focused);
        if on_bar && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(outside) = nav.outside {
                focus(ctx, outside);
            }
            nav.menu_focus = false;
            return true;
        }
        return false;
    };
    if !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return false;
    }
    match menu.parent {
        Some(parent) => MenuState::from_id(ctx, parent, |s| s.open_item = None),
        None => {
            if let Some(popup) = menu.popup {
                Popup::close_id(ctx, popup);
            }
        }
    }
    if let Some(opener) = menu.opener {
        focus(ctx, opener);
    }
    nav.focus_into = None;
    true
}

/// Starts a pass for the menu bar `ui`; F10 opens its first menu with the
/// focus on the first entry when `f10` (the key is not bound otherwise).
pub(crate) fn bar(ui: &egui::Ui, f10: bool) {
    let ctx = ui.ctx();
    with_nav(ctx, |nav| {
        if f10 && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F10)) {
            if let Some((opener, popup)) = nav.prev.bar.first().copied() {
                Popup::open_id(ctx, popup);
                focus(ctx, opener);
                nav.focus_into = Some(opener);
            }
        }
    });
}

/// The menu root of `ui` when it is inside a menu.
pub(crate) fn menu_of(ui: &egui::Ui) -> Option<Id> {
    egui::menu::is_in_menu(ui).then(|| find_menu_root(ui).id)
}

/// Records a focusable entry (`resp`) of the menu `ui` is in.
pub(crate) fn entry(ui: &egui::Ui, resp: &egui::Response) {
    let Some(menu) = menu_of(ui) else {
        return;
    };
    if !resp.enabled() {
        return;
    }
    with_nav(ui.ctx(), |nav| {
        let entries = &mut nav.cur.menus.entry(menu).or_default().entries;
        if !entries.contains(&resp.id) {
            entries.push(resp.id);
        }
    });
}

/// A menu's content `Ui`, at the start of its content: returns its menu root.
pub(crate) fn content(ui: &egui::Ui) -> Id {
    let root = find_menu_root(ui).id;
    with_nav(ui.ctx(), |nav| {
        nav.cur.menus.entry(root).or_default();
    });
    root
}

/// After a menu opener was shown: `parent` is the menu holding it (`None` on
/// the bar or outside menus), `bar` whether it sits on a menu bar and `open`
/// the root of its menu when that is shown this pass.
pub(crate) fn opener(
    ui: &egui::Ui,
    resp: &egui::Response,
    parent: Option<Id>,
    bar: bool,
    open: Option<Id>,
) {
    let ctx = ui.ctx();
    with_nav(ctx, |nav| {
        let submenu = SubMenu::id_from_widget_id(resp.id);
        let popup = Popup::default_response_id(resp);
        if let Some(parent) = parent {
            let p = nav.cur.menus.entry(parent).or_default();
            if resp.enabled() && !p.entries.contains(&resp.id) {
                p.entries.push(resp.id);
            }
            p.submenus.push((resp.id, submenu));
        } else if bar {
            nav.cur.bar.push((resp.id, popup));
        }
        // Enter/Space or an assistive-technology click: the menu shows on a
        // later pass; move into it then.
        if resp.clicked() && !resp.clicked_by(egui::PointerButton::Primary) && open.is_none() {
            nav.focus_into = Some(resp.id);
        } else if open.is_none() && nav.focus_into == Some(resp.id) && !resp.clicked() {
            nav.focus_into = None;
        }
        if let Some(root) = open {
            let was_open = nav.prev.menus.values().any(|m| m.opener == Some(resp.id));
            let menu = nav.cur.menus.entry(root).or_default();
            menu.opener = Some(resp.id);
            menu.parent = parent;
            menu.popup = parent.is_none().then_some(popup);
            // Opened this pass without the pointer on the opener: by a
            // mnemonic or F10 (the opener has the focus), Enter/Space or an
            // assistive-technology click.
            let by_keyboard = !was_open && !resp.hovered() && (resp.has_focus() || resp.clicked());
            match menu.entries.first().copied() {
                Some(first) if nav.focus_into == Some(resp.id) || by_keyboard => {
                    focus(ctx, first);
                    nav.focus_into = None;
                }
                // The first pass of a popup only measures it: no entries yet.
                None if by_keyboard => {
                    nav.focus_into = Some(resp.id);
                    ctx.request_repaint();
                }
                _ => {}
            }
            keys(ctx, nav, root);
        }
        nav.cur.focus = ctx.memory(|m| m.focused());
    });
}

fn top_level(nav: &Nav, mut root: Id) -> Option<&Menu> {
    for _ in 0..16 {
        let menu = nav.cur.menus.get(&root)?;
        match menu.parent {
            Some(p) => root = p,
            None => return Some(menu),
        }
    }
    None
}

/// Switches to the top-level menu `step` places from the one holding `root`.
fn switch_top(ctx: &Context, nav: &mut Nav, root: Id, step: isize) {
    let Some(opener) = top_level(nav, root).and_then(|m| m.opener) else {
        return;
    };
    let bar = if nav.prev.bar.is_empty() {
        nav.cur.bar.clone()
    } else {
        nav.prev.bar.clone()
    };
    let Some(at) = bar.iter().position(|(o, _)| *o == opener) else {
        return;
    };
    let n = bar.len() as isize;
    let (next, popup) = bar[(at as isize + step).rem_euclid(n) as usize];
    Popup::open_id(ctx, popup);
    focus(ctx, next);
    nav.focus_into = Some(next);
}

/// Handles navigation keys while the focus is on an entry of menu `root`.
fn keys(ctx: &Context, nav: &mut Nav, root: Id) {
    let Some(menu) = nav.cur.menus.get(&root).cloned() else {
        return;
    };
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let Some(at) = menu.entries.iter().position(|e| *e == focused) else {
        return;
    };
    let n = menu.entries.len();
    let pressed = |mods: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(mods, key));
    let submenu = menu
        .submenus
        .iter()
        .find(|(e, _)| *e == focused)
        .map(|(_, s)| *s);
    // Shift+Tab first: egui matches a plain Tab with Shift held too.
    if pressed(Modifiers::NONE, Key::ArrowUp) || pressed(Modifiers::SHIFT, Key::Tab) {
        focus(ctx, menu.entries[(at + n - 1) % n]);
    } else if pressed(Modifiers::NONE, Key::ArrowDown) || pressed(Modifiers::NONE, Key::Tab) {
        focus(ctx, menu.entries[(at + 1) % n]);
    } else if pressed(Modifiers::NONE, Key::Home) {
        focus(ctx, menu.entries[0]);
    } else if pressed(Modifiers::NONE, Key::End) {
        focus(ctx, menu.entries[n - 1]);
    } else if pressed(Modifiers::NONE, Key::ArrowRight) {
        match submenu {
            Some(id) => {
                MenuState::from_id(ctx, root, |s| s.open_item = Some(id));
                // egui forgets an open submenu that was not shown last pass.
                MenuState::mark_shown(ctx, id);
                nav.focus_into = Some(focused);
                ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
            }
            None => switch_top(ctx, nav, root, 1),
        }
    } else if pressed(Modifiers::NONE, Key::ArrowLeft) {
        match (menu.parent, menu.opener) {
            (Some(parent), Some(opener)) => {
                MenuState::from_id(ctx, parent, |s| s.open_item = None);
                focus(ctx, opener);
            }
            _ => switch_top(ctx, nav, root, -1),
        }
    } else if submenu.is_some()
        && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space))
    {
        // egui opens the submenu on this click; move into it once shown.
        nav.focus_into = Some(focused);
    }
}

#[cfg(test)]
#[path = "menu_keyboard_tests.rs"]
mod tests;
