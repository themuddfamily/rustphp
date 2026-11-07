use super::*;
use rustphp_semantic::php::MemorySource;

fn run(code: &str) -> Vec<Problem> {
    let source = Arc::new(MemorySource::new());
    let path = Path::new("/project/docs.php");
    source.insert(path, code);
    source.insert(
        "/project/types.php",
        "<?php namespace Domain; class User { function name(): string { return 'user'; } }",
    );
    let db = PhpDb::new(source);
    inspect(&db, path)
        .into_iter()
        .filter(|p| {
            matches!(
                p.diagnostic.code.as_str(),
                REDUNDANT_DOC | REDUNDANT_VAR_DOC
            )
        })
        .collect()
}
fn fixed(code: &str, problem: &Problem) -> String {
    rustphp_syntax::printer::apply_text_edits(code, &problem.fixes[0].edits).unwrap()
}

#[test]
fn plain_native_duplicate_block_is_removed_and_types_resolve_import_aliases() {
    let code = "<?php\nnamespace Client;\nuse Domain\\User as Person;\n/**\n * @param Person $user\n * @return \\Domain\\User\n */\nfunction target(Person $user): Person { return $user; }\n";
    let hits = run(code);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].diagnostic.code, REDUNDANT_DOC);
    let text = fixed(code, &hits[0]);
    assert!(!text.contains("@param"));
    assert!(text.contains("function target(Person $user): Person"));
    assert!(rustphp_syntax::php::parse(&text).errors().is_empty());
}

#[test]
fn descriptions_refinements_and_metadata_survive_tag_fixes() {
    let code = "<?php\n/**\n * User-facing documentation.\n * @param int $id\n * @param string $name user-visible name\n * @return positive-int\n * @deprecated use lookup()\n */\nfunction target(int $id, string $name): int { return $id; }\n";
    // A described block with one type-only tag is not redundant as a whole
    // (rustphp reports the comment, never a single tag of a described block).
    assert!(run(code).is_empty());
    let code = "<?php\n/**\n * @param int $id\n * @param string $name\n * @return int\n */\nfunction target(int $id, string $name): int { return $id; }\n";
    let hits = run(code);
    assert_eq!(hits.len(), 1);
    let text = fixed(code, &hits[0]);
    assert!(!text.contains("/**"), "{text}");
    assert!(rustphp_syntax::php::parse(&text).errors().is_empty());
    assert!(run("<?php /** @param list<int> $ids */ function target(array $ids) {}").is_empty());
    assert!(
        run("<?php /** @return int explained */ function target(): int { return 1; }").is_empty()
    );
}

#[test]
fn properties_promoted_params_nullable_variadics_and_references_use_native_contracts() {
    for code in [
        "<?php class C { /** @var int */ public int $count; }",
        "<?php class C { /** @param int $id */ function __construct(public int $id) {} }",
        "<?php /** @param int ...$ids */ function target(int ...$ids) {}",
        "<?php /** @param int &$id */ function target(int &$id) {}",
        "<?php /** @param ?int $id */ function target(int $id = null) {}",
        "<?php /** @return void */ function target(): void {}",
    ] {
        assert_eq!(run(code).len(), 1, "{code}");
    }
    assert!(run("<?php /** @param int $id */ function target(?int $id) {}").is_empty());
    assert!(run("<?php /** @var int $other */ class C { public int $value; }").is_empty());
    assert!(run("<?php /** @param array<int> $ids */ function target(int ...$ids) {}").is_empty());
}

#[test]
fn inline_annotations_are_compared_to_annotation_free_inference() {
    for code in [
        "<?php /** @var int $value */ $value = 1;",
        "<?php use Domain\\User; /** @var User */ $user = new User();",
        "<?php function target(int $value) { /** @var int $value */ echo $value; }",
        "<?php function target() { $value = 1; /** @var int $value */ echo $value; }",
        "<?php function target(?int $value) { if ($value !== null) { /** @var int $value */ echo $value; } }",
    ] { let hits = run(code); assert_eq!(hits.len(), 1, "{code}"); assert_eq!(hits[0].diagnostic.code, REDUNDANT_VAR_DOC); }
    for code in [
        "<?php function target($value) { /** @var int $value */ echo $value; }",
        "<?php function target($value) { /** @var int $value */ echo $value; /** @var int $value */ echo $value; }",
        "<?php function target($value) { /** @var int $value */ $value = $value + 1; }",
        "<?php function target() { /** @var int $value */ echo $value; }",
        "<?php function target(bool $flag) { if ($flag) { $value = 1; } /** @var int $value */ echo $value; }",
        "<?php function target($values) { /** @var int $value */ foreach ($values as $value) { echo $value; } }",
    ] { assert!(run(code).is_empty(), "{code}"); }
}

#[test]
fn multiline_metadata_crlf_and_unicode_are_preserved() {
    let code = "<?php\r\n/**\r\n * Héllo.\r\n * @param\tint $é\r\n * @custom keep this\r\n */\r\nfunction target(int $é) {}\r\n";
    let hits = run(code);
    assert_eq!(hits.len(), 1);
    let text = fixed(code, &hits[0]);
    assert!(text.contains("Héllo.\r\n"));
    assert!(text.contains("@custom keep this\r\n"));
    assert!(!text.contains("@param"));
}

#[test]
fn closure_annotation_baselines_use_the_containing_function_and_keep_capture_facts() {
    let code = "<?php function target() { $value = 1; $fn = function() use ($value) { /** @var int $value */ echo $value; }; }";
    assert_eq!(run(code).len(), 1);
    assert!(run("<?php function target($value) { $fn = function() use ($value) { /** @var int $value */ echo $value; }; }").is_empty());
}

#[test]
fn invalid_return_variable_and_conflicting_reference_metadata_are_retained() {
    assert!(
        run("<?php /** @return int $result */ function target(): int { return 1; }").is_empty()
    );
    assert!(run("<?php /** @param int &$value */ function target(int $value) {}").is_empty());
}

#[test]
fn annotation_free_file_baselines_preserve_alias_context_and_echo_reads() {
    let code = "<?php namespace One;use Domain\\First as Item;/** @var Item */ $first=new Item();";
    assert_eq!(run(code).len(), 1);
    let cross_namespace = "<?php namespace One;use Domain\\First as Item;$value=new Item();namespace Two;use Domain\\Second as Item;/** @var Item $value */ echo $value;";
    assert!(run(cross_namespace).is_empty());
    let code = "<?php function target(int $value){$fn=function()use($value){/** @var int $value */ echo $value;};}";
    assert_eq!(run(code).len(), 1);
    let code = "<?php function target($value){$fn=function()use(&$value){/** @var int $value */ echo $value;};}";
    assert!(run(code).is_empty());
}
