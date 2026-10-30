use super::*;
use crate::php::{query, MemorySource};
use std::path::Path;
// Cursor queries return the innermost expression: put an offset probe on
// its closing bracket, rather than on the array variable (the container).
fn inferred(source: &str) -> PhpType {
    assert_eq!(
        source.matches("/*query*/").count(),
        1,
        "one explicit probe per fixture"
    );
    let offset = source.find("/*query*/").unwrap();
    let source = source.replace("/*query*/", "");
    let files = MemorySource::new();
    files.insert("/references.php", &source);
    let db = PhpDb::new(Arc::new(files));
    query::type_at(
        &db,
        Path::new("/references.php"),
        TextSize::new(offset as u32),
    )
    .unwrap()
}
#[test]
fn local_reference_cells_write_through_rebind_and_detach_without_copying_values() {
    for (source, expected) in [
        (
            "<?php $a=1;$b=&$a;$b=2;/*query*/$a;",
            PhpType::IntLiteral(2),
        ),
        (
            "<?php $a=1;$b=&$a;$c=&$b;unset($b);$c=2;/*query*/$a;",
            PhpType::IntLiteral(2),
        ),
        (
            "<?php $a=1;$b=&$a;unset($b);$b=2;/*query*/$a;",
            PhpType::IntLiteral(1),
        ),
        (
            "<?php $a=1;$b=&$a;unset($a);$a=2;/*query*/$b;",
            PhpType::IntLiteral(1),
        ),
        (
            "<?php $a=1;$c=3;$b=&$a;$b=&$c;$b=2;/*query*/$a;",
            PhpType::IntLiteral(1),
        ),
        ("<?php $b=&$undefined;/*query*/$undefined;", PhpType::Null),
        (
            "<?php $a=1;$b=&$a;$a=&$a;$b=2;/*query*/$a;",
            PhpType::IntLiteral(2),
        ),
    ] {
        assert_eq!(inferred(source), expected, "{source}");
    }
    assert_eq!(
        inferred("<?php $a=['x'=>1];$c=&$a;$b=&$a['x'];unset($a);$b=3;$c['x'/*query*/];"),
        PhpType::IntLiteral(3)
    );
    assert_eq!(
        inferred("<?php $a=['x'=>1];$c=&$a;$b=&$a['x'];$d=[];$c=&$d;$b=3;$a['x'/*query*/];"),
        PhpType::IntLiteral(3)
    );
}
#[test]
fn known_unknown_and_dynamic_byref_calls_invalidate_every_alias_on_normal_and_catch_paths() {
    for call in ["mutate($b)", "unknown($b)", "$callback($b)"] {
        let source =
            format!("<?php function mutate(&$value):void {{}} $a=1;$b=&$a;{call};/*query*/$a;");
        assert_eq!(inferred(&source), PhpType::Mixed, "{call}");
    }
    assert_eq!(inferred("<?php function mutate(&$value):void {} $a=1;$b=&$a;try {mutate($b);$a=9;}catch(Throwable $e){/*query*/$a;}"),PhpType::Mixed);
    assert_eq!(
        inferred("<?php function byValue($value):void {} $a=1;$b=&$a;byValue($b);/*query*/$a;"),
        PhpType::IntLiteral(1)
    );
    assert_eq!(
        inferred("<?php $a=1;$b=&$a;false && unknown($b);/*query*/$a;"),
        PhpType::IntLiteral(1)
    );
    assert_eq!(
        inferred("<?php $a=1;$b=&$a;$object=null;$object?->unknown($b);/*query*/$a;"),
        PhpType::IntLiteral(1)
    );
}
#[test]
fn branch_joins_retain_possible_alias_correlations_and_must_aliases() {
    assert_eq!(
        inferred("<?php $a=1;$c='old';if($flag){$b=&$a;}else{$b=&$c;}$b=2;/*query*/$a;"),
        PhpType::union([PhpType::IntLiteral(1), PhpType::IntLiteral(2)])
    );
    assert_eq!(
        inferred("<?php $a=1;$c='old';if($flag){$b=&$a;}else{$b=&$c;}$b=2;/*query*/$c;"),
        PhpType::union([PhpType::StringLiteral("old".into()), PhpType::IntLiteral(2)])
    );
    assert_eq!(
        inferred("<?php $a=1;if($flag){$b=&$a;}else{$b=&$a;}$b=2;/*query*/$a;"),
        PhpType::IntLiteral(2)
    );
    assert_eq!(
        inferred("<?php $a=1;$b=0;if($flag){$b=&$a;}unknown($b);/*query*/$a;"),
        PhpType::Mixed
    );
}
#[test]
fn literal_element_cells_survive_aliases_but_detach_when_the_container_or_slot_is_replaced() {
    for (source, expected) in [
        (
            "<?php $a=['x'=>1,'y'=>2];$b=&$a['x'];$b=3;$a['x'/*query*/];",
            PhpType::IntLiteral(3),
        ),
        (
            "<?php $a=['x'=>1,'y'=>2];$b=&$a['x'];$b=3;$a['y'/*query*/];",
            PhpType::IntLiteral(2),
        ),
        (
            "<?php $a=['x'=>1];$b=&$a['x'];$a['x']=4;/*query*/$b;",
            PhpType::IntLiteral(4),
        ),
        (
            "<?php $a=['x'=>1];$c=&$a;$b=&$a['x'];$c['x']=3;/*query*/$b;",
            PhpType::IntLiteral(3),
        ),
        (
            "<?php $a=['x'=>1];$b=&$a['x'];$a=[];$b=3;$a['x'/*query*/];",
            PhpType::Null,
        ),
        (
            "<?php $a=['x'=>1];$c=&$a;$b=&$a['x'];$c=[];$b=3;$a['x'/*query*/];",
            PhpType::Null,
        ),
        (
            "<?php $a=['x'=>1];$b=&$a['x'];unset($a['x']);$b=3;$a['x'/*query*/];",
            PhpType::Null,
        ),
        (
            "<?php $a=['x'=>1];$b=&$a['x'];array_pop($a);/*query*/$b;",
            PhpType::IntLiteral(1),
        ),
    ] {
        assert_eq!(inferred(source), expected, "{source}");
    }
}
#[test]
fn foreach_lingering_aliases_and_escaped_or_dynamic_references_cannot_leave_false_literals() {
    assert_eq!(
        inferred("<?php $items=[1,2];foreach($items as &$value){}$value=9;/*query*/$items;"),
        PhpType::Mixed
    );
    assert_eq!(
        inferred("<?php $a=1;$f=function()use(&$a){};$a=2;$f();/*query*/$a;"),
        PhpType::Mixed
    );
    assert_eq!(
        inferred("<?php $a=1;$b=&${$name};$b=2;/*query*/$a;"),
        PhpType::Mixed
    );
    assert_eq!(
        inferred("<?php $a=1;$array=[&$a];$a=2;/*query*/$array;"),
        PhpType::Mixed
    );
    assert_eq!(
        inferred("<?php function subject(&$a,&$b){$a=2;return /*query*/$b;}"),
        PhpType::Mixed
    );
}
#[test]
fn alias_graph_join_is_stable_and_never_appears_in_variable_completion_keys() {
    let mut left = Env::from_iter([("a".into(), PhpType::IntLiteral(1))]);
    left.bind(
        ReferencePlace::local("b".into()),
        ReferencePlace::local("a".into()),
    );
    let mut right = left.clone();
    right.remove("b");
    right.insert("b".into(), PhpType::String);
    let joined = merge([Some(left), Some(right)]).unwrap();
    assert_eq!(
        joined,
        merge([Some(joined.clone()), Some(joined.clone())]).unwrap()
    );
    assert_eq!(
        joined.keys().cloned().collect::<BTreeSet<_>>(),
        BTreeSet::from(["a".into(), "b".into()])
    );
}

#[test]
fn nested_literal_slots_keep_sibling_fields_and_catch_argument_writes() {
    assert_eq!(inferred("<?php $a=['nested'=>['x'=>1,'y'=>2],'other'=>9];$b=&$a['nested']['x'];$b=3;$a['nested']['y'/*query*/];"),PhpType::IntLiteral(2));
    assert_eq!(inferred("<?php $a=1;$b=&$a;try {consume($b=2,throw new Boom());$b=9;}catch(Throwable $e){/*query*/$a;}"),PhpType::IntLiteral(2));
    assert_eq!(
        inferred("<?php $a=1;$b=&$a;try {unknown();}finally{$b=4;}/*query*/$a;"),
        PhpType::IntLiteral(4)
    );
}

#[test]
fn copying_reference_bearing_arrays_and_passing_them_by_value_cannot_hide_writes_to_shared_cells() {
    assert_eq!(
        inferred("<?php $a=['x'=>1];$b=&$a['x'];$copy=$a;$copy['x']=2;/*query*/$b;"),
        PhpType::Mixed
    );
    assert_eq!(inferred("<?php function consume($copy):void {} $a=['x'=>1];$b=&$a['x'];consume($a);/*query*/$b;"),PhpType::Mixed);
    assert_eq!(
        inferred("<?php $a=['x'=>1];$b=&$a['x'];$a=$a;$b=2;$a['x'/*query*/];"),
        PhpType::IntLiteral(2)
    );
    assert_eq!(
        inferred("<?php $a=1;$b=&$a;$b=&$object->property;$b=2;/*query*/$a;"),
        PhpType::Mixed
    );
}

#[test]
fn array_reference_formation_records_receiver_before_conservative_alias_invalidation() {
    let source = "<?php class C {public $value;} function f(C $c){$list=[&$c->value];echo $c;}";
    let files = MemorySource::new();
    files.insert("/references.php", source);
    let db = PhpDb::new(Arc::new(files));
    let path = Path::new("/references.php");
    assert_eq!(
        query::type_at(
            &db,
            path,
            TextSize::new(source.find("$c->value").unwrap() as u32)
        ),
        Some(PhpType::named("C"))
    );
    assert_eq!(
        query::type_at(
            &db,
            path,
            TextSize::new(source.rfind("$c;").unwrap() as u32)
        ),
        Some(PhpType::Mixed)
    );
}
