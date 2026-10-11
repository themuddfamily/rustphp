//! UML class diagram (Diagrams → Show Diagram): classes of a file with
//! members and inheritance edges, laid out in layers by depth.

use std::collections::HashMap;
use std::path::PathBuf;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use rustpy_core::TextRange;

use crate::theme::UiTheme;

#[derive(Clone, Debug)]
pub struct DiagramClass {
    pub name: String,
    pub path: PathBuf,
    pub range: TextRange,
    pub bases: Vec<String>,
    pub fields: Vec<String>,
    pub methods: Vec<String>,
}

pub enum DiagramEvent {
    Navigate(PathBuf, TextRange),
}

#[derive(Default)]
pub struct DiagramPanel {
    pub title: String,
    pub classes: Vec<DiagramClass>,
    pub show_members: bool,
    pub zoom: f32,
    pub pan: Vec2,
    pub positions: HashMap<String, Pos2>,
    pub dragging: Option<String>,
}

impl DiagramPanel {
    pub fn set(&mut self, title: String, classes: Vec<DiagramClass>) {
        self.title = title;
        self.classes = classes;
        self.positions.clear();
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.show_members = true;
        self.layout();
    }

    /// Layered layout: depth = longest path to a root (class without known bases).
    fn layout(&mut self) {
        let names: Vec<String> = self.classes.iter().map(|c| c.name.clone()).collect();
        let mut depth: HashMap<String, usize> = HashMap::new();
        fn depth_of(
            name: &str,
            classes: &[DiagramClass],
            memo: &mut HashMap<String, usize>,
            guard: usize,
        ) -> usize {
            if let Some(d) = memo.get(name) {
                return *d;
            }
            if guard > 50 {
                return 0;
            }
            let d = classes
                .iter()
                .find(|c| c.name == name)
                .map(|c| {
                    c.bases
                        .iter()
                        .filter(|b| classes.iter().any(|x| &x.name == *b))
                        .map(|b| depth_of(b, classes, memo, guard + 1) + 1)
                        .max()
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            memo.insert(name.to_string(), d);
            d
        }
        for n in &names {
            depth_of(n, &self.classes, &mut depth, 0);
        }
        let mut layers: Vec<Vec<String>> = Vec::new();
        for n in &names {
            let d = depth[n];
            while layers.len() <= d {
                layers.push(Vec::new());
            }
            layers[d].push(n.clone());
        }
        for (li, layer) in layers.iter().enumerate() {
            for (ci, n) in layer.iter().enumerate() {
                let x = 30.0 + ci as f32 * 230.0;
                let y = 20.0 + li as f32 * 150.0;
                self.positions.insert(n.clone(), Pos2::new(x, y));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Vec<DiagramEvent> {
        let mut events = Vec::new();
        if self.classes.is_empty() {
            ui.label(egui::RichText::new("Diagram: open a Python file and use Navigate → Show Diagram (Ctrl+Alt+Shift+U).").color(theme.text_dim));
            return events;
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&self.title).strong());
            ui.checkbox(&mut self.show_members, "Members");
            if ui.button("Fit").clicked() {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
            ui.label(
                egui::RichText::new("Drag boxes to rearrange · double-click to open")
                    .color(theme.text_dim)
                    .small(),
            );
        });
        ui.separator();
        let avail = ui.available_rect_before_wrap();
        let (rect, resp) = ui.allocate_exact_size(avail.size(), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 0.0, theme.panel_bg_darker);
        if resp.dragged() && self.dragging.is_none() {
            self.pan += resp.drag_delta();
        }
        let zoom = self.zoom;
        let origin = rect.min + self.pan;
        let box_w = 210.0 * zoom;
        let row_h = 16.0 * zoom;
        let painter = ui.painter().with_clip_rect(rect);
        // Box rects.
        let mut rects: HashMap<String, Rect> = HashMap::new();
        for c in &self.classes {
            let pos = self
                .positions
                .get(&c.name)
                .copied()
                .unwrap_or(Pos2::new(40.0, 40.0));
            let rows = if self.show_members {
                1 + c.fields.len().min(8) + c.methods.len().min(10) + 2
            } else {
                1
            };
            let h = row_h * rows as f32 + 8.0 * zoom;
            rects.insert(
                c.name.clone(),
                Rect::from_min_size(origin + pos.to_vec2() * zoom, Vec2::new(box_w, h)),
            );
        }
        // Edges (inheritance arrows from subclass top to base bottom).
        for c in &self.classes {
            for b in &c.bases {
                let (Some(r), Some(br)) = (rects.get(&c.name), rects.get(b)) else {
                    continue;
                };
                let from = Pos2::new(r.center().x, r.top());
                let to = Pos2::new(br.center().x, br.bottom());
                painter.line_segment([from, to], Stroke::new(1.5, theme.text_dim));
                let dir = (to - from).normalized();
                let tip = to;
                let left = tip - dir * 10.0 + dir.rot90() * 5.0;
                let right = tip - dir * 10.0 - dir.rot90() * 5.0;
                painter.add(egui::Shape::convex_polygon(
                    vec![tip, left, right],
                    theme.panel_bg_darker,
                    Stroke::new(1.5, theme.text_dim),
                ));
            }
        }
        // Boxes.
        let mut navigate: Option<(PathBuf, TextRange)> = None;
        let mut drag_update: Option<(String, Vec2)> = None;
        for c in &self.classes {
            let r = rects[&c.name];
            let id = ui.id().with(("uml", &c.name));
            let box_resp = ui.interact(r, id, Sense::click_and_drag());
            if box_resp.drag_started() {
                self.dragging = Some(c.name.clone());
            }
            if box_resp.dragged() {
                drag_update = Some((c.name.clone(), box_resp.drag_delta() / zoom));
            }
            if box_resp.drag_stopped() {
                self.dragging = None;
            }
            if box_resp.double_clicked() {
                navigate = Some((c.path.clone(), c.range));
            }
            painter.rect_filled(r, 4.0, theme.panel_bg);
            painter.rect_stroke(
                r,
                4.0,
                Stroke::new(
                    1.0,
                    if box_resp.hovered() {
                        theme.accent
                    } else {
                        theme.border
                    },
                ),
                egui::StrokeKind::Outside,
            );
            let header = Rect::from_min_size(r.min, Vec2::new(r.width(), row_h + 6.0 * zoom));
            painter.rect_filled(header, 4.0, Color32::from_rgb(0x4A, 0x88, 0xC7));
            painter.text(
                header.center(),
                egui::Align2::CENTER_CENTER,
                &c.name,
                egui::FontId::proportional(13.0 * zoom),
                Color32::WHITE,
            );
            if self.show_members {
                let mut y = header.bottom() + 2.0 * zoom;
                for f in c.fields.iter().take(8) {
                    painter.text(
                        Pos2::new(r.left() + 8.0 * zoom, y + row_h / 2.0),
                        egui::Align2::LEFT_CENTER,
                        format!("- {f}"),
                        egui::FontId::proportional(11.5 * zoom),
                        theme.text,
                    );
                    y += row_h;
                }
                if !c.fields.is_empty() && !c.methods.is_empty() {
                    painter.line_segment(
                        [Pos2::new(r.left(), y + 2.0), Pos2::new(r.right(), y + 2.0)],
                        Stroke::new(1.0, theme.border),
                    );
                    y += 4.0 * zoom;
                }
                for m in c.methods.iter().take(10) {
                    painter.text(
                        Pos2::new(r.left() + 8.0 * zoom, y + row_h / 2.0),
                        egui::Align2::LEFT_CENTER,
                        format!("+ {m}()"),
                        egui::FontId::proportional(11.5 * zoom),
                        theme.text,
                    );
                    y += row_h;
                }
                let more = c.fields.len().saturating_sub(8) + c.methods.len().saturating_sub(10);
                if more > 0 {
                    painter.text(
                        Pos2::new(r.left() + 8.0 * zoom, y + row_h / 2.0),
                        egui::Align2::LEFT_CENTER,
                        format!("… {more} more"),
                        egui::FontId::proportional(11.0 * zoom),
                        theme.text_dim,
                    );
                }
            }
        }
        if let Some((name, delta)) = drag_update {
            if let Some(p) = self.positions.get_mut(&name) {
                *p += delta;
            }
        }
        if let Some((p, r)) = navigate {
            events.push(DiagramEvent::Navigate(p, r));
        }
        // Zoom with the wheel.
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if resp.hovered() && scroll != 0.0 {
            self.zoom = (self.zoom * if scroll > 0.0 { 1.1 } else { 0.9 }).clamp(0.4, 2.5);
        }
        events
    }
}
