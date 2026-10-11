//! Hierarchy tool window: type (supertypes / subtypes), method and call hierarchies.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Color32, Sense, Vec2};
use rustpy_core::TextRange;
use rustpy_semantic::hierarchy::HierarchyNode;

use crate::theme::UiTheme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HierarchyKind {
    Supertypes,
    Subtypes,
    Method,
    Callers,
    Callees,
}

impl HierarchyKind {
    pub fn title(self) -> &'static str {
        match self {
            HierarchyKind::Supertypes => "Supertypes",
            HierarchyKind::Subtypes => "Subtypes",
            HierarchyKind::Method => "Method Hierarchy",
            HierarchyKind::Callers => "Callers",
            HierarchyKind::Callees => "Callees",
        }
    }
}

pub enum HierarchyEvent {
    Navigate(PathBuf, TextRange),
    /// Expand a call-hierarchy node lazily: `(path, range, kind)`.
    Expand(PathBuf, TextRange, HierarchyKind),
    SwitchKind(HierarchyKind),
}

#[derive(Default)]
pub struct HierarchyPanel {
    pub kind: Option<HierarchyKind>,
    pub root_title: String,
    pub roots: Vec<HierarchyNode>,
    pub collapsed: HashSet<(PathBuf, TextRange)>,
    pub expanded_calls: HashSet<(PathBuf, TextRange)>,
    pub message: Option<String>,
}

impl HierarchyPanel {
    pub fn set(&mut self, kind: HierarchyKind, title: String, roots: Vec<HierarchyNode>) {
        self.kind = Some(kind);
        self.root_title = title;
        self.roots = roots;
        self.collapsed.clear();
        self.expanded_calls.clear();
        self.message = None;
    }

    /// Replaces the children of the node identified by `(path, range)`.
    pub fn set_children(&mut self, path: &PathBuf, range: TextRange, children: Vec<HierarchyNode>) {
        fn walk(
            nodes: &mut [HierarchyNode],
            path: &PathBuf,
            range: TextRange,
            children: &mut Option<Vec<HierarchyNode>>,
        ) {
            for n in nodes.iter_mut() {
                if &n.path == path && n.range == range {
                    if let Some(c) = children.take() {
                        n.children = c;
                    }
                    return;
                }
                walk(&mut n.children, path, range, children);
            }
        }
        let mut c = Some(children);
        walk(&mut self.roots, path, range, &mut c);
        self.expanded_calls.insert((path.clone(), range));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Vec<HierarchyEvent> {
        let mut events = Vec::new();
        let Some(kind) = self.kind else {
            ui.label(egui::RichText::new("Hierarchy: use Navigate → Type Hierarchy (Ctrl+H), Method Hierarchy (Ctrl+Shift+H) or Call Hierarchy (Ctrl+Alt+H) on a class or function.").color(theme.text_dim));
            return events;
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&self.root_title).strong());
            ui.separator();
            let group: &[HierarchyKind] = match kind {
                HierarchyKind::Supertypes | HierarchyKind::Subtypes => {
                    &[HierarchyKind::Subtypes, HierarchyKind::Supertypes]
                }
                HierarchyKind::Callers | HierarchyKind::Callees => {
                    &[HierarchyKind::Callers, HierarchyKind::Callees]
                }
                HierarchyKind::Method => &[HierarchyKind::Method],
            };
            for k in group {
                if ui.selectable_label(*k == kind, k.title()).clicked() && *k != kind {
                    events.push(HierarchyEvent::SwitchKind(*k));
                }
            }
            if let Some(m) = &self.message {
                ui.label(egui::RichText::new(m).color(theme.text_dim));
            }
        });
        ui.separator();
        let roots = self.roots.clone();
        egui::ScrollArea::both()
            .id_salt("hierarchy_tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if roots.is_empty() {
                    ui.label(egui::RichText::new("Nothing found").color(theme.text_dim));
                }
                for r in &roots {
                    self.node_ui(ui, theme, r, 0, kind, &mut events);
                }
            });
        events
    }

    fn node_ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        node: &HierarchyNode,
        depth: usize,
        kind: HierarchyKind,
        events: &mut Vec<HierarchyEvent>,
    ) {
        let key = (node.path.clone(), node.range);
        let lazy = matches!(kind, HierarchyKind::Callers | HierarchyKind::Callees);
        let can_expand = !node.children.is_empty() || (lazy && !self.expanded_calls.contains(&key));
        let collapsed = self.collapsed.contains(&key);
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width().max(300.0), 22.0),
            Sense::click(),
        );
        if resp.hovered() {
            ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
        }
        let x = rect.left() + 6.0 + depth as f32 * 16.0;
        let y = rect.center().y;
        if can_expand {
            ui.painter().text(
                egui::Pos2::new(x, y),
                egui::Align2::LEFT_CENTER,
                if collapsed || (lazy && node.children.is_empty()) {
                    "▶"
                } else {
                    "▼"
                },
                egui::FontId::proportional(9.0),
                theme.text_dim,
            );
        }
        let icon_color = match kind {
            HierarchyKind::Supertypes | HierarchyKind::Subtypes => {
                Color32::from_rgb(0x4A, 0x88, 0xC7)
            }
            _ => Color32::from_rgb(0x59, 0xA8, 0x69),
        };
        let icon_rect =
            egui::Rect::from_center_size(egui::Pos2::new(x + 20.0, y), Vec2::splat(12.0));
        ui.painter()
            .circle_filled(icon_rect.center(), 5.0, icon_color);
        ui.painter().text(
            icon_rect.center(),
            egui::Align2::CENTER_CENTER,
            if matches!(kind, HierarchyKind::Supertypes | HierarchyKind::Subtypes) {
                "C"
            } else {
                "f"
            },
            egui::FontId::proportional(9.0),
            Color32::WHITE,
        );
        let name_galley = ui.fonts_mut(|f| {
            f.layout_no_wrap(
                node.name.clone(),
                egui::FontId::proportional(13.0),
                theme.text,
            )
        });
        ui.painter().galley(
            egui::Pos2::new(x + 32.0, y - name_galley.size().y / 2.0),
            name_galley.clone(),
            theme.text,
        );
        if !node.detail.is_empty() {
            ui.painter().text(
                egui::Pos2::new(x + 32.0 + name_galley.size().x + 10.0, y),
                egui::Align2::LEFT_CENTER,
                &node.detail,
                egui::FontId::proportional(12.0),
                theme.text_dim,
            );
        }
        if resp.clicked() {
            let on_arrow = ui.input(|i| i.pointer.interact_pos().is_some_and(|p| p.x < x + 14.0));
            if can_expand && on_arrow {
                if lazy && node.children.is_empty() && !self.expanded_calls.contains(&key) {
                    events.push(HierarchyEvent::Expand(node.path.clone(), node.range, kind));
                } else if collapsed {
                    self.collapsed.remove(&key);
                } else {
                    self.collapsed.insert(key.clone());
                }
            } else {
                events.push(HierarchyEvent::Navigate(node.path.clone(), node.range));
            }
        }
        if resp.double_clicked()
            && lazy
            && node.children.is_empty()
            && !self.expanded_calls.contains(&key)
        {
            events.push(HierarchyEvent::Expand(node.path.clone(), node.range, kind));
        }
        if !collapsed {
            for c in &node.children {
                self.node_ui(ui, theme, c, depth + 1, kind, events);
            }
        }
    }
}
