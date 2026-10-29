//! Standalone PHP LSP transport when Python semantic analysis is not compiled in.
//! Uses the same native PHP request handlers as the dual-language server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::Notification as _;
use lsp_types::request::Request as _;
use lsp_types::{InitializeParams, InitializeResult, ServerInfo, Uri};
use rustphp_settings::Settings;

use crate::docs::Doc;
use crate::line_index::Encoding;
use crate::{caps, paths, php};

#[derive(Clone, Debug, Default)]
pub struct ServerOptions {
    pub settings: Option<Settings>,
    pub stub_dir: Option<PathBuf>,
}

pub fn run_stdio() -> anyhow::Result<()> {
    let (connection, threads) = Connection::stdio();
    run(connection, ServerOptions::default())?;
    threads.join()?;
    Ok(())
}

pub fn run(connection: Connection, options: ServerOptions) -> anyhow::Result<()> {
    let (id, params) = connection.initialize_start()?;
    let init: InitializeParams = serde_json::from_value(params)?;
    let enc = Encoding::negotiate(
        init.capabilities
            .general
            .as_ref()
            .and_then(|g| g.position_encodings.as_deref()),
    );
    let mut capabilities = caps::server_capabilities(enc);
    // Do not advertise Python-only methods which the PHP handler cannot implement.
    capabilities.type_definition_provider = None;
    capabilities.implementation_provider = None;
    capabilities.selection_range_provider = None;
    capabilities.semantic_tokens_provider = None;
    capabilities.inlay_hint_provider = None;
    capabilities.call_hierarchy_provider = None;
    if let Some(completion) = &mut capabilities.completion_provider {
        completion.resolve_provider = Some(false);
    }
    connection.initialize_finish(
        id,
        serde_json::to_value(InitializeResult {
            capabilities,
            server_info: Some(ServerInfo {
                name: "rustphp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })?,
    )?;

    let root = initial_root(&init);
    let settings = options.settings.unwrap_or_else(|| {
        let path = Settings::settings_path();
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    });
    let cache = options
        .stub_dir
        .map(|dir| dir.join("php-index"))
        .or_else(rustphp_analysis::php::project::default_cache_dir);
    let state = php::PhpState::new(settings.code_style.php.clone(), cache);
    let (index_tx, index_rx) = crossbeam_channel::unbounded();
    if let Some(root) = &root {
        load_index(&state, root, &settings, &index_tx);
    }
    let mut server = PhpServer {
        sender: connection.sender,
        docs: HashMap::new(),
        state,
        settings,
        root,
        enc,
        index_tx,
        shutdown: false,
    };
    let (fs_tx, fs_rx) = crossbeam_channel::unbounded();
    let _watcher = crate::watcher::watch(
        &server.root.clone().into_iter().collect::<Vec<_>>(),
        move |changes| {
            let _ = fs_tx.send(changes);
        },
    );
    server.main_loop(&connection.receiver, &index_rx, &fs_rx)
}

#[allow(deprecated)]
fn initial_root(init: &InitializeParams) -> Option<PathBuf> {
    init.workspace_folders
        .as_ref()
        .and_then(|folders| folders.first())
        .and_then(|folder| paths::path_from_uri(&folder.uri))
        .or_else(|| init.root_uri.as_ref().and_then(paths::path_from_uri))
        .or_else(|| init.root_path.as_ref().map(PathBuf::from))
}

fn load_index(state: &Arc<php::PhpState>, root: &Path, settings: &Settings, done: &Sender<()>) {
    if !php::PhpState::is_php_project(root) {
        return;
    }
    let (state, root, settings, done) = (
        state.clone(),
        root.to_path_buf(),
        settings.clone(),
        done.clone(),
    );
    std::thread::spawn(move || {
        state.load_project(&root, &settings);
        let _ = done.send(());
    });
}

struct PhpServer {
    sender: Sender<Message>,
    docs: HashMap<PathBuf, Doc>,
    state: Arc<php::PhpState>,
    settings: Settings,
    root: Option<PathBuf>,
    enc: Encoding,
    index_tx: Sender<()>,
    shutdown: bool,
}

impl PhpServer {
    fn main_loop(
        &mut self,
        incoming: &Receiver<Message>,
        index: &Receiver<()>,
        files: &Receiver<Vec<(PathBuf, lsp_types::FileChangeType)>>,
    ) -> anyhow::Result<()> {
        loop {
            crossbeam_channel::select! {
                recv(incoming) -> message => match message {
                    Ok(Message::Request(request)) => self.request(request),
                    Ok(Message::Notification(notification)) => {
                        if notification.method == lsp_types::notification::Exit::METHOD {
                            return if self.shutdown { Ok(()) } else {
                                Err(anyhow::anyhow!("exit notification received before shutdown"))
                            };
                        }
                        self.notification(notification);
                    }
                    Ok(Message::Response(_)) => {},
                    Err(_) => return Err(anyhow::anyhow!("the client closed the connection")),
                },
                recv(files) -> changes => if changes.is_ok() {
                    if let Some(root) = &self.root { load_index(&self.state, root, &self.settings, &self.index_tx); }
                },
                recv(index) -> ready => if ready.is_ok() {
                    self.publish_all();
                },
            }
        }
    }

    fn request(&mut self, request: Request) {
        let response = if request.method == lsp_types::request::Shutdown::METHOD {
            self.shutdown = true;
            Response::new_ok(request.id, ())
        } else if self.shutdown {
            Response::new_err(
                request.id,
                ErrorCode::InvalidRequest as i32,
                "server is shutting down".into(),
            )
        } else if request.method == "workspace/symbol"
            || (php::handles(&request.method)
                && request
                    .params
                    .pointer("/textDocument/uri")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|uri| uri.parse::<Uri>().ok())
                    .and_then(|uri| paths::path_from_uri(&uri))
                    .is_some_and(|path| php::is_php(&path)))
        {
            let id = request.id;
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                php::handle(
                    &self.state,
                    &self.docs,
                    self.enc,
                    &request.method,
                    &request.params,
                )
            })) {
                Ok(Ok(value)) => Response::new_ok(id, value),
                Ok(Err(error)) => Response::new_err(id, error.code, error.message),
                Err(_) => Response::new_err(
                    id,
                    ErrorCode::InternalError as i32,
                    "PHP request failed".into(),
                ),
            }
        } else {
            Response::new_err(
                request.id,
                ErrorCode::MethodNotFound as i32,
                "unsupported request".into(),
            )
        };
        let _ = self.sender.send(Message::Response(response));
    }

    fn notification(&mut self, notification: Notification) {
        use lsp_types::notification::*;
        let params = notification.params;
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidOpenTextDocumentParams>(params)
                {
                    let td = p.text_document;
                    if let Some(path) =
                        paths::path_from_uri(&td.uri).filter(|path| php::is_php(path))
                    {
                        if self.root.is_none() {
                            self.root = path.parent().map(Path::to_path_buf);
                            if let Some(root) = &self.root {
                                load_index(&self.state, root, &self.settings, &self.index_tx);
                            }
                        }
                        self.docs.insert(
                            path.clone(),
                            Doc::new(td.uri, path.clone(), td.version, &td.language_id, td.text),
                        );
                        self.publish(&path);
                    }
                }
            }
            DidChangeTextDocument::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidChangeTextDocumentParams>(params)
                {
                    if let Some(path) = paths::path_from_uri(&p.text_document.uri) {
                        if let Some(doc) = self.docs.get_mut(&path) {
                            doc.apply_changes(p.text_document.version, p.content_changes, self.enc);
                            self.publish(&path);
                        }
                    }
                }
            }
            DidCloseTextDocument::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidCloseTextDocumentParams>(params)
                {
                    if let Some(path) = paths::path_from_uri(&p.text_document.uri) {
                        if let Some(doc) = self.docs.remove(&path) {
                            self.send_diagnostics(&doc, Vec::new());
                        }
                    }
                }
            }
            DidSaveTextDocument::METHOD | DidChangeWatchedFiles::METHOD => {
                if let Some(root) = &self.root {
                    load_index(&self.state, root, &self.settings, &self.index_tx);
                }
                self.publish_all();
            }
            DidChangeWorkspaceFolders::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidChangeWorkspaceFoldersParams>(params)
                {
                    if let Some(folder) = p.event.added.first() {
                        self.root = paths::path_from_uri(&folder.uri);
                        if let Some(root) = &self.root {
                            load_index(&self.state, root, &self.settings, &self.index_tx);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn publish_all(&self) {
        for path in self.docs.keys() {
            self.publish(path);
        }
    }

    fn publish(&self, path: &Path) {
        if let Some(doc) = self.docs.get(path) {
            self.send_diagnostics(
                doc,
                php::diagnostics(&self.state, &self.docs, path, self.enc),
            );
        }
    }

    fn send_diagnostics(&self, doc: &Doc, diagnostics: Vec<serde_json::Value>) {
        let notification = Notification::new(
            lsp_types::notification::PublishDiagnostics::METHOD.into(),
            serde_json::json!({"uri": doc.uri.as_str(), "version": doc.version, "diagnostics": diagnostics}),
        );
        let _ = self.sender.send(Message::Notification(notification));
    }
}
