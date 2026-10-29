//! Execution-free exception summaries. Budgets are shared across the entire request;
//! recursive edges consume depth and never reuse a deeper summary at shallow depth.
use super::{kind, N};
use crate::php::{
    db::{MemberKind, PhpDb},
    model::Visibility,
    query::{unit_at, Unit},
    signature::{callee_of, identifier_text, static_receiver},
};
use rustphp_core::{CancellationToken, TextRange};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpSyntaxNode,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct ThrowsPolicy {
    /// Maximum call edges; zero examines only explicit throws in this declaration.
    pub depth: u8,
    pub cancellation: Option<CancellationToken>,
}
impl Default for ThrowsPolicy {
    fn default() -> Self {
        Self {
            depth: 16,
            cancellation: None,
        }
    }
}
struct Scan<'a> {
    db: &'a PhpDb,
    policy: &'a ThrowsPolicy,
    unchecked: &'a [String],
    active: HashSet<(PathBuf, TextRange)>,
    nodes: usize,
    declarations: usize,
    bytes: usize,
}
impl Scan<'_> {
    fn stopped(&self) -> bool {
        self.nodes >= 131_072
            || self.declarations >= 256
            || self.bytes >= 8 * 1024 * 1024
            || self
                .policy
                .cancellation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
    }
    fn insert(&self, out: &mut Vec<String>, name: String) {
        if out.len() < 64
            && !crate::php::exceptions::is_unchecked(
                self.db,
                &name,
                self.unchecked.iter().map(String::as_str),
            )
            && !out.iter().any(|s| s.eq_ignore_ascii_case(&name))
        {
            out.push(name);
        }
    }
    fn stable(&self, unit: &Unit, call: &PhpSyntaxNode) -> bool {
        match kind(call) {
            Some(N::FuncCall) => true,
            Some(N::NewExpr) => crate::php::signature::first_name_text(call)
                .is_some_and(|n| !n.eq_ignore_ascii_case("static")),
            Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall) => {
                let Some(receiver) = call.first_child() else {
                    return false;
                };
                if kind(call) == Some(N::StaticCall)
                    && crate::php::signature::first_name_text(call)
                        .is_some_and(|n| n.eq_ignore_ascii_case("static"))
                {
                    return false;
                }
                let ty = if kind(call) == Some(N::StaticCall) {
                    static_receiver(unit, &receiver)
                } else {
                    unit.types.type_of(&receiver).map(|t| t.without_null())
                };
                let (Some(ty), Some(name)) = (ty, identifier_text(call)) else {
                    return false;
                };
                let Some(member) = self.db.member(&ty, MemberKind::Method, &name) else {
                    return false;
                };
                let explicit_static = kind(call) == Some(N::StaticCall)
                    && crate::php::signature::first_name_text(call).is_some_and(|n| {
                        !matches!(
                            n.to_ascii_lowercase().as_str(),
                            "self" | "parent" | "static"
                        )
                    });
                explicit_static
                    || member.class.is_final
                    || member
                        .method
                        .is_some_and(|m| m.is_final || m.visibility == Visibility::Private)
            }
            _ => false,
        }
    }
    fn declaration(
        &mut self,
        path: &Path,
        root: &PhpSyntaxNode,
        decl: &PhpSyntaxNode,
        depth: u8,
    ) -> Vec<String> {
        if self.stopped() || !self.active.insert((path.into(), decl.text_range())) {
            return Vec::new();
        }
        self.declarations += 1;
        let anchor = decl
            .children()
            .find(|n| kind(n) == Some(N::Identifier))
            .map_or(decl.text_range().start(), |n| n.text_range().start());
        let unit = unit_at(self.db, path, root, anchor);
        let mut out = Vec::new();
        let mut stack: Vec<_> = decl.children().collect();
        stack.reverse();
        while let Some(node) = stack.pop() {
            if self.stopped() {
                break;
            }
            self.nodes += 1;
            if matches!(
                kind(&node),
                Some(
                    N::FunctionDecl
                        | N::MethodDecl
                        | N::Closure
                        | N::ArrowFunction
                        | N::ClassDecl
                        | N::AnonymousClass
                )
            ) {
                continue;
            }
            let mut children = Vec::new();
            let sequential = kind(&node) == Some(N::Block)
                && !node
                    .descendants()
                    .any(|n| matches!(kind(&n), Some(N::GotoStmt | N::LabelStmt)));
            for child in node.children() {
                let ends = sequential && abrupt(&child);
                children.push(child);
                if ends {
                    break;
                }
            }
            stack.extend(children.into_iter().rev());
            let mut classes = Vec::new();
            if kind(&node) == Some(N::ThrowExpr) {
                if let Some(expr) = node.children().find(|c| ast::Expr::can_cast(c.kind())) {
                    let mut value = expr;
                    while kind(&value) == Some(N::ParenExpr) {
                        let Some(inner) = value.first_child() else {
                            break;
                        };
                        value = inner;
                    }
                    if let Some(ty) = unit.types.type_of(&value) {
                        classes.extend(ty.class_names().into_iter().map(str::to_owned));
                    }
                    // New expressions remain useful when core exception stubs are absent.
                    if kind(&value) == Some(N::NewExpr) {
                        if let Some(name) = crate::php::signature::first_name_text(&value) {
                            if let Some(class) = crate::php::signature::class_of_name(
                                &name,
                                &unit.names,
                                unit.class.as_ref(),
                            ) {
                                classes.push(class);
                            }
                        }
                    }
                }
            } else if depth > 0 {
                if let Some(callee) = callee_of(self.db, &unit, &node) {
                    classes.extend(callee.throws);
                    if self.stable(&unit, &node) {
                        if let Some(location) = callee.location {
                            if let Some(text) = self
                                .db
                                .text(&location.path)
                                .filter(|t| t.len() <= 1024 * 1024)
                            {
                                self.bytes += text.len();
                                if !self.stopped() {
                                    if let Some(parse) = self.db.parse(&location.path) {
                                        let callee_root = parse.syntax_node();
                                        let remaining = 131_072usize.saturating_sub(self.nodes);
                                        let declaration = callee_root
                                            .descendants()
                                            .take(remaining)
                                            .inspect(|_| self.nodes += 1)
                                            .find(|n| {
                                                matches!(
                                                    kind(n),
                                                    Some(N::FunctionDecl | N::MethodDecl)
                                                ) && n.children().any(|c| {
                                                    kind(&c) == Some(N::Identifier)
                                                        && c.text_range() == location.range
                                                })
                                            });
                                        if let Some(declaration) = declaration {
                                            classes.extend(self.declaration(
                                                &location.path,
                                                &callee_root,
                                                &declaration,
                                                depth - 1,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for class in classes {
                if !suppressed(self.db, &unit, &node, decl, &class) {
                    self.insert(&mut out, class);
                }
            }
        }
        self.active.remove(&(path.into(), decl.text_range()));
        out
    }
}

// Only suppress pending exceptions for a finally block proven to always replace
// the outcome. Conditional/unresolved control flow stays conservative.
fn abrupt(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::ReturnStmt | N::ThrowExpr) => true,
        Some(N::ExprStmt) => node.children().any(|c| kind(&c) == Some(N::ThrowExpr)),
        Some(N::Block) => terminal(node),
        _ => false,
    }
}
fn terminal(block: &PhpSyntaxNode) -> bool {
    if block
        .descendants()
        .any(|n| matches!(kind(&n), Some(N::GotoStmt | N::LabelStmt)))
    {
        return false;
    }
    block.children().any(|node| abrupt(&node))
}
fn suppressed(
    db: &PhpDb,
    unit: &Unit,
    node: &PhpSyntaxNode,
    decl: &PhpSyntaxNode,
    exception: &str,
) -> bool {
    for ancestor in node.ancestors().skip(1).take_while(|a| a != decl) {
        let Some(statement) = ast::TryStmt::cast(ancestor) else {
            continue;
        };
        if let Some(finally) = statement.finally() {
            if !finally
                .syntax()
                .text_range()
                .contains_range(node.text_range())
                && finally
                    .syntax()
                    .children()
                    .any(|b| kind(&b) == Some(N::Block) && terminal(&b))
            {
                return true;
            }
        }
        if statement
            .body()
            .is_some_and(|b| b.syntax().text_range().contains_range(node.text_range()))
        {
            for clause in statement.catches() {
                for ty in clause.types() {
                    let caught = unit.names.resolve_class_name(&super::text_of(ty.syntax()));
                    if caught.eq_ignore_ascii_case(exception)
                        || caught.eq_ignore_ascii_case("Throwable")
                        || db.is_subclass(exception, &caught)
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}
pub(super) fn collect(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    decl: &PhpSyntaxNode,
    unchecked: &[String],
    policy: &ThrowsPolicy,
) -> Vec<String> {
    Scan {
        db,
        policy,
        unchecked,
        active: HashSet::new(),
        nodes: 0,
        declarations: 0,
        bytes: 0,
    }
    .declaration(path, root, decl, policy.depth.min(64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::{
        db::MemorySource,
        phpdoc_gen::{doc_tags_with_policy, DocOptions},
    };
    use rustphp_core::TextSize;
    use std::sync::Arc;

    fn tags(code: &str, name: &str, depth: u8, unchecked: &[String]) -> Vec<String> {
        let source = MemorySource::new();
        source.insert("/p/leaf.php", "<?php namespace App; class Failure extends \\Exception {} class Other extends \\Exception {} function leaf(Failure $e) { throw ($e); } final class Worker { public static function run() { leaf(new Failure()); } public function __construct() { throw new Other(); } }");
        source.insert("/p/main.php", code);
        let db = PhpDb::new(Arc::new(source));
        doc_tags_with_policy(
            &db,
            Path::new("/p/main.php"),
            TextSize::new(code.find(name).unwrap() as u32),
            DocOptions::default(),
            unchecked,
            &ThrowsPolicy {
                depth,
                cancellation: None,
            },
        )
        .unwrap()
        .into_iter()
        .filter(|s| s.starts_with("@throws "))
        .collect()
    }
    #[test]
    fn undocumented_cross_file_typed_parenthesized_and_static_constructor_bodies() {
        let code = "<?php namespace App; function caller() { Worker::run(); new Worker(); }";
        let result = tags(code, "caller", 3, &[]);
        assert_eq!(result, ["@throws Failure", "@throws Other"]);
        assert!(tags(code, "caller", 0, &[]).is_empty());
        assert_eq!(tags(code, "caller", 1, &[]), ["@throws Other"]);
        assert_eq!(
            tags(code, "caller", 3, &["App\\Failure".into()]),
            ["@throws Other"]
        );
    }
    #[test]
    fn caught_finally_override_and_nested_function_isolation() {
        let code = "<?php namespace App; function caught() { try { leaf(new Failure()); } catch (Failure $e) { $x = new Other(); } } function overridden() { try { leaf(new Failure()); } finally { return; } } function replaced() { try { leaf(new Failure()); } finally { throw new Other(); } } function nested() { $f = function() { throw new Other(); }; } function unreachable() { try { leaf(new Failure()); } finally { return; throw new Other(); } }";
        assert!(tags(code, "caught", 3, &[]).is_empty());
        assert!(tags(code, "overridden", 3, &[]).is_empty());
        assert_eq!(tags(code, "replaced", 3, &[]), ["@throws Other"]);
        assert!(tags(code, "nested", 3, &[]).is_empty());
        assert!(tags(code, "unreachable", 3, &[]).is_empty());
    }
    #[test]
    fn catch_body_throws_escape_and_conditional_finally_preserves_pending() {
        let code = "<?php namespace App; function catcher() { try { leaf(new Failure()); } catch (Failure $e) { throw new Other(); } } function conditional($x) { try { leaf(new Failure()); } finally { if ($x) return; } }";
        assert_eq!(tags(code, "catcher", 3, &[]), ["@throws Other"]);
        assert_eq!(tags(code, "conditional", 3, &[]), ["@throws Failure"]);
    }
    #[test]
    fn recursion_and_unknown_virtual_dispatch_are_bounded() {
        let code = "<?php namespace App; function recurse() { recurse(); throw new Other(); } class Open { public function run() { throw new Failure(); } } function virtualCall(Open $o) { $o->run(); } final class Closed { public function run() { throw new Failure(); } } function fixedCall(Closed $o) { $o->run(); }";
        assert_eq!(tags(code, "recurse", 64, &[]), ["@throws Other"]);
        assert!(tags(code, "virtualCall", 64, &[]).is_empty());
        assert_eq!(tags(code, "fixedCall", 2, &[]), ["@throws Failure"]);
    }
    #[test]
    fn cancelled_generation_does_not_traverse() {
        let source = MemorySource::new();
        source.insert(
            "/p/main.php",
            "<?php function caller() { throw new Exception(); }",
        );
        let db = PhpDb::new(Arc::new(source));
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let result = doc_tags_with_policy(
            &db,
            Path::new("/p/main.php"),
            TextSize::new(15),
            DocOptions::default(),
            &[],
            &ThrowsPolicy {
                depth: 16,
                cancellation: Some(cancellation),
            },
        )
        .unwrap();
        assert!(!result.iter().any(|s| s.starts_with("@throws ")));
    }
}
