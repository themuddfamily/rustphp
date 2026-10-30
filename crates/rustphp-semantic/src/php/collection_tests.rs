use crate::php::{
    completion,
    names::NameContext,
    query::type_at,
    types::{self, ArrayFacts, ArrayListness as L, ArrayNextIndex as I, DependentType},
    MemorySource, PhpDb, PhpType as P,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
fn doc(text: &str) -> P {
    types::parse_doc_type_str(text, &NameContext::default()).unwrap()
}
fn inferred(code: &str, needle: &str) -> P {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    // Probe the intended final read, inside its variable token rather than
    // at a boundary or an earlier matching return/argument occurrence.
    let offset = code.rfind(needle).expect("query needle") + 1;
    type_at(&db, Path::new("/p/main.php"), TextSize::new(offset as u32))
        .unwrap_or_else(|| panic!("no expression type at {needle:?}, byte {offset}"))
}
fn facts(code: &str, needle: &str) -> ArrayFacts {
    let ty = inferred(code, needle);
    ty.collection_view()
        .unwrap_or_else(|| panic!("expected collection at {needle:?}, got {ty:?}"))
}
#[test]
fn declarations_retain_cardinality_order_open_tails_and_native_projection() {
    let list = doc("non-empty-list<string>").collection_view().unwrap();
    assert_eq!(list.list, L::List);
    assert_eq!(list.min_len, 1);
    assert_eq!(list.next_index, I::Unknown);
    assert_eq!(
        doc("array<int,string>").collection_view().unwrap().list,
        L::Unknown
    );
    let optional = doc("non-empty-array{a?:int,b?:string}")
        .collection_view()
        .unwrap();
    assert_eq!(optional.min_len, 1);
    assert_eq!(optional.max_len, Some(2));
    assert!(optional
        .array
        .shape_fields()
        .unwrap()
        .iter()
        .all(|(_, _, optional)| *optional));
    let open = doc("array{required:int,...<string,bool>}");
    let view = open.collection_view().unwrap();
    assert_eq!(view.min_len, 1);
    assert_eq!(view.max_len, None);
    assert!(view.tail.is_some());
    assert_eq!(open.element(Some("required")), P::Int);
    assert_eq!(open.element(Some("extra")), P::Bool);
    assert_eq!(doc(&open.to_string()), open);
    assert!(matches!(
        doc("non-empty-list<int>").base_type(),
        P::Array { .. }
    ));
    assert_eq!(doc("list<int>").element(Some("0")), P::nullable(P::Int));
    assert_eq!(doc("non-empty-list<int>").element(Some("0")), P::Int);
}

#[test]
fn nested_collection_display_retains_each_closing_delimiter() {
    let code = "<?php $nested=[[1]];$nested;";
    let value = inferred(code, "$nested;");
    let display = value.to_string();
    assert_eq!(display, "list{0: list{0: 1}}");
    let reparsed = doc(&display);
    assert_eq!(
        reparsed.element(Some("0")).element(Some("0")),
        P::IntLiteral(1)
    );
}
#[test]
fn literal_keys_order_duplicates_coercion_and_spreads_are_live() {
    let code="<?php $a=[10,20];$a; $b=[1=>'x',0=>'y'];$b; $c=['8'=>1,8=>2,'08'=>3];$c; $d=[...[1,2],3];$d; $e=[];$e;";
    let a = facts(code, "$a;");
    assert_eq!((a.min_len, a.max_len, a.list), (2, Some(2), L::List));
    assert_eq!(a.iteration().0, P::integer_range(Some(0), Some(1)));
    assert_eq!(facts(code, "$b;").list, L::NotList);
    let c = facts(code, "$c;");
    assert_eq!(c.min_len, 2);
    assert_eq!(c.array.element(Some("8")), P::IntLiteral(2));
    assert_eq!(c.array.element(Some("08")), P::IntLiteral(3));
    let d = facts(code, "$d;");
    assert_eq!((d.min_len, d.max_len, d.list), (3, Some(3), L::List));
    let empty = facts(code, "$e;");
    assert_eq!(
        (empty.min_len, empty.max_len, empty.list, empty.next_index),
        (0, Some(0), L::List, I::Exact(0))
    );
}
#[test]
fn historical_append_index_survives_tail_and_all_key_unsets() {
    let code="<?php $a=[1,2];unset($a[1]);$a[]=3;$a; $b=[4=>1];unset($b[4]);$b[]=2;$b; $c=[1,2];unset($c[1]);$c=array_values($c);$c[]=3;$c;";
    let a = facts(code, "$a;");
    assert_eq!(a.list, L::NotList);
    assert_eq!(a.array.element(Some("2")), P::IntLiteral(3));
    assert_eq!(a.next_index, I::Exact(3));
    let b = facts(code, "$b;");
    assert_eq!(b.list, L::NotList);
    assert_eq!(b.array.element(Some("5")), P::IntLiteral(2));
    assert_eq!(facts(code, "$c;").list, L::List);
    let unknown = doc("list<int>")
        .collection_view()
        .unwrap()
        .write(None, P::IntLiteral(3));
    assert_eq!(unknown.list, L::Unknown);
}
#[test]
fn mutations_and_reindexing_builtins_update_owned_variables() {
    let code="<?php $a=[];array_push($a,1,2);$a; $b=['x'=>1,4=>2];array_shift($b);$b; $c=[1,2];array_pop($c);$c[]=3;$c; $d=[3,1,2];sort($d);$d; $e=array_merge(['a'=>1],['a'=>2],['b'=>3]);$e; $f=[1,2];$g=array_filter($f);$g;";
    assert_eq!(facts(code, "$a;").min_len, 2);
    assert_eq!(facts(code, "$b;").list, L::List);
    assert_eq!(facts(code, "$c;").list, L::List);
    assert_eq!(facts(code, "$d;").list, L::List);
    assert_eq!(
        facts(code, "$e;").array.element(Some("a")),
        P::IntLiteral(2)
    );
    assert_eq!(facts(code, "$g;").min_len, 0);
    assert_eq!(facts(code, "$g;").list, L::Unknown);
}
#[test]
fn count_empty_strict_empty_and_list_guards_narrow_both_branches() {
    let code="<?php /** @param list<int> $a */ function a($a){if(count($a)>0){$a;}} /** @param array<int,string> $b */ function b($b){if(0<count($b)){$b;}} /** @param list<int> $c */ function c($c){if(empty($c))return;$c;} /** @param array<int,int> $d */ function d($d){if(array_is_list($d)){$d;}} /** @param list<int> $e */ function e($e){if($e===[])return;$e;}";
    assert_eq!(facts(code, "$a;").min_len, 1);
    assert_eq!(facts(code, "$b;").min_len, 1);
    assert_eq!(facts(code, "$c;").min_len, 1);
    assert_eq!(facts(code, "$d;").list, L::List);
    assert_eq!(facts(code, "$e;").min_len, 1);
    let unknown = inferred("<?php $a=[1,2];$x=count($a,COUNT_RECURSIVE);$x;", "$x;");
    assert_ne!(unknown, P::IntLiteral(2));
}
#[test]
fn generic_callable_and_dependent_operators_preserve_collection_facts() {
    let code="<?php /**\n * @template T\n * @param T $x\n * @return T\n */ function identity($x){return $x;} $a=identity([1,2]);$a; $f=fn()=>[3];$b=$f();$b; $c=array_map(fn(int $n):string=>'x',[1,2]);$c;";
    assert_eq!(facts(code, "$a;").min_len, 2);
    assert_eq!(facts(code, "$b;").min_len, 1);
    let c = facts(code, "$c;");
    assert_eq!(
        (c.min_len, c.list, c.iteration().1),
        (2, L::List, P::String)
    );
    let list = doc("non-empty-list<string>");
    assert_eq!(
        DependentType::Offset {
            container: list.clone(),
            key: P::IntLiteral(0)
        }
        .reduce(),
        Some(P::String)
    );
    assert_eq!(
        DependentType::KeyOf(list).reduce(),
        Some(P::integer_range(Some(0), None))
    );
    let source = MemorySource::new();
    let db = PhpDb::new(Arc::new(source));
    assert!(completion::assignable(
        &db,
        &inferred("<?php $x=[1];$x;", "$x;"),
        &doc("non-empty-list<int>")
    ));
    assert!(!completion::assignable(
        &db,
        &inferred("<?php $x=[2=>1];$x;", "$x;"),
        &doc("list<int>")
    ));
}
#[test]
fn conditional_collections_and_unknown_reference_mutations_are_conservative() {
    let code="<?php /**\n * @template T\n * @param T $x\n * @return (T is non-empty-list<int> ? true : false)\n */ function check($x){return array_is_list($x)&&count($x)>0;} $a=check([1]);$a; $b=check([]);$b; function change(array &$a){$a['x']=1;}$c=[1];change($c);$c;";
    assert_eq!(inferred(code, "$a;"), P::True);
    assert_eq!(inferred(code, "$b;"), P::False);
    assert_eq!(inferred(code, "$c;"), P::Mixed);
    let shadow =
        "<?php namespace X;function array_values($a){return 'shadow';}$a=array_values([1]);$a;";
    assert_eq!(inferred(shadow, "$a;"), P::StringLiteral("shadow".into()));
}

#[test]
fn slice_splice_array_union_and_nested_writes_reach_live_states() {
    let code="<?php $a=[1,2,3];$removed=array_splice($a,1,1,[4,5]);$a; $removed; $slice=array_slice([1,2,3],1,1);$slice; $union=[0=>'left']+[0=>'right',1=>'tail'];$union; $nested=[];$nested['items']=[];$nested['items'][]=7;$nested;";
    let a = facts(code, "$a;");
    assert_eq!((a.min_len, a.max_len, a.list), (4, Some(4), L::List));
    let removed = facts(code, "$removed;");
    assert_eq!((removed.min_len, removed.max_len), (1, Some(1)));
    let slice = facts(code, "$slice;");
    assert_eq!(
        (slice.min_len, slice.max_len, slice.list),
        (1, Some(1), L::List)
    );
    let union = facts(code, "$union;");
    assert_eq!(union.list, L::List);
    assert_eq!(
        union.array.element(Some("0")),
        P::StringLiteral("left".into())
    );
    let nested = facts(code, "$nested;")
        .array
        .element(Some("items"))
        .collection_view()
        .unwrap();
    assert_eq!((nested.min_len, nested.list), (1, L::List));
}

#[test]
fn collection_probe_uses_final_read_instead_of_earlier_matching_return() {
    let code = "<?php function earlier(int $a){return $a;}$a=[1,2];$a;";
    let array = facts(code, "$a;");
    assert_eq!(
        (array.min_len, array.max_len, array.list),
        (2, Some(2), L::List)
    );
}
