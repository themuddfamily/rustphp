//! Extraction plans only; execution belongs to coordinated final verification.
use super::super::super::{FileOp, PhpRefactoring};
use super::super::{ExtractKind, extract_type, extract_type_with_options};
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::path::PathBuf;
use std::sync::Arc;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (p, code) in files {
            source.insert(*p, code);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
        }
    }
    fn plan(
        &self,
        class: &str,
        methods: &[&str],
        generalize: bool,
    ) -> Result<PhpRefactoring, String> {
        let path = &self.files[0];
        let code = self.db.text(path).unwrap();
        extract_type_with_options(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            path,
            TextSize::from(code.find(class).unwrap() as u32),
            "Contract",
            ExtractKind::Interface,
            &methods.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &ExtractTypeOptions {
                use_interface_where_possible: generalize,
            },
        )
    }
    fn interface(&self, p: &PhpRefactoring) -> String {
        p.ops
            .iter()
            .find_map(|op| {
                if let FileOp::Create(_, code) = op {
                    Some(code.clone())
                } else {
                    None
                }
            })
            .unwrap()
    }
    fn after(&self, p: &PhpRefactoring, path: &str) -> String {
        apply_edits(
            &self.db.text(Path::new(path)).unwrap(),
            &p.edits_for(Path::new(path)),
        )
    }
}

#[test]
fn self_parent_imports_nullable_unions_and_defaults_keep_source_binding() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php namespace App; use Vendor\\Thing as Alias; class Base { public const DEFAULT_VALUE = 3; } class C extends Base { /** @param self $x @return parent */ public function work(self $x, ?Alias $a, parent $p, $v = self::DEFAULT_VALUE): self|Alias { return $x; } public function late(): static { return $this; } }",
        ),
        ("/p/Thing.php", "<?php namespace Vendor; class Thing {}"),
    ]);
    let p = f.plan("class C", &[], false).unwrap();
    let code = f.interface(&p);
    assert!(code.contains("work(\\App\\C $x, ?\\Vendor\\Thing $a, \\App\\Base $p, $v = \\App\\C::DEFAULT_VALUE): \\App\\C|\\Vendor\\Thing"), "{code}");
    assert!(code.contains("@param \\App\\C $x @return \\App\\Base"));
    assert!(code.contains("function late(): static;"));
    assert!(
        f.after(&p, "/p/C.php")
            .contains("class C extends Base implements Contract")
    );
    assert!(rustphp_syntax::php::parse(&code).ok(), "{code}");
}

#[test]
fn scoped_group_imports_are_taken_from_the_selected_braced_namespace() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php namespace Wrong { use Wrong\\Thing as Alias; } namespace App { use Vendor\\{Thing as Alias, function helper, const VALUE}; class C { public function work(Alias $x, $v = VALUE): Alias { return $x; } } }",
        ),
        (
            "/p/Thing.php",
            "<?php namespace Vendor; class Thing {} const VALUE = 1;",
        ),
    ]);
    let p = f.plan("class C", &[], false).unwrap();
    let code = f.interface(&p);
    assert!(code.contains("namespace App;"));
    assert!(!code.contains("Wrong\\Thing"), "{code}");
    assert!(code.contains("use Vendor\\Thing as alias;"));
    assert!(code.contains("use function Vendor\\helper as helper;"));
    assert!(code.contains("use const Vendor\\VALUE as VALUE;"));
    assert!(code.contains("\\Vendor\\Thing $x"));
}

#[test]
fn defaults_with_private_constants_magic_locations_and_alias_collisions_refuse() {
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class C { private const SECRET = 2; public function work($v = self::SECRET) {} }",
    )]);
    assert!(
        f.plan("class C", &[], false)
            .unwrap_err()
            .contains("non-public")
    );
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class C { public function work($v = __CLASS__) {} }",
    )]);
    assert!(
        f.plan("class C", &[], false)
            .unwrap_err()
            .contains("magic constant")
    );
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php use Elsewhere\\Contract; class C { public function work() {} }",
    )]);
    assert!(
        f.plan("class C", &[], false)
            .unwrap_err()
            .contains("conflicts")
    );
}

#[test]
fn constructor_promotion_is_removed_from_interface_parameters_but_retained_in_class() {
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class C { public function __construct(public readonly int $value = 1) {} }",
    )]);
    let p = f.plan("class C", &["__construct"], false).unwrap();
    let code = f.interface(&p);
    assert!(!code.contains("readonly"), "{code}");
    assert!(!code.contains("(public"));
    assert!(code.contains("int $value = 1"));
    assert!(
        f.after(&p, "/p/C.php")
            .contains("public readonly int $value")
    );
    assert!(rustphp_syntax::php::parse(&code).ok());
}

#[test]
fn optional_parameter_generalization_requires_only_selected_native_contract_methods() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function name(): string { return 'c'; } public function extra() {} }",
        ),
        (
            "/p/use.php",
            "<?php function safe(C $service): string { return $service->name(); } function nullable(?C $service): ?string { if ($service === null) { return null; } return $service->name(); } function unused(C $service) {} function identity(C $service) { return $service instanceof C; } function escapes(C $service) { return $service; } function extra(C $service) { $service->extra(); }",
        ),
    ]);
    let p = f.plan("class C", &["name"], true).unwrap();
    let code = f.after(&p, "/p/use.php");
    assert!(
        code.contains("function safe(\\Contract $service)"),
        "{code}"
    );
    assert!(code.contains("function nullable(?\\Contract $service)"));
    assert!(code.contains("function unused(\\Contract $service)"));
    assert!(code.contains("function identity(C $service)"));
    assert!(code.contains("function escapes(C $service)"));
    assert!(code.contains("function extra(C $service)"));
    assert!(p.warnings.iter().any(|w| w.contains("generalized 3")));
}

#[test]
fn private_properties_can_generalize_when_all_producers_and_reads_are_proven() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function name(): string { return 'c'; } }",
        ),
        (
            "/p/Holder.php",
            "<?php final class Holder { private C $service; public C $public; public function __construct(C $service) { $this->service = $service; } public function read(): string { return $this->service->name(); } }",
        ),
    ]);
    let p = f.plan("class C", &[], true).unwrap();
    let code = f.after(&p, "/p/Holder.php");
    assert!(code.contains("private \\Contract $service"), "{code}");
    assert!(code.contains("public C $public"));
    assert!(code.contains("__construct(C $service)"));
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function name(): string { return 'c'; } }",
        ),
        (
            "/p/Holder.php",
            "<?php final class Holder { private C $service; public function expose(): C { return $this->service; } }",
        ),
    ]);
    let p = f.plan("class C", &[], true).unwrap();
    assert!(f.after(&p, "/p/Holder.php").contains("private C $service"));
}

#[test]
fn override_constructor_reference_capture_and_dynamic_scope_contracts_stay_concrete() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function name(): string { return 'c'; } }",
        ),
        (
            "/p/use.php",
            "<?php class Open { public function use(C $c) { $c->name(); } public function __construct(C $c) {} } final class Closed { private function use(C $c): string { return $c->name(); } } function reference(C &$c) {} function captured(C $c) { return function() use ($c) { return $c->name(); }; } function dynamic(C $c) { return func_get_args(); }",
        ),
    ]);
    let p = f.plan("class C", &[], true).unwrap();
    let code = f.after(&p, "/p/use.php");
    assert!(code.contains("public function use(C $c)"));
    assert!(code.contains("__construct(C $c)"));
    assert!(
        code.contains("private function use(\\Contract $c)"),
        "{code}"
    );
    assert!(code.contains("function reference(C &$c)"));
    assert!(code.contains("function captured(C $c)"));
    assert!(code.contains("function dynamic(C $c)"));
}

#[test]
fn late_static_or_untyped_result_escapes_and_concrete_phpdoc_are_not_generalized() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function fluent(): static { return $this; } public function name() { return 'c'; } }",
        ),
        (
            "/p/use.php",
            "<?php function fluent(C $c) { return $c->fluent(); } function untyped(C $c) { return $c->name(); } /** @param C $c */ function documented(C $c) { $c->name(); } function statement(C $c) { $c->fluent(); }",
        ),
    ]);
    let p = f.plan("class C", &[], true).unwrap();
    let code = f.after(&p, "/p/use.php");
    assert!(code.contains("function fluent(C $c)"));
    assert!(code.contains("function untyped(C $c)"));
    assert!(code.contains("function documented(C $c)"));
    assert!(code.contains("function statement(\\Contract $c)"), "{code}");
}

#[test]
fn default_wrapper_retains_concrete_consumers_and_other_extraction_modes() {
    let f = Fixture::new(&[
        (
            "/p/C.php",
            "<?php class C { public function name(): string { return 'c'; } }",
        ),
        (
            "/p/use.php",
            "<?php function useService(C $c): string { return $c->name(); }",
        ),
    ]);
    let ws = PhpWorkspace {
        db: &f.db,
        files: &f.files,
        roots: &[],
    };
    let p = extract_type(
        &ws,
        &f.files[0],
        TextSize::from(6),
        "Contract",
        ExtractKind::Interface,
        &[],
    )
    .unwrap();
    assert!(p.edits_for(Path::new("/p/use.php")).is_empty());
    let p = extract_type_with_options(
        &ws,
        &f.files[0],
        TextSize::from(6),
        "Shared",
        ExtractKind::Trait,
        &["name".into()],
        &ExtractTypeOptions {
            use_interface_where_possible: true,
        },
    )
    .unwrap();
    assert!(p.edits_for(Path::new("/p/use.php")).is_empty());
    assert!(f.interface(&p).contains("trait Shared"));
}

#[test]
fn contextual_public_constants_preserve_their_original_class_binding() {
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class C { public const NAME = self::class; public function name(): string { return self::NAME; } }",
    )]);
    let p = f.plan("class C", &["NAME", "name"], false).unwrap();
    assert!(f.interface(&p).contains("public const NAME = \\C::class;"));
    assert!(!f.after(&p, "/p/C.php").contains("public const NAME"));
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class C { private const NAME = 'c'; public function name(): string { return self::NAME; } }",
    )]);
    assert!(
        f.plan("class C", &["NAME", "name"], false)
            .unwrap_err()
            .contains("public constants")
    );
}

#[test]
fn phpdoc_prose_and_literal_self_names_are_preserved_while_contextual_types_change() {
    let f = Fixture::new(&[(
        "/p/C.php",
        "<?php class Base {} class C extends Base { /** Summary uses self and parent.\n * @param self $x preserves parent behavior\n * @return array{self: parent, literal: 'self'} parent description\n */ public function work(self $x): array { return []; } }",
    )]);
    let p = f.plan("class C", &[], false).unwrap();
    let code = f.interface(&p);
    assert!(code.contains("Summary uses self and parent."), "{code}");
    assert!(code.contains("@param \\C $x preserves parent behavior"));
    assert!(code.contains("array{self: \\Base, literal: 'self'} parent description"));
}
