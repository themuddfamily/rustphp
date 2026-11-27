//! Heredoc re-indentation, `new Foo()`, anonymous-class braces, Laravel
//! PHPDoc/comment layout and multiline assignment alignment.
use super::*;
use rustphp_settings::php_style::PhpStyle;

fn preset(name: &str) -> PhpStyle {
    PhpStyle::preset(name).expect("preset")
}

fn fmt_with(text: &str, style: &PhpStyle) -> String {
    let once = format_php(text, style).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let twice = format_php(&once, style).unwrap_or_else(|e| panic!("second pass: {e}\n{once}"));
    assert_eq!(once, twice, "not idempotent");
    once
}

#[test]
fn flexible_heredoc_body_and_marker_move_one_level_deeper_than_the_opener() {
    let per = preset("PER Coding Style 2.0");
    let source = "<?php\n\nfunction f()\n{\n    $a = <<<EOT\n      Hello $name\n        nested {$x->y}\n\n      EOT;\n    $b = <<<'N'\n    raw $x\n    N;\n    return $a . $b;\n}\n";
    assert_eq!(
        fmt_with(source, &per),
        "<?php\n\nfunction f()\n{\n    $a = <<<EOT\n        Hello $name\n          nested {$x->y}\n\n        EOT;\n    $b = <<<'N'\n        raw $x\n        N;\n    return $a . $b;\n}\n"
    );
    // A heredoc argument of a chopped call is indented from its own line.
    let call = "<?php\n\nfoo(\n    1,\n    <<<EOT\n    x\n    EOT,\n);\n";
    assert_eq!(
        fmt_with(call, &per),
        "<?php\n\nfoo(\n    1,\n    <<<EOT\n        x\n        EOT,\n);\n"
    );
}

#[test]
fn heredocs_that_cannot_be_reindented_safely_stay_verbatim() {
    let per = preset("PER Coding Style 2.0");
    for source in [
        // Pre-7.3 heredoc: the closing marker at column 0 is part of the syntax.
        "<?php\n\nfunction f()\n{\n    return <<<EOT\n  body\nEOT;\n}\n",
        // Mixed tab/space indentation of the closing marker.
        "<?php\n\nfunction f()\n{\n    return <<<EOT\n \t body\n \t EOT;\n}\n",
        // A body line that is less indented than the marker (not valid PHP
        // for flexible heredocs, but never rewritten).
        "<?php\n\nfunction f()\n{\n    return <<<EOT\n      a\n     b\n      EOT;\n}\n",
        // An LF heredoc body in a CRLF file: re-terminating it would change the value.
        "<?php\r\n\r\nfunction f()\r\n{\r\n    return <<<EOT\n      a\n      EOT;\r\n}\r\n",
        // A lone CR in the body.
        "<?php\n\nfunction f()\n{\n    return <<<EOT\n      a\r      b\n      EOT;\n}\n",
    ] {
        let out = fmt_with(source, &per);
        let body = |s: &str| s[s.find("<<<").unwrap()..s.find("EOT;").unwrap()].to_string();
        assert_eq!(body(&out), body(source), "{out}");
    }
    // A CRLF file's CRLF heredoc is re-indented like an LF one, keeping its endings.
    assert_eq!(
        fmt_with(
            "<?php\r\n\r\nfunction f()\r\n{\r\n    return <<<EOT\r\n      a\r\n      EOT;\r\n}\r\n",
            &per
        ),
        "<?php\r\n\r\nfunction f()\r\n{\r\n    return <<<EOT\r\n        a\r\n        EOT;\r\n}\r\n"
    );
    // PSR-12 does not re-indent heredocs.
    let source = "<?php\n\nfunction f()\n{\n    return <<<EOT\n      a\n      EOT;\n}\n";
    assert_eq!(fmt_with(source, &preset("PSR-12")), source);
}

#[test]
fn heredoc_reindent_respects_ranges_and_formatter_off() {
    let mut per = preset("PER Coding Style 2.0");
    assert!(per.set("FORMATTER_TAGS_ENABLED", "true"));
    let source = "<?php\n\nfunction f()\n{\n    // @formatter:off\n    $a = <<<EOT\n      a\n      EOT;\n    // @formatter:on\n    return $a;\n}\n";
    assert_eq!(fmt_with(source, &per), source);
    let source = "<?php\n\n$a = <<<EOT\n  a\n  EOT;\n$b = <<<EOT\n  b\n  EOT;\n";
    let first = TextRange::new(TextSize::from(7), TextSize::from(30));
    let out = format_php_range(source, &per, first).unwrap();
    assert_eq!(
        out,
        "<?php\n\n$a = <<<EOT\n    a\n    EOT;\n$b = <<<EOT\n  b\n  EOT;\n"
    );
}

#[test]
fn new_without_arguments_gets_parentheses() {
    let psr12 = preset("PSR-12");
    assert_eq!(
        fmt_with(
            "<?php\n\n$a = new Foo;\n$b = new \\App\\Bar;\n$c = new static;\n$d = new $class;\n$e = new Foo(1);\n$f = new class {\n};\n$g = new $a->b;\n$h = new (trim(' A '));\n",
            &psr12
        ),
        "<?php\n\n$a = new Foo();\n$b = new \\App\\Bar();\n$c = new static();\n$d = new $class();\n$e = new Foo(1);\n$f = new class {\n};\n$g = new $a->b;\n$h = new (trim(' A '));\n"
    );
    // PSR-2 predates the rule; the option is off there.
    let source = "<?php\n$a = new Foo;\n";
    assert_eq!(fmt_with(source, &preset("PSR-1/PSR-2")), source);
    // Strings and formatter-off spans are left alone.
    let mut style = preset("PSR-12");
    assert!(style.set("FORMATTER_TAGS_ENABLED", "true"));
    let source = "<?php\n\n$s = \"new Foo\";\n// @formatter:off\n$a = new Foo;\n// @formatter:on\n";
    assert_eq!(fmt_with(source, &style), source);
}

#[test]
fn anonymous_class_braces_follow_their_own_option() {
    let source = "<?php\n\nreturn new class extends Migration\n{\n    public function up(): void\n    {\n        $f = function () {\n            return 1;\n        };\n    }\n};\n";
    assert_eq!(fmt_with(source, &preset("Laravel")), source);
    assert_eq!(
        fmt_with(source, &preset("PER Coding Style 2.0")),
        source.replace("Migration\n{", "Migration {")
    );
}

#[test]
fn laravel_preset_spaces_only_param_tags_and_keeps_config_banners() {
    let laravel = preset("Laravel");
    let source = "<?php\n\nclass User\n{\n    /**\n     * The attributes.\n     *\n     * @var list<string>\n     */\n    protected $fillable = [];\n\n    /**\n     * Get it.\n     *\n     * @param  string  $key\n     * @return array<string, string>\n     *\n     * @throws \\RuntimeException\n     */\n    public function get($key): array\n    {\n        /** @var Application $app */\n        $app = app();\n\n        return [];\n    }\n}\n";
    assert_eq!(fmt_with(source, &laravel), source);
    // Single-spaced @param tags gain Laravel's two spaces; other tags do not.
    let source =
        "<?php\n\n/**\n * @param string $key\n * @return void\n */\nfunction f($key)\n{\n}\n";
    assert_eq!(
        fmt_with(source, &laravel),
        "<?php\n\n/**\n * @param  string  $key\n * @return void\n */\nfunction f($key)\n{\n}\n"
    );
    let config = "<?php\n\nreturn [\n\n    /*\n    |----------------------------------------------------------------------\n    | Application Name\n    |----------------------------------------------------------------------\n    |\n    | This value is the name of your application.\n    |\n    */\n\n    'name' => env('APP_NAME', 'Laravel'),\n\n];\n";
    assert_eq!(fmt_with(config, &laravel), config);
}

#[test]
fn unstarred_block_comments_shift_as_a_whole() {
    let style = preset("PSR-12");
    let source = "<?php\n\nif ($a) {\n  /*\n  | banner\n  |   detail\n  */\n    run();\n}\n";
    assert_eq!(
        fmt_with(source, &style),
        "<?php\n\nif ($a) {\n    /*\n    | banner\n    |   detail\n    */\n    run();\n}\n"
    );
}

#[test]
fn consecutive_assignments_align_across_multiline_values() {
    let mut style = preset("PSR-12");
    assert!(style.set("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"));
    let source = "<?php\n\n$a = 1;\n$long = [\n    'x' => 1,\n];\n$bb = foo(\n    2\n);\n";
    assert_eq!(
        fmt_with(source, &style),
        "<?php\n\n$a    = 1;\n$long = [\n    'x' => 1,\n];\n$bb   = foo(\n    2\n);\n"
    );
    // A target spanning lines still ends the group.
    let source = "<?php\n\n$a = 1;\n$b[\n    0\n] = 2;\n$ccc = 3;\n";
    let out = fmt_with(source, &style);
    assert!(out.contains("$a = 1;\n"), "{out}");
}

#[test]
fn ternary_branches_in_a_hanging_list_are_indented_under_the_condition() {
    let style = preset("PSR-12");
    let source = "<?php\n\nfoo(\n    $ready\n        ? $a\n        : $b\n);\n";
    assert_eq!(fmt_with(source, &style), source);
    let flat = "<?php\n\nfoo(\n    $ready\n    ? $a\n    : $b\n);\n";
    assert_eq!(fmt_with(flat, &style), source);
}

#[test]
fn multi_name_declarations_continue_with_a_continuation_indent() {
    let style = preset("Laravel");
    let source = "<?php\n\nclass A\n{\n    use Concerns\\One,\n        Concerns\\Two,\n        Macroable;\n}\n";
    assert_eq!(fmt_with(source, &style), source);
    let flat = source
        .replace("        Concerns\\Two", "    Concerns\\Two")
        .replace("        Macroable", "    Macroable");
    assert_eq!(fmt_with(&flat, &style), source);
}

#[test]
fn a_lone_rparen_with_return_type_keeps_the_brace_on_its_line() {
    let style = preset("PSR-12");
    let source = "<?php\n\nfunction f(\n    $a,\n    $b\n): int {\n    return 1;\n}\n";
    assert_eq!(fmt_with(source, &style), source);
}

#[test]
fn anonymous_class_argument_parentheses_follow_the_preset() {
    let laravel = "<?php\n\nreturn new class($a) extends Base\n{\n};\n";
    assert_eq!(fmt_with(laravel, &preset("Laravel")), laravel);
    assert_eq!(
        fmt_with(laravel, &preset("PER Coding Style 2.0")),
        "<?php\n\nreturn new class ($a) extends Base {};\n"
    );
}

#[test]
fn a_converted_array_on_its_own_line_indents_its_items() {
    let per = preset("PER Coding Style 2.0");
    let source =
        "<?php\nwp_link_pages(\n\tarray(\n\t\t'before' => 1,\n\t\t'after'  => 2,\n\t)\n);\n";
    assert_eq!(
        fmt_with(source, &per),
        "<?php\n\nwp_link_pages(\n    [\n        'before' => 1,\n        'after' => 2,\n    ],\n);\n"
    );
}

#[test]
fn an_attribute_with_wrapped_arguments_keeps_its_closing_bracket_after_the_paren() {
    for name in ["PSR-12", "PER Coding Style 2.0", "Drupal"] {
        let style = preset(name);
        let source =
            "<?php\n\n#[Constraint(\n  id: 'X',\n  label: 1,\n)]\nclass A\n{\n    public $a;\n}\n";
        let out = fmt_with(source, &style);
        assert!(out.contains(")]\nclass A"), "{name}: {out}");
    }
}

#[test]
fn multiline_match_gets_a_trailing_comma_under_per() {
    let per = preset("PER Coding Style 2.0");
    let source = "<?php\n\n$r = match ($x) {\n    1 => 'a',\n    default => 'b'\n};\n";
    assert_eq!(
        fmt_with(source, &per),
        "<?php\n\n$r = match ($x) {\n    1 => 'a',\n    default => 'b',\n};\n"
    );
    assert_eq!(fmt_with(source, &preset("PSR-12")), source);
    // Single-line matches and blocks are untouched.
    let one = "<?php\n\n$r = match ($x) { 1 => 'a', default => 'b' };\nif ($a) {\n    run();\n}\n";
    assert_eq!(fmt_with(one, &per), one);
}

#[test]
fn trait_uses_are_split_one_per_statement_under_psr12_and_per() {
    let source = "<?php\n\nclass A\n{\n    use Macroable, Concerns\\Reads,\n        Other;\n    use Single;\n    use B, C {\n        B::x insteadof C;\n    }\n\n    public $a;\n}\n";
    let expected = "<?php\n\nclass A\n{\n    use Macroable;\n    use Concerns\\Reads;\n    use Other;\n    use Single;\n    use B, C {\n        B::x insteadof C;\n    }\n\n    public $a;\n}\n";
    assert_eq!(fmt_with(source, &preset("PSR-12")), expected);
    assert_eq!(fmt_with(source, &preset("PER Coding Style 2.0")), expected);
    // Laravel keeps grouped trait uses.
    let laravel = "<?php\n\nclass A\n{\n    use Macroable, Reads;\n}\n";
    assert_eq!(fmt_with(laravel, &preset("Laravel")), laravel);
}

#[test]
fn class_constants_get_public_visibility_under_psr12_and_per() {
    let source = "<?php\n\nenum Suit: string\n{\n    case H = 'h';\n    const Wild = self::H;\n    #[Deprecated]\n    const OLD = 1;\n    final const F = 2;\n    private const P = 3;\n}\n\nconst TOP = 1;\n";
    let out = fmt_with(source, &preset("PER Coding Style 2.0"));
    assert!(out.contains("    public const Wild = self::H;"), "{out}");
    assert!(
        out.contains("    #[Deprecated]\n    public const OLD = 1;"),
        "{out}"
    );
    assert!(out.contains("    final const F = 2;"), "{out}");
    assert!(out.contains("    private const P = 3;"), "{out}");
    assert!(out.contains("\nconst TOP = 1;"), "{out}");
    let laravel = "<?php\n\nclass A\n{\n    const X = 1;\n}\n";
    assert_eq!(fmt_with(laravel, &preset("Laravel")), laravel);
}

#[test]
fn tight_concatenation_never_glues_numbers_into_floats() {
    let laravel = preset("Laravel");
    let source = "<?php\n\n$a = 'v' . 0;\n$b = 1 . $x;\n$c = 0755 . decoct(1);\n$d = 'a' . $b;\n";
    assert_eq!(
        fmt_with(source, &laravel),
        "<?php\n\n$a = 'v' . 0;\n$b = 1 . $x;\n$c = 0755 . decoct(1);\n$d = 'a'.$b;\n"
    );
}

#[test]
fn a_comment_after_the_last_item_is_stable_when_a_trailing_comma_is_added() {
    let per = preset("PER Coding Style 2.0");
    let source = "<?php\n\nclass A\n{\n    public function f()\n    {\n        $str .= implode('', array(\n            self::a($c),\n            \"\\x00\"\n            /*\n            self::b($c)\n            */\n        ));\n    }\n}\n";
    let out = fmt_with(source, &per);
    assert!(
        out.contains("\"\\x00\",\n            /*\n            self::b($c)\n            */\n"),
        "{out}"
    );
}

#[test]
fn tight_concatenation_of_variables_ending_in_digits_stays_tight() {
    let source = "<?php\n\n$a = $x1.'a'.$y2;\n";
    assert_eq!(fmt_with(source, &preset("Laravel")), source);
}

#[test]
fn phpdoc_descriptions_below_their_tag_are_not_aligned() {
    let style = preset("Symfony2");
    let source = "<?php\n\n/**\n * Summary.\n *\n * @param string $route_name\n *   For page-specific help, use the route name.\n * @param \\Drupal\\RouteMatchInterface $route_match\n *   The current route match.\n *\n * @return array\n *   A render array.\n */\nfunction f($route_name, $route_match)\n{\n}\n";
    let out = fmt_with(source, &style);
    assert!(
        out.contains(" *   For page-specific help, use the route name.\n"),
        "{out}"
    );
    assert!(out.contains(" *   A render array.\n"), "{out}");
}
