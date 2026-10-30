use super::*;
use crate::php::{
    completion::{complete, CompletionOptions},
    query,
};
use rustphp_core::TextSize;

const TYPES: &str = r#"<?php
class Ancestor {
 protected function inherited(): bool {}
 private function ancestorSecret(): int {}
 public function clash(): mixed {}
 final public function finalHelper(): int {}
}
class TestCase extends Ancestor {}
trait Helpers {
 private function traitSecret(): string {}
 protected function traitProtected(): bool {}
 public function clash(): string {}
}
trait Competing { public function clash(): float {} }
trait IllegalOverride { public function finalHelper(): string {} }
class TypedBase { public function typed(): int {} }
trait IncompatibleOverride { public function typed(): string {} }
/** @template T */ trait GenericHelper { /** @return T */ public function genericValue() {} }
interface Contract { public function contractValue(): bool; }
"#;
fn scope() -> FunctionScope {
    FunctionScope {
        base: PhpType::named("TestCase"),
        traits: vec![PhpType::named("Helpers")],
    }
}
struct Bound(bool);
impl PhpExtension for Bound {
    fn function_context(
        &self,
        _: &PhpDb,
        path: &Path,
        function: &PhpSyntaxNode,
    ) -> Option<FunctionContext> {
        if path != Path::new("/tests/Feature.php")
            || !matches!(
                function.kind().node(),
                Some(
                    rustphp_syntax::php::PhpNodeKind::Closure
                        | rustphp_syntax::php::PhpNodeKind::ArrowFunction
                )
            )
        {
            return None;
        }
        Some(FunctionContext {
            this_type: Some(scope().receiver()),
            parameters: Vec::new(),
            bound_scope: self.0.then(scope),
        })
    }
}
fn db(source: &str, proof: Option<bool>) -> PhpDb {
    let files = MemorySource::new();
    files.insert("/types.php", TYPES);
    files.insert("/tests/Feature.php", source);
    let db = PhpDb::new(Arc::new(files));
    if let Some(proof) = proof {
        db.add_extension(Arc::new(Bound(proof)));
    }
    db
}
fn labels(source: &str, proof: Option<bool>) -> Vec<String> {
    let offset = source.find("/*complete*/").unwrap();
    let source = source.replace("/*complete*/", "");
    let db = db(&source, proof);
    complete(
        &db,
        Path::new("/tests/Feature.php"),
        &source,
        offset,
        &CompletionOptions::default(),
    )
    .items
    .into_iter()
    .map(|item| item.label.to_string())
    .collect()
}
#[test]
fn actual_query_sees_composed_trait_override_without_global_base_augmentation() {
    let source = "<?php $test=function() {return $this->clash();};";
    let db = db(source, Some(true));
    assert_eq!(
        query::type_at(
            &db,
            Path::new("/tests/Feature.php"),
            TextSize::new(source.find("clash").unwrap() as u32)
        ),
        Some(PhpType::String)
    );
    assert_eq!(
        db.member(&PhpType::named("TestCase"), MemberKind::Method, "clash")
            .unwrap()
            .ty,
        PhpType::Mixed
    );
    assert!(db
        .member(
            &PhpType::named("TestCase"),
            MemberKind::Method,
            "traitSecret"
        )
        .is_none());
    let generic = PhpType::Intersection(vec![
        PhpType::named("TestCase"),
        PhpType::Named {
            fqn: "GenericHelper".into(),
            args: vec![PhpType::String],
        },
        PhpType::named("Contract"),
    ]);
    assert_eq!(
        db.member(&generic, MemberKind::Method, "genericValue")
            .unwrap()
            .ty,
        PhpType::String
    );
    assert_eq!(
        db.member(&generic, MemberKind::Method, "contractValue")
            .unwrap()
            .ty,
        PhpType::Bool
    );
    assert!(db
        .hierarchy(&generic)
        .iter()
        .any(|(class, bindings)| class.fqn == "GenericHelper"
            && bindings
                .iter()
                .any(|(name, ty)| name == "T" && ty == &PhpType::String)));
}
#[test]
fn bound_completion_allows_inherited_protected_and_composed_private_but_not_base_private() {
    let source = "<?php $test=function() {$this->/*complete*/;};";
    let names = labels(source, Some(true));
    assert!(names.iter().any(|name| name == "inherited"));
    assert!(names.iter().any(|name| name == "traitSecret"));
    assert!(names.iter().any(|name| name == "traitProtected"));
    assert!(!names.iter().any(|name| name == "ancestorSecret"));
    let no_proof = labels(source, Some(false));
    assert!(no_proof.iter().any(|name| name == "clash"));
    assert!(!no_proof
        .iter()
        .any(|name| name == "inherited" || name == "traitSecret"));
    let annotation=labels("<?php /** @param TestCase&Helpers $object */ function subject($object) {$object->/*complete*/;}",None);
    assert!(!annotation
        .iter()
        .any(|name| name == "inherited" || name == "traitSecret"));
    let static_names = labels(
        "<?php $test=static function() {$this->/*complete*/;};",
        Some(true),
    );
    assert!(!static_names
        .iter()
        .any(|name| name == "inherited" || name == "traitSecret"));
}
#[test]
fn independent_trait_conflicts_and_final_overrides_have_no_arbitrary_winner() {
    let db = db("<?php", None);
    let conflicting = PhpType::Intersection(vec![
        PhpType::named("TestCase"),
        PhpType::named("Helpers"),
        PhpType::named("Competing"),
    ]);
    assert!(db
        .member(&conflicting, MemberKind::Method, "clash")
        .is_none());
    assert!(!db
        .members(&conflicting)
        .iter()
        .any(|member| member.name == "clash"));
    let final_conflict = PhpType::Intersection(vec![
        PhpType::named("TestCase"),
        PhpType::named("IllegalOverride"),
    ]);
    assert!(db
        .member(&final_conflict, MemberKind::Method, "finalHelper")
        .is_none());
    let base_private = db
        .member(&scope().receiver(), MemberKind::Method, "ancestorSecret")
        .unwrap();
    assert!(!db.member_accessible(&base_private, None, Some(&scope())));
    let trait_private = db
        .member(&scope().receiver(), MemberKind::Method, "traitSecret")
        .unwrap();
    assert!(db.member_accessible(&trait_private, None, Some(&scope())));
    assert!(!db.member_accessible(&trait_private, None, None));
}
#[test]
fn differing_provider_scopes_do_not_cross_compose_global_callback_alternatives() {
    struct Different;
    impl PhpExtension for Different {
        fn function_context(
            &self,
            _: &PhpDb,
            _: &Path,
            _: &PhpSyntaxNode,
        ) -> Option<FunctionContext> {
            let other = FunctionScope {
                base: PhpType::named("Ancestor"),
                traits: vec![PhpType::named("Competing")],
            };
            Some(FunctionContext {
                this_type: Some(other.receiver()),
                parameters: Vec::new(),
                bound_scope: Some(other),
            })
        }
    }
    let source = "<?php $test=function() {$this->inherited();};";
    let db = db(source, Some(true));
    db.add_extension(Arc::new(Different));
    let root = db
        .parse(Path::new("/tests/Feature.php"))
        .unwrap()
        .syntax_node();
    assert!(query::bound_scope_at(
        &db,
        Path::new("/tests/Feature.php"),
        &root,
        TextSize::new(source.find("inherited").unwrap() as u32)
    )
    .is_none());
}

#[test]
fn incompatible_contracts_and_exhausted_intersections_do_not_prove_a_winner() {
    let db = db("<?php", None);
    let invalid = PhpType::Intersection(vec![
        PhpType::named("TypedBase"),
        PhpType::named("IncompatibleOverride"),
    ]);
    assert!(db.member(&invalid, MemberKind::Method, "typed").is_none());
    let over_budget = PhpType::Intersection(vec![PhpType::named("Helpers"); 66]);
    assert!(db.members(&over_budget).is_empty());
    let structural = PhpType::Intersection(vec![
        PhpType::named("TestCase"),
        PhpType::ObjectShape(vec![("field".into(), PhpType::String, false)]),
    ]);
    assert_eq!(
        db.member(&structural, MemberKind::Property, "field")
            .unwrap()
            .ty,
        PhpType::String
    );
    assert!(db
        .member(&structural, MemberKind::Method, "inherited")
        .is_some());
}
