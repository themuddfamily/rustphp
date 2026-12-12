//! Actual native child-webview integration, not a text preview or browser-launch substitute.
//!
//! Build the desktop binary with `--features native-web-preview` to include Wry.
//! Windows requires the WebView2 runtime; macOS uses WKWebView. Linux requires
//! GTK3 + WebKitGTK 4.1 development/runtime packages (for example
//! libgtk-3-dev and libwebkit2gtk-4.1-dev). The eframe/winit child-window path
//! uses X11; run the IDE through XWayland on Wayland desktops. A GTK-native
//! Wayland host would require replacing the outer winit window/container.
//! Wry/GTK are optional so source-only/headless builds do not acquire desktop
//! engine dependencies. The UI reports an unavailable engine explicitly.
use crossbeam_channel::Sender;
#[derive(Clone, Debug)]
pub enum Event {
    #[cfg(feature = "native-web-preview")]
    Title(String),
    #[cfg(feature = "native-web-preview")]
    Navigated(String),
    #[cfg(feature = "native-web-preview")]
    External(String),
}
#[derive(Default)]
pub struct Host {
    id: u64,
    #[cfg(feature = "native-web-preview")]
    view: Option<wry::WebView>,
    /// Dropped after `view` (field order).
    #[cfg(all(feature = "native-web-preview", windows))]
    context: Option<wry::WebContext>,
    current_url: Option<String>,
    #[cfg(feature = "native-web-preview")]
    visible: std::cell::Cell<bool>,
    #[cfg(test)]
    hide_requests: std::cell::Cell<usize>,
}
impl Host {
    pub fn available() -> bool {
        cfg!(feature = "native-web-preview")
    }
    pub fn id(&self) -> Option<u64> {
        self.current_url.as_ref().map(|_| self.id)
    }
    pub fn is_open(&self) -> bool {
        self.current_url.is_some()
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn hide(&self) {
        #[cfg(test)]
        self.hide_requests.set(self.hide_requests.get() + 1);
        #[cfg(feature = "native-web-preview")]
        if self.visible.get()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.set_visible(false).is_ok())
        {
            self.visible.set(false);
        }
    }
    #[cfg(test)]
    pub(crate) fn hide_requests(&self) -> usize {
        self.hide_requests.get()
    }
    pub fn pump(&self) {
        #[cfg(all(feature = "native-web-preview", target_os = "linux"))]
        if gtk::is_initialized_main_thread() {
            for _ in 0..16 {
                if !gtk::events_pending() {
                    break;
                }
                gtk::main_iteration_do(false);
            }
        }
    }
    pub fn navigate(
        &mut self,
        frame: &impl raw_window_handle::HasWindowHandle,
        url: &str,
        rect: egui::Rect,
        scale: f32,
        javascript: bool,
        events: Sender<Event>,
    ) -> Result<(), String> {
        #[cfg(not(feature = "native-web-preview"))]
        {
            let _ = (frame, url, rect, scale, javascript, events);
            Err("This build has no native browser engine. Build with native-web-preview (WebView2 / WKWebView / WebKitGTK). External browsers remain separate actions.".into())
        }
        #[cfg(feature = "native-web-preview")]
        {
            self.reset();
            #[cfg(target_os = "linux")]
            {
                let handle = frame.window_handle().map_err(|e| e.to_string())?;
                if matches!(
                    handle.as_raw(),
                    wry::raw_window_handle::RawWindowHandle::Wayland(_)
                ) {
                    return Err(
                        "Embedded preview requires the X11/XWayland backend with this eframe host"
                            .into(),
                    );
                }
                gtk::init().map_err(|e| format!("Cannot initialize WebKitGTK host: {e}"))?;
            }
            let origin = url::Url::parse(url).map_err(|e| e.to_string())?.origin();
            let navigation = events.clone();
            let popup = events.clone();
            let title = events;
            // Without a data directory WebView2 keeps its profile in
            // `<exe>.WebView2` beside the executable: unwritable under Program
            // Files (the preview fails to start) and left behind in a per-user
            // install folder after uninstall. Keep it with RustPHP's rebuildable
            // state instead (`--system-dir`/`RUSTPHP_SYSTEM_DIR` honoured).
            #[cfg(windows)]
            let mut context = {
                let directory = rustphp_settings::Settings::system_dir().join("webview2");
                std::fs::create_dir_all(&directory)
                    .map_err(|e| format!("Cannot create {}: {e}", directory.display()))?;
                wry::WebContext::new(Some(directory))
            };
            #[cfg(windows)]
            let builder = wry::WebViewBuilder::new_with_web_context(&mut context);
            #[cfg(not(windows))]
            let builder = wry::WebViewBuilder::new();
            let mut builder = builder
                .with_url(url)
                .with_bounds(bounds(rect, scale))
                .with_visible(false)
                .with_incognito(true)
                .with_focused(false)
                .with_clipboard(false)
                .with_autoplay(false)
                .with_navigation_handler(move |url| {
                    let allowed = url == "about:blank"
                        || url::Url::parse(&url).is_ok_and(|u| {
                            u.origin() == origin && matches!(u.scheme(), "http" | "https")
                        });
                    if !allowed {
                        log::info!("web preview: refused navigation to another origin: {url}");
                    }
                    let _ = navigation.try_send(if allowed {
                        Event::Navigated(url)
                    } else {
                        Event::External(url)
                    });
                    allowed
                })
                .with_new_window_req_handler(move |url, _| {
                    let _ = popup.try_send(Event::External(url));
                    wry::NewWindowResponse::Deny
                })
                .with_download_started_handler(|_, _| false)
                .with_permission_handler(|_| wry::PermissionResponse::Deny)
                .with_document_title_changed_handler(move |value| {
                    let _ = title.try_send(Event::Title(value));
                });
            if !javascript {
                builder = builder.with_javascript_disabled();
            }
            let view = builder
                .build_as_child(frame)
                .map_err(|e| format!("Cannot create embedded webview: {e}"))?;
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            self.id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.view = Some(view);
            #[cfg(windows)]
            {
                self.context = Some(context);
            }
            self.current_url = Some(url.into());
            Ok(())
        }
    }
    pub fn show(&self, rect: egui::Rect, scale: f32, zoom: f64) -> Result<(), String> {
        #[cfg(feature = "native-web-preview")]
        if let Some(view) = &self.view {
            view.set_bounds(bounds(rect, scale))
                .map_err(|e| e.to_string())?;
            view.zoom(zoom.clamp(0.25, 4.)).map_err(|e| e.to_string())?;
            // Wry's GTK backend maps/unmaps real widgets here. Preserve a
            // stable mapped child across egui repaints while GTK dispatches.
            if !self.visible.get() {
                view.set_visible(true).map_err(|e| e.to_string())?;
                self.visible.set(true);
            }
        }
        let _ = (rect, scale, zoom);
        Ok(())
    }
    pub fn reload(&self) -> Result<(), String> {
        #[cfg(feature = "native-web-preview")]
        if let Some(view) = &self.view {
            return view.reload().map_err(|e| e.to_string());
        }
        Ok(())
    }
    pub fn back(&self) -> Result<(), String> {
        #[cfg(feature = "native-web-preview")]
        if let Some(view) = &self.view {
            return view.go_back().map_err(|e| e.to_string());
        }
        Ok(())
    }
    pub fn forward(&self) -> Result<(), String> {
        #[cfg(feature = "native-web-preview")]
        if let Some(view) = &self.view {
            return view.go_forward().map_err(|e| e.to_string());
        }
        Ok(())
    }
}
#[cfg(feature = "native-web-preview")]
fn bounds(rect: egui::Rect, scale: f32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(
            (rect.left() * scale) as i32,
            (rect.top() * scale) as i32,
        )
        .into(),
        size: wry::dpi::PhysicalSize::new(
            (rect.width() * scale).max(1.) as u32,
            (rect.height() * scale).max(1.) as u32,
        )
        .into(),
    }
}

/// `RUSTPHP_WEBKIT_ACCEPTANCE=1` with an X server (Xvfb; never a visible
/// desktop): the actual WebKitGTK child view is created inside an eframe X11
/// window, loads a page from a local HTTP server, runs its JavaScript (the
/// title it sets reaches [`Event::Title`]), and follows a link
/// ([`Event::Navigated`]) to a second page whose script reports back, and a
/// cross-origin navigation is refused ([`Event::External`], never requested).
#[cfg(all(test, feature = "native-web-preview", target_os = "linux"))]
mod webkit_acceptance {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    fn serve() -> (u16, crossbeam_channel::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let _ = tx.send(path.clone());
                let body = if path.starts_with("/next") {
                    // Another origin (localhost, not 127.0.0.1): refused as External.
                    format!("<html><head><title>next</title></head><body><script>document.title='next-'+(6*7);setTimeout(()=>location.href='http://localhost:{port}/blocked',300)</script></body></html>")
                } else {
                    "<html><head><title>first</title></head><body><a id=l href=\"/next\">n</a><script>document.title='js-'+(6*7);setTimeout(()=>document.getElementById('l').click(),300)</script></body></html>".to_string()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            }
        });
        (port, rx)
    }

    struct Probe {
        host: Host,
        url: String,
        started: bool,
        events: (Sender<Event>, crossbeam_channel::Receiver<Event>),
        seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        deadline: Instant,
    }

    impl eframe::App for Probe {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            ui.label("WebKitGTK acceptance");
            if !self.started {
                if let Some(window) = eframe::native_window::get(&ctx, egui::ViewportId::ROOT) {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(10., 40.), egui::vec2(600., 400.));
                    self.host
                        .navigate(
                            window.as_ref(),
                            &self.url,
                            rect,
                            1.0,
                            true,
                            self.events.0.clone(),
                        )
                        .expect("WebKitGTK child view");
                    self.host.show(rect, 1.0, 1.0).expect("show child view");
                    self.started = true;
                }
            }
            self.host.pump();
            let mut seen = self.seen.lock().unwrap();
            while let Ok(event) = self.events.1.try_recv() {
                seen.push(match event {
                    Event::Title(title) => format!("title:{title}"),
                    Event::Navigated(url) => format!("nav:{url}"),
                    Event::External(url) => format!("external:{url}"),
                });
            }
            if seen.iter().any(|e| e.starts_with("external:")) || Instant::now() > self.deadline {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(20));
        }
    }

    #[test]
    fn webkitgtk_child_view_loads_runs_javascript_and_follows_a_link() {
        if std::env::var("RUSTPHP_WEBKIT_ACCEPTANCE").as_deref() != Ok("1") {
            return;
        }
        assert!(Host::available());
        let (port, requests) = serve();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let probe = Probe {
            host: Host::default(),
            url: format!("http://127.0.0.1:{port}/"),
            started: false,
            events: crossbeam_channel::unbounded(),
            seen: seen.clone(),
            deadline: Instant::now() + Duration::from_secs(60),
        };
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([640., 480.]),
            event_loop_builder: Some(Box::new(|builder| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                builder.with_any_thread(true);
            })),
            ..Default::default()
        };
        eframe::run_native(
            "webkit-acceptance",
            options,
            Box::new(|_| Ok(Box::new(probe))),
        )
        .expect("eframe X11 window");
        let seen = seen.lock().unwrap().clone();
        let paths: Vec<String> = requests.try_iter().collect();
        eprintln!("events: {seen:?}\nrequests: {paths:?}");
        assert!(seen.iter().any(|e| e == "title:js-42"), "{seen:?}");
        assert!(
            seen.iter()
                .any(|e| e.starts_with("nav:") && e.ends_with("/next")),
            "{seen:?}"
        );
        assert!(seen.iter().any(|e| e == "title:next-42"), "{seen:?}");
        assert!(
            seen.iter()
                .any(|e| e == &format!("external:http://localhost:{port}/blocked")),
            "{seen:?}"
        );
        std::thread::sleep(Duration::from_millis(300));
        let paths: Vec<String> = paths.into_iter().chain(requests.try_iter()).collect();
        assert!(
            paths.iter().any(|p| p == "/") && paths.iter().any(|p| p == "/next"),
            "{paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p == "/blocked"),
            "cross-origin load was not refused: {paths:?}"
        );
    }
}
