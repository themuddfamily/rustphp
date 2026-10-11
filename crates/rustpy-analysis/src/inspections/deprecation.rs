//! `PyDeprecation` (roadmap §2.5): uses of functions, methods, classes and
//! overloads marked `@deprecated` — PEP 702 (`warnings.deprecated`,
//! `typing_extensions.deprecated`), which is also how typeshed marks
//! deprecated stdlib APIs such as `datetime.utcnow()` or the keyword form of
//! `typing.NamedTuple`. A call is checked against the overload it selects;
//! an uncalled or imported overloaded function is deprecated only when
//! every overload is. Stdlib modules resolve to the typeshed stubs, whose
//! version and platform branches are evaluated for the target interpreter,
//! so a deprecation applies only where its branch is live.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use once_cell::sync::Lazy;
use rustpy_core::{FileId, Severity, TextRange};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::{SyntaxKind, SyntaxNode};
use smol_str::SmolStr;

use super::Sink;
use rustpy_semantic::db::{Analysis, FileInfo};
use rustpy_semantic::deprecation::{deprecated_names, deprecation_message};
use rustpy_semantic::infer::{Definition, Inferer};
use rustpy_semantic::scope::BindingKind;
use rustpy_semantic::types::{Signature, Type};

const CODE: &str = "PyDeprecation";

pub(super) fn run(db: &Analysis, file: &Arc<FileInfo>, sink: &mut Sink) {
    // Only names some `@deprecated` definition carries are resolved (type
    // inference for every name and attribute would double inspection time).
    let candidates = Candidates::new(db, file);
    let mut check = Checker {
        db,
        inf: Inferer::new(db),
        file,
        cache: HashMap::new(),
    };
    let root = file.parse.syntax_node();
    for node in root.descendants() {
        match node.kind() {
            SyntaxKind::NAME_EXPR | SyntaxKind::ATTRIBUTE_EXPR => {
                let Some(expr) = ast::Expr::cast(node.clone()) else {
                    continue;
                };
                let Some((range, name)) = name_of(&expr) else {
                    continue;
                };
                if !candidates.contains(&name) || is_store(&node) {
                    continue;
                }
                if let Some(message) = check.expr(&expr) {
                    sink.push(
                        range,
                        Severity::WeakWarning,
                        CODE,
                        describe(&name, &message),
                        Vec::new(),
                    );
                }
            }
            SyntaxKind::IMPORT_FROM_STMT => {
                let Some(imp) = ast::ImportFromStmt::cast(node.clone()) else {
                    continue;
                };
                let Some(module) = db.module_relative(
                    file,
                    imp.level(),
                    &imp.module().map(|m| m.path()).unwrap_or_default(),
                ) else {
                    continue;
                };
                for alias in imp.aliases() {
                    let Some(tok) = alias.name_token() else {
                        continue;
                    };
                    if !candidates.contains(tok.text()) {
                        continue;
                    }
                    let Some(def) = check.inf.resolve_in_module(&module, tok.text(), 0) else {
                        continue;
                    };
                    let def = check.inf.follow_imports(def);
                    if let Some(message) = check.imported(&def) {
                        sink.push(
                            tok.text_range(),
                            Severity::WeakWarning,
                            CODE,
                            describe(tok.text(), &message),
                            Vec::new(),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// Names of definitions marked `@deprecated` in the bundled stubs (a
/// deprecated `__init__`/`__new__` overload marks its class's name).
static STUB_NAMES: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    let mut out = HashSet::new();
    for (_, text) in rustpy_semantic::typeshed::TYPESHED_STDLIB {
        if text.contains("deprecated") {
            scan_stub(text, &mut out);
        }
    }
    out
});

/// Line-based scan of a stub for `@deprecated` definitions. It may name a
/// few extra classes (a superset is all the prefilter needs).
fn scan_stub<'t>(text: &'t str, out: &mut HashSet<&'t str>) {
    let mut classes: Vec<(usize, &'t str)> = Vec::new();
    let mut pending = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(decorator) = trimmed.strip_prefix('@') {
            let name = decorator
                .split(|c: char| c == '(' || c.is_whitespace())
                .next()
                .unwrap_or("");
            pending |= name == "deprecated" || name.ends_with(".deprecated");
            continue;
        }
        let rest = trimmed.strip_prefix("async ").unwrap_or(trimmed);
        let (is_class, rest) = match (rest.strip_prefix("class "), rest.strip_prefix("def ")) {
            (Some(r), _) => (true, r),
            (_, Some(r)) => (false, r),
            _ => continue,
        };
        let name = rest
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or("");
        while classes.last().is_some_and(|(i, _)| *i >= indent) {
            classes.pop();
        }
        if pending && !name.is_empty() {
            out.insert(name);
            if matches!(name, "__init__" | "__new__") {
                if let Some((_, class)) = classes.last() {
                    out.insert(class);
                }
            }
        }
        pending = false;
        if is_class {
            classes.push((indent, name));
        }
    }
}

/// Names worth resolving: the stubs' deprecated names plus those of
/// `@deprecated` definitions in every other file the analysis holds (the
/// inspected file's imports are loaded first). Each file version's names
/// are collected once and kept with it.
struct Candidates {
    local: HashSet<SmolStr>,
}

impl Candidates {
    fn new(db: &Analysis, file: &Arc<FileInfo>) -> Self {
        for node in file.parse.syntax_node().descendants() {
            if let Some(imp) = ast::ImportStmt::cast(node.clone()) {
                for alias in imp.aliases() {
                    let _ = db.module(&alias.name());
                }
            } else if let Some(imp) = ast::ImportFromStmt::cast(node) {
                let module = imp.module().map(|m| m.path()).unwrap_or_default();
                if let Some(m) = db.module_relative(file, imp.level(), &module) {
                    // `from pkg import submodule`
                    if let Some(name) = &m.module_name {
                        for alias in imp.aliases() {
                            let _ = db.module(&format!("{name}.{}", alias.name()));
                        }
                    }
                }
            }
        }
        let mut local = HashSet::new();
        for f in db.all_files() {
            if !f.path.starts_with("<typeshed>") {
                local.extend(deprecated_names(&f).iter().cloned());
            }
        }
        Candidates { local }
    }

    fn contains(&self, name: &str) -> bool {
        STUB_NAMES.contains(name) || self.local.contains(name)
    }
}

/// `'utcnow' is deprecated: Use timezone-aware objects …`
fn describe(name: &str, message: &str) -> String {
    if message.is_empty() {
        format!("'{name}' is deprecated")
    } else {
        format!("'{name}' is deprecated: {message}")
    }
}

/// The reported range and name: a name, or the attribute name of `a.b`.
fn name_of(expr: &ast::Expr) -> Option<(TextRange, String)> {
    match expr {
        ast::Expr::Name(n) => Some((n.syntax().text_range(), n.name_text())),
        ast::Expr::Attribute(a) => a.attr().map(|t| (t.text_range(), t.text().to_string())),
        _ => None,
    }
}

/// Assignment and `del` targets are not uses.
fn is_store(node: &SyntaxNode) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        SyntaxKind::ASSIGN_STMT | SyntaxKind::ANN_ASSIGN_STMT | SyntaxKind::AUG_ASSIGN_STMT => {
            // Targets precede the `=`; the value follows it.
            let eq = parent
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .find(|t| {
                    matches!(t.kind(), SyntaxKind::EQ | SyntaxKind::COLON)
                        || t.kind().is_augmented_assign_op()
                });
            eq.is_none_or(|eq| node.text_range().end() <= eq.text_range().start())
        }
        SyntaxKind::DEL_STMT => true,
        _ => false,
    }
}

struct Checker<'a> {
    db: &'a Analysis,
    inf: Inferer<'a>,
    file: &'a Arc<FileInfo>,
    /// Deprecation message per definition node (`None`: not deprecated).
    cache: HashMap<(FileId, TextRange), Option<String>>,
}

impl Checker<'_> {
    /// The deprecation message for what `expr` refers to (for a callee, the
    /// overload or constructor the call selects).
    fn expr(&mut self, expr: &ast::Expr) -> Option<String> {
        self.expr_by_type(expr)
    }

    fn expr_by_type(&mut self, expr: &ast::Expr) -> Option<String> {
        let ty = self.inf.type_of_expr(self.file, expr);
        let call = expr
            .syntax()
            .parent()
            .and_then(ast::CallExpr::cast)
            .filter(|c| {
                c.callee()
                    .is_some_and(|callee| callee.syntax() == expr.syntax())
            });
        match &ty {
            Type::Class(c, _) => {
                if let Some(m) = self.node(c.file, c.range) {
                    return Some(m);
                }
            }
            Type::Function(s) | Type::BoundMethod(s, _) | Type::Callable(s) => {
                return self.signature(s)
            }
            // Uncalled: deprecated only when every overload is.
            Type::Overloaded(sigs) if call.is_none() => {
                let messages: Vec<Option<String>> =
                    sigs.iter().map(|s| self.signature(s)).collect();
                return messages
                    .iter()
                    .all(Option::is_some)
                    .then(|| messages.into_iter().flatten().next())
                    .flatten();
            }
            _ => {}
        }
        if let Some(call) = call {
            let sigs = rustpy_semantic::call_help::signatures_of(&self.inf, &ty);
            if sigs.len() > 1 {
                let (pos, kw) = self.inf.call_args(self.file, &call);
                let selected =
                    rustpy_semantic::call_help::select_for_call(&self.inf, &sigs, &pos, &kw)?;
                return self.signature(&selected);
            }
            if let Some(sig) = sigs.first() {
                if let Some(m) = self.signature(sig) {
                    return Some(m);
                }
            }
        }
        // Decorators that hide the function type (`@functools.cache`): the definition itself.
        if let ast::Expr::Name(n) = expr {
            if !matches!(
                ty,
                Type::Function(_) | Type::Class(..) | Type::Overloaded(_) | Type::BoundMethod(..)
            ) {
                let scope = self.file.scopes.scope_at(n.syntax().text_range().start());
                let def = self.inf.follow_imports(self.inf.resolve_name(
                    self.file,
                    scope,
                    &n.name_text(),
                )?);
                return self.definition(&def.file, def.binding().range, &def.binding().kind);
            }
        }
        None
    }

    fn signature(&mut self, sig: &Signature) -> Option<String> {
        let def = sig.def.as_ref()?;
        self.node(def.file, def.range)
    }

    /// What `from m import name` imports: a deprecated class or function; an
    /// overloaded function only when every overload is (the import resolves
    /// to the last overload, while calls are checked against the one they select).
    fn imported(&mut self, def: &Definition) -> Option<String> {
        let b = def.binding();
        if matches!(b.kind, BindingKind::Function) {
            let root = def.file.parse.syntax_node();
            let overloads: Vec<TextRange> = def
                .file
                .scopes
                .bindings_in(b.scope, &b.name)
                .iter()
                .map(|id| def.file.scopes.binding(*id))
                .filter(|x| matches!(x.kind, BindingKind::Function))
                .filter_map(|x| {
                    rustpy_semantic::edit_helpers::node_with_range(&root, x.node_range)
                        .and_then(ast::FuncDef::cast)
                })
                .filter(|f| {
                    f.has_decorator("overload")
                        || f.has_decorator("typing.overload")
                        || f.has_decorator("typing_extensions.overload")
                })
                .map(|f| f.syntax().text_range())
                .collect();
            if overloads.len() > 1 {
                let messages: Vec<Option<String>> = overloads
                    .iter()
                    .map(|r| self.node(def.file.id, *r))
                    .collect();
                return messages
                    .iter()
                    .all(Option::is_some)
                    .then(|| messages.into_iter().flatten().next())
                    .flatten();
            }
        }
        self.definition(&def.file, b.range, &b.kind)
    }

    /// A `def`/`class` binding's deprecation, located by its name range.
    fn definition(
        &mut self,
        file: &Arc<FileInfo>,
        name_range: TextRange,
        kind: &BindingKind,
    ) -> Option<String> {
        if !matches!(kind, BindingKind::Function | BindingKind::Class) {
            return None;
        }
        let tok = file
            .parse
            .syntax_node()
            .covering_element(name_range)
            .into_token()?;
        let def = tok
            .parent()
            .filter(|p| matches!(p.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF))?;
        self.node(file.id, def.text_range())
    }

    /// The deprecation message of the `def`/`class` node at `range` in `file`.
    fn node(&mut self, file: FileId, range: TextRange) -> Option<String> {
        if let Some(cached) = self.cache.get(&(file, range)) {
            return cached.clone();
        }
        let found = self.db.file(file).and_then(|f| {
            let root = f.parse.syntax_node();
            let start = match root.covering_element(range) {
                rustpy_syntax::rowan::NodeOrToken::Node(n) => n,
                rustpy_syntax::rowan::NodeOrToken::Token(t) => t.parent()?,
            };
            let def = start.ancestors().find(|n| {
                matches!(n.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF)
                    && n.text_range() == range
            })?;
            deprecation_message(&def)
        });
        self.cache.insert((file, range), found.clone());
        found
    }
}

#[cfg(test)]
mod tests {
    use rustpy_semantic::deprecation::deprecated_names;
    use std::path::{Path, PathBuf};

    use super::super::{inspect, InspectionOptions};
    use rustpy_semantic::db::Analysis;

    fn deprecations(src: &str) -> Vec<(String, String)> {
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let f = db.file(id).unwrap();
        inspect(&db, &f, &InspectionOptions::default())
            .into_iter()
            .filter(|p| p.diagnostic.code == "PyDeprecation")
            .map(|p| (src[p.diagnostic.range].to_string(), p.diagnostic.message))
            .collect()
    }

    #[test]
    fn stub_scan_finds_deprecated_names() {
        let mut names = std::collections::HashSet::new();
        super::scan_stub("class A:\n    @overload\n    def __init__(self) -> None: ...\n    @overload\n    @deprecated(\n        \"no\"\n    )\n    def __init__(self, x: int) -> None: ...\n    @classmethod\n    @typing_extensions.deprecated(\"x\")\n    def old(cls) -> None: ...\n    def new(self) -> None: ...\n@deprecated(\"y\")\nclass B: ...\ndef c(): ...\n", &mut names);
        let mut names: Vec<&str> = names.into_iter().collect();
        names.sort();
        assert_eq!(names, vec!["A", "B", "__init__", "old"]);
        // The bundled typeshed's markers.
        for name in ["utcnow", "NamedTuple", "no_type_check_decorator"] {
            assert!(super::STUB_NAMES.contains(name), "{name}");
        }
        assert!(!super::STUB_NAMES.contains("now"));
    }

    #[test]
    fn pep702_functions_and_classes() {
        let src = "from typing_extensions import deprecated\n\n\n@deprecated(\"Use g() instead\")\ndef f():\n    pass\n\n\n@deprecated(\"Old \" \"class\")\nclass Old:\n    pass\n\n\ndef g():\n    pass\n\n\nf()\ng()\nx = Old()\nisinstance(x, Old)\nh = f\n";
        let d = deprecations(src);
        assert_eq!(
            d,
            vec![
                (
                    "f".to_string(),
                    "'f' is deprecated: Use g() instead".to_string()
                ),
                (
                    "Old".to_string(),
                    "'Old' is deprecated: Old class".to_string()
                ),
                (
                    "Old".to_string(),
                    "'Old' is deprecated: Old class".to_string()
                ),
                (
                    "f".to_string(),
                    "'f' is deprecated: Use g() instead".to_string()
                )
            ]
        );
    }

    #[test]
    fn methods_and_typeshed_markers() {
        let src = "import datetime\nfrom datetime import datetime as dt\n\nnow = datetime.datetime.utcnow()\nlater = dt.utcnow()\nfine = dt.now()\n";
        let d = deprecations(src);
        assert_eq!(d.len(), 2, "{d:?}");
        assert!(
            d.iter().all(|(t, m)| t == "utcnow"
                && m.starts_with("'utcnow' is deprecated: Use timezone-aware objects")),
            "{d:?}"
        );
        let src = "class Api:\n    from warnings import deprecated\n\n    @deprecated(\"use run()\")\n    def start(self):\n        pass\n\n    def run(self):\n        self.start()\n";
        let d = deprecations(src);
        assert_eq!(
            d,
            vec![(
                "start".to_string(),
                "'start' is deprecated: use run()".to_string()
            )]
        );
    }

    #[test]
    fn calls_check_the_selected_overload() {
        let src = "from typing import overload\nfrom typing_extensions import deprecated\n\n\n@overload\n@deprecated(\"int support is deprecated\")\ndef conv(x: int) -> str: ...\n@overload\ndef conv(x: str) -> str: ...\ndef conv(x):\n    return str(x)\n\n\nconv(1)\nconv('a')\nc = conv\n";
        let d = deprecations(src);
        assert_eq!(
            d,
            vec![(
                "conv".to_string(),
                "'conv' is deprecated: int support is deprecated".to_string()
            )]
        );
        // The keyword form of typing.NamedTuple (typeshed marks that constructor overload).
        let src = "from typing import NamedTuple\n\nP = NamedTuple('P', x=int)\nQ = NamedTuple('Q', [('x', int)])\n";
        let d = deprecations(src);
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].1.contains("keyword arguments is deprecated"), "{d:?}");
    }

    #[test]
    fn interpreter_stdlib_sources_give_way_to_the_stub_markers() {
        // With an interpreter, the stdlib directory is on the search path, but
        // its modules resolve to the typeshed stubs, which carry `@deprecated`.
        let dir = std::env::temp_dir().join(format!("rustpy_dep_{}", std::process::id()));
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        // Python 3.12's layout: `datetime` re-exports `_pydatetime`'s classes.
        std::fs::write(lib.join("datetime.py"), "from _pydatetime import *\n").unwrap();
        std::fs::write(lib.join("_pydatetime.py"), "class datetime:\n    @classmethod\n    def utcnow(cls):\n        return cls()\n\n    @classmethod\n    def now(cls):\n        return cls()\n").unwrap();
        std::fs::write(
            lib.join("threading.py"),
            "def currentThread():\n    return None\n\n\ndef current_thread():\n    return None\n",
        )
        .unwrap();
        let db = Analysis::new(rustpy_semantic::module::ModuleResolver::new(
            vec![dir.join("proj")],
            vec![lib.clone()],
            (3, 12),
        ));
        let src = "import datetime\nfrom datetime import datetime as dt\nfrom threading import currentThread\nimport threading\n\nstamp = datetime.datetime.utcnow()\nnow = datetime.datetime.now()\nlater = dt.utcnow()\ncurrentThread()\nthreading.current_thread()\n";
        let id = db.set_file_text(&dir.join("proj/m.py"), src);
        let f = db.file(id).unwrap();
        assert!(db.module("datetime").is_some_and(|m| m.is_stub));
        let d: Vec<String> = inspect(&db, &f, &InspectionOptions::default())
            .into_iter()
            .filter(|p| p.diagnostic.code == "PyDeprecation")
            .map(|p| src[p.diagnostic.range].to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            d,
            vec!["currentThread", "utcnow", "utcnow", "currentThread"]
        );
    }

    #[test]
    fn imports_of_overloaded_functions_need_every_overload_deprecated() {
        // typeshed deprecates one overload of each of these (the last one, which
        // is what the import resolves to); using them correctly is fine.
        let src = "from contextlib import contextmanager, asynccontextmanager\nfrom logging import getLevelName\nfrom urllib.request import urlopen\nfrom shlex import split\nfrom xml.etree.ElementTree import iterparse\nfrom typing import Generator\n\n\n@contextmanager\ndef cm() -> Generator[int, None, None]:\n    yield getLevelName(10)\n\n\nparts = split('a b')\n";
        assert_eq!(deprecations(src), vec![]);
        // Every overload deprecated: the import is reported, as are uncalled uses.
        let src = "from typing import overload\nfrom typing_extensions import deprecated\n\n\n@overload\n@deprecated(\"no ints\")\ndef conv(x: int) -> str: ...\n@overload\n@deprecated(\"no strs\")\ndef conv(x: str) -> str: ...\ndef conv(x):\n    return str(x)\n";
        let db = Analysis::for_project(Path::new("/proj"));
        db.set_file_text(Path::new("/proj/lib.py"), src);
        let user = "from lib import conv\nfrom contextlib import contextmanager\n\nf = conv\n";
        let id = db.set_file_text(Path::new("/proj/m.py"), user);
        let f = db.file(id).unwrap();
        let d: Vec<(String, String)> = inspect(&db, &f, &InspectionOptions::default())
            .into_iter()
            .filter(|p| p.diagnostic.code == "PyDeprecation")
            .map(|p| (user[p.diagnostic.range].to_string(), p.diagnostic.message))
            .collect();
        assert_eq!(
            d,
            vec![
                (
                    "conv".to_string(),
                    "'conv' is deprecated: no ints".to_string()
                ),
                (
                    "conv".to_string(),
                    "'conv' is deprecated: no ints".to_string()
                )
            ]
        );
    }

    #[test]
    fn version_gated_stub_deprecations_follow_the_target_version() {
        let stub = "import sys\nfrom typing_extensions import deprecated\n\nif sys.version_info >= (3, 15):\n    @deprecated(\"Deprecated since Python 3.15\")\n    class Old: ...\n    @deprecated(\"Deprecated since Python 3.15\")\n    def old() -> None: ...\nelse:\n    class Old: ...\n    def old() -> None: ...\n";
        let user = "from mylib import Old, old\n\nOld()\nold()\n";
        let run = |version: (u32, u32)| -> usize {
            let db = Analysis::new(rustpy_semantic::module::ModuleResolver::new(
                vec![PathBuf::from("/proj")],
                Vec::new(),
                version,
            ));
            db.set_file_text(Path::new("/proj/mylib.pyi"), stub);
            let id = db.set_file_text(Path::new("/proj/m.py"), user);
            let f = db.file(id).unwrap();
            inspect(&db, &f, &InspectionOptions::default())
                .iter()
                .filter(|p| p.diagnostic.code == "PyDeprecation")
                .count()
        };
        assert_eq!(run((3, 12)), 0);
        assert_eq!(run((3, 15)), 4);
        // typeshed: `webbrowser.MacOSXOSAScript` is deprecated from 3.15 on, on macOS only.
        let user = "import webbrowser\n\nwebbrowser.MacOSXOSAScript\n";
        let run = |version: (u32, u32), platform: &str| -> Vec<String> {
            let db = Analysis::new(
                rustpy_semantic::module::ModuleResolver::new(
                    vec![PathBuf::from("/proj")],
                    Vec::new(),
                    version,
                )
                .with_platform(platform),
            );
            let id = db.set_file_text(Path::new("/proj/m.py"), user);
            let f = db.file(id).unwrap();
            inspect(&db, &f, &InspectionOptions::default())
                .into_iter()
                .filter(|p| p.diagnostic.code == "PyDeprecation")
                .map(|p| p.diagnostic.message)
                .collect()
        };
        assert!(run((3, 12), "linux").is_empty());
        assert!(run((3, 12), "darwin").is_empty());
        assert!(run((3, 15), "darwin")
            .iter()
            .any(|m| m.contains("Deprecated since Python 3.15")));
    }

    #[test]
    fn deprecated_names_are_collected_once_per_file_version() {
        let db = Analysis::for_project(Path::new("/proj"));
        let lib = "from typing_extensions import deprecated\n\n\nclass Api:\n    @deprecated(\"use run()\")\n    def __init__(self):\n        pass\n\n    @deprecated(\"x\")\n    def start(self):\n        pass\n";
        let lib_id = db.set_file_text(Path::new("/proj/lib.py"), lib);
        let id = db.set_file_text(
            Path::new("/proj/m.py"),
            "from lib import Api\n\nApi().start()\n",
        );
        let f = db.file(id).unwrap();
        let lib_file = db.file(lib_id).unwrap();
        let first = inspect(&db, &f, &InspectionOptions::default());
        // The scan's result stays with the file version and is reused.
        assert_eq!(
            Some(
                deprecated_names(&lib_file)
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
            ),
            Some(vec![
                "Api".to_string(),
                "__init__".to_string(),
                "start".to_string()
            ])
        );
        assert_eq!(inspect(&db, &f, &InspectionOptions::default()), first);
        assert_eq!(
            first
                .iter()
                .filter(|p| p.diagnostic.code == "PyDeprecation")
                .count(),
            2
        );
        // A new version starts empty.
        db.set_file_text(Path::new("/proj/lib.py"), &format!("{lib}\n"));
        assert_eq!(
            deprecated_names(&db.file(lib_id).unwrap()),
            deprecated_names(&lib_file)
        );
    }

    #[test]
    fn imports_and_suppression() {
        let src = "from typing import no_type_check_decorator\n";
        assert_eq!(deprecations(src).len(), 1, "{:?}", deprecations(src));
        let src = "from typing_extensions import deprecated\n\n\n@deprecated(\"x\")\ndef f():\n    pass\n\n\n# noinspection PyDeprecation\nf()\n";
        assert!(deprecations(src).is_empty());
        // Opt-out.
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(
            Path::new("/proj/m.py"),
            "import datetime\ndatetime.datetime.utcnow()\n",
        );
        let f = db.file(id).unwrap();
        let opts = InspectionOptions {
            deprecation: false,
            ..Default::default()
        };
        assert!(!inspect(&db, &f, &opts)
            .iter()
            .any(|p| p.diagnostic.code == "PyDeprecation"));
    }
}
