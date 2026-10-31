//! DBGp proxy registration for team debug proxies: Tools › Xdebug ›
//! "Register IDE…" / "Cancel IDE registration" and the same buttons on
//! Settings › PHP › Debug. The `proxyinit` / `proxystop` exchange runs off
//! the UI thread; its outcome is a notification, and a held registration is
//! cancelled when the IDE stops listening.
use super::IdeApp;
use crate::a11y::DialogWindow;
use crate::i18n::tr_static;
use crate::notifications::NotificationKind;
use rustphp_debug::php::proxy::{self, ProxyRegistration};
use std::sync::mpsc::{channel, Receiver};

pub(super) const NOTIFICATION_GROUP: &str = "PHP Debug";

/// A `proxyinit` / `proxystop` exchange in flight.
struct Pending {
    register: bool,
    registration: ProxyRegistration,
    rx: Receiver<Result<(), String>>,
}

#[derive(Default)]
pub(super) struct PhpProxyUi {
    pub(super) open: bool,
    pub(super) address: String,
    pub(super) idekey: String,
    pending: Option<Pending>,
    /// The registration the proxy holds for this IDE (after a successful
    /// `proxyinit`, until `proxystop` or the listener stops).
    pub(super) registered: Option<ProxyRegistration>,
    /// The last outcome, shown in the dialog and on the settings page.
    pub(super) last_result: Option<Result<String, String>>,
}

impl PhpProxyUi {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// The validation hint for the dialog / settings fields, or the
    /// normalized `(proxy, idekey)` pair.
    pub(super) fn validate(address: &str, idekey: &str) -> Result<(String, String), String> {
        let proxy = proxy::parse_address(address)?;
        let idekey = proxy::validate_idekey(idekey)?.to_string();
        Ok((proxy, idekey))
    }

    /// One line describing the current registration state.
    pub(super) fn status_line(&self) -> Option<String> {
        if let Some(pending) = &self.pending {
            return Some(if pending.register {
                format!(
                    "Registering IDE key '{}' with {}…",
                    pending.registration.idekey, pending.registration.proxy
                )
            } else {
                format!(
                    "Cancelling the registration of '{}' at {}…",
                    pending.registration.idekey, pending.registration.proxy
                )
            });
        }
        if let Some(registration) = &self.registered {
            return Some(registration.describe());
        }
        match &self.last_result {
            Some(Ok(message)) => Some(message.clone()),
            Some(Err(error)) => Some(format!("DBGp proxy: {error}")),
            None => None,
        }
    }
}

impl IdeApp {
    /// Tools › Xdebug › Register IDE… (prefilled from Settings › PHP › Debug).
    pub(super) fn open_php_proxy_dialog(&mut self) {
        let settings = self.settings_ui.php.project.debug.clone();
        if self.php_proxy.address.trim().is_empty() {
            self.php_proxy.address = settings.proxy_address.clone();
        }
        if self.php_proxy.idekey.trim().is_empty() {
            self.php_proxy.idekey = settings.proxy_idekey.clone();
        }
        self.php_proxy.open = true;
    }

    /// Tools › Xdebug › Cancel IDE registration: uses the held registration,
    /// else the configured proxy / IDE key.
    pub(super) fn cancel_php_proxy_registration(&mut self) {
        let (proxy, idekey) = match &self.php_proxy.registered {
            Some(registration) => (registration.proxy.clone(), registration.idekey.clone()),
            None => {
                let settings = &self.settings_ui.php.project.debug;
                (
                    settings.proxy_address.clone(),
                    settings.proxy_idekey.clone(),
                )
            }
        };
        if proxy.trim().is_empty() || idekey.trim().is_empty() {
            self.open_php_proxy_dialog();
            return;
        }
        self.php_proxy_request(false, &proxy, &idekey);
    }

    /// Starts `proxyinit` (`register`) or `proxystop` with the proxy at
    /// `address` and `idekey`; the outcome arrives through [`Self::poll_php_proxy`].
    pub(super) fn php_proxy_request(&mut self, register: bool, address: &str, idekey: &str) {
        if self.php_proxy.busy() {
            self.set_status(tr_static("A DBGp proxy request is still running"));
            return;
        }
        let (proxy, idekey) = match PhpProxyUi::validate(address, idekey) {
            Ok(valid) => valid,
            Err(error) => {
                self.php_proxy.last_result = Some(Err(error.clone()));
                self.notify_error(NOTIFICATION_GROUP, tr_static("DBGp proxy"), error);
                return;
            }
        };
        self.remember_php_proxy_settings(&proxy, &idekey);
        let ide_port = if register {
            match self.ensure_php_listening() {
                Some(port) => port,
                None => {
                    let error = "not listening for debug connections".to_string();
                    self.php_proxy.last_result = Some(Err(error.clone()));
                    self.notify_error(NOTIFICATION_GROUP, tr_static("Register IDE failed"), error);
                    return;
                }
            }
        } else {
            self.php_proxy
                .registered
                .as_ref()
                .map(|registration| registration.ide_port)
                .or(self.php_debug_listening)
                .unwrap_or(0)
        };
        let registration = ProxyRegistration {
            proxy: proxy.clone(),
            idekey: idekey.clone(),
            ide_port,
        };
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("php-dbgp-proxy".into())
            .spawn(move || {
                let result = if register {
                    proxy::register(&proxy, ide_port, &idekey)
                } else {
                    proxy::unregister(&proxy, &idekey)
                };
                let _ = tx.send(result.map(|_| ()).map_err(|error| error.to_string()));
            })
            .expect("spawn the DBGp proxy thread");
        self.php_proxy.pending = Some(Pending {
            register,
            registration,
            rx,
        });
        self.php_proxy.last_result = None;
    }

    /// Stores the proxy address / IDE key with the project's PHP settings.
    fn remember_php_proxy_settings(&mut self, proxy: &str, idekey: &str) {
        let page = &mut self.settings_ui.php;
        if page.project.debug.proxy_address != proxy || page.project.debug.proxy_idekey != idekey {
            page.project.debug.proxy_address = proxy.to_string();
            page.project.debug.proxy_idekey = idekey.to_string();
            if let Some(root) = self.project.as_ref().map(|project| project.root.clone()) {
                if let Err(error) = page.project.save(&root) {
                    log::warn!("Cannot save .rustphp/php.xml: {error}");
                }
            }
        }
        self.php_proxy.address = proxy.to_string();
        self.php_proxy.idekey = idekey.to_string();
    }

    /// Per frame: completes a finished proxy exchange with a notification.
    pub(super) fn poll_php_proxy(&mut self) {
        let Some(pending) = &self.php_proxy.pending else {
            return;
        };
        let result = match pending.rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("the DBGp proxy request ended without a result".into())
            }
        };
        let Pending {
            register,
            registration,
            ..
        } = self.php_proxy.pending.take().expect("pending request");
        match result {
            Ok(()) if register => {
                let message = registration.describe();
                self.php_proxy.registered = Some(registration.clone());
                self.php_proxy.last_result = Some(Ok(message.clone()));
                self.notify(
                    NotificationKind::Info,
                    NOTIFICATION_GROUP,
                    format!(
                        "Registered IDE key '{}' with the DBGp proxy {}",
                        registration.idekey, registration.proxy
                    ),
                    message,
                    Vec::new(),
                );
            }
            Ok(()) => {
                if self.php_proxy.registered.as_ref().is_some_and(|held| {
                    held.proxy == registration.proxy && held.idekey == registration.idekey
                }) {
                    self.php_proxy.registered = None;
                }
                let message = format!(
                    "Cancelled the registration of '{}' at {}",
                    registration.idekey, registration.proxy
                );
                self.php_proxy.last_result = Some(Ok(message.clone()));
                self.notify(
                    NotificationKind::Info,
                    NOTIFICATION_GROUP,
                    message,
                    tr_static("The proxy no longer forwards engine connections with this IDE key to this IDE."),
                    Vec::new(),
                );
            }
            Err(error) => {
                self.php_proxy.last_result = Some(Err(error.clone()));
                self.notify_error(
                    NOTIFICATION_GROUP,
                    if register {
                        tr_static("Register IDE failed")
                    } else {
                        tr_static("Cancel IDE registration failed")
                    },
                    format!("{}: {error}", registration.proxy),
                );
            }
        }
    }

    /// Listening stopped: a held registration would make the proxy forward
    /// to a closed port, so cancel it.
    pub(super) fn release_php_proxy_registration(&mut self) {
        let Some(registration) = self.php_proxy.registered.clone() else {
            return;
        };
        if self.php_proxy.busy() {
            return;
        }
        self.php_proxy_request(false, &registration.proxy, &registration.idekey);
    }

    /// The "Register IDE" dialog.
    pub(super) fn php_proxy_window(&mut self, ctx: &egui::Context) {
        if !self.php_proxy.open {
            return;
        }
        let mut open = true;
        let mut request = None;
        let busy = self.php_proxy.busy();
        let listening = self.php_debug_listening;
        let status = self.php_proxy.status_line();
        let registered = self.php_proxy.registered.is_some();
        egui::Window::new(tr_static("Register IDE with a DBGp Proxy"))
            .id(egui::Id::new("php-dbgp-proxy-dialog"))
            .open(&mut open)
            .resizable(true)
            .default_width(480.0)
            .show_modeless(ctx, |ui| {
                ui.label(tr_static(
                    "A team DBGp proxy (for example Xdebug's dbgpProxy) forwards engine connections carrying your IDE key to this IDE's listening port.",
                ));
                egui::Grid::new("php-dbgp-proxy-fields")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(tr_static("Proxy host:port"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.php_proxy.address)
                                .hint_text("proxy.example.test:9001"),
                        );
                        ui.end_row();
                        ui.label(tr_static("IDE key"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.php_proxy.idekey)
                                .hint_text("your-name"),
                        );
                        ui.end_row();
                    });
                let validation =
                    PhpProxyUi::validate(&self.php_proxy.address, &self.php_proxy.idekey);
                if let Err(hint) = &validation {
                    ui.colored_label(ui.visuals().warn_fg_color, hint);
                }
                match listening {
                    Some(port) => {
                        ui.label(crate::i18n::tr_fmt(
                            "The IDE listens for PHP debug connections on port {port}.",
                            &[("port", &port)],
                        ));
                    }
                    None => {
                        ui.label(tr_static(
                            "Register IDE starts listening for PHP debug connections on the configured Xdebug port.",
                        ));
                    }
                }
                ui.horizontal(|ui| {
                    let ready = validation.is_ok() && !busy;
                    if ui
                        .add_enabled(ready, egui::Button::new(tr_static("Register IDE")))
                        .clicked()
                    {
                        request = Some(true);
                    }
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(tr_static("Cancel IDE registration")),
                        )
                        .clicked()
                    {
                        request = Some(false);
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                if let Some(status) = &status {
                    let color = match &self.php_proxy.last_result {
                        Some(Err(_)) => ui.visuals().error_fg_color,
                        _ => ui.visuals().text_color(),
                    };
                    ui.colored_label(color, status);
                }
                if registered {
                    ui.label(tr_static(
                        "Stopping the PHP debug listener cancels the registration.",
                    ));
                }
            });
        self.php_proxy.open = open;
        if let Some(register) = request {
            let (address, idekey) = (
                self.php_proxy.address.clone(),
                self.php_proxy.idekey.clone(),
            );
            self.php_proxy_request(register, &address, &idekey);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    /// A fake DBGp proxy answering each command with `reply`, recording the commands.
    fn fake_proxy(
        reply: &'static str,
        connections: usize,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            let mut commands = Vec::new();
            for _ in 0..connections {
                let (mut stream, _) = listener.accept().unwrap();
                let mut got = Vec::new();
                let mut byte = [0u8; 1];
                while stream.read(&mut byte).unwrap() == 1 && byte[0] != 0 {
                    got.push(byte[0]);
                }
                let framed = format!("{}\0{reply}\0", reply.len());
                stream.write_all(framed.as_bytes()).unwrap();
                commands.push(String::from_utf8(got).unwrap());
            }
            commands
        });
        (address, handle)
    }

    /// An IDE without a project whose PHP settings listen on any free
    /// Xdebug port (the settings stay loaded for the project-less root).
    fn app() -> IdeApp {
        let mut app = IdeApp::new(rustphp_settings::Settings::default(), None);
        app.settings_ui.php.ensure_loaded(None);
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.debug.zend_port = 0;
        app
    }

    fn settle(app: &mut IdeApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.php_proxy.busy() && Instant::now() < deadline {
            app.poll_php_proxy();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.php_proxy.busy(), "the proxy request did not finish");
    }

    #[test]
    fn validation_hints_cover_address_and_key() {
        assert!(PhpProxyUi::validate("", "k")
            .unwrap_err()
            .contains("host:port"));
        assert!(PhpProxyUi::validate("proxy:9001", "a b")
            .unwrap_err()
            .contains("IDE key"));
        assert_eq!(
            PhpProxyUi::validate(" proxy:9001 ", " ada ").unwrap(),
            ("proxy:9001".into(), "ada".into())
        );
    }

    #[test]
    fn register_and_cancel_notify_and_track_the_registration() {
        let (proxy, commands) = fake_proxy(
            r#"<proxyinit success="1" idekey="ada" address="127.0.0.1" port="9003"/>"#,
            1,
        );
        let mut app = app();
        // Any free Xdebug port: the registration carries whatever the IDE listens on.
        app.php_proxy_request(true, &proxy, "ada");
        assert!(app.php_proxy.busy());
        assert!(app
            .php_proxy
            .status_line()
            .unwrap()
            .starts_with("Registering IDE key 'ada'"));
        settle(&mut app);
        let port = app
            .php_debug_listening
            .expect("listening after Register IDE");
        assert_ne!(port, 0);
        assert_eq!(
            commands.join().unwrap(),
            vec![format!("proxyinit -p {port} -k ada -m 1")]
        );
        let registration = app.php_proxy.registered.clone().expect("registered");
        assert_eq!(
            (
                registration.proxy.as_str(),
                registration.idekey.as_str(),
                registration.ide_port
            ),
            (proxy.as_str(), "ada", port)
        );
        assert_eq!(app.settings_ui.php.project.debug.proxy_address, proxy);
        assert_eq!(app.settings_ui.php.project.debug.proxy_idekey, "ada");
        let last = app.notifications.items().last().expect("notification");
        assert_eq!(last.kind, NotificationKind::Info);
        assert_eq!(last.group, NOTIFICATION_GROUP);
        assert!(
            last.title.contains("Registered IDE key 'ada'"),
            "{}",
            last.title
        );
        assert!(app
            .php_proxy
            .status_line()
            .unwrap()
            .contains(&format!("forwarded to port {port}")));

        // Stopping the listener cancels the registration with the proxy.
        let (proxy2, commands) = fake_proxy(r#"<proxystop success="1" idekey="ada"/>"#, 1);
        app.php_proxy.registered.as_mut().unwrap().proxy = proxy2.clone();
        app.toggle_php_listening();
        assert!(app.php_proxy.busy());
        settle(&mut app);
        assert_eq!(
            commands.join().unwrap(),
            vec!["proxystop -k ada".to_string()]
        );
        assert!(app.php_proxy.registered.is_none());
        let last = app.notifications.items().last().unwrap();
        assert!(
            last.title
                .starts_with("Cancelled the registration of 'ada'"),
            "{}",
            last.title
        );
    }

    #[test]
    fn refused_registration_is_an_error_notification() {
        let (proxy, _) = fake_proxy(
            r#"<proxyinit success="0"><error id="3"><message>IDE Key already exists</message></error></proxyinit>"#,
            1,
        );
        let mut app = app();
        app.php_proxy_request(true, &proxy, "taken");
        settle(&mut app);
        assert!(app.php_proxy.registered.is_none());
        let last = app.notifications.items().last().unwrap();
        assert_eq!(last.kind, NotificationKind::Error);
        assert_eq!(last.title, "Register IDE failed");
        assert!(
            last.body.contains("IDE Key already exists"),
            "{}",
            last.body
        );
        assert!(
            matches!(&app.php_proxy.last_result, Some(Err(error)) if error.contains("IDE Key already exists"))
        );

        // Invalid input never contacts a proxy.
        app.php_proxy_request(true, "nowhere", "taken");
        assert!(!app.php_proxy.busy());
        let last = app.notifications.items().last().unwrap();
        assert_eq!(last.title, "DBGp proxy");
        assert!(last.body.contains("host:port"));
    }
}
