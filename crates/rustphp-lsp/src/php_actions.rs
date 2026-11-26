//! Native intentions translated to reviewable, capability-aware workspace edits.
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rustphp_analysis::php::{composer::ComposerFacts, intentions::PhpIntention};
use rustphp_core::TextRange;
use rustphp_semantic::php::PhpDb;
use serde_json::{json, Value};

use crate::docs::Doc;
use crate::line_index::{Encoding, LineIndex};
use crate::paths;

#[derive(Clone, Default)]
pub struct Options {
    pub document_changes: bool,
    pub create: bool,
    pub disabled: Vec<String>,
}
impl Options {
    pub fn new(
        client: &lsp_types::ClientCapabilities,
        settings: &rustphp_settings::Settings,
    ) -> Self {
        let workspace = client
            .workspace
            .as_ref()
            .and_then(|w| w.workspace_edit.as_ref());
        let document_changes = workspace.and_then(|w| w.document_changes).unwrap_or(false);
        Self {
            document_changes,
            create: document_changes
                && workspace
                    .and_then(|w| w.resource_operations.as_ref())
                    .is_some_and(|ops| ops.contains(&lsp_types::ResourceOperationKind::Create)),
            disabled: settings.disabled_intentions.clone(),
        }
    }
}

pub fn allowed(params: &Value, kind: &str) -> bool {
    params
        .pointer("/context/only")
        .and_then(Value::as_array)
        .is_none_or(|only| {
            only.iter().any(|k| {
                k.as_str()
                    .is_some_and(|k| kind == k || kind.starts_with(&format!("{k}.")))
            })
        })
}

fn owned(path: &Path, root: &Path, vendor: Option<&Path>) -> bool {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    // Stub folders (`stubs`, and `*-stubs` such as bundled or Composer-installed PHP stubs)
    // describe APIs; intentions never write into them.
    if relative.components().any(|c| {
        c.as_os_str().to_str().is_some_and(|name| {
            matches!(
                name,
                "vendor" | "node_modules" | ".git" | ".rustphp" | "stubs"
            ) || name.ends_with("-stubs")
        })
    }) {
        return false;
    }
    // Even an in-project link can be retargeted between proposal and apply.
    if path
        .ancestors()
        .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
    {
        return false;
    }
    rustphp_semantic::php::create_guard::writable_target(path, Some(root), &[], vendor)
}

/// Encodes existing-file edits from their current overlay, carrying the document
/// version whenever the client supports versioned edits. Invalid/overlapping
/// native ranges invalidate the entire proposal rather than applying a subset.
pub fn text_edit(
    db: &PhpDb,
    docs: &HashMap<PathBuf, Doc>,
    enc: Encoding,
    options: &Options,
    edits: BTreeMap<PathBuf, Vec<(TextRange, String)>>,
) -> Option<Value> {
    let mut changes = serde_json::Map::new();
    let mut document_changes = Vec::new();
    for (path, mut edits) in edits {
        if edits.is_empty() {
            continue;
        }
        let uri = paths::uri_from_path(&path)?;
        let text = docs
            .get(&path)
            .map(|d| d.text().to_string())
            .or_else(|| db.text(&path).map(|t| t.to_string()))?;
        let index = LineIndex::new(text.clone());
        edits.sort_by_key(|(r, _)| (r.start(), r.end()));
        if edits.iter().any(|(r, _)| {
            usize::from(r.end()) > text.len()
                || !text.is_char_boundary(usize::from(r.start()))
                || !text.is_char_boundary(usize::from(r.end()))
        }) || edits
            .windows(2)
            .any(|e| e[0].0.end() > e[1].0.start() || (e[0].0.is_empty() && e[0].0 == e[1].0))
        {
            return None;
        }
        let edits = edits
            .iter()
            .map(|(r, t)| json!({"range": index.range(*r, enc), "newText": t}))
            .collect::<Vec<_>>();
        if options.document_changes {
            document_changes.push(json!({"textDocument": {"uri": uri.as_str(), "version": docs.get(&path).map(|d| d.version)}, "edits": edits}));
        } else {
            changes.insert(uri.as_str().to_string(), json!(edits));
        }
    }
    Some(if options.document_changes {
        json!({"documentChanges": document_changes})
    } else {
        json!({"changes": changes})
    })
}

/// Frozen document snapshots and negotiated workspace-edit protocol options.
#[derive(Clone, Copy)]
pub struct EditContext<'a> {
    pub db: &'a PhpDb,
    pub docs: &'a HashMap<PathBuf, Doc>,
    pub enc: Encoding,
    pub options: &'a Options,
}

/// Source selection and ownership roots for one intention request.
pub struct IntentionRequest<'a> {
    pub path: &'a Path,
    pub range: TextRange,
    pub params: &'a Value,
    pub root: Option<&'a Path>,
    pub roots: &'a [(String, PathBuf)],
}

fn intention_edit(
    context: EditContext<'_>,
    path: &Path,
    root: &Path,
    vendor: Option<&Path>,
    intention: PhpIntention,
) -> Option<Value> {
    let EditContext {
        db,
        docs,
        enc,
        options,
    } = context;
    let mut edits = BTreeMap::new();
    if !intention.edits.is_empty() {
        edits.insert(path.to_path_buf(), intention.edits);
    }
    if let Some((target, target_edits)) = intention.other_file {
        edits
            .entry(target)
            .or_insert_with(Vec::new)
            .extend(target_edits);
    }
    if edits.values().all(Vec::is_empty) && intention.new_file.is_none() {
        return None;
    }
    if edits.keys().any(|p| !owned(p, root, vendor)) {
        return None;
    }
    let mut edit = text_edit(db, docs, enc, options, edits)?;
    if let Some((target, content)) = intention.new_file {
        if !options.create
            || !owned(&target, root, vendor)
            || docs.contains_key(&target)
            || db.text(&target).is_some()
        {
            return None;
        }
        match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
        let uri = paths::uri_from_path(&target)?;
        let operations = edit["documentChanges"].as_array_mut()?;
        operations.splice(0..0, [json!({"kind": "create", "uri": uri.as_str(), "options": {"overwrite": false, "ignoreIfExists": false}}), json!({"textDocument": {"uri": uri.as_str(), "version": Value::Null}, "edits": [{"range": {"start": {"line":0,"character":0},"end":{"line":0,"character":0}}, "newText": content}]})]);
    }
    Some(edit)
}

pub fn intentions(context: EditContext<'_>, request: IntentionRequest<'_>) -> Vec<Value> {
    let EditContext {
        db, docs, options, ..
    } = context;
    let IntentionRequest {
        path,
        range,
        params,
        root,
        roots,
    } = request;
    let kind = "refactor.rewrite";
    if !allowed(params, kind) {
        return Vec::new();
    }
    let Some(root) = root else {
        return Vec::new();
    };
    let facts = ComposerFacts::load(root).map(Arc::new);
    let vendor = facts.as_ref().map(|f| f.vendor_dir.as_path());
    if !owned(path, root, vendor) {
        return Vec::new();
    }
    let analysis_options = rustphp_analysis::php::Options {
        composer: facts.clone(),
        root_prefixes: roots.to_vec(),
        ..Default::default()
    };
    let candidates = |name: &str| {
        let mut names = db
            .source()
            .symbols(name, 4096)
            .into_iter()
            .filter(|s| s.kind.is_class_like() && s.name().eq_ignore_ascii_case(name))
            .map(|s| s.fqn)
            .collect::<Vec<_>>();
        for file in docs.keys() {
            if let Some(model) = db.file_model(file) {
                names.extend(
                    model
                        .classes
                        .iter()
                        .filter(|c| c.name.eq_ignore_ascii_case(name))
                        .map(|c| c.fqn.clone()),
                );
            }
        }
        names.sort();
        names.dedup();
        names
    };
    rustphp_analysis::php::intentions::intentions_at(
        db,
        path,
        range.start(),
        &analysis_options,
        &candidates,
    )
    .into_iter()
    .filter_map(|intention| {
        if options.disabled.contains(&intention.title) {
            return None;
        }
        let title = intention.title.clone();
        let edit = intention_edit(context, path, root, vendor, intention)?;
        Some(json!({"title": title, "kind": kind, "edit": edit}))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::owned;

    #[test]
    fn intentions_never_target_stub_folders() {
        let root = std::env::temp_dir().join("rustphp-owned-test");
        for folder in [
            "stubs",
            "php-stubs",
            "wordpress-stubs",
            "vendor",
            ".rustphp",
        ] {
            let path = root.join(folder).join("src").join("A.php");
            assert!(!owned(&path, &root, None), "{folder}");
        }
    }
}
