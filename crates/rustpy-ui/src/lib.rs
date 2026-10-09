//! RustPy IDE — egui/eframe front-end (roadmap §0.3, §1, §5).

pub mod actions;
pub mod app;
pub mod editor;
pub mod project_tree;
pub mod theme;

use std::path::PathBuf;

/// Entry point used by the `rustpy` binary.
pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let mut open_path: Option<PathBuf> = None;
    for a in &args {
        if !a.starts_with('-') {
            open_path = Some(PathBuf::from(a));
        }
    }
    let settings = rustpy_settings::Settings::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("RustPy").with_inner_size([1400.0, 900.0]).with_min_inner_size([640.0, 400.0]).with_app_id("rustpy"),
        ..Default::default()
    };
    eframe::run_native(
        "RustPy",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            Ok(Box::new(app::IdeApp::new(settings, open_path)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
