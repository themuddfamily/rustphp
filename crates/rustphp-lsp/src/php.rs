//! The native PHP engine behind `rustphp lsp` (roadmap "PHP LSP server
//! mode"): requests on PHP documents are answered from the PHP index and
//! semantic model (`rustphp_semantic::php`), the PHP inspections, the PHP
//! formatter and the PHP refactorings, never from the Python engine.
//!
//! The project index is built in the background after `initialized` (the
//! IDE's persisted index is reused); until it is ready, requests see the
//! open documents only. Diagnostics are cached per document by content hash
//! and index generation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_core::{Severity, TextRange, TextSize};
use rustphp_refactor::php::{FileOp, PhpWorkspace, Psr4Root};
use rustphp_semantic::features::CompletionKind;
use rustphp_semantic::php::{MemorySource, PhpDb};
use rustphp_settings::php_style::PhpStyle;
use serde_json::{json, Value};

use crate::docs::Doc;
use crate::line_index::{Encoding, LineIndex};
use crate::paths;
use crate::snapshot::{HResult, LspError};

/// Whether a path is a PHP document.
pub fn is_php(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(rustphp_syntax::php::is_php_file)
}

/// The PHP engine state shared by the request workers.
pub struct PhpState {
    unchecked_exceptions: RwLock<Option<Vec<String>>>,
    throws_depth: RwLock<u32>,
    action_options: RwLock<crate::php_actions::Options>,
    action_root: RwLock<Option<PathBuf>>,
    presentation: RwLock<crate::php_presentation::Options>,
    load_lock: Mutex<()>,
    /// The open PHP documents applied as overlays to `db` (and re-applied to
    /// every rebuilt database): the newest text each request has seen, by version.
    overlays: Mutex<Overlays>,
    project: RwLock<Option<Arc<ProjectIndex>>>,
    db: RwLock<Arc<PhpDb>>,
    files: RwLock<Vec<PathBuf>>,
    roots: RwLock<Vec<Psr4Root>>,
    style: RwLock<PhpStyle>,
    generation: RwLock<u64>,
    /// Where the index and stubs are cached.
    cache_dir: Option<PathBuf>,
    /// path → (content hash, index generation, diagnostics).
    diagnostics: Mutex<HashMap<PathBuf, CachedDiagnostics>>,
}

/// Open-document overlays shared by the request workers.
#[derive(Default)]
struct Overlays {
    /// path → (document version, text) currently applied to the database.
    open: HashMap<PathBuf, (i32, String)>,
    /// Documents closed since they were last opened, with their last version:
    /// a request that still holds an older snapshot must not reopen them.
    closed: HashMap<PathBuf, i32>,
}

/// (content hash, index generation, published diagnostics).
type CachedDiagnostics = (u64, u64, Vec<Value>);

/// Diagnostics cache bound (documents).
const DIAGNOSTIC_CACHE: usize = 512;

impl PhpState {
    pub fn new(style: PhpStyle, cache_dir: Option<PathBuf>) -> Arc<PhpState> {
        Arc::new(PhpState {
            unchecked_exceptions: RwLock::new(None),
            throws_depth: RwLock::new(rustphp_settings::DEFAULT_PHPDOC_THROWS_DEPTH),
            action_options: RwLock::new(Default::default()),
            action_root: RwLock::new(None),
            presentation: RwLock::new(crate::php_presentation::Options::default()),
            load_lock: Mutex::new(()),
            overlays: Mutex::new(Default::default()),
            project: RwLock::new(None),
            db: RwLock::new(Arc::new(PhpDb::new(Arc::new(MemorySource::new())))),
            files: RwLock::new(Vec::new()),
            roots: RwLock::new(Vec::new()),
            style: RwLock::new(style),
            generation: RwLock::new(0),
            cache_dir,
            diagnostics: Mutex::new(HashMap::new()),
        })
    }

    /// A fresh database when the active project changes; old workers stay isolated.
    #[cfg(not(feature = "python"))]
    pub fn empty_project(&self) -> Arc<PhpState> {
        let state = Self::new(self.style.read().clone(), self.cache_dir.clone());
        *state.unchecked_exceptions.write() = self.unchecked_exceptions.read().clone();
        *state.throws_depth.write() = *self.throws_depth.read();
        *state.action_options.write() = self.action_options.read().clone();
        *state.presentation.write() = self.presentation.read().clone();
        state
    }

    pub fn configure_client(
        &self,
        client: &lsp_types::ClientCapabilities,
        settings: &rustphp_settings::Settings,
    ) {
        self.apply_inspection_settings(settings);
        *self.action_options.write() = crate::php_actions::Options::new(client, settings);
        *self.presentation.write() = crate::php_presentation::Options::new(client, settings);
    }

    pub fn apply_inspection_settings(&self, settings: &rustphp_settings::Settings) {
        let configured = Some(settings.inspections.php_unchecked_exceptions.clone());
        let configured_depth = settings
            .inspections
            .php_doc_throws_depth
            .min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH);
        let mut current = self.unchecked_exceptions.write();
        let mut depth = self.throws_depth.write();
        if *current != configured || *depth != configured_depth {
            *current = configured;
            *depth = configured_depth;
            *self.generation.write() += 1;
            self.diagnostics.lock().clear();
        }
    }

    fn inspection_options(&self) -> rustphp_analysis::php::Options {
        let root = self.action_root.read().clone();
        // The project's PHP language level, as the IDE and `rustphp inspect`
        // use it (version-dependent stub signatures such as explode()).
        let level = root.as_deref().map(|root| {
            let settings = rustphp_project::php::project_settings::PhpProjectSettings::load(root);
            let (major, minor) = settings.effective_level(root).version();
            (major as u8, minor as u8)
        });
        rustphp_analysis::php::Options {
            level,
            composer: root
                .as_deref()
                .and_then(rustphp_analysis::php::composer::ComposerFacts::load)
                .map(Arc::new),
            root_prefixes: self
                .roots
                .read()
                .iter()
                .map(|root| (root.prefix.clone(), root.dir.clone()))
                .collect(),
            unchecked_exceptions: self.unchecked_exceptions.read().clone(),
            throws_depth: Some(*self.throws_depth.read()),
            ..Default::default()
        }
    }

    pub fn set_action_root(&self, root: Option<&Path>) {
        *self.action_root.write() = root.map(Path::to_path_buf);
    }

    /// Whether the folder looks like a PHP project.
    #[cfg(feature = "python")]
    pub fn is_php_project(root: &Path) -> bool {
        root.join("composer.json").is_file()
            || ["", "src", "app", "public", "lib"].iter().any(|d| {
                std::fs::read_dir(root.join(d))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| is_php(&e.path()))
            })
    }

    /// Builds the project index of `root` (blocking; run on a worker).
    pub fn load_project(&self, root: &Path, settings: &rustphp_settings::Settings) {
        let _loading = self.load_lock.lock();
        let index = ProjectIndex::build(root, self.cache_dir.as_deref(), None);
        log::info!(
            "lsp: PHP index of {}: {} files ({} scanned) in {:?}",
            root.display(),
            index.index.files().len(),
            index.stats.scanned,
            index.elapsed
        );
        let db = Arc::new(index.db());
        let files = index.project_files();
        let roots = index
            .plan
            .rules
            .iter()
            .filter(|r| {
                !r.psr0
                    && r.dir.starts_with(root)
                    && !r.dir.components().any(|c| c.as_os_str() == "vendor")
            })
            .map(|r| Psr4Root {
                prefix: r.prefix.clone(),
                dir: r.dir.clone(),
            })
            .collect();
        let mut effective = settings.clone();
        if effective.load_project_code_style(root).is_ok() {
            *self.style.write() = effective.code_style.php.clone();
        }
        {
            // Open documents keep their unsaved text in the new database:
            // re-apply the overlays before any request can see it.
            let overlays = self.overlays.lock();
            for (path, (_, text)) in &overlays.open {
                db.set_overlay(path.clone(), text);
            }
            *self.db.write() = db;
        }
        *self.files.write() = files;
        *self.roots.write() = roots;
        *self.project.write() = Some(Arc::new(index));
        *self.generation.write() += 1;
    }

    /// A document was opened (again): its versions start over.
    pub fn document_opened(&self, path: &Path) {
        self.overlays.lock().closed.remove(path);
    }

    /// A document was closed: the database reads it from disk again.
    pub fn document_closed(&self, path: &Path, version: i32) {
        let mut overlays = self.overlays.lock();
        if overlays.open.remove(path).is_some() {
            self.db.read().remove_overlay(path);
        }
        overlays.closed.insert(path.to_path_buf(), version);
    }

    /// The database with the open PHP documents as overlays.
    ///
    /// Workers run requests with the document snapshot of their dispatch, and
    /// share one database. A snapshot only ever moves an overlay forward (a
    /// newer version of the document). A request still running on an older
    /// snapshot therefore cannot replace the unsaved text a newer request has
    /// applied, and cannot reopen a document closed since. Project reloads keep
    /// the overlays (see [`PhpState::load_project`]).
    fn db(&self, docs: &HashMap<PathBuf, Doc>) -> Arc<PhpDb> {
        let mut overlays = self.overlays.lock();
        let db = self.db.read().clone();
        for (path, doc) in docs {
            if !is_php(path) {
                continue;
            }
            if overlays.closed.get(path).is_some_and(|v| doc.version <= *v) {
                continue;
            }
            let newer = match overlays.open.get(path) {
                Some((version, text)) => {
                    doc.version > *version || (doc.version == *version && text != doc.text())
                }
                None => true,
            };
            if newer {
                db.set_overlay(path.clone(), doc.text());
                overlays
                    .open
                    .insert(path.clone(), (doc.version, doc.text().to_string()));
            }
        }
        db
    }

    pub fn generation(&self) -> u64 {
        *self.generation.read()
    }
}

fn text_of(db: &PhpDb, path: &Path) -> Option<LineIndex> {
    db.text(path).map(|t| LineIndex::new(t.to_string()))
}

fn uri_of(path: &Path) -> Value {
    paths::uri_from_path(path).map_or(Value::Null, |u| json!(u.as_str()))
}

fn range_json(index: &LineIndex, range: TextRange, enc: Encoding) -> Value {
    serde_json::to_value(index.range(range, enc)).unwrap_or(Value::Null)
}

fn position_of(params: &Value) -> Option<lsp_types::Position> {
    serde_json::from_value(params.get("position")?.clone()).ok()
}

fn severity_code(s: Severity) -> u8 {
    match s {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::WeakWarning | Severity::Info => 3,
        _ => 4,
    }
}

/// The diagnostics of an open PHP document (LSP JSON), cached by content.
pub fn diagnostics(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    path: &Path,
    enc: Encoding,
) -> Vec<Value> {
    let Some(doc) = docs.get(path) else {
        return Vec::new();
    };
    let text = doc.text();
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = rustc_hash::FxHasher::default();
        text.hash(&mut h);
        h.finish()
    };
    let generation = state.generation();
    if let Some((h, g, cached)) = state.diagnostics.lock().get(path) {
        if *h == hash && *g == generation {
            return cached.clone();
        }
    }
    let db = state.db(docs);
    let parse = rustphp_syntax::php::parse(text);
    let mut out: Vec<(TextRange, Severity, String, String)> = parse
        .errors()
        .iter()
        .map(|d| {
            (
                d.range,
                Severity::Error,
                "PhpSyntaxError".to_string(),
                d.message.clone(),
            )
        })
        .collect();
    if out.is_empty() {
        for p in rustphp_analysis::php::inspect_with(&db, path, &state.inspection_options()) {
            let code = p.diagnostic.code.to_string();
            if rustphp_analysis::php::registry::enabled_by_default(&code) {
                out.push((
                    p.diagnostic.range,
                    p.diagnostic.severity,
                    code,
                    p.diagnostic.message,
                ));
            }
        }
    }
    let index = &doc.index;
    let result: Vec<Value> = out
        .into_iter()
        .map(|(range, severity, code, message)| {
            json!({
                "range": range_json(index, range, enc),
                "severity": severity_code(severity),
                "code": code,
                "source": "rustphp",
                "message": message,
            })
        })
        .collect();
    let mut cache = state.diagnostics.lock();
    if cache.len() >= DIAGNOSTIC_CACHE {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), (hash, generation, result.clone()));
    result
}

/// Answers a request on a PHP document; `Ok(None)`: not a PHP request.
#[cfg(not(feature = "python"))]
pub fn handle(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    enc: Encoding,
    method: &str,
    params: &Value,
) -> HResult<Value> {
    handle_inner(state, docs, enc, method, params, None)
}

#[cfg(feature = "python")]
pub fn handle_cancellable(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    enc: Encoding,
    method: &str,
    params: &Value,
    cancellation: &rustphp_core::CancellationToken,
) -> HResult<Value> {
    cancellation.check().map_err(|_| LspError::cancelled())?;
    let result = handle_inner(state, docs, enc, method, params, Some(cancellation));
    cancellation.check().map_err(|_| LspError::cancelled())?;
    result
}

fn handle_inner(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    enc: Encoding,
    method: &str,
    params: &Value,
    cancellation: Option<&rustphp_core::CancellationToken>,
) -> HResult<Value> {
    if method == "workspace/symbol" {
        return Ok(workspace_symbols(
            state,
            docs,
            enc,
            params
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ));
    }
    let uri = params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| LspError::invalid_params("missing textDocument"))?;
    let uri: lsp_types::Uri = uri
        .parse()
        .map_err(|_| LspError::invalid_params("bad uri"))?;
    let path = paths::path_from_uri(&uri).ok_or_else(|| LspError::invalid_params("not a file"))?;
    let db = state.db(docs);
    let index = match docs.get(&path) {
        Some(doc) => LineIndex::new(doc.text().to_string()),
        None => text_of(&db, &path).ok_or_else(|| LspError::failed("cannot read the document"))?,
    };
    let offset = position_of(params).map(|p| index.offset(p, enc));
    let at = || offset.ok_or_else(|| LspError::invalid_params("missing position"));
    let roots = state.roots.read().clone();
    // References and renames read only the files mentioning the name (the
    // index's mention lists); other requests see every project file.
    let name_at = offset.and_then(|o| {
        rustphp_syntax::php::query::significant_token_at(
            &rustphp_syntax::php::parse(index.text()).syntax_node(),
            o,
        )
        .map(|t| t.text().to_string())
    });
    let files = match (&*state.project.read(), method, &name_at) {
        (
            Some(project),
            "textDocument/references" | "textDocument/rename" | "textDocument/documentHighlight",
            Some(name),
        ) if !name.starts_with('$') || name.len() > 1 => {
            let short = name.rsplit('\\').next().unwrap_or(name);
            project
                .index
                .files_mentioning(short)
                .into_iter()
                .map(Path::to_path_buf)
                .collect()
        }
        _ => state.files.read().clone(),
    };
    let mut ws_files = files.clone();
    for p in docs.keys().filter(|p| is_php(p)) {
        if !ws_files.contains(p) {
            ws_files.push(p.clone());
        }
    }
    let ws = PhpWorkspace {
        db: &db,
        files: &ws_files,
        roots: &roots,
    };
    match method {
        "textDocument/hover" => {
            let doc = rustphp_semantic::php::docs::documentation(&db, &path, at()?);
            Ok(doc.map_or(
                Value::Null,
                |d| json!({"contents": {"kind": "markdown", "value": d.contents}}),
            ))
        }
        "textDocument/completion" => {
            let offset = usize::from(at()?);
            let completion = rustphp_semantic::php::completion::complete(
                &db,
                &path,
                index.text(),
                offset,
                &Default::default(),
            );
            let replace = range_json(
                &index,
                TextRange::new(completion.prefix_start, TextSize::from(offset as u32)),
                enc,
            );
            let items: Vec<Value> = completion
                .items
                .iter()
                .zip(completion.imports.iter())
                .enumerate()
                .map(|(i, (item, import))| {
                    let mut value = json!({
                        "label": item.label.as_str(),
                        "kind": completion_kind(item.kind),
                        "detail": item.detail,
                        "sortText": format!("{:03}{:05}", item.priority, i),
                        "textEdit": {"range": replace, "newText": item.insert},
                        "filterText": item.label.as_str(),
                    });
                    if let Some((keyword, fqn)) = import {
                        if let Some((range, text)) = import_edit(index.text(), keyword, fqn) {
                            value["additionalTextEdits"] =
                                json!([{"range": range_json(&index, range, enc), "newText": text}]);
                        }
                    }
                    value
                })
                .collect();
            // While the project index (vendor, stubs) is still being built the
            // list lacks inherited and library members: clients ask again.
            let indexing = state.project.read().is_none();
            Ok(json!({"isIncomplete": completion.more_on_second_press || indexing, "items": items}))
        }
        "textDocument/signatureHelp" => {
            let Some(help) = rustphp_semantic::php::signature::signature_help(&db, &path, at()?)
            else {
                return Ok(Value::Null);
            };
            let parameters: Vec<Value> = help
                .params
                .iter()
                .map(|(s, e)| json!({"label": [help.label[..*s].encode_utf16().count(), help.label[..*e].encode_utf16().count()]}))
                .collect();
            Ok(json!({
                "signatures": [{"label": help.label, "documentation": help.docstring, "parameters": parameters}],
                "activeSignature": 0,
                "activeParameter": help.active,
            }))
        }
        "textDocument/definition" | "textDocument/declaration" => {
            let Some(resolved) = rustphp_semantic::php::resolve_at(&db, &path, at()?) else {
                return Ok(Value::Null);
            };
            let Some(location) = resolved.location() else {
                return Ok(Value::Null);
            };
            let Some(target) = text_of(&db, &location.path) else {
                return Ok(Value::Null);
            };
            Ok(
                json!([{"uri": uri_of(&location.path), "range": range_json(&target, location.range, enc)}]),
            )
        }
        "textDocument/references" | "textDocument/documentHighlight" => {
            let Some(symbol) =
                rustphp_refactor::php::occurrences::symbol_at(&ws, &path, at()?, true)
            else {
                return Ok(json!([]));
            };
            let found =
                rustphp_refactor::php::occurrences::occurrences(&ws, &symbol, Default::default());
            let mut out = Vec::new();
            let mut texts: HashMap<PathBuf, LineIndex> = HashMap::new();
            for o in found {
                if method == "textDocument/documentHighlight" && o.path != path {
                    continue;
                }
                let include_declaration = params
                    .pointer("/context/includeDeclaration")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if !include_declaration
                    && o.kind == rustphp_refactor::php::occurrences::OccurrenceKind::Declaration
                {
                    continue;
                }
                if !texts.contains_key(&o.path) {
                    let Some(t) = text_of(&db, &o.path) else {
                        continue;
                    };
                    texts.insert(o.path.clone(), t);
                }
                let range = range_json(&texts[&o.path], o.range, enc);
                out.push(if method == "textDocument/documentHighlight" {
                    json!({"range": range, "kind": 1})
                } else {
                    json!({"uri": uri_of(&o.path), "range": range})
                });
            }
            Ok(Value::Array(out))
        }
        "textDocument/prepareRename" => {
            let offset = at()?;
            let Some(target) = rustphp_refactor::php::rename::rename_target(&ws, &path, offset)
            else {
                return Ok(Value::Null);
            };
            let token = rustphp_syntax::php::query::significant_token_at(
                &rustphp_syntax::php::parse(index.text()).syntax_node(),
                offset,
            );
            Ok(match token {
                Some(t) => {
                    json!({"range": range_json(&index, t.text_range(), enc), "placeholder": target.old_name})
                }
                None => Value::Null,
            })
        }
        "textDocument/rename" => {
            let new_name = params
                .get("newName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let plan = rustphp_refactor::php::rename::rename(
                &ws,
                &path,
                at()?,
                new_name,
                Default::default(),
            )
            .map_err(LspError::failed)?;
            Ok(workspace_edit(&db, &plan.ops, enc))
        }
        "textDocument/formatting" | "textDocument/rangeFormatting" => {
            let style = state.style.read().clone();
            let range = match params.get("range") {
                Some(r) => {
                    let r: lsp_types::Range = serde_json::from_value(r.clone())
                        .map_err(|e| LspError::invalid_params(e.to_string()))?;
                    Some(index.text_range(r, enc))
                }
                None => None,
            };
            let edits = rustphp_format::php::php_format_edits(index.text(), &style, range)
                .map_err(|e| LspError::failed(e.to_string()))?;
            Ok(Value::Array(
                edits
                    .iter()
                    .map(|e| json!({"range": range_json(&index, e.range, enc), "newText": e.text}))
                    .collect(),
            ))
        }
        "textDocument/documentSymbol" => Ok(document_symbols(&db, &path, &index, enc)),
        "textDocument/semanticTokens/full" | "textDocument/semanticTokens/range" => {
            let range = if method.ends_with("/range") {
                let range: lsp_types::Range =
                    serde_json::from_value(params.get("range").cloned().unwrap_or(Value::Null))
                        .map_err(|e| LspError::invalid_params(e.to_string()))?;
                Some(index.text_range(range, enc))
            } else {
                None
            };
            Ok(crate::php_presentation::tokens(
                &index,
                enc,
                range,
                &state.presentation.read(),
            ))
        }
        "textDocument/inlayHint" => {
            let range: lsp_types::Range =
                serde_json::from_value(params.get("range").cloned().unwrap_or(Value::Null))
                    .map_err(|e| LspError::invalid_params(e.to_string()))?;
            let range = index.text_range(range, enc);
            let options = state.presentation.read().clone();
            if !options.hints {
                return Ok(json!([]));
            }
            let hints = rustphp_semantic::php::hints::inlay_hints(
                &db,
                &path,
                rustphp_semantic::php::hints::HintOptions {
                    parameters: options.parameters,
                    types: options.types,
                },
            );
            Ok(json!(hints.into_iter().filter(|h| range.contains_inclusive(h.offset)).map(|h| {
                let parameter = h.kind == rustphp_semantic::features::InlayKind::Parameter;
                json!({"position": index.position(h.offset, enc), "label": h.label, "kind": if parameter { 2 } else { 1 }, "paddingRight": parameter})
            }).collect::<Vec<_>>()))
        }
        "textDocument/codeAction" => code_actions(
            state,
            docs,
            &db,
            CodeActionRequest {
                path: &path,
                index: &index,
                enc,
                params,
                cancellation,
            },
        ),
        // Python-only features have no PHP counterpart yet: empty answers.
        "textDocument/foldingRange"
        | "textDocument/selectionRange"
        | "textDocument/prepareCallHierarchy" => Ok(json!([])),
        _ => Ok(Value::Null),
    }
}

fn completion_kind(kind: CompletionKind) -> u8 {
    match kind {
        CompletionKind::Keyword => 14,
        CompletionKind::Variable | CompletionKind::Parameter => 6,
        CompletionKind::Function => 3,
        CompletionKind::Method => 2,
        CompletionKind::Class => 7,
        CompletionKind::Module => 9,
        CompletionKind::Attribute | CompletionKind::Property => 10,
        CompletionKind::Constant => 21,
        CompletionKind::Template | CompletionKind::Postfix => 15,
    }
}

/// The edit adding `use [function|const] fqn;` (after the last import or
/// the namespace declaration), unless it is there already.
fn import_edit(text: &str, keyword: &str, fqn: &str) -> Option<(TextRange, String)> {
    let line = format!("{keyword} {};", fqn.trim_start_matches('\\'));
    if text.contains(&line) {
        return None;
    }
    let root = rustphp_syntax::php::parse(text).syntax_node();
    use rustphp_syntax::php::PhpNodeKind as N;
    let mut anchor = None;
    for child in root.children() {
        match child.kind().node() {
            Some(N::NamespaceDecl)
                if child.children().all(|c| c.kind().node() != Some(N::Block)) =>
            {
                anchor = Some((child, false))
            }
            Some(N::UseDecl) => anchor = Some((child, true)),
            Some(N::InlineHtml) => {}
            _ => break,
        }
    }
    let (node, after_use) = anchor?;
    let end = node.text_range().end();
    let prefix = if after_use { "\n" } else { "\n\n" };
    Some((TextRange::empty(end), format!("{prefix}{line}")))
}

/// A `WorkspaceEdit` from planned file operations (text edits; moves as
/// `RenameFile` document changes).
fn workspace_edit(db: &PhpDb, ops: &[FileOp], enc: Encoding) -> Value {
    let mut changes = Vec::new();
    let mut renames = Vec::new();
    for op in ops {
        match op {
            FileOp::Edit(path, edits) => {
                let Some(index) = text_of(db, path) else {
                    continue;
                };
                let edits: Vec<Value> = edits
                    .iter()
                    .map(|(r, t)| json!({"range": range_json(&index, *r, enc), "newText": t}))
                    .collect();
                changes.push(json!({"textDocument": {"uri": uri_of(path), "version": Value::Null}, "edits": edits}));
            }
            FileOp::Move(from, to) => renames
                .push(json!({"kind": "rename", "oldUri": uri_of(from), "newUri": uri_of(to)})),
            FileOp::Create(path, _) => renames.push(json!({"kind": "create", "uri": uri_of(path)})),
            FileOp::Delete(path) => renames.push(json!({"kind": "delete", "uri": uri_of(path)})),
        }
    }
    changes.extend(renames);
    json!({"documentChanges": changes})
}

fn document_symbols(db: &PhpDb, path: &Path, index: &LineIndex, enc: Encoding) -> Value {
    let Some(model) = db.file_model(path) else {
        return json!([]);
    };
    let symbol = |name: &str, kind: u8, range: TextRange, children: Vec<Value>| {
        let r = range_json(index, range, enc);
        json!({"name": name, "kind": kind, "range": r, "selectionRange": r, "children": children})
    };
    let mut out = Vec::new();
    for class in &model.classes {
        if class.location.path != path {
            continue;
        }
        let mut children = Vec::new();
        for c in &class.constants {
            children.push(symbol(&c.name, 14, c.location.range, Vec::new()));
        }
        for p in &class.properties {
            if !p.magic {
                children.push(symbol(
                    &format!("${}", p.name),
                    7,
                    p.location.range,
                    Vec::new(),
                ));
            }
        }
        for m in &class.methods {
            if !m.magic {
                children.push(symbol(
                    &m.name,
                    if m.name.eq_ignore_ascii_case("__construct") {
                        9
                    } else {
                        6
                    },
                    m.location.range,
                    Vec::new(),
                ));
            }
        }
        let kind = match class.kind {
            rustphp_semantic::php::model::ClassKind::Interface => 11,
            rustphp_semantic::php::model::ClassKind::Enum => 10,
            _ => 5,
        };
        out.push(symbol(&class.name, kind, class.location.range, children));
    }
    for f in &model.functions {
        out.push(symbol(&f.name, 12, f.location.range, Vec::new()));
    }
    for c in &model.constants {
        out.push(symbol(
            c.fqn.rsplit('\\').next().unwrap_or(&c.fqn),
            14,
            c.location.range,
            Vec::new(),
        ));
    }
    Value::Array(out)
}

/// Methods answered by the PHP engine for PHP documents.
pub fn handles(method: &str) -> bool {
    method.starts_with("textDocument/")
}

/// Workspace declarations use the same native models as document symbols,
/// including unsaved buffers and members, with stable ordering and a bounded result.
pub fn workspace_symbols(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    enc: Encoding,
    query: &str,
) -> Value {
    let db = state.db(docs);
    let mut files = state.files.read().clone();
    files.extend(docs.keys().filter(|p| is_php(p)).cloned());
    files.sort();
    files.dedup();
    let query = query.trim().to_lowercase();
    fn collect(
        items: &[Value],
        uri: &Value,
        container: Option<&str>,
        query: &str,
        out: &mut Vec<Value>,
    ) {
        for item in items {
            let name = item["name"].as_str().unwrap_or_default();
            if name.to_lowercase().contains(query) && out.len() < 256 {
                let mut symbol = json!({"name": name, "kind": item["kind"], "location": {"uri": uri, "range": item["selectionRange"]}});
                if let Some(container) = container {
                    symbol["containerName"] = json!(container);
                }
                out.push(symbol);
            }
            if let Some(children) = item["children"].as_array() {
                collect(children, uri, Some(name), query, out);
            }
        }
    }
    let mut out = Vec::new();
    for path in files {
        if out.len() >= 256 {
            break;
        }
        let Some(index) = text_of(&db, &path) else {
            continue;
        };
        let symbols = document_symbols(&db, &path, &index, enc);
        if let Some(items) = symbols.as_array() {
            collect(items, &uri_of(&path), None, &query, &mut out);
        }
    }
    json!(out)
}

/// Immutable source coordinates and task cancellation for a code-action request.
struct CodeActionRequest<'a> {
    path: &'a Path,
    index: &'a LineIndex,
    enc: Encoding,
    params: &'a Value,
    cancellation: Option<&'a rustphp_core::CancellationToken>,
}

fn code_actions(
    state: &PhpState,
    docs: &HashMap<PathBuf, Doc>,
    db: &PhpDb,
    request: CodeActionRequest<'_>,
) -> HResult<Value> {
    let CodeActionRequest {
        path,
        index,
        enc,
        params,
        cancellation,
    } = request;
    let requested: lsp_types::Range =
        serde_json::from_value(params.get("range").cloned().unwrap_or(Value::Null))
            .map_err(|e| LspError::invalid_params(e.to_string()))?;
    let range = index.text_range(requested, enc);
    let allowed = |kind: &str| {
        params
            .pointer("/context/only")
            .and_then(Value::as_array)
            .is_none_or(|only| {
                only.iter().any(|k| {
                    k.as_str()
                        .is_some_and(|k| kind == k || kind.starts_with(&format!("{k}.")))
                })
            })
    };
    let mut out = Vec::new();
    let options = state.action_options.read().clone();
    let action = |title: &str, kind: &str, edits: &[(TextRange, String)]| {
        let edit = crate::php_actions::text_edit(
            db,
            docs,
            enc,
            &options,
            std::collections::BTreeMap::from([(path.to_path_buf(), edits.to_vec())]),
        );
        edit.map(|edit| json!({"title": title, "kind": kind, "edit": edit}))
    };
    if allowed("quickfix") {
        let mut inspections = state.inspection_options();
        inspections.cancellation = cancellation.cloned();
        for problem in rustphp_analysis::php::inspect_with(db, path, &inspections) {
            let d = &problem.diagnostic;
            if !rustphp_analysis::php::registry::enabled_by_default(d.code.as_str())
                || !(d.range.intersect(range).is_some()
                    || d.range.contains_inclusive(range.start()))
            {
                continue;
            }
            for fix in problem.fixes {
                if fix.edits.is_empty() {
                    continue;
                }
                let Some(mut value) = action(&fix.title, "quickfix", &fix.edits) else {
                    continue;
                };
                value["diagnostics"] = json!([{"range": range_json(index, d.range, enc), "severity": severity_code(d.severity), "code": d.code.to_string(), "source": "rustphp", "message": d.message}]);
                out.push(value);
            }
        }
    }
    if allowed("source.organizeImports") {
        let formatted =
            rustphp_format::php::optimize_php_imports(index.text(), &state.style.read())
                .map_err(|e| LspError::failed(e.to_string()))?;
        if formatted != index.text() {
            if let Some(action) = action(
                "Optimize PHP imports",
                "source.organizeImports",
                &[(
                    TextRange::new(TextSize::from(0), TextSize::from(index.text().len() as u32)),
                    formatted,
                )],
            ) {
                out.push(action);
            }
        }
    }
    let roots = state
        .roots
        .read()
        .iter()
        .map(|r| (r.prefix.clone(), r.dir.clone()))
        .collect::<Vec<_>>();
    out.extend(crate::php_actions::intentions(
        crate::php_actions::EditContext {
            db,
            docs,
            enc,
            options: &options,
        },
        crate::php_actions::IntentionRequest {
            path,
            range,
            params,
            root: state.action_root.read().as_deref(),
            roots: &roots,
        },
    ));
    Ok(json!(out))
}

#[cfg(test)]
mod phpdoc_depth_tests {
    use super::*;

    #[test]
    fn persisted_depth_changes_invalidate_php_diagnostics_and_are_safely_bounded() {
        let state = PhpState::new(PhpStyle::default(), None);
        assert_eq!(state.inspection_options().exception_call_depth(), 16);
        let mut settings = rustphp_settings::Settings::default();
        settings.inspections.php_doc_throws_depth = 0;
        state.apply_inspection_settings(&settings);
        let generation = state.generation();
        assert_eq!(state.inspection_options().exception_call_depth(), 0);
        state.apply_inspection_settings(&settings);
        assert_eq!(state.generation(), generation);
        settings.inspections.php_doc_throws_depth = 2;
        state.apply_inspection_settings(&settings);
        assert!(state.generation() > generation);
        assert_eq!(state.inspection_options().exception_call_depth(), 2);
        #[cfg(not(feature = "python"))]
        assert_eq!(
            state
                .empty_project()
                .inspection_options()
                .exception_call_depth(),
            2
        );
        settings.inspections.php_doc_throws_depth = u32::MAX;
        state.apply_inspection_settings(&settings);
        assert_eq!(state.inspection_options().exception_call_depth(), 64);
    }
}

#[cfg(test)]
mod overlay_tests {
    //! Open-document overlays under concurrent requests and project reloads.
    use super::*;

    fn doc(path: &Path, version: i32, text: &str) -> HashMap<PathBuf, Doc> {
        let uri = paths::uri_from_path(path).unwrap();
        HashMap::from([(
            path.to_path_buf(),
            Doc::new(uri, path.to_path_buf(), version, "php", text.to_string()),
        )])
    }

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Helper.php");
        std::fs::write(&path, "<?php // on disk\n").unwrap();
        std::fs::write(dir.path().join("composer.json"), "{}").unwrap();
        (dir, path)
    }

    fn text(state: &PhpState, docs: &HashMap<PathBuf, Doc>, path: &Path) -> String {
        state
            .db(docs)
            .text(path)
            .map(|t| t.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn an_older_snapshot_never_replaces_newer_unsaved_text() {
        let (_dir, path) = project();
        let state = PhpState::new(PhpStyle::default(), None);
        state.document_opened(&path);
        let v1 = doc(&path, 1, "<?php // v1\n");
        let v2 = doc(&path, 2, "<?php // v2 unsaved\n");
        assert_eq!(text(&state, &v1, &path), "<?php // v1\n");
        assert_eq!(text(&state, &v2, &path), "<?php // v2 unsaved\n");
        // A worker dispatched before didChange runs afterwards.
        assert_eq!(text(&state, &v1, &path), "<?php // v2 unsaved\n");
    }

    #[test]
    fn a_project_reload_between_did_change_and_a_request_keeps_unsaved_text() {
        let (dir, path) = project();
        let state = PhpState::new(PhpStyle::default(), None);
        state.document_opened(&path);
        let v1 = doc(&path, 1, "<?php // v1\n");
        let v2 = doc(&path, 2, "<?php namespace Library; class Helper {}\n");
        text(&state, &v1, &path);
        text(&state, &v2, &path);
        // The background index load finishes between didChange and the request.
        state.load_project(dir.path(), &rustphp_settings::Settings::default());
        // Any request, even one holding the older snapshot or none, sees v2.
        assert_eq!(
            text(&state, &v1, &path),
            "<?php namespace Library; class Helper {}\n"
        );
        assert_eq!(
            text(&state, &HashMap::new(), &path),
            "<?php namespace Library; class Helper {}\n"
        );
    }

    #[test]
    fn closed_documents_read_from_disk_and_reopen_with_new_versions() {
        let (dir, path) = project();
        let state = PhpState::new(PhpStyle::default(), None);
        state.load_project(dir.path(), &rustphp_settings::Settings::default());
        state.document_opened(&path);
        let v3 = doc(&path, 3, "<?php // unsaved\n");
        text(&state, &v3, &path);
        state.document_closed(&path, 3);
        // A late worker with the pre-close snapshot does not reopen it.
        assert_eq!(text(&state, &v3, &path), "<?php // on disk\n");
        // Reopened: versions start over.
        state.document_opened(&path);
        let reopened = doc(&path, 1, "<?php // reopened\n");
        assert_eq!(text(&state, &reopened, &path), "<?php // reopened\n");
    }
}
