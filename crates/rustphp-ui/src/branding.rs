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
}
