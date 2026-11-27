use super::*;
use rustphp_settings::php_style::PhpStyle;

fn psr12() -> PhpStyle {
    PhpStyle::preset("PSR-12").expect("preset")
}

fn fmt(text: &str) -> String {
    let style = psr12();
    let once = format_php(text, &style).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let twice = format_php(&once, &style).unwrap_or_else(|e| panic!("second pass: {e}\n{once}"));
    assert_eq!(once, twice, "not idempotent");
    once
}

fn with(pairs: &[(&str, &str)]) -> PhpStyle {
    let mut style = psr12();
    for (k, v) in pairs {
        assert!(style.set(k, v), "{k}");
    }
    style
}

// The PHP formatter must remain usable when Python semantic APIs are absent.
#[cfg(not(feature = "python"))]
#[test]
fn php_formatting_without_python_semantics() {
    assert_eq!(
        fmt("<?php\n$a=$b+$c*2;foo($a,$b);\n"),
        "<?php\n\n$a = $b + $c * 2;\nfoo($a, $b);\n"
    );
}

#[test]
fn spaces_around_operators_and_commas() {
    assert_eq!(
        fmt("<?php\n$a=$b+$c*2;foo($a,$b);\n"),
        "<?php\n\n$a = $b + $c * 2;\nfoo($a, $b);\n"
    );
    assert_eq!(
        fmt("<?php\n$x = !$y && $z ?? 1;\n"),
        "<?php\n\n$x = !$y && $z ?? 1;\n"
    );
    assert_eq!(
        fmt("<?php\n$o -> m ( 1 ) :: C;\n"),
        "<?php\n\n$o->m(1)::C;\n"
    );
    assert_eq!(fmt("<?php\n$s = 'a'.'b';\n"), "<?php\n\n$s = 'a' . 'b';\n");
    assert_eq!(
        fmt("<?php\n$i ++; -- $j; $k = - 1;\n"),
        "<?php\n\n$i++;\n--$j;\n$k = -1;\n"
    );
    assert_eq!(fmt("<?php\n$v = (int)$x;\n"), "<?php\n\n$v = (int) $x;\n");
    assert_eq!(
        fmt("<?php\n$t = $a?$b:$c; $u = $a ?: $b;\n"),
        "<?php\n\n$t = $a ? $b : $c;\n$u = $a ?: $b;\n"
    );
}

#[test]
fn keywords_used_as_names() {
    assert_eq!(
        fmt(
            "<?php\n$a = T::ARRAY;\n$b = $o->list();\n$c = $o->{__FUNCTION__}();\nclass A\n{\n    public function match($x)\n    {\n    }\n}\n"
        ),
        "<?php\n\n$a = T::ARRAY;\n$b = $o->list();\n$c = $o->{__FUNCTION__}();\n\nclass A\n{\n    public function match($x)\n    {\n    }\n}\n"
    );
}

#[test]
fn references_empty_list_items_and_trailing_comments() {
    assert_eq!(
        fmt("<?php\n[, , $c] = $x;\n$r = &$s;\n$a = 1;   // aligned\n"),
        "<?php\n\n[, , $c] = $x;\n$r = &$s;\n$a = 1;   // aligned\n"
    );
}

#[test]
fn multiline_conditions_and_chains() {
    let input = "<?php\nif ($a &&\n$b) {\nf();\n}\nif (\n$a\n|| $b\n) {\nf();\n}\n$x\n->a()\n;\n";
    assert_eq!(
        fmt(input),
        "<?php\n\nif ($a &&\n    $b) {\n    f();\n}\nif (\n    $a\n    || $b\n) {\n    f();\n}\n$x\n    ->a()\n;\n"
    );
}

#[test]
fn aligned_parameters() {
    let style = with(&[
        ("ALIGN_MULTILINE_PARAMETERS", "true"),
        ("METHOD_PARAMETERS_WRAP", "off"),
    ]);
    assert_eq!(
        format_php("<?php\nfunction f($a,\n$b) {\n}\n", &style).unwrap(),
        "<?php\n\nfunction f($a,\n           $b)\n{\n}\n"
    );
    // `) {` joins only when `)` is on its own line (php-cs-fixer
    // `next_line_unless_newline_at_signature_end`).
    assert_eq!(
        format_php("<?php\nfunction f(\n$a,\n$b\n)\n{\n}\n", &style).unwrap(),
        "<?php\n\nfunction f(\n    $a,\n    $b\n) {\n}\n"
    );
}

#[test]
fn associative_array_keys_align_when_enabled() {
    let input = "<?php\n$values = [\n'a' => 1,\n'longer' => 2,\n'bb' => 3,\n];\n";
    let plain = fmt(input);
    assert!(plain.contains("    'a' => 1,"), "{plain}");
    let style = with(&[("ALIGN_KEY_VALUE_PAIRS", "true")]);
    let aligned = format_php(input, &style).unwrap();
    assert!(
        aligned.contains("    'a'      => 1,\n    'longer' => 2,\n    'bb'     => 3,"),
        "{aligned}"
    );
    assert_eq!(format_php(&aligned, &style).unwrap(), aligned);

    let nested = "<?php\n$outer = [\n'a' => [\n'x' => 1,\n'longer' => 2,\n],\n'other' => [\n'alpha' => 3,\n'b' => 4,\n],\n];\n";
    let nested = format_php(nested, &style).unwrap();
    assert!(nested.contains("'x'      => 1"), "{nested}");
    assert!(nested.contains("'b'     => 4"), "{nested}");
    assert_eq!(format_php(&nested, &style).unwrap(), nested);
}

#[test]
fn array_alignment_handles_partial_and_mixed_lists() {
    let style = with(&[("ALIGN_KEY_VALUE_PAIRS", "true")]);
    // Unkeyed items split the list into independently aligned runs.
    let mixed =
        "<?php\n$values = [\n'a' => 1,\n'longer' => 2,\n$plain,\n'x' => 3,\n'yyyy' => 4,\n];\n";
    let out = format_php(mixed, &style).unwrap();
    assert!(
        out.contains("    'a'      => 1,\n    'longer' => 2,\n    $plain,\n    'x'    => 3,\n    'yyyy' => 4,"),
        "{out}"
    );
    assert_eq!(format_php(&out, &style).unwrap(), out);
    // Items sharing a line, or whose key spans lines, are left alone while
    // the remaining consecutive items still align.
    let partial = "<?php\n$values = ['first' => 0,\n'a' => 1,\n'longer' => 2,\n'k'\n=> 3,\n'b' => 4, 'c' => 5,\n];\n";
    let out = format_php(partial, &style).unwrap();
    assert!(out.contains("'a'      => 1,\n    'longer' => 2,"), "{out}");
    assert!(!out.contains("'first'  =>"), "{out}");
    assert!(!out.contains("'b'      =>"), "{out}");
    assert_eq!(format_php(&out, &style).unwrap(), out);
    // A single keyed item between unkeyed ones has nothing to align with.
    let lone = "<?php\n$values = [\n$x,\n'only' => 1,\n$y,\n];\n";
    let out = format_php(lone, &style).unwrap();
    assert!(out.contains("    'only' => 1,"), "{out}");
}

#[test]
fn array_alignment_respects_comments_protected_spans_ranges_and_html() {
    let style = with(&[("ALIGN_KEY_VALUE_PAIRS", "true")]);
    let commented = "<?php\n$values = [\n'a' => 1,\n  // explanation\n'longer' => 2,\n];\n";
    let out = format_php(commented, &style).unwrap();
    // Comment lines between items do not break the aligned run.
    assert!(out.contains("'a'      => 1,"), "{out}");
    assert!(out.contains("    // explanation\n"), "{out}");
    assert_eq!(format_php(&out, &style).unwrap(), out);
    let inside = "<?php\n$values = [\n'a' /* key */ => 1,\n'longer' => 2,\n'bb' => 3,\n];\n";
    let out = format_php(inside, &style).unwrap();
    assert!(out.contains("'a' /* key */ => 1,"), "{out}");
    assert!(out.contains("'longer' => 2,\n    'bb'     => 3,"), "{out}");
    assert_eq!(format_php(&out, &style).unwrap(), out);

    let guarded = "<?php\n$values = [\n// @formatter:off\n'a'    => 1,\n// @formatter:on\n'longer' => 2,\n];\n";
    let out = format_php(guarded, &style).unwrap();
    assert!(out.contains("'a'    => 1,"), "{out}");
    assert_eq!(format_php(&out, &style).unwrap(), out);

    let input = "<?php\n$values = [\n'a' => 1,\n'longer' => 2,\n];\n";
    let start = input.find("'a'").unwrap() as u32;
    let end = input.find("1,").unwrap() as u32 + 2;
    let partial =
        format_php_range(input, &style, TextRange::new(start.into(), end.into())).unwrap();
    assert!(!partial.contains("'a'      =>"), "{partial}");
    let open = input.find('[').unwrap() as u32;
    let close = input.find(']').unwrap() as u32 + 1;
    let full = format_php_range(input, &style, TextRange::new(open.into(), close.into())).unwrap();
    assert!(full.contains("'a'      => 1"), "{full}");

    let mixed = "<div  class = 'x'><?php $values=[\n'a'=>1,\n'longer'=>2,\n]; ?></div>";
    let out = format_php(mixed, &style).unwrap();
    assert!(out.contains("<div class='x'>"), "{out}");
    assert!(!out.contains("'a'      =>"), "{out}");

    let crlf = input.replace('\n', "\r\n");
    let out = format_php(&crlf, &style).unwrap();
    assert!(out.contains("'a'      => 1,\r\n"), "{out}");
    assert_eq!(format_php(&out, &style).unwrap(), out);
}

#[test]
fn chop_down_argument_and_parameter_lists() {
    // PSR-12: a list split across lines gets one item per line.
    assert_eq!(
        fmt("<?php\nfoo(\n$a, $b,\n$c);\nfunction f($a,\n$b) {\n}\n"),
        "<?php\n\nfoo(\n    $a,\n    $b,\n    $c\n);\n\nfunction f(\n    $a,\n    $b\n) {\n}\n"
    );
    // Lists past the right margin are chopped too; short ones stay.
    let long = format!("<?php\nfoo(${}, $b);\nbar($x, $y);\n", "a".repeat(120));
    let out = fmt(&long);
    assert!(out.contains("foo(\n    $aaaa"), "{out}");
    assert!(out.contains("bar($x, $y);"), "{out}");
    let trailing = with(&[("COMMA_AFTER_LAST_ARGUMENT", "true")]);
    assert_eq!(
        format_php("<?php\nfoo(\n$a\n);\n", &trailing).unwrap(),
        "<?php\n\nfoo(\n    $a,\n);\n"
    );
}

#[test]
fn normal_wrap_fills_long_calls_parameters_and_arrays() {
    let style = with(&[
        ("RIGHT_MARGIN", "22"),
        ("CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", "false"),
        ("CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", "false"),
        ("METHOD_PARAMETERS_LPAREN_ON_NEXT_LINE", "false"),
        ("METHOD_PARAMETERS_RPAREN_ON_NEXT_LINE", "false"),
        ("CALL_PARAMETERS_WRAP", "normal"),
        ("METHOD_PARAMETERS_WRAP", "normal"),
        ("ARRAY_INITIALIZER_WRAP", "normal"),
    ]);
    let input = "<?php\nfoo($alpha, $beta, $gamma, $delta);\nfunction build($alpha, $beta, $gamma, $delta) {}\n$values = [$alpha, $beta, $gamma, $delta];\n";
    let output = format_php(input, &style).unwrap();
    assert!(
        output.contains("foo($alpha, $beta,\n    $gamma, $delta)"),
        "{output}"
    );
    assert!(
        output.contains("function build($alpha,\n    $beta, $gamma,\n    $delta)"),
        "{output}"
    );
    assert!(
        output.contains("[$alpha,\n    $beta, $gamma,\n    $delta]"),
        "{output}"
    );
    assert_eq!(format_php(&output, &style).unwrap(), output);
}

#[test]
fn normal_wrap_keeps_comments_control_regions_ranges_and_html() {
    let style = with(&[
        ("RIGHT_MARGIN", "22"),
        ("CALL_PARAMETERS_WRAP", "normal"),
        ("CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", "false"),
        ("CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", "false"),
    ]);
    let input = "<?php\n// @formatter:off\nfoo($alpha,  $beta, $gamma, $delta);\n// @formatter:on\nfoo($alpha, /* note */ $beta, $gamma);\nfoo($alpha, $beta, $gamma, $delta);\n";
    let output = format_php(input, &style).unwrap();
    assert!(
        output.contains("foo($alpha,  $beta, $gamma, $delta);"),
        "{output}"
    );
    assert!(
        output.contains("foo($alpha, /* note */\n    $beta, $gamma);"),
        "{output}"
    );
    assert!(
        output.contains("foo($alpha, $beta,\n    $gamma, $delta);"),
        "{output}"
    );
    assert_eq!(format_php(&output, &style).unwrap(), output);

    let input = "<?php\n$before=1;\nfoo($alpha, $beta, $gamma, $delta);\n$after=2;\n";
    let start = input.find("foo(").unwrap() as u32;
    let end = input.find("$delta);").unwrap() as u32 + "$delta);".len() as u32;
    let range = TextRange::new(start.into(), end.into());
    let output = format_php_range(input, &style, range).unwrap();
    assert!(output.contains("$before=1;"), "{output}");
    assert!(output.contains("$after=2;"), "{output}");
    assert!(output.contains("$beta,\n    $gamma, $delta"), "{output}");

    // Normal fill owns a complete list, never an arbitrary subset of arguments.
    let partial_start = input.find("$gamma").unwrap() as u32;
    let partial_end = input.find("$delta").unwrap() as u32 + "$delta".len() as u32;
    let partial = format_php_range(
        input,
        &style,
        TextRange::new(partial_start.into(), partial_end.into()),
    )
    .unwrap();
    assert!(
        partial.contains("foo($alpha, $beta, $gamma, $delta);"),
        "{partial}"
    );
    assert!(partial.contains("$after=2;"), "{partial}");

    let mixed = "<div  class = 'x'><?php foo($alpha, $beta, $gamma, $delta); ?></div>";
    let output = format_php(mixed, &style).unwrap();
    assert!(output.contains("<div class='x'>"), "{output}");
    assert!(
        output.contains("foo($alpha, $beta, $gamma, $delta)"),
        "{output}"
    );
}

#[test]
fn new_line_after_opening_tag() {
    assert_eq!(fmt("<?php return [1];\n"), "<?php\n\nreturn [1];\n");
}

#[test]
fn braces_and_indentation() {
    let input = "<?php\nnamespace App;\nclass A extends B implements C {\npublic function f(int $a):?int {\nif($a){return 1;}else{return 2;}\n}\n}\n";
    assert_eq!(
        fmt(input),
        "<?php\n\nnamespace App;\n\nclass A extends B implements C\n{\n    public function f(int $a): ?int\n    {\n        if ($a) {\n            return 1;\n        } else {\n            return 2;\n        }\n    }\n}\n"
    );
}

#[test]
fn elseif_style_converts_only_regular_if_chains() {
    let source = "<?php\nif ($a) { one(); } else if ($b) { two(); } else if ($c) { three(); } else { four(); }\n";
    let combined = fmt(source);
    assert!(combined.contains("} elseif ($b) {"), "{combined}");
    assert!(combined.contains("} elseif ($c) {"), "{combined}");
    assert!(!combined.contains("else if"), "{combined}");

    let separate = with(&[("ELSE_IF_STYLE", "separate")]);
    let split = format_php(&combined, &separate).unwrap();
    assert!(split.contains("} else if ($b) {"), "{split}");
    assert!(split.contains("} else if ($c) {"), "{split}");
    assert_eq!(format_php(&split, &separate).unwrap(), split);
    assert_eq!(fmt(&split), combined);

    let tight = with(&[("SPACE_BEFORE_IF_PARENTHESES", "false")]);
    let tight_output = format_php(source, &tight).unwrap();
    assert!(tight_output.contains("elseif($b)"), "{tight_output}");
    assert_eq!(format_php(&tight_output, &tight).unwrap(), tight_output);

    let unchanged = with(&[("ELSE_IF_STYLE", "as_is")]);
    assert!(format_php(source, &unchanged)
        .unwrap()
        .contains("else if ($b)"));
    assert!(format_php(&combined, &unchanged)
        .unwrap()
        .contains("elseif ($b)"));

    let alt = "<?php\nif ($a): one(); elseif ($b): two(); endif;\n";
    let alt_out = format_php(alt, &separate).unwrap();
    assert!(alt_out.contains("elseif ($b):"), "{alt_out}");
}

#[test]
fn elseif_style_respects_comments_control_ranges_crlf_and_html() {
    let commented = "<?php\nif ($a) {} else /* keep */ if ($b) {}\n";
    let out = fmt(commented);
    assert!(out.contains("/* keep */"), "{out}");
    assert!(!out.contains("elseif"), "{out}");

    let guarded = "<?php\n// @formatter:off\nif($a){} else if($b){}\n// @formatter:on\nif ($c) {} else if ($d) {}\n";
    let out = fmt(guarded);
    assert!(out.contains("if($a){} else if($b){}"), "{out}");
    assert!(out.contains("elseif ($d)"), "{out}");

    let source = "<?php\nif ($a) {} else if ($b) {}\n";
    let if_at = source.find("else if").unwrap() as u32 + 5;
    let partial = format_php_range(
        source,
        &psr12(),
        TextRange::new(if_at.into(), (if_at + 2).into()),
    )
    .unwrap();
    assert!(partial.contains("else if ($b)"), "{partial}");
    let else_at = source.find("else if").unwrap() as u32;
    let full = format_php_range(
        source,
        &psr12(),
        TextRange::new(else_at.into(), (if_at + 2).into()),
    )
    .unwrap();
    assert!(full.contains("elseif ($b)"), "{full}");

    let crlf = source.replace('\n', "\r\n");
    let out = fmt(&crlf);
    assert!(out.contains("elseif ($b)"), "{out}");
    assert!(out.contains("\r\n"), "{out}");

    let mixed = "<div  class = 'x'><?php if ($a) {} else if ($b) {} ?></div>";
    let out = fmt(mixed);
    assert!(out.contains("<div class='x'>"), "{out}");
    assert!(out.contains("else if ($b)"), "{out}");
}

#[test]
fn closures_arrays_and_continuation() {
    let input = "<?php\n$f = function($x) use($y){\nreturn $x;\n};\n$a = [\n1,\n2\n];\n$b = $c\n->d()\n->e();\n";
    assert_eq!(
        fmt(input),
        "<?php\n\n$f = function ($x) use ($y) {\n    return $x;\n};\n$a = [\n    1,\n    2\n];\n$b = $c\n    ->d()\n    ->e();\n"
    );
}

#[test]
fn switch_and_alternative_syntax() {
    let input = "<?php\nswitch ($a) {\ncase 1:\nfoo();\nbreak;\ndefault:\nbar();\n}\nif ($a):\nfoo();\nelse:\nbar();\nendif;\n";
    assert_eq!(
        fmt(input),
        "<?php\n\nswitch ($a) {\n    case 1:\n        foo();\n        break;\n    default:\n        bar();\n}\nif ($a):\n    foo();\nelse:\n    bar();\nendif;\n"
    );
}

#[test]
fn comments_are_kept_and_doc_comments_reindented() {
    let input =
        "<?php\nclass A\n{\n/**\n   * Doc.\n   */\npublic $a; // trailing   \n  # hash\n}\n";
    let style = with(&[("KEEP_FIRST_COLUMN_COMMENT", "false")]);
    let output = format_php(input, &style).unwrap();
    assert_eq!(format_php(&output, &style).unwrap(), output);
    assert_eq!(
        output,
        "<?php\n\nclass A\n{\n    /**\n     * Doc.\n     */\n    public $a; // trailing\n    # hash\n}\n"
    );
}

#[test]
fn phpdoc_blank_line_before_tags_is_opt_in_and_idempotent() {
    let input = "<?php\n/**\n * Summary.\n * @param int $value\n * @return int\n */\nfunction value(int $value): int { return $value; }\n";
    let plain = fmt(input);
    assert!(plain.contains("* Summary.\n * @param"), "{plain}");
    let style = with(&[("PHPDOC_BLANK_LINE_BEFORE_TAGS", "true")]);
    let output = format_php(input, &style).unwrap();
    assert!(
        output.contains("* Summary.\n *\n * @param int $value\n * @return int"),
        "{output}"
    );
    assert_eq!(format_php(&output, &style).unwrap(), output);
    let already = input.replace("* Summary.\n * @param", "* Summary.\n *\n * @param");
    let output = format_php(&already, &style).unwrap();
    assert!(output.contains("* Summary.\n *\n * @param"), "{output}");
    assert!(
        !output.contains("* Summary.\n *\n *\n * @param"),
        "{output}"
    );
    let tags_only = "<?php\n/**\n * @param int $value\n */\nfunction f(int $value) {}\n";
    assert!(!format_php(tags_only, &style)
        .unwrap()
        .contains("/**\n *\n * @param"));
}

#[test]
fn phpdoc_tag_separator_respects_comments_ranges_crlf_and_html() {
    let style = with(&[("PHPDOC_BLANK_LINE_BEFORE_TAGS", "true")]);
    let input = "<?php\n/**\n * Summary.\n * @param int $value\n */\nfunction f(int $value) {}\n";
    let start = input.find("@param").unwrap() as u32;
    let partial = format_php_range(
        input,
        &style,
        TextRange::new(start.into(), (start + 6).into()),
    )
    .unwrap();
    assert_eq!(partial, input);
    let open = input.find("/**").unwrap() as u32;
    let close = input.find("*/").unwrap() as u32 + 2;
    let full = format_php_range(input, &style, TextRange::new(open.into(), close.into())).unwrap();
    assert!(full.contains("* Summary.\n *\n * @param"), "{full}");

    let guarded = "<?php\n// @formatter:off\n/**\n * Keep.\n * @return int\n */\n// @formatter:on\n/**\n * Add.\n * @return int\n */\nfunction f(): int { return 1; }\n";
    let output = format_php(guarded, &style).unwrap();
    assert!(output.contains("* Keep.\n * @return"), "{output}");
    assert!(output.contains("* Add.\n *\n * @return"), "{output}");
    assert_eq!(format_php(&output, &style).unwrap(), output);

    let crlf = input.replace('\n', "\r\n");
    let output = format_php(&crlf, &style).unwrap();
    assert!(output.contains("* Summary.\r\n *\r\n * @param"), "{output}");
    assert_eq!(format_php(&output, &style).unwrap(), output);

    let mixed = "<div  class = 'x'><?php /**\n * Summary.\n * @return int\n */\nfunction f(): int { return 1; } ?></div>";
    let output = format_php(mixed, &style).unwrap();
    assert!(output.contains("<div class='x'>"), "{output}");
    assert!(!output.contains("* Summary.\n *\n * @return"), "{output}");
}

#[test]
fn blank_lines_are_capped_and_methods_separated() {
    let input = "<?php\nclass A\n{\n    public function a()\n    {\n    }\n    public function b()\n    {\n\n\n\n        x();\n    }\n}\n";
    let out = fmt(input);
    assert!(out.contains("    }\n\n    public function b()"), "{out}");
    assert!(out.contains("    {\n        x();"), "{out}");
}

#[test]
fn formatter_control_comments_preserve_code_and_trivia() {
    let input =
        "<?php\n$a=1;\n// @formatter:off  \n  $b =ARRAY(1, TRUE);  \n\n// @formatter:on  \n$c=3;\n";
    let output = fmt(input);
    assert_eq!(
        output,
        "<?php\n\n$a = 1;\n// @formatter:off  \n  $b =ARRAY(1, TRUE);  \n\n// @formatter:on  \n$c = 3;\n"
    );
    let off = input.find("// @formatter:off").unwrap() as u32;
    let on = input.find("// @formatter:on").unwrap() as u32;
    let on_end = on + "// @formatter:on  ".len() as u32;
    let edits = php_format_edits(input, &psr12(), None).unwrap();
    assert!(edits
        .iter()
        .all(|edit| edit.range.end() <= off.into() || edit.range.start() >= on_end.into()));
}

#[test]
fn formatter_control_comments_handle_unclosed_regions_and_crlf() {
    let input = "<?php\r\n$a=1;\r\n// @formatter:off\r\n  $b=  2;\r\n\r\n";
    assert_eq!(
        fmt(input),
        "<?php\r\n\r\n$a = 1;\r\n// @formatter:off\r\n  $b=  2;\r\n\r\n"
    );
    let fake = "<?php\n$s='// @formatter:off';\n$a=1;\n// @formatter:on\n$b=2;\n";
    let out = fmt(fake);
    assert!(out.contains("$a = 1;"), "{out}");
    assert!(out.contains("$b = 2;"), "{out}");
}

#[test]
fn formatter_control_comments_do_not_split_array_conversion() {
    let style = with(&[("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true")]);
    let input =
        "<?php\n$a = array(1,\n// @formatter:off\n  2,\n// @formatter:on\n3);\n$b = array(4);\n";
    let output = format_php(input, &style).unwrap();
    assert!(output.contains("array(1,"), "{output}");
    assert!(
        output.contains("// @formatter:off\n  2,\n// @formatter:on"),
        "{output}"
    );
    assert!(output.contains("$b = [4];"), "{output}");
    assert_eq!(format_php(&output, &style).unwrap(), output);
}

#[test]
fn strings_and_heredocs_are_untouched() {
    let input = "<?php\n$a = \"x  {$b [ 1 ]}  y\";\n$h = <<<EOT\n  a  =  b\n    {$c}\nEOT;\n";
    assert_eq!(fmt(input), format!("<?php\n\n{}", &input[6..]));
}

#[test]
fn mixed_html_is_formatted_conservatively() {
    let input = "<html>\n<?php if($a){ ?>\n  <b><?=$x?></b>\n<?php } ?>\n</html>\n";
    let out = fmt(input);
    assert_eq!(
        out,
        "<html>\n<?php if ($a) { ?>\n  <b><?=$x?></b>\n<?php } ?>\n</html>\n"
    );
}

#[test]
fn mixed_html_delegates_complete_fragments_without_changing_text() {
    let input = "<div  class = \"card\"> a  <span title = 'π > 1'> b </span></div>\n<?php $n=1; ?>\n<section  data-id = '2'> c  </section>\n";
    let output = fmt(input);
    assert_eq!(
        output,
        "<div class=\"card\"> a  <span title='π > 1'> b </span></div>\n<?php $n = 1; ?>\n<section data-id='2'> c  </section>\n"
    );
    assert_ne!(
        fingerprint(&rustphp_syntax::php::parse(input).syntax_node()),
        fingerprint(&rustphp_syntax::php::parse(&output).syntax_node())
    );
}

#[test]
fn mixed_html_keeps_split_tags_raw_text_and_template_fragments() {
    let input = "<div class = \"<?= $name ?>\"  data-x = 'a'> text </div>\n<script> const x= <?php echo $x; ?>; </script>\n<?php $n=1; ?>\n<p>{{ name }}</p>";
    let output = fmt(input);
    assert!(
        output.contains("<div class = \"<?= $name ?>\"  data-x = 'a'> text </div>"),
        "{output}"
    );
    assert!(output.contains("<script> const x="), "{output}");
    assert!(output.contains("; </script>"), "{output}");
    assert!(output.contains("<p>{{ name }}</p>"), "{output}");
    assert!(output.contains("$n = 1;"), "{output}");
}

#[test]
fn mixed_html_edits_respect_ranges_crlf_and_formatter_control() {
    let source = "<div  class = 'x'> A  </div>\r\n<?php $x=1; ?>\r\n";
    let start = source.find("class").unwrap() as u32;
    let range = TextRange::new(start.into(), (start + 5).into());
    assert_eq!(format_php_range(source, &psr12(), range).unwrap(), source);
    let output = fmt(source);
    assert_eq!(output, "<div class='x'> A  </div>\r\n<?php $x = 1; ?>\r\n");
    let guarded = "<?php // @formatter:off ?>\n<div  class = 'x'> A  </div>\n<?php // @formatter:on ?>\n<section  class = 'y'> B </section>\n";
    let output = fmt(guarded);
    assert!(output.contains("<div  class = 'x'> A  </div>"), "{output}");
    assert!(
        output.contains("<section class='y'> B </section>"),
        "{output}"
    );
}

#[test]
fn conversions() {
    let style = with(&[
        ("FORCE_SHORT_DECLARATION_ARRAY_STYLE", "true"),
        ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
    ]);
    let out = format_php(
        "<?php\n$a = ARRAY(1, TRUE, Null);\n$b = array(\n1\n);\nIF ($a) {}\n",
        &style,
    )
    .unwrap();
    assert_eq!(
        out,
        "<?php\n\n$a = [1, true, null];\n$b = [\n    1,\n];\nif ($a) {\n}\n"
    );
    let upper = with(&[
        ("UPPER_CASE_BOOLEAN_CONST", "true"),
        ("LOWER_CASE_BOOLEAN_CONST", "false"),
    ]);
    assert_eq!(
        format_php("<?php\nf(true);\n", &upper).unwrap(),
        "<?php\n\nf(TRUE);\n"
    );
}

#[test]
fn brace_style_options() {
    let style = with(&[
        ("CLASS_BRACE_STYLE", "end_of_line"),
        ("BRACE_STYLE", "next_line"),
        ("ELSE_ON_NEW_LINE", "true"),
    ]);
    let out = format_php(
        "<?php\nclass A\n{\n}\nif ($a) {\nf();\n} else {\ng();\n}\n",
        &style,
    )
    .unwrap();
    assert_eq!(
        out,
        "<?php\n\nclass A {\n}\n\nif ($a)\n{\n    f();\n}\nelse\n{\n    g();\n}\n"
    );
}

#[test]
fn tabs_and_indent_size() {
    let style = with(&[("USE_TAB_CHARACTER", "true")]);
    assert_eq!(
        format_php("<?php\nfunction f()\n{\nreturn 1;\n}\n", &style).unwrap(),
        "<?php\n\nfunction f()\n{\n\treturn 1;\n}\n"
    );
    let two = with(&[("INDENT_SIZE", "2")]);
    assert_eq!(
        format_php("<?php\nfunction f()\n{\nreturn 1;\n}\n", &two).unwrap(),
        "<?php\n\nfunction f()\n{\n  return 1;\n}\n"
    );
}

#[test]
fn crlf_is_kept() {
    let out = format_php("<?php\r\nif($a){\r\nf();\r\n}\r\n", &psr12()).unwrap();
    assert_eq!(out, "<?php\r\n\r\nif ($a) {\r\n    f();\r\n}\r\n");
}

#[test]
fn syntax_errors_are_refused() {
    assert!(matches!(
        format_php("<?php\nif ($a {\n", &psr12()),
        Err(PhpFormatError::Syntax { .. })
    ));
}

#[test]
fn range_formatting_only_touches_the_range() {
    let text = "<?php\n$a=1;\n$b=2;\n$c=3;\n";
    let start = text.find("$b").unwrap() as u32;
    let range = TextRange::new(start.into(), (start + 4).into());
    assert_eq!(
        format_php_range(text, &psr12(), range).unwrap(),
        "<?php\n$a=1;\n$b = 2;\n$c=3;\n"
    );
}

#[test]
fn on_type_reindents_the_line() {
    let text = "<?php\nif ($a) {\nf();\n}\n";
    let offset = text.find("f();").unwrap() as u32 + 4;
    let edits = php_on_type_edits(text, &psr12(), offset.into()).expect("edits");
    assert_eq!(apply(text, &edits), "<?php\nif ($a) {\n    f();\n}\n");
}

#[test]
fn on_type_closing_brace_formats_the_construct_it_closes() {
    let text = "<?php\nfunction f($a)\n{\nif($a){foo();}\n$b=1;\n}\n";
    let offset = text.find("foo();}").unwrap() as u32 + 7;
    let edits = php_on_type_edits(text, &psr12(), offset.into()).expect("edits");
    assert_eq!(
        apply(text, &edits),
        "<?php\nfunction f($a)\n{\n    if ($a) {\n        foo();\n    }\n$b=1;\n}\n"
    );
    // A multi-line block typed closed is re-indented from its opening line.
    let text = "<?php\nif($a){\nfoo();\n}\n$b=1;\n";
    let offset = text.rfind('}').unwrap() as u32 + 1;
    let edits = php_on_type_edits(text, &psr12(), offset.into()).expect("edits");
    assert_eq!(
        apply(text, &edits),
        "<?php\nif ($a) {\n    foo();\n}\n$b=1;\n"
    );
}

#[test]
fn fingerprint_ignores_whitespace_only() {
    let a = rustphp_syntax::php::parse("<?php $a=[1,2];");
    let b = rustphp_syntax::php::parse("<?php\n$a = array(1, 2,);");
    assert_eq!(fingerprint(&a.syntax_node()), fingerprint(&b.syntax_node()));
    let c = rustphp_syntax::php::parse("<?php $a=[1,3];");
    assert_ne!(fingerprint(&a.syntax_node()), fingerprint(&c.syntax_node()));
}

// ----- Optimize Imports -----------------------------------------------------

#[test]
fn optimize_imports_removes_unused_and_sorts() {
    let text = "<?php\nnamespace App;\n\nuse Zed\\Z;\nuse function Foo\\bar, Foo\\unused;\nuse Acme\\{B, C as D};\nuse Unused\\Thing;\nuse const Foo\\X;\nuse Acme\\Doc;\n\n/** @var Doc $d */\nnew Z(D::f(), X, bar());\nfunction g(B $b) {}\n";
    let out = optimize_php_imports(text, &psr12()).unwrap();
    assert_eq!(
        out,
        "<?php\nnamespace App;\n\nuse Acme\\{B, C as D};\nuse Acme\\Doc;\nuse Zed\\Z;\n\nuse function Foo\\bar;\n\nuse const Foo\\X;\n\n/** @var Doc $d */\nnew Z(D::f(), X, bar());\nfunction g(B $b) {}\n"
    );
    let unused = unused_php_imports(text);
    let names: Vec<&str> = unused.iter().map(|r| &text[*r]).collect();
    assert_eq!(names, ["Foo\\unused", "Unused\\Thing"]);
}

#[test]
fn optimize_imports_drops_an_empty_block() {
    let text = "<?php\n\nuse A\\B;\nuse C\\D;\n\necho 1;\n";
    assert_eq!(
        optimize_php_imports(text, &psr12()).unwrap(),
        "<?php\n\necho 1;\n"
    );
}

#[test]
fn optimize_imports_keeps_blocks_with_comments() {
    let text = "<?php\nuse B\\B; // keep\nuse A\\A;\n";
    assert_eq!(optimize_php_imports(text, &psr12()).unwrap(), text);
}

#[test]
fn optimize_imports_per_braced_namespace() {
    let text = "<?php\nnamespace A {\n    use X\\Y;\n    use X\\Unused;\n    new Y();\n}\nnamespace B {\n    use X\\Y;\n}\n";
    assert_eq!(
        optimize_php_imports(text, &psr12()).unwrap(),
        "<?php\nnamespace A {\n    use X\\Y;\n    new Y();\n}\nnamespace B {\n}\n"
    );
}

#[test]
fn optimize_imports_honours_every_option() {
    let text = "<?php\nnamespace App;\n\nuse \\Zed\\Z;\nuse function Foo\\bar;\nuse Acme\\Longer\\Name;\nuse Unused\\Thing;\nuse const Foo\\X;\n\nnew Z(new Name(), X, bar());\n";
    let mut style = psr12();
    // By length, no grouping, keep unused, add the leading slash.
    style.set("IMPORTS_SORT_ALGORITHM", "length");
    style.set("IMPORTS_GROUP_BY_TYPE", "false");
    style.set("IMPORTS_REMOVE_UNUSED", "false");
    style.set("IMPORTS_ADD_LEADING_SLASH", "true");
    assert_eq!(
        optimize_php_imports(text, &style).unwrap(),
        "<?php\nnamespace App;\n\nuse const \\Foo\\X;\nuse \\Zed\\Z;\nuse function \\Foo\\bar;\nuse \\Unused\\Thing;\nuse \\Acme\\Longer\\Name;\n\nnew Z(new Name(), X, bar());\n"
    );
    // Grouped with two blank lines between groups, slashes kept as written.
    let mut style = psr12();
    style.set("BLANK_LINES_BETWEEN_IMPORTS", "2");
    style.set("IMPORTS_REMOVE_LEADING_SLASH", "false");
    assert_eq!(
        optimize_php_imports(text, &style).unwrap(),
        "<?php\nnamespace App;\n\nuse Acme\\Longer\\Name;\nuse \\Zed\\Z;\n\n\nuse function Foo\\bar;\n\n\nuse const Foo\\X;\n\nnew Z(new Name(), X, bar());\n"
    );
    // No blank line between groups, no sorting (declaration order kept).
    let mut style = psr12();
    style.set("IMPORTS_BLANK_LINE_BETWEEN_GROUPS", "false");
    style.set("IMPORTS_SORT_ALGORITHM", "none");
    assert_eq!(
        optimize_php_imports(text, &style).unwrap(),
        "<?php\nnamespace App;\n\nuse Zed\\Z;\nuse Acme\\Longer\\Name;\nuse function Foo\\bar;\nuse const Foo\\X;\n\nnew Z(new Name(), X, bar());\n"
    );
}

// ----- Rearrange -------------------------------------------------------------

#[test]
fn rearrange_orders_members_and_keeps_comments() {
    let text = "<?php\nclass A\n{\n    public function b() {}\n\n    /** Doc. */\n    private $p; // note\n\n    const C = 1;\n\n    public function __construct() {}\n    use T;\n}\n";
    let out = rearrange_php(text, &psr12()).unwrap();
    let order: Vec<usize> = [
        "use T;",
        "const C",
        "private $p; // note",
        "__construct",
        "function b",
    ]
    .iter()
    .map(|needle| {
        out.find(needle)
            .unwrap_or_else(|| panic!("{needle}\n{out}"))
    })
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{out}");
    assert!(out.contains("/** Doc. */\n    private $p;"), "{out}");
    // Already arranged: no change.
    assert_eq!(rearrange_php(&out, &psr12()).unwrap(), out);
}

// ----- Corpus and PSR-12 golden checks ---------------------------------------

/// Idempotence and parse-equivalence over the laravel / symfony corpus
/// (`RUSTPHP_PHP_CORPUS`, default `/tmp/rustpy-work/tmp/phpcorpus`, list
/// `fw.list`; `RUSTPHP_PHP_CORPUS_LIMIT` files at most).
#[test]
#[ignore = "needs the PHP framework corpus"]
fn corpus_idempotent_and_equivalent() {
    let root =
        std::env::var("RUSTPHP_PHP_CORPUS").unwrap_or("/tmp/rustpy-work/tmp/phpcorpus".into());
    let list = std::fs::read_to_string(format!("{root}/fw.list")).expect("fw.list");
    let limit: usize = std::env::var("RUSTPHP_PHP_CORPUS_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let styles = [
        ("PSR-12", psr12()),
        ("Laravel", PhpStyle::preset("Laravel").unwrap()),
        ("Drupal", PhpStyle::preset("Drupal").unwrap()),
    ];
    let (mut files, mut refused, mut unsafe_, mut unstable, mut changed) = (0, 0, 0, 0, 0);
    let mut failures = Vec::new();
    for (i, path) in list.lines().take(limit).enumerate() {
        let Ok(text) = std::fs::read_to_string(format!("{root}/{path}")) else {
            continue;
        };
        files += 1;
        let (name, style) = &styles[i % styles.len()];
        // Optimize Imports and Rearrange Code must keep the file parseable.
        for (what, result) in [
            ("imports", optimize_php_imports(&text, style)),
            ("arrange", rearrange_php(&text, style)),
        ] {
            if let Ok(out) = result {
                if !rustphp_syntax::php::parse(&out).ok() {
                    unsafe_ += 1;
                    if failures.len() < 20 {
                        failures.push(format!("{what} broke {path}"));
                    }
                }
            }
        }
        match format_php(&text, style) {
            Err(PhpFormatError::Syntax { .. }) => refused += 1,
            Err(PhpFormatError::Unsafe(e)) => {
                unsafe_ += 1;
                if failures.len() < 20 {
                    failures.push(format!("unsafe {path} [{name}]: {e}"));
                }
            }
            Ok(once) => {
                changed += usize::from(once != text);
                match format_php(&once, style) {
                    Ok(twice) if twice == once => {}
                    other => {
                        unstable += 1;
                        if failures.len() < 20 {
                            let detail = match other {
                                Ok(twice) => {
                                    let line = once
                                        .lines()
                                        .zip(twice.lines())
                                        .position(|(a, b)| a != b)
                                        .unwrap_or(0);
                                    format!(
                                        "line {}: {:?} → {:?}",
                                        line + 1,
                                        once.lines().nth(line),
                                        twice.lines().nth(line)
                                    )
                                }
                                Err(e) => e.to_string(),
                            };
                            failures.push(format!("unstable {path} [{name}]: {detail}"));
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "corpus: {files} files, {changed} reformatted, {refused} refused (syntax), {unsafe_} unsafe, {unstable} not idempotent"
    );
    for f in &failures {
        eprintln!("  {f}");
    }
    assert!(files > 0);
    assert_eq!(unsafe_ + unstable, 0, "{failures:#?}");
}

/// PSR-12 golden snippets: `tests/php_psr12/<name>.php` formatted with the
/// PSR-12 preset vs `<name>.expected.php` (php-cs-fixer `--rules=@PSR12`
/// output). Reports the agreement rate; known differences are listed in
/// `tests/php_psr12/KNOWN_DIFFERENCES`.
#[test]
fn psr12_golden_agreement() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/php_psr12");
    let known = std::fs::read_to_string(dir.join("KNOWN_DIFFERENCES")).unwrap_or_default();
    let known: Vec<&str> = known
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|l| !l.starts_with('#'))
        .collect();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixtures")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".php") && !n.ends_with(".expected.php"))
        .collect();
    names.sort();
    let (mut agree, mut total) = (0, 0);
    let mut unexpected = Vec::new();
    for name in &names {
        let input = std::fs::read_to_string(dir.join(name)).unwrap();
        let expected =
            std::fs::read_to_string(dir.join(name.replace(".php", ".expected.php"))).unwrap();
        let out = format_php(&input, &psr12()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            format_php(&out, &psr12()).unwrap(),
            out,
            "{name}: not idempotent"
        );
        total += 1;
        let stem = name.trim_end_matches(".php");
        if out == expected {
            agree += 1;
            assert!(
                !known.contains(&stem),
                "{name} now agrees; remove it from KNOWN_DIFFERENCES"
            );
        } else if !known.contains(&stem) {
            unexpected.push(format!(
                "{name}:\n--- ours\n{out}--- php-cs-fixer\n{expected}"
            ));
        }
    }
    eprintln!("PSR-12 agreement with php-cs-fixer: {agree}/{total}");
    assert!(total > 0);
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

/// PER-CS 2.0 conformance: `tests/php_per_cs/<case>.php` formatted with the
/// "PER Coding Style 2.0" preset vs `<case>.expected.php` (derived from the
/// specification's rule text; provenance in `tests/php_per_cs/README`).
/// Divergences must be listed, with a reason, in `KNOWN_DIFFERENCES`.
#[test]
fn per_cs_conformance() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/php_per_cs");
    let style = PhpStyle::preset("PER Coding Style 2.0").expect("preset");
    let known = std::fs::read_to_string(dir.join("KNOWN_DIFFERENCES")).unwrap_or_default();
    let known: Vec<&str> = known
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixtures")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".php") && !n.ends_with(".expected.php"))
        .collect();
    names.sort();
    let (mut agree, mut unexpected) = (0, Vec::new());
    for name in &names {
        // Checkout-independent (a Windows checkout may convert to CRLF).
        let input = std::fs::read_to_string(dir.join(name))
            .unwrap()
            .replace("\r\n", "\n");
        let expected = std::fs::read_to_string(dir.join(name.replace(".php", ".expected.php")))
            .unwrap()
            .replace("\r\n", "\n");
        let out = format_php(&input, &style).unwrap_or_else(|e| panic!("{name}: {e}"));
        // The same layout for a CRLF file, with its line endings kept.
        assert_eq!(
            format_php(&input.replace('\n', "\r\n"), &style)
                .unwrap_or_else(|e| panic!("{name} (CRLF): {e}")),
            out.replace('\n', "\r\n"),
            "{name}: CRLF layout differs"
        );
        assert_eq!(
            format_php(&out, &style).unwrap(),
            out,
            "{name}: not idempotent"
        );
        assert_eq!(
            format_php(&expected, &style).unwrap(),
            format_php(&format_php(&expected, &style).unwrap(), &style).unwrap(),
            "{name}: expected layout not idempotent"
        );
        let stem = name.trim_end_matches(".php");
        if out == expected {
            agree += 1;
            assert!(
                !known.contains(&stem),
                "{name} now agrees; remove it from KNOWN_DIFFERENCES"
            );
        } else if !known.contains(&stem) {
            unexpected.push(format!(
                "{name}:\n--- ours\n{out}--- PER-CS 2.0\n{expected}"
            ));
        }
    }
    eprintln!("PER-CS 2.0 conformance: {agree}/{}", names.len());
    assert!(names.len() >= 12);
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

/// Development aid: `RUSTPHP_PHP_FORMAT_PROBE=<file>` prints the formatted
/// file (PSR-12, or the preset in `RUSTPHP_PHP_FORMAT_PRESET`).
#[test]
#[ignore = "development aid"]
fn probe() {
    let Ok(path) = std::env::var("RUSTPHP_PHP_FORMAT_PROBE") else {
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let style = std::env::var("RUSTPHP_PHP_FORMAT_PRESET")
        .ok()
        .and_then(|p| PhpStyle::preset(&p))
        .unwrap_or_else(psr12);
    match std::env::var("RUSTPHP_PHP_FORMAT_MODE").as_deref() {
        Ok("imports") => print!("{}", optimize_php_imports(&text, &style).unwrap()),
        Ok("arrange") => print!("{}", rearrange_php(&text, &style).unwrap()),
        Ok("tree") => print!(
            "{}",
            rustphp_syntax::php::parser::debug_tree(
                &rustphp_syntax::php::parse(&text).syntax_node()
            )
        ),
        _ => {
            let out = format_php(&text, &style).unwrap_or_else(|e| format!("ERROR: {e}\n"));
            match std::env::var("RUSTPHP_PHP_FORMAT_OUT") {
                Ok(target) => std::fs::write(target, out).unwrap(),
                Err(_) => print!("{out}"),
            }
        }
    }
}

fn stable_with(text: &str, style: &PhpStyle) -> String {
    let once = format_php(text, style).unwrap_or_else(|error| panic!("{error}\n{text}"));
    assert_eq!(format_php(&once, style).unwrap(), once, "not idempotent");
    once
}

#[test]
fn consecutive_assignment_property_and_constant_alignment_are_independent_and_stable() {
    let input = include_str!("fixtures/assignment_groups.php");
    let style = with(&[
        ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
        ("ALIGN_GROUP_FIELD_DECLARATIONS", "true"),
        ("ALIGN_CLASS_CONSTANTS", "true"),
        ("ALIGN_KEY_VALUE_PAIRS", "true"),
    ]);
    let out = stable_with(input, &style);
    assert!(out.contains("$a      = 1;\n$longer = 2;"), "{out}");
    assert!(out.contains("$isolated = 4;\n$other    = 5;"), "{out}");
    assert!(
        out.contains("public int $a      = 1;\n    public int $longer = 2;"),
        "{out}"
    );
    assert!(
        out.contains("public const A      = 1;\n    public const LONGER = 2;"),
        "{out}"
    );
    assert!(
        out.contains("$one      = 1;\n        $longName = 2;"),
        "{out}"
    );
    let plain = stable_with(input, &psr12());
    assert!(plain.contains("$a = 1;\n$longer = 2;"), "{plain}");
    let tabs = with(&[
        ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
        ("USE_TAB_CHARACTER", "true"),
    ]);
    let tabs = stable_with("<?php\nfunction f() {\n$a=1;\n$longer=2;\n}\n", &tabs);
    assert!(tabs.contains("\t$a      = 1;\n\t$longer = 2;"), "{tabs:?}");
}

#[test]
fn assignment_alignment_respects_comments_protection_complete_selections_crlf_and_margin() {
    let style = with(&[("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true")]);
    let input = "<?php\n$a=1; // boundary\n$longer=2;\n// @formatter:off\n$x=3;\n$longName=4;\n// @formatter:on\n$z=5;\n$longest=6;\n";
    let out = stable_with(input, &style);
    assert!(out.contains("$a = 1; // boundary\n$longer = 2;"), "{out}");
    assert!(out.contains("$x=3;\n$longName=4;"), "{out}");
    assert!(out.contains("$z       = 5;\n$longest = 6;"), "{out}");
    let input = "<?php\n$a=1;\n$longer=2;\n";
    let start = input.find("$a").unwrap() as u32;
    let first_end = input.find(';').unwrap() as u32 + 1;
    let partial = format_php_range(
        input,
        &style,
        TextRange::new(start.into(), first_end.into()),
    )
    .unwrap();
    assert!(!partial.contains("$a      ="), "{partial}");
    let end = input.rfind(';').unwrap() as u32 + 1;
    let selected =
        format_php_range(input, &style, TextRange::new(start.into(), end.into())).unwrap();
    assert!(
        selected.contains("$a      = 1;\n$longer = 2;"),
        "{selected}"
    );
    let crlf = stable_with(&input.replace('\n', "\r\n"), &style);
    assert!(crlf.contains("$a      = 1;\r\n$longer = 2;"), "{crlf:?}");
    let margin = with(&[
        ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
        ("RIGHT_MARGIN", "30"),
    ]);
    let tight = stable_with(
        "<?php\n$a='a long right hand value';\n$longVariable=2;\n",
        &margin,
    );
    assert!(!tight.contains("$a            ="), "{tight}");
    let arrays = with(&[
        ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
        ("ALIGN_KEY_VALUE_PAIRS", "true"),
    ]);
    let out = stable_with("<?php\n$items=[\n'a'=>1,\n'longer'=>2,\n];\n", &arrays);
    assert!(out.contains("'a'      => 1,\n    'longer' => 2,"), "{out}");
}

#[test]
fn phpdoc_name_text_alignment_spacing_and_blank_line_controls() {
    let style = with(&[
        ("ALIGN_PHPDOC_PARAM_NAMES", "true"),
        ("ALIGN_PHPDOC_COMMENTS", "true"),
        ("PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE", "2"),
        ("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME", "3"),
        ("PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION", "2"),
        ("PHPDOC_BLANK_LINES_AROUND_PARAMETERS", "true"),
        ("PHPDOC_KEEP_BLANK_LINES", "false"),
    ]);
    let input = "<?php\n/**\n * Summary.\n *\n *\n * @param int $x First\n * @param string $long Second\n * @return int Result\n */\nfunction f($x, $long) {}\n";
    let out = stable_with(input, &style);
    assert!(
        out.contains("* Summary.\n *\n * @param  int      $x"),
        "{out}"
    );
    assert!(out.contains("* @param  string   $long"), "{out}");
    let first = out.lines().find(|line| line.contains("First")).unwrap();
    let second = out.lines().find(|line| line.contains("Second")).unwrap();
    assert_eq!(first.find("First"), second.find("Second"));
    // The Spaces options apply to @param tags only.
    assert!(out.contains("Second\n *\n * @return int "), "{out}");
    assert!(!out.contains("*\n *\n * @param"), "{out}");
    let inline = stable_with(
        "<?php\n/** @param int $x Text */\nfunction f($x) {}\n",
        &style,
    );
    assert!(inline.contains("/** @param  int   $x  Text */"), "{inline}");
}

#[test]
fn phpdoc_wraps_prose_and_tag_descriptions_without_splitting_types() {
    let style = with(&[
        ("PHPDOC_WRAP_LONG_LINES", "true"),
        ("RIGHT_MARGIN", "72"),
        ("ALIGN_PHPDOC_COMMENTS", "true"),
    ]);
    let input = include_str!("fixtures/phpdoc_layout.php");
    let out = stable_with(input, &style);
    assert!(
        out.contains("array{key: 'a b', value: string} $payload"),
        "{out}"
    );
    assert!(
        out.lines()
            .filter(|line| line.trim_start().starts_with('*'))
            .all(|line| line.chars().count() <= 72),
        "{out}"
    );
    let docs = |text: &str| {
        parse(text)
            .syntax_node()
            .descendants_with_tokens()
            .filter_map(|item| item.into_token())
            .filter(|token| token.kind().token() == Some(T::DocComment))
            .map(|token| super::phpdoc::identity(token.text()))
            .collect::<Vec<_>>()
    };
    assert_eq!(docs(input), docs(&out));
    let long = "<?php\n/** A long single line summary with enough words to require a safe multiline PHPDoc block at this margin. */\nfunction f() {}\n";
    let out = stable_with(long, &style);
    assert!(out.contains("/**\n * A long single line"), "{out}");
}

#[test]
fn phpdoc_alignment_and_wrapping_preserve_examples_protected_regions_partial_ranges_and_crlf() {
    let style = with(&[
        ("PHPDOC_WRAP_LONG_LINES", "true"),
        ("RIGHT_MARGIN", "48"),
        ("ALIGN_PHPDOC_PARAM_NAMES", "true"),
    ]);
    let input = include_str!("fixtures/phpdoc_layout.php");
    let start = input.find("@param").unwrap() as u32;
    let partial = format_php_range(
        input,
        &style,
        TextRange::new(start.into(), (start + 6).into()),
    )
    .unwrap();
    assert_eq!(partial, input);
    let start = input.find("/**").unwrap() as u32;
    let end = input.find("*/").unwrap() as u32 + 2;
    let selected =
        format_php_range(input, &style, TextRange::new(start.into(), end.into())).unwrap();
    assert!(
        selected.contains("/**\n * A summary with several ordinary words"),
        "{selected}"
    );
    let crlf = stable_with(&input.replace('\n', "\r\n"), &style);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
    let protected = "<?php\n// @formatter:off\n/**\n * @param   int   $x   keep\n */\n// @formatter:on\n/**\n * ```php\n * $a  =  1;\n * ```\n */\nfunction f($x) {}\n";
    let out = stable_with(protected, &style);
    assert!(out.contains("* @param   int   $x   keep"), "{out}");
    assert!(out.contains("* $a  =  1;"), "{out}");
    let mixed = "<p><?php /** @param   int   $x */ function f($x) {} ?></p>";
    let out = stable_with(mixed, &style);
    assert!(out.contains("/** @param   int   $x */"), "{out}");
}

#[test]
fn phpdoc_layout_fingerprint_preserves_literal_type_spaces_and_required_separators() {
    assert_ne!(
        super::phpdoc::identity("/** @return 'a  b' */"),
        super::phpdoc::identity("/** @return 'a b' */")
    );
    let style = with(&[
        ("PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE", "0"),
        ("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME", "0"),
        ("PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION", "0"),
        ("PHPDOC_WRAP_LONG_LINES", "true"),
        ("RIGHT_MARGIN", "48"),
    ]);
    let input = "<?php\n/**\n * @param array{key: 'a  b', value: string} $data Keep the literal type intact.\n * @return string Return a value without changing quoted 'two  spaces' text.\n */\nfunction f($data) {}\n";
    let out = stable_with(input, &style);
    assert!(
        out.contains("array{key: 'a  b', value: string} $data"),
        "{out}"
    );
    assert!(out.contains("quoted 'two  spaces' text."), "{out}");
    assert!(!out.contains("@paramarray"));
    assert!(!out.contains("$dataKeep"));
}

#[test]
fn assignment_alignment_converges_when_ordinary_operator_spaces_are_disabled() {
    let style = with(&[
        ("ALIGN_CONSECUTIVE_ASSIGNMENTS", "true"),
        ("SPACE_AROUND_ASSIGNMENT_OPERATORS", "false"),
    ]);
    let out = stable_with("<?php\n$a=1;\n$longer=2;\n", &style);
    assert!(out.contains("$a      =1;\n$longer =2;"), "{out}");
}

#[test]
fn phpdoc_prose_variables_glued_names_and_unmatched_quotes_stay_structure_safe() {
    // Corpus regressions (sodium_compat, robo, Symfony, WordPress): a
    // `Class::$property` in prose and a `string$text` tag are not layout
    // tokens, and an unmatched apostrophe or backtick must not hide a
    // legitimate alignment change from the structure check.
    assert_eq!(
        super::phpdoc::identity("/**\n * Summary 'path.\n *\n * @throws \\A   When\n */"),
        super::phpdoc::identity("/**\n * Summary 'path.\n *\n * @throws \\A When\n */")
    );
    let aligned = with(&[
        ("ALIGN_PHPDOC_PARAM_NAMES", "true"),
        ("ALIGN_PHPDOC_COMMENTS", "true"),
    ]);
    let property = "<?php\n\nfunction f()\n{\n    /** @var bool The original value of ParagonIE_Sodium_Compat::$fastMult */\n    $orig = ParagonIE_Sodium_Compat::$fastMult;\n}\n";
    assert_eq!(fmt(property), property);
    assert_eq!(stable_with(property, &aligned), property);
    let counted = "<?php\n\n/** @var int Count of $items */\n$n = 1;\n";
    assert_eq!(stable_with(counted, &aligned), counted);
    let glued = "<?php\n\n/**\n * Provide debugging notification.\n *\n * @param string$text\n * @param null|array $context\n */\nfunction g($text, $context = null)\n{\n}\n";
    assert_eq!(fmt(glued), glued);
    let out = stable_with(glued, &aligned);
    assert!(out.contains("* @param string$text\n"), "{out}");
    let variadic = "<?php\n\n/**\n * @param int $x First\n * @param string ...$rest Others\n * @param array &$ref By reference\n */\nfunction v($x, ...$rest)\n{\n}\n";
    let out = stable_with(variadic, &aligned);
    assert!(
        out.contains(
            "* @param int    $x       First\n * @param string ...$rest Others\n * @param array  &$ref    By reference"
        ),
        "{out}"
    );
    let apostrophe = "<?php\n\nclass A\n{\n    /**\n     * @param string|null $savePath Path of directory to save session files\n     *                              '/path', 'N;/path', or 'N;octal-mode;/path\n     *\n     * @throws \\InvalidArgumentException On invalid $savePath\n     * @throws \\RuntimeException         When failing to create the save directory\n     */\n    public function __construct(?string $savePath = null)\n    {\n    }\n}\n";
    let out = fmt(apostrophe);
    assert!(
        out.contains("* @throws \\RuntimeException When failing"),
        "{out}"
    );
    assert!(out.contains("'N;octal-mode;/path\n"), "{out}");
    let backtick = "<?php\n\n/**\n * @since 2.0 Throws an `ArgumentCount` exception instead of the base `Exception.\n *\n * @throws \\A\\InvalidArgument When the passed argument is not an array or null.\n * @throws \\A\\ArgumentCount   On incorrect number of array elements (`authbasicbadargs`).\n */\nfunction h($args = null)\n{\n}\n";
    let out = fmt(backtick);
    assert!(
        out.contains("* @throws \\A\\ArgumentCount On incorrect"),
        "{out}"
    );
    let prose = "<?php\n\n/**\n * The default columns include 'domain' and 'path.\n *\n * @param string[]      $search_columns Array of column names.\n * @param string        $search         Text being searched.\n */\nfunction s($search_columns, $search)\n{\n}\n";
    let out = fmt(prose);
    assert!(
        out.contains("* @param string[] $search_columns Array of column names.\n * @param string $search Text being searched."),
        "{out}"
    );
    let doubled = "<?php\n\n/**\n * THIS SOFTWARE IS PROVIDED ``AS IS'' AND ANY EXPRESS OR IMPLIED\n * WARRANTIES.\n *\n * @author      Michal Migurski <mike-json@teczno.com>\n * @version     CVS: $Id: JSON.php 305040 2010-11-02 23:19:03Z alan_k $\n */\nfunction j()\n{\n}\n";
    let out = fmt(doubled);
    assert!(out.contains("* @author Michal Migurski"), "{out}");
    assert!(
        out.contains("* @version CVS: $Id: JSON.php 305040 2010-11-02 23:19:03Z alan_k $"),
        "{out}"
    );
}

/// Mixed PHP/HTML templates: every fragment kind (short echo, alternative
/// syntax spanning fragments, PHP blocks closing mid-element, heredoc, inline
/// comments, `<script>` with embedded PHP) formats idempotently, keeps the PHP
/// token structure and changes whitespace only.
#[test]
fn mixed_fragment_template_is_idempotent_and_whitespace_only() {
    let input = include_str!("fixtures/mixed_fragments.php");
    for style in [
        psr12(),
        PhpStyle::preset("PER Coding Style 2.0").expect("preset"),
    ] {
        let once = format_php(input, &style).unwrap();
        assert_eq!(
            format_php(&once, &style).unwrap(),
            once,
            "not idempotent:\n{once}"
        );
        let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert_eq!(strip(&once), strip(input), "non-whitespace change:\n{once}");
        let a = rustphp_syntax::php::parse(input);
        let b = rustphp_syntax::php::parse(&once);
        assert_eq!(fingerprint(&a.syntax_node()), fingerprint(&b.syntax_node()));
        // The heredoc body and HTML text are byte-identical.
        assert!(once.contains("  <div>{$title}</div>\n  HTML;"), "{once}");
        assert!(once.contains("  <ul class=\"list\">\n"), "{once}");
        assert!(
            once.contains("$message = sprintf('%d items', count($items));"),
            "{once}"
        );
    }
}
