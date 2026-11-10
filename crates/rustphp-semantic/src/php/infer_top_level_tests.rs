//! A resumed top-level walk equals a full one (differential), and resumes
//! only when the text before the checkpoint and the declarations after it
//! are unchanged.
use super::super::super::db::{MemorySource, PhpDb};
use super::super::super::query::unit_at;
use super::super::{Analyzer, BodyTypes};
use super::*;
use std::cell::Cell;

thread_local! {
    /// Walks resumed from a checkpoint on this thread.
    pub(super) static RESUMED: Cell<usize> = const { Cell::new(0) };
}

const PATH: &str = "/p/script.php";

fn resumed() -> usize {
    RESUMED.with(Cell::get)
}

fn database() -> PhpDb {
    let source = MemorySource::new();
    source.insert(
        "/p/lib.php",
        "<?php\nfunction lib_number(): int { return 1; }\nclass Box { public string $label = ''; public function open(): self { return $this; } }\n",
    );
    PhpDb::new(Arc::new(source))
}

/// `(statement range, sorted variables)` of each recorded scope.
fn scopes(types: &BodyTypes) -> Vec<(TextRange, Vec<(String, PhpType)>)> {
    types
        .scopes
        .iter()
        .map(|(range, env)| {
            let mut vars: Vec<_> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            vars.sort();
            (range, vars)
        })
        .collect()
}

fn assert_same(resumed: &BodyTypes, full: &BodyTypes, text: &str) {
    let context = || format!("text:\n{text}");
    if resumed.exprs != full.exprs {
        let mut diff: Vec<String> = Vec::new();
        for (key, ty) in &resumed.exprs {
            if full.exprs.get(key) != Some(ty) {
                diff.push(format!(
                    "{:?} {:?} resumed {ty:?} full {:?}",
                    key,
                    &text[key.0.start().into()..key.0.end().into()],
                    full.exprs.get(key)
                ));
            }
        }
        for (key, ty) in &full.exprs {
            if !resumed.exprs.contains_key(key) {
                diff.push(format!(
                    "{:?} {:?} only full {ty:?}",
                    key,
                    &text[key.0.start().into()..key.0.end().into()]
                ));
            }
        }
        diff.sort();
        panic!("exprs differ:\n{}\n{}", diff.join("\n"), context());
    }
    assert_eq!(
        resumed.offset_receivers,
        full.offset_receivers,
        "{}",
        context()
    );
    assert_eq!(
        resumed.statement_reachability,
        full.statement_reachability,
        "{}",
        context()
    );
    assert_eq!(resumed.returns, full.returns, "{}", context());
    assert_eq!(
        scopes(resumed),
        scopes(full),
        "scopes differ\n{}",
        context()
    );
    let mut a: Vec<_> = resumed
        .symbol_calls
        .iter()
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .collect();
    let mut b: Vec<_> = full
        .symbol_calls
        .iter()
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .collect();
    a.sort();
    b.sort();
    assert_eq!(a, b, "{}", context());
    assert_eq!(
        resumed.variable_accesses,
        full.variable_accesses,
        "{}",
        context()
    );
}

/// Sets `text` as the overlay and compares the (possibly resumed) unit at
/// `offset` with a full walk of the same text.
fn check(db: &PhpDb, text: &str, offset: usize) {
    let path = Path::new(PATH);
    db.set_overlay(path, text);
    let parse = db.parse(path).unwrap();
    let root = parse.syntax_node();
    let offset = TextSize::new(offset.min(text.len()) as u32);
    let unit = unit_at(db, path, &root, offset);
    // Inside a function the unit is that function, not the top-level code.
    let in_function = rustphp_syntax::php::query::significant_token_at(&root, offset)
        .and_then(|token| token.parent())
        .is_some_and(|node| {
            node.ancestors().any(|n| {
                FunctionLike::cast(n).is_some_and(|f| {
                    !matches!(f, FunctionLike::Closure(_) | FunctionLike::ArrowFunction(_))
                })
            })
        });
    if in_function {
        return;
    }
    let mut full = Analyzer::at_path(db, unit.names.clone(), None, path);
    full.statements(&root, Some(Env::default()));
    assert_same(&unit.types, &full.out, text);
}

/// A small deterministic generator (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// One random top-level statement using variables `$v0`..`$v{vars}`.
fn statement(rng: &mut Rng, vars: usize) -> String {
    let v = |rng: &mut Rng| format!("$v{}", rng.below(vars));
    match rng.below(22) {
        0 => format!("{} = {};", v(rng), rng.below(100)),
        1 => format!("{} = 'text{}';", v(rng), rng.below(10)),
        2 => format!("{} = [{}, 'k' => {}];", v(rng), v(rng), rng.below(5)),
        3 => format!("{} = {} + {};", v(rng), v(rng), v(rng)),
        4 => format!(
            "if ({} > 1) {{ {} = 2; }} else {{ {} = 'two'; }}",
            v(rng),
            v(rng),
            v(rng)
        ),
        5 => format!(
            "foreach ({} as $key => $item) {{ {} = $item; }}",
            v(rng),
            v(rng)
        ),
        6 => format!("while ({} < 3) {{ {}++; }}", v(rng), v(rng)),
        7 => format!("{} = lib_number();", v(rng)),
        8 => format!("{} = (new Box())->open();", v(rng)),
        9 => format!("{} = local_{}();", v(rng), rng.below(3)),
        10 => format!(
            "$f{} = function ($a) use (&{}) {{ return $a . {}; }};",
            rng.below(3),
            v(rng),
            v(rng)
        ),
        11 => format!("{} = $f{}({});", v(rng), rng.below(3), v(rng)),
        12 => format!("unset({});", v(rng)),
        13 => format!("/** @var int {} */\n{} = mystery();", v(rng), v(rng)),
        14 => format!("{}['x'][] = {};", v(rng), v(rng)),
        15 => format!("echo {} ?? 'none';", v(rng)),
        16 => format!(
            "{} = {} instanceof Box ? {}->label : null;",
            v(rng),
            v(rng),
            v(rng)
        ),
        17 => format!("if (!isset({})) {{ return; }}", v(rng)),
        18 => format!("extract(['v{}' => 1]);", rng.below(vars)),
        19 => format!("{} = compact('v{}');", v(rng), rng.below(vars)),
        20 => format!("{} = fn ($x) => $x * {};", v(rng), v(rng)),
        _ => format!("{} = {} ?: {};", v(rng), v(rng), v(rng)),
    }
}

fn declaration(rng: &mut Rng) -> String {
    match rng.below(3) {
        0 => format!(
            "function local_{}($p = 1) {{ return $p + {}; }}",
            rng.below(3),
            rng.below(9)
        ),
        1 => format!("function local_{}() {{ return 'local'; }}", rng.below(3)),
        _ => format!("const LOCAL_{} = {};", rng.below(3), rng.below(9)),
    }
}

fn program(rng: &mut Rng, statements: usize) -> Vec<String> {
    let mut out = vec![declaration(rng)];
    for _ in 0..statements {
        out.push(statement(rng, 12));
    }
    out.push(declaration(rng));
    out
}

fn render(statements: &[String]) -> String {
    let mut text = String::from("<?php\n");
    for statement in statements {
        text.push_str(statement);
        text.push('\n');
    }
    text
}

/// The byte offset where statement `index` starts in `render(statements)`.
fn start_of(statements: &[String], index: usize) -> usize {
    "<?php\n".len()
        + statements[..index]
            .iter()
            .map(|s| s.len() + 1)
            .sum::<usize>()
}

#[test]
fn random_edits_anywhere_equal_full_walks() {
    let db = database();
    let before = resumed();
    for seed in 1..=6u64 {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
        let mut statements = program(&mut rng, 90);
        for _ in 0..40 {
            // Mostly local edits near a moving caret, sometimes anywhere.
            let at = rng.below(statements.len());
            match rng.below(9) {
                0 => statements.insert(at, statement(&mut rng, 12)),
                1 if statements.len() > 70 => {
                    statements.remove(at);
                }
                2 => statements[at] = statement(&mut rng, 12),
                3 => {
                    // A half-typed statement (syntax error) at the caret.
                    statements.insert(at, format!("$v{}->", rng.below(12)));
                }
                4 => statements.insert(at, declaration(&mut rng)),
                5 => {
                    // A character typed inside a statement.
                    let s = &mut statements[at];
                    let i = rng.below(s.len());
                    if s.is_char_boundary(i) {
                        s.insert(i, ['1', 'x', ' ', ';', '$'][rng.below(5)]);
                    }
                }
                _ => {
                    // Typing at the end of the script.
                    let end = statements.len();
                    statements.insert(end.saturating_sub(1), statement(&mut rng, 12));
                }
            }
            let text = render(&statements);
            // The caret: at the edit, then the same text again elsewhere
            // (completion and hints ask for the same text in turn).
            let caret = start_of(&statements, at.min(statements.len() - 1));
            check(&db, &text, caret + 1);
            check(&db, &text, text.len());
            check(&db, &text, rng.below(text.len()));
        }
    }
    assert!(
        resumed() > before + 100,
        "walks resumed: {}",
        resumed() - before
    );
}

#[test]
fn typing_at_the_end_resumes_and_matches() {
    let db = database();
    let mut statements: Vec<String> = (0..200).map(|i| format!("$value_{i} = {i};")).collect();
    let before = resumed();
    for typed in ["$r", "$re", "$res = $value_1", "$res = $value_1;"] {
        let mut edited = statements.clone();
        edited.push(typed.to_string());
        let text = render(&edited);
        check(&db, &text, text.len() - 1);
    }
    assert_eq!(
        resumed() - before,
        3,
        "every keystroke after the first resumes"
    );
    // An edit before the checkpoint walks in full again (and still matches).
    statements[3] = "$value_3 = 'three';".to_string();
    let before = resumed();
    let text = render(&statements);
    check(&db, &text, text.len() - 1);
    assert_eq!(resumed(), before);
}

#[test]
fn changed_declarations_after_the_checkpoint_do_not_resume() {
    let db = database();
    let body: Vec<String> = (0..100)
        .map(|i| format!("$value_{i} = helper();"))
        .collect();
    let with = |ret: &str| {
        let mut s = body.clone();
        s.push(format!("function helper() {{ return {ret}; }}"));
        render(&s)
    };
    let text = with("1");
    check(&db, &text, text.len());
    // The prefix calls `helper()`: its new return type must reach it.
    let before = resumed();
    let text = with("'one'");
    check(&db, &text, text.len());
    assert_eq!(resumed(), before);
    let path = Path::new(PATH);
    let parse = db.parse(path).unwrap();
    let unit = unit_at(&db, path, &parse.syntax_node(), TextSize::new(10));
    assert!(
        unit.types
            .exprs
            .values()
            .any(|ty| matches!(ty, PhpType::String | PhpType::StringLiteral(_))),
        "helper() is a string now"
    );
}

#[test]
fn labels_and_anonymous_classes_walk_in_full() {
    let db = database();
    for extra in [
        "start: $value_1 = 2;",
        "$o = new class { public int $n = 1; };",
    ] {
        let mut statements: Vec<String> = (0..100).map(|i| format!("$value_{i} = {i};")).collect();
        statements.insert(50, extra.to_string());
        let before = resumed();
        for tail in ["$a = 1;", "$a = 12;"] {
            let mut s = statements.clone();
            s.push(tail.to_string());
            let text = render(&s);
            check(&db, &text, text.len());
        }
        assert_eq!(resumed(), before, "{extra}");
    }
}

#[test]
fn another_files_change_does_not_resume() {
    let db = database();
    let statements: Vec<String> = (0..100)
        .map(|i| format!("$value_{i} = lib_number();"))
        .collect();
    let text = render(&statements);
    check(&db, &text, text.len());
    db.set_overlay(
        "/p/lib.php",
        "<?php\nfunction lib_number(): string { return ''; }\n",
    );
    let before = resumed();
    let mut edited = statements.clone();
    edited.push("$x = 1;".into());
    let text = render(&edited);
    check(&db, &text, text.len());
    assert_eq!(resumed(), before);
}

#[test]
fn typing_mid_script_resumes_although_hints_ask_at_the_end() {
    let db = database();
    let mut statements: Vec<String> = (0..300).map(|i| format!("$value_{i} = {i};")).collect();
    let text = render(&statements);
    check(&db, &text, text.len());
    let before = resumed();
    for (keystroke, typed) in ["$n", "$ne", "$new", "$new ="].into_iter().enumerate() {
        if keystroke == 0 {
            statements.insert(150, typed.to_string());
        } else {
            statements[150] = typed.to_string();
        }
        let text = render(&statements);
        let caret = start_of(&statements, 150) + typed.len();
        // Completion at the caret, then hints for the whole file.
        check(&db, &text, caret);
        check(&db, &text, text.len());
    }
    // The first edit walks in full; every other walk resumes.
    assert_eq!(resumed() - before, 7);
}
