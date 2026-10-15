//! Opt-in bounded local acceptance measurements, not general telemetry.
//! No worker, network, process owner or implicit output directory is created.
use serde_json::{json, Value};
use std::{
    fs::File,
    io::Write,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
struct Sink {
    file: File,
    written: usize,
    typing: Option<(Instant, usize, bool)>,
    completion: Option<Instant>,
    first_frame: bool,
    index: Option<(bool, usize, u64)>,
    mode: Option<(bool, bool)>,
}
static SINK: OnceLock<Option<Mutex<Sink>>> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
fn sink() -> Option<&'static Mutex<Sink>> {
    SINK.get_or_init(|| {
        let path = std::env::var_os("RUSTPY_PERFORMANCE_TRACE")?;
        // Never overwrite an earlier measurement. The final driver owns paths.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .ok()?;
        Some(Mutex::new(Sink {
            file,
            written: 0,
            typing: None,
            completion: None,
            first_frame: false,
            index: None,
            mode: None,
        }))
    })
    .as_ref()
}
pub(crate) fn enabled() -> bool {
    sink().is_some()
}
fn write(sink: &mut Sink, kind: &str, data: Value) {
    if sink.written >= 100_000 {
        return;
    }
    let epoch_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64;
    let row =
        json!({"schema":1,"pid":std::process::id(),"epoch_ns":epoch_ns,"kind":kind,"data":data});
    if let Ok(bytes) = serde_json::to_vec(&row) {
        if sink
            .file
            .write_all(&bytes)
            .and_then(|_| sink.file.write_all(b"\n"))
            .is_ok()
        {
            sink.written += 1;
        }
    }
}
pub(crate) fn event(kind: &str, data: Value) {
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            write(&mut sink, kind, data);
        }
    }
}
pub(crate) fn next_id() -> u64 {
    if enabled() {
        NEXT.fetch_add(1, Ordering::Relaxed)
    } else {
        0
    }
}
pub(crate) fn input(input: &egui::RawInput, document_lines: usize, large_file: bool) {
    if !input
        .events
        .iter()
        .any(|event| matches!(event, egui::Event::Text(_) | egui::Event::Paste(_)))
    {
        return;
    }
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            sink.typing
                .get_or_insert_with(|| (Instant::now(), document_lines, large_file));
        }
    }
}
pub(crate) fn completion_requested() {
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            sink.completion = Some(Instant::now());
        }
    }
}
pub(crate) fn completion_drawn(items: usize) {
    if items == 0 {
        return;
    }
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            if let Some(start) = sink.completion.take() {
                write(
                    &mut sink,
                    "completion_popup",
                    json!({"ms":start.elapsed().as_secs_f64()*1000.0,"items":items}),
                );
            }
        }
    }
}
pub(crate) fn frame(duration: Duration, had_input: bool) {
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            if !sink.first_frame {
                sink.first_frame = true;
                write(&mut sink, "first_frame", json!({}));
            }
            write(
                &mut sink,
                "frame",
                json!({"ms":duration.as_secs_f64()*1000.0,"input":had_input}),
            );
            if let Some((start, document_lines, large_file)) = sink.typing.take() {
                write(
                    &mut sink,
                    "typing_frame",
                    json!({"ms":start.elapsed().as_secs_f64()*1000.0,"document_lines":document_lines,"large_file":large_file}),
                );
            }
        }
    }
}
pub(crate) fn index(busy: bool, files: usize, generation: u64) {
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            if sink.index != Some((busy, files, generation)) {
                sink.index = Some((busy, files, generation));
                write(
                    &mut sink,
                    "index",
                    json!({"busy":busy,"files":files,"generation":generation}),
                );
            }
        }
    }
}

/// Captures the actual current GL context, never a requested backend label.
/// Called by the native AppCreator after context initialization.
pub(crate) fn record_creation_context(cc: &eframe::CreationContext<'_>) {
    if !enabled() {
        return;
    }
    if let Some(gl) = &cc.gl {
        use eframe::glow::HasContext;
        // SAFETY: AppCreator is invoked on the native thread with its GL
        // context current, before handing rendering to the application.
        let (vendor, renderer, version) = unsafe {
            (
                gl.get_parameter_string(eframe::glow::VENDOR),
                gl.get_parameter_string(eframe::glow::RENDERER),
                gl.get_parameter_string(eframe::glow::VERSION),
            )
        };
        event(
            "renderer",
            json!({"backend":"glow","vendor":vendor,"renderer":renderer,"version":version}),
        );
    } else {
        event(
            "renderer_unavailable",
            json!({"reason":"No current GL context; native adapter identity must be captured by its backend"}),
        );
    }
}

pub(crate) fn mode(power_save: bool, indexing: bool) {
    if let Some(sink) = sink() {
        if let Ok(mut sink) = sink.lock() {
            if sink.mode != Some((power_save, indexing)) {
                sink.mode = Some((power_save, indexing));
                write(
                    &mut sink,
                    "mode",
                    json!({"power_save":power_save,"indexing":indexing}),
                );
            }
        }
    }
}
