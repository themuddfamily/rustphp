//! Side-by-side diff viewer used by Compare With Clipboard / Compare Files,
//! Local History and the Git tool window.

use egui::{Color32, Sense, Vec2};
use similar::{ChangeTag, TextDiff};

use crate::theme::UiTheme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Equal,
    Insert,
    Delete,
    Pad,
}

#[derive(Clone)]
struct Row {
    left: Option<(usize, String)>,
    right: Option<(usize, String)>,
    kind: Kind,
}

/// Precomputed side-by-side rows for two texts.
pub struct SideBySide {
    rows: Vec<Row>,
    pub changes: usize,
}

impl SideBySide {
    pub fn new(old: &str, new: &str) -> Self {
        let diff = TextDiff::from_lines(old, new);
        let mut rows = Vec::new();
        let mut changes = 0;
        for op in diff.ops() {
            let mut deletes: Vec<(usize, String)> = Vec::new();
            let mut inserts: Vec<(usize, String)> = Vec::new();
            let flush = |rows: &mut Vec<Row>,
                         deletes: &mut Vec<(usize, String)>,
                         inserts: &mut Vec<(usize, String)>| {
                let n = deletes.len().max(inserts.len());
                for i in 0..n {
                    let left = deletes.get(i).cloned();
                    let right = inserts.get(i).cloned();
                    let kind = match (&left, &right) {
                        (Some(_), Some(_)) => Kind::Insert,
                        (Some(_), None) => Kind::Delete,
                        (None, Some(_)) => Kind::Insert,
                        (None, None) => Kind::Pad,
                    };
                    rows.push(Row { left, right, kind });
                }
                deletes.clear();
                inserts.clear();
            };
            for change in diff.iter_changes(op) {
                let text = change.value().trim_end_matches('\n').to_string();
                match change.tag() {
                    ChangeTag::Equal => {
                        flush(&mut rows, &mut deletes, &mut inserts);
                        rows.push(Row {
                            left: change.old_index().map(|i| (i + 1, text.clone())),
                            right: change.new_index().map(|i| (i + 1, text)),
                            kind: Kind::Equal,
                        });
                    }
                    ChangeTag::Delete => {
                        changes += 1;
                        deletes.push((change.old_index().unwrap_or(0) + 1, text));
                    }
                    ChangeTag::Insert => {
                        changes += 1;
                        inserts.push((change.new_index().unwrap_or(0) + 1, text));
                    }
                }
            }
            flush(&mut rows, &mut deletes, &mut inserts);
        }
        Self { rows, changes }
    }

    pub fn ui(
        &self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        mono: egui::FontId,
        left_title: &str,
        right_title: &str,
    ) {
        let (del_bg, ins_bg, pad_bg) = if theme.dark {
            (
                Color32::from_rgb(0x4B, 0x2B, 0x2B),
                Color32::from_rgb(0x29, 0x45, 0x2B),
                Color32::from_rgb(0x3A, 0x3A, 0x3A),
            )
        } else {
            (
                Color32::from_rgb(0xFF, 0xD8, 0xD8),
                Color32::from_rgb(0xD8, 0xF5, 0xD8),
                Color32::from_rgb(0xEE, 0xEE, 0xEE),
            )
        };
        let del_bg = theme.scheme_color("diff.deleted", del_bg);
        let ins_bg = theme.scheme_color("diff.inserted", ins_bg);
        ui.horizontal(|ui| {
            let w = ui.available_width() / 2.0;
            ui.allocate_ui_with_layout(
                Vec2::new(w, 18.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    // Keep the full half width so the right title sits over the right column.
                    ui.set_min_width(w);
                    ui.label(
                        egui::RichText::new(left_title)
                            .color(theme.text_dim)
                            .small(),
                    );
                },
            );
            ui.label(
                egui::RichText::new(right_title)
                    .color(theme.text_dim)
                    .small(),
            );
        });
        ui.separator();
        let row_h = mono.size * 1.45;
        egui::ScrollArea::both()
            .id_salt("side_by_side")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, self.rows.len(), |ui, range| {
                let total_w = ui.available_width().max(400.0);
                let half = total_w / 2.0;
                for i in range {
                    let row = &self.rows[i];
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(total_w, row_h), Sense::hover());
                    let left_rect =
                        egui::Rect::from_min_size(rect.min, Vec2::new(half - 2.0, row_h));
                    let right_rect = egui::Rect::from_min_size(
                        egui::Pos2::new(rect.min.x + half + 2.0, rect.min.y),
                        Vec2::new(half - 2.0, row_h),
                    );
                    let (lbg, rbg) = match row.kind {
                        Kind::Equal => (None, None),
                        Kind::Insert if row.left.is_some() => (Some(del_bg), Some(ins_bg)),
                        Kind::Insert => (Some(pad_bg), Some(ins_bg)),
                        Kind::Delete => (Some(del_bg), Some(pad_bg)),
                        Kind::Pad => (Some(pad_bg), Some(pad_bg)),
                    };
                    for (r, bg, side) in
                        [(left_rect, lbg, &row.left), (right_rect, rbg, &row.right)]
                    {
                        if let Some(bg) = bg {
                            ui.painter().rect_filled(r, 0.0, bg);
                        }
                        if let Some((n, text)) = side {
                            ui.painter().text(
                                egui::Pos2::new(r.left() + 36.0, r.center().y),
                                egui::Align2::RIGHT_CENTER,
                                n.to_string(),
                                egui::FontId::monospace(mono.size * 0.85),
                                theme.text_dim,
                            );
                            let clip = ui.painter().with_clip_rect(r);
                            clip.text(
                                egui::Pos2::new(r.left() + 44.0, r.center().y),
                                egui::Align2::LEFT_CENTER,
                                text,
                                mono.clone(),
                                theme.text,
                            );
                        }
                    }
                    ui.painter().line_segment(
                        [
                            egui::Pos2::new(rect.min.x + half, rect.min.y),
                            egui::Pos2::new(rect.min.x + half, rect.max.y),
                        ],
                        egui::Stroke::new(1.0, theme.border),
                    );
                }
            });
    }
}
