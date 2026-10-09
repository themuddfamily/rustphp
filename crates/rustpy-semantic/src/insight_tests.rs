//! Code insight regression tests: `super()` proxies, synthesized
//! constructors, decorators, typeshed precedence and version branches.

use std::path::Path;
use std::sync::Arc;

use rustpy_core::TextSize;
use rustpy_syntax::ast::{self, AstNode};

use crate::db::{Analysis, FileInfo};
use crate::features;
use crate::infer::Inferer;

fn setup(src: &str) -> (Analysis, Arc<FileInfo>) {
    let db = Analysis::for_project(Path::new("/proj"));
    let id = db.set_file_text(Path::new("/proj/m.py"), src);
    let f = db.file(id).unwrap();
    (db, f)
}

fn at(src: &str, needle: &str, extra: usize) -> TextSize {
    TextSize::new((src.find(needle).unwrap_or_else(|| panic!("needle {needle:?}")) + extra) as u32)
}

/// Type of the expression on the last line.
fn infer_last(db: &Analysis, file: &Arc<FileInfo>) -> String {
    let inf = Inferer::new(db);
    let module = ast::Module::cast(file.parse.syntax_node()).unwrap();
    let last = module.statements().last().unwrap();
    let ast::Stmt::Expr(e) = last else { panic!("last statement must be an expression") };
    inf.type_of_expr(file, &e.expr().unwrap()).to_string()
}

/// Type of the expression `needle` (its last occurrence) in `src`.
fn infer_at(src: &str, needle: &str) -> String {
    let (db, f) = setup(src);
    let inf = Inferer::new(&db);
    let start = TextSize::new(src.rfind(needle).unwrap_or_else(|| panic!("needle {needle:?}")) as u32);
    let end = start + TextSize::new(needle.len() as u32);
    let root = f.parse.syntax_node();
    let expr = root.descendants().filter_map(ast::Expr::cast).find(|e| e.syntax().text_range() == rustpy_core::TextRange::new(start, end)).unwrap_or_else(|| panic!("no expression {needle:?}"));
    inf.type_of_expr(&f, &expr).to_string()
}

fn messages(db: &Analysis, file: &Arc<FileInfo>) -> Vec<String> {
    features::diagnostics(db, file).into_iter().map(|d| d.message).collect()
}

// ---------------------------------------------------------------------------
// super()
// ---------------------------------------------------------------------------

const SUPER_SRC: &str = "class Base:
    def __init__(self, name: str, size: int = 0) -> None:
        self.name = name

    def save(self, commit: bool = True) -> int:
        return 1

    def clone(self):
        return self

    @classmethod
    def create(cls, n: int):
        return cls('x')


class Mixin:
    def mixin_only(self) -> str:
        return ''


class Child(Mixin, Base):
    def __init__(self, name: str) -> None:
        super().__init__(name, 2)

    def save(self, commit: bool = True) -> int:
        n = super().save(commit)
        super(Child, self).save()
        super().missing_method()
        return n

    def other(self):
        return super().clone()

    @classmethod
    def create(cls, n: int):
        return super().create(n)
";

#[test]
fn super_resolves_parent_members_without_false_warnings() {
    let (db, f) = setup(SUPER_SRC);
    let msgs = messages(&db, &f);
    assert!(!msgs.iter().any(|m| m.contains("'save'") || m.contains("'__init__'") || m.contains("'clone'") || m.contains("'create'")), "{msgs:?}");
    assert!(!msgs.iter().any(|m| m.contains("class 'super'")), "{msgs:?}");
    // A genuinely missing name is still reported, against the next class in the MRO.
    assert!(msgs.contains(&"Unresolved attribute reference 'missing_method' for class 'Mixin'".to_string()), "{msgs:?}");
}

#[test]
fn super_types_bind_to_the_receiver() {
    assert_eq!(infer_at(SUPER_SRC, "super().save(commit)"), "int");
    assert_eq!(infer_at(SUPER_SRC, "super(Child, self).save()"), "int");
    // Inherited `return self` follows the receiver class.
    assert_eq!(infer_at(SUPER_SRC, "super().clone()"), "Child");
    // Class methods: `super()` is bound to `cls`.
    assert_eq!(infer_at(SUPER_SRC, "super().create(n)"), "Child");
    assert_eq!(infer_at(SUPER_SRC, "super()"), "super[Child]");
}

#[test]
fn super_completion_navigation_and_parameter_info() {
    let src = SUPER_SRC.replace("        super().missing_method()\n", "        super().\n");
    let (db, f) = setup(&src);
    let items = features::complete(&db, &f, at(&src, "super().\n", 8));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"save") && labels.contains(&"clone") && labels.contains(&"mixin_only") && labels.contains(&"create"), "{labels:?}");
    // Go to declaration: the parent's method.
    let locs = features::definition_at(&db, &f, at(&src, "super().save(commit)", 8));
    assert_eq!(locs.len(), 1);
    assert_eq!(usize::from(locs[0].range.start()), src.find("save(self, commit").unwrap());
    // Parameter info shows the parent constructor without `self`.
    let h = features::signature_help(&db, &f, at(&src, "super().__init__(name", 17)).unwrap();
    assert_eq!(h.label, "__init__(name: str, size: int = 0) -> None");
    assert_eq!(h.active, Some(0));
}

#[test]
fn super_calls_are_usages_of_the_parent_method() {
    let (db, f) = setup(SUPER_SRC);
    // From the parent's definition…
    let usages = crate::usages::usages_in_file(&db, &f, at(SUPER_SRC, "save(self, commit", 0));
    let hits: Vec<usize> = usages.iter().map(|u| usize::from(u.range.start())).collect();
    assert!(hits.contains(&(SUPER_SRC.find("super().save(commit)").unwrap() + 8)), "{hits:?}");
    assert!(hits.contains(&(SUPER_SRC.find("super(Child, self).save()").unwrap() + 19)), "{hits:?}");
    // …and from the `super().save` reference itself.
    let sym = crate::usages::symbol_at(&db, &f, at(SUPER_SRC, "super().save(commit)", 9)).unwrap();
    match sym {
        crate::usages::Symbol::Member { decl: Some((_, r)), .. } => assert_eq!(usize::from(r.start()), SUPER_SRC.find("save(self, commit").unwrap()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn super_outside_methods_and_static_methods_stays_plain() {
    // Static method: no receiver to bind to.
    assert_eq!(infer_at("class A:\n    @staticmethod\n    def s():\n        return super()\n", "super()"), "super");
    // Module-level function: no enclosing class.
    assert_eq!(infer_at("def f(x):\n    return super()\n", "super()"), "super");
    // A user-defined `super` is not the builtin.
    assert_eq!(infer_at("def super():\n    return 1\n\nclass A:\n    def m(self):\n        return super()\n", "super()"), "int");
}

#[test]
fn unresolved_bases_suppress_attribute_warnings() {
    let src = "from not_installed_pkg import View\n\nclass Page(View):\n    def get(self):\n        self.render()\n        return super().get()\n\nclass Plain:\n    def get(self):\n        self.render()\n";
    let (db, f) = setup(src);
    let msgs = messages(&db, &f);
    assert_eq!(msgs.iter().filter(|m| m.contains("'render'")).count(), 1, "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("'render' for class 'Plain'")), "{msgs:?}");
    assert!(!msgs.iter().any(|m| m.contains("'get'")), "{msgs:?}");
}

#[allow(dead_code)]
fn last_type(src: &str) -> String {
    let (db, f) = setup(src);
    infer_last(&db, &f)
}
