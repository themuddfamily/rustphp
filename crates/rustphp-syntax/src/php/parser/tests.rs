//! Parser tests: tree shapes, losslessness and error recovery.

use super::*;

fn ok(src: &str) -> String {
    let parse = parse(src);
    assert_eq!(parse.syntax_node().text().to_string(), src, "lossless");
    assert!(
        parse.errors().is_empty(),
        "{src}\n{:?}\n{}",
        parse.errors(),
        debug_tree(&parse.syntax_node())
    );
    sexp(&parse.syntax_node())
}

/// Node kinds in pre-order (for "this construct produced that node" checks).
fn kinds(src: &str) -> Vec<PhpNodeKind> {
    let parse = parse(src);
    assert_eq!(parse.syntax_node().text().to_string(), src, "lossless");
    assert!(
        parse.errors().is_empty(),
        "{src}\n{:?}\n{}",
        parse.errors(),
        debug_tree(&parse.syntax_node())
    );
    parse
        .syntax_node()
        .descendants()
        .filter_map(|n| n.kind().node())
        .collect()
}

fn has(src: &str, wanted: &[PhpNodeKind]) {
    let found = kinds(src);
    for k in wanted {
        assert!(found.contains(k), "{k:?} missing in {src}: {found:?}");
    }
}

fn errors(src: &str) -> Vec<String> {
    let parse = parse(src);
    assert_eq!(parse.syntax_node().text().to_string(), src, "lossless");
    parse
        .errors()
        .iter()
        .map(|e| {
            format!(
                "{}..{}: {}",
                u32::from(e.range.start()),
                u32::from(e.range.end()),
                e.message
            )
        })
        .collect()
}

use PhpNodeKind as K;

#[test]
fn precedence_follows_zend() {
    assert_eq!(
        ok("<?php 1 + 2 * 3;"),
        "(SourceFile (ExprStmt (BinaryExpr (Literal 1) + (BinaryExpr (Literal 2) * (Literal 3))) ;))"
    );
    // `.` binds looser than `+` since PHP 8; `**` is right-associative and
    // tighter than unary minus; `!` is looser than `instanceof`.
    assert_eq!(
        ok("<?php $a . $b + 1;"),
        "(SourceFile (ExprStmt (BinaryExpr (Variable $a) . (BinaryExpr (Variable $b) + (Literal 1))) ;))"
    );
    assert_eq!(
        ok("<?php -2 ** 3 ** 4;"),
        "(SourceFile (ExprStmt (PrefixExpr - (BinaryExpr (Literal 2) ** (BinaryExpr (Literal 3) ** (Literal 4)))) ;))"
    );
    assert_eq!(
        ok("<?php !$a instanceof B;"),
        "(SourceFile (ExprStmt (PrefixExpr ! (InstanceofExpr (Variable $a) instanceof (Name B))) ;))"
    );
    // Assignment binds to the variable before it, whatever the operator.
    assert_eq!(
        ok("<?php !$a = f() and $b;"),
        "(SourceFile (ExprStmt (BinaryExpr (PrefixExpr ! (AssignExpr (Variable $a) = (FuncCall (Name f) (ArgList ( ))))) and (Variable $b)) ;))"
    );
    assert_eq!(
        ok("<?php $a ?? $b ?? $c;"),
        "(SourceFile (ExprStmt (BinaryExpr (Variable $a) ?? (BinaryExpr (Variable $b) ?? (Variable $c))) ;))"
    );
    assert_eq!(
        ok("<?php $x |> f(...) |> g(...);"),
        "(SourceFile (ExprStmt (BinaryExpr (BinaryExpr (Variable $x) |> (FuncCall (Name f) (ArgList ( (VariadicPlaceholder ...) )))) |> (FuncCall (Name g) (ArgList ( (VariadicPlaceholder ...) )))) ;))"
    );
    // `yield * -1` is `(yield) * -1`.
    assert_eq!(
        ok("<?php function g() { yield * -1; }"),
        "(SourceFile (FunctionDecl function (Identifier g) (ParamList ( )) (Block { (ExprStmt (BinaryExpr (YieldExpr yield) * (PrefixExpr - (Literal 1))) ;) })))"
    );
}

#[test]
fn declarations() {
    has(
        "<?php\nnamespace A\\B;\nuse C\\{D, function e, const F};\nuse function g as h;\nconst X = 1, Y = 2;\n",
        &[K::NamespaceDecl, K::UseDecl, K::GroupUse, K::UseClauseList, K::UseAlias, K::ConstDecl, K::ConstItem],
    );
    has(
        "<?php namespace { echo 1; } namespace X { echo 2; }",
        &[K::NamespaceDecl, K::Block, K::EchoStmt],
    );
    has(
        "<?php #[A(1), \\B] #[C] abstract class X extends Y implements I, J { use T, U { T::a insteadof U; b as protected c; d as e; } const int A = 1; final public const B = 2; public function __construct(public readonly int $x = 0, private(set) string $y = '', final protected int $z = 1) {} abstract protected static function &f(int|string ...$a): static; }",
        &[K::ClassDecl, K::AttributeGroup, K::Attribute, K::ExtendsClause, K::ImplementsClause, K::TraitUse, K::TraitPrecedence, K::TraitAlias, K::ClassConstDecl, K::MethodDecl, K::Param, K::ModifierList, K::UnionType],
    );
    has(
        "<?php final readonly class P { public function __construct(public int $a) {} }",
        &[K::ClassDecl],
    );
    has(
        "<?php interface I extends J, K { public function f(): void; }",
        &[K::InterfaceDecl],
    );
    has(
        "<?php trait T { abstract public function f(); public static $x = 1; }",
        &[K::TraitDecl, K::PropertyDecl],
    );
    has(
        "<?php enum Suit: string implements HasColor { case Hearts = 'H'; case Spades = 'S'; const Wild = self::Spades; public function color(): string { return 'red'; } }",
        &[K::EnumDecl, K::EnumBackingType, K::EnumCase],
    );
    has(
        "<?php enum Pure { case A; case B; }",
        &[K::EnumDecl, K::EnumCase],
    );
    // Property hooks and asymmetric visibility (PHP 8.4).
    has(
        "<?php class U { public private(set) string $name { get => strtoupper($this->name); set(string $v) { $this->name = $v; } } public protected(set) int $age; public string $full { final get { return 'x'; } } }",
        &[K::PropertyHookList, K::PropertyHook, K::PropertyDecl],
    );
    // DNF and other types.
    has(
        "<?php function f((A&B)|null $x, ?Foo $y, A&B $z, false|null $w = false): static|false {}",
        &[
            K::UnionType,
            K::IntersectionType,
            K::NullableType,
            K::NamedType,
            K::ReturnType,
        ],
    );
    has(
        "<?php function &refs(&$a, ...$rest) { static $x = 1, $y; global $g, $$h; }",
        &[K::StaticVarStmt, K::GlobalStmt],
    );
    // Keywords as method/constant names and `readonly` as a function name.
    has("<?php class K { function list() {} function new() {} const FOREACH = 1; } K::list(); $k->new(); function readonly() {} readonly();", &[K::MethodDecl, K::StaticCall, K::MethodCall]);
    has(
        "<?php #[\\NoDiscard] function f(): int { return 1; } (void) f();",
        &[K::CastExpr],
    );
}

#[test]
fn expressions() {
    has(
        "<?php $f = function ($a) use ($b, &$c): int { return 1; }; $g = static fn&(int $x): int => $x * 2; $h = #[Pure] static fn() => 1;",
        &[K::Closure, K::ClosureUseList, K::ClosureUse, K::ArrowFunction, K::AttributeGroup],
    );
    has(
        "<?php strlen(...); $obj->m(...); A::s(...);",
        &[K::VariadicPlaceholder],
    );
    has(
        "<?php f(a: 1, ...$rest); new P(name: 'x'); [...$a, ...['k' => 1]];",
        &[K::Arg, K::ArrayItem],
    );
    has(
        "<?php echo match (true) { $a > 1, $a < -1 => 'big', default => 'small', };",
        &[K::MatchExpr, K::MatchArmList, K::MatchArm],
    );
    has(
        "<?php $a?->b?->c(); $x = $a?->b['c'];",
        &[K::NullsafePropertyFetch, K::NullsafeMethodCall],
    );
    has("<?php class C { public function __construct(private Logger $l = new NullLogger()) {} } const D = new E;", &[K::NewExpr]);
    has(
        "<?php new Foo()->bar(); new class(1) extends B implements I { public $x; };",
        &[K::NewExpr, K::AnonymousClass, K::MethodCall],
    );
    has(
        "<?php $v = $x ?? throw new Exception(); fn() => throw $e;",
        &[K::ThrowExpr],
    );
    has(
        "<?php [$a, [$b, $c]] = $x; ['k' => $v, 'r' => &$r] = $y; list($a, , $b) = $z; list('a' => list($b)) = $w; foreach ($xs as [$p, $q]) {}",
        &[K::AssignExpr, K::ArrayExpr, K::ListExpr],
    );
    has(
        "<?php $a = &$b; $c = &$d->e[0]; $e = [&$f, 'k' => &$g];",
        &[K::AssignExpr],
    );
    has(
        "<?php function g() { $x = yield; yield $k => $v; yield from h(); }",
        &[K::YieldExpr, K::YieldFromExpr],
    );
    has(
        "<?php $y = clone $x; $z = clone($x, ['a' => 1]); $w = clone(...);",
        &[K::CloneExpr],
    );
    has(
        "<?php exit; exit(); exit(1); die('x'); $e = exit(...);",
        &[K::ExitExpr],
    );
    has(
        "<?php $s = \"a $b {$c->d} ${e} {$f['g']} $h[0] $i->j\"; $t = <<<EOT\n  x $y\n  EOT;\n $u = <<<'N'\n raw\n N;\n $v = `ls $dir`;",
        &[K::InterpolatedString, K::StringInterpolation, K::Heredoc, K::ShellExec],
    );
    has("<?php isset($a, $b['c']); empty($d); eval('1;'); include 'a.php'; require_once __DIR__ . '/b.php'; print 'x';", &[K::IssetExpr, K::EmptyExpr, K::EvalExpr, K::IncludeExpr, K::PrintExpr]);
    has(
        "<?php $a::$b; $a::C; A::{$name}; A::class; static::$c[0](); $$x; ${'y'};",
        &[
            K::StaticPropertyFetch,
            K::ClassConstFetch,
            K::VariableVariable,
        ],
    );
    has(
        "<?php new $cls; new $obj->cls['x']; new (trim($c)); new static::$map[static::class]($m);",
        &[K::NewExpr],
    );
    has(
        "<?php $x = (int) $y + (string) $z . (bool) $w; @f(); ++$i; $j--;",
        &[K::CastExpr, K::PrefixExpr, K::PostfixExpr],
    );
    has(
        "<?php $a = $b ? : $c; $d = $e ?: $f; $g = $h ? $i : $j;",
        &[K::TernaryExpr],
    );
}

#[test]
fn statements_and_alternative_syntax() {
    has(
        "<?php if ($a): ?>x<?php elseif ($b): ?>y<?php else: ?>z<?php endif; ?>",
        &[
            K::IfStmt,
            K::AltBlock,
            K::ElseIfClause,
            K::ElseClause,
            K::InlineHtml,
        ],
    );
    has(
        "<?php while ($a): $a--; endwhile; for ($i = 0, $j = 1; $i < 10; $i++, $j++): endfor; foreach ($a as $k => &$v): endforeach; switch ($x): case 1: break; default: endswitch; declare(ticks=1): enddeclare;",
        &[K::WhileStmt, K::ForStmt, K::ForExprList, K::ForeachStmt, K::SwitchStmt, K::CaseList, K::CaseClause, K::DeclareStmt],
    );
    has(
        "<?php declare(strict_types=1); try { f(); } catch (A | B $e) { } catch (C) { } finally { g(); } do { } while (0); goto end; end: unset($a, $b); __halt_compiler(); raw data",
        &[K::DeclareStmt, K::DeclareItem, K::TryStmt, K::CatchClause, K::FinallyClause, K::DoWhileStmt, K::GotoStmt, K::LabelStmt, K::UnsetStmt, K::HaltCompilerStmt],
    );
    has(
        "<html><?= $title ?></html><?php echo 1 ?>tail",
        &[K::InlineHtml, K::EchoStmt],
    );
    has(
        "<?php if ($a) { } else if ($b) { } elseif ($c) { } else { }",
        &[K::IfStmt, K::ElseIfClause, K::ElseClause],
    );
    has(
        "<?php switch ($a) { case 1; case 2: echo 1; default; }",
        &[K::SwitchStmt],
    );
}

#[test]
fn error_messages() {
    // Missing `;`: reported where it belongs, right after the statement.
    assert_eq!(
        errors("<?php\n$a = 1\n$b = 2;\n"),
        ["12..12: expected ';', found variable '$b'"]
    );
    assert_eq!(errors("<?php }"), ["6..7: unexpected '}'"]);
    assert_eq!(
        errors("<?php $x = 'open"),
        [
            "11..16: unterminated string literal",
            "16..16: expected ';', found end of file"
        ]
    );
    assert_eq!(
        errors("<?php $a = ;"),
        ["10..10: expected expression, found ';'"]
    );
    assert_eq!(
        errors("<?php $a = ['k' = 1];"),
        ["16..17: unexpected '=' in the array; did you mean '=>'?"]
    );
    assert_eq!(
        errors("<?php function f( { }"),
        ["17..17: expected ')', found '{'"]
    );
    assert_eq!(
        errors("<?php class { }"),
        ["11..11: expected class name, found '{'"]
    );
    assert_eq!(
        errors("<?php if ($a) { echo 1;"),
        ["23..23: expected '}', found end of file"]
    );
    assert_eq!(
        errors("<?php foo(1 2);"),
        ["11..11: expected ',', found '2'"]
    );
}

#[test]
fn recovery_keeps_later_declarations() {
    let parse = parse("<?php\nfunction a() { $x = ; }\nclass B { public function c() { return 1 } }\nfunction d() {}\n");
    let root = parse.syntax_node();
    let names: Vec<String> = root
        .descendants()
        .filter(|n| {
            matches!(
                n.kind().node(),
                Some(K::FunctionDecl | K::ClassDecl | K::MethodDecl)
            )
        })
        .map(|n| n.kind().node().unwrap().name().to_string())
        .collect();
    assert_eq!(
        names,
        ["FunctionDecl", "ClassDecl", "MethodDecl", "FunctionDecl"]
    );
    assert_eq!(parse.errors().len(), 2, "{:?}", parse.errors());
}

/// Random mutations of real code never panic and always round-trip.
#[test]
fn fuzz_never_panics_and_round_trips() {
    let seed_text = include_str!("../reparse/tests.rs");
    let sample = &seed_text[seed_text.find("<?php").unwrap()..seed_text.find("\"#;").unwrap()];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n.max(1) as u64) as usize
    };
    let pieces = [
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ";",
        ",",
        "'",
        "\"",
        "$",
        "->",
        "::",
        "?>",
        "<?php",
        "#[",
        "=>",
        "function",
        "class",
        "fn",
        "match",
        "<<<A\n",
        "\nA;",
        "/*",
        "\\",
        "?",
        ":",
        "&",
        "...",
        "static",
        "new",
        "yield",
        "case",
        "default",
        "use",
        "namespace",
        "enum",
        "readonly",
    ];
    for _ in 0..4000 {
        let mut text = sample.to_string();
        for _ in 0..1 + next(4) {
            let mut at = next(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            let mut end = (at + next(8)).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let piece = if next(3) == 0 {
                ""
            } else {
                pieces[next(pieces.len())]
            };
            text.replace_range(at..end, piece);
        }
        let parse = parse(&text);
        assert_eq!(parse.syntax_node().text().to_string(), text);
    }
}

/// Deeply nested input never overflows a 2 MiB thread stack (in debug
/// builds, whose frames are largest): the parser reports "too many nested"
/// instead, and the tree stays lossless.
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let n = 20_000;
    let cases: Vec<(&str, String)> = vec![
        (
            "parens",
            format!("<?php {}1{};", "(".repeat(n), ")".repeat(n)),
        ),
        (
            "arrays",
            format!("<?php {}1{};", "[".repeat(n), "]".repeat(n)),
        ),
        (
            "calls",
            format!("<?php {}1{};", "f(".repeat(n), ")".repeat(n)),
        ),
        (
            "dims",
            format!("<?php {}0{};", "$a[".repeat(n), "]".repeat(n)),
        ),
        (
            "blocks",
            format!("<?php {}{}", "{".repeat(n), "}".repeat(n)),
        ),
        ("ifs", format!("<?php {};", "if (1) ".repeat(n))),
        ("whiles", format!("<?php {};", "while (1) ".repeat(n))),
        (
            "closures",
            format!("<?php {}{}", "function () { ".repeat(n), "};".repeat(n)),
        ),
        ("arrows", format!("<?php {}1;", "fn () => ".repeat(n))),
        ("prefix", format!("<?php {}1;", "-~!".repeat(n))),
        ("pow", format!("<?php 1{};", " ** 1".repeat(n))),
        ("assign", format!("<?php {}1;", "$a = ".repeat(n))),
        ("coalesce", format!("<?php 1{};", " ?? 1".repeat(n))),
        (
            "ternary",
            format!("<?php {}1{};", "1 ? ".repeat(n), " : 1".repeat(n)),
        ),
        ("concat", format!("<?php 1{};", " . 1".repeat(n))),
        ("methods", format!("<?php $a{};", "->b()".repeat(n))),
        (
            "strings",
            format!("<?php {}1{};", "\"{$a[".repeat(n), "]}\"".repeat(n)),
        ),
        (
            "matches",
            format!("<?php {}1{};", "match(1){1=>".repeat(n), "}".repeat(n)),
        ),
        (
            "news",
            format!(
                "<?php {}{};",
                "new class { function f() { ".repeat(n),
                "} };".repeat(n)
            ),
        ),
        ("varvars", format!("<?php {}a;", "$".repeat(n))),
        (
            "attributes",
            format!(
                "<?php #[{}]function f(){{}}",
                "A(".repeat(n) + &")".repeat(n)
            ),
        ),
    ];
    for (name, src) in cases {
        let handle = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let parse = parse(&src);
                assert_eq!(
                    parse.syntax_node().text().len(),
                    rowan::TextSize::new(src.len() as u32)
                );
                parse.errors().len()
            })
            .unwrap();
        let errors = handle.join().unwrap_or_else(|_| panic!("{name} crashed"));
        let _ = errors;
    }
}

/// Long chains that unwind at one token are not mistaken for a stuck loop.
#[test]
fn long_chains_ending_at_one_token_parse_cleanly() {
    for src in [
        format!("<?php $x = [{}$a];", "~".repeat(8_000)),
        format!("<?php {}1;", "$a = ".repeat(1_500)),
        format!("<?php $a{};", "->b".repeat(5_000)),
        format!("<?php $y = 1{};", " ?? 1".repeat(2_000)),
    ] {
        let handle = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || parse(&src).errors().to_vec())
            .unwrap();
        let errors = handle.join().unwrap();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
