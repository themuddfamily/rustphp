//! Incremental re-parsing must equal a full parse: fixed cases and random
//! edits of PHP sources.

use super::*;
use crate::php::parse;

const SAMPLE: &str = r#"<?php
declare(strict_types=1);

namespace App\Http;

use Illuminate\Support\{Arr, Str};

/**
 * A controller.
 */
#[Attribute]
final class UserController extends Controller implements HasMiddleware
{
    use AuthorizesRequests, ValidatesRequests;

    private const int LIMIT = 10;

    public function __construct(private readonly UserRepository $users, public ?string $name = null) {}

    public string $title { get => strtoupper($this->title); set(string $v) { $this->title = trim($v); } }

    public function index(Request $request): array|Response
    {
        $users = $this->users->paginate(self::LIMIT);
        foreach ($users as $key => &$user) {
            if ($user->isAdmin()) {
                continue;
            } elseif ($user?->banned) {
                unset($users[$key]);
            } else {
                $user->name = "Hello {$user->name}, you have $count items";
            }
        }
        $fn = fn(int $x): int => $x * 2;
        $closure = static function () use (&$users) { return count($users); };
        return match (true) {
            $request->wantsJson() => ['data' => $users, ...$extra],
            default => view('users.index', compact('users')),
        };
    }

    abstract protected function make(int ...$args): static;
}

enum Status: string implements HasLabel
{
    case Active = 'active';
    case Inactive = 'inactive';

    public function label(): string
    {
        return <<<EOT
            Status: {$this->value}
            EOT;
    }
}

function helper(array $items = [1, 2, 3]) {
    switch (count($items)) {
        case 0:
            return null;
        default:
            break;
    }
    try {
        throw new \RuntimeException('x');
    } catch (\LogicException | \RuntimeException $e) {
        echo $e->getMessage();
    } finally {
        $done = true;
    }
    while (true): break; endwhile;
}
?>
<div><?= helper() ?></div>
<?php if ($x): ?>yes<?php endif; ?>
"#;

fn check(old_text: &str, start: usize, end: usize, inserted: &str) -> ReparseKind {
    let old = parse(old_text);
    let mut new_text = old_text.to_string();
    new_text.replace_range(start..end, inserted);
    let range = TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32));
    let (incremental, kind) = reparse_with_kind(&old, old_text, range, inserted, &new_text);
    let full = parse(&new_text);
    assert_eq!(
        incremental.green(),
        full.green(),
        "tree differs after replacing {start}..{end} by {inserted:?} ({kind:?})"
    );
    assert_eq!(
        incremental.errors(),
        full.errors(),
        "errors differ ({kind:?})"
    );
    kind
}

#[test]
fn edits_inside_bodies_reparse_one_block() {
    let at = |needle: &str| SAMPLE.find(needle).unwrap();
    let p = at("continue;");
    assert_eq!(check(SAMPLE, p, p + 8, "break"), ReparseKind::Block);
    let p = at("private const");
    assert_eq!(
        check(SAMPLE, p, p, "public int $added = 1;\n    "),
        ReparseKind::Block
    );
    // An unbalanced brace inside a body: the list ends early, so an outer
    // one (or a full parse) takes over — still exact.
    let p = at("$done = true;");
    check(SAMPLE, p, p, "{");
    check(SAMPLE, p, p, "}");
    check(SAMPLE, p, p, "'");
    check(SAMPLE, p, p, "/*");
    check(SAMPLE, p, p, "?>");
    // A guarded file-level insertion reuses outside siblings.
    let p = at("function helper");
    assert_eq!(check(SAMPLE, p, p, "$x = 1;\n"), ReparseKind::FileRun);
    assert_eq!(check(SAMPLE, 0, 0, ""), ReparseKind::Unchanged);
}

/// A small deterministic PRNG (xorshift) so failures reproduce.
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

const SNIPPETS: &[&str] = &[
    "{",
    "}",
    "(",
    ")",
    ";",
    "'",
    "\"",
    "/*",
    "*/",
    "?>",
    "<?php ",
    "$x",
    "function f() {",
    "\n",
    "if (",
    "class A {",
    "<<<EOT\n",
    "\nEOT;\n",
    "#[",
    "]",
    "=>",
    "->",
    "::",
    "fn() => 1",
    "match($a) {",
    "case 1:",
    "endif;",
    "else:",
    "x",
    " ",
    "// c\n",
    "#",
    "\\",
    "$",
    "{$",
    "`",
    "yield",
    "use ",
    "namespace B;",
    "1.5",
    "0x1F",
    "...",
    "?",
    "&",
    "static ",
    "enum E {",
    "public ",
    "get => 1;",
    "<<<'N'\n",
    "__halt_compiler();",
];

#[test]
fn random_edits_match_full_parses() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut text = SAMPLE.to_string();
    let mut kinds = std::collections::HashMap::new();
    for _ in 0..3000 {
        let len = text.len();
        let mut start = rng.below(len + 1);
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (start + rng.below(12)).min(len);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let inserted = match rng.below(3) {
            0 => "",
            _ => SNIPPETS[rng.below(SNIPPETS.len())],
        };
        let kind = check(&text, start, end, inserted);
        *kinds.entry(kind).or_insert(0usize) += 1;
        text.replace_range(start..end, inserted);
        // Keep the document from degenerating.
        if rng.below(200) == 0 || text.len() > 4 * SAMPLE.len() {
            text = SAMPLE.to_string();
        }
    }
    // Most random edits break the file at the top level; still, a good share
    // stays inside one body.
    assert!(
        kinds.get(&ReparseKind::Block).copied().unwrap_or(0) > 200,
        "{kinds:?}"
    );
}

/// Edits typed one character at a time inside a method body.
#[test]
fn typing_inside_a_method_reparses_blocks() {
    let mut text = SAMPLE.to_string();
    let mut pos = text.find("$fn = ").unwrap();
    let mut kinds = std::collections::HashMap::new();
    for ch in "$total = array_sum(array_map(fn($u) => $u->score, $users));\n        ".chars() {
        let s = ch.to_string();
        let kind = check(&text, pos, pos, &s);
        *kinds.entry(kind).or_insert(0usize) += 1;
        text.insert(pos, ch);
        pos += ch.len_utf8();
    }
    assert!(
        kinds.get(&ReparseKind::Full).copied().unwrap_or(0) == 0,
        "{kinds:?}"
    );
}

#[test]
fn file_statement_runs_reuse_unchanged_siblings_and_guards() {
    let text = "<?php $outside = 0;\n$left = 1;\n$changed = 2;\n$right = 3;\n$tail = 4;";
    let old = parse(text);
    let at = text.find("2;").unwrap();
    let new_text = text.replacen("2;", "20; $added = [1, 2];", 1);
    let (new, kind) = reparse_text(&old, text, &new_text);
    assert_eq!(kind, ReparseKind::FileRun);
    let full = parse(&new_text);
    assert_eq!(new.green(), full.green());
    assert_eq!(new.errors(), full.errors());
    assert_eq!(
        check(text, at, at + 1, "20; $added = [1, 2]"),
        ReparseKind::FileRun
    );
    let before = old.syntax_node().children().collect::<Vec<_>>();
    let after = new.syntax_node().children().collect::<Vec<_>>();
    for (old_index, new_index) in [(0, 0), (1, 1), (3, 4), (4, 5)] {
        assert!(
            std::ptr::eq(&*before[old_index].green(), &*after[new_index].green(),),
            "sibling {old_index} should retain its green allocation"
        );
    }
}

#[test]
fn file_runs_handle_trivia_declarations_and_multiple_siblings() {
    for (text, needle, removed, inserted) in [
        (
            "<?php $a=0;\n/** old */\n$b=1;\n$c=2;\n$d=3;",
            "old",
            3,
            "new documentation",
        ),
        (
            "<?php $a=0;\n$b=1;\n$c=2;\n$d=3;",
            "$b=1;\n$c=2;",
            11,
            "const VALUE = 8;\nfunction changed() {}\n",
        ),
        (
            "<?php namespace App;\nuse OldName;\nconst VALUE = 1;\nfunction tail() {}\n$z=0;",
            "OldName",
            7,
            "NewName",
        ),
        ("<?php $a=0;\n$b=1;\n$c=2;\n$d=3;", "$b=1;", 5, ""),
        (
            "<?php $a=0;\n$b=1;\n$c=2;\n$d=3;",
            "$b=1;",
            0,
            "#[Example] function added() {}\n",
        ),
        (
            "<?php $a=0;\n$b=<<<'END'\ntext\nEND;\n$c=2;\n$d=3;",
            "text",
            4,
            "replacement",
        ),
    ] {
        let at = text.find(needle).unwrap();
        assert_eq!(
            check(text, at, at + removed, inserted),
            ReparseKind::FileRun,
            "{text}"
        );
    }
}

#[test]
fn file_runs_fall_back_without_two_proven_clean_guards() {
    for (text, needle, removed, inserted) in [
        // The first/last statement have no guard on one side.
        ("<?php $a=0; $b=1; $c=2;", "$a", 2, "$first"),
        ("<?php $a=0; $b=1; $c=2;", "$c", 2, "$last"),
        // Lexical state escapes the trailing guard.
        ("<?php $a=0; $b=1; $c=2; $d=3;", "$b", 0, "/*"),
        (
            "<?php $a=0; $b=1; $c=2; $d=3;",
            "$b",
            0,
            "__halt_compiler();",
        ),
        // Recovery or consumption of an unchanged guard cannot be spliced.
        ("<?php $a=0; $b=1; $c=2; $d=3;", "$b=1;", 5, "if ($flag)"),
        ("<?php $a=0; $b=1; $c=2; $d=3;", "$b=1;", 5, "$b = ;"),
        // A pre-existing parser recovery may depend on the whole file.
        ("<?php $bad=; $a=0; $b=1; $c=2;", "$b", 2, "$new"),
    ] {
        let at = text.find(needle).unwrap();
        // No file run; a tail run to the end of the file (exact by `check`)
        // is still allowed after an unchanged clean guard.
        let kind = check(text, at, at + removed, inserted);
        assert!(
            matches!(kind, ReparseKind::Full | ReparseKind::FileTail),
            "{text}: {kind:?}"
        );
    }
}

/// Typing at the end of a long top-level script (the performance driver's
/// `x` and Backspace) re-parses only the tail after the last unchanged
/// statement, also when the typed text needs parser recovery.
#[test]
fn typing_at_the_end_of_a_script_reparses_the_file_tail() {
    let script: String = std::iter::once("<?php\n".to_string())
        .chain((0..200).map(|i| format!("$value_{i:04} = {i};\n")))
        .collect();
    let end = script.len();
    assert_eq!(check(&script, end, end, "x"), ReparseKind::FileTail);
    let typed = format!("{script}x");
    assert_eq!(check(&typed, end, end + 1, ""), ReparseKind::FileTail);
    assert_eq!(check(&script, end, end, "$y = 1;"), ReparseKind::FileTail);
    assert_eq!(check(&script, end, end, "if ($a) {"), ReparseKind::FileTail);
    // Recovery before the guard may depend on the whole file.
    let broken = script.replacen("$value_0001 = 1;", "$value_0001 = ;", 1);
    let end = broken.len();
    assert_eq!(check(&broken, end, end, "x"), ReparseKind::Full);
    // The first statement has no guard before it.
    assert_eq!(check("<?php $a = 1;", 6, 6, "x"), ReparseKind::Full);
}

/// Random edits near the end of scripts (inside the last statements and
/// after them) give exactly the full parse.
#[test]
fn random_edits_at_the_end_of_scripts_match_full_parses() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let base: String = std::iter::once("<?php\nnamespace App;\nuse Foo\\Bar;\n".to_string())
        .chain((0..40).map(|i| match i % 4 {
            0 => format!("$v{i} = {i};\n"),
            1 => format!("function f{i}($a) {{ return $a + {i}; }}\n"),
            2 => format!("if ($v{i}) {{ echo 'x'; }} else {{ $w = [1, 2]; }}\n"),
            _ => format!("class C{i} {{ public function m() {{}} }}\n"),
        }))
        .collect();
    let mut text = base.clone();
    let mut kinds = std::collections::HashMap::new();
    for _ in 0..2000 {
        let len = text.len();
        let mut start = len - rng.below(len.min(80) + 1);
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (start + rng.below(6)).min(len);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let inserted = match rng.below(3) {
            0 => "",
            _ => SNIPPETS[rng.below(SNIPPETS.len())],
        };
        let kind = check(&text, start, end, inserted);
        *kinds.entry(kind).or_insert(0usize) += 1;
        text.replace_range(start..end, inserted);
        if rng.below(100) == 0 || text.len() > 2 * base.len() {
            text = base.clone();
        }
    }
    assert!(
        kinds.get(&ReparseKind::FileTail).copied().unwrap_or(0) > 100,
        "{kinds:?}"
    );
}

#[test]
fn file_runs_preserve_lexer_options_and_lexical_diagnostics() {
    let text = "<? $before=0; $left=1; $value=2; $right=3; $tail=4; ?>html";
    let options = crate::php::LexOptions {
        short_open_tag: true,
    };
    let old = crate::php::parse_with(text, options);
    let new_text = text.replacen("$value=2", "$value=200", 1);
    let (new, kind) = reparse_text(&old, text, &new_text);
    let full = crate::php::parse_with(&new_text, options);
    assert_eq!(kind, ReparseKind::FileRun);
    assert_eq!(new.green(), full.green());
    assert_eq!(new.errors(), full.errors());
    assert_eq!(new.lexed().options(), options);
    // Even malformed lexical edits (a string opened to the end of the
    // file) retain exact diagnostics, via the file tail.
    let at = text.find("$value").unwrap();
    let bad = format!("{}'{}", &text[..at], &text[at..]);
    let (new, kind) = reparse_text(&old, text, &bad);
    let full = crate::php::parse_with(&bad, options);
    assert_eq!(kind, ReparseKind::FileTail);
    assert_eq!(new.lexed().options(), options);
    assert_eq!(new.green(), full.green());
    assert_eq!(new.errors(), full.errors());
}

#[test]
fn file_run_depth_budget_falls_back_with_exact_full_parse_errors() {
    let text = "<?php $left=0; $value=1; $right=2; $tail=3;";
    let inserted = format!(
        "{}1{}",
        "(".repeat(MAX_DEPTH as usize + 1),
        ")".repeat(MAX_DEPTH as usize + 1)
    );
    let at = text.find("1;").unwrap();
    assert_eq!(check(text, at, at + 1, &inserted), ReparseKind::Full);
}
