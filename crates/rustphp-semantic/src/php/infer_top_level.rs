//! Resuming a file's top-level walk where an edit begins.
//!
//! A top-level script is analysed as one unit ([`super::super::query::unit_at`]),
//! so every keystroke in a long script walked every statement again (twice:
//! completion and inlay hints). Without labels the walk of a statement list is
//! linear, so the analyzer state before a statement is enough to continue from
//! it. A [`TopLevelCache`] keeps that state before the statement last edited
//! (or at the caret); the next walk of the file resumes there when
//!
//! * everything before that statement is the same text (tokens and trees),
//! * the rest of the database is unchanged ([`PhpDb::foreign_stamp`]) and the
//!   names in effect are the same,
//! * the statements from there on declare the same things (functions,
//!   classes, constants, namespaces and imports are visible to the earlier
//!   statements through the database), and
//! * no label (`goto` makes the walk non-linear) or anonymous class (whose
//!   identity hashes the whole text) occurs in the file.
//!
//! The result is the one a full walk produces (`top_level_tests`).
use super::*;
use flow::MAX_STEPS;
use rustphp_syntax::rowan::{self, GreenNode, NodeOrToken, WalkEvent};
use std::path::{Path, PathBuf};

/// Scripts with fewer statements are walked in full (cheap; no copies kept).
const MIN_STATEMENTS: usize = 64;

/// The walk state before one top-level statement.
pub(crate) struct Checkpoint {
    /// The statement's index; the walk resumes with it.
    index: usize,
    /// Where it starts: everything before is compared with the new text.
    start: TextSize,
    env: Env,
    state: AnalyzerState,
}

/// What a top-level walk left for the next one of the same file.
pub(crate) struct TopLevelCache {
    path: PathBuf,
    foreign: u64,
    names: NameContext,
    /// The file's tree the checkpoint belongs to.
    green: GreenNode,
    checkpoint: Arc<Checkpoint>,
    /// The declarations of the statements from the checkpoint on.
    declarations: Vec<GreenNode>,
}

impl TopLevelCache {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

/// The top-level statements of a file, as the walk sees them.
fn statements(list: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    list.children()
        .filter(|node| ast::Stmt::can_cast(node.kind()) || kind(node) == Some(N::AltBlock))
        .collect()
}

/// The declarations of `statements`, each with the index of its statement
/// (outermost declaring nodes; a statement mentioning `define` counts as
/// one), or `None` when a label or an anonymous class occurs.
fn declarations(statements: &[PhpSyntaxNode]) -> Option<Vec<(usize, GreenNode)>> {
    let mut out = Vec::new();
    for (index, statement) in statements.iter().enumerate() {
        let mut inside = 0usize;
        let mut defines = false;
        for event in statement.preorder_with_tokens() {
            match event {
                WalkEvent::Enter(NodeOrToken::Node(node)) => match kind(&node) {
                    Some(N::LabelStmt | N::AnonymousClass) => return None,
                    Some(k) if declaring(k) => {
                        if inside == 0 {
                            out.push((index, node.green().into_owned()));
                        }
                        inside += 1;
                    }
                    _ => {}
                },
                WalkEvent::Leave(NodeOrToken::Node(node)) => {
                    if kind(&node).is_some_and(declaring) {
                        inside -= 1;
                    }
                }
                WalkEvent::Enter(NodeOrToken::Token(token)) => {
                    defines |= token.text().eq_ignore_ascii_case("define");
                }
                WalkEvent::Leave(NodeOrToken::Token(_)) => {}
            }
        }
        if defines {
            out.push((index, statement.green().into_owned()));
        }
    }
    Some(out)
}

fn declaring(kind: N) -> bool {
    matches!(
        kind,
        N::FunctionDecl
            | N::ClassDecl
            | N::InterfaceDecl
            | N::TraitDecl
            | N::EnumDecl
            | N::ConstDecl
            | N::NamespaceDecl
            | N::UseDecl
            | N::DeclareStmt
    )
}

/// Where two file trees first differ: the start of the first top-level
/// element (statement, token or trivia) that is not the same, `None` when
/// the trees are equal.
fn first_difference(old: &rowan::GreenNodeData, new: &rowan::GreenNodeData) -> Option<TextSize> {
    let mut at = TextSize::new(0);
    let mut old_children = old.children();
    let mut new_children = new.children();
    loop {
        match (old_children.next(), new_children.next()) {
            (None, None) => return None,
            (Some(a), Some(b)) => {
                let same = match (a, b) {
                    (NodeOrToken::Node(a), NodeOrToken::Node(b)) => std::ptr::eq(a, b) || a == b,
                    (NodeOrToken::Token(a), NodeOrToken::Token(b)) => a == b,
                    _ => false,
                };
                if !same {
                    return Some(at);
                }
                at += a.text_len();
            }
            _ => return Some(at),
        }
    }
}

/// `analyzer.statements(root, Some(Env::default()))` for a file's top-level
/// code (a fresh analyzer of `path` without a class), resumed from the cached
/// walk of an earlier text when its prefix still holds. The checkpoint for
/// the next walk goes before the statement edited since that text (else
/// before the one at `offset`): the next edit is likely there too.
pub(crate) fn walk(analyzer: &mut Analyzer, path: &Path, root: &PhpSyntaxNode, offset: TextSize) {
    let db = analyzer.db;
    let statements = statements(root);
    if statements.len() < MIN_STATEMENTS || analyzer.class.is_some() {
        analyzer.statements(root, Some(Env::default()));
        return;
    }
    let foreign = db.foreign_stamp(path);
    let green = root.green().into_owned();
    let cached = db
        .top_level_walk(path)
        .filter(|cached| cached.foreign == foreign && cached.names == analyzer.names);
    // Where this text first differs from the cached walk's (`Some(None)`: not
    // at all), and whether everything before its checkpoint is unchanged.
    let difference = cached
        .as_ref()
        .map(|cached| first_difference(&cached.green, &green));
    let cached = cached.filter(|cached| {
        difference
            .flatten()
            .is_none_or(|at| at >= cached.checkpoint.start)
    });
    // Declarations from the resume point on: the earlier statements may see
    // them, so they must be the cached walk's. (The cached prefix was checked
    // for labels and anonymous classes when it was walked.)
    let mut from = cached.as_ref().map_or(0, |cached| cached.checkpoint.index);
    let Some(mut declared) = declarations(&statements[from..]) else {
        analyzer.statements(root, Some(Env::default()));
        return;
    };
    let resume = cached.filter(|cached| {
        cached.declarations.len() == declared.len()
            && cached
                .declarations
                .iter()
                .zip(&declared)
                .all(|(old, (_, new))| old == new)
    });
    if resume.is_none() && from > 0 {
        from = 0;
        let Some(all) = declarations(&statements) else {
            analyzer.statements(root, Some(Env::default()));
            return;
        };
        declared = all;
    }
    // The statement the edit (else the caret) is in or after; the
    // checkpoint goes one before it, so typing at a statement's edge keeps it.
    let edited = match difference {
        Some(Some(at)) => statements.partition_point(|s| s.text_range().end() <= at),
        Some(None) => statements.len(),
        None => statements.partition_point(|s| s.text_range().end() < offset),
    };
    let start = resume.as_ref().map_or(0, |cached| cached.checkpoint.index);
    let record_at = edited.saturating_sub(1).min(statements.len() - 1);
    let record = match &resume {
        // Unchanged text keeps its checkpoint; an edit further on moves it.
        Some(_) if difference == Some(None) => None,
        Some(cached) => (record_at > cached.checkpoint.index).then_some(record_at),
        None => Some(record_at),
    };
    #[cfg(test)]
    tests::RESUMED.with(|resumed| resumed.set(resumed.get() + usize::from(resume.is_some())));
    let saved = std::mem::take(&mut analyzer.abrupt);
    let env = match &resume {
        Some(cached) => {
            analyzer.restore(cached.checkpoint.state.clone());
            cached.checkpoint.env.clone()
        }
        None => Env::default(),
    };
    let (result, checkpoint) = analyzer.walk_linear(root, &statements, start, env, record);
    analyzer.finish_statements(root, saved, result);
    let checkpoint = match (checkpoint, resume) {
        (Some(checkpoint), _) => Arc::new(checkpoint),
        // The cached state still describes this text's prefix.
        (None, Some(cached)) => cached.checkpoint.clone(),
        (None, None) => return,
    };
    let declarations = declared
        .into_iter()
        .filter(|(index, _)| from + index >= checkpoint.index)
        .map(|(_, green)| green)
        .collect();
    db.keep_top_level_walk(Arc::new(TopLevelCache {
        path: path.to_path_buf(),
        foreign,
        names: analyzer.names.clone(),
        green,
        checkpoint,
        declarations,
    }));
}

impl Analyzer<'_> {
    /// [`Analyzer::flow_statements`] of a list without labels (a straight
    /// line of statements) from statement `start` on, with the state before
    /// it in place; copies the state before statement `record` on the way.
    fn walk_linear(
        &mut self,
        list: &PhpSyntaxNode,
        statements: &[PhpSyntaxNode],
        start: usize,
        env: Env,
        record: Option<usize>,
    ) -> (Option<Env>, Option<Checkpoint>) {
        // A walk reaches a statement only through all the earlier ones.
        let mut reached = vec![false; statements.len()];
        reached[..start].fill(true);
        let mut exits = Vec::new();
        let mut checkpoint = None;
        let mut index = start;
        let mut current = Some(env);
        while let Some(env) = current.take() {
            let Some(statement) = statements.get(index) else {
                exits.push(Some(env));
                break;
            };
            if record == Some(index) {
                checkpoint = Some(Checkpoint {
                    index,
                    start: statement.text_range().start(),
                    env: env.clone(),
                    state: self.snapshot(),
                });
            }
            if self.flow_steps >= MAX_STEPS {
                self.widen_region(list.text_range());
                self.abrupt.push(Edge {
                    outcome: Outcome::Return(PhpType::Mixed),
                    env: env.clone(),
                });
                break;
            }
            reached[index] = true;
            self.out
                .statement_reachability
                .insert(statement.text_range(), true);
            // Jumps leave the list as abrupt edges: no label routes them back.
            current = self.stmt(statement, env);
            index += 1;
        }
        if self.flow_steps < MAX_STEPS {
            for (statement, reached) in statements.iter().zip(reached) {
                if !reached {
                    self.unreachable_variable_body(statement, Env::default());
                }
            }
        }
        (merge(exits), checkpoint)
    }
}

#[cfg(test)]
#[path = "infer_top_level_tests.rs"]
mod tests;
