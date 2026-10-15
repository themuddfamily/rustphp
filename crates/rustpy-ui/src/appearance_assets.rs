//! Local, bounded appearance assets; source/editor documents are never rewritten.
use egui::{Pos2, Rect};
use rustpy_settings::menus::Background;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, Receiver},
    Arc,
};
static DECODING: AtomicBool = AtomicBool::new(false);
struct DecodeLease;
impl Drop for DecodeLease {
    fn drop(&mut self) {
        DECODING.store(false, Ordering::Release);
    }
}
struct Loading {
    path: String,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<Result<egui::ColorImage, String>>,
}
impl Drop for Loading {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
#[derive(Default)]
pub struct BackgroundAsset {
    requested: String,
    loading: Option<Loading>,
    texture: Option<egui::TextureHandle>,
    pub error: Option<String>,
    cancelled: bool,
    waiting: bool,
}
#[derive(Clone)]
struct Paint {
    texture: egui::TextureHandle,
    preferences: Background,
}
fn key() -> egui::Id {
    egui::Id::new("appearance-background-image")
}
impl BackgroundAsset {
    pub fn cancel(&mut self) {
        self.loading = None;
        self.waiting = false;
        self.cancelled = true;
    }
    pub fn loading(&self) -> bool {
        self.loading.is_some() || self.waiting
    }
    pub fn update(&mut self, ctx: &egui::Context, preferences: &Background) {
        if self.requested != preferences.path {
            self.requested = preferences.path.clone();
            self.loading = None;
            self.texture = None;
            self.error = None;
            self.cancelled = false;
            self.waiting = !self.requested.trim().is_empty();
            ctx.data_mut(|data| data.remove::<Paint>(key()));
        }
        if self.waiting {
            if DECODING
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                self.waiting = false;
                let lease = DecodeLease;
                let path = self.requested.clone();
                let task_path = path.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                let (tx, rx) = sync_channel(1);
                let repaint = ctx.clone();
                match std::thread::Builder::new()
                    .name("appearance-image".into())
                    .spawn(move || {
                        let _lease = lease;
                        let result = decode(&task_path, &worker_cancel);
                        if !worker_cancel.load(Ordering::Relaxed) {
                            let _ = tx.send(result);
                            repaint.request_repaint();
                        }
                    }) {
                    Ok(_) => {
                        self.loading = Some(Loading {
                            path,
                            cancel,
                            receiver: rx,
                        })
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        if let Some(load) = &self.loading {
            match load.receiver.try_recv() {
                Ok(result) => {
                    let path = load.path.clone();
                    self.loading = None;
                    if path == self.requested && !self.cancelled {
                        match result {
                            Ok(image) => {
                                self.texture = Some(ctx.load_texture(
                                    "appearance-background",
                                    image,
                                    egui::TextureOptions::LINEAR_REPEAT,
                                ))
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.error = Some("Background image worker stopped".into());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        ctx.data_mut(|data| {
            if let Some(texture) = &self.texture {
                data.insert_temp(
                    key(),
                    Paint {
                        texture: texture.clone(),
                        preferences: preferences.clone(),
                    },
                );
            } else {
                data.remove::<Paint>(key());
            }
        });
    }
    pub fn retry(&mut self) {
        self.requested = String::new();
    }
}
fn decode(path: &str, cancel: &AtomicBool) -> Result<egui::ColorImage, String> {
    use std::io::Read;
    let path = std::path::Path::new(path);
    if !path.extension().and_then(|s| s.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico"
        )
    }) {
        return Err("Choose a local PNG, JPEG, GIF, BMP, WebP or ICO image".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > 16 * 1024 * 1024 {
        return Err("Background images are limited to 16 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 || cancel.load(Ordering::Relaxed) {
        return Err("Background image cancelled or too large".into());
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?.to_rgba8();
    if cancel.load(Ordering::Relaxed) {
        return Err("Background image cancelled".into());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}
pub fn paint(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, editor: bool) {
    let Some(image) = ctx.data(|data| data.get_temp::<Paint>(key())) else {
        return;
    };
    let p = &image.preferences;
    if (editor && !p.editor)
        || (!editor && !p.empty_frame)
        || p.opacity <= 0.0
        || !rect.is_positive()
    {
        return;
    }
    let size = image.texture.size_vec2();
    let (target, uv) = match p.placement.as_str() {
        "Stretch" => (rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))),
        "Tile" => (
            rect,
            Rect::from_min_max(
                Pos2::ZERO,
                Pos2::new(
                    rect.width() / size.x.max(1.0),
                    rect.height() / size.y.max(1.0),
                ),
            ),
        ),
        _ => {
            let scale = if p.placement == "Fill" {
                (rect.width() / size.x).max(rect.height() / size.y)
            } else {
                (rect.width() / size.x).min(rect.height() / size.y)
            };
            (
                Rect::from_center_size(rect.center(), size * scale),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            )
        }
    };
    let alpha = if p.opacity.is_finite() {
        (p.opacity.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        0
    };
    painter
        .with_clip_rect(rect.intersect(painter.clip_rect()))
        .image(
            image.texture.id(),
            target,
            uv,
            egui::Color32::from_white_alpha(alpha),
        );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn non_image_paths_are_rejected_before_opening() {
        assert!(decode("never-open-user-data.csv", &AtomicBool::new(false))
            .unwrap_err()
            .contains("Choose a local"));
    }
    #[test]
    fn dropping_owned_worker_requests_cancellation() {
        let cancel = Arc::new(AtomicBool::new(false));
        let (_, rx) = sync_channel(1);
        drop(Loading {
            path: "image.png".into(),
            cancel: cancel.clone(),
            receiver: rx,
        });
        assert!(cancel.load(Ordering::Relaxed));
    }
}
