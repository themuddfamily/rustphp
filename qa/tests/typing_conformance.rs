//! Authored native PHP type contracts, not upstream/PHP-runtime conformance.
use rustphp_core::TextSize;
use rustphp_semantic::php::{type_at, MemberKind, MemorySource, PhpDb, PhpType};
use std::{path::Path, sync::Arc};
const FILE: &str = "/quality-conformance/main.php";
fn inferred(source: &str) -> (PhpDb, PhpType) {
    let input = MemorySource::new();
    input.insert(FILE, source);
    let db = PhpDb::new(Arc::new(input));
    assert!(
        db.parse(Path::new(FILE)).unwrap().errors().is_empty(),
        "invalid fixture"
    );
    let offset = source.rfind("$answer;").expect("final expression marker");
    let ty = type_at(&db, Path::new(FILE), TextSize::new(offset as u32))
        .expect("native expression type");
    (db, ty)
}
#[test]
fn declared_function_and_property_types_are_authoritative() {
    assert_eq!(
        inferred(
            "<?php function convert(int $value):string{return 'ok';}$answer=convert(1);$answer;"
        )
        .1,
        PhpType::String
    );
    assert_eq!(
        inferred(
            "<?php class Point{public int $x=1;}$point=new Point();$answer=$point->x;$answer;"
        )
        .1,
        PhpType::Int
    );
}
#[test]
fn inherited_constructor_keeps_child_receiver_identity() {
    let(_,ty)=inferred("<?php class ParentModel{function __construct(int $v){}}class ChildModel extends ParentModel{}$answer=new ChildModel(1);$answer;");
    assert!(matches!(ty,PhpType::Named{fqn,..} if fqn=="ChildModel"));
}
#[test]
fn nullable_function_returns_keep_both_alternatives() {
    let (_, ty) = inferred("<?php function maybe():?int{return null;}$answer=maybe();$answer;");
    let alternatives = ty.members();
    assert_eq!(alternatives.len(), 2);
    assert!(alternatives.contains(&&PhpType::Null));
    assert!(alternatives.contains(&&PhpType::Int));
}
#[test]
fn anonymous_class_members_keep_physical_receiver_identity() {
    let (db, ty) = inferred("<?php $answer=new class {function value():int{return 7;}};$answer;");
    let PhpType::AnonymousClass(identity) = &ty else {
        panic!("{ty:?}")
    };
    assert_eq!(identity.path(), Path::new(FILE));
    assert_eq!(
        db.member(&ty, MemberKind::Method, "value").unwrap().ty,
        PhpType::Int
    );
}
