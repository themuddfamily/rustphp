//! Opt-in whole-workspace reachability, never an absence proof from a file list
//! selected by a search result. Callers capture and publish one immutable batch.
use crate::inspections::Problem;
use rustphp_core::{CancellationToken, Diagnostic, Severity, TextRange};
use rustphp_semantic::php::{MemorySource, PhpDb};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    query::doc_comment,
    PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
};
#[path = "project_unused_graph.rs"]
mod graph;
#[path = "project_unused_paths.rs"]
mod paths;
#[cfg(test)]
#[path = "project_unused_tests.rs"]
mod tests;

pub const ID: &str = "PhpUnusedDeclarationInspection";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Project,
    Dependency,
}
#[derive(Clone, Debug)]
pub struct SourceFile {
    pub path: PathBuf,
    pub text: Arc<str>,
    pub origin: Origin,
}
/// Both assertions are required. `complete_external_references` means the
/// caller inventoried configuration/templates/bootstrap/dependency callers and
/// supplied their symbol names in externally_exposed. Exclusions, failed reads,
/// stale indexes and inaccessible roots invalidate these assertions.
#[derive(Clone, Debug, Default)]
pub struct Authority {
    pub complete_project_php: bool,
    pub complete_external_references: bool,
}
#[derive(Clone, Debug, Default)]
pub struct EntryPolicy {
    /// Explicit application-only closed-world opt-in. By default globals and
    /// public/protected members remain externally callable API roots.
    pub closed_world: bool,
    /// FQN, Class::method, Class::$property or Class::CONSTANT. A trailing
    /// `*` explicitly exposes a namespace/class prefix (or the whole graph).
    pub explicit_entries: Vec<String>,
    /// Names supplied by authoritative framework/config/template consumers.
    pub externally_exposed: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_files: usize,
    pub max_total_bytes: usize,
    pub max_file_bytes: usize,
    pub max_declarations: usize,
    pub max_steps: usize,
    pub max_external_references: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: 25_000,
            max_total_bytes: 128 * 1024 * 1024,
            max_file_bytes: 4 * 1024 * 1024,
            max_declarations: 250_000,
            max_steps: 20_000_000,
            max_external_references: 100_000,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub files: Vec<SourceFile>,
    pub authority: Authority,
    pub policy: EntryPolicy,
    pub external_references: Vec<String>,
    /// Proven, frozen candidate directories for bare includes. This metadata
    /// does not assert an execution-time search priority or working directory.
    pub include_paths: Vec<PathBuf>,
    /// Proven logical-to-canonical directory/file prefix aliases. Resolution
    /// uses only these captured mappings, never the live filesystem.
    pub path_aliases: Vec<(PathBuf, PathBuf)>,
    /// Frozen Phar identities: every archive has a physical-path marker plus
    /// any declared runtime alias. Targets are canonical physical archives.
    pub archive_aliases: Vec<(String, PathBuf)>,
    pub limits: Limits,
}
#[derive(Clone, Debug)]
pub struct Analysis {
    pub revision: u64,
    pub problems: Vec<(PathBuf, Problem)>,
}
/// Produces no partial findings: None means unavailable/incomplete/canceled,
/// distinct from a successfully analyzed workspace with no unused declarations.
/// A live DB/index is intentionally not accepted: overlays are frozen inputs.
pub fn inspect_snapshot(snapshot: &Snapshot, cancellation: &CancellationToken) -> Option<Analysis> {
    inspect_snapshot_detailed(snapshot, cancellation).ok()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    IncompleteAuthority,
    InvalidSnapshot,
    ParseErrors,
    Cancelled,
    Budget,
    DynamicExposure,
}
pub fn inspect_snapshot_detailed(
    snapshot: &Snapshot,
    cancellation: &CancellationToken,
) -> Result<Analysis, UnavailableReason> {
    if cancellation.is_cancelled() {
        return Err(UnavailableReason::Cancelled);
    }
    if !snapshot.authority.complete_project_php || !snapshot.authority.complete_external_references
    {
        return Err(UnavailableReason::IncompleteAuthority);
    }
    if snapshot.files.len() > snapshot.limits.max_files
        || snapshot
            .files
            .iter()
            .try_fold(0usize, |sum, f| sum.checked_add(f.text.len()))
            .is_none_or(|bytes| bytes > snapshot.limits.max_total_bytes)
        || snapshot
            .external_references
            .len()
            .saturating_add(snapshot.policy.explicit_entries.len())
            .saturating_add(snapshot.policy.externally_exposed.len())
            > snapshot.limits.max_external_references
        || snapshot
            .external_references
            .iter()
            .chain(&snapshot.policy.explicit_entries)
            .chain(&snapshot.policy.externally_exposed)
            .try_fold(0usize, |sum, text| sum.checked_add(text.len()))
            .is_none_or(|bytes| bytes > snapshot.limits.max_total_bytes)
    {
        return Err(UnavailableReason::Budget);
    }
    if snapshot.include_paths.len() > 256 || snapshot.path_aliases.len() > 1024 {
        return Err(UnavailableReason::Budget);
    }
    for path in snapshot.include_paths.iter().chain(
        snapshot
            .path_aliases
            .iter()
            .flat_map(|(from, to)| [from, to]),
    ) {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(UnavailableReason::InvalidSnapshot);
        }
    }
    let path_rules = paths::Rules::new(snapshot)?;
    let source = MemorySource::new();
    let mut paths = HashSet::new();
    for file in &snapshot.files {
        if cancellation.is_cancelled() {
            return Err(UnavailableReason::Cancelled);
        }
        if file.text.len() > snapshot.limits.max_file_bytes {
            return Err(UnavailableReason::Budget);
        }
        if !path_rules.source_identity(&file.path)
            || !paths.insert(file.path.clone())
            || file
                .path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(UnavailableReason::InvalidSnapshot);
        }
        source.insert(file.path.clone(), file.text.as_ref());
    }
    let db = PhpDb::new(Arc::new(source));
    let mut graph = graph::Graph::new(snapshot, cancellation, &db);
    graph.build().ok_or(graph.failure)?;
    let problems = graph.findings().ok_or(graph.failure)?;
    Ok(Analysis {
        revision: snapshot.revision,
        problems,
    })
}
