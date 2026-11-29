//! Offline Xdebug and Zend Debugger browser helpers, opened from Tools / the PHP debug toolbar.
use super::IdeApp;
use crate::a11y::DialogWindow;
use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::php_run::DEFAULT_IDE_KEY;
use rustphp_run::php::web::{
    browser_helper, zend_toolbar_helper, zend_web_page_url, BrowserHelper,
};
use std::io::Write;

#[derive(Default)]
pub(super) struct BrowserHelperUi {
    pub(super) open: bool,
    key: String,
    zend: bool,
    /// Zend trigger cookies as a `Cookie:` header value (`name=value; …`).
    cookies: String,
    client_host: String,
    web_url: String,
}

impl BrowserHelperUi {
    fn helper(&self) -> Result<BrowserHelper, String> {
        if self.zend {
            zend_toolbar_helper(&self.cookies)
        } else {
            browser_helper(&self.key)
        }
    }

    fn zend_url(&self, port: u16) -> Result<String, String> {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.target = self.web_url.trim().to_string();
        zend_web_page_url(&spec, &self.client_host, port)
    }

    /// "Generate trigger cookies": the individual `start_debug`, `debug_host`,
    /// `debug_port`, `debug_stop` cookies the Zend Debugger engine reads, for
    /// the reachable IDE host and listener port.
    fn generate_zend_cookie(&mut self, port: u16) -> Result<(), String> {
        let trigger = rustphp_debug::php::zend_web::ZendTrigger::new(&self.client_host, port)?;
        self.cookies = trigger.cookie();
        Ok(())
    }
}

impl IdeApp {
    pub(super) fn open_php_browser_helper(&mut self) {
        if self.php_browser_helper.key.is_empty() {
            self.php_browser_helper.key = DEFAULT_IDE_KEY.into();
        }
        if self.php_browser_helper.client_host.is_empty() {
            self.php_browser_helper.client_host = "127.0.0.1".into();
        }
        self.php_browser_helper.open = true;
    }

    pub(super) fn php_browser_helper_window(&mut self, ctx: &egui::Context) {
        if !self.php_browser_helper.open {
            return;
        }
        let mut open = true;
        let mut status = None;
        let mut zend_url = None;
        let zend_port = self.settings_ui.php.project.debug.zend_port;
        egui::Window::new(crate::i18n::tr_static("PHP Browser Debugger Helper"))
            .id(egui::Id::new("php-browser-helper"))
            .open(&mut open)
            .resizable(true)
            .show_modeless(ctx, |ui| {
                ui.label(crate::i18n::tr_static("Start listening for PHP debug connections before triggering a request."));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.php_browser_helper.zend, false, "Xdebug");
                    ui.selectable_value(&mut self.php_browser_helper.zend, true, "Zend Debugger");
                });
                if self.php_browser_helper.zend {
                    ui.label(crate::i18n::tr_static("Zend Debugger starts a session for requests carrying the start_debug parameters as cookies. Generate them for this IDE, or paste the exact cookies from your toolbar (name=value; name=value)."));
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Trigger cookies:"));
                        ui.text_edit_singleline(&mut self.php_browser_helper.cookies);
                    });
                    if ui
                        .add_enabled(zend_port != 0, egui::Button::new(crate::i18n::tr_static("Generate trigger cookies")))
                        .on_hover_text(crate::i18n::tr_static("start_debug=1; debug_host=<reachable IDE host>; debug_port=<Zend listener port>; debug_stop=1"))
                        .clicked()
                    {
                        if let Err(error) = self.php_browser_helper.generate_zend_cookie(zend_port) {
                            status = Some(error);
                        }
                    }
                    ui.separator();
                    ui.label(crate::i18n::tr_static("Alternatively, debug one web page using Zend's start_debug query. The IDE address must be reachable from that web server (127.0.0.1 only for a local server)."));
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Web page URL:"));
                        ui.text_edit_singleline(&mut self.php_browser_helper.web_url);
                    });
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Reachable IDE host:"));
                        ui.text_edit_singleline(&mut self.php_browser_helper.client_host);
                        ui.label(crate::i18n::tr_fmt("Zend listener port: {port}", &[("port", &zend_port)]));
                    });
                    let ready = zend_port != 0
                        && url::Url::parse(self.php_browser_helper.web_url.trim())
                            .is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
                    if ui
                        .add_enabled(ready, egui::Button::new(crate::i18n::tr_static("Start Zend debugger for this page")))
                        .clicked()
                    {
                        zend_url = Some(self.php_browser_helper.zend_url(zend_port));
                    }
                    if zend_port == 0 {
                        ui.colored_label(ui.visuals().error_fg_color, crate::i18n::tr_static("Enable the Zend listener in Settings › PHP › Debug first."));
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("IDE key / session:"));
                        ui.text_edit_singleline(&mut self.php_browser_helper.key);
                    });
                }
                match self.php_browser_helper.helper() {
                    Ok(helper) => {
                        ui.label(crate::i18n::tr_static("Drag links from the offline page into browser bookmarks, or copy each bookmarklet below."));
                        for (label, script) in &helper.bookmarklets {
                            ui.horizontal(|ui| {
                                ui.label(*label);
                                if ui.button(format!("Copy {label}")).clicked() {
                                    ui.ctx().copy_text(script.clone());
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr_static("Copy offline HTML")).clicked() {
                                ui.ctx().copy_text(helper.html.clone());
                            }
                            if ui.button(crate::i18n::tr_static("Open offline helper page")).clicked() {
                                // NamedTempFile uses a unique file outside the project and web root.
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
                        if self.php_browser_helper.zend {
                            ui.label(crate::i18n::tr_static("Bookmarklets set or expire only the supplied Zend toolbar cookie for the current host. They never contact the server from this helper page."));
                        } else {
                            ui.label(crate::i18n::tr_static("Start debugger sets XDEBUG_SESSION and XDEBUG_TRIGGER on the current site. Debug this page also reloads it. Stop debugger expires both cookies (undo); it does not stop the IDE listener."));
                            ui.label(crate::i18n::tr_static("Browser extensions: configure your Xdebug Helper extension with the same IDE key, enable Debug for the target site, and turn it off afterward. Xdebug 3 needs xdebug.mode=debug and xdebug.start_with_request=trigger; the server must connect to the IDE listener."));
                        }
                        ui.label(crate::i18n::tr_static("The helper is generated locally; it never installs files in your web root or contacts a server."));
                    }
                    Err(error) => {
                        if self.php_browser_helper.zend && self.php_browser_helper.cookies.trim().is_empty() {
                            ui.label(crate::i18n::tr_static("Supply a toolbar cookie to enable bookmarklets; the web-page URL action above does not require one."));
                        } else {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    }
                }
            });
        self.php_browser_helper.open = open;
        if let Some(result) = zend_url {
            match result {
                Ok(url) => {
                    self.ensure_php_listening();
                    if self.php_debug.zend.is_some() {
                        self.open_web_url(&url, None, false);
                        self.set_status(format!("Opened {url} with the Zend Debugger trigger"));
                    } else {
                        self.set_status("The Zend Debugger listener did not start; check Settings › PHP › Debug");
                    }
                }
                Err(error) => self.set_status(error),
            }
        }
        if let Some(status) = status {
            self.set_status(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zend_bookmarklets_require_the_actual_toolbar_cookie() {
        let mut state = BrowserHelperUi {
            zend: true,
            client_host: "127.0.0.1".into(),
            web_url: "https://example.test/path?item=1#top".into(),
            ..Default::default()
        };
        assert!(state.helper().is_err());
        assert_eq!(
            state.zend_url(10137).unwrap(),
            "https://example.test/path?item=1&start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1#top"
        );
        state.cookies = "ZendDebuggerCookie=captured%2Fvalue".into();
        let helper = state.helper().unwrap();
        assert!(helper.bookmarklets[0].1.contains("captured%2Fvalue"));
        assert!(!helper.bookmarklets[0].1.contains("XDEBUG_TRIGGER"));
        assert!(state.zend_url(0).is_err());
    }

    #[test]
    fn generated_zend_cookie_matches_the_web_trigger() {
        let mut state = BrowserHelperUi {
            zend: true,
            client_host: "10.0.0.5".into(),
            ..Default::default()
        };
        state.generate_zend_cookie(10137).unwrap();
        // The individual cookies the engine reads (Zend Debugger 9.2.0
        // ignores one ZendDebuggerCookie holding the query).
        assert_eq!(
            state.cookies,
            "start_debug=1; debug_host=10.0.0.5; debug_port=10137; debug_stop=1"
        );
        let helper = state.helper().unwrap();
        let start = &helper.bookmarklets[0].1;
        for (name, value) in [
            ("start_debug", "1"),
            ("debug_host", "10.0.0.5"),
            ("debug_port", "10137"),
            ("debug_stop", "1"),
        ] {
            assert!(
                start.contains(&format!("document.cookie=\"{name}\"+'='+\"{value}\"")),
                "{start}"
            );
        }
        assert!(!start.contains("ZendDebuggerCookie"));
        state.client_host = "bad host".into();
        assert!(state.generate_zend_cookie(10137).is_err());
        assert!(state.generate_zend_cookie(0).is_err());
    }
}
