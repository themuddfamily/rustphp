//! UI theme (PyCharm *Darcula* / *IntelliJ Light* look) and font setup.

use std::sync::Arc;

use egui::{Color32, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use rustpy_highlight::Rgb;

pub const MONO_REGULAR: &str = "rustphpMono";
pub const MONO_BOLD: &str = "rustphpMono-Bold";
pub const MONO_ITALIC: &str = "rustphpMono-Italic";
pub const MONO_BOLD_ITALIC: &str = "rustphpMono-BoldItalic";

/// Registers the bundled rustphp Mono faces and makes the monospace family use them.
pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

/// The IDE's fonts: egui's defaults plus the bundled rustphp Mono faces (also first in
/// the monospace family). `crate::i18n` appends CJK fallback fonts to every family.
pub fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let faces: [(&str, &'static [u8]); 4] = [
        (MONO_REGULAR, include_bytes!("../assets/fonts/rustphpMono-Regular.ttf")),
        (MONO_BOLD, include_bytes!("../assets/fonts/rustphpMono-Bold.ttf")),
        (MONO_ITALIC, include_bytes!("../assets/fonts/rustphpMono-Italic.ttf")),
        (MONO_BOLD_ITALIC, include_bytes!("../assets/fonts/rustphpMono-BoldItalic.ttf")),
    ];
    for (name, bytes) in faces {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
        fonts.families.insert(FontFamily::Name(name.into()), vec![name.to_owned(), "NotoEmoji-Regular".to_owned(), "emoji-icon-font".to_owned()]);
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.insert(0, MONO_REGULAR.to_owned());
    }
    fonts
}

pub fn mono_family(bold: bool, italic: bool) -> FontFamily {
    FontFamily::Name(
        match (bold, italic) {
            (false, false) => MONO_REGULAR,
            (true, false) => MONO_BOLD,
            (false, true) => MONO_ITALIC,
            (true, true) => MONO_BOLD_ITALIC,
        }
        .into(),
    )
}

pub fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// Colors for custom-painted chrome (tabs, gutters, tool-window headers).
#[derive(Clone, Debug)]
pub struct UiTheme {
    pub dark: bool,
    pub panel_bg: Color32,
    pub panel_bg_darker: Color32,
    pub header_bg: Color32,
    pub tab_bar_bg: Color32,
    pub tab_active_bg: Color32,
    pub tab_hover_bg: Color32,
    pub tab_underline: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_disabled: Color32,
    pub accent: Color32,
    pub selection_bg: Color32,
    pub selection_inactive_bg: Color32,
    pub hover_bg: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub success: Color32,
    pub modified: Color32,
}

impl UiTheme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            panel_bg: Color32::from_rgb(0x3C, 0x3F, 0x41),
            panel_bg_darker: Color32::from_rgb(0x2B, 0x2B, 0x2B),
            header_bg: Color32::from_rgb(0x3C, 0x3F, 0x41),
            tab_bar_bg: Color32::from_rgb(0x3C, 0x3F, 0x41),
            tab_active_bg: Color32::from_rgb(0x4E, 0x52, 0x54),
            tab_hover_bg: Color32::from_rgb(0x45, 0x48, 0x4A),
            tab_underline: Color32::from_rgb(0x4A, 0x88, 0xC7),
            border: Color32::from_rgb(0x32, 0x32, 0x32),
            text: Color32::from_rgb(0xBB, 0xBB, 0xBB),
            text_dim: Color32::from_rgb(0x8C, 0x8C, 0x8C),
            text_disabled: Color32::from_rgb(0x6E, 0x6E, 0x6E),
            accent: Color32::from_rgb(0x4A, 0x88, 0xC7),
            selection_bg: Color32::from_rgb(0x2F, 0x65, 0xCA),
            selection_inactive_bg: Color32::from_rgb(0x0D, 0x29, 0x3E),
            hover_bg: Color32::from_rgb(0x46, 0x4A, 0x4D),
            error: Color32::from_rgb(0xFF, 0x64, 0x64),
            warning: Color32::from_rgb(0xF0, 0xA7, 0x32),
            success: Color32::from_rgb(0x49, 0x9C, 0x54),
            modified: Color32::from_rgb(0x6C, 0x9E, 0xE2),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            panel_bg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            panel_bg_darker: Color32::from_rgb(0xE8, 0xE8, 0xE8),
            header_bg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            tab_bar_bg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            tab_active_bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            tab_hover_bg: Color32::from_rgb(0xE6, 0xE6, 0xE6),
            tab_underline: Color32::from_rgb(0x40, 0x83, 0xC9),
            border: Color32::from_rgb(0xD1, 0xD1, 0xD1),
            text: Color32::from_rgb(0x00, 0x00, 0x00),
            text_dim: Color32::from_rgb(0x6E, 0x6E, 0x6E),
            text_disabled: Color32::from_rgb(0x99, 0x99, 0x99),
            accent: Color32::from_rgb(0x40, 0x83, 0xC9),
            selection_bg: Color32::from_rgb(0x27, 0x75, 0xD7),
            selection_inactive_bg: Color32::from_rgb(0xD5, 0xD5, 0xD5),
            hover_bg: Color32::from_rgb(0xE0, 0xE6, 0xEE),
            error: Color32::from_rgb(0xDB, 0x3B, 0x3B),
            warning: Color32::from_rgb(0xC9, 0x8B, 0x12),
            success: Color32::from_rgb(0x36, 0x8C, 0x40),
            modified: Color32::from_rgb(0x22, 0x5F, 0xB0),
        }
    }

    pub fn for_name(name: &str) -> Self {
        match name {
            "Light" => Self::light(),
            _ => Self::dark(),
        }
    }

    /// Applies matching egui visuals.
    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = if self.dark { Visuals::dark() } else { Visuals::light() };
        v.panel_fill = self.panel_bg;
        v.window_fill = self.panel_bg;
        v.extreme_bg_color = self.panel_bg_darker;
        v.faint_bg_color = self.hover_bg;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = self.selection_bg;
        v.selection.stroke = Stroke::new(1.0, self.text);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        v.widgets.noninteractive.bg_fill = self.panel_bg;
        v.widgets.inactive.bg_fill = if self.dark { Color32::from_rgb(0x4C, 0x50, 0x52) } else { Color32::from_rgb(0xE6, 0xE6, 0xE6) };
        v.widgets.hovered.bg_fill = self.hover_bg;
        v.widgets.active.bg_fill = self.selection_bg;
        v.window_stroke = Stroke::new(1.0, self.border);
        v.window_corner_radius = 4.0.into();
        v.menu_corner_radius = 4.0.into();
        v.widgets.inactive.corner_radius = 3.0.into();
        v.widgets.hovered.corner_radius = 3.0.into();
        v.widgets.active.corner_radius = 3.0.into();
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(96) };
        ctx.set_visuals(v);
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(6.0, 4.0);
            style.spacing.button_padding = egui::vec2(8.0, 3.0);
            style.spacing.menu_margin = egui::Margin::same(6);
        });
    }
}

/// Selects all text of the single-line `TextEdit` behind `resp` (so typing
/// replaces a pre-filled query, as in PyCharm's search fields).
pub fn select_all_text(ui: &egui::Ui, resp: &egui::Response, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
        let n = text.chars().count();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
        state.store(ui.ctx(), resp.id);
    }
}
