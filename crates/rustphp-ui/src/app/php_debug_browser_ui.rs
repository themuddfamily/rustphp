//! Offline Xdebug browser helper, opened from Tools / the PHP debug toolbar.
use super::IdeApp;
use rustphp_project::php_run::DEFAULT_IDE_KEY;
use rustphp_run::php::web::browser_helper;
use std::io::Write;

#[derive(Default)]
pub(super) struct BrowserHelperUi {
    pub(super) open: bool,
    key: String,
}

impl IdeApp {
    pub(super) fn open_php_browser_helper(&mut self) {
        if self.php_browser_helper.key.is_empty() {
            self.php_browser_helper.key = DEFAULT_IDE_KEY.into();
        }
        self.php_browser_helper.open = true;
    }

    pub(super) fn php_browser_helper_window(&mut self, ctx: &egui::Context) {
        if !self.php_browser_helper.open {
            return;
        }
        let mut open = true;
        let mut status = None;
        egui::Window::new("PHP Browser Debugger Helper")
            .id(egui::Id::new("php-browser-helper"))
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                ui.label("Start listening for PHP debug connections before triggering a request.");
                ui.horizontal(|ui| {
                    ui.label("IDE key / session:");
                    ui.text_edit_singleline(&mut self.php_browser_helper.key);
                });
                match browser_helper(&self.php_browser_helper.key) {
                    Ok(helper) => {
                        ui.label("Drag links from the offline page into browser bookmarks, or copy each bookmarklet below.");
                        for (label, script) in &helper.bookmarklets {
                            ui.horizontal(|ui| {
                                ui.label(*label);
                                if ui.button(format!("Copy {label}")).clicked() {
                                    ui.ctx().copy_text(script.clone());
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Copy offline HTML").clicked() {
                                ui.ctx().copy_text(helper.html.clone());
                            }
                            if ui.button("Open offline helper page").clicked() {
                                // NamedTempFile uses a unique file outside the project and web root.
                                // The user may retain it as a browser bookmark source.
                                let result = (|| -> Result<String, String> {
                                    let mut file = tempfile::Builder::new()
                                        .prefix("rustphp-browser-helper-")
                                        .suffix(".html")
                                        .tempfile()
                                        .map_err(|e| e.to_string())?;
                                    file.write_all(helper.html.as_bytes())
                                        .map_err(|e| e.to_string())?;
                                    let (_, path) = file.keep().map_err(|e| e.to_string())?;
                                    url::Url::from_file_path(path)
                                        .map(|url| url.to_string())
                                        .map_err(|_| "Could not form the offline helper URL".into())
                                })();
                                match result {
                                    Ok(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                                    Err(err) => status = Some(format!("Cannot open browser helper: {err}")),
                                }
                            }
                        });
                        ui.separator();
                        ui.label("Start debugger sets XDEBUG_SESSION and XDEBUG_TRIGGER on the current site. Debug this page also reloads it. Stop debugger expires both cookies (undo); it does not stop the IDE listener.");
                        ui.label("Browser extensions: configure your Xdebug Helper extension with the same IDE key, enable Debug for the target site, and turn it off afterward. Xdebug 3 needs xdebug.mode=debug and xdebug.start_with_request=trigger; the server must connect to the IDE listener.");
                        ui.label("The helper is generated locally; it never installs files in your web root or contacts a server.");
                    }
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            });
        self.php_browser_helper.open = open;
        if let Some(status) = status {
            self.set_status(status);
        }
    }
}
