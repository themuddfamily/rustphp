//! The PHP server profile (Intelephense / Phpactor discovery, managed install,
//! Settings › PHP › Language Server) and the mapping of LSP results onto IDE
//! surfaces: Quick Documentation, Parameter Info, Find Usages, Structure,
//! Go to Class/Symbol, folding, semantic highlighting, inlay hints, Alt+Enter
//! and the hierarchy tool window. Everything here is keyed by the server
//! profile, not by language, so the web servers get the same wiring.
use super::*;
use rustphp_run::php_language_server as php_server;
use rustphp_settings::php_language_server::{Engine, LANGUAGE_LEVELS, LICENCE_SECRET_KEY};

/// Background `npm` install of the pinned Intelephense.
pub(in crate::app) struct Install {
    events: std::sync::mpsc::Receiver<InstallEvent>,
    pub(in crate::app) progress: String,
}
enum InstallEvent {
    Progress(String),
    Done(Result<PathBuf, String>),
}

/// The document-level requests sent after each edit pause.
const DOCUMENT_INSIGHT: [Kind; 4] = [
    Kind::DocumentSymbols,
    Kind::FoldingRange,
    Kind::SemanticTokens,
    Kind::InlayHints,
];

fn track(server: &mut Server, id: u64, pending: Pending) {
    if server.pending.len() >= 32 {
        if let Some(old) = server.pending.keys().next().copied() {
            server.client.cancel(old);
            server.pending.remove(&old);
        }
    }
    server.pending.insert(id, pending);
}

fn uri_path(uri: Option<&str>) -> Option<PathBuf> {
    url::Url::parse(uri?).ok()?.to_file_path().ok()
}

/// The PHP server's program and arguments: the user path, the managed
/// install, or a search of `PATH` (slow where `PATH` has many or mounted
/// folders, so an automatic start resolves it off the UI thread first).
pub(in crate::app) fn php_resolve(
    php: &rustphp_settings::php_language_server::PhpLanguageServer,
    web_node: &str,
    root: &Path,
) -> Result<php_server::Launch, String> {
    let node = if php.node.trim().is_empty() {
        web_node
    } else {
        php.node.as_str()
    };
    match php.engine {
        Engine::Intelephense => php_server::resolve_intelephense(
            &php.intelephense_path,
            node,
            &rustphp_settings::Settings::system_dir(),
            root,
            php.max_memory,
        ),
        Engine::Phpactor => php_server::resolve_phpactor(&php.phpactor_path, root),
        Engine::Native | Engine::Off => Err("The PHP language server is off".into()),
    }
}

impl IdeApp {
    // ----- server profile ------------------------------------------------

    /// The server profile of `path`: the web languages by extension, and PHP
    /// by Settings › PHP › Language Server file associations.
    pub(in crate::app) fn web_language(&self, path: &Path) -> Option<(&'static str, &'static str)> {
        if let Some(found) = protocol::language(path) {
            return Some(found);
        }
        let name = path.file_name()?.to_str()?;
        self.settings
            .php_language_server
            .associated(name)
            .then_some(("php", "php"))
    }
    pub(in crate::app) fn web_enabled(&self, kind: &str) -> bool {
        if kind == "php" {
            self.settings.php_language_server.engine.external()
        } else {
            self.settings.web_development.enabled
        }
    }
    /// The settings a running server was started from; a change restarts it.
    pub(in crate::app) fn web_spec(
        &self,
        kind: &str,
    ) -> Option<rustphp_settings::web_development::Server> {
        if kind != "php" {
            return self
                .settings
                .web_development
                .servers
                .get(kind)
                .filter(|server| server.enabled)
                .cloned();
        }
        let php = &self.settings.php_language_server;
        if !php.engine.external() {
            return None;
        }
        Some(rustphp_settings::web_development::Server {
            enabled: true,
            executable: match php.engine {
                Engine::Phpactor => php.phpactor_path.clone(),
                _ => php.intelephense_path.clone(),
            },
            arguments: php.arguments.clone(),
            initialization: serde_json::to_value(php).unwrap_or_default(),
        })
    }
    pub(super) fn web_automatic(&self, snapshot: &Snapshot) -> bool {
        match self.web_key(snapshot) {
            Some((_, kind)) if kind == "php" => {
                let php = &self.settings.php_language_server;
                php.automatic && php.engine.external()
            }
            _ => self.settings.web_development.automatic,
        }
    }
    pub(in crate::app) fn web_configuration(&self, kind: &str) -> Value {
        if kind == "php" {
            self.settings.php_language_server.configuration()
        } else {
            self.settings.web_development.configuration.clone()
        }
    }
    /// Resolves the PHP server command line, its initialization options and
    /// where it was found. The licence key is read from the password safe.
    pub(in crate::app) fn php_launch(
        &self,
        root: &Path,
    ) -> Result<(PathBuf, Vec<String>, Value, String), String> {
        let php = &self.settings.php_language_server;
        let system = rustphp_settings::Settings::system_dir();
        let launch = php_resolve(php, &self.settings.web_development.node, root)?;
        let mut args = launch.args;
        args.extend(
            php.arguments
                .iter()
                .filter(|argument| !argument.trim().is_empty())
                .cloned(),
        );
        // Server caches live in the system directory: Intelephense's storage,
        // and a per-project Phpactor index (Phpactor otherwise writes to the
        // user cache, and fails references while that directory is missing).
        let storage = match php.engine {
            Engine::Phpactor => {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                root.hash(&mut hasher);
                system
                    .join("lsp/phpactor/index")
                    .join(format!("{:016x}", hasher.finish()))
            }
            _ => php_server::managed_dir(&system).join("storage"),
        };
        let licence = (php.engine == Engine::Intelephense && php.licence_key_stored)
            .then(|| rustphp_secrets::get(LICENCE_SECRET_KEY).ok().flatten())
            .flatten();
        let initialization =
            php.initialization_options(&storage.display().to_string(), licence.as_deref());
        // The cache directory the server will use, including a user override.
        for key in ["storagePath", "indexer.index_path"] {
            if let Some(path) = initialization[key]
                .as_str()
                .filter(|path| !path.contains('%'))
            {
                let _ = std::fs::create_dir_all(path);
            }
        }
        Ok((launch.program, args, initialization, launch.origin))
    }
    pub(in crate::app) fn start_php_install(&mut self) {
        if self.web_languages.install.is_some() {
            return;
        }
        let npm = self.settings.web_development.npm.clone();
        let system = rustphp_settings::Settings::system_dir();
        let (sender, events) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("intelephense-install".into())
            .spawn(move || {
                let result = php_server::install_intelephense(&npm, &system, |line| {
                    let _ = sender.send(InstallEvent::Progress(line));
                });
                let _ = sender.send(InstallEvent::Done(result));
            })
            .ok();
        self.web_languages.install = Some(Install {
            events,
            progress: "Starting download…".into(),
        });
    }
    pub(in crate::app) fn poll_php_install(&mut self) {
        let Some(install) = self.web_languages.install.as_mut() else {
            return;
        };
        let mut done = None;
        for event in install.events.try_iter() {
            match event {
                InstallEvent::Progress(line) => install.progress = line,
                InstallEvent::Done(result) => done = Some(result),
            }
        }
        let progress = install.progress.clone();
        if done.is_none() && !progress.is_empty() {
            if self.web_languages.messages.back() != Some(&progress) {
                self.web_languages.message(progress);
            }
            return;
        }
        let Some(result) = done else { return };
        self.web_languages.install = None;
        match result {
            Ok(entry) => {
                self.web_languages.last_error.clear();
                let message = format!("Intelephense installed: {}", entry.display());
                self.web_languages.message(message.clone());
                self.set_status(message);
            }
            Err(error) => {
                self.web_languages.message(error.clone());
                self.set_status(error);
            }
        }
    }
    pub(in crate::app) fn web_format_options(&self) -> Value {
        json!({"tabSize": 4, "insertSpaces": true, "trimTrailingWhitespace": true})
    }
    /// The selected range of the snapshot's editor, as an LSP range.
    pub(super) fn web_selection(&self, snapshot: &Snapshot) -> Option<Value> {
        let tab = self.tabs.iter().find(|tab| tab.view.id == snapshot.view)?;
        let caret = tab.state.primary();
        if !caret.has_selection() {
            return None;
        }
        let range = caret.range();
        Some(json!({
            "start": protocol::position(&snapshot.source, usize::from(range.start())),
            "end": protocol::position(&snapshot.source, usize::from(range.end())),
        }))
    }

    // ----- requests ------------------------------------------------------

    /// After an edit pause, asks every ready server for the outline, folding
    /// ranges, semantic tokens and inlay hints of its open documents.
    pub(in crate::app) fn request_document_insight(&mut self, keys: &[Key]) {
        for key in keys {
            let due = self
                .web_languages
                .servers
                .get(key)
                .filter(|server| server.client.ready && !server.client.is_stopping())
                .map(|server| {
                    server
                        .open
                        .iter()
                        .filter(|(_, open)| {
                            open.insight != Some(open.protocol)
                                && open.changed.elapsed() >= std::time::Duration::from_millis(250)
                        })
                        .map(|(path, open)| (path.clone(), open.snapshot.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for (path, snapshot) in due {
                if !self.web_current(&snapshot, false) {
                    continue;
                }
                let Some(server) = self.web_languages.servers.get_mut(key) else {
                    break;
                };
                let uri = file_uri(&path).unwrap_or_default();
                for kind in DOCUMENT_INSIGHT {
                    // PHP folding is native; the two sources are never mixed.
                    if !supports(&server.capabilities, kind)
                        || (kind == Kind::FoldingRange && key.1 == "php")
                    {
                        continue;
                    }
                    let mut params = json!({"textDocument": {"uri": uri}});
                    if kind == Kind::InlayHints {
                        params["range"] = json!({
                            "start": {"line": 0, "character": 0},
                            "end": protocol::position(&snapshot.source, snapshot.source.len()),
                        });
                    }
                    if let Ok(id) = server.client.request(method(kind), params) {
                        track(
                            server,
                            id,
                            Pending {
                                kind,
                                snapshot: snapshot.clone(),
                                fallback: None,
                            },
                        );
                    }
                }
                if let Some(open) = server.open.get_mut(&path) {
                    open.insight = Some(open.protocol);
                }
            }
        }
    }
    /// Go to Class / Go to Symbol: one `workspace/symbol` per changed query.
    pub(in crate::app) fn request_workspace_symbols(&mut self) {
        let Some(query) = self.everywhere.symbol_query().map(str::to_owned) else {
            self.web_languages.symbol_query.clear();
            return;
        };
        if query == self.web_languages.symbol_query {
            return;
        }
        self.web_languages.symbol_query = query.clone();
        let root = self.project.as_ref().map(|project| project.root.clone());
        for (key, server) in &mut self.web_languages.servers {
            if Some(&key.0) != root.as_ref()
                || !server.client.ready
                || server.client.is_stopping()
                || !supports(&server.capabilities, Kind::WorkspaceSymbols)
            {
                continue;
            }
            let Some(snapshot) = server
                .open
                .values()
                .next()
                .map(|open| open.snapshot.clone())
            else {
                continue;
            };
            if let Ok(id) = server
                .client
                .request(method(Kind::WorkspaceSymbols), json!({ "query": query }))
            {
                track(
                    server,
                    id,
                    Pending {
                        kind: Kind::WorkspaceSymbols,
                        snapshot,
                        fallback: Some(json!(query)),
                    },
                );
            }
        }
    }
    /// Ctrl+P (and automatic Parameter Info after `(` / `,`).
    pub(in crate::app) fn web_signature_help(&mut self, explicit: bool) -> bool {
        let Some(snapshot) = self.web_snapshot() else {
            return false;
        };
        if !explicit
            && !self
                .web_key(&snapshot)
                .and_then(|key| self.web_languages.servers.get(&key))
                .is_some_and(|server| server.client.ready && server.client.is_running())
        {
            return false;
        }
        self.param_info_at = Some((snapshot.view, snapshot.version, snapshot.caret));
        self.web_request(Kind::SignatureHelp)
    }
    pub(in crate::app) fn web_type_definition(&mut self) -> bool {
        self.web_snapshot().is_some() && self.web_request(Kind::TypeDefinition)
    }
    pub(in crate::app) fn web_implementation(&mut self) -> bool {
        self.web_snapshot().is_some() && self.web_request(Kind::Implementation)
    }
    /// Call Hierarchy (Ctrl+Alt+H) and Type Hierarchy (Ctrl+H).
    pub(in crate::app) fn web_hierarchy(&mut self, kind: HierarchyKind) -> bool {
        let request = match kind {
            HierarchyKind::Callers => Kind::PrepareCallHierarchy(true),
            HierarchyKind::Callees => Kind::PrepareCallHierarchy(false),
            HierarchyKind::Supertypes => Kind::PrepareTypeHierarchy(true),
            HierarchyKind::Subtypes | HierarchyKind::Both => Kind::PrepareTypeHierarchy(false),
            HierarchyKind::Method => return false,
        };
        self.web_snapshot().is_some() && self.web_request(request)
    }

    // ----- results -------------------------------------------------------

    fn web_tab(&self, snapshot: &Snapshot) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.view.id == snapshot.view
                && tab.state.doc.identity() == snapshot.document
                && tab.state.path.as_ref() == Some(&snapshot.path)
        })
    }
    pub(super) fn web_show_hover(&mut self, key: &Key, snapshot: &Snapshot, result: &Value) {
        let text = protocol::text(&result["contents"]);
        self.web_languages.hover = text.clone();
        if text.trim().is_empty() {
            self.set_status("No documentation found");
            return;
        }
        if let Some(index) = self.web_tab(snapshot) {
            self.show_language_server_documentation(
                index,
                snapshot.caret,
                &text,
                format!("{} language server", key.1),
            );
        }
    }
    pub(super) fn web_show_signature(&mut self, snapshot: &Snapshot, result: &Value) {
        let signatures = result["signatures"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if signatures.is_empty() {
            self.param_info = None;
            self.set_status("No parameter info available");
            return;
        }
        let active_parameter = result["activeParameter"].as_u64();
        let labels = signatures
            .iter()
            .take(64)
            .map(|signature| {
                let label = protocol::text(&signature["label"]);
                let params = protocol::parameter_ranges(
                    &label,
                    signature["parameters"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                );
                let active = signature["activeParameter"]
                    .as_u64()
                    .or(active_parameter)
                    .map(|index| index as usize)
                    .filter(|index| *index < params.len());
                rustphp_semantic::features::SignatureLabel {
                    label,
                    params,
                    active,
                }
            })
            .collect::<Vec<_>>();
        let selected =
            (result["activeSignature"].as_u64().unwrap_or(0) as usize).min(labels.len() - 1);
        let docstring = Some(protocol::text(&signatures[selected]["documentation"]))
            .filter(|doc| !doc.trim().is_empty());
        let chosen = labels[selected].clone();
        self.param_info = Some(rustphp_semantic::features::SignatureHelp {
            label: chosen.label,
            params: chosen.params,
            active: chosen.active,
            docstring,
            overloads: labels.len(),
            signatures: labels,
            active_signature: selected,
        });
        self.param_info_at = Some((snapshot.view, snapshot.version, snapshot.caret));
    }
    /// Find Usages (Alt+F7): references fill the Find tool window.
    pub(super) fn web_usages(&mut self, snapshot: &Snapshot, result: &Value) {
        let mut usages = Vec::new();
        for value in result.as_array().into_iter().flatten().take(5000) {
            let Some(path) = uri_path(value["uri"].as_str()) else {
                continue;
            };
            if !self.web_path_allowed(snapshot, &path) {
                continue;
            }
            let Ok(source) = self.web_source(&path) else {
                continue;
            };
            let Ok(range) = protocol::range(&source, &value["range"]) else {
                continue;
            };
            let start = usize::from(range.start());
            let line_start = source[..start].rfind('\n').map_or(0, |at| at + 1);
            let line_end = source[start..]
                .find('\n')
                .map_or(source.len(), |at| start + at);
            usages.push(rustphp_semantic::usages::Usage {
                path: path.clone(),
                range,
                line: source[..start].matches('\n').count(),
                column: start - line_start,
                line_text: source[line_start..line_end].trim_end_matches('\r').into(),
                is_write: false,
                is_definition: path == snapshot.path && range.contains_inclusive(snapshot.caret),
                dynamic: false,
                non_code: false,
            });
        }
        let name = {
            let end = usize::from(snapshot.caret);
            let start = protocol::word_start(&snapshot.source, end, true);
            let end = end
                + snapshot.source[end..]
                    .find(|c: char| !rustphp_core::is_ident_continue(c))
                    .unwrap_or(snapshot.source.len() - end);
            snapshot.source[start..end].to_owned()
        };
        if usages.is_empty() {
            self.set_status(format!("No usages of '{name}' found"));
            return;
        }
        self.set_status(format!("{} usage(s) of '{name}'", usages.len()));
        self.usages_title = format!("Usages of '{name}' ({})", usages.len());
        self.usages = usages.clone();
        self.usage_ui.adopt(
            self.usages_title.clone(),
            usages
                .into_iter()
                .map(rustphp_search::usages::results::Hit::from_usage)
                .collect(),
        );
        self.usage_ui.target = Some(crate::app::usage_results_ui::Target {
            path: snapshot.path.clone(),
            offset: snapshot.caret,
            name,
        });
        self.bottom = Some(BottomTool::Find);
    }
    /// The outline for the Structure tool window and File Structure popup.
    pub(super) fn web_document_symbols(&mut self, snapshot: &Snapshot, result: &Value) {
        use crate::editor::syntax_support::{StructureItem, StructureKind};
        fn kind(value: &Value) -> StructureKind {
            match value.as_u64() {
                Some(2 | 3 | 4 | 5 | 10 | 11 | 23) => StructureKind::Class,
                Some(6 | 9) => StructureKind::Method,
                Some(12) => StructureKind::Function,
                _ => StructureKind::Variable,
            }
        }
        fn walk(source: &str, values: &[Value], depth: usize, out: &mut Vec<StructureItem>) {
            for value in values {
                if out.len() >= 16384 || depth > 32 {
                    return;
                }
                // DocumentSymbol (hierarchical) or SymbolInformation (flat).
                let full = value
                    .get("range")
                    .or_else(|| value.get("location").map(|location| &location["range"]));
                let Some(Ok(range)) = full.map(|range| protocol::range(source, range)) else {
                    continue;
                };
                let name_range = value
                    .get("selectionRange")
                    .and_then(|range| protocol::range(source, range).ok())
                    .unwrap_or(range);
                out.push(StructureItem {
                    name: protocol::text(&value["name"]),
                    detail: value["detail"].as_str().unwrap_or_default().to_owned(),
                    kind: kind(&value["kind"]),
                    range,
                    name_range,
                    depth,
                    line: source[..usize::from(range.start())].matches('\n').count(),
                });
                if let Some(children) = value["children"].as_array() {
                    walk(source, children, depth + 1, out);
                }
            }
        }
        let mut items = Vec::new();
        walk(
            &snapshot.source,
            result.as_array().map(Vec::as_slice).unwrap_or_default(),
            0,
            &mut items,
        );
        if result.as_array().is_some_and(|rows| {
            rows.first()
                .is_some_and(|row| row.get("location").is_some())
        }) {
            // Flat symbol information: nest by containment.
            items.sort_by_key(|item| (item.range.start(), std::cmp::Reverse(item.range.end())));
            let mut stack: Vec<TextRange> = Vec::new();
            for item in &mut items {
                while stack
                    .last()
                    .is_some_and(|outer| !(outer.contains_range(item.range)))
                {
                    stack.pop();
                }
                item.depth = stack.len();
                stack.push(item.range);
            }
        }
        if let Some(index) = self.web_tab(snapshot) {
            self.tabs[index].state.set_external_structure(items);
            self.structure_ui.invalidate();
        }
    }
    pub(super) fn web_workspace_symbols(&mut self, pending: &Pending, result: &Value) {
        let query = pending
            .fallback
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or_default();
        if self.everywhere.symbol_query() != Some(query) {
            return;
        }
        let mut symbols = Vec::new();
        for value in result.as_array().into_iter().flatten().take(500) {
            let location = &value["location"];
            let Some(path) = uri_path(location["uri"].as_str()) else {
                continue;
            };
            if !self.web_path_allowed(&pending.snapshot, &path) {
                continue;
            }
            let kind = match value["kind"].as_u64() {
                Some(5 | 10 | 11 | 23) => Some(rustphp_index::SymbolKind::Class),
                Some(12) => Some(rustphp_index::SymbolKind::Function),
                Some(6 | 9) => Some(rustphp_index::SymbolKind::Method),
                Some(14 | 22) => Some(rustphp_index::SymbolKind::Constant),
                Some(7 | 8 | 13) => Some(rustphp_index::SymbolKind::Variable),
                _ => None,
            };
            symbols.push((
                protocol::text(&value["name"]),
                value["containerName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                path,
                location["range"]["start"]["line"].as_u64().unwrap_or(0) as usize,
                kind,
            ));
        }
        self.everywhere
            .set_language_server_symbols(query.to_owned(), symbols);
    }
    pub(super) fn web_folding(&mut self, snapshot: &Snapshot, result: &Value) {
        let folds = result
            .as_array()
            .into_iter()
            .flatten()
            .take(5000)
            .filter_map(|value| {
                let first = value["startLine"].as_u64()? as usize;
                let last = value["endLine"].as_u64()? as usize;
                let placeholder = value["collapsedText"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        match value["kind"].as_str() {
                            Some("imports") => "use ...",
                            Some("comment") => "/* ... */",
                            _ => "{...}",
                        }
                        .into()
                    });
                (last > first).then_some((first, last, placeholder))
            })
            .collect();
        if let Some(index) = self.web_tab(snapshot) {
            self.tabs[index].state.set_external_folds(folds);
        }
    }
    pub(super) fn web_semantic_tokens(&mut self, key: &Key, snapshot: &Snapshot, result: &Value) {
        let Some(legend) = self.web_languages.servers.get(key).map(|server| {
            server.capabilities["semanticTokensProvider"]["legend"]["tokenTypes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(protocol::text)
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        let data = result["data"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let tokens = match protocol::semantic_tokens(&snapshot.source, data, &legend) {
            Ok(tokens) => tokens,
            Err(error) => {
                self.web_languages.message(format!("{}: {error}", key.1));
                return;
            }
        };
        let spans = tokens
            .into_iter()
            .filter_map(|(range, kind)| {
                Some(rustphp_highlight::Span {
                    range,
                    tag: semantic_tag(&kind)?,
                })
            })
            .collect();
        if let Some(index) = self.web_tab(snapshot) {
            self.tabs[index]
                .state
                .set_external_highlights(snapshot.version, spans);
        }
    }
    pub(super) fn web_inlay_hints(&mut self, snapshot: &Snapshot, result: &Value) {
        use rustphp_semantic::features::{InlayHint, InlayKind};
        let mut hints = result
            .as_array()
            .into_iter()
            .flatten()
            .take(5000)
            .filter_map(|value| {
                let offset = protocol::offset(&snapshot.source, &value["position"]).ok()?;
                let label = match &value["label"] {
                    Value::Array(parts) => parts
                        .iter()
                        .map(|part| protocol::text(&part["value"]))
                        .collect(),
                    other => protocol::text(other),
                };
                let label = label.trim().to_owned();
                (!label.is_empty()).then(|| InlayHint {
                    offset: TextSize::new(offset as u32),
                    label,
                    kind: if value["kind"].as_u64() == Some(1) {
                        InlayKind::Type
                    } else {
                        InlayKind::Parameter
                    },
                })
            })
            .collect::<Vec<_>>();
        hints.sort_by_key(|hint| hint.offset);
        if let Some(index) = self.web_tab(snapshot) {
            if self.tabs[index].state.doc.version() == snapshot.version {
                self.tabs[index].state.inlay_hints = hints;
            }
        }
    }
    /// Alt+Enter: server code actions as intention actions at the caret.
    pub(super) fn web_show_intentions(&mut self, snapshot: &Snapshot) {
        let mut quick = std::collections::HashSet::new();
        let mut fixes = Vec::new();
        for (_, _, action) in &self.web_languages.actions {
            let title = protocol::text(&action["title"]);
            if title.is_empty()
                || action.get("disabled").is_some()
                || self.settings.disabled_intentions.contains(&title)
                || fixes.iter().any(|fix: &QuickFix| fix.title == title)
            {
                continue;
            }
            if action["kind"]
                .as_str()
                .is_some_and(|kind| kind.starts_with("quickfix"))
            {
                quick.insert(title.clone());
            }
            fixes.push(QuickFix {
                title,
                edits: Vec::new(),
            });
        }
        if fixes.is_empty() {
            self.set_status("No context actions available at this location");
            return;
        }
        // Grouped like built-in intentions, with the inspection-management
        // rows for the server's diagnostics at the caret.
        self.prepare_intention_management(&mut fixes, &quick);
        let at = Some((snapshot.view, snapshot.version, snapshot.caret));
        self.intentions = Some((fixes, 0));
        self.intentions_at = at;
        self.web_languages.intention_at = at;
    }
    /// Applies a chosen server code action; false when `title` is not one of
    /// the actions offered for `at`.
    pub(in crate::app) fn web_apply_intention(
        &mut self,
        title: &str,
        at: Option<(egui::Id, u64, TextSize)>,
    ) -> bool {
        if at.is_none() || self.web_languages.intention_at != at {
            return false;
        }
        self.web_languages.intention_at = None;
        let Some((key, snapshot, action)) = self
            .web_languages
            .actions
            .iter()
            .find(|(_, _, action)| protocol::text(&action["title"]) == title)
            .cloned()
        else {
            return false;
        };
        self.web_process_action(key, snapshot, action);
        true
    }
    fn web_hierarchy_node(
        &self,
        snapshot: &Snapshot,
        item: &Value,
    ) -> Option<rustphp_semantic::hierarchy::HierarchyNode> {
        let path = uri_path(item["uri"].as_str())?;
        if !self.web_path_allowed(snapshot, &path) {
            return None;
        }
        let source = self.web_source(&path).ok()?;
        let range = item
            .get("selectionRange")
            .or_else(|| item.get("range"))
            .and_then(|range| protocol::range(&source, range).ok())?;
        Some(rustphp_semantic::hierarchy::HierarchyNode {
            name: protocol::text(&item["name"]),
            path,
            range,
            detail: item["detail"].as_str().unwrap_or_default().to_owned(),
            children: Vec::new(),
        })
    }
    pub(super) fn web_hierarchy_result(&mut self, key: &Key, pending: Pending, result: &Value) {
        match pending.kind {
            Kind::PrepareCallHierarchy(incoming) | Kind::PrepareTypeHierarchy(incoming) => {
                let Some(item) = result.as_array().and_then(|items| items.first()).cloned() else {
                    self.set_status("Hierarchy: nothing found at this symbol");
                    return;
                };
                let next = if matches!(pending.kind, Kind::PrepareCallHierarchy(_)) {
                    Kind::CallHierarchyCalls(incoming)
                } else {
                    Kind::TypeHierarchyItems(incoming)
                };
                let Some(server) = self.web_languages.servers.get_mut(key) else {
                    return;
                };
                match server.client.request(method(next), json!({ "item": item })) {
                    Ok(id) => track(
                        server,
                        id,
                        Pending {
                            kind: next,
                            snapshot: pending.snapshot,
                            fallback: Some(item),
                        },
                    ),
                    Err(error) => self.web_languages.message(error),
                }
            }
            Kind::CallHierarchyCalls(incoming) | Kind::TypeHierarchyItems(incoming) => {
                let snapshot = &pending.snapshot;
                let Some(mut root) = pending
                    .fallback
                    .as_ref()
                    .and_then(|item| self.web_hierarchy_node(snapshot, item))
                else {
                    return;
                };
                let calls = matches!(pending.kind, Kind::CallHierarchyCalls(_));
                root.children = result
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(1000)
                    .filter_map(|value| {
                        let item = if !calls {
                            value
                        } else if incoming {
                            &value["from"]
                        } else {
                            &value["to"]
                        };
                        self.web_hierarchy_node(snapshot, item)
                    })
                    .collect();
                let kind = match (calls, incoming) {
                    (true, true) => HierarchyKind::Callers,
                    (true, false) => HierarchyKind::Callees,
                    (false, true) => HierarchyKind::Supertypes,
                    (false, false) => HierarchyKind::Subtypes,
                };
                let title = format!("{} of {}", kind.title(), root.name);
                self.hierarchy_panel.set(kind, title, vec![root]);
                self.hierarchy_panel.origin =
                    Some((snapshot.path.clone(), TextRange::empty(snapshot.caret)));
                self.bottom = Some(BottomTool::Hierarchy);
            }
            _ => {}
        }
    }

    // ----- Settings › PHP › Language Server --------------------------------

    pub(in crate::app) fn php_language_server_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("PHP language server");
        ui.label("The native PHP engine is the default for completion (with auto-import), Parameter Info, Quick Documentation, navigation, Find Usages, hierarchies, Rename, intentions and quick-fixes, inspections, Reformat Code and folding. An external language server stays selectable and answers only what the native engine does not handle; the results of the two are never merged.");
        let system = rustphp_settings::Settings::system_dir();
        let php = &mut self.settings.php_language_server;
        ui.horizontal_wrapped(|ui| {
            ui.label("Server");
            for engine in Engine::ALL {
                ui.radio_value(&mut php.engine, engine, engine.label());
            }
        });
        ui.checkbox(
            &mut php.automatic,
            "Start automatically for PHP files in trusted projects",
        );
        ui.checkbox(
            &mut php.native_inspections,
            "Use native PHP inspections for diagnostics (ignore the server's)",
        );
        if php.engine.external() {
            ui.checkbox(
                &mut php.lsp_code_insight,
                "Use language server for PHP completion, Parameter Info, Quick Documentation, navigation and Rename",
            )
            .on_hover_text("Off: the native PHP engine answers them and the server only fills gaps. Results of the two are never merged.");
        }
        let mut install = false;
        let mut save_licence = false;
        let mut remove_licence = false;
        match php.engine {
            Engine::Intelephense => {
                ui.horizontal(|ui| {
                    ui.label("Intelephense path");
                    ui.add(
                        egui::TextEdit::singleline(&mut php.intelephense_path)
                            .hint_text("managed install, then intelephense on PATH"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Node.js interpreter");
                    ui.add(
                        egui::TextEdit::singleline(&mut php.node)
                            .hint_text("Web Development's Node, else node on PATH"),
                    );
                });
                let installed = php_server::managed_version(&system);
                ui.horizontal_wrapped(|ui| {
                    ui.label(match &installed {
                        Some(version) => format!(
                            "Managed install: Intelephense {version} in {}",
                            php_server::managed_dir(&system).display()
                        ),
                        None => "Managed install: not installed".into(),
                    });
                    let busy = self.web_languages.install.is_some();
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(format!(
                                "Download Intelephense {}",
                                php_server::INTELEPHENSE_VERSION
                            )),
                        )
                        .on_hover_text("npm pack, SHA-512 check of the pinned tarball, npm install --ignore-scripts into the system directory")
                        .clicked()
                    {
                        install = true;
                    }
                });
                if let Some(progress) = &self.web_languages.install {
                    ui.label(&progress.progress);
                }
                ui.horizontal(|ui| {
                    ui.label("Licence key");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.web_languages.licence)
                            .password(true)
                            .hint_text(if php.licence_key_stored {
                                "stored in the password safe"
                            } else {
                                "optional (premium features)"
                            }),
                    );
                    if ui.button("Save licence key").clicked() {
                        save_licence = true;
                    }
                    if php.licence_key_stored && ui.button("Remove").clicked() {
                        remove_licence = true;
                    }
                });
            }
            Engine::Phpactor => {
                ui.horizontal(|ui| {
                    ui.label("Phpactor path");
                    ui.add(
                        egui::TextEdit::singleline(&mut php.phpactor_path)
                            .hint_text("phpactor on PATH (or phpactor.phar)"),
                    );
                });
            }
            Engine::Native | Engine::Off => {
                ui.label("No external server is started for PHP files.");
            }
        }
        if php.engine.external() {
            ui.separator();
            ui.label("Initialization options");
            egui::ComboBox::from_id_salt("php_language_level")
                .selected_text(&php.language_level)
                .show_ui(ui, |ui| {
                    for level in LANGUAGE_LEVELS {
                        ui.selectable_value(&mut php.language_level, (*level).into(), *level);
                    }
                })
                .combo_named(crate::i18n::tr_static("PHP language level"));
            for (label, values) in [
                ("Include paths (one per line)", &mut php.include_paths),
                ("Stubs (one per line)", &mut php.stubs),
                (
                    "File associations (one per line)",
                    &mut php.file_associations,
                ),
                ("Extra server arguments (one per line)", &mut php.arguments),
            ] {
                ui.collapsing(crate::i18n::tr_static(label), |ui| {
                    let mut text = values.join("\n");
                    if ui
                        .add(egui::TextEdit::multiline(&mut text).desired_rows(4))
                        .changed()
                    {
                        *values = text.split('\n').map(str::to_owned).collect();
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Maximum memory (MiB, 0 = server default)");
                ui.add(egui::DragValue::new(&mut php.max_memory).range(0..=65536));
            });
            if ui.button("Edit extra initialization options").clicked() {
                self.web_languages.initialization =
                    serde_json::to_string_pretty(&php.initialization).unwrap_or_default();
            }
            ui.text_edit_multiline(&mut self.web_languages.initialization);
            if ui.button("Apply initialization JSON").clicked() {
                match serde_json::from_str::<Value>(&self.web_languages.initialization) {
                    Ok(value) if value.is_object() => php.initialization = value,
                    Ok(_) => self
                        .web_languages
                        .message("Initialization options must be a JSON object"),
                    Err(error) => self.web_languages.message(error.to_string()),
                }
            }
        }
        ui.separator();
        let running = self
            .web_languages
            .servers
            .iter()
            .filter(|(key, _)| key.1 == "php")
            .map(|(key, server)| {
                format!(
                    "{} · {} · {}",
                    key.0.display(),
                    if server.client.ready && server.client.is_running() {
                        "ready"
                    } else if server.client.is_running() {
                        "starting / stopping"
                    } else {
                        "exited"
                    },
                    server.origin
                )
            })
            .collect::<Vec<_>>();
        if running.is_empty() {
            ui.label("Status: not running");
        }
        for line in running {
            ui.label(format!("Status: {line}"));
        }
        let mut restart = false;
        ui.horizontal(|ui| {
            if ui.button("Restart PHP language server").clicked() {
                restart = true;
            }
            if ui.button("Language-server messages…").clicked() {
                self.pending_dialog = Some(Dialog::WebLanguages);
            }
        });
        if install {
            self.start_php_install();
        }
        if save_licence {
            let key = std::mem::take(&mut self.web_languages.licence);
            let result = if key.trim().is_empty() {
                Err("Enter a licence key first".to_string())
            } else {
                rustphp_secrets::set(LICENCE_SECRET_KEY, key.trim())
                    .map_err(|error| error.to_string())
            };
            match result {
                Ok(()) => {
                    self.settings.php_language_server.licence_key_stored = true;
                    restart = true;
                    self.set_status("Intelephense licence key saved in the password safe");
                }
                Err(error) => self.set_status(format!("Cannot save the licence key: {error}")),
            }
        }
        if remove_licence {
            let _ = rustphp_secrets::delete(LICENCE_SECRET_KEY);
            self.settings.php_language_server.licence_key_stored = false;
            restart = true;
        }
        if restart {
            for (key, server) in &self.web_languages.servers {
                if key.1 == "php" {
                    server.client.stop();
                }
            }
            self.web_languages.last_error.clear();
        }
    }
}

/// Semantic token types drawn over the lexical highlighting. Lexical
/// categories (keywords, strings, comments, variables) stay with the lexer.
fn semantic_tag(kind: &str) -> Option<rustphp_highlight::HighlightTag> {
    use rustphp_highlight::HighlightTag as Tag;
    Some(match kind {
        "namespace" => Tag::TypeAnnotation,
        "class" | "enum" | "interface" | "struct" | "type" => Tag::ClassDefinition,
        "typeParameter" => Tag::TypeParameter,
        "parameter" => Tag::Parameter,
        "function" => Tag::FunctionCall,
        "method" => Tag::MethodCall,
        "macro" | "decorator" => Tag::Decorator,
        _ => return None,
    })
}
