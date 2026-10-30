//! Source-plan fixtures. Runtime verification is coordinated by the root agent.
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::sync::Arc;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (p, text) in files {
            source.insert(*p, text);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
        }
    }
    fn plan(
        &self,
        needle: &str,
        options: &EncapsulateFieldOptions,
    ) -> Result<PhpRefactoring, String> {
        let file = &self.files[0];
        let text = self.db.text(file).unwrap();
        encapsulate_field(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            file,
            TextSize::from(text.find(needle).unwrap() as u32),
            options,
        )
    }
    fn after(&self, plan: &PhpRefactoring, file: &str) -> String {
        apply_edits(
            &self.db.text(Path::new(file)).unwrap(),
            &plan.edits_for(Path::new(file)),
        )
    }
}
fn defaults() -> EncapsulateFieldOptions {
    EncapsulateFieldOptions::default()
}

#[test]
fn native_reads_and_assignment_expressions_use_accessors_with_once_only_receiver() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public int $value = 1; public function own() { $this->value++; } }",
        ),
        (
            "/p/use.php",
            "<?php function make(): C { return new C; } function run(C $c) { $read = $c->value; $assigned = make()->value = 5; return [$read, $assigned]; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let owner = f.after(&plan, "/p/C.php");
    let uses = f.after(&plan, "/p/use.php");
    assert!(owner.contains("private int $value = 1;"), "{owner}");
    assert!(owner.contains("function getValue(): int"));
    assert!(owner.contains("function setValue(int $value): int"));
    assert!(owner.contains("return $this->value = $value;"));
    assert!(owner.contains("$this->value++"));
    assert!(uses.contains("$read = $c->getValue()"));
    assert!(uses.contains("$assigned = make()->setValue(5)"), "{uses}");
    assert_eq!(uses.matches("make()").count(), 2); // declaration + original receiver
}

#[test]
fn compound_increment_and_array_mutations_keep_original_operator_and_receiver_count() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value = []; }"),
        (
            "/p/use.php",
            "<?php function make(): C { return new C; } function run(C $c, $amount, $key) { $a = make()->value += $amount; $b = $c->value++; ++$c->value; $c->value[$key] = $amount; $c->value[] = 4; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let uses = f.after(&plan, "/p/use.php");
    assert!(
        uses.contains("make()->updateValue(function (&$__encapsulated_value) use (&$amount)"),
        "{uses}"
    );
    assert!(uses.contains("return $__encapsulated_value += $amount;"));
    assert!(uses.contains("return $__encapsulated_value++;"));
    assert!(uses.contains("return ++$__encapsulated_value;"));
    assert!(uses.contains("$__encapsulated_value[$key] = $amount"));
    assert!(uses.contains("updateArrayValue("));
    assert!(uses.contains("$__encapsulated_value[] = 4"));
    assert_eq!(uses.matches("make()").count(), 2);
    let owner = f.after(&plan, "/p/C.php");
    assert!(owner.contains("function updateValue(callable $operation)"));
    assert!(owner.contains("return $operation($this->value);"));
    assert!(plan.warnings.iter().any(|w| w.contains("by reference")));
}

#[test]
fn nested_rhs_reads_are_composed_into_mutation_callbacks() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public int $value = 1; }"),
        (
            "/p/use.php",
            "<?php function run(C $c) { return $c->value += $c->value; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let uses = f.after(&plan, "/p/use.php");
    assert!(uses.contains("use (&$c)"), "{uses}");
    assert!(uses.contains("return $__encapsulated_value += $c->getValue();"));
}

#[test]
fn static_fields_and_promoted_properties_preserve_native_declarations() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public static int $value = 2; }",
        ),
        (
            "/p/use.php",
            "<?php $read = C::$value; C::$value = 3; C::$value++;",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let owner = f.after(&plan, "/p/C.php");
    let uses = f.after(&plan, "/p/use.php");
    assert!(owner.contains("private static int $value = 2;"));
    assert!(owner.contains("public static function getValue(): int"));
    assert!(owner.contains("return self::$value;"));
    assert!(uses.contains("C::getValue()"));
    assert!(uses.contains("C::setValue(3)"));
    assert!(uses.contains("C::updateValue("));
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function __construct(public ?string $value = null) {} }",
        ),
        (
            "/p/use.php",
            "<?php function run(C $c) { return $c->value; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let owner = f.after(&plan, "/p/C.php");
    assert!(
        owner.contains("__construct(private ?string $value = null)"),
        "{owner}"
    );
    assert!(owner.contains("function getValue(): ?string"));
}

#[test]
fn readonly_retains_owner_initialization_and_omits_setters() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public readonly int $value; public function __construct(int $v) { $this->value = $v; } }",
        ),
        (
            "/p/use.php",
            "<?php function run(C $c) { return $c->value; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let owner = f.after(&plan, "/p/C.php");
    assert!(owner.contains("private readonly int $value"));
    assert!(owner.contains("$this->value = $v"));
    assert!(owner.contains("function getValue(): int"));
    assert!(!owner.contains("function setValue"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public readonly int $value; }"),
        ("/p/use.php", "<?php function run(C $c) { $c->value = 3; }"),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("readonly"));
}

#[test]
fn reference_aliases_binding_and_known_reference_arguments_are_explicit() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/use.php",
            "<?php function touchValue(&$v) { $v++; } function aliasValue(C $c) { $alias =& $c->value; } function bindValue(C $c, &$v) { $c->value =& $v; } function callValue(C $c) { touchValue($c->value); } function arrayValue(C $c) { $list = [&$c->value]; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let uses = f.after(&plan, "/p/use.php");
    assert!(uses.contains("$alias =& $c->referenceValue()"), "{uses}");
    assert!(uses.contains("$c->bindValue($v)"));
    assert!(uses.contains("touchValue($c->referenceValue())"));
    assert!(uses.contains("[&$c->referenceValue()]"));
    let owner = f.after(&plan, "/p/C.php");
    assert!(owner.contains("function &referenceValue()"));
    assert!(owner.contains("function &bindValue(&$value)"));
    assert!(plan.warnings.iter().any(|w| w.contains("reference")));
}

#[test]
fn a_receiver_unproven_after_property_reference_escape_still_refuses_encapsulation() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        ("/p/use.php", "<?php function touchValue(&$v) { $v++; } function run(C $c, &$v) { $alias =& $c->value; $c->value =& $v; touchValue($c->value); $list = [&$c->value]; }"),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("unproven property receiver"));
}

#[test]
fn isset_empty_coalesce_unset_and_nullsafe_reads_preserve_suppression() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public ?int $value; }"),
        (
            "/p/use.php",
            "<?php function run(?C $c) { $a = isset($c->value); $b = empty($c->value); $d = $c->value ?? 9; $e = $c?->value; unset($c->value); $f = isset($c?->value); }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let uses = f.after(&plan, "/p/use.php");
    assert!(uses.contains("\\C::hasValue($c)"), "{uses}");
    assert!(uses.contains("\\C::isEmptyValue($c)"));
    assert!(uses.contains("\\C::peekValue($c) ?? 9"));
    assert!(uses.contains("$c?->getValue()"));
    assert!(uses.contains("\\C::unsetValue($c);"));
    assert!(uses.contains("\\C::hasValue($c)"));
}

#[test]
fn grouped_fields_custom_names_visibility_and_php56_untyped_api_are_preserved() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { /** @var int */ public $other = 1, $value = 2; }",
        ),
        (
            "/p/use.php",
            "<?php function run(C $c) { return [$c->value]; }",
        ),
    ]);
    let options = EncapsulateFieldOptions {
        getter_name: "readValue".into(),
        setter_name: "writeValue".into(),
        visibility: Visibility::Protected,
    };
    let plan = f.plan("$value", &options).unwrap();
    let owner = f.after(&plan, "/p/C.php");
    assert!(owner.contains("public $other = 1;"), "{owner}");
    assert!(owner.contains("protected $value = 2;"));
    assert_eq!(owner.matches("@var int").count(), 2);
    assert!(owner.contains("function readValue()\n"));
    assert!(owner.contains("function writeValue($value)\n"));
    assert!(!owner.contains(": int"));
    assert!(f.after(&plan, "/p/use.php").contains("[$c->readValue()]"));
}

#[test]
fn inherited_usages_follow_the_same_storage_and_accessor_conflicts_refuse() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public int $value = 1; }"),
        (
            "/p/D.php",
            "<?php class D extends C { public function read() { return $this->value; } }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    assert!(f.after(&plan, "/p/D.php").contains("$this->getValue()"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/D.php",
            "<?php class D extends C { public function GETVALUE() {} }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("conflicts"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        ("/p/D.php", "<?php class D extends C { public $value; }"),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("redeclares"));
}

#[test]
fn dynamic_and_union_receivers_do_not_get_guessed() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/use.php",
            "<?php function run(C $c, $key) { return $c->{$key}; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("dynamic"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/use.php",
            "<?php class D { public $value; } function run(C|D $c) { return $c->value; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("ambiguous"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        ("/p/use.php", "<?php function run($c) { return $c->value; }"),
    ]);
    assert!(f.plan("$value", &defaults()).is_err());
}

#[test]
fn unrelated_same_named_fields_and_owner_dynamic_access_remain_direct() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public $value; public function own($key) { return $this->{$key}; } }",
        ),
        (
            "/p/use.php",
            "<?php class D { public $value; } function run(D $d) { return $d->value; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    assert!(plan.edits_for(Path::new("/p/use.php")).is_empty());
    assert!(f.after(&plan, "/p/C.php").contains("$this->{$key}"));
}

#[test]
fn undefined_captures_scope_sensitive_mutations_and_reserved_names_refuse() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/use.php",
            "<?php function run(C $c) { $c->value += $undefined; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("Define $undefined"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value; }"),
        (
            "/p/use.php",
            "<?php function run(C $c) { $c->value += func_num_args(); }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("scope-sensitive"));
    let options = EncapsulateFieldOptions {
        getter_name: "updateValue".into(),
        ..defaults()
    };
    assert!(f
        .plan("$value", &options)
        .unwrap_err()
        .contains("helper names"));
}

#[test]
fn uninitialized_native_array_mutations_and_coalesce_assignment_have_distinct_helpers() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public array $value; }"),
        (
            "/p/use.php",
            "<?php function run(C $c, $fallback) { $c->value[] = 1; $c->value ??= $fallback; }",
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let uses = f.after(&plan, "/p/use.php");
    assert!(uses.contains("updateArrayValue("), "{uses}");
    assert!(uses.contains("coalesceSetValue(function () use (&$fallback)"));
    let owner = f.after(&plan, "/p/C.php");
    assert!(owner.contains("if (!isset($this->value)) { $this->value = []; }"));
    assert!(owner.contains("return $this->value ??= $value();"));
}

#[test]
fn asymmetric_hooks_and_inherited_storage_redeclarations_are_explicit_guards() {
    for declaration in [
        "public protected(set) int $value = 1;",
        "public int $value { get => 1; }",
        "public int $value { get => $this->value; set { $this->value = $value; } }",
    ] {
        let source = format!("<?php class C {{ {declaration} }}");
        let f = Fixture::new(&[("/p/C.php", &source)]);
        assert!(f.plan("$value", &defaults()).is_err(), "{source}");
    }
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public static $value = 1; }"),
        (
            "/p/D.php",
            "<?php class D extends C { public static $value = 2; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("redeclares"));
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value = 1; }"),
        (
            "/p/D.php",
            "<?php trait ReadsField { public function read() { return $this->value; } } class D extends C { use ReadsField; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("descendant trait"));
}

#[test]
fn simple_and_curly_string_interpolation_invoke_the_getter_instead_of_printing_parentheses() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value = 'text'; }"),
        (
            "/p/use.php",
            r#"<?php function run(C $c) { return "$c->value / {$c->value}"; }"#,
        ),
    ]);
    let plan = f.plan("$value", &defaults()).unwrap();
    let after = f.after(&plan, "/p/use.php");
    assert!(
        after.contains(r#""{$c->getValue()} / {$c->getValue()}""#),
        "{after}"
    );
}

#[test]
fn descendant_trait_storage_redeclaration_is_not_mistaken_for_inherited_storage() {
    let f = Fixture::new(&[
        ("/p/C.php", "<?php class C { public $value = 1; }"),
        (
            "/p/D.php",
            "<?php trait HasValue { public $value = 2; } class D extends C { use HasValue; }",
        ),
    ]);
    assert!(f
        .plan("$value", &defaults())
        .unwrap_err()
        .contains("redeclares"));
}
