//! Full source-to-inspection fixtures, unexecuted during feature implementation.
use super::*;
use crate::php::{inspect_with, Options};
use rustphp_semantic::php::MemorySource;
fn diagnostics(code: &str, level: (u8, u8), id: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(
        &db,
        Path::new("/p/main.php"),
        &Options {
            level: Some(level),
            ..Default::default()
        },
    )
    .into_iter()
    .filter(|p| p.diagnostic.code == id)
    .map(|p| p.diagnostic.message)
    .collect()
}
fn has(code: &str, id: &str) -> bool {
    !diagnostics(code, (8, 5), id).is_empty()
}
#[test]
fn readonly_initialization_scope_changes_in_84_without_constructor_only_restriction() {
    let code="<?php class A{public readonly int $x;function init(){$this->x=1;}}class B extends A{function init(){$this->x=2;}}";
    assert_eq!(diagnostics(code, (8, 3), READONLY_PROPERTY).len(), 1);
    assert!(diagnostics(code, (8, 4), READONLY_PROPERTY).is_empty());
    assert!(has(
        "<?php class A{public readonly int $x;}function f(A $a){$a->x=1;}",
        READONLY_PROPERTY
    ));
}
#[test]
fn readonly_explicit_private_set_stays_private_in_84() {
    assert!(has("<?php class A{public private(set) readonly int $x;}class B extends A{function f(){$this->x=1;}}",READONLY_PROPERTY));
}
#[test]
fn readonly_declaration_and_proven_repeat_checks_do_not_guess_object_lifecycle() {
    assert!(has(
        "<?php class A{public readonly $x;public static readonly int $y;public readonly int $z=1;}",
        READONLY_PROPERTY
    ));
    assert!(has(
        "<?php class A{public readonly int $x;function f(){$this->x=1;$this->x=2;}}",
        READONLY_PROPERTY
    ));
    assert!(has(
        "<?php class A{function __construct(public readonly int $x){$this->x=1;}}",
        READONLY_PROPERTY
    ));
    assert!(!has(
        "<?php class A{public readonly int $x;function hydrate(int $v){$this->x=$v;}}",
        READONLY_PROPERTY
    ));
}
#[test]
fn readonly_clone_direct_reinitialization_and_reference_versions_are_distinct() {
    let direct = "<?php class A{public readonly int $x;function __clone(){$this->x=1;}}";
    assert!(diagnostics(direct, (8, 3), READONLY_PROPERTY).is_empty());
    let reference = "<?php class A{public readonly int $x;function __clone(){$r=&$this->x;}}";
    assert!(!diagnostics(reference, (8, 2), READONLY_PROPERTY).is_empty());
    assert!(diagnostics(reference, (8, 3), READONLY_PROPERTY).is_empty());
    assert!(!diagnostics(reference, (8, 4), READONLY_PROPERTY).is_empty());
}
#[test]
fn readonly_arrays_references_and_interior_objects_have_different_effects() {
    assert!(has(
        "<?php class A{public readonly array $x;function f(){$this->x[]=1;}}",
        READONLY_PROPERTY
    ));
    assert!(has(
        "<?php function ref(int &$v){}class A{public readonly int $x;function f(){ref($this->x);}}",
        READONLY_PROPERTY
    ));
    assert!(!has("<?php class Inner{public int $x;}class A{public readonly Inner $inner;function f(){$this->inner->x=1;}}",READONLY_PROPERTY));
}
#[test]
fn asymmetric_access_covers_arrays_refs_and_85_static_fields() {
    assert!(has(
        "<?php class A{public private(set) int $x;}function f(A $a){$a->x=1;}",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has(
        "<?php class A{public private(set) array $x;}function f(A $a){$a->x[]=1;}",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has(
        "<?php class A{public private(set) int $x;}function f(A $a){$r=&$a->x;}",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has(
        "<?php class A{public private(set) static int $x;}A::$x=1;",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(!has(
        "<?php class A{public private(set) int $x;function f(){$this->x=1;}}",
        ASYMMETRIC_VISIBILITY
    ));
}
#[test]
fn asymmetric_declarations_and_inheritance_validate_both_directions() {
    assert!(has(
        "<?php class A{protected public(set) int $x;}",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has(
        "<?php class A{public private(set) $x;}",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has("<?php class A{public protected(set) int $x;}class B extends A{public private(set) int $x;}",ASYMMETRIC_VISIBILITY));
    assert!(has(
        "<?php class A{public private(set) int $x;}class B extends A{public int $x;}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php class A{public protected(set) int $x;}class B extends A{public int $x;}",
        ASYMMETRIC_VISIBILITY
    ));
}
#[test]
fn enum_backing_case_existence_types_and_unique_folded_values_are_checked() {
    assert!(has("<?php enum E:int{case A;}", ENUM_CASE));
    assert!(has("<?php enum E{case A=1;}", ENUM_CASE));
    assert!(has("<?php enum E:float{case A=1.0;}", ENUM_CASE));
    assert!(has("<?php enum E:int{case A='bad';}", ENUM_CASE));
    assert!(has("<?php enum E:int{case A=1+1;case B=2;}", ENUM_CASE));
    assert!(!has(
        "<?php enum E:string{case A='a';case B='b';const Alias=self::A;}",
        ENUM_CASE
    ));
}
#[test]
fn enum_static_constants_obey_82_boundary_without_executing_unknown_expressions() {
    let code = "<?php const V=2;enum E:int{case A=V;}";
    assert!(!diagnostics(code, (8, 1), ENUM_CASE).is_empty());
    assert!(diagnostics(code, (8, 2), ENUM_CASE).is_empty());
    assert!(!has("<?php enum E:int{case A=Missing::VALUE;}", ENUM_CASE));
}
#[test]
fn enum_traits_and_reserved_case_methods_are_checked() {
    assert!(has(
        "<?php trait T{public int $x;}enum E{use T;case A;}",
        ENUM_PROPERTY
    ));
    assert!(has(
        "<?php enum E:int{case A=1;static function from(int $v){}}",
        ENUM_CASE
    ));
}
#[test]
fn hooks_validate_signatures_modifiers_storage_and_set_variance() {
    for code in [
        "<?php class A{public static int $x{get=>1;}}",
        "<?php class A{public readonly int $x{get=>1;}}",
        "<?php class A{public int $x{get($v)=>1;}}",
        "<?php class A{public int $x{get=>1;get=>2;}}",
        "<?php class A{public int $x{set(int &$v){}}}",
        "<?php class A{public int $x{set(string $v){}}}",
        "<?php class A{public int $x=1{get=>2;}}",
        "<?php class A{public int $x{&get=>$this->x;set{}}}",
    ] {
        assert!(has(code, PROPERTY_HOOK), "{code}");
    }
    assert!(!has(
        "<?php class A{public int $x{get=>$this->x;set(int|string $value){$this->x=(int)$value;}}}",
        PROPERTY_HOOK
    ));
}
#[test]
fn abstract_interface_properties_require_real_operations_and_public_write_access() {
    assert!(has(
        "<?php interface I{public int $x{get;set;}}class A implements I{}",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php interface I{public int $x{get;set;}}class A implements I{public readonly int $x;}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php interface I{public int $x{get;}}class A implements I{public readonly int $x;}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php interface I{public int $x{get;set;}}class A implements I{public int $x;}",
        PROPERTY_HOOK
    ));
}
#[test]
fn final_hook_and_property_redeclarations_use_physical_inherited_ast() {
    assert!(has(
        "<?php class A{public int $x{final get=>1;}}class B extends A{public int $x{get=>2;}}",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php class A{final public int $x;}class B extends A{public int $x;}",
        PROPERTY_HOOK
    ));
    assert!(!has("<?php class A{public int $x{get=>$this->x;}}class B extends A{public int $x{set{$this->x=$value;}}}",PROPERTY_HOOK));
}
#[test]
fn trait_collisions_respect_insteadof_aliases_and_real_class_overrides() {
    let traits = "trait A{function f(){}}trait B{function f(){}}";
    assert!(has(
        &format!("<?php {traits} class C{{use A,B;}}"),
        TRAIT_COLLISION
    ));
    assert!(!has(
        &format!("<?php {traits} class C{{use A,B;function f(){{}}}}"),
        TRAIT_COLLISION
    ));
    assert!(!has(
        &format!("<?php {traits} class C{{use A,B{{A::f insteadof B;B::f as other;}}}}"),
        TRAIT_COLLISION
    ));
    assert!(!has(
        &format!("<?php {traits} class C{{use A,B{{A::f insteadof B;f as other;}}}}"),
        TRAIT_COLLISION
    ));
}
#[test]
fn same_trait_origin_diamond_is_not_a_duplicate_concrete_provider() {
    assert!(!has("<?php trait Common{function f(){}}trait A{use Common;}trait B{use Common;}class C{use A,B;}",TRAIT_COLLISION));
}
#[test]
fn interface_constant_override_obeys_version_final_visibility_and_type_contracts() {
    let normal = "<?php interface I{const X=1;}class C implements I{const X=2;}";
    assert!(!diagnostics(normal, (8, 0), CONSTANT_OVERRIDE).is_empty());
    assert!(diagnostics(normal, (8, 1), CONSTANT_OVERRIDE).is_empty());
    assert!(has(
        "<?php interface I{final const X=1;}class C implements I{const X=2;}",
        CONSTANT_OVERRIDE
    ));
    assert!(has(
        "<?php interface I{const X=1;}class C implements I{protected const X=2;}",
        CONSTANT_OVERRIDE
    ));
    assert!(has(
        "<?php interface I{const int X=1;}class C implements I{const string X='bad';}",
        CONSTANT_OVERRIDE
    ));
}

#[test]
fn readonly_arrayaccess_interior_and_factory_receivers_do_not_invent_reassignment() {
    assert!(!has(
        "<?php class A{public readonly ArrayObject $obj;}function f(A $a){$a->obj['x']=1;}",
        READONLY_PROPERTY
    ));
    assert!(!has("<?php class A{public readonly int $x;static function fresh():A{}function f(){self::fresh()->x=1;self::fresh()->x=2;}}",READONLY_PROPERTY));
}
#[test]
fn inherited_final_hook_survives_a_parent_redeclaring_only_the_other_hook() {
    assert!(has("<?php class A{public int $x{final get=>1;}}class B extends A{public int $x{set{}}}class C extends B{public int $x{get=>2;}}",PROPERTY_HOOK));
}
#[test]
fn abstract_property_covariance_and_contravariance_are_checked_from_native_types() {
    assert!(!has("<?php class Base{}class Child extends Base{}interface I{public Base $x{get;}}class C implements I{public Child $x;}",PROPERTY_HOOK));
    assert!(has("<?php class Base{}class Child extends Base{}interface I{public Child $x{get;}}class C implements I{public Base $x;}",PROPERTY_HOOK));
    assert!(!has("<?php class Base{}class Child extends Base{}interface I{public Child $x{set;}}class C implements I{public Base $x;}",PROPERTY_HOOK));
    assert!(has("<?php class Base{}class Child extends Base{}interface I{public Base $x{set;}}class C implements I{public Child $x;}",PROPERTY_HOOK));
}
#[test]
fn missing_hierarchy_keeps_unknown_contracts_suppressed() {
    assert!(!has(
        "<?php class C extends Missing{public int $x;}",
        PROPERTY_HOOK
    ));
    assert!(!has("<?php class C{use MissingTrait;}", TRAIT_COLLISION));
}

#[test]
fn virtual_property_operation_access_and_backed_array_references_are_checked() {
    assert!(has(
        "<?php class A{public int $x{get=>1;}}function f(A $a){$a->x=1;}",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php class A{public int $x{set{}}}function f(A $a){echo $a->x;}",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php class A{public int $x{set{}}}function f(?A $a){echo $a?->x;}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php class A{public int $x{set{}}}function f(A $a){isset($a->x);}",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php class A{public array $x{get=>$this->x;}}function f(A $a){$a->x[]=1;}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php class A{public array $x{&get=>$this->x;}}function f(A $a){$a->x[]=1;}",
        PROPERTY_HOOK
    ));
}

#[test]
fn hooked_reference_access_respects_set_scope_and_parent_call_context() {
    assert!(has("<?php class A{private int $raw;public private(set) int $x{&get=>$this->raw;}}function f(A $a){$r=&$a->x;}",ASYMMETRIC_VISIBILITY));
    assert!(!has("<?php class A{private int $raw;public int $x{&get=>$this->raw;}}function f(A $a){$r=&$a->x;}",PROPERTY_HOOK));
    assert!(has(
        "<?php class A{public int $x;}class B extends A{function f(){return parent::$x::get();}}",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php class A{public int $x;}class B extends A{public int $x{get=>parent::$x::get();}}",
        PROPERTY_HOOK
    ));
}
#[test]
fn destructuring_checks_native_set_scope_without_forbidding_legal_initialization() {
    assert!(has(
        "<?php class A{public readonly int $x;}function f(A $a){[$a->x]=[1];}",
        READONLY_PROPERTY
    ));
    assert!(!has(
        "<?php class A{public readonly int $x;function f(){[$this->x]=[1];}}",
        READONLY_PROPERTY
    ));
}
#[test]
fn enums_reject_forbidden_magic_methods_even_when_imported_from_traits() {
    assert!(has(
        "<?php enum E{case A;function __construct(){}}",
        ENUM_CASE
    ));
    assert!(has(
        "<?php trait T{function __get(string $name){}}enum E{use T;case A;}",
        ENUM_CASE
    ));
}

#[test]
fn anonymous_readonly_initialization_and_reference_checks_use_the_physical_owner() {
    assert!(!has(
        "<?php $a=new class{public readonly int $x;function initialize(){$this->x=1;}};",
        READONLY_PROPERTY
    ));
    assert!(has(
        "<?php $a=new class{public readonly int $x;function expose(){$r=&$this->x;}};",
        READONLY_PROPERTY
    ));
    assert!(has(
        "<?php $a=new class{public readonly int $x;};$a->x=1;",
        READONLY_PROPERTY
    ));
}
#[test]
fn anonymous_inherited_readonly_write_obeys_selected_php_version() {
    let code="<?php class Base{public readonly int $x;}$a=new class extends Base{function initialize(){$this->x=1;}};";
    assert!(!diagnostics(code, (8, 3), READONLY_PROPERTY).is_empty());
    assert!(diagnostics(code, (8, 4), READONLY_PROPERTY).is_empty());
}
#[test]
fn anonymous_hooks_asymmetry_and_static_self_access_reuse_native_rules() {
    assert!(has(
        "<?php $a=new class{public static int $x{get=>1;}};",
        PROPERTY_HOOK
    ));
    assert!(has(
        "<?php $a=new class{public private(set) int $x;};$a->x=1;",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(!has(
        "<?php $a=new class{public private(set) static int $x;function set(){self::$x=1;}};",
        ASYMMETRIC_VISIBILITY
    ));
    assert!(has("<?php class Base{protected const int X=1;}$a=new class extends Base{protected const string X='bad';};",CONSTANT_OVERRIDE));
}
#[test]
fn anonymous_class_traits_and_interface_hook_requirements_are_checked() {
    assert!(has(
        "<?php trait A{function f(){}}trait B{function f(){}}$c=new class{use A,B;};",
        TRAIT_COLLISION
    ));
    assert!(!has("<?php trait A{function f(){}}trait B{function f(){}}$c=new class{use A,B{A::f insteadof B;}};",TRAIT_COLLISION));
    assert!(has(
        "<?php interface I{public int $x{get;}}$c=new class implements I{};",
        PROPERTY_HOOK
    ));
    assert!(!has(
        "<?php interface I{public int $x{get;}}$c=new class implements I{public readonly int $x;};",
        PROPERTY_HOOK
    ));
}
#[test]
fn anonymous_constructor_arguments_keep_outer_this_and_access_scope() {
    let code="<?php class Outer{public readonly int $x;function create(){return new class($this->x=1){public readonly int $other;function initialize(){$this->other=1;}};}}";
    assert!(!has(code, READONLY_PROPERTY));
    assert!(has("<?php class Outer{public readonly int $x;}function create(Outer $o){return new class($o->x=1){};}",READONLY_PROPERTY));
}
#[test]
fn separate_anonymous_bodies_do_not_share_private_set_permissions() {
    let code =
        "<?php $other=new class{function set(){(new class{public private(set) int $x;})->x=1;}};";
    assert!(has(code, ASYMMETRIC_VISIBILITY));
}
#[test]
fn anonymous_classes_reuse_final_override_and_abstract_method_checks() {
    assert!(has(
        "<?php final class Base{}$a=new class extends Base{};",
        FINAL_CLASS_EXTENSION
    ));
    assert!(has(
        "<?php class Base{final function f(){}}$a=new class extends Base{function f(){}};",
        FINAL_METHOD_OVERRIDE
    ));
    assert!(has("<?php class Base{public function f(){}}$a=new class extends Base{protected function f(){}};",VISIBILITY_WEAKENING));
    assert!(has(
        r"<?php $a=new class{#[\Override]function absent(){}};",
        OVERRIDE_WITHOUT_PARENT
    ));
    assert!(has(
        "<?php interface I{function f();}$a=new class implements I{};",
        ABSTRACT_NOT_IMPLEMENTED
    ));
    assert!(!has(
        "<?php interface I{function f();}$a=new class implements I{function f(){}};",
        ABSTRACT_NOT_IMPLEMENTED
    ));
}
#[test]
fn missing_anonymous_method_diagnostic_has_no_fake_name_or_abstract_quick_fix() {
    let source = MemorySource::new();
    source.insert(
        "/p/main.php",
        "<?php interface I{function f();}$a=new class implements I{};",
    );
    let db = PhpDb::new(Arc::new(source));
    let problems = inspect_with(&db, Path::new("/p/main.php"), &Options::default());
    let missing = problems
        .iter()
        .find(|p| p.diagnostic.code == ABSTRACT_NOT_IMPLEMENTED)
        .unwrap();
    assert!(missing
        .diagnostic
        .message
        .to_ascii_lowercase()
        .contains("anonymous class"));
    assert!(!missing.fixes.iter().any(|f| f.title.contains("abstract")));
}
