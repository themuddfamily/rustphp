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
    // File-level edits parse fully.
    let p = at("function helper");
    assert_eq!(check(SAMPLE, p, p, "$x = 1;\n"), ReparseKind::Full);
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
