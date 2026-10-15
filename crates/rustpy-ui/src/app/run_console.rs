//! Shared Run/Services console actions and retained-output exports.
use super::*;
impl IdeApp {
    pub(super) fn handle_run_panel_event(&mut self, event: RunPanelEvent) {
        match event {
            RunPanelEvent::Rerun(id) => self.rerun_session(id),
            RunPanelEvent::Stop(id) => self.run_panel.request_stop(id),
            RunPanelEvent::Close(id) => self.run_panel.request_close(id),
            RunPanelEvent::OpenFile(path, line) => {
                let full = crate::run_panel::resolve_output_path(
                    &self
                        .project
                        .as_ref()
                        .map(|p| p.root.clone())
                        .unwrap_or_default(),
                    &path,
                );
                if full.is_file() {
                    self.mark_nav_jump();
                    self.open_file(&full);
                    if let Some(tab) = self
                        .opened_editor_index(&full)
                        .and_then(|i| self.tabs.get_mut(i))
                    {
                        tab.view.cancel_session_restore();
                        tab.state.go_to_line(line, None);
                    }
                }
            }
            RunPanelEvent::OpenUrl(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    self.open_url(&url);
                }
            }
            RunPanelEvent::SelectInProject(path) => {
                if let Some(project) = &mut self.project {
                    let full = crate::run_panel::resolve_output_path(&project.root, &path);
                    project.tree.selected = Some(full);
                }
            }
            RunPanelEvent::Attach(id) => {
                let target = self
                    .run_panel
                    .sessions
                    .iter()
                    .find(|s| s.id == id && s.is_running())
                    .and_then(|session| {
                        session.process_id().map(|pid| {
                            (
                                pid,
                                session
                                    .config
                                    .as_ref()
                                    .and_then(|cfg| cfg.interpreter.clone()),
                            )
                        })
                    });
                if let Some((pid, interpreter)) = target {
                    self.attach_run_process(
                        pid,
                        interpreter.or_else(|| {
                            self.project
                                .as_ref()
                                .and_then(|p| p.interpreter.as_ref().map(|i| i.path.clone()))
                        }),
                    );
                }
            }
            RunPanelEvent::Services(id) => self.open_process_service(id),
            RunPanelEvent::Hide => self.bottom = None,
            RunPanelEvent::Export(id) => {
                if let Some(text) = self.run_panel.retained_text(id) {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("console-output.txt")
                        .add_filter("Text", &["txt", "log"])
                        .save_file()
                    {
                        match std::fs::write(&path, text) {
                            Ok(()) => {
                                self.set_status(format!("Console exported to {}", path.display()))
                            }
                            Err(error) => {
                                self.set_status(format!("Cannot export console: {error}"))
                            }
                        }
                    }
                }
            }
            RunPanelEvent::Gist(id) => {
                if let Some(text) = self.run_panel.retained_text(id) {
                    self.console_create_gist(text);
                }
            }
            RunPanelEvent::Print(id) => {
                let Some(text) = self.run_panel.retained_text(id) else {
                    return;
                };
                let directory = Settings::system_dir().join("console-prints");
                let path = directory.join(format!("run-{id}.html"));
                let escaped = escape_html(&text);
                let html = format!(
                    "<!doctype html><meta charset=utf-8><title>Run console</title><style>pre{{white-space:pre-wrap;font:12px monospace}}@media print{{button{{display:none}}}}</style><button onclick='window.print()'>Print</button><pre>{escaped}</pre><script>window.addEventListener('load',()=>window.print())</script>"
                );
                match std::fs::create_dir_all(directory).and_then(|_| std::fs::write(&path, html)) {
                    Ok(()) => self.open_url(&file_url(&path)),
                    Err(error) => self.set_status(format!("Cannot prepare console print: {error}")),
                }
            }
        }
    }
}
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::from(if cfg!(windows) { "file:///" } else { "file://" });
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn printing_escapes_output_and_file_url_encodes_paths() {
        assert_eq!(
            escape_html("<script>&\"'"),
            "&lt;script&gt;&amp;&quot;&#39;"
        );
        assert!(file_url(Path::new("/console logs/μ.html")).contains("%20"));
    }
}
