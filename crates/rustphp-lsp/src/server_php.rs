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
    capabilities.folding_range_provider = None;
    if let Some(lsp_types::CodeActionProviderCapability::Options(options)) =
        &mut capabilities.code_action_provider
    {
        options.code_action_kinds = Some(vec![
            lsp_types::CodeActionKind::QUICKFIX,
            lsp_types::CodeActionKind::REFACTOR_REWRITE,
            lsp_types::CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
        ]);
    }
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
    let state = php::PhpState::new(settings.code_style.php.clone(), cache.clone());
    state.configure_client(&init.capabilities, &settings);
    let (index_tx, index_rx) = crossbeam_channel::unbounded();
    let background = crate::background::Background::default();
    if let Some(root) = &root {
        load_index(&background, &state, root, &settings, &index_tx);
    }
    let (fs_tx, fs_rx) = crossbeam_channel::unbounded();
    let folders = init
        .workspace_folders
        .as_ref()
        .map(|folders| {
            folders
                .iter()
                .filter_map(|f| paths::path_from_uri(&f.uri))
                .collect()
        })
        .unwrap_or_else(|| root.clone().into_iter().collect());
    let mut server = PhpServer {
        sender: connection.sender,
        docs: HashMap::new(),
        state,
        settings,
        root,
        folders,
        fs_tx,
        watcher: None,
        root_generation: 0,
        cache,
        enc,
        index_tx,
        shutdown: false,
        background,
    };
    server.rebind_watcher();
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

fn load_index(
    background: &crate::background::Background,
    state: &Arc<php::PhpState>,
    root: &Path,
    settings: &Settings,
    done: &Sender<()>,
) {
    state.set_action_root(Some(root));
    let (state, root, settings, done) = (
        state.clone(),
        root.to_path_buf(),
        settings.clone(),
        done.clone(),
    );
    let loaded = background.spawn("rustphp-lsp-php-index", move || {
        state.load_project(&root, &settings);
        let _ = done.send(());
    });
    if let Err(error) = loaded {
        log::error!("lsp: cannot start the PHP index thread: {error}");
    }
}

type WatchChanges = (u64, Vec<(PathBuf, lsp_types::FileChangeType)>);

/// Whether watched `changes` require reloading the project index: a relevant
/// file of the project changed. Loading the index materializes the bundled
/// stubs into `cache`, which may lie inside the project; those writes are the
/// server's own, and reloading for them would rebuild the index again while
/// requests run (they then miss cross-file declarations).
fn reload_needed(
    root: Option<&Path>,
    cache: Option<&Path>,
    changes: &[(PathBuf, lsp_types::FileChangeType)],
) -> bool {
    let Some(root) = root else { return false };
    let cache = cache.map(rustphp_core::vfs::normalize_path);
    changes.iter().any(|(path, _)| {
        path.starts_with(root)
            && crate::watcher::relevant(path)
            && !cache
                .as_ref()
                .is_some_and(|cache| rustphp_core::vfs::normalize_path(path).starts_with(cache))
    })
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    use lsp_types::FileChangeType as T;

    #[test]
    fn own_index_cache_writes_never_reload_the_project() {
        let root = Path::new("/project");
        let cache = root.join(".cache/php-index");
        let stub = cache.join("php-runtime-stubs-912ae721/standard/standard.php");
        assert!(!reload_needed(
            Some(root),
            Some(&cache),
            &[(stub.clone(), T::CREATED)]
        ));
        // Through a `..` spelling too.
        let dotted = root.join(".cache/other/../php-index/php-runtime-stubs-1/x.php");
        assert!(!reload_needed(
            Some(root),
            Some(&cache),
            &[(dotted, T::CHANGED)]
        ));
        // Project sources still reload, also in a batch with cache writes.
        let source = root.join("src/Target.php");
        assert!(reload_needed(
            Some(root),
            Some(&cache),
            &[(stub, T::CREATED), (source.clone(), T::CHANGED)]
        ));
        assert!(reload_needed(
            Some(root),
            None,
            &[(source.clone(), T::CHANGED)]
        ));
        assert!(!reload_needed(None, Some(&cache), &[(source, T::CHANGED)]));
    }
}

struct PhpServer {
    sender: Sender<Message>,
    docs: HashMap<PathBuf, Doc>,
    state: Arc<php::PhpState>,
    settings: Settings,
    root: Option<PathBuf>,
    folders: Vec<PathBuf>,
    fs_tx: Sender<WatchChanges>,
    root_generation: u64,
    /// The index cache (materialized bundled stubs among it). It may lie inside
    /// the watched project; its writes are the server's own and never reload.
    cache: Option<PathBuf>,
    watcher: Option<crate::watcher::FsWatcher>,
    enc: Encoding,
    index_tx: Sender<()>,
    shutdown: bool,
    /// Index loads still running; drained when the server drops.
    background: crate::background::Background,
}

impl Drop for PhpServer {
    /// Index loads write the index and stub caches: let them finish before the
    /// owner of the cache directory moves on (crate::background).
    fn drop(&mut self) {
        self.background.wait_idle(crate::background::DRAIN_LIMIT);
    }
}

impl PhpServer {
    fn rebind_watcher(&mut self) {
        self.watcher = None;
        self.root_generation += 1;
        let generation = self.root_generation;
        let tx = self.fs_tx.clone();
        let roots = self.root.clone().into_iter().collect::<Vec<_>>();
        self.watcher = crate::watcher::watch(&roots, move |changes| {
            let _ = tx.send((generation, changes));
        });
    }

    fn set_root(&mut self, root: Option<PathBuf>) {
        if self.root == root {
            return;
        }
        self.root = root;
        // Previous background index builders hold the previous state. They cannot
        // install stale declarations into the newly selected project.
        self.state = self.state.empty_project();
        self.rebind_watcher();
        self.reload();
        self.publish_all();
    }

    fn reload(&self) {
        if let Some(root) = &self.root {
            load_index(
                &self.background,
                &self.state,
                root,
                &self.settings,
                &self.index_tx,
            );
        }
    }

    fn files_changed(&self, changes: Vec<(PathBuf, lsp_types::FileChangeType)>) {
        if reload_needed(self.root.as_deref(), self.cache.as_deref(), &changes) {
            self.reload();
        }
    }

    fn main_loop(
        &mut self,
        incoming: &Receiver<Message>,
        index: &Receiver<()>,
        files: &Receiver<WatchChanges>,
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
                recv(files) -> changes => if let Ok((generation, changes)) = changes {
                    if generation == self.root_generation { self.files_changed(changes); }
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
                            self.set_root(path.parent().map(Path::to_path_buf));
                        }
                        self.state.document_opened(&path);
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
                            self.state.document_closed(&path, doc.version);
                            self.send_diagnostics(&doc, Vec::new());
                        }
                    }
                }
            }
            DidSaveTextDocument::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidSaveTextDocumentParams>(params)
                {
                    if let Some(path) = paths::path_from_uri(&p.text_document.uri) {
                        self.files_changed(vec![(path, lsp_types::FileChangeType::CHANGED)]);
                    }
                }
            }
            DidChangeWatchedFiles::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidChangeWatchedFilesParams>(params)
                {
                    self.files_changed(
                        p.changes
                            .into_iter()
                            .filter_map(|c| paths::path_from_uri(&c.uri).map(|p| (p, c.typ)))
                            .collect(),
                    );
                }
            }
            DidChangeConfiguration::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidChangeConfigurationParams>(params)
                {
                    let section = p.settings.get("rustphp").unwrap_or(&p.settings);
                    let settings = section.get("settings").unwrap_or(section);
                    if let Some(value) = settings.pointer("/inspections/php_unchecked_exceptions") {
                        if let Ok(classes) = serde_json::from_value::<Vec<String>>(value.clone()) {
                            self.settings.inspections.php_unchecked_exceptions = classes;
                            self.state.apply_inspection_settings(&self.settings);
                            self.publish_all();
                        }
                    }
                }
            }
            DidChangeWorkspaceFolders::METHOD => {
                if let Ok(p) =
                    serde_json::from_value::<lsp_types::DidChangeWorkspaceFoldersParams>(params)
                {
                    let removed: Vec<_> = p
                        .event
                        .removed
                        .iter()
                        .filter_map(|f| paths::path_from_uri(&f.uri))
                        .collect();
                    self.folders.retain(|f| !removed.contains(f));
                    for folder in p.event.added {
                        if let Some(path) = paths::path_from_uri(&folder.uri) {
                            if !self.folders.contains(&path) {
                                self.folders.push(path);
                            }
                        }
                    }
                    self.set_root(self.folders.first().cloned());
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
