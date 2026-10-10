//! The editor tab strip (roadmap §1.5 Tabs): context menu (close others / all /
//! all but pinned / to the left / to the right, pin, split, copy path, select
//! in project), pinned tabs first, distinguishing folder names for identical
//! file names, horizontal scrolling with a list of hidden tabs, and drag to
//! reorder (also into the other split group).

use super::*;
use crate::a11y::Accessible as _;

/// Drag-and-drop payload: the dragged tab's editor id.
#[derive(Clone, Copy)]
struct TabDrag(egui::Id);

/// What the user did in a tab strip.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TabEvent {
    Activate(usize),
    Close(usize),
    CloseOthers(usize),
    CloseAll(u8),
    CloseAllButPinned(u8),
    CloseLeft(usize),
    CloseRight(usize),
    TogglePin(usize),
    SplitRight(usize),
    SplitDown(usize),
    MoveToOppositeGroup(usize),
    CopyPath(usize),
    SelectInProject(usize),
    /// Drop the tab `id` next to tab `target` (after it when `after`), or at the
    /// end of `group` when there is no target.
    Move { id: egui::Id, target: Option<usize>, after: bool, group: u8 },
}

/// Tab titles: the file names, and for a name that is open more than once the
/// shortest parent-folder suffix that tells the files apart (`app1/models.py`).
pub(super) fn unique_titles(paths: &[Option<&Path>]) -> Vec<String> {
    let name = |p: Option<&Path>| p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
    // Parent folder names, nearest first.
    let parents = |p: &Path| -> Vec<String> { p.parent().map(|d| d.components().rev().map(|c| c.as_os_str().to_string_lossy().into_owned()).filter(|c| !c.is_empty() && c != "/" && c != "\\").collect()).unwrap_or_default() };
    let names: Vec<String> = paths.iter().map(|p| name(*p)).collect();
    let mut out = names.clone();
    for (i, path) in paths.iter().enumerate() {
        let Some(path) = path else { continue };
        let others: Vec<Vec<String>> = paths.iter().enumerate().filter(|(j, p)| *j != i && names[*j] == names[i] && p.is_some_and(|p| p != *path)).map(|(_, p)| parents(p.unwrap_or(Path::new("")))).collect();
        if others.is_empty() {
            continue;
        }
        let mine = parents(path);
        let k = (1..=mine.len()).find(|k| others.iter().all(|o| o.get(..*k) != mine.get(..*k))).unwrap_or(mine.len());
        let dirs: Vec<&str> = mine[..k].iter().rev().map(String::as_str).collect();
        if !dirs.is_empty() {
            out[i] = format!("{}/{}", dirs.join("/"), names[i]);
        }
    }
    out
}

/// Indices of the tabs a bulk close affects: `others` (same group, not `i`),
/// `left` / `right` of `i`, or the whole group; pinned tabs only when `pinned_too`.
fn tabs_to_close(tabs: &[(u8, bool)], group: u8, anchor: Option<usize>, side: Option<bool>, pinned_too: bool) -> Vec<usize> {
    tabs.iter()
        .enumerate()
        .filter(|(j, (g, pinned))| {
            *g == group
                && (pinned_too || !*pinned)
                && match (anchor, side) {
                    (Some(i), None) => *j != i,
                    (Some(i), Some(false)) => *j < i,
                    (Some(i), Some(true)) => *j > i,
                    (None, _) => true,
                }
        })
        .map(|(j, _)| j)
        .collect()
}

impl IdeApp {
    /// Keeps pinned tabs first (stable within each group) and the active /
    /// detached tab indices pointing at the same editors.
    fn sort_pinned_first(&mut self) {
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        let detached = self.detached.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        self.tabs.sort_by_key(|t| !t.pinned);
        let find = |tabs: &[Tab], id: Option<egui::Id>| id.and_then(|id| tabs.iter().position(|t| t.view.id == id));
        self.active = find(&self.tabs, active).or(self.active.filter(|i| *i < self.tabs.len()));
        self.detached = find(&self.tabs, detached);
    }

    /// Closes the given tabs except modified ones (reported in the status bar);
    /// `keep_active` stays the active editor.
    fn close_tab_set(&mut self, picked: Vec<usize>, keep_active: Option<usize>) {
        let ids: Vec<egui::Id> = picked.iter().filter_map(|i| self.tabs.get(*i)).map(|t| t.view.id).collect();
        let keep = keep_active.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        let mut kept = 0;
        for id in ids {
            let Some(i) = self.tabs.iter().position(|t| t.view.id == id) else { continue };
            if self.tabs[i].state.doc.is_modified() {
                kept += 1;
                continue;
            }
            self.close_tab(i);
        }
        if let Some(i) = keep.and_then(|id| self.tabs.iter().position(|t| t.view.id == id)) {
            self.active = Some(i);
        }
        if kept > 0 {
            self.set_status(format!("{kept} tab(s) with unsaved changes were kept open"));
        }
    }

    fn tab_flags(&self) -> Vec<(u8, bool)> {
        self.tabs.iter().map(|t| (t.group, t.pinned)).collect()
    }

    /// Close Other Tabs: the other unpinned tabs of `i`'s group.
    pub(super) fn close_other_tabs(&mut self, i: usize) {
        let Some(group) = self.tabs.get(i).map(|t| t.group) else { return };
        let picked = tabs_to_close(&self.tab_flags(), group, Some(i), None, false);
        self.close_tab_set(picked, Some(i));
    }

    /// Close Tabs to the Left / Right of `i` (unpinned, same group).
    pub(super) fn close_tabs_beside(&mut self, i: usize, right: bool) {
        let Some(group) = self.tabs.get(i).map(|t| t.group) else { return };
        let picked = tabs_to_close(&self.tab_flags(), group, Some(i), Some(right), false);
        self.close_tab_set(picked, Some(i));
    }

    /// Close All (`pinned_too`) or Close All but Pinned in one group.
    pub(super) fn close_group_tabs(&mut self, group: u8, pinned_too: bool) {
        let picked = tabs_to_close(&self.tab_flags(), group, None, None, pinned_too);
        let keep = self.active.filter(|a| !picked.contains(a));
        self.close_tab_set(picked, keep);
    }

    pub(super) fn toggle_pin(&mut self, i: usize) {
        let Some(tab) = self.tabs.get_mut(i) else { return };
        tab.pinned = !tab.pinned;
        let msg = format!("{} {}", if tab.pinned { "Pinned" } else { "Unpinned" }, tab.state.title());
        self.sort_pinned_first();
        self.set_status(msg);
    }

    /// Moves the tab `id` next to tab `target` (or to the end of `group`).
    fn move_tab(&mut self, id: egui::Id, target: Option<usize>, after: bool, group: u8) {
        let Some(from) = self.tabs.iter().position(|t| t.view.id == id) else { return };
        let target_id = target.and_then(|t| self.tabs.get(t)).map(|t| t.view.id);
        if target_id == Some(id) {
            return;
        }
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        let detached = self.detached.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        let mut tab = self.tabs.remove(from);
        tab.group = group;
        let at = match target_id.and_then(|tid| self.tabs.iter().position(|t| t.view.id == tid)) {
            Some(t) => t + usize::from(after),
            None => self.tabs.iter().rposition(|t| t.group == group).map(|t| t + 1).unwrap_or(self.tabs.len()),
        };
        self.tabs.insert(at.min(self.tabs.len()), tab);
        self.active = active.and_then(|a| self.tabs.iter().position(|t| t.view.id == a));
        self.detached = detached.and_then(|d| self.tabs.iter().position(|t| t.view.id == d));
        self.sort_pinned_first();
        if let Some(i) = self.tabs.iter().position(|t| t.view.id == id) {
            self.active = Some(i);
            self.group_active[group as usize] = Some(id);
        }
        self.focus_editor = true;
    }

    fn handle_tab_event(&mut self, ev: TabEvent, ctx: &egui::Context) {
        match ev {
            TabEvent::Activate(i) => {
                self.active = Some(i);
                self.focus_editor = true;
            }
            TabEvent::Close(i) => self.request_close_tab(i),
            TabEvent::CloseOthers(i) => self.close_other_tabs(i),
            TabEvent::CloseAll(group) => self.close_group_tabs(group, true),
            TabEvent::CloseAllButPinned(group) => self.close_group_tabs(group, false),
            TabEvent::CloseLeft(i) => self.close_tabs_beside(i, false),
            TabEvent::CloseRight(i) => self.close_tabs_beside(i, true),
            TabEvent::TogglePin(i) => self.toggle_pin(i),
            TabEvent::SplitRight(i) | TabEvent::SplitDown(i) | TabEvent::MoveToOppositeGroup(i) | TabEvent::SelectInProject(i) => {
                self.active = Some(i);
                let action = match ev {
                    TabEvent::SplitRight(_) => Action::SplitVertically,
                    TabEvent::SplitDown(_) => Action::SplitHorizontally,
                    TabEvent::MoveToOppositeGroup(_) => Action::MoveTabToOppositeGroup,
                    _ => Action::SelectInProjectView,
                };
                self.handle_action(action, ctx);
            }
            TabEvent::CopyPath(i) => {
                if let Some(path) = self.tabs.get(i).and_then(|t| t.state.path.clone()) {
                    self.pending_copy = Some(path.display().to_string());
                    self.set_status(format!("Copied {}", path.display()));
                }
            }
            TabEvent::Move { id, target, after, group } => self.move_tab(id, target, after, group),
        }
    }

    /// One group's tab strip. Tabs scroll horizontally (the mouse wheel works
    /// too); the active tab is scrolled into view when it changes.
    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui, group: u8) {
        let group_active = self.group_active_tab(group);
        let theme = self.theme.clone();
        let bar_h = 30.0;
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());
        ui.painter().rect_filled(bar_rect, 0.0, theme.tab_bar_bg);
        ui.painter().line_segment([bar_rect.left_bottom(), bar_rect.right_bottom()], Stroke::new(1.0, theme.border));
        let font = egui::FontId::proportional(13.0);
        let titles = unique_titles(&self.tabs.iter().map(|t| t.state.path.as_deref()).collect::<Vec<_>>());
        let split = self.split.is_some();
        // (index, label, width) of this group's tabs, in order.
        let members: Vec<(usize, String, f32)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.group == group)
            .map(|(i, t)| {
                let modified = t.state.doc.is_modified();
                let label = if modified && self.settings.editor.mark_modified_tabs_with_asterisk { format!("*{}", titles[i]) } else { titles[i].clone() };
                let text_w = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), theme.text)).size().x;
                (i, label, text_w + 40.0 + if t.pinned { 14.0 } else { 0.0 })
            })
            .collect();
        let total: f32 = members.iter().map(|m| m.2).sum();
        let overflow = total > bar_rect.width();
        let list_w = if overflow { 30.0 } else { 0.0 };
        let strip_rect = Rect::from_min_max(bar_rect.min, Pos2::new(bar_rect.right() - list_w, bar_rect.bottom()));
        // Scroll the active tab into view when it changes.
        let memory_id = ui.id().with(("tab_strip_active", group));
        let active_id = group_active.and_then(|i| self.tabs.get(i)).map(|t| t.view.id);
        let reveal_active = ui.data(|d| d.get_temp::<egui::Id>(memory_id)) != active_id;
        if let Some(id) = active_id {
            ui.data_mut(|d| d.insert_temp(memory_id, id));
        }
        let mut events: Vec<TabEvent> = Vec::new();
        let mut rects: Vec<(usize, Rect)> = Vec::new();
        let dragging = egui::DragAndDrop::has_payload_of_type::<TabDrag>(ui.ctx());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(strip_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.style_mut().always_scroll_the_only_direction = true;
        let scroll = egui::ScrollArea::horizontal().id_salt(("tab_strip", group)).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).auto_shrink([false, false]).show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (i, label, w) in &members {
                let (i, w) = (*i, *w);
                let tab = &self.tabs[i];
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, bar_h), Sense::hover());
                // Ids follow the editor (not the position) so a drag survives reordering.
                let resp = ui.interact(rect, ui.id().with(("tab", tab.view.id)), Sense::click_and_drag());
                rects.push((i, rect));
                let active = group_active == Some(i);
                if active && reveal_active {
                    resp.scroll_to_me(None);
                }
                let modified = tab.state.doc.is_modified();
                let bg = if active { theme.tab_active_bg } else if resp.hovered() { theme.tab_hover_bg } else { theme.tab_bar_bg };
                let painter = ui.painter();
                painter.rect_filled(rect, 0.0, bg);
                if active {
                    painter.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, theme.tab_underline);
                }
                let color = if modified { theme.modified } else { theme.text };
                let mut x = rect.left() + 10.0;
                if tab.pinned {
                    // A small push-pin.
                    let c = Pos2::new(x + 4.0, rect.center().y - 2.0);
                    painter.circle_filled(c, 3.0, theme.text_dim);
                    painter.line_segment([c, Pos2::new(c.x, c.y + 7.0)], Stroke::new(1.5, theme.text_dim));
                    x += 14.0;
                }
                let mut job = egui::text::LayoutJob::default();
                job.append(label, 0.0, egui::text::TextFormat { font_id: font.clone(), color, italics: tab.preview && !modified, ..Default::default() });
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                painter.galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, color);
                // Close button.
                let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 14.0, rect.center().y), Vec2::splat(14.0));
                let close_resp = ui.interact(close_rect, ui.id().with(("tab_close", tab.view.id)), Sense::click());
                if close_resp.hovered() {
                    ui.painter().rect_filled(close_rect, 3.0, theme.hover_bg);
                }
                if active || resp.hovered() || close_resp.hovered() {
                    ui.painter().text(close_rect.center(), Align2::CENTER_CENTER, "×", egui::FontId::proportional(15.0), theme.text_dim);
                }
                ui.painter().line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0, theme.border));
                // Drag to reorder: a marker shows where the tab would land.
                resp.dnd_set_drag_payload(TabDrag(tab.view.id));
                if let Some(drag) = resp.dnd_hover_payload::<TabDrag>() {
                    if drag.0 != tab.view.id {
                        let after = ui.input(|inp| inp.pointer.hover_pos()).is_some_and(|p| p.x > rect.center().x);
                        let x = if after { rect.right() - 1.0 } else { rect.left() + 1.0 };
                        ui.painter().line_segment([Pos2::new(x, rect.top() + 3.0), Pos2::new(x, rect.bottom() - 3.0)], Stroke::new(2.0, theme.tab_underline));
                    }
                }
                if let Some(drag) = resp.dnd_release_payload::<TabDrag>() {
                    let after = ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|p| p.x > rect.center().x);
                    events.push(TabEvent::Move { id: drag.0, target: Some(i), after, group });
                }
                // Screen readers: a tab (selected when active) and its close button.
                crate::a11y::tab(&resp, &titles[i], active, modified);
                crate::a11y::button(&close_resp, &format!("Close {}", titles[i]));
                if close_resp.clicked() || resp.middle_clicked() {
                    events.push(TabEvent::Close(i));
                } else if resp.clicked() {
                    events.push(TabEvent::Activate(i));
                }
                let pinned = tab.pinned;
                let has_path = tab.state.path.is_some();
                let resp = match &tab.state.path {
                    Some(p) => resp.on_hover_text(p.display().to_string()),
                    None => resp,
                };
                resp.context_menu(|ui| {
                    let mut item = |ui: &mut egui::Ui, text: &str, ev: TabEvent| {
                        if ui.button(text).clicked() {
                            events.push(ev);
                            ui.close();
                        }
                    };
                    item(ui, "Close", TabEvent::Close(i));
                    item(ui, "Close Other Tabs", TabEvent::CloseOthers(i));
                    item(ui, "Close All Tabs", TabEvent::CloseAll(group));
                    item(ui, "Close All but Pinned", TabEvent::CloseAllButPinned(group));
                    item(ui, "Close Tabs to the Left", TabEvent::CloseLeft(i));
                    item(ui, "Close Tabs to the Right", TabEvent::CloseRight(i));
                    ui.separator();
                    item(ui, if pinned { "Unpin Tab" } else { "Pin Tab" }, TabEvent::TogglePin(i));
                    ui.separator();
                    item(ui, "Split Right", TabEvent::SplitRight(i));
                    item(ui, "Split Down", TabEvent::SplitDown(i));
                    if split {
                        item(ui, "Move to Opposite Group", TabEvent::MoveToOppositeGroup(i));
                    }
                    if has_path {
                        ui.separator();
                        item(ui, "Copy Path", TabEvent::CopyPath(i));
                        item(ui, "Select in Project View", TabEvent::SelectInProject(i));
                    }
                });
            }
        });
        // Dropping past the last tab (or into an empty strip) appends the tab.
        let end_x = rects.iter().map(|(_, r)| r.right()).fold(strip_rect.left(), f32::max);
        if dragging && end_x < strip_rect.right() - 1.0 {
            let rest = Rect::from_min_max(Pos2::new(end_x, strip_rect.top()), strip_rect.max);
            let resp = ui.interact(rest, ui.id().with(("tab_strip_end", group)), Sense::hover());
            if let Some(drag) = resp.dnd_release_payload::<TabDrag>() {
                events.push(TabEvent::Move { id: drag.0, target: None, after: true, group });
            }
        }
        // Tabs that are scrolled (partly) out of view are listed in a drop-down.
        let visible = scroll.inner_rect;
        let hidden: Vec<usize> = rects.iter().filter(|(_, r)| r.left() < visible.left() - 0.5 || r.right() > visible.right() + 0.5).map(|(i, _)| *i).collect();
        if overflow {
            let list_rect = Rect::from_min_max(Pos2::new(strip_rect.right(), bar_rect.top()), bar_rect.max);
            let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
            list_ui.menu_button(egui::RichText::new(format!("»{}", hidden.len())).color(theme.text_dim), |ui| {
                ui.label(egui::RichText::new("Hidden tabs").color(theme.text_dim).small());
                for &i in &hidden {
                    if ui.button(&titles[i]).clicked() {
                        events.push(TabEvent::Activate(i));
                        ui.close();
                    }
                }
            })
            .response
            .icon_hint("Show hidden tabs");
        }
        let ctx = ui.ctx().clone();
        // Indices refer to the tabs as drawn: apply index-changing events last.
        events.sort_by_key(|e| matches!(e, TabEvent::Move { .. } | TabEvent::TogglePin(_) | TabEvent::Close(_) | TabEvent::CloseOthers(_) | TabEvent::CloseAll(_) | TabEvent::CloseAllButPinned(_) | TabEvent::CloseLeft(_) | TabEvent::CloseRight(_)));
        if let Some(ev) = events.into_iter().next() {
            self.handle_tab_event(ev, &ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_names_get_the_shortest_distinguishing_folders() {
        let a = PathBuf::from("/p/app1/models.py");
        let b = PathBuf::from("/p/app2/models.py");
        let c = PathBuf::from("/p/main.py");
        let d = PathBuf::from("/x/src/pkg/__init__.py");
        let e = PathBuf::from("/y/src/pkg/__init__.py");
        let titles = unique_titles(&[Some(&a), Some(&b), Some(&c), Some(&d), Some(&e), None]);
        assert_eq!(titles, ["app1/models.py", "app2/models.py", "main.py", "x/src/pkg/__init__.py", "y/src/pkg/__init__.py", "Untitled"]);
    }

    #[test]
    fn bulk_close_selection_respects_group_and_pins() {
        // (group, pinned) per tab.
        let tabs = [(0, true), (0, false), (1, false), (0, false), (0, false)];
        assert_eq!(tabs_to_close(&tabs, 0, Some(3), None, false), vec![1, 4], "others: same group, unpinned");
        assert_eq!(tabs_to_close(&tabs, 0, Some(3), Some(false), false), vec![1], "to the left");
        assert_eq!(tabs_to_close(&tabs, 0, Some(1), Some(true), false), vec![3, 4], "to the right");
        assert_eq!(tabs_to_close(&tabs, 0, None, None, false), vec![1, 3, 4], "all but pinned");
        assert_eq!(tabs_to_close(&tabs, 0, None, None, true), vec![0, 1, 3, 4], "all");
        assert_eq!(tabs_to_close(&tabs, 1, None, None, true), vec![2]);
    }
}
