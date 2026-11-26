//! The bundled PHP, Blade and Twig grammars on sample files
//! (`tests/bundled/*`): key scopes and highlight tags.

use std::path::Path;

use rustphp_textmate::bundled::{self, BundledLanguage};
use rustphp_textmate::{tokenize_line, StackState};

/// Per line: `(text, scopes without the root, tag)` of every token.
type Line = Vec<(String, Vec<String>, Option<&'static str>)>;

fn tokenize(language: BundledLanguage, file: &str) -> Vec<Line> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/bundled")
        .join(file);
    let text = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    assert_eq!(bundled::language_for_file_name(file), Some(language));
    let grammar = bundled::grammar(language).unwrap();
    assert_eq!(grammar.scope_name(), language.scope_name);
    let mut state = StackState::default();
    text.lines()
        .map(|line| {
            tokenize_line(&grammar, line, &mut state)
                .into_iter()
                .map(|t| {
                    (
                        line[t.range.clone()].to_string(),
                        t.scopes[1..].to_vec(),
                        t.tag(),
                    )
                })
                .collect()
        })
        .collect()
}

/// The first token of `line` whose text is `piece`: its scopes and tag.
fn find<'a>(line: &'a Line, piece: &str) -> (&'a [String], Option<&'static str>) {
    let (_, scopes, tag) = line
        .iter()
        .find(|(text, _, _)| text == piece)
        .unwrap_or_else(|| panic!("{piece:?} in {line:?}"));
    (scopes, *tag)
}

fn has(scopes: &[String], prefix: &str) -> bool {
    scopes
        .iter()
        .any(|s| s == prefix || s.starts_with(&format!("{prefix}.")))
}

/// Asserts a token `piece` of `line` has a scope starting with `scope`
/// and the highlight tag `tag`.
#[track_caller]
fn check(line: &Line, piece: &str, scope: &str, tag: Option<&str>) {
    let Some((_, scopes, actual)) = line
        .iter()
        .find(|(text, scopes, _)| text == piece && has(scopes, scope))
    else {
        panic!("no {piece:?} with {scope} in {line:?}");
    };
    assert_eq!(*actual, tag, "{piece:?} {scopes:?}");
}

#[test]
fn php_tags_code_strings_and_inline_html() {
    let lines = tokenize(bundled::PHP, "sample.php");
    // Inline HTML before any PHP tag.
    check(&lines[1], "html", "entity.name.tag.html", Some("Tag"));
    // `<?= … ?>` inside HTML (an injection of the PHP grammar).
    check(
        &lines[2],
        "<?=",
        "punctuation.section.embedded.begin.php",
        Some("Keyword"),
    );
    check(
        &lines[2],
        "htmlspecialchars",
        "support.function",
        Some("Builtin"),
    );
    check(&lines[2], "title", "variable.other.php", Some("Variable"));
    check(
        &lines[2],
        ">",
        "punctuation.section.embedded.end.php",
        Some("Keyword"),
    );
    // `<?php … ?>` inside an attribute string: code, not string.
    check(
        &lines[3],
        "<?php",
        "meta.embedded.line.php",
        Some("Keyword"),
    );
    check(
        &lines[3],
        "echo",
        "support.function.construct.output.php",
        Some("Builtin"),
    );
    check(&lines[3], "class", "variable.other.php", Some("Variable"));
    check(&lines[3], ";", "source.php", None);
    // A PHP block.
    check(
        &lines[4],
        "<?php",
        "punctuation.section.embedded.begin.php",
        Some("Keyword"),
    );
    check(&lines[5], "declare", "keyword.control", Some("Keyword"));
    check(&lines[5], "1", "constant.numeric", Some("Number"));
    check(
        &lines[7],
        "namespace",
        "keyword.other.namespace.php",
        Some("Keyword"),
    );
    check(
        &lines[9],
        "//",
        "comment.line.double-slash.php",
        Some("Comment"),
    );
    check(
        &lines[10],
        "function",
        "storage.type.function.php",
        Some("Keyword"),
    );
    check(
        &lines[10],
        "greet",
        "entity.name.function.php",
        Some("FunctionDefinition"),
    );
    check(
        &lines[10],
        "string",
        "keyword.other.type.php",
        Some("Keyword"),
    );
    check(&lines[10], "3", "constant.numeric", Some("Number"));
    // Interpolation in a double-quoted string: `{$name}` and `$count`.
    let line = &lines[12];
    check(line, "Hello ", "string.quoted.double.php", Some("String"));
    check(line, "{", "string.quoted.double.php", Some("String"));
    check(line, "name", "variable.other.php", Some("Variable"));
    check(line, "count", "variable.other.php", Some("Variable"));
    let (scopes, _) = find(line, "count");
    assert!(has(scopes, "string.quoted.double.php"), "{scopes:?}");
    check(
        &lines[13],
        "return",
        "keyword.control.return.php",
        Some("Keyword"),
    );
    check(
        &lines[13],
        "done",
        "string.quoted.single.php",
        Some("String"),
    );
    check(&lines[16], "final", "storage.modifier", Some("Keyword"));
    check(
        &lines[16],
        "Greeter",
        "entity.name.type.class.php",
        Some("ClassDefinition"),
    );
    // `?>` closes the block; HTML follows again.
    check(
        &lines[20],
        ">",
        "punctuation.section.embedded.end.php",
        Some("Keyword"),
    );
    let (scopes, tag) = find(&lines[21], "Inline HTML");
    assert!(scopes.is_empty(), "{scopes:?}");
    assert_eq!(tag, None);
    check(&lines[21], "p", "entity.name.tag.html", Some("Tag"));
    // HTML embeds JavaScript.
    check(&lines[22], "const", "source.js", Some("Keyword"));
    check(&lines[22], "42", "constant.numeric", Some("Number"));
}

#[test]
fn blade_echoes_directives_and_comments() {
    let lines = tokenize(bundled::BLADE, "welcome.blade.php");
    check(&lines[0], "div", "entity.name.tag.html", Some("Tag"));
    check(
        &lines[0],
        "class",
        "entity.other.attribute-name.html",
        Some("Key"),
    );
    // `{{ … }}` echoes PHP expressions.
    check(&lines[1], "{{", "meta.function.echo.blade", Some("Keyword"));
    check(&lines[1], "user", "variable.other.php", Some("Variable"));
    check(&lines[1], "->", "keyword.operator", Some("Operator"));
    check(&lines[1], "}}", "meta.function.echo.blade", Some("Keyword"));
    check(
        &lines[2],
        "{!!",
        "meta.function.echo.blade",
        Some("Keyword"),
    );
    check(&lines[2], "html", "variable.other.php", Some("Variable"));
    // `@directive (…)` with a PHP condition.
    check(&lines[3], "@if ", "keyword.blade", Some("Keyword"));
    check(&lines[3], "count", "source.php", Some("Variable"));
    check(&lines[3], "0", "constant.numeric", Some("Number"));
    check(&lines[4], "span", "entity.name.tag.html", Some("Tag"));
    check(&lines[4], "{{", "meta.function.echo.blade", Some("Keyword"));
    check(&lines[5], "@endif", "keyword.blade", Some("Keyword"));
    check(
        &lines[6],
        " a Blade comment ",
        "comment.block.blade",
        Some("Comment"),
    );
}

#[test]
fn twig_statements_expressions_and_comments() {
    let lines = tokenize(bundled::TWIG, "page.html.twig");
    check(
        &lines[0],
        "{%",
        "meta.tag.template.block.twig",
        Some("Keyword"),
    );
    check(
        &lines[0],
        "extends",
        "keyword.control.twig",
        Some("Keyword"),
    );
    check(
        &lines[0],
        "base.html.twig",
        "string.quoted.double.twig",
        Some("String"),
    );
    check(
        &lines[0],
        "%}",
        "punctuation.section.tag.twig",
        Some("Keyword"),
    );
    check(&lines[2], "h1", "entity.name.tag", Some("Tag"));
    check(
        &lines[2],
        "{{",
        "meta.tag.template.value.twig",
        Some("Keyword"),
    );
    check(&lines[2], "title", "variable.other.twig", Some("Variable"));
    check(&lines[2], "|", "keyword.operator", Some("Operator"));
    check(&lines[2], "upper", "support.function.twig", Some("Builtin"));
    check(
        &lines[3],
        " a Twig comment ",
        "comment.block.twig",
        Some("Comment"),
    );
    check(&lines[4], "for", "keyword.control.twig", Some("Keyword"));
    check(
        &lines[5],
        "name",
        "variable.other.property.twig",
        Some("Variable"),
    );
    check(&lines[6], "endfor", "keyword.control.twig", Some("Keyword"));
}

/// Every pattern the bundled grammars use is either translated or listed
/// as unsupported; the root grammars must keep the vast majority.
#[test]
fn bundled_patterns_mostly_compile() {
    for language in bundled::LANGUAGES {
        let grammar = bundled::grammar(language).unwrap();
        let unsupported = grammar.unsupported_patterns().len();
        assert!(
            unsupported <= 25,
            "{}: {unsupported} unsupported patterns: {:?}",
            language.name,
            grammar.unsupported_patterns()
        );
    }
}

/// A long, realistic PHP file tokenizes quickly (the grammars are large and
/// the injections are tried at every position).
#[test]
fn a_large_php_file_tokenizes_quickly() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bundled/sample.php");
    let sample = std::fs::read_to_string(path).unwrap();
    let grammar = bundled::grammar(bundled::PHP).unwrap();
    // Warm up the lazily compiled patterns.
    let mut state = StackState::default();
    for line in sample.lines() {
        tokenize_line(&grammar, line, &mut state);
    }
    let start = std::time::Instant::now();
    let mut state = StackState::default();
    let mut lines = 0;
    for _ in 0..100 {
        for line in sample.lines() {
            tokenize_line(&grammar, line, &mut state);
            lines += 1;
        }
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(20),
        "{lines} lines took {elapsed:?}"
    );
}
