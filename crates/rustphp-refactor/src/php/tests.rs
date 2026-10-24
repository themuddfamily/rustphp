use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::{MemorySource, PhpDb};

use super::change_signature::{change_signature, signature_at, ParamSpec};
use super::extract::{
    extract_constant, extract_field, extract_method, extract_variable, FieldInit,
};
use super::inline::{inline_constant, inline_method, inline_variable};
use super::members::{pull_up, push_down};
use super::movement::move_class;
use super::rename::{rename, rename_target, RenameOptions};
use super::*;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
    roots: Vec<Psr4Root>,
    texts: BTreeMap<PathBuf, String>,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Fixture {
        let source = MemorySource::new();
        let mut texts = BTreeMap::new();
        for (path, text) in files {
            source.insert(*path, text);
            texts.insert(PathBuf::from(path), text.to_string());
        }
        Fixture {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
            roots: vec![Psr4Root {
                prefix: "App".into(),
                dir: PathBuf::from("/p/src"),
            }],
            texts,
        }
    }

    fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &self.roots,
        }
    }

    /// Offset of the `n`-th (0-based) occurrence of `needle` in `path`, plus `delta`.
    fn at(&self, path: &str, needle: &str, n: usize) -> TextSize {
        let text = &self.texts[Path::new(path)];
        let offset = text
            .match_indices(needle)
            .nth(n)
            .unwrap_or_else(|| panic!("{needle}"))
            .0;
        TextSize::from(offset as u32 + 1)
    }

    /// The texts after applying a refactoring (moves rename the keys).
    fn apply(&self, r: &PhpRefactoring) -> BTreeMap<PathBuf, String> {
        let mut out = self.texts.clone();
        for op in &r.ops {
            if let FileOp::Edit(path, edits) = op {
                let text = out.get(path).cloned().unwrap_or_default();
                out.insert(path.clone(), apply_edits(&text, edits));
            }
        }
        for op in &r.ops {
            match op {
                FileOp::Move(from, to) => {
                    let text = out.remove(from).unwrap();
                    out.insert(to.clone(), text);
                }
                FileOp::Create(path, text) => {
                    out.insert(path.clone(), text.clone());
                }
                FileOp::Delete(path) => {
                    out.remove(path);
                }
                FileOp::Edit(..) => {}
            }
        }
        for (path, text) in &out {
            let parsed = rustphp_syntax::php::parse(text);
            assert!(
                parsed.ok(),
                "{} does not parse after {}:\n{text}\n{:?}",
                path.display(),
                r.title,
                parsed.errors()
            );
        }
        out
    }
}

fn sel(text: &str, needle: &str) -> TextRange {
    let start = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    TextRange::new(
        TextSize::from(start as u32),
        TextSize::from((start + needle.len()) as u32),
    )
}

const USER: &str = "<?php\nnamespace App\\Models;\n\nclass User extends Model\n{\n    public string $name = '';\n\n    public function __construct(private int $age = 0)\n    {\n        $this->age = $age + 1;\n    }\n\n    /** @return User */\n    public function rename(string $newName): static\n    {\n        $old = $this->name;\n        $this->name = $newName;\n        return $this;\n    }\n\n    public function save(): bool\n    {\n        return true;\n    }\n}\n";
const MODEL: &str = "<?php\nnamespace App\\Models;\n\nabstract class Model\n{\n    public function save(): bool\n    {\n        return false;\n    }\n}\n";
const SERVICE: &str = "<?php\nnamespace App\\Services;\n\nuse App\\Models\\User;\n\nfunction make_user(string $name): User\n{\n    $user = new User(age: 3);\n    $user->rename(newName: $name);\n    $user->save();\n    $x = \\App\\Models\\User::class;\n    return $user;\n}\n";

fn project() -> Fixture {
    Fixture::new(&[
        ("/p/src/Models/User.php", USER),
        ("/p/src/Models/Model.php", MODEL),
        ("/p/src/Services/functions.php", SERVICE),
    ])
}

#[test]
fn rename_class_updates_imports_references_docs_and_file() {
    let f = project();
    let at = f.at("/p/src/Models/User.php", "class User", 0) + TextSize::from(6);
    let target = rename_target(&f.ws(), Path::new("/p/src/Models/User.php"), at).expect("target");
    assert_eq!((target.what, target.old_name.as_str()), ("class", "User"));
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "Member",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    let user = &out[Path::new("/p/src/Models/Member.php")];
    assert!(user.contains("class Member extends Model"), "{user}");
    assert!(user.contains("/** @return Member */"), "{user}");
    let service = &out[Path::new("/p/src/Services/functions.php")];
    assert!(service.contains("use App\\Models\\Member;"), "{service}");
    assert!(service.contains("): Member\n"), "{service}");
    assert!(service.contains("new Member(age: 3)"), "{service}");
    assert!(
        service.contains("\\App\\Models\\Member::class"),
        "{service}"
    );
    assert!(!out.contains_key(Path::new("/p/src/Models/User.php")));
}

#[test]
fn rename_method_through_the_hierarchy() {
    let f = project();
    let at = f.at("/p/src/Models/Model.php", "save", 0);
    let target = rename_target(&f.ws(), Path::new("/p/src/Models/Model.php"), at).unwrap();
    assert_eq!(target.what, "method");
    assert!(
        target.related.iter().any(|c| c == "app\\models\\user"),
        "{:?}",
        target.related
    );
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/Model.php"),
        at,
        "persist",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    assert!(out[Path::new("/p/src/Models/Model.php")].contains("function persist()"));
    assert!(out[Path::new("/p/src/Models/User.php")].contains("function persist()"));
    assert!(out[Path::new("/p/src/Services/functions.php")].contains("$user->persist();"));
    // Without the hierarchy only the base declaration changes.
    let only = rename(
        &f.ws(),
        Path::new("/p/src/Models/Model.php"),
        at,
        "persist",
        RenameOptions {
            hierarchy: false,
            ..Default::default()
        },
    )
    .unwrap();
    let out = f.apply(&only);
    assert!(out[Path::new("/p/src/Models/User.php")].contains("function save()"));
}

#[test]
fn rename_parameter_updates_named_arguments() {
    let f = project();
    let at = f.at("/p/src/Models/User.php", "$newName", 0);
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "$title",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    let user = &out[Path::new("/p/src/Models/User.php")];
    assert!(user.contains("rename(string $title)"), "{user}");
    assert!(user.contains("$this->name = $title;"), "{user}");
    assert!(out[Path::new("/p/src/Services/functions.php")].contains("rename(title: $name)"));
}

#[test]
fn rename_promoted_property_and_variable() {
    let f = project();
    let at = f.at("/p/src/Models/User.php", "$age = 0", 0);
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "years",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    let user = &out[Path::new("/p/src/Models/User.php")];
    assert!(user.contains("private int $years = 0"), "{user}");
    assert!(user.contains("$this->years = $years + 1;"), "{user}");
    assert!(out[Path::new("/p/src/Services/functions.php")].contains("new User(years: 3)"));
    // A local variable stays in its function.
    let at = f.at("/p/src/Models/User.php", "$old", 0);
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "previous",
        RenameOptions::default(),
    )
    .unwrap();
    assert_eq!(r.usages(), 1);
}

#[test]
fn rename_variable_with_closures() {
    let text = "<?php\nfunction f() {\n    $a = 1;\n    $g = function () use ($a) { return $a; };\n    $h = function () { $a = 2; return $a; };\n    return $a + fn() => $a;\n}\n";
    let f = Fixture::new(&[("/p/f.php", text)]);
    let r = rename(
        &f.ws(),
        Path::new("/p/f.php"),
        f.at("/p/f.php", "$a = 1", 0),
        "b",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    assert_eq!(
        out[Path::new("/p/f.php")],
        "<?php\nfunction f() {\n    $b = 1;\n    $g = function () use ($b) { return $b; };\n    $h = function () { $a = 2; return $a; };\n    return $b + fn() => $b;\n}\n"
    );
}

#[test]
fn rename_function_constant_and_namespace() {
    let f = Fixture::new(&[
        ("/p/src/Util/helpers.php", "<?php\nnamespace App\\Util;\n\nconst LIMIT = 10;\n\nfunction helper(int $x): int\n{\n    return $x + LIMIT;\n}\n"),
        ("/p/src/Main.php", "<?php\nnamespace App;\n\nuse function App\\Util\\helper;\nuse const App\\Util\\LIMIT;\n\necho helper(LIMIT), \\App\\Util\\helper(2);\n"),
    ]);
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Main.php"),
        f.at("/p/src/Main.php", "helper(LIMIT)", 0),
        "assist",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    assert!(out[Path::new("/p/src/Main.php")].contains("use function App\\Util\\assist;"));
    assert!(
        out[Path::new("/p/src/Main.php")].contains("echo assist(LIMIT), \\App\\Util\\assist(2);")
    );
    assert!(out[Path::new("/p/src/Util/helpers.php")].contains("function assist(int $x)"));
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Main.php"),
        f.at("/p/src/Main.php", "LIMIT)", 0),
        "MAX",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    assert!(
        out[Path::new("/p/src/Util/helpers.php")].contains("const MAX = 10;")
            && out[Path::new("/p/src/Util/helpers.php")].contains("$x + MAX")
    );
    assert!(out[Path::new("/p/src/Main.php")].contains("use const App\\Util\\MAX;"));
    // Namespace: declarations, imports and qualified names; files move.
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Util/helpers.php"),
        f.at("/p/src/Util/helpers.php", "App\\Util", 0) + TextSize::from(4),
        "App\\Support",
        RenameOptions::default(),
    )
    .unwrap();
    let out = f.apply(&r);
    let moved = &out[Path::new("/p/src/Support/helpers.php")];
    assert!(moved.contains("namespace App\\Support;"), "{moved}");
    assert!(out[Path::new("/p/src/Main.php")].contains("use function App\\Support\\helper;"));
    assert!(out[Path::new("/p/src/Main.php")].contains("\\App\\Support\\helper(2)"));
}

#[test]
fn rename_rejects_invalid_names_and_reports_conflicts() {
    let f = project();
    let at = f.at("/p/src/Models/User.php", "class User", 0) + TextSize::from(6);
    assert!(rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "1x",
        RenameOptions::default()
    )
    .is_err());
    assert!(rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "class",
        RenameOptions::default()
    )
    .is_err());
    let r = rename(
        &f.ws(),
        Path::new("/p/src/Models/User.php"),
        at,
        "Model",
        RenameOptions::default(),
    )
    .unwrap();
    assert!(
        r.warnings.iter().any(|w| w.contains("already exists")),
        "{:?}",
        r.warnings
    );
}

// ----- Extract -----------------------------------------------------------------

#[test]
fn extract_variable_replaces_all_occurrences() {
    let text = "<?php\nfunction f($a) {\n    echo $a * 2 + 1;\n    return $a * 2;\n}\n";
    let r = extract_variable(
        Path::new("/f.php"),
        text,
        sel(text, "$a * 2"),
        "double",
        true,
    )
    .unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/f.php")));
    assert_eq!(out, "<?php\nfunction f($a) {\n    $double = $a * 2;\n    echo $double + 1;\n    return $double;\n}\n");
    let loop_text = "<?php\nwhile (count($x) > 0) { f(); }\n";
    assert!(extract_variable(
        Path::new("/f.php"),
        loop_text,
        sel(loop_text, "count($x)"),
        "n",
        false
    )
    .is_err());
}

#[test]
fn extract_constant_in_class_and_global() {
    let text =
        "<?php\nclass A\n{\n    public function f()\n    {\n        return 60 * 60;\n    }\n}\n";
    let r = extract_constant(
        Path::new("/a.php"),
        text,
        sel(text, "60 * 60"),
        "HOUR",
        false,
    )
    .unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/a.php")));
    assert_eq!(out, "<?php\nclass A\n{\n    private const HOUR = 60 * 60;\n\n    public function f()\n    {\n        return self::HOUR;\n    }\n}\n");
    let global = "<?php\nnamespace N;\n\necho 'hello';\n";
    let r = extract_constant(
        Path::new("/g.php"),
        global,
        sel(global, "'hello'"),
        "GREETING",
        false,
    )
    .unwrap();
    assert_eq!(
        apply_edits(global, &r.edits_for(Path::new("/g.php"))),
        "<?php\nnamespace N;\n\nconst GREETING = 'hello';\n\necho GREETING;\n"
    );
    assert!(extract_constant(
        Path::new("/g.php"),
        "<?php\necho $x + 1;\n",
        sel("<?php\necho $x + 1;\n", "$x + 1"),
        "C",
        false
    )
    .is_err());
}

#[test]
fn extract_field_in_method_and_constructor() {
    let text = "<?php\nclass A\n{\n    public function __construct()\n    {\n    }\n\n    public function f()\n    {\n        return strtoupper('x');\n    }\n}\n";
    let r = extract_field(
        Path::new("/a.php"),
        text,
        sel(text, "strtoupper('x')"),
        "upper",
        FieldInit::Constructor,
    )
    .unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/a.php")));
    assert!(out.contains("    private $upper;\n"), "{out}");
    assert!(
        out.contains("        $this->upper = strtoupper('x');\n    }"),
        "{out}"
    );
    assert!(out.contains("return $this->upper;"), "{out}");
    let r = extract_field(
        Path::new("/a.php"),
        text,
        sel(text, "strtoupper('x')"),
        "upper",
        FieldInit::CurrentMethod,
    )
    .unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/a.php")));
    assert!(
        out.contains("        $this->upper = strtoupper('x');\n        return $this->upper;"),
        "{out}"
    );
}

#[test]
fn extract_method_with_inputs_and_outputs() {
    let text = "<?php\nclass A\n{\n    public function f($a)\n    {\n        $b = $a + 1;\n        $c = $b * 2;\n        $d = $c + $this->x;\n        return $c + $d;\n    }\n}\n";
    let fragment = "$c = $b * 2;\n        $d = $c + $this->x;";
    let r = extract_method(Path::new("/a.php"), text, sel(text, fragment), "compute").unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/a.php")));
    assert!(
        out.contains("        [$c, $d] = $this->compute($b);\n        return $c + $d;"),
        "{out}"
    );
    assert!(out.contains("    private function compute($b)\n    {\n        $c = $b * 2;\n        $d = $c + $this->x;\n\n        return [$c, $d];\n    }"), "{out}");
    // Static helper when `$this` is not used; one output.
    let r = extract_method(
        Path::new("/a.php"),
        text,
        sel(text, "$c = $b * 2;"),
        "twice",
    )
    .unwrap();
    let out = apply_edits(text, &r.edits_for(Path::new("/a.php")));
    assert!(out.contains("$c = self::twice($b);"), "{out}");
    assert!(out.contains("private static function twice($b)"), "{out}");
    // Expressions; control flow that leaves the fragment is refused.
    let r = extract_method(Path::new("/a.php"), text, sel(text, "$c + $d"), "sum").unwrap();
    assert!(
        apply_edits(text, &r.edits_for(Path::new("/a.php"))).contains("return self::sum($c, $d);")
    );
    assert!(extract_method(Path::new("/a.php"), text, sel(text, "return $c + $d;"), "x").is_err());
    // Functions outside classes.
    let plain = "<?php\nfunction g($x) {\n    $y = $x * 3;\n    echo $y;\n}\n";
    let r = extract_method(Path::new("/g.php"), plain, sel(plain, "echo $y;"), "show").unwrap();
    let out = apply_edits(plain, &r.edits_for(Path::new("/g.php")));
    assert!(
        out.contains("    show($y);\n}\n\nfunction show($y)\n{\n    echo $y;\n}"),
        "{out}"
    );
}

// ----- Inline -------------------------------------------------------------------

#[test]
fn inline_variable_with_parentheses() {
    let text = "<?php\nfunction f($a) {\n    $sum = $a + 1;\n    return $sum * 2 + g($sum);\n}\n";
    let r = inline_variable(Path::new("/f.php"), text, sel(text, "$sum").start()).unwrap();
    assert_eq!(
        apply_edits(text, &r.edits_for(Path::new("/f.php"))),
        "<?php\nfunction f($a) {\n    return ($a + 1) * 2 + g($a + 1);\n}\n"
    );
    let twice = "<?php\n$x = 1;\n$x = 2;\necho $x;\n";
    assert!(inline_variable(Path::new("/f.php"), twice, sel(twice, "$x").start()).is_err());
}

#[test]
fn inline_constant_and_method() {
    let f = Fixture::new(&[
        ("/p/src/A.php", "<?php\nnamespace App;\n\nclass A\n{\n    const RATE = 2 + 1;\n\n    public function cost($n)\n    {\n        return $n * self::RATE;\n    }\n\n    public function total($items)\n    {\n        return $this->cost(count($items)) + 1;\n    }\n}\n"),
        ("/p/src/B.php", "<?php\nnamespace App;\n\necho A::RATE;\necho (new A())->cost(4);\n"),
    ]);
    let r = inline_constant(
        &f.ws(),
        Path::new("/p/src/B.php"),
        f.at("/p/src/B.php", "RATE", 0),
    )
    .unwrap();
    let out = f.apply(&r);
    assert!(
        out[Path::new("/p/src/B.php")].contains("echo 2 + 1;"),
        "{}",
        out[Path::new("/p/src/B.php")]
    );
    assert!(out[Path::new("/p/src/A.php")].contains("return $n * (2 + 1);"));
    assert!(!out[Path::new("/p/src/A.php")].contains("const RATE"));
    let r = inline_method(
        &f.ws(),
        Path::new("/p/src/A.php"),
        f.at("/p/src/A.php", "function cost", 0) + TextSize::from(9),
        false,
    )
    .unwrap();
    let out = f.apply(&r);
    let a = &out[Path::new("/p/src/A.php")];
    assert!(a.contains("return count($items) * self::RATE + 1;"), "{a}");
    assert!(!a.contains("function cost"), "{a}");
    assert!(
        out[Path::new("/p/src/B.php")].contains("echo 4 * \\App\\A::RATE;"),
        "{}",
        out[Path::new("/p/src/B.php")]
    );
}

// ----- Move ---------------------------------------------------------------------

#[test]
fn move_class_to_another_namespace() {
    let f = Fixture::new(&[
        ("/p/src/Models/Post.php", "<?php\nnamespace App\\Models;\n\nclass Post extends Model\n{\n}\n"),
        ("/p/src/Models/Model.php", "<?php\nnamespace App\\Models;\n\nclass Model\n{\n    public function post(): Post { return new Post(); }\n}\n"),
        ("/p/src/Http/Controller.php", "<?php\nnamespace App\\Http;\n\nuse App\\Models\\Post;\n\nclass Controller\n{\n    public function show(): Post { return new \\App\\Models\\Post(); }\n}\n"),
    ]);
    let r = move_class(
        &f.ws(),
        Path::new("/p/src/Models/Post.php"),
        f.at("/p/src/Models/Post.php", "Post", 0),
        "App\\Blog",
    )
    .unwrap();
    let out = f.apply(&r);
    let post = &out[Path::new("/p/src/Blog/Post.php")];
    assert!(post.contains("namespace App\\Blog;"), "{post}");
    assert!(post.contains("use App\\Models\\Model;"), "{post}");
    let model = &out[Path::new("/p/src/Models/Model.php")];
    assert!(model.contains("use App\\Blog\\Post;"), "{model}");
    let controller = &out[Path::new("/p/src/Http/Controller.php")];
    assert!(controller.contains("use App\\Blog\\Post;"), "{controller}");
    assert!(
        controller.contains("new \\App\\Blog\\Post()"),
        "{controller}"
    );
}

// ----- Change Signature / Pull Up / Push Down ---------------------------------------

#[test]
fn change_signature_reorders_adds_and_removes() {
    let f = Fixture::new(&[
        ("/p/src/f.php", "<?php\nnamespace App;\n\nfunction greet(string $name, int $times = 1, bool $loud = false)\n{\n    return str_repeat($name, $times);\n}\n\ngreet('a', 2, true);\ngreet('b');\ngreet(name: 'c', loud: true);\n"),
    ]);
    let at = f.at("/p/src/f.php", "greet(string", 0);
    let sig = signature_at(&f.ws(), Path::new("/p/src/f.php"), at).unwrap();
    assert_eq!(sig.params.len(), 3);
    let params = vec![
        ParamSpec {
            old_index: Some(1),
            name: "count".into(),
            ty: "int".into(),
            default: "1".into(),
            ..Default::default()
        },
        ParamSpec {
            old_index: Some(0),
            name: "name".into(),
            ty: "string".into(),
            ..Default::default()
        },
        ParamSpec {
            old_index: None,
            name: "prefix".into(),
            ty: "string".into(),
            default: "''".into(),
            call_value: "'>'".into(),
            ..Default::default()
        },
    ];
    let r = change_signature(
        &f.ws(),
        Path::new("/p/src/f.php"),
        at,
        "",
        &params,
        "string",
    )
    .unwrap();
    let out = f.apply(&r);
    let t = &out[Path::new("/p/src/f.php")];
    assert!(
        t.contains("function greet(int $count = 1, string $name, string $prefix = ''): string"),
        "{t}"
    );
    assert!(t.contains("str_repeat($name, $count)"), "{t}");
    assert!(t.contains("greet(2, 'a', '>');"), "{t}");
    assert!(t.contains("greet(1, 'b', '>');"), "{t}");
    assert!(t.contains("greet(name: 'c', prefix: '>');"), "{t}");
    assert!(
        r.warnings.iter().any(|w| w.contains("$loud")) || !t.contains("$loud"),
        "{:?}",
        r.warnings
    );
}

#[test]
fn pull_up_and_push_down() {
    let f = Fixture::new(&[
        ("/p/src/Base.php", "<?php\nnamespace App;\n\nabstract class Base\n{\n}\n"),
        ("/p/src/Child.php", "<?php\nnamespace App;\n\nclass Child extends Base\n{\n    /** Says hi. */\n    public function hello(): string\n    {\n        return 'hi';\n    }\n}\n"),
    ]);
    let r = pull_up(
        &f.ws(),
        Path::new("/p/src/Child.php"),
        f.at("/p/src/Child.php", "hello", 0),
        "App\\Base",
        false,
    )
    .unwrap();
    let out = f.apply(&r);
    assert!(out[Path::new("/p/src/Base.php")].contains("    /** Says hi. */\n    public function hello(): string\n    {\n        return 'hi';\n    }\n}"), "{}", out[Path::new("/p/src/Base.php")]);
    assert!(!out[Path::new("/p/src/Child.php")].contains("hello"));
    let g = Fixture::new(&[
        ("/p/src/Base.php", "<?php\nnamespace App;\n\nabstract class Base\n{\n    public function hello(): string\n    {\n        return 'hi';\n    }\n}\n"),
        ("/p/src/Child.php", "<?php\nnamespace App;\n\nclass Child extends Base\n{\n}\n"),
    ]);
    let r = push_down(
        &g.ws(),
        Path::new("/p/src/Base.php"),
        g.at("/p/src/Base.php", "hello", 0),
        true,
    )
    .unwrap();
    let out = g.apply(&r);
    assert!(
        out[Path::new("/p/src/Base.php")].contains("abstract public function hello(): string;"),
        "{}",
        out[Path::new("/p/src/Base.php")]
    );
    assert!(out[Path::new("/p/src/Child.php")].contains("public function hello(): string"));
}

// ----- Corpus -----------------------------------------------------------------------

/// Refactorings over laravel/symfony samples: every result must parse and
/// pass `php -l` when PHP is installed (`RUSTPHP_PHP_CORPUS`, default
/// `/tmp/rustpy-work/tmp/phpcorpus`; `RUSTPHP_PHP_CORPUS_LIMIT` files).
#[test]
#[ignore = "needs the PHP framework corpus"]
fn corpus_refactorings_keep_code_valid() {
    let root =
        std::env::var("RUSTPHP_PHP_CORPUS").unwrap_or("/tmp/rustpy-work/tmp/phpcorpus".into());
    let list = std::fs::read_to_string(format!("{root}/fw.list")).expect("fw.list");
    let limit: usize = std::env::var("RUSTPHP_PHP_CORPUS_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let out_dir = std::env::var("RUSTPHP_PHP_REFACTOR_OUT").ok();
    let files: Vec<PathBuf> = list
        .lines()
        .filter(|l| l.contains("laravel/framework/src"))
        .step_by(7)
        .take(limit)
        .map(|l| PathBuf::from(format!("{root}/{l}")))
        .collect();
    let source = MemorySource::new();
    for f in &files {
        if let Ok(t) = std::fs::read_to_string(f) {
            source.insert(f.clone(), &t);
        }
    }
    let db = PhpDb::new(Arc::new(source));
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let (mut done, mut failed, mut refused) = (0, 0, 0);
    let mut failures = Vec::new();
    let mut written = 0;
    for (i, path) in files.iter().enumerate() {
        let Some(text) = db.text(path) else { continue };
        let parse = rustphp_syntax::php::parse(&text);
        if !parse.ok() {
            continue;
        }
        let syntax = parse.syntax_node();
        // One variable rename, one method rename, one extract and one inline per file.
        let var = syntax
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| {
                t.kind() == rustphp_syntax::php::PhpTokenKind::Variable && t.text() != "$this"
            })
            .nth(i % 5);
        let method = syntax
            .descendants()
            .filter(|n| n.kind() == rustphp_syntax::php::PhpNodeKind::MethodDecl)
            .nth(i % 3)
            .and_then(|m| syntax::decl_name(&m));
        let expr = syntax
            .descendants()
            .filter(|n| n.kind() == rustphp_syntax::php::PhpNodeKind::BinaryExpr)
            .nth(i % 4);
        let mut plans: Vec<(&str, Result<PhpRefactoring, String>)> = Vec::new();
        if let Some(v) = &var {
            plans.push((
                "rename var",
                rename(
                    &ws,
                    path,
                    v.text_range().start() + TextSize::from(1),
                    "renamedVar",
                    RenameOptions::default(),
                ),
            ));
            plans.push((
                "inline var",
                inline_variable(path, &text, v.text_range().start()),
            ));
        }
        if let Some(m) = &method {
            plans.push((
                "rename method",
                rename(
                    &ws,
                    path,
                    m.text_range().start(),
                    "renamedMethod",
                    RenameOptions::default(),
                ),
            ));
        }
        if let Some(e) = &expr {
            let r = syntax::trimmed_range(e);
            plans.push((
                "extract var",
                extract_variable(path, &text, r, "extracted", false),
            ));
            plans.push((
                "extract method",
                extract_method(path, &text, r, "extractedMethod"),
            ));
        }
        for (what, plan) in plans {
            match plan {
                Err(_) => refused += 1,
                Ok(r) => {
                    let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
                    for op in &r.ops {
                        if let FileOp::Edit(p, edits) = op {
                            let base = texts
                                .get(p)
                                .cloned()
                                .or_else(|| db.text(p).map(|t| t.to_string()))
                                .unwrap_or_default();
                            texts.insert(p.clone(), apply_edits(&base, edits));
                        }
                    }
                    let mut ok = true;
                    for (p, t) in &texts {
                        if !rustphp_syntax::php::parse(t).ok() {
                            ok = false;
                            if failures.len() < 20 {
                                failures.push(format!("{what} broke {}", p.display()));
                            }
                        } else if let Some(dir) = &out_dir {
                            written += 1;
                            let _ = std::fs::write(format!("{dir}/{written:05}.php"), t);
                        }
                    }
                    if ok {
                        done += 1
                    } else {
                        failed += 1
                    }
                }
            }
        }
    }
    // `php -l` over the written results, when PHP is installed.
    let mut lint_failures = 0;
    if let Some(dir) = &out_dir {
        if std::process::Command::new("php").arg("-v").output().is_ok() {
            for n in 1..=written {
                let file = format!("{dir}/{n:05}.php");
                let ok = std::process::Command::new("php")
                    .args(["-l", &file])
                    .output()
                    .is_ok_and(|o| o.status.success());
                if !ok {
                    lint_failures += 1;
                    if failures.len() < 20 {
                        failures.push(format!("php -l failed: {file}"));
                    }
                }
            }
            eprintln!(
                "php -l: {} of {written} results pass",
                written - lint_failures
            );
        }
    }
    eprintln!("corpus refactorings: {done} applied, {refused} refused, {failed} produced invalid code; {written} results written");
    for f in &failures {
        eprintln!("  {f}");
    }
    assert_eq!(failed + lint_failures, 0, "{failures:#?}");
}
