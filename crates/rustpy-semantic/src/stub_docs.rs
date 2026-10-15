//! Documentation for definitions that come from stubs (roadmap §2.6 "Quick
//! Documentation"). Stubs carry no docstrings, so the docstring of the same
//! qualified name is taken from the interpreter: the docstrings it reported
//! (`runtime_docs`: builtins and compiled modules such as `math`, `time` or
//! `itertools`), else its Python sources (pure-Python modules such as `re`,
//! `json` or `subprocess`, and the runtime package of a PEP 561 stub package).

use rustpy_core::TextRange;
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::SyntaxKind;

use crate::db::Analysis;
use crate::types::Type;

/// Docstring for a symbol of type `ty` defined in a stub, taken from the
/// interpreter's docstrings or from the runtime source of the same module.
pub fn doc_for_type(db: &Analysis, ty: &Type) -> Option<String> {
    let (file_id, range) = definition_of(ty)?;
    let file = db.file(file_id)?;
    if !file.is_stub {
        return None;
    }
    let module = file.module_name.as_deref()?;
    let qualname = match range {
        Some(r) => qualname_at(&file.parse.syntax_node(), r)?,
        None => Vec::new(),
    };
    if let Some(doc) = db.runtime_docs().get(module, &qualname) {
        return Some(doc.to_string());
    }
    source_docstring(db, module, &qualname)
}

/// Where the function, class or module `ty` is defined: its file and the
/// range of the `def` / `class` statement (`None` for a module).
pub(crate) fn definition_of(ty: &Type) -> Option<(rustpy_core::FileId, Option<TextRange>)> {
    match ty {
        Type::Function(sig) | Type::Callable(sig) | Type::BoundMethod(sig, _) => {
            sig.def.as_ref().map(|d| (d.file, Some(d.range)))
        }
        Type::Overloaded(sigs) => sigs
            .iter()
            .find_map(|s| s.def.as_ref())
            .map(|d| (d.file, Some(d.range))),
        Type::Class(c, _) => Some((c.file, Some(c.range))),
        Type::Module(fid) => Some((*fid, None)),
        _ => None,
    }
}

/// `["Class", "method"]` for the class or function node with `range`.
pub(crate) fn qualname_at(
    root: &rustpy_syntax::SyntaxNode,
    range: TextRange,
) -> Option<Vec<String>> {
    let el = root.covering_element(range);
    let start = match el {
        rustpy_syntax::rowan::NodeOrToken::Node(n) => n,
        rustpy_syntax::rowan::NodeOrToken::Token(t) => t.parent()?,
    };
    let node = start.ancestors().find(|a| {
        a.text_range() == range && matches!(a.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF)
    })?;
    let mut parts: Vec<String> = Vec::new();
    for a in node.ancestors() {
        match a.kind() {
            SyntaxKind::FUNC_DEF => parts.push(ast::FuncDef::cast(a)?.name_text()),
            SyntaxKind::CLASS_DEF => parts.push(ast::ClassDef::cast(a)?.name_text()),
            _ => {}
        }
    }
    parts.reverse();
    Some(parts)
}

/// Definitions reachable at the top of a block: `if`/`try`/`with` bodies
/// are searched too (platform-specific definitions).
fn definitions(stmts: impl Iterator<Item = ast::Stmt>, out: &mut Vec<ast::Stmt>) {
    for s in stmts {
        match &s {
            ast::Stmt::If(i) => {
                let blocks = i
                    .body()
                    .into_iter()
                    .chain(i.elif_clauses().filter_map(|e| e.body()))
                    .chain(i.else_clause().and_then(|e| e.body()));
                for b in blocks {
                    definitions(b.statements(), out);
                }
            }
            ast::Stmt::Try(t) => {
                let blocks = t
                    .body()
                    .into_iter()
                    .chain(t.except_clauses().filter_map(|e| e.body()))
                    .chain(t.else_clause().and_then(|e| e.body()))
                    .chain(t.finally_clause().and_then(|f| f.body()));
                for b in blocks {
                    definitions(b.statements(), out);
                }
            }
            ast::Stmt::With(w) => {
                if let Some(b) = w.body() {
                    definitions(b.statements(), out);
                }
            }
            ast::Stmt::ClassDef(_) | ast::Stmt::FuncDef(_) => out.push(s),
            _ => {}
        }
    }
}

/// Parse of an interpreter source file, cached by path and modification
/// time (hover and Parameter Info ask for the same modules repeatedly).
fn parsed_source(path: &std::path::Path) -> Option<rustpy_syntax::Parse> {
    type Cache = std::collections::HashMap<
        std::path::PathBuf,
        (Option<std::time::SystemTime>, rustpy_syntax::Parse),
    >;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some((t, p)) = cache.lock().ok()?.get(path) {
        if *t == mtime {
            return Some(p.clone());
        }
    }
    let text = std::fs::read_to_string(path).ok()?;
    // Parsed on its own: the module itself keeps resolving to its stub.
    let parse = rustpy_syntax::parse(&text);
    let mut c = cache.lock().ok()?;
    if c.len() >= 128 {
        c.clear();
    }
    c.insert(path.to_path_buf(), (mtime, parse.clone()));
    Some(parse)
}

/// Whether the interpreter's Python source of `module` binds `name` at module
/// level: names typeshed leaves out (`urllib.request.proxy_bypass_environment`,
/// `socket._GLOBAL_DEFAULT_TIMEOUT`) still exist at run time.
pub fn source_defines(db: &Analysis, module: &str, name: &str) -> bool {
    let Some(path) = db.resolver.resolve_source(module) else {
        return false;
    };
    let parse = if db.is_snapshot() {
        db.file_for_path(&path).map(|file| file.parse.clone())
    } else {
        parsed_source(&path)
    };
    let Some(parse) = parse else {
        return false;
    };
    let scopes = crate::scope::build(&parse);
    !scopes.bindings_in(scopes.module_scope(), name).is_empty()
}

/// Docstring of `qualname` (empty: the module) in the Python source of
/// `module` found on the interpreter's search paths.
pub fn source_docstring(db: &Analysis, module: &str, qualname: &[String]) -> Option<String> {
    let path = db.resolver.resolve_source(module)?;
    let parse = if db.is_snapshot() {
        db.file_for_path(&path)?.parse.clone()
    } else {
        parsed_source(&path)?
    };
    let root = ast::Module::cast(parse.syntax_node())?;
    if qualname.is_empty() {
        return root.docstring().map(|d| d.value());
    }
    let mut scope: Vec<ast::Stmt> = Vec::new();
    definitions(root.statements(), &mut scope);
    let mut doc = None;
    for part in qualname {
        let found = scope.iter().find_map(|s| match s {
            ast::Stmt::ClassDef(c) if c.name_text() == *part => {
                Some((c.docstring().map(|d| d.value()), c.body()))
            }
            ast::Stmt::FuncDef(f) if f.name_text() == *part => {
                Some((f.docstring().map(|d| d.value()), None))
            }
            _ => None,
        })?;
        doc = found.0;
        scope.clear();
        if let Some(body) = found.1 {
            definitions(body.statements(), &mut scope);
        }
    }
    doc
}
