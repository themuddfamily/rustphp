//! Type / method / call hierarchies and implementation navigation (roadmap §2.7).

use std::path::PathBuf;
use std::sync::Arc;

use rustpy_core::{TextRange, TextSize};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::rowan;
use rustpy_syntax::SyntaxKind;

use crate::db::{Analysis, FileInfo};
use crate::features::{self, Location};
use crate::infer::Inferer;
use crate::types::{ClassRef, Type};
use crate::usages;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyNode {
    pub name: String,
    pub path: PathBuf,
    /// Range to select when navigating (the name token).
    pub range: TextRange,
    pub detail: String,
    pub children: Vec<HierarchyNode>,
}

/// The expression node whose range is exactly `range`.
fn expr_at_range(root: &rustpy_syntax::SyntaxNode, range: TextRange) -> Option<ast::Expr> {
    let start = match root.covering_element(range) {
        rowan::NodeOrToken::Node(n) => n,
        rowan::NodeOrToken::Token(t) => t.parent()?,
    };
    start
        .ancestors()
        .find(|a| a.text_range() == range && ast::Expr::can_cast(a.kind()))
        .and_then(ast::Expr::cast)
}

pub(crate) fn class_name_range(file: &FileInfo, class: &ClassRef) -> TextRange {
    let root = file.parse.syntax_node();
    root.covering_element(class.range)
        .into_node()
        .and_then(|n| {
            n.ancestors()
                .find(|a| a.kind() == SyntaxKind::CLASS_DEF)
                .or(Some(n))
        })
        .and_then(|n| {
            n.children_with_tokens()
                .filter_map(|e| e.into_token())
                .find(|t| t.kind() == SyntaxKind::IDENT)
                .map(|t| t.text_range())
        })
        .unwrap_or(class.range)
}

fn node_for_class(db: &Analysis, class: &ClassRef, detail: String) -> Option<HierarchyNode> {
    let file = db.file(class.file)?;
    Some(HierarchyNode {
        name: class.name.to_string(),
        path: file.path.clone(),
        range: class_name_range(&file, class),
        detail,
        children: Vec::new(),
    })
}

/// The class definition enclosing (or at) `offset`, if any.
pub fn class_at(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Option<ClassRef> {
    let offset = crate::clamp_offset(file, offset);
    let inf = Inferer::new(db);
    // A reference to a class: `Foo` in an expression.
    if let Some(tok) = features::ident_at(file, offset) {
        if let Some(parent) = tok.parent() {
            if let Some(expr) = ast::Expr::cast(parent.clone()) {
                if let Type::Class(c, _) | Type::Instance(c, _) | Type::SelfType(c) =
                    inf.type_of_expr(file, &expr)
                {
                    return Some(c);
                }
            }
            // The name of a class definition.
            if parent.kind() == SyntaxKind::CLASS_DEF {
                return Some(ClassRef {
                    file: file.id,
                    range: parent.text_range(),
                    name: tok.text().into(),
                });
            }
        }
    }
    // Otherwise the enclosing class definition.
    let root = file.parse.syntax_node();
    let tok = root
        .token_at_offset(offset)
        .left_biased()
        .or_else(|| root.token_at_offset(offset).right_biased())?;
    let def = tok
        .parent_ancestors()
        .find(|n| n.kind() == SyntaxKind::CLASS_DEF)?;
    let name = ast::ClassDef::cast(def.clone())?.name_text();
    Some(ClassRef {
        file: file.id,
        range: def.text_range(),
        name: name.into(),
    })
}

/// Supertypes tree rooted at the class at `offset` (bases recursively).
pub fn supertypes(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Option<HierarchyNode> {
    let offset = crate::clamp_offset(file, offset);
    let class = class_at(db, file, offset)?;
    let inf = Inferer::new(db);
    fn build(db: &Analysis, inf: &Inferer, c: &ClassRef, depth: usize) -> Option<HierarchyNode> {
        let mut node = node_for_class(db, c, String::new())?;
        if depth > 12 {
            return Some(node);
        }
        if let Some(info) = inf.class_info(c) {
            let file = db.file(c.file)?;
            let root = file.parse.syntax_node();
            for base in &info.base_exprs {
                let Some(expr) = expr_at_range(&root, *base) else {
                    continue;
                };
                if let Type::Class(bc, _) = inf.type_of_expr(&file, &expr) {
                    if let Some(child) = build(db, inf, &bc, depth + 1) {
                        node.children.push(child);
                    }
                }
            }
        }
        Some(node)
    }
    build(db, &inf, &class, 0)
}

/// Resolved edges and override declarations for one captured project catalogue.
/// Weak source guards avoid retaining evicted parse trees through this index.
#[derive(Clone)]
pub(crate) struct HierarchyIndex {
    generation: u64,
    sources: Vec<std::sync::Weak<FileInfo>>,
    subclasses: rustc_hash::FxHashMap<ClassRef, Vec<ClassRef>>,
    declarations: rustc_hash::FxHashMap<ClassRef, rustc_hash::FxHashSet<String>>,
}

impl HierarchyIndex {
    fn matches(&self, db: &Analysis, files: &[Arc<FileInfo>]) -> bool {
        self.generation == db.source_generation()
            && self.sources.len() == files.len()
            && self.sources.iter().zip(files).all(|(cached, current)| {
                cached
                    .upgrade()
                    .is_some_and(|cached| Arc::ptr_eq(&cached, current))
            })
    }
}

fn hierarchy_index(db: &Analysis, files: &[Arc<FileInfo>]) -> Arc<HierarchyIndex> {
    if let Some(index) = db
        .hierarchy_index
        .read()
        .as_ref()
        .filter(|index| index.matches(db, files))
        .cloned()
    {
        return index;
    }
    let generation = db.source_generation();
    let inf = Inferer::new(db);
    let mut index = HierarchyIndex {
        generation,
        sources: files.iter().map(Arc::downgrade).collect(),
        subclasses: Default::default(),
        declarations: Default::default(),
    };
    for file in files {
        let root = file.parse.syntax_node();
        for candidate in file.class_declarations() {
            let Some(info) = inf.class_info(candidate) else {
                continue;
            };
            index.declarations.insert(
                candidate.clone(),
                info.members
                    .iter()
                    .filter(|(_, member)| {
                        matches!(
                            member.kind,
                            crate::classes::MemberKind::Method
                                | crate::classes::MemberKind::StaticMethod
                                | crate::classes::MemberKind::ClassMethod
                                | crate::classes::MemberKind::Property
                        )
                    })
                    .map(|(name, _)| name.to_string())
                    .collect(),
            );
            for base in &info.base_exprs {
                let Some(expression) = expr_at_range(&root, *base) else {
                    continue;
                };
                if let Type::Class(parent, _) = inf.type_of_expr(file, &expression) {
                    if parent != *candidate {
                        let children = index.subclasses.entry(parent).or_default();
                        if !children.contains(candidate) {
                            children.push(candidate.clone());
                        }
                    }
                }
            }
        }
    }
    // Source or import-resolution changes during construction cannot publish a
    // reusable stale graph. The current query still uses its captured sources.
    let index = Arc::new(index);
    if generation == db.source_generation() {
        *db.hierarchy_index.write() = Some(index.clone());
    }
    index
}

/// Direct subclasses, from source-version guarded resolved project edges.
pub fn direct_subclasses(
    db: &Analysis,
    class: &ClassRef,
    files: &[Arc<FileInfo>],
) -> Vec<ClassRef> {
    hierarchy_index(db, files)
        .subclasses
        .get(class)
        .cloned()
        .unwrap_or_default()
}

/// Subtypes tree rooted at the class at `offset`.
pub fn subtypes(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
    project_files: &[PathBuf],
) -> Option<HierarchyNode> {
    let offset = crate::clamp_offset(file, offset);
    let class = class_at(db, file, offset)?;
    let files = load_files(db, project_files);
    fn build(
        db: &Analysis,
        c: &ClassRef,
        files: &[Arc<FileInfo>],
        depth: usize,
    ) -> Option<HierarchyNode> {
        let mut node = node_for_class(db, c, String::new())?;
        if depth > 12 {
            return Some(node);
        }
        for sub in direct_subclasses(db, c, files) {
            if let Some(child) = build(db, &sub, files, depth + 1) {
                node.children.push(child);
            }
        }
        Some(node)
    }
    build(db, &class, &files, 0)
}

fn load_files(db: &Analysis, project_files: &[PathBuf]) -> Vec<Arc<FileInfo>> {
    let mut files: Vec<Arc<FileInfo>> = Vec::new();
    for p in project_files {
        if db.file_for_path(p).is_none() {
            if let Ok(text) = std::fs::read_to_string(p) {
                db.set_file_text(p, &text);
            }
        }
        if let Some(f) = db.file_for_path(p) {
            files.push(f);
        }
    }
    for f in db.open_files() {
        if !files.iter().any(|x| x.id == f.id) && !f.path.starts_with("<typeshed>") {
            files.push(f);
        }
    }
    files
}

/// The method definition enclosing `offset`: (class, method name, name range).
fn method_at(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Option<(ClassRef, String)> {
    let root = file.parse.syntax_node();
    let tok = root
        .token_at_offset(offset)
        .left_biased()
        .or_else(|| root.token_at_offset(offset).right_biased())?;
    let func = tok
        .parent_ancestors()
        .find(|n| n.kind() == SyntaxKind::FUNC_DEF)?;
    let name = ast::FuncDef::cast(func.clone())?.name_text();
    let class = func
        .ancestors()
        .skip(1)
        .find(|n| matches!(n.kind(), SyntaxKind::CLASS_DEF | SyntaxKind::FUNC_DEF))?;
    if class.kind() != SyntaxKind::CLASS_DEF {
        return None;
    }
    let cname = ast::ClassDef::cast(class.clone())?.name_text();
    let _ = db;
    Some((
        ClassRef {
            file: file.id,
            range: class.text_range(),
            name: cname.into(),
        },
        name,
    ))
}

/// Resolve a method reference before considering the enclosing declaration.
/// A local variable inside a method must not silently navigate as that method.
fn referenced_method(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
) -> Option<(ClassRef, String)> {
    let token = features::ident_at(file, offset)?;
    let parent = token.parent()?;
    if parent.kind() == SyntaxKind::FUNC_DEF {
        return method_at(db, file, offset);
    }
    if !matches!(
        parent.kind(),
        SyntaxKind::NAME_EXPR | SyntaxKind::ATTRIBUTE_EXPR
    ) {
        return None;
    }
    let mut methods = Vec::new();
    for location in features::definition_at(db, file, offset) {
        let Some(target) = db.file_for_path(&location.path) else {
            continue;
        };
        let Some(method) = method_at(db, &target, location.range.start()) else {
            continue;
        };
        // A same-spelled local or parameter inside this method is not its
        // declaration. Require the physical FuncDef's actual name token.
        let physical_name = features::ident_at(&target, location.range.start())
            .filter(|name| name.text_range() == location.range)
            .and_then(|name| {
                let function = name.parent().and_then(ast::FuncDef::cast)?;
                function
                    .name()
                    .filter(|declaration| declaration.text_range() == name.text_range())
            });
        if physical_name.is_some() && !methods.contains(&method) {
            methods.push(method);
        }
    }
    if methods.len() == 1 {
        methods.pop()
    } else {
        None
    }
}

fn member_location(db: &Analysis, class: &ClassRef, name: &str) -> Option<Location> {
    let inf = Inferer::new(db);
    let info = inf.class_info(class)?;
    let m = info.members.get(name)?;
    if !matches!(
        m.kind,
        crate::classes::MemberKind::Method
            | crate::classes::MemberKind::StaticMethod
            | crate::classes::MemberKind::ClassMethod
            | crate::classes::MemberKind::Property
    ) {
        return None;
    }
    let f = db.file(m.file)?;
    Some(Location {
        path: f.path.clone(),
        range: m.range,
        is_stub: f.is_stub,
    })
}

/// Ctrl+U: the same-named methods in base classes (nearest first).
pub fn super_methods(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Vec<Location> {
    let offset = crate::clamp_offset(file, offset);
    let Some((class, name)) =
        referenced_method(db, file, offset).or_else(|| method_at(db, file, offset))
    else {
        return Vec::new();
    };
    let inf = Inferer::new(db);
    let mro = inf.mro(&class);
    let mut out = Vec::new();
    for base in mro.iter().skip(1) {
        if let Some(loc) = member_location(db, base, &name) {
            out.push(loc);
        }
    }
    out
}

/// Ctrl+Alt+B: subclasses (for a class) or overriding methods (for a method).
pub fn implementations(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
    project_files: &[PathBuf],
) -> Vec<Location> {
    let offset = crate::clamp_offset(file, offset);
    let files = load_files(db, project_files);
    let graph = hierarchy_index(db, &files);
    let declarations = &graph.declarations;
    if let Some((class, name)) = referenced_method(db, file, offset) {
        let mut out = Vec::new();
        let mut stack = vec![class];
        let mut visited = rustc_hash::FxHashSet::default();
        while let Some(c) = stack.pop() {
            if !visited.insert(c.clone()) {
                continue;
            }
            if visited.len() > 500 {
                break;
            }
            for sub in direct_subclasses(db, &c, &files) {
                if declarations
                    .get(&sub)
                    .is_some_and(|members| members.contains(&name))
                {
                    if let Some(loc) = member_location(db, &sub, &name) {
                        if !out.contains(&loc) {
                            out.push(loc);
                        }
                    }
                }
                stack.push(sub);
            }
        }
        return out;
    }
    let Some(class) = class_at(db, file, offset) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![class];
    let mut visited = rustc_hash::FxHashSet::default();
    while let Some(c) = stack.pop() {
        if !visited.insert(c.clone()) {
            continue;
        }
        for sub in direct_subclasses(db, &c, &files) {
            if let Some(f) = db.file(sub.file) {
                let loc = Location {
                    path: f.path.clone(),
                    range: class_name_range(&f, &sub),
                    is_stub: f.is_stub,
                };
                if !out.contains(&loc) {
                    out.push(loc);
                }
            }
            stack.push(sub);
        }
    }
    out
}

/// Method hierarchy: the method at `offset` with its overriding methods in subclasses.
pub fn method_hierarchy(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
    project_files: &[PathBuf],
) -> Option<HierarchyNode> {
    let offset = crate::clamp_offset(file, offset);
    let (class, name) =
        referenced_method(db, file, offset).or_else(|| method_at(db, file, offset))?;
    let files = load_files(db, project_files);
    fn build(
        db: &Analysis,
        c: &ClassRef,
        name: &str,
        files: &[Arc<FileInfo>],
        depth: usize,
    ) -> Option<HierarchyNode> {
        let f = db.file(c.file)?;
        let loc = member_location(db, c, name);
        let (range, detail) = match loc.filter(|l| l.path == f.path) {
            Some(l) => (l.range, format!("{}.{}", c.name, name)),
            None => (
                class_name_range(&f, c),
                format!("{} (inherits {})", c.name, name),
            ),
        };
        let mut node = HierarchyNode {
            name: c.name.to_string(),
            path: f.path.clone(),
            range,
            detail,
            children: Vec::new(),
        };
        if depth > 12 {
            return Some(node);
        }
        for sub in direct_subclasses(db, c, files) {
            if let Some(child) = build(db, &sub, name, files, depth + 1) {
                node.children.push(child);
            }
        }
        Some(node)
    }
    build(db, &class, &name, &files, 0)
}

fn enclosing_function_name(file: &FileInfo, range: TextRange) -> String {
    let root = file.parse.syntax_node();
    let Some(tok) = root.token_at_offset(range.start()).right_biased() else {
        return "<module>".into();
    };
    let mut parts = Vec::new();
    for n in tok.parent_ancestors() {
        match n.kind() {
            SyntaxKind::FUNC_DEF => parts.push(
                ast::FuncDef::cast(n.clone())
                    .map(|f| f.name_text())
                    .unwrap_or_default(),
            ),
            SyntaxKind::CLASS_DEF => parts.push(
                ast::ClassDef::cast(n.clone())
                    .map(|c| c.name_text())
                    .unwrap_or_default(),
            ),
            _ => {}
        }
    }
    if parts.is_empty() {
        "<module>".into()
    } else {
        parts.reverse();
        parts.join(".")
    }
}

/// Classify a non-definition usage in one file as an incoming call.
pub fn caller_in_file(f: &FileInfo, u: &usages::Usage) -> Option<HierarchyNode> {
    if u.is_definition {
        return None;
    }
    let root = f.parse.syntax_node();
    let tok = root.token_at_offset(u.range.start()).right_biased()?;
    let is_call = tok.parent_ancestors().take(3).any(|n| {
        n.kind() == SyntaxKind::CALL_EXPR
            && ast::CallExpr::cast(n.clone())
                .and_then(|c| c.callee())
                .is_some_and(|c| c.syntax().text_range().contains_range(u.range))
    });
    if !is_call {
        return None;
    }
    let caller = enclosing_function_name(f, u.range);
    let range = tok
        .parent_ancestors()
        .find_map(ast::FuncDef::cast)
        .and_then(|function| function.name())
        .map(|name| name.text_range())
        .unwrap_or(u.range);
    let detail = format!(
        "{}:{}  {}",
        u.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        u.line + 1,
        u.line_text.trim()
    );
    Some(HierarchyNode {
        name: caller,
        path: u.path.clone(),
        range,
        detail,
        children: Vec::new(),
    })
}

/// Callees of the function at `offset`: resolved call targets inside its body.
/// Physical callable at a declaration, reference, or inside its body.
/// Resolution of a reference precedes falling back to its containing function.
pub fn callable_root(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
) -> Option<HierarchyNode> {
    let offset = crate::clamp_offset(file, offset);
    let mut target = None;
    for location in features::definition_at(db, file, offset) {
        let Some(owner) = db.file_for_path(&location.path) else {
            continue;
        };
        let root = owner.parse.syntax_node();
        let Some(token) = root.token_at_offset(location.range.start()).right_biased() else {
            continue;
        };
        let Some(function) = token.parent().and_then(ast::FuncDef::cast) else {
            continue;
        };
        let Some(name) = function.name() else {
            continue;
        };
        if name.text_range() != location.range {
            continue;
        }
        target = Some(HierarchyNode {
            name: function.name_text().to_string(),
            path: owner.path.clone(),
            range: name.text_range(),
            detail: String::new(),
            children: Vec::new(),
        });
    }
    if target.is_some() {
        return target;
    }
    let root = file.parse.syntax_node();
    let token = root
        .token_at_offset(offset)
        .left_biased()
        .or_else(|| root.token_at_offset(offset).right_biased())?;
    let function = token.parent_ancestors().find_map(ast::FuncDef::cast)?;
    Some(HierarchyNode {
        name: function.name_text().to_string(),
        path: file.path.clone(),
        range: function.name()?.text_range(),
        detail: String::new(),
        children: Vec::new(),
    })
}

pub fn callees(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Vec<HierarchyNode> {
    let Some(target) = callable_root(db, file, offset) else {
        return Vec::new();
    };
    let Some(file) = db.file_for_path(&target.path) else {
        return Vec::new();
    };
    let root = file.parse.syntax_node();
    let Some(func) = root
        .token_at_offset(target.range.start())
        .right_biased()
        .and_then(|token| token.parent())
        .filter(|node| node.kind() == SyntaxKind::FUNC_DEF)
    else {
        return Vec::new();
    };
    let Some(body) = ast::FuncDef::cast(func.clone()).and_then(|function| function.body()) else {
        return Vec::new();
    };
    let mut out: Vec<HierarchyNode> = Vec::new();
    for call in body
        .syntax()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::CALL_EXPR)
        .filter(|node| {
            node.ancestors()
                .skip(1)
                .find(|parent| {
                    matches!(
                        parent.kind(),
                        SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF | SyntaxKind::LAMBDA_EXPR
                    )
                })
                .as_ref()
                == Some(&func)
        })
    {
        let Some(c) = ast::CallExpr::cast(call.clone()) else {
            continue;
        };
        let Some(callee) = c.callee() else { continue };
        let name_range = match &callee {
            ast::Expr::Name(n) => n.syntax().text_range(),
            ast::Expr::Attribute(a) => a
                .syntax()
                .last_token()
                .map(|t| t.text_range())
                .unwrap_or(a.syntax().text_range()),
            _ => continue,
        };
        let name =
            file.text[usize::from(name_range.start())..usize::from(name_range.end())].to_string();
        let locs = features::definition_at(db, &file, name_range.start());
        let Some(loc) = locs.first() else { continue };
        if out
            .iter()
            .any(|n| n.path == loc.path && n.range == loc.range)
        {
            continue;
        }
        let detail = loc
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(HierarchyNode {
            name,
            path: loc.path.clone(),
            range: loc.range,
            detail,
            children: Vec::new(),
        });
    }
    out
}

#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn resolved_subclass_index_retires_edges_after_source_edits() {
        let db = Analysis::for_project(std::path::Path::new("/hierarchy-index"));
        let base = db.set_file_text(
            std::path::Path::new("/hierarchy-index/base.py"),
            "class Base: pass\n",
        );
        let child = db.set_file_text(
            std::path::Path::new("/hierarchy-index/child.py"),
            "from base import Base as Parent\nclass Child(Parent): pass\n",
        );
        let base_file = db.file(base).unwrap();
        let class = base_file.class_declarations()[0].clone();
        let files = vec![base_file.clone(), db.file(child).unwrap()];
        assert_eq!(
            direct_subclasses(&db, &class, &files)
                .iter()
                .map(|class| class.name.as_str())
                .collect::<Vec<_>>(),
            ["Child"]
        );
        db.set_file_text(
            std::path::Path::new("/hierarchy-index/child.py"),
            "class Child: pass\n",
        );
        let files = vec![base_file, db.file(child).unwrap()];
        assert!(direct_subclasses(&db, &class, &files).is_empty());
    }
}
