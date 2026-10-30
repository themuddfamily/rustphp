use super::*;

fn tags(src: &str) -> Vec<(&str, T)> {
    let spans = highlight_php(src);
    for w in spans.windows(2) {
        assert!(w[0].range.end() <= w[1].range.start(), "overlap {w:?}");
    }
    spans.into_iter().map(|s| (&src[s.range], s.tag)).collect()
}

#[track_caller]
fn has(src: &str, text: &str, tag: T) {
    let got = tags(src);
    assert!(got.contains(&(text, tag)), "{text:?} as {tag:?} in {got:?}");
}

#[test]
fn colors_php_tokens() {
    let src = "<?php function f($x) { return \"a $x\" . 1; } // c";
    has(src, "<?php ", T::PhpTag);
    has(src, "function", T::PhpKeyword);
    has(src, "f", T::PhpFunction);
    has(src, "$x", T::PhpParameter);
    has(src, "a ", T::PhpString);
    has(src, ".", T::PhpConcatenation);
    has(src, "1", T::PhpNumber);
    has(src, "// c", T::PhpComment);
    has(src, ";", T::PhpSemicolon);
    has(src, "(", T::PhpParentheses);
    has(src, "{", T::PhpBraces);
}

#[test]
fn variables() {
    let src = "<?php $this->a; $_GET['x']; $$v; $x; Foo::$s; __DIR__;";
    has(src, "$this", T::PhpThis);
    has(src, "$_GET", T::PhpPredefined);
    has(src, "$v", T::PhpVarVar);
    has(src, "$x", T::PhpVar);
    has(src, "$s", T::PhpStaticField);
    has(src, "__DIR__", T::PhpPredefined);
}

#[test]
fn identifiers_from_context() {
    let src = "<?php namespace App; use Foo\\Bar; #[Route('/'), Pure] final class A extends B implements I, J { const X = 1; \
        public function __construct(private int $p, ?Foo $q): void {} } \
        interface K {} enum E: string { case One = 'a'; } \
        $o->m(); $o->f; A::s(); A::C; strlen('x'); f(name: 1); PHP_EOL; true; new \\DateTime();";
    has(src, "App", T::PhpIdentifier);
    has(src, "Foo\\Bar", T::PhpClass);
    has(src, "Route", T::PhpAttribute);
    has(src, "Pure", T::PhpAttribute);
    has(src, "#[", T::PhpAttribute);
    has(src, "A", T::PhpClass);
    has(src, "B", T::PhpClass);
    has(src, "I", T::PhpInterface);
    has(src, "J", T::PhpInterface);
    has(src, "K", T::PhpInterface);
    has(src, "X", T::PhpConstant);
    let typed = "<?php class A { const int|string Y = 1; public const ?Foo Z = null; }";
    has(typed, "int", T::PhpPrimitiveType);
    has(typed, "string", T::PhpPrimitiveType);
    has(typed, "Y", T::PhpConstant);
    has(typed, "Foo", T::PhpClass);
    has(typed, "Z", T::PhpConstant);
    has(src, "__construct", T::PhpFunction);
    has(src, "int", T::PhpPrimitiveType);
    has(src, "void", T::PhpPrimitiveType);
    has(src, "Foo", T::PhpClass);
    has(src, "$p", T::PhpParameter);
    has(src, "E", T::PhpClass);
    has(src, "One", T::PhpConstant);
    has(src, "m", T::PhpMethodCall);
    has(src, "f", T::PhpField);
    has(src, "s", T::PhpStaticMethodCall);
    has(src, "C", T::PhpConstant);
    has(src, "strlen", T::PhpFunctionCall);
    has(src, "name", T::PhpNamedArgument);
    has(src, "PHP_EOL", T::PhpConstant);
    has(src, "true", T::PhpKeyword);
    has(src, "\\DateTime", T::PhpClass);
}

#[test]
fn magic_class_constant_and_by_reference_declarations_use_php_attributes() {
    let src = "<?php $name = Foo::class; $object = new class {}; function &getValue(): object { return $object; }";
    let got = tags(src);
    assert_eq!(
        got.iter()
            .filter(|(text, tag)| *text == "class" && *tag == T::PhpPredefined)
            .count(),
        1,
        "::class is a predefined PHP symbol: {got:?}"
    );
    assert_eq!(
        got.iter()
            .filter(|(text, tag)| *text == "class" && *tag == T::PhpKeyword)
            .count(),
        1,
        "anonymous class retains keyword highlighting: {got:?}"
    );
    has(src, "getValue", T::PhpFunction);
    let scheme = crate::ColorScheme::darcula();
    assert!(!scheme.style(T::PhpPredefined).italic);
    assert_eq!(
        scheme.style(T::PhpPredefined).fg,
        scheme.style(T::PhpFunctionCall).fg
    );
    assert_ne!(scheme.style(T::PhpPredefined), scheme.style(T::PhpKeyword));
}

#[test]
fn strings_escapes_heredoc() {
    let src = "<?php 'a\\'b\\n'; \"x\\n\\u{1F600}\\u{zz}\\q $v {$w}\"; <<<EOT\n  t\\t $v\n  EOT;\n<<<'N'\n\\n\nN;\n`ls $d`;";
    has(src, "'a", T::PhpString);
    has(src, "\\'", T::PhpEscape);
    has(src, "b\\n'", T::PhpString);
    has(src, "\\n", T::PhpEscape);
    has(src, "\\u{1F600}", T::PhpEscape);
    has(src, "\\u{zz", T::InvalidEscapeSequence);
    has(src, "{", T::PhpBraces);
    has(src, "<<<EOT\n", T::PhpHeredocId);
    has(src, "  EOT", T::PhpHeredocId);
    has(src, "\\t", T::PhpEscape);
    has(src, "  t", T::PhpHeredocContent);
    has(src, "\\n\n", T::PhpHeredocContent);
    has(src, "`", T::PhpExecCommand);
    has(src, "ls ", T::PhpExecCommand);
    has(src, "$d", T::PhpVar);
}

#[test]
fn phpdoc() {
    let src = "<?php\n/**\n * Summary.\n * @param array<int, string> $items The items\n * @return static\n * @deprecated\n */";
    has(src, "@param", T::PhpDocTag);
    has(src, "array<int, string>", T::PhpDocIdentifier);
    has(src, "$items", T::PhpDocParameter);
    has(src, "@return", T::PhpDocTag);
    has(src, "static", T::PhpDocIdentifier);
    has(src, "@deprecated", T::PhpDocTag);
    let got = tags(src);
    assert!(got
        .iter()
        .any(|(t, tag)| *tag == T::PhpDocComment && t.contains("Summary")));
    assert!(got
        .iter()
        .any(|(t, tag)| *tag == T::PhpDocComment && t.contains("The items")));
}

#[test]
fn phpdoc_template_relationship_tags_highlight_their_types() {
    // These aliases are recognized by the native PHPDoc parser as
    // @extends/@implements/@use, including Psalm/PHPStan-prefixed forms.
    let src = "<?php\n/**\n * @template-extends Builder<User>\n * @phpstan-template-implements Collection<int, User>\n * @psalm-template-use SharedTrait<User>\n */\n";
    for tag in [
        "@template-extends",
        "@phpstan-template-implements",
        "@psalm-template-use",
    ] {
        has(src, tag, T::PhpDocTag);
    }
    for ty in [
        "Builder<User>",
        "Collection<int, User>",
        "SharedTrait<User>",
    ] {
        has(src, ty, T::PhpDocIdentifier);
    }
    let scheme = crate::ColorScheme::darcula();
    assert!(scheme.style(T::PhpDocIdentifier).fg.is_some());
}

#[test]
fn inline_html_uses_the_html_highlighter() {
    let src = "<p class=\"x\"><?= $t ?></p>";
    let got = tags(src);
    assert!(got.iter().any(|(_, t)| *t == T::Tag), "{got:?}");
    has(src, "$t", T::PhpVar);
    has(src, "<?=", T::PhpTag);
}

#[test]
fn todo_and_bad_characters() {
    has("<?php // TODO fix", "// TODO fix", T::TodoComment);
    has("<?php \u{1}", "\u{1}", T::PhpBadCharacter);
}

#[test]
fn every_php_attribute_resolves_in_builtin_schemes() {
    for name in ["Darcula", "IntelliJ Light", "High Contrast"] {
        let scheme = crate::ColorScheme::by_name(name).unwrap();
        for (key, tag, _) in crate::PHP_ATTRIBUTE_KEYS {
            assert!(
                scheme.style(*tag).fg.is_some()
                    || scheme.style(*tag).bg.is_some()
                    || scheme.style(*tag).effect_color.is_some(),
                "{name}: {key} has no color"
            );
            assert_eq!(scheme.php_attribute_style(key), Some(scheme.style(*tag)));
        }
    }
    let darcula = crate::ColorScheme::darcula();
    // rustphp Darcula: purple variables, orange keywords, italic static fields.
    assert_eq!(darcula.style(T::PhpVar).fg, Some(crate::Rgb::hex(0x9876AA)));
    assert_eq!(
        darcula.style(T::PhpKeyword).fg,
        Some(crate::Rgb::hex(0xCC7832))
    );
    assert!(darcula.style(T::PhpStaticField).italic);
    assert_eq!(
        darcula.style(T::PhpFunction).fg,
        Some(crate::Rgb::hex(0xFFC66D))
    );
}

#[test]
fn garbage_never_panics() {
    crate::common::testing::check_all(
        highlight_php,
        "<?php $a = \"{$b[\" . <<<E\n\\u{ ${ ` /** @param",
    );
}

#[test]
fn phpdoc_scopes_keep_prose_comments_and_color_magic_method_type_slots() {
    let src="<?php\n/**\n * Résumé user@example.com.\n * @return User Plain description words\n * @method static Result build(User $user, ?Options $options = null) More prose\n * @param array{\n *   id: int, child: object{name:string}\n * } $rows Description\n * See {@link Vendor\\Thing::run()}\n */";
    for ty in ["User", "Result", "?Options", "Vendor\\Thing::run()"] {
        has(src, ty, T::PhpDocIdentifier);
    }
    for parameter in ["$user", "$options", "$rows"] {
        has(src, parameter, T::PhpDocParameter);
    }
    has(src, "build", T::PhpDocMethod);
    let got = tags(src);
    assert!(got
        .iter()
        .any(|(text, tag)| *tag == T::PhpDocComment && text.contains("Plain description words")));
    assert!(!got.iter().any(|(text, tag)| *tag == T::PhpDocIdentifier
        && (text.contains("More prose") || text.contains("@example") || text.contains("\n *"))));
}

#[test]
fn native_phpdoc_distinguishes_parameters_variables_properties_templates_methods_and_markup() {
    let source = r#"<?php
/** <a href="mailto:user@example.test">Mail</a> <p>Prose</p>
 * @template T of object
 * @param list<T> $items prose $not_a_parameter
 * @psalm-param-out string $output
 * @var T $saved
 * @property-read string $title
 * @method static T find(int $id)
 * @method ping(string $message)
 * @return T
 */
"#;
    has(source, "$items", T::PhpDocParameter);
    has(source, "$output", T::PhpDocParameter);
    has(source, "$saved", T::PhpDocVar);
    has(source, "$title", T::PhpDocProperty);
    has(source, "find", T::PhpDocMethod);
    has(source, "ping", T::PhpDocMethod);
    has(source, "$id", T::PhpDocParameter);
    has(source, "T", T::PhpDocTemplateParameter);
    has(
        source,
        "<a href=\"mailto:user@example.test\">",
        T::PhpDocMarkup,
    );
    has(source, "</a>", T::PhpDocMarkup);
    assert!(tags(source)
        .iter()
        .any(|(text, tag)| *tag == T::PhpDocComment && text.contains("$not_a_parameter")));
    assert!(!tags(source)
        .iter()
        .any(|(text, tag)| *tag == T::PhpDocMarkup && text.contains("<T>")));
}
#[test]
fn visibility_categories_require_local_this_receiver_and_correct_physical_class() {
    let source="<?php class Outer {private $secret;protected $shared;private function hidden(){}protected function work(){}function subject($other){$this->hidden();$this->work();$this->secret;$this->shared;$other->hidden();new class($this->work()){private function work(){}function f(){$this->work();}};}}";
    has(source, "secret", T::PhpPrivateField);
    has(source, "shared", T::PhpProtectedField);
    has(source, "$secret", T::PhpPrivateField);
    has(source, "$shared", T::PhpProtectedField);
    has(source, "hidden", T::PhpPrivateMethodCall);
    has(source, "work", T::PhpProtectedMethodCall);
    has(source, "work", T::PhpPrivateMethodCall);
    let offset = source.find("$other->hidden").unwrap() + "$other->".len();
    let span = highlight_php(source)
        .into_iter()
        .find(|span| usize::from(span.range.start()) == offset)
        .unwrap();
    assert_eq!(span.tag, T::PhpMethodCall);
    let offset = source.find("new class($this->work").unwrap() + "new class($this->".len();
    let span = highlight_php(source)
        .into_iter()
        .find(|span| usize::from(span.range.start()) == offset)
        .unwrap();
    assert_eq!(span.tag, T::PhpProtectedMethodCall);
    let source = "<?php class A{private function p(){}static function f(){$this->p();}}";
    assert!(!highlight_php(source)
        .iter()
        .any(|span| span.tag == T::PhpPrivateMethodCall));
}
#[test]
fn native_alias_declarations_and_goto_labels_have_separate_editable_categories() {
    let source =
        "<?php use Vendor\\Package\\{Thing as Imported,Other as Second}; goto done; done: echo 1;";
    has(source, "Imported", T::PhpAliasReference);
    has(source, "Second", T::PhpAliasReference);
    assert_eq!(
        tags(source)
            .iter()
            .filter(|(text, tag)| *text == "done" && *tag == T::PhpGotoLabel)
            .count(),
        2
    );
}
