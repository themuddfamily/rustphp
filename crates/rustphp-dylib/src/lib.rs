//! Development-only shared library (`dynamic-linking` feature of rustphp-ui).
//!
//! Re-exports the heaviest third-party crates of the UI so that every test
//! executable linking the UI uses them from this one `.so` instead of a static copy.
//! Same pattern as bevy's `dynamic_linking`. Release and packaging builds never
//! enable it.
pub use {
    chrono, crossbeam_channel, eframe, egui, ignore, image, notify, parking_lot, pulldown_cmark,
    regex, resvg, serde_json, similar, toml, ureq,
};
