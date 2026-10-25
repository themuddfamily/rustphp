//! RustPHP's logo and window identity for native windows and the About dialog. The PNG is
//! rendered from packaging/linux/rustphp.svg by packaging/generate-icons.py.

use std::sync::{Arc, OnceLock};

/// The 256 px RustPHP logo.
pub(crate) const LOGO_PNG: &[u8] = include_bytes!("../assets/icons/rustphp-256.png");

/// The decoded logo as a window icon (taskbar, Alt+Tab, title bar).
pub(crate) fn window_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| Arc::new(eframe::icon_data::from_png_bytes(LOGO_PNG).unwrap_or_default()))
        .clone()
}

/// A viewport with RustPHP's window class and icon.
pub(crate) fn viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_app_id(rustphp_core::identity::window_class())
        .with_icon(window_icon())
}

/// The logo as a texture for egui widgets (About dialog, Welcome screen).
pub(crate) fn logo_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("rustphp_logo_texture");
    if let Some(texture) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return texture;
    }
    let icon = window_icon();
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let texture = ctx.load_texture("rustphp-logo", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

/// A short first-frame splash, extended only while the initial project index builds.
pub(crate) fn splash_visible(
    elapsed: f64,
    indexing: bool,
    scripted: bool,
    dialog_open: bool,
) -> bool {
    !scripted && !dialog_open && elapsed < 2.0 && (elapsed < 0.9 || indexing)
}

/// Startup splash while the workspace opens and its first index is built.
pub(crate) fn startup_splash(ctx: &egui::Context, theme: &crate::theme::UiTheme, indexing: bool) {
    egui::Area::new(egui::Id::new("rustphp_startup_splash"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .corner_radius(12.0)
                .inner_margin(egui::Margin::same(24))
                .show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 32.0).clamp(240.0, 380.0));
                    ui.vertical_centered(|ui| {
                        let logo = logo_texture(ctx);
                        ui.add(egui::Image::new(&logo).fit_to_exact_size(egui::Vec2::splat(88.0)));
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("RustPHP")
                                .size(28.0)
                                .strong()
                                .color(theme.text),
                        );
                        ui.label(
                            egui::RichText::new(rustphp_core::identity::DESCRIPTION)
                                .color(theme.text_dim),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(if indexing {
                                "Indexing PHP project…"
                            } else {
                                "Opening workspace…"
                            });
                        });
                    });
                });
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn logo_decodes_at_256_px() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        // Opaque rust-orange rim on the left edge, transparent corner.
        let px = |x: usize, y: usize| &icon.rgba[(y * 256 + x) * 4..(y * 256 + x) * 4 + 4];
        assert_eq!(px(0, 0)[3], 0);
        assert_eq!(px(12, 128)[3], 255);
    }

    #[test]
    fn startup_splash_yields_to_dialogs_and_scripted_input() {
        use super::splash_visible;
        assert!(splash_visible(0.5, false, false, false));
        assert!(splash_visible(1.2, true, false, false));
        assert!(!splash_visible(1.2, false, false, false));
        assert!(!splash_visible(2.1, true, false, false));
        assert!(!splash_visible(0.5, true, true, false));
        assert!(!splash_visible(0.5, true, false, true));
    }
}
