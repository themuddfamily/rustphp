use super::*;

#[test]
fn inline_html_paste_offers_conversion_but_direct_paste_stays_literal_and_undoable() {
    let mut e = ed("<?php $title = 'T'; ?><div>|</div><?php echo $title; ?>");
    e.path = Some(std::path::PathBuf::from("page.php"));
    let before = e.doc.text();
    assert_eq!(
        html_php_paste_choice(&e, "echo $title;").unwrap().1,
        "<?php echo $title; ?>"
    );
    e.paste("echo $title;", &opts());
    assert_eq!(
        show(&e),
        "<?php $title = 'T'; ?><div>echo $title;|</div><?php echo $title; ?>"
    );
    assert!(e.undo());
    assert_eq!(e.doc.text(), before);
    assert!(e.redo());
    assert!(e.doc.text().contains("<div>echo $title;</div>"));
}

#[test]
fn inline_html_paste_preserves_markup_templates_and_non_code() {
    let source = "<?php $x = 1; ?><div class=\"card\">|<span>text</span></div>";
    for snippet in [
        "<strong>Hello</strong>",
        "Hello world",
        "price $5",
        "Hello $x;",
        "<!-- comment -->",
        "<?= $x ?>",
    ] {
        let mut e = ed(source);
        e.path = Some("page.php".into());
        e.paste(snippet, &opts());
        assert!(
            e.doc
                .text()
                .contains(&format!("<div class=\"card\">{snippet}<span>")),
            "{snippet}"
        );
    }
    for path in ["page.blade.php", "page.html.twig", "page.twig.php"] {
        let mut e = ed(source);
        e.path = Some(path.into());
        e.paste("echo $x;", &opts());
        assert!(
            e.doc.text().contains("<div class=\"card\">echo $x;<span>"),
            "{path}"
        );
    }
    let mut e = ed("<?php $x = 1; ?><div class=\"|\">ok</div>");
    e.path = Some("page.php".into());
    e.paste("echo $x;", &opts());
    assert!(e.doc.text().contains("class=\"echo $x;\""));
}

#[test]
fn inline_html_paste_handles_tagged_snippets_and_lexical_delimiters() {
    let mut e = ed("<?php $x = 1; ?>|");
    e.path = Some("page.php".into());
    assert_eq!(
        html_php_paste_choice(&e, "<?php echo '?>';").unwrap().1,
        "<?php echo '?>'; ?>"
    );
    e.paste("<?php echo '?>';", &opts());
    assert_eq!(e.doc.text(), "<?php $x = 1; ?><?php echo '?>';");
    assert!(e.undo());
    assert_eq!(e.doc.text(), "<?php $x = 1; ?>");
    let mut e = ed("<?php $x = 1; ?>|");
    e.path = Some("page.php".into());
    assert_eq!(
        html_php_paste_choice(&e, "echo '<?php'; // note")
            .unwrap()
            .1,
        "<?php echo '<?php'; // note\n ?>"
    );
    e.paste("echo '<?php'; // note", &opts());
    assert_eq!(e.doc.text(), "<?php $x = 1; ?>echo '<?php'; // note");
    let mut e = ed("<?php $x = 1; ?>|<p>end</p>");
    e.path = Some("page.php".into());
    e.paste("<?php echo $x; ?>", &opts());
    assert_eq!(e.doc.text(), "<?php $x = 1; ?><?php echo $x; ?><p>end</p>");
}

#[test]
fn inline_html_paste_whole_line_and_php_context() {
    let mut e = ed("<?php $x = 1; ?>\n|<p>end</p>");
    e.path = Some("page.php".into());
    let before = e.doc.text();
    assert!(html_php_paste_choice(&e, "echo $x;\n")
        .is_some_and(|(_, wrapped)| wrapped.contains("<?php echo $x;\n ?>")));
    e.paste("echo $x;\n", &opts());
    assert!(e.doc.text().contains("echo $x;\n"));
    assert!(!e.doc.text().contains("<?php echo $x;"));
    assert!(e.undo());
    assert_eq!(e.doc.text(), before);

    let mut e = ed("<?php $x = |1; ?>");
    e.path = Some("page.php".into());
    e.paste("echo $x;", &opts());
    assert!(!e.doc.text().contains("<?php echo $x; ?>"));
}

#[test]
fn inline_html_paste_rejects_html_only_and_oversized_snippets() {
    assert!(inline_html_paste(
        "<div>hello</div>",
        Some(std::path::Path::new("page.php")),
        TextRange::new(ts(5), ts(5)),
        "echo $x;"
    )
    .is_none());
    let source = "<?php $x = 1; ?><p></p>";
    let at = source.find("</p>").unwrap();
    assert!(inline_html_paste(
        source,
        Some(std::path::Path::new("page.php")),
        TextRange::new(ts(at), ts(at)),
        &"echo $x;".repeat(40_000)
    )
    .is_none());
}

/// An editor on `text` with the caret at `|`.
fn ed(text: &str) -> EditorState {
    let at = text.find('|').expect("caret marker");
    let mut e = EditorState::from_text(&text.replacen('|', "", 1), Language::Php);
    e.set_carets(vec![Caret::at(ts(at))]);
    e
}

/// The text with `|` at the caret.
fn show(e: &EditorState) -> String {
    let mut text = e.doc.text();
    text.insert(usize::from(e.primary().head()), '|');
    text
}

fn type_str(e: &mut EditorState, s: &str, o: &EditOptions) {
    for c in s.chars() {
        if c == '\n' {
            e.newline(o);
        } else {
            e.insert_text(&c.to_string(), o);
        }
    }
}

fn opts() -> EditOptions {
    EditOptions::default()
}

#[test]
fn enter_indents_after_brackets_and_splits_braces() {
    let mut e = ed("<?php\nfunction f() {|}\n");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\nfunction f() {\n    |\n}\n");
    let mut e = ed("<?php\n$a = [|]");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\n$a = [\n    |\n]");
    let mut e = ed("<?php\n    foo(|");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\n    foo(\n        |");
}

#[test]
fn enter_indents_alternative_syntax_and_case() {
    for line in [
        "if ($a):",
        "foreach ($xs as $x):",
        "else:",
        "case 1:",
        "default:",
    ] {
        let mut e = ed(&format!("<?php\n{line}|"));
        e.newline(&opts());
        assert_eq!(show(&e), format!("<?php\n{line}\n    |"), "{line}");
    }
    // A ternary's colon is no block.
    let mut e = ed("<?php\n$a = $b ? 1 :|");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\n$a = $b ? 1 :\n|");
    let mut o = opts();
    o.php.indent_alternative_syntax = false;
    let mut e = ed("<?php\nif ($a):|");
    e.newline(&o);
    assert_eq!(show(&e), "<?php\nif ($a):\n|");
}

#[test]
fn typed_closers_reindent() {
    let o = opts();
    let mut e = ed("<?php\nif ($a) {\n    foo();\n    |");
    type_str(&mut e, "}", &o);
    assert_eq!(show(&e), "<?php\nif ($a) {\n    foo();\n}|");
    let mut e = ed("<?php\nif ($a):\n    foo();\n    endif|");
    type_str(&mut e, ";", &o);
    assert_eq!(show(&e), "<?php\nif ($a):\n    foo();\nendif;|");
    let mut e = ed("<?php\nif ($a):\n    foo();\n    else|");
    type_str(&mut e, ":", &o);
    assert_eq!(show(&e), "<?php\nif ($a):\n    foo();\nelse:|");
}

#[test]
fn configured_php_closing_brace_formats_in_the_typing_undo_step() {
    let source = "<?php\nif ($a) {\nfoo( 1 );  |";
    let mut style = rustphp_settings::php_style::PhpStyle::preset("PSR-12").unwrap();
    style.set("REFORMAT_ON_TYPING", "true");
    let mut on = opts();
    on.php_format_on_type = Some(style);
    let mut e = ed(source);
    e.insert_text("}", &on);
    let formatted = e.doc.text();
    assert!(formatted.contains("foo(1);\n}"), "{formatted}");
    assert!(e.undo());
    assert_eq!(e.doc.text(), source.replace('|', ""));
    assert!(e.redo());
    assert_eq!(e.doc.text(), formatted);

    let mut off = ed(source);
    off.insert_text("}", &opts());
    assert!(off.doc.text().contains("foo( 1 );  }"));
}

#[test]
fn overtyped_php_closing_brace_still_formats_the_closed_block() {
    let mut style = rustphp_settings::php_style::PhpStyle::preset("PSR-12").unwrap();
    style.set("REFORMAT_ON_TYPING", "true");
    let mut on = opts();
    on.php_format_on_type = Some(style);
    // `{` auto-closed earlier: typing `}` steps over the existing brace.
    let mut e = ed("<?php\nif($a){foo( 1 );|}");
    e.insert_text("}", &on);
    let text = e.doc.text();
    assert!(!text.contains("}}"), "{text}");
    assert!(text.contains("if ($a) {"), "{text}");
    assert!(text.contains("foo(1);"), "{text}");
}

#[test]
fn php_on_type_skips_protected_html_string_large_and_debounced_edits() {
    let mut style = rustphp_settings::php_style::PhpStyle::preset("PSR-12").unwrap();
    style.set("REFORMAT_ON_TYPING", "true");
    let mut on = opts();
    on.php_format_on_type = Some(style);
    let source = "<?php\n// @formatter:off\nif ($a) {\nfoo( 1 );  |";
    let mut protected = ed(source);
    protected.insert_text("}", &on);
    assert!(protected.doc.text().contains("foo( 1 );  }"));

    let mut mixed = ed("<div  class = 'x'><?php if ($a) { foo( 1 );  | ?></div>");
    mixed.insert_text("}", &on);
    assert!(mixed.doc.text().contains("<div  class = 'x'>"));
    assert!(mixed.doc.text().contains("foo( 1 );  }"));

    let mut string = ed("<?php\n$s = \"text |\";");
    string.insert_text("}", &on);
    assert!(string.doc.text().contains("$s = \"text }\";"));

    let mut debounced = ed("<?php\nif ($a) {\nfoo( 1 );  |");
    debounced.php_format_on_type_at = Some(std::time::Instant::now());
    debounced.insert_text("}", &on);
    assert!(debounced.doc.text().contains("foo( 1 );  }"));

    let mut large = ed(&format!(
        "<?php\n/*{}*/\nif ($a) {{ foo( 1 );  |",
        "x".repeat(130 * 1024)
    ));
    large.insert_text("}", &on);
    assert!(large.doc.text().contains("foo( 1 );  }"));
}

#[test]
fn phpdoc_stub_on_enter() {
    let mut e = ed(
        "<?php\nclass A {\n    /**|\n    public function f(int $a, ?Foo &$b, string ...$rest): ?string\n    {\n        if (!$a) {\n            throw new \\InvalidArgumentException();\n        }\n        return 'x';\n    }\n}\n",
    );
    e.newline(&opts());
    assert_eq!(
        show(&e),
        "<?php\nclass A {\n    /**\n     * |\n     * @param int $a\n     * @param ?Foo $b\n     * @param string ...$rest\n     * @return ?string\n     * @throws \\InvalidArgumentException\n     */\n    public function f(int $a, ?Foo &$b, string ...$rest): ?string\n    {\n        if (!$a) {\n            throw new \\InvalidArgumentException();\n        }\n        return 'x';\n    }\n}\n"
    );
    // Constructors get no @return; untyped functions returning a value get `mixed`.
    let mut e = ed("<?php\n/**|\nfunction g($x) { return $x; }\n");
    e.newline(&opts());
    assert!(
        show(&e).contains(" * @param $x\n * @return mixed\n */"),
        "{}",
        show(&e)
    );
    let mut e = ed("<?php\n/**|\n#[Pure]\npublic function __construct(private int $id) {}\n");
    e.newline(&opts());
    assert!(show(&e).contains(" * @param int $id\n */"), "{}", show(&e));
    // Properties and classes.
    let mut e = ed("<?php\n/**|\nprivate ?Foo $foo;\n");
    e.newline(&opts());
    assert!(show(&e).contains(" * |\n * @var ?Foo\n */"), "{}", show(&e));
    let mut e = ed("<?php\n/**|\nfinal class K {}\n");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\n/**\n * |\n */\nfinal class K {}\n");
    // An existing comment is not regenerated: `/**` closing later is just continued.
    let mut e = ed("<?php\n/**|\n * Doc.\n */\nfunction h() {}\n");
    e.newline(&opts());
    assert_eq!(
        show(&e),
        "<?php\n/**\n * |\n * Doc.\n */\nfunction h() {}\n"
    );
}

#[test]
fn comment_continuation() {
    let mut e = ed("<?php\n    /**\n     * Summary.|\n     */");
    e.newline(&opts());
    assert_eq!(
        show(&e),
        "<?php\n    /**\n     * Summary.\n     * |\n     */"
    );
    let mut e = ed("<?php\n/* block|");
    e.newline(&opts());
    assert_eq!(show(&e), "<?php\n/* block\n * |");
    let mut o = opts();
    o.php.continue_comments = false;
    let mut e = ed("<?php\n/**\n * a|\n */");
    e.newline(&o);
    assert_eq!(show(&e), "<?php\n/**\n * a\n |\n */");
}

#[test]
fn php_tag_and_interpolation_helpers() {
    let o = opts();
    let mut e = ed("<p>|</p>");
    type_str(&mut e, "<?", &o);
    assert_eq!(show(&e), "<p><?|?></p>");
    // In PHP code `<?` is a comparison.
    let mut e = ed("<?php $a <|");
    type_str(&mut e, "?", &o);
    assert_eq!(show(&e), "<?php $a <?|");
    let mut e = ed("<?php echo \"Hi |$name!\";");
    type_str(&mut e, "{", &o);
    assert_eq!(show(&e), "<?php echo \"Hi {|$name}!\";");
    // Typing `$` directly before a name keeps PHP's simple interpolation;
    // a single-quoted string stays literal until the conversion intention runs.
    let mut e = ed("<?php echo \"Hi |name!\";");
    type_str(&mut e, "$", &o);
    assert_eq!(show(&e), "<?php echo \"Hi $|name!\";");
    let mut e = ed("<?php echo 'Hi |name!';");
    type_str(&mut e, "$", &o);
    assert_eq!(show(&e), "<?php echo 'Hi $|name!';");
    assert_eq!(e.php_intentions()[0].0, "Convert to double-quoted string");
    // Outside strings `{` is an ordinary brace.
    let mut e = ed("<?php |$x;");
    type_str(&mut e, "{", &o);
    assert!(!show(&e).contains("$x}"), "{}", show(&e));
}

#[test]
fn line_and_block_comments() {
    let mut e = ed("<?php\n|echo 1;\n");
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "<?php\n// echo 1;\n");
    e.set_carets(vec![Caret::at(ts(7))]);
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "<?php\necho 1;\n");
    // `#` comments uncomment too, and `#` is used when configured.
    let mut e = ed("<?php\n|# echo 1;\n");
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "<?php\necho 1;\n");
    e.preferences.php_smart_keys.line_comment_hash = true;
    e.set_carets(vec![Caret::at(ts(6))]);
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "<?php\n# echo 1;\n");
    // HTML regions get `<!-- -->`.
    let mut e = ed("<?php echo 1; ?>\n<p>|x</p>\n");
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "<?php echo 1; ?>\n<!-- <p>x</p> -->\n");
    // Block comments.
    let mut e = ed("<?php\n$a = |1;\n");
    e.toggle_block_comment();
    assert_eq!(e.doc.text(), "<?php\n/*$a = 1;*/\n");
}

#[test]
fn selected_php_and_html_lines_use_their_own_comment_syntax() {
    let src = "<?php\n    $a = 1;\n?>\n    <p>Hello</p>\n";
    let mut e = EditorState::from_text(src, Language::Php);
    let start = src.find("$a").unwrap();
    let end = src.find("</p>").unwrap() + "</p>".len();
    e.set_carets(vec![Caret::new(ts(start), ts(end))]);
    e.toggle_line_comment();
    assert_eq!(
        e.doc.text(),
        "<?php\n    // $a = 1;\n?>\n    <!-- <p>Hello</p> -->\n"
    );
    assert!(e.undo(), "the mixed selection is one undo step");
    assert_eq!(e.doc.text(), src);
    e.set_carets(vec![Caret::new(ts(start), ts(end))]);
    e.toggle_line_comment();
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), src, "the same selection toggles back");
}

#[test]
fn block_comment_on_a_declaration_inserts_phpdoc() {
    let mut e = ed("<?php\nclass A {\n    public function |f(int $a): void {}\n}\n");
    e.toggle_block_comment();
    assert_eq!(
        show(&e),
        "<?php\nclass A {\n    /**\n     * |\n     * @param int $a\n     * @return void\n     */\n    public function f(int $a): void {}\n}\n"
    );
    // Documented already: falls back to a block comment.
    let mut e = ed("<?php\n/** Doc. */\nfunction |f() {}\n");
    e.toggle_block_comment();
    assert_eq!(e.doc.text(), "<?php\n/** Doc. */\n/*function f() {}*/\n");
}

#[test]
fn quote_conversion_intention() {
    let e = ed("<?php $a = 'it\\'s |$x \"q\" \\n';");
    let intentions = e.php_intentions();
    let (title, edits) = &intentions[0];
    assert_eq!(title, "Convert to double-quoted string");
    let mut text = e.doc.text();
    let (range, new) = &edits[0];
    text.replace_range(usize::from(range.start())..usize::from(range.end()), new);
    assert_eq!(text, "<?php $a = \"it's $x \\\"q\\\" \\\\n\";");
    assert!(ed("<?php $a = \"|x\";").php_intentions().is_empty());
    // Alt+Enter is available while typing a string; an unterminated literal
    // must not panic or offer a conversion that would drop its last character.
    for source in [
        "<?php $a = '|",
        "<?php $a = 'abc|",
        "<?php $a = b'abc|",
        r"<?php $a = 'abc\'|",
    ] {
        assert!(ed(source).php_intentions().is_empty(), "{source}");
    }
}

#[test]
fn completion_adjustments() {
    let keys = rustphp_settings::editor_pages::PhpSmartKeys::default();
    assert_eq!(
        completion_insert(true, false, "name".into(), None, "    echo ", "", &keys),
        ("$name".to_string(), None)
    );
    assert_eq!(
        completion_insert(true, false, "name".into(), None, "    echo $", "", &keys).0,
        "name"
    );
    assert_eq!(
        completion_insert(false, true, "foo()".into(), Some(4), "    ", "", &keys),
        ("foo();".to_string(), Some(4))
    );
    assert_eq!(
        completion_insert(false, true, "foo()".into(), Some(4), "    $a = ", "", &keys).0,
        "foo()"
    );
}

#[test]
fn encoding_diagnostics() {
    let bom = php_file_diagnostics("<?php\necho 1;\n", Encoding::Utf8Bom);
    assert!(bom.iter().any(|d| d.code == "PhpBomBeforeOpenTag"));
    assert!(php_file_diagnostics("<?php\necho 1;\n", Encoding::Utf8).is_empty());
    let declared = "<?php\ndeclare(encoding='ISO-8859-15');\n";
    let mismatch = php_file_diagnostics(declared, Encoding::Utf8);
    let d = mismatch
        .iter()
        .find(|d| d.code == "PhpDeclareEncodingMismatch")
        .unwrap();
    assert_eq!(&declared[d.range], "ISO-8859-15");
    assert!(php_file_diagnostics(
        declared,
        Encoding::Legacy(rustphp_text::LegacyCodec::Iso8859_15)
    )
    .is_empty());
    let unknown = php_file_diagnostics("<?php declare(encoding='EBCDIC-XX');", Encoding::Utf8);
    assert!(unknown
        .iter()
        .any(|d| d.code == "PhpDeclareEncodingUnknown"));
    let unterminated = php_file_diagnostics("<?php $a = 'abc", Encoding::Utf8);
    assert!(unterminated.iter().any(|d| d.severity == Severity::Error));
}
