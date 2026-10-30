use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let source = Arc::new(MemorySource::new());
    let path = Path::new("/project/types.php");
    source.insert(path, &text);
    let db = PhpDb::new(source);
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    });
    (text, actions)
}
fn apply(source: &str, level: (u8, u8), title: &str) -> String {
    let (text, actions) = proposals(source, level);
    let action = actions
        .iter()
        .find(|a| a.title == title)
        .unwrap_or_else(|| {
            panic!(
                "missing {title}: {:?}",
                actions.iter().map(|a| &a.title).collect::<Vec<_>>()
            )
        });
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(
        rustphp_syntax::php::parse(&result).errors().is_empty(),
        "{result}"
    );
    result
}
fn no_inferred(source: &str, level: (u8, u8)) {
    let (_, actions) = proposals(source, level);
    assert!(
        !actions.iter().any(|a| a.title.contains("(inferred)")),
        "{source}: {actions:?}"
    );
}

#[test]
fn parameter_defaults_use_semantic_constants_arrays_arithmetic_and_preserve_modifiers() {
    for (source, ty, fragment) in [
        (
            "<?php const COUNT = 4; function run($<|>count = COUNT + 2) {}",
            "int",
            "int $count = COUNT + 2",
        ),
        (
            "<?php function run(#[Example] $<|>names = ['a', 'b']) {}",
            "array",
            "#[Example] array $names",
        ),
        (
            "<?php class Item {} function run($<|>item = new Item()) {}",
            "Item",
            "Item $item = new Item()",
        ),
        (
            "<?php function run($<|>flag = false) {}",
            "bool",
            "bool $flag = false",
        ),
    ] {
        let result = apply(
            source,
            (8, 2),
            &format!("Add declared type '{ty}' from default (inferred)"),
        );
        assert!(result.contains(fragment), "{result}");
    }
    for source in [
        "<?php function run($<|>value) {}",
        "<?php function run($<|>value = null) {}",
        "<?php function run($<|>value = MISSING) {}",
        "<?php function run(int $<|>value = 1) {}",
        "<?php function run(&$<|>value = 1) {}",
    ] {
        no_inferred(source, (8, 2));
    }
}

#[test]
fn property_types_combine_defaults_and_known_assignments_without_rewriting_values() {
    let source="<?php class Store { private $<|>value = 1; public function update(string $value) { $this->value = $value; } }";
    let result = apply(
        source,
        (8, 0),
        "Add declared property type 'int|string' (inferred)",
    );
    assert!(result.contains("private int|string $value = 1"));
    assert!(result.contains("$this->value = $value;"));
    no_inferred(source, (7, 4));
    let result = apply(
        "<?php class Store { private $<|>first = 1, $second = null; }",
        (7, 4),
        "Add declared property type '?int' (inferred)",
    );
    assert!(result.contains("private ?int $first = 1, $second = null"));
    no_inferred("<?php class Store { private $<|>value = 1; public function set($unknown) { $this->value = $unknown; } }",(8,2));
    no_inferred("<?php class Store { private $<|>value; public function set(int $value) { $this->value = $value; } }",(8,2));
    no_inferred("<?php class Store { private $<|>value = 1; }", (7, 3));
}

#[test]
fn constructor_assignments_preserve_initialization_and_use_native_parameter_and_call_types() {
    let source="<?php class Store { private $<|>value; public function __construct(int $value) { $this->value = $value; } }";
    let result = apply(
        source,
        (7, 4),
        "Add declared property type 'int' (inferred)",
    );
    assert!(result.contains("private int $value;"));
    let source="<?php function load(): string { return 'x'; } class Store { private $<|>value; public function __construct() { $this->value = load(); } }";
    assert!(apply(
        source,
        (7, 4),
        "Add declared property type 'string' (inferred)"
    )
    .contains("private string $value;"));
    for source in [
        "<?php class Store { private $<|>value; public function __construct(bool $flag) { if ($flag) $this->value = 1; } }",
        "<?php class Store { private $<|>value; public function __construct() { $this->read(); $this->value = 1; } }",
        "<?php class ParentType { public $value; } class Store extends ParentType { public $<|>value = 1; }",
    ] {no_inferred(source,(8,2));}
}

#[test]
fn return_inference_handles_calls_branch_unions_nullable_intersections_and_dnf_levels() {
    assert!(apply("<?php function value(): int { return 1; } function get<|>Value() { $x = value(); return $x; }",(7,0),"Add declared return type 'int' (inferred)").contains("getValue(): int"));
    let nullable =
        "<?php function get<|>Value(bool $flag) { if ($flag) return 1; else return null; }";
    assert!(apply(
        nullable,
        (7, 1),
        "Add declared return type '?int' (inferred)"
    )
    .contains(": ?int"));
    no_inferred(nullable, (7, 0));
    let union = "<?php function get<|>Value(bool $flag) { if ($flag) return 1; else return 'x'; }";
    assert!(apply(
        union,
        (8, 0),
        "Add declared return type 'int|string' (inferred)"
    )
    .contains(": int|string"));
    no_inferred(union, (7, 4));
    let intersection =
        "<?php interface A {} interface B {} function get<|>Value(A&B $value) { return $value; }";
    assert!(apply(
        intersection,
        (8, 1),
        "Add declared return type 'A&B' (inferred)"
    )
    .contains(": A&B"));
    no_inferred(intersection, (8, 0));
    let dnf="<?php interface A {} interface B {} class Other {} function get<|>Value(bool $flag, A&B $value) { return $flag ? $value : new Other(); }";
    assert!(apply(
        dnf,
        (8, 2),
        "Add declared return type '(A&B)|Other' (inferred)"
    )
    .contains(": (A&B)|Other"));
    no_inferred(dnf, (8, 1));
}

#[test]
fn return_inference_refuses_fallthrough_bare_unknown_and_generator_contracts() {
    for source in [
        "<?php function get<|>Value(bool $flag) { if ($flag) return 1; }",
        "<?php function get<|>Value(bool $flag) { if ($flag) return; return 1; }",
        "<?php function get<|>Value($unknown) { return $unknown; }",
        "<?php function get<|>Value() { yield 1; }",
        "<?php function get<|>Value(): string { return 'x'; }",
        "<?php function get<|>Value() { while (true) { break; } }",
    ] {
        no_inferred(source, (8, 2));
    }
}

#[test]
fn never_is_proven_across_branches_known_calls_and_finally_but_not_catches_or_breaks() {
    for source in [
        "<?php class Failure extends \\Exception {} function fai<|>l() { throw new Failure(); }",
        "<?php class Failure extends \\Exception {} function fai<|>l(bool $flag) { if ($flag) throw new Failure(); else exit(1); }",
        "<?php function abort(): never { exit; } function fai<|>l() { abort(); }",
        "<?php class Failure extends \\Exception {} function fai<|>l() { try { return 1; } finally { throw new Failure(); } }",
        "<?php function fai<|>l() { while (true) {} }",
    ] {
        assert!(apply(source,(8,1),"Add declared return type 'never' (inferred)").contains(": never"));
        let (_,actions)=proposals(source,(8,0)); assert!(!actions.iter().any(|a|a.title.contains("'never'")));
    }
    no_inferred("<?php class Failure extends \\Exception {} function fai<|>l() { try { throw new Failure(); } catch (Failure $e) {} }",(8,1));
    let result = apply(
        "<?php function val<|>ue() { return 1; return 'unreachable'; }",
        (8, 0),
        "Add declared return type 'int' (inferred)",
    );
    assert!(result.contains(": int"));
}

#[test]
fn inference_erases_array_shapes_and_redundant_object_unions_to_valid_native_bases() {
    let source="<?php function get<|>Value(bool $flag) { if ($flag) return ['a'=>1]; else return ['b'=>'x']; }";
    assert!(apply(
        source,
        (7, 0),
        "Add declared return type 'array' (inferred)"
    )
    .contains(": array"));
    let source="<?php class Item {} function get<|>Value(bool $flag, object $value) { return $flag ? $value : new Item(); }";
    assert!(apply(
        source,
        (7, 2),
        "Add declared return type 'object' (inferred)"
    )
    .contains(": object"));
    let source="<?php interface A {} interface B {} class Store { private $<|>value; public function __construct(A&B $value) { $this->value=$value; } }";
    assert!(apply(
        source,
        (8, 1),
        "Add declared property type 'A&B' (inferred)"
    )
    .contains("private A&B $value"));
    no_inferred(source, (8, 0));
    let source = "<?php class Store { private $<|>value = null; }";
    no_inferred(source, (8, 2));
}

#[test]
fn inferred_parameter_types_do_not_narrow_inherited_contracts_or_replace_native_phpdoc_actions() {
    no_inferred("<?php class Base { public function run($value) {} } class Child extends Base { public function run($<|>value=1) {} }",(8,2));
    let (text, actions) = proposals(
        "<?php /** @param string $value */ function run($<|>value='x') {}",
        (8, 2),
    );
    assert!(actions
        .iter()
        .any(|a| a.title == "Add declared type 'string' from PHPDoc"));
    assert!(
        !actions
            .iter()
            .any(|a| a.title.contains("from default (inferred)")),
        "{text}: {actions:?}"
    );
}

#[test]
fn magic_parameter_contracts_are_preserved() {
    no_inferred(
        "<?php class Bag { function __set($name, $<|>value = 1) {} }",
        (8, 2),
    );
}

#[test]
fn structured_closure_results_lower_to_native_closure_without_doc_signature_syntax() {
    let result = apply(
        "<?php namespace App; function make<|>() { return static fn(int $value): string => (string) $value; }",
        (8, 0),
        "Add declared return type '\\Closure' (inferred)",
    );
    assert!(result.contains("function make(): \\Closure"), "{result}");
    assert!(!result.contains("Closure(int"), "{result}");
    let result = apply(
        "<?php function make<|>(bool $null) { if ($null) { return null; } return static fn(): int => 1; }",
        (7, 4),
        "Add declared return type '?Closure' (inferred)",
    );
    assert!(
        result.contains("function make(bool $null): ?Closure"),
        "{result}"
    );
}

#[test]
fn anonymous_class_inferred_native_declaration_projects_to_legal_object() {
    let updated = apply(
        "<?php function pro<|>duce(){return new class{public function value():int{return 1;}};}",
        (8, 2),
        "Add declared return type 'object' (inferred)",
    );
    assert!(updated.contains("produce(): object"));
    assert!(!updated.contains('\0'));
    assert!(!updated.contains("anonymous:"));
}
