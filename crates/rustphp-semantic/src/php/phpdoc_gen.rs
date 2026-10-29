//! PHPDoc generation from the semantic model (roadmap "PHPDoc generation"):
//! the tags of a declaration (`@param` with declared or inferred types,
//! `@return` from the declaration or the inferred return type, `@throws` from
//! `throw` statements and the `@throws` of called functions and methods,
//! minus the exceptions caught around them, `@var` for properties), new
//! blocks for one declaration or every undocumented one in a range, and
//! updates of an existing block (missing tags added, stale `@param`s
//! dropped, descriptions kept).

use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{Expr, PhpAstNode};
use rustphp_syntax::php::query::{doc_comment, significant_token_at};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use rustphp_syntax::rowan::NodeOrToken;

use super::db::PhpDb;
use super::names::NameContext;
use super::query::unit_at;
use super::signature::{callee_of, short_type};
use super::types::PhpType;

#[path = "phpdoc_sync.rs"]
mod sync;

/// Settings › Editor › Code Style › PHP › PHPDoc generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocOptions {
    /// Tags for parameters/returns that already have a native type.
    pub native_types: bool,
    /// `@throws` tags.
    pub throws: bool,
}

impl Default for DocOptions {
    fn default() -> Self {
        Self {
            native_types: true,
            throws: true,
        }
    }
}

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn text_of(node: &PhpSyntaxNode) -> String {
    let mut out = String::new();
    let mut space = false;
    for t in node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
    {
        if t.kind().is_trivia() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push_str(t.text());
    }
    out
}

fn is_documentable(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(
            N::FunctionDecl
                | N::MethodDecl
                | N::PropertyDecl
                | N::ClassConstDecl
                | N::ClassDecl
                | N::InterfaceDecl
                | N::TraitDecl
                | N::EnumDecl
        )
    )
}

fn type_node(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.children().find(|c| {
        matches!(
            kind(c),
            Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
        )
    })
}

/// Nodes of a function body that belong to it (not to nested functions).
fn own_nodes(func: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    let mut out = Vec::new();
    let mut stack: Vec<PhpSyntaxNode> = func.children().collect();
    while let Some(n) = stack.pop() {
        if matches!(
            kind(&n),
            Some(
                N::Closure | N::ArrowFunction | N::FunctionDecl | N::AnonymousClass | N::ClassDecl
            )
        ) {
            continue;
        }
        stack.extend(n.children());
        out.push(n);
    }
    out.sort_by_key(|n| n.text_range().start());
    out
}

/// The classes caught around `node` inside `func`.
fn caught_around(node: &PhpSyntaxNode, func: &PhpSyntaxNode, names: &NameContext) -> Vec<String> {
    let mut out = Vec::new();
    for a in node.ancestors() {
        if a == *func {
            break;
        }
        if kind(&a) != Some(N::Block) {
            continue;
        }
        let Some(try_stmt) = a.parent().filter(|p| kind(p) == Some(N::TryStmt)) else {
            continue;
        };
        // Only the try's own block (not a catch or finally block).
        if try_stmt
            .children()
            .find(|c| kind(c) == Some(N::Block))
            .as_ref()
            != Some(&a)
        {
            continue;
        }
        for catch in try_stmt
            .children()
            .filter(|c| kind(c) == Some(N::CatchClause))
        {
            for name in catch.descendants().filter(|n| kind(n) == Some(N::Name)) {
                if let Some(t) = name.first_token() {
                    out.push(names.resolve_class_name(t.text()));
                }
            }
        }
    }
    out
}

/// The tag lines (`@param int $a`, …) for the declaration `decl`.
fn tags_for(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    decl: &PhpSyntaxNode,
    options: DocOptions,
    unchecked: &[String],
) -> Vec<String> {
    let names = NameContext::at(root, decl.text_range().start());
    match kind(decl) {
        Some(N::FunctionDecl | N::MethodDecl) => {
            let mut lines = Vec::new();
            let name = decl
                .children()
                .find(|c| kind(c) == Some(N::Identifier))
                .and_then(|i| i.first_token())
                .map(|t| t.text().to_string())
                .unwrap_or_default();
            let at = decl
                .children()
                .find(|c| kind(c) == Some(N::Identifier))
                .map_or(decl.text_range().start(), |i| i.text_range().start());
            let unit = unit_at(db, path, root, at);
            for p in decl
                .children()
                .find(|n| kind(n) == Some(N::ParamList))
                .into_iter()
                .flat_map(|list| list.children())
                .filter(|n| kind(n) == Some(N::Param))
            {
                let Some(var) = p
                    .children_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .find(|t| t.kind().token() == Some(T::Variable))
                else {
                    continue;
                };
                let variadic = p
                    .children_with_tokens()
                    .any(|e| e.kind().token() == Some(T::Ellipsis));
                let declared = type_node(&p).map(|t| text_of(&t));
                if declared.is_some() && !options.native_types {
                    continue;
                }
                let default = p
                    .children()
                    .find_map(Expr::cast)
                    .map(|e| super::model::literal_type(&e))
                    .filter(|t| t.is_known() && *t != PhpType::Null);
                let ty = declared.unwrap_or_else(|| {
                    if let Some(d) = &default {
                        return short_type(d, &names);
                    }
                    // The type the body sees.
                    unit.types
                        .exprs
                        .iter()
                        .find(|((r, _), _)| *r == var.text_range())
                        .map(|(_, t)| t.clone())
                        .filter(|t| t.is_known())
                        .map_or_else(|| "mixed".to_string(), |t| short_type(&t, &names))
                });
                lines.push(format!(
                    "@param {ty} {}{}",
                    if variadic { "..." } else { "" },
                    var.text()
                ));
            }
            let constructor = name.eq_ignore_ascii_case("__construct");
            let has_body = decl.children().any(|c| kind(&c) == Some(N::Block));
            if !constructor {
                match decl.children().find(|c| kind(c) == Some(N::ReturnType)) {
                    Some(rt) => {
                        if options.native_types {
                            let ty = text_of(&rt);
                            lines.push(format!("@return {}", ty.trim_start_matches(':').trim()));
                        }
                    }
                    None if has_body => {
                        let ty = PhpType::union(unit.types.returns.iter().cloned());
                        let ty = if unit.types.returns.is_empty() {
                            "void".to_string()
                        } else if ty.is_known() {
                            short_type(&ty, &names)
                        } else {
                            "mixed".to_string()
                        };
                        lines.push(format!("@return {ty}"));
                    }
                    None => lines.push("@return mixed".into()),
                }
            }
            if options.throws {
                let mut thrown: Vec<String> = Vec::new();
                for n in own_nodes(decl) {
                    let classes: Vec<String> = match kind(&n) {
                        Some(N::ThrowExpr) => n
                            .children()
                            .find(|c| kind(c) == Some(N::NewExpr))
                            .and_then(|new| new.children().find(|c| kind(c) == Some(N::Name)))
                            .and_then(|name| name.first_token())
                            .map(|t| vec![names.resolve_class_name(t.text())])
                            .unwrap_or_default(),
                        Some(
                            N::FuncCall
                            | N::MethodCall
                            | N::NullsafeMethodCall
                            | N::StaticCall
                            | N::NewExpr,
                        ) => callee_of(db, &unit, &n)
                            .map(|c| c.throws)
                            .unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    if classes.is_empty() {
                        continue;
                    }
                    let caught = caught_around(&n, decl, &names);
                    for c in classes {
                        if super::exceptions::is_unchecked(
                            db,
                            &c,
                            unchecked.iter().map(String::as_str),
                        ) {
                            continue;
                        }
                        let is_caught = caught.iter().any(|k| {
                            k.eq_ignore_ascii_case(&c)
                                || k.eq_ignore_ascii_case("Throwable")
                                || db.is_subclass(&c, k)
                        });
                        if !is_caught && !thrown.iter().any(|t| t.eq_ignore_ascii_case(&c)) {
                            thrown.push(c);
                        }
                    }
                }
                for c in thrown {
                    lines.push(format!(
                        "@throws {}",
                        short_type(&PhpType::named(c), &names)
                    ));
                }
            }
            lines
        }
        Some(N::PropertyDecl) => {
            let declared = type_node(decl).map(|t| text_of(&t));
            if declared.is_some() && !options.native_types {
                return Vec::new();
            }
            let ty = declared.unwrap_or_else(|| {
                decl.descendants()
                    .filter(|n| kind(n) == Some(N::PropertyItem))
                    .find_map(|item| {
                        item.children()
                            .find_map(Expr::cast)
                            .map(|e| super::model::literal_type(&e))
                    })
                    .filter(|t| t.is_known())
                    .map_or_else(|| "mixed".to_string(), |t| short_type(&t, &names))
            });
            vec![format!("@var {ty}")]
        }
        _ => Vec::new(),
    }
}

/// The declaration a caret at `offset` documents: the one on its line or
/// around it.
fn declaration_at(root: &PhpSyntaxNode, text: &str, offset: TextSize) -> Option<PhpSyntaxNode> {
    let at = usize::from(offset).min(text.len());
    let ls = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let le = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let first_code = text[ls..le]
        .find(|c: char| !c.is_whitespace())
        .map_or(at, |i| ls + i);
    for probe in [first_code, at] {
        if let Some(t) = significant_token_at(root, TextSize::new(probe as u32)) {
            if let Some(d) = t.parent_ancestors().find(is_documentable) {
                return Some(d);
            }
        }
    }
    None
}

fn render(indent: &str, summary: Option<&str>, tags: &[String]) -> String {
    let mut doc = format!("{indent}/**\n");
    if let Some(s) = summary {
        doc.push_str(&format!("{indent} * {s}\n"));
        if !tags.is_empty() {
            doc.push_str(&format!("{indent} *\n"));
        }
    }
    for t in tags {
        doc.push_str(&format!("{indent} * {t}\n"));
    }
    if summary.is_none() && tags.is_empty() {
        doc.push_str(&format!("{indent} *\n"));
    }
    doc.push_str(&format!("{indent} */\n"));
    doc
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn summary_for(decl: &PhpSyntaxNode) -> Option<String> {
    let word = match kind(decl)? {
        N::ClassDecl => "Class",
        N::InterfaceDecl => "Interface",
        N::TraitDecl => "Trait",
        N::EnumDecl => "Enum",
        _ => return None,
    };
    let name = decl
        .children()
        .find(|c| kind(c) == Some(N::Identifier))?
        .first_token()?
        .text()
        .to_string();
    Some(format!("{word} {name}"))
}

/// The tag lines for the declaration at `offset` (the `/**` + Enter stub).
pub fn doc_tags(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    options: DocOptions,
) -> Option<Vec<String>> {
    doc_tags_with_unchecked(db, path, offset, options, &[])
}

/// Uses the configured unchecked exception hierarchy. The legacy API above
/// continues to include unchecked throws for backwards compatibility.
pub fn doc_tags_with_unchecked(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    options: DocOptions,
    unchecked: &[String],
) -> Option<Vec<String>> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let text = root.text().to_string();
    let decl = declaration_at(&root, &text, offset)?;
    Some(tags_for(db, path, &root, &decl, options, unchecked))
}

/// Generate PHPDoc (or Update PHPDoc Comment) for the declaration at
/// `offset`: the edit inserting a new block or replacing the existing one.
pub fn generate_or_update(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    options: DocOptions,
) -> Option<(TextRange, String)> {
    generate_or_update_with_unchecked(db, path, offset, options, &[])
}

/// Uses the configured unchecked exception hierarchy. The legacy API above
/// continues to include unchecked throws for backwards compatibility.
pub fn generate_or_update_with_unchecked(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    options: DocOptions,
    unchecked: &[String],
) -> Option<(TextRange, String)> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let text = root.text().to_string();
    let decl = declaration_at(&root, &text, offset)?;
    let tags = tags_for(db, path, &root, &decl, options, unchecked);
    let start = usize::from(decl.text_range().start());
    let ls = line_start(&text, start);
    let indent: String = text[ls..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    match doc_comment(&decl) {
        None => Some((
            TextRange::empty(TextSize::new(ls as u32)),
            render(&indent, summary_for(&decl).as_deref(), &tags),
        )),
        Some(doc) => {
            let updated =
                sync::update_signature(db, &root, &decl, doc.text(), &tags, &indent, options);
            let r = doc.text_range();
            (updated != doc.text()).then_some((r, updated))
        }
    }
}

/// An existing doc comment with the missing tags added and `@param`s of
/// parameters that no longer exist dropped (descriptions and other tags kept).
pub fn update(doc: &str, tags: &[String], indent: &str) -> String {
    let body = doc.trim().trim_start_matches("/**").trim_end_matches("*/");
    let lines: Vec<String> = body
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix('*').unwrap_or(t);
            t.strip_prefix(' ').unwrap_or(t).trim_end().to_string()
        })
        .collect();
    // Trim leading/trailing blank lines.
    let mut lines: Vec<String> = lines.into_iter().skip_while(|l| l.is_empty()).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let param_of = |l: &str| -> Option<String> {
        let rest = l.strip_prefix("@param")?;
        rest.split_whitespace()
            .find(|w| w.starts_with('$') || w.starts_with("...$"))
            .map(|w| w.trim_start_matches("...").to_string())
    };
    let wanted_params: Vec<(String, &String)> = tags
        .iter()
        .filter_map(|t| param_of(t).map(|p| (p, t)))
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut params_done = false;
    let emit_params = |out: &mut Vec<String>, existing: &[String]| {
        for (p, tag) in &wanted_params {
            match existing
                .iter()
                .find(|l| param_of(l).as_deref() == Some(p.as_str()))
            {
                Some(l) => out.push(l.clone()),
                None => out.push((*tag).clone()),
            }
        }
    };
    let existing_params: Vec<String> = lines
        .iter()
        .filter(|l| param_of(l).is_some())
        .cloned()
        .collect();
    for l in &lines {
        if param_of(l).is_some() {
            if !params_done {
                emit_params(&mut out, &existing_params);
                params_done = true;
            }
            continue;
        }
        if !params_done && l.starts_with('@') && !wanted_params.is_empty() {
            emit_params(&mut out, &existing_params);
            params_done = true;
        }
        out.push(l.clone());
    }
    if !params_done && !wanted_params.is_empty() {
        if out
            .last()
            .is_some_and(|l| !l.starts_with('@') && !l.is_empty())
        {
            out.push(String::new());
        }
        emit_params(&mut out, &existing_params);
    }
    let has_tag = |prefix: &str, out: &[String]| out.iter().any(|l| l.starts_with(prefix));
    for t in tags {
        if t.starts_with("@return") && !has_tag("@return", &out) {
            out.push(t.clone());
        }
        if t.starts_with("@var") && !has_tag("@var", &out) {
            out.push(t.clone());
        }
        if let Some(class) = t.strip_prefix("@throws ") {
            let present = out.iter().any(|l| {
                l.strip_prefix("@throws")
                    .and_then(|r| r.split_whitespace().next())
                    .is_some_and(|c| {
                        c.trim_start_matches('\\')
                            .eq_ignore_ascii_case(class.trim_start_matches('\\'))
                    })
            });
            if !present {
                out.push(t.clone());
            }
        }
    }
    let mut doc = String::from("/**\n");
    for l in out {
        if l.is_empty() {
            doc.push_str(&format!("{indent} *\n"));
        } else {
            doc.push_str(&format!("{indent} * {l}\n"));
        }
    }
    doc.push_str(&format!("{indent} */"));
    doc
}

/// Generate PHPDoc Blocks: new blocks for every undocumented declaration
/// in `range` (the whole file when `None`).
pub fn generate_all(
    db: &PhpDb,
    path: &Path,
    range: Option<TextRange>,
    options: DocOptions,
) -> Vec<(TextRange, String)> {
    generate_all_with_unchecked(db, path, range, options, &[])
}

/// Uses the configured unchecked exception hierarchy. The legacy API above
/// continues to include unchecked throws for backwards compatibility.
pub fn generate_all_with_unchecked(
    db: &PhpDb,
    path: &Path,
    range: Option<TextRange>,
    options: DocOptions,
    unchecked: &[String],
) -> Vec<(TextRange, String)> {
    let Some(parse) = db.parse(path) else {
        return Vec::new();
    };
    let root = parse.syntax_node();
    let text = root.text().to_string();
    let mut out = Vec::new();
    for decl in root.descendants().filter(is_documentable) {
        if range.is_some_and(|r| r.intersect(decl.text_range()).is_none()) {
            continue;
        }
        if doc_comment(&decl).is_some() {
            continue;
        }
        // Functions inside function bodies are left alone.
        if decl
            .ancestors()
            .skip(1)
            .any(|a| matches!(kind(&a), Some(N::FunctionDecl | N::MethodDecl | N::Closure)))
        {
            continue;
        }
        let tags = tags_for(db, path, &root, &decl, options, unchecked);
        let start = usize::from(decl.text_range().start());
        let ls = line_start(&text, start);
        if !text[ls..start].trim().is_empty() {
            continue;
        }
        let indent: String = text[ls..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        out.push((
            TextRange::empty(TextSize::new(ls as u32)),
            render(&indent, summary_for(&decl).as_deref(), &tags),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    const LIB: &str = "<?php namespace App;\nclass NotFound extends \\Exception {}\nclass Denied extends \\Exception {}\nclass Repo {\n /** @throws NotFound */\n public function find(int $id): User {}\n /** @throws Denied */\n public static function check(): void {}\n}\nclass User {}\n";

    fn db(code: &str) -> PhpDb {
        let source = MemorySource::new();
        source.insert("/p/Repo.php", LIB);
        source.insert("/p/stubs/Core.php", "<?php\nclass Exception {}\n");
        let db = PhpDb::new(Arc::new(source));
        db.set_overlay("/p/main.php", code);
        db
    }

    fn apply(code: &str, edits: Vec<(TextRange, String)>) -> String {
        let mut edits = edits;
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
        let mut out = code.to_string();
        for (r, s) in edits {
            out.replace_range(std::ops::Range::<usize>::from(r), &s);
        }
        out
    }

    const CODE: &str = "<?php\nnamespace App;\n\nclass Service\n{\n    private $count = 0;\n\n    public function load(Repo $repo, $id = 1, string ...$tags)\n    {\n        try {\n            Repo::check();\n        } catch (Denied $e) {\n        }\n        if (!$id) {\n            throw new \\InvalidArgumentException();\n        }\n        return $repo->find($id);\n    }\n\n    public function __construct(int $a) {}\n}\n";

    #[test]
    fn tags_from_types_inference_and_throws() {
        let db = db(CODE);
        let path = Path::new("/p/main.php");
        let at = TextSize::new(CODE.find("function load").unwrap() as u32);
        let tags = doc_tags(&db, path, at, DocOptions::default()).unwrap();
        assert_eq!(
            tags,
            vec![
                "@param Repo $repo",
                "@param int $id",
                "@param string ...$tags",
                "@return User",
                "@throws \\InvalidArgumentException",
                "@throws NotFound",
            ]
        );
        let tags = doc_tags(
            &db,
            path,
            at,
            DocOptions {
                native_types: false,
                throws: false,
            },
        )
        .unwrap();
        assert_eq!(tags, vec!["@param int $id", "@return User"]);
        let ctor = TextSize::new(CODE.find("__construct").unwrap() as u32);
        assert_eq!(
            doc_tags(&db, path, ctor, DocOptions::default()).unwrap(),
            vec!["@param int $a"]
        );
        let prop = TextSize::new(CODE.find("$count").unwrap() as u32);
        assert_eq!(
            doc_tags(&db, path, prop, DocOptions::default()).unwrap(),
            vec!["@var int"]
        );
    }

    #[test]
    fn generate_update_and_all_blocks() {
        let db = db(CODE);
        let path = Path::new("/p/main.php");
        let out = apply(
            CODE,
            generate_all(
                &db,
                path,
                None,
                DocOptions {
                    native_types: true,
                    throws: false,
                },
            ),
        );
        assert!(
            out.contains("/**\n * Class Service\n */\nclass Service"),
            "{out}"
        );
        assert!(
            out.contains("    /**\n     * @var int\n     */\n    private $count = 0;"),
            "{out}"
        );
        assert!(out.contains("    /**\n     * @param Repo $repo\n     * @param int $id\n     * @param string ...$tags\n     * @return User\n     */\n    public function load("), "{out}");
        // Update: a stale and a missing parameter; the description is kept.
        let code = "<?php\nnamespace App;\n/**\n * Loads it.\n *\n * @param int $old gone\n * @param Repo $repo the repo\n */\nfunction load(Repo $repo, int $id): User { throw new NotFound(); }\n";
        db.set_overlay("/p/main.php", code);
        let (range, doc) = generate_or_update(
            &db,
            path,
            TextSize::new(code.find("function").unwrap() as u32),
            DocOptions::default(),
        )
        .unwrap();
        assert_eq!(
            &code[range],
            "/**\n * Loads it.\n *\n * @param int $old gone\n * @param Repo $repo the repo\n */"
        );
        assert_eq!(doc, "/**\n * Loads it.\n *\n * @param Repo $repo the repo\n * @param int $id\n * @return User\n * @throws NotFound\n */");
        let fresh = "<?php\nfunction f($a) { return 1; }\n";
        db.set_overlay("/p/main.php", fresh);
        let (r, doc) =
            generate_or_update(&db, path, TextSize::new(7), DocOptions::default()).unwrap();
        assert_eq!(usize::from(r.start()), 6);
        assert_eq!(doc, "/**\n * @param mixed $a\n * @return int\n */\n");
    }
}

#[cfg(test)]
mod unchecked_policy_tests {
    use super::*;
    use crate::php::MemorySource;
    use std::sync::Arc;

    #[test]
    fn configured_generation_filters_direct_and_documented_call_throws_without_changing_legacy_api()
    {
        let source = Arc::new(MemorySource::new());
        source.insert(
            "/runtime/Exceptions.php",
            "<?php class Exception {} class RuntimeException extends Exception {}",
        );
        let text = "<?php\nnamespace App;\nclass Unchecked extends \\Exception {}\nclass Child extends Unchecked {}\nclass Checked extends \\Exception {}\n/** @throws Child */\nfunction leaf() {}\nfunction generate() { leaf(); throw new Checked(); throw new \\RuntimeException(); }\nfunction caught() { try { leaf(); } catch (Unchecked $e) {} }\n";
        let path = Path::new("/project/main.php");
        source.insert(path, text);
        let db = PhpDb::new(source);
        let at = TextSize::from((text.find("function generate").unwrap() + 10) as u32);
        let legacy = doc_tags(&db, path, at, DocOptions::default()).unwrap();
        assert!(legacy.iter().any(|t| t == "@throws Child"), "{legacy:?}");
        assert!(
            legacy.iter().any(|t| t.contains("RuntimeException")),
            "{legacy:?}"
        );
        let configured = vec!["\\aPP\\uNCHECKED".into(), "RuntimeException".into()];
        let tags =
            doc_tags_with_unchecked(&db, path, at, DocOptions::default(), &configured).unwrap();
        assert_eq!(
            tags.iter()
                .filter(|t| t.starts_with("@throws "))
                .cloned()
                .collect::<Vec<_>>(),
            vec!["@throws Checked"]
        );
        let (_, generated) =
            generate_or_update_with_unchecked(&db, path, at, DocOptions::default(), &configured)
                .unwrap();
        assert!(
            generated.contains("@throws Checked")
                && !generated.contains("@throws Child")
                && !generated.contains("RuntimeException"),
            "{generated}"
        );
        let empty = doc_tags_with_unchecked(&db, path, at, DocOptions::default(), &[]).unwrap();
        assert_eq!(
            legacy, empty,
            "an empty policy explicitly keeps every exception checked"
        );
        let caught = TextSize::from((text.find("function caught").unwrap() + 10) as u32);
        let tags = doc_tags_with_unchecked(&db, path, caught, DocOptions::default(), &[]).unwrap();
        assert!(!tags.iter().any(|t| t.starts_with("@throws ")), "{tags:?}");
    }

    #[test]
    fn ui_default_policy_matches_inspection_defaults_but_legacy_generation_keeps_unchecked_tags() {
        let source = Arc::new(MemorySource::new());
        source.insert(
            "/runtime/Exceptions.php",
            "<?php class Exception {} class RuntimeException extends Exception {}",
        );
        let path = Path::new("/project/main.php");
        source.insert(
            path,
            "<?php\nfunction run() { throw new \\RuntimeException(); }\n",
        );
        let db = PhpDb::new(source);
        let at = TextSize::from(16);
        assert!(doc_tags(&db, path, at, DocOptions::default())
            .unwrap()
            .iter()
            .any(|t| t.contains("RuntimeException")));
        let defaults = super::super::exceptions::DEFAULT_UNCHECKED
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>();
        assert!(
            !doc_tags_with_unchecked(&db, path, at, DocOptions::default(), &defaults)
                .unwrap()
                .iter()
                .any(|t| t.starts_with("@throws "))
        );
    }
}
