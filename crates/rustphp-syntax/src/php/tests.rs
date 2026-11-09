use rustphp_core::{TextRange, TextSize};

use super::*;
use PhpTokenKind::*;

type Text = std::string::String;

fn kinds(src: &str) -> Vec<(PhpTokenKind, &str)> {
    let (tokens, _) = tokenize(src);
    assert_lossless(src, &tokens);
    tokens
        .iter()
        .filter(|t| t.kind != Whitespace)
        .map(|t| (t.kind, t.text(src)))
        .collect()
}

/// Kinds of the tokens of `<?php {code}` after the open tag.
fn php(code: &str) -> Vec<(PhpTokenKind, Text)> {
    let src = format!("<?php {code}");
    kinds(&src)
        .into_iter()
        .skip(1)
        .map(|(k, t)| (k, t.to_string()))
        .collect()
}

fn assert_lossless(src: &str, tokens: &[PhpToken]) {
    let mut at = TextSize::from(0);
    for t in tokens {
        assert_eq!(
            t.range.start(),
            at,
            "gap or overlap before {t:?} in {src:?}"
        );
        assert!(!t.range.is_empty(), "empty token {t:?} in {src:?}");
        at = t.range.end();
    }
    assert_eq!(usize::from(at), src.len(), "tokens do not cover {src:?}");
}

fn k(v: &[(PhpTokenKind, &str)]) -> Vec<(PhpTokenKind, Text)> {
    v.iter().map(|(k, t)| (*k, t.to_string())).collect()
}

#[test]
fn inline_html_and_tags() {
    assert_eq!(
        kinds("a<?php echo 1 ?>\nb<?= $x ?>c"),
        vec![
            (InlineHtml, "a"),
            (OpenTag, "<?php "),
            (Echo, "echo"),
            (LNumber, "1"),
            (CloseTag, "?>\n"),
            (InlineHtml, "b"),
            (OpenTagWithEcho, "<?="),
            (Variable, "$x"),
            (CloseTag, "?>"),
            (InlineHtml, "c"),
        ]
    );
    assert_eq!(kinds("<?php"), vec![(OpenTag, "<?php")]);
    assert_eq!(
        kinds("<?php\r\n?>\r\n"),
        vec![(OpenTag, "<?php\r\n"), (CloseTag, "?>\r\n")]
    );
    assert_eq!(kinds("<?phpx"), vec![(InlineHtml, "<?phpx")]);
    assert_eq!(kinds("<? echo ?>"), vec![(InlineHtml, "<? echo ?>")]);
    let short = lex(
        "<? echo ?>",
        LexOptions {
            short_open_tag: true,
        },
    );
    let got: Vec<_> = short.tokens().iter().map(|t| t.kind).collect();
    assert_eq!(got, vec![OpenTag, Whitespace, Echo, Whitespace, CloseTag]);
}

#[test]
fn comments() {
    assert_eq!(
        php("// a ?> b"),
        k(&[(Comment, "// a "), (CloseTag, "?>"), (InlineHtml, " b")])
    );
    assert_eq!(
        php("# x\n#[A]"),
        k(&[
            (Comment, "# x"),
            (Attribute, "#["),
            (String, "A"),
            (RBracket, "]")
        ])
    );
    assert_eq!(
        php("/** d */ /**/ /* c */"),
        k(&[
            (DocComment, "/** d */"),
            (Comment, "/**/"),
            (Comment, "/* c */")
        ])
    );
}

#[test]
fn keywords_names_and_contextual_identifiers() {
    assert_eq!(
        php("enum Suit {} enum extends; ENUM; yield from $x; yield fromx; readonly"),
        k(&[
            (Enum, "enum"),
            (String, "Suit"),
            (LBrace, "{"),
            (RBrace, "}"),
            (String, "enum"),
            (Extends, "extends"),
            (Semicolon, ";"),
            (String, "ENUM"),
            (Semicolon, ";"),
            (YieldFrom, "yield from"),
            (Variable, "$x"),
            (Semicolon, ";"),
            (Yield, "yield"),
            (String, "fromx"),
            (Semicolon, ";"),
            (Readonly, "readonly"),
        ])
    );
    assert_eq!(
        php("$a->class; $a?->list; A::class; FN; Match"),
        k(&[
            (Variable, "$a"),
            (ObjectOperator, "->"),
            (String, "class"),
            (Semicolon, ";"),
            (Variable, "$a"),
            (NullsafeObjectOperator, "?->"),
            (String, "list"),
            (Semicolon, ";"),
            (String, "A"),
            (DoubleColon, "::"),
            (Class, "class"),
            (Semicolon, ";"),
            (Fn, "FN"),
            (Semicolon, ";"),
            (Match, "Match"),
        ])
    );
    assert_eq!(
        php(r"namespace\A \B\C D\E \ F\ "),
        k(&[
            (NameRelative, r"namespace\A"),
            (NameFullyQualified, r"\B\C"),
            (NameQualified, r"D\E"),
            (NsSeparator, r"\"),
            (String, "F"),
            (NsSeparator, r"\"),
        ])
    );
    assert_eq!(
        php("public(set) Private(SET) protected( set)"),
        k(&[
            (PublicSet, "public(set)"),
            (PrivateSet, "Private(SET)"),
            (Protected, "protected"),
            (LParen, "("),
            (String, "set"),
            (RParen, ")"),
        ])
    );
    assert_eq!(
        php("__PROPERTY__ __dir__ die"),
        k(&[(PropertyC, "__PROPERTY__"), (Dir, "__dir__"), (Exit, "die")])
    );
}

#[test]
fn every_keyword_lexes_case_insensitively() {
    // PHP token names are unique (the golden tests rely on them).
    let mut names: Vec<_> = PhpTokenKind::ALL.iter().map(|k| k.php_name()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), PhpTokenKind::ALL.len());
    for word in [
        "ABSTRACT",
        "Function",
        "insteadOf",
        "__Halt_Compiler",
        "InstanceOf",
    ] {
        let got = php(word);
        assert_eq!(got.len(), 1, "{word}");
        assert!(got[0].0.is_keyword(), "{word}: {got:?}");
    }
}

#[test]
fn casts() {
    for (src, kind) in [
        ("(int)", IntCast),
        ("( Integer\t)", IntCast),
        ("(bool)", BoolCast),
        ("(boolean)", BoolCast),
        ("(float)", DoubleCast),
        ("(double)", DoubleCast),
        ("(real)", DoubleCast),
        ("(string)", StringCast),
        ("(binary)", StringCast),
        ("(array)", ArrayCast),
        ("(object)", ObjectCast),
        ("(unset)", UnsetCast),
        ("(void)", VoidCast),
    ] {
        assert_eq!(php(src), k(&[(kind, src)]), "{src}");
    }
    assert_eq!(
        php("(nope)"),
        k(&[(LParen, "("), (String, "nope"), (RParen, ")")])
    );
    assert_eq!(php("(\nint)").first().unwrap().0, LParen);
}

#[test]
fn numbers() {
    let nums = php;
    assert_eq!(
        nums(
            "0x1F 0b1_0 0o17 017 1_000 1.5 .5 1. 1e3 2E-3 9223372036854775808 0xFFFFFFFFFFFFFFFFF"
        ),
        k(&[
            (LNumber, "0x1F"),
            (LNumber, "0b1_0"),
            (LNumber, "0o17"),
            (LNumber, "017"),
            (LNumber, "1_000"),
            (DNumber, "1.5"),
            (DNumber, ".5"),
            (DNumber, "1."),
            (DNumber, "1e3"),
            (DNumber, "2E-3"),
            (DNumber, "9223372036854775808"),
            (DNumber, "0xFFFFFFFFFFFFFFFFF"),
        ])
    );
    assert_eq!(nums("1_"), k(&[(LNumber, "1"), (String, "_")]));
    assert_eq!(nums("0x"), k(&[(LNumber, "0"), (String, "x")]));
    assert_eq!(nums("1e"), k(&[(LNumber, "1"), (String, "e")]));
}

#[test]
fn operators() {
    let got: Vec<_> =
        php("??= ?-> <=> ** **= ... |> <> != !== === => :: ?? << >>= & &$a && &...$b")
            .into_iter()
            .map(|(k, _)| k)
            .collect();
    assert_eq!(
        got,
        vec![
            CoalesceEqual,
            NullsafeObjectOperator,
            Spaceship,
            Pow,
            PowEqual,
            Ellipsis,
            Pipe,
            IsNotEqual,
            IsNotEqual,
            IsNotIdentical,
            IsIdentical,
            DoubleArrow,
            DoubleColon,
            Coalesce,
            Sl,
            SrEqual,
            AmpersandNotFollowedByVarOrVararg,
            AmpersandFollowedByVarOrVararg,
            Variable,
            BooleanAnd,
            AmpersandFollowedByVarOrVararg,
            Ellipsis,
            Variable,
        ]
    );
    assert_eq!(php("& 1")[0].0, AmpersandNotFollowedByVarOrVararg);
    assert_eq!(php("$$a")[..2], k(&[(Dollar, "$"), (Variable, "$a")])[..]);
}

#[test]
fn string_interpolation() {
    assert_eq!(php("'a\\'b'"), k(&[(ConstantEncapsedString, "'a\\'b'")]));
    assert_eq!(
        php("\"a\\\"b \\$x\""),
        k(&[(ConstantEncapsedString, "\"a\\\"b \\$x\"")])
    );
    assert_eq!(
        php("\"$a[0] $a->b $a?->c {$d} ${e} ${f[1]}\""),
        k(&[
            (DoubleQuote, "\""),
            (Variable, "$a"),
            (LBracket, "["),
            (NumString, "0"),
            (RBracket, "]"),
            (EncapsedAndWhitespace, " "),
            (Variable, "$a"),
            (ObjectOperator, "->"),
            (String, "b"),
            (EncapsedAndWhitespace, " "),
            (Variable, "$a"),
            (NullsafeObjectOperator, "?->"),
            (String, "c"),
            (EncapsedAndWhitespace, " "),
            (CurlyOpen, "{"),
            (Variable, "$d"),
            (RBrace, "}"),
            (EncapsedAndWhitespace, " "),
            (DollarOpenCurlyBraces, "${"),
            (StringVarname, "e"),
            (RBrace, "}"),
            (EncapsedAndWhitespace, " "),
            (DollarOpenCurlyBraces, "${"),
            (StringVarname, "f"),
            (LBracket, "["),
            (LNumber, "1"),
            (RBracket, "]"),
            (RBrace, "}"),
            (DoubleQuote, "\""),
        ])
    );
    assert_eq!(
        php("`ls $d`"),
        k(&[
            (Backtick, "`"),
            (EncapsedAndWhitespace, "ls "),
            (Variable, "$d"),
            (Backtick, "`")
        ])
    );
    assert_eq!(
        php("b\"x$y\""),
        k(&[
            (DoubleQuote, "b\""),
            (EncapsedAndWhitespace, "x"),
            (Variable, "$y"),
            (DoubleQuote, "\"")
        ])
    );
}

#[test]
fn heredoc_and_nowdoc() {
    assert_eq!(
        php("<<<EOT\n  a $b\n  EOT;"),
        k(&[
            (StartHeredoc, "<<<EOT\n"),
            (EncapsedAndWhitespace, "  a "),
            (Variable, "$b"),
            (EncapsedAndWhitespace, "\n"),
            (EndHeredoc, "  EOT"),
            (Semicolon, ";"),
        ])
    );
    assert_eq!(
        php("<<<'N'\n$x\nN;"),
        k(&[
            (StartHeredoc, "<<<'N'\n"),
            (EncapsedAndWhitespace, "$x\n"),
            (EndHeredoc, "N"),
            (Semicolon, ";"),
        ])
    );
    assert_eq!(
        php("<<<E\nE"),
        k(&[(StartHeredoc, "<<<E\n"), (EndHeredoc, "E")])
    );
    assert_eq!(
        php("<<<E\nEX\nE->a"),
        k(&[
            (StartHeredoc, "<<<E\n"),
            (EncapsedAndWhitespace, "EX\n"),
            (EndHeredoc, "E"),
            (ObjectOperator, "->"),
            (String, "a"),
        ])
    );
    // Not a heredoc: no label / no newline.
    assert_eq!(php("<<< 1")[0].0, Sl);
}

#[test]
fn halt_compiler_makes_the_rest_data() {
    assert_eq!(
        php("__halt_compiler(); <?php 'x"),
        k(&[
            (HaltCompiler, "__halt_compiler"),
            (LParen, "("),
            (RParen, ")"),
            (Semicolon, ";"),
            (InlineHtml, " <?php 'x"),
        ])
    );
}

#[test]
fn recovers_from_unterminated_constructs() {
    for (src, last) in [
        ("<?php 'abc", EncapsedAndWhitespace),
        ("<?php \"abc", EncapsedAndWhitespace),
        ("<?php \"a$b", Variable),
        ("<?php /* abc", Comment),
        ("<?php /** abc", DocComment),
        ("<?php <<<EOT\nabc $x\n", EncapsedAndWhitespace),
        ("<?php `ls", EncapsedAndWhitespace),
        ("<?php 'ab\\", EncapsedAndWhitespace),
        ("<?php \"{$a", Variable),
        ("<?php \"$a[", LBracket),
    ] {
        let (tokens, errors) = tokenize(src);
        assert_lossless(src, &tokens);
        assert_eq!(tokens.last().unwrap().kind, last, "{src:?}: {tokens:?}");
        assert_eq!(errors.len(), 1, "{src:?}: {errors:?}");
    }
    let (tokens, errors) = tokenize("<?php \u{1}\u{7f}");
    assert_eq!(tokens[1].kind, BadCharacter);
    assert_eq!(errors.len(), 2);
}

/// Deterministic xorshift generator for the fuzz-style tests.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "<?php ",
    "<?= ",
    "?>",
    "<?",
    "\n",
    " ",
    "\r\n",
    "$a",
    "$",
    "->",
    "?->",
    "b",
    "'",
    "\"",
    "`",
    "{",
    "}",
    "${",
    "{$",
    "[",
    "]",
    "0x1",
    "1.5e3",
    "_",
    "<<<EOT\n",
    "<<<'N'\n",
    "EOT",
    "N;",
    "  EOT\n",
    "\\",
    "/*",
    "*/",
    "//",
    "#",
    "#[",
    "(int)",
    "( ",
    "enum ",
    "yield ",
    "from",
    "namespace\\",
    "Foo\\Bar",
    "__halt_compiler();",
    "é",
    "✓",
    "\u{0}",
    "&",
    "...",
    "public(set)",
    "fn",
    "=>",
    "??=",
    "<=>",
    "|>",
    "::",
    ";",
    "-",
    "x",
];

fn random_source(rng: &mut Rng) -> Text {
    let n = rng.below(40);
    let mut s = Text::new();
    for _ in 0..n {
        if rng.below(4) == 0 {
            // Arbitrary bytes, made valid UTF-8.
            let bytes: Vec<u8> = (0..rng.below(6)).map(|_| rng.next() as u8).collect();
            s.push_str(&Text::from_utf8_lossy(&bytes));
        } else {
            s.push_str(PIECES[rng.below(PIECES.len())]);
        }
    }
    s
}

#[test]
fn fuzz_never_panics_and_round_trips() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..20_000 {
        let src = random_source(&mut rng);
        for short_open_tag in [false, true] {
            let lexed = lex(&src, LexOptions { short_open_tag });
            assert_lossless(&src, lexed.tokens());
            for e in lexed.errors() {
                assert!(usize::from(e.range.end()) <= src.len());
            }
        }
    }
}

#[test]
fn fuzz_relex_matches_full_lex() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for _ in 0..5_000 {
        let old = random_source(&mut rng);
        let options = LexOptions {
            short_open_tag: rng.below(3) == 0,
        };
        let lexed = lex(&old, options);
        // Random edit on char boundaries.
        let bounds: Vec<usize> = (0..=old.len())
            .filter(|&i| old.is_char_boundary(i))
            .collect();
        let a = bounds[rng.below(bounds.len())];
        let b = bounds[rng.below(bounds.len())];
        let (start, end) = (a.min(b), a.max(b));
        let insert = if rng.below(3) == 0 {
            Text::new()
        } else {
            random_source(&mut rng)
                .chars()
                .take(1 + rng.below(6))
                .collect()
        };
        let new = format!("{}{}{}", &old[..start], insert, &old[end..]);
        let edit = TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32));
        let (relexed, changed) = lexed.relex(&new, edit, TextSize::from(insert.len() as u32));
        let full = lex(&new, options);
        assert_eq!(
            relexed.tokens(),
            full.tokens(),
            "old {old:?} new {new:?} edit {start}..{end} -> {insert:?}"
        );
        assert_eq!(relexed.errors(), full.errors(), "{old:?} -> {new:?}");
        assert!(changed.end <= relexed.tokens().len());
        // Chained relex keeps working on the result.
        let again = relexed.relex(&new, TextRange::empty(TextSize::from(0)), TextSize::from(0));
        assert_eq!(again.0.tokens(), full.tokens());
    }
}

#[test]
fn relex_reuses_tokens_after_a_local_edit() {
    let mut src = Text::from("<?php\n");
    for i in 0..2000 {
        src.push_str(&format!("$v{i} = \"x $a[{i}]\" . 'y'; // c\n"));
    }
    let lexed = lex(&src, LexOptions::default());
    let at = src.find("$v1000").unwrap();
    let new = format!("{}$w{}", &src[..at], &src[at + 2..]);
    let edit = TextRange::new(TextSize::from(at as u32), TextSize::from(at as u32 + 2));
    let (relexed, changed) = lexed.relex(&new, edit, TextSize::from(2));
    assert_eq!(relexed.tokens(), lex(&new, LexOptions::default()).tokens());
    assert!(changed.len() < 10, "re-scanned {} tokens", changed.len());
}

#[test]
fn file_extensions() {
    for name in [
        "a.php", "x.PHTML", "php", ".php5", "lib.inc", "t.phps", "v.php8",
    ] {
        assert!(is_php_file(name), "{name}");
    }
    for name in ["a.py", "php.txt", "x.html"] {
        assert!(!is_php_file(name), "{name}");
    }
}

#[test]
fn string_literal_ranges_cover_whole_strings_including_interpolations() {
    let src = "<?php\n$a = 'one';\n$b = \"two {$x[\"k\"]} $y\";\n$c = `ls $d`;\n$e = <<<SQL\nSELECT {$f}\nSQL;\n$g = 1; // 'not a string'\n$h = \"open";
    let (tokens, _) = tokenize(src);
    let ranges: Vec<&str> = string_literal_ranges(&tokens, TextSize::new(src.len() as u32))
        .into_iter()
        .map(|range| &src[range])
        .collect();
    assert_eq!(
        ranges,
        [
            "'one'",
            "\"two {$x[\"k\"]} $y\"",
            "`ls $d`",
            "<<<SQL\nSELECT {$f}\nSQL",
            "\"open",
        ]
    );
}
