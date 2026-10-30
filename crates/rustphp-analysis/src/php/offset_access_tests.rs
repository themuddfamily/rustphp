//! These exercise the registered production inspection, not a mirror of its
//! presence classifier. Execution is deferred to the final verification stage.
use crate::php::{
    inspect_with,
    registry::{POSSIBLY_UNDEFINED_OFFSET, STRING_OFFSET, UNDEFINED_OFFSET},
    Options,
};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn problems(source: &str, level: Option<(u8, u8)>) -> Vec<(String, String, String)> {
    let memory = MemorySource::new();
    memory.insert("/p/offsets.php", source);
    let db = PhpDb::new(Arc::new(memory));
    let options = Options {
        level,
        ..Options::default()
    };
    inspect_with(&db, Path::new("/p/offsets.php"), &options)
        .into_iter()
        .filter(|p| {
            matches!(
                p.diagnostic.code.as_str(),
                UNDEFINED_OFFSET | POSSIBLY_UNDEFINED_OFFSET | STRING_OFFSET
            )
        })
        .map(|p| {
            (
                p.diagnostic.code.to_string(),
                source[p.diagnostic.range].to_string(),
                p.diagnostic.message,
            )
        })
        .collect()
}
fn offsets(source: &str) -> Vec<(String, String)> {
    problems(source, None)
        .into_iter()
        .map(|(c, r, _)| (c, r))
        .collect()
}
fn expected(code: &str, keys: &[&str]) -> Vec<(String, String)> {
    keys.iter().map(|k| (code.into(), (*k).into())).collect()
}
#[test]
fn closed_shapes_distinguish_required_optional_and_missing() {
    let source="<?php /** @param array{required:int,optional?:string} $a */ function inspect(array $a){echo $a['required'];echo $a['optional'];echo $a['missing'];}";
    assert_eq!(
        offsets(source),
        [
            (POSSIBLY_UNDEFINED_OFFSET.into(), "'optional'".into()),
            (UNDEFINED_OFFSET.into(), "'missing'".into())
        ]
    );
}
#[test]
fn actual_literal_array_reads_use_collection_facts() {
    let source =
        "<?php $a=['name'=>'Ada',7=>42];echo $a['name'];echo $a[7];echo $a['absent'];echo $a[8];";
    assert_eq!(
        offsets(source),
        expected(UNDEFINED_OFFSET, &["'absent'", "8"])
    );
}
#[test]
fn open_shapes_keep_required_fields_and_do_not_guess_tail_presence() {
    let source="<?php /** @param array{required:int,optional?:string,...<string,bool>} $a */ function inspect(array $a){echo $a['required'];echo $a['dynamic'];echo $a['optional'];echo $a[4];}";
    assert_eq!(
        offsets(source),
        [
            (POSSIBLY_UNDEFINED_OFFSET.into(), "'optional'".into()),
            (UNDEFINED_OFFSET.into(), "4".into())
        ]
    );
}
#[test]
fn optional_offsets_are_quiet_in_probe_create_and_unset_positions() {
    let source="<?php /** @param array{x?:int} $a */ function inspect(array $a){isset($a['x']);empty($a['x']);$v=$a['x']??0;$a['x']??=0;$a['new']=1;$a['nested']['new']=1;unset($a['absent']);$ref=&$a['reference'];}";
    assert!(offsets(source).is_empty());
}
#[test]
fn nested_keys_and_coalescing_rhs_still_evaluate_normally() {
    let source="<?php $a=[];$keys=[];$a[$keys['write']]=1;isset($a[$keys['probe']]);$v=$a['quiet']??$keys['rhs'];unset($a[$keys['unset']]);";
    assert_eq!(
        offsets(source),
        expected(
            UNDEFINED_OFFSET,
            &["'write'", "'probe'", "'rhs'", "'unset'"]
        )
    );
}
#[test]
fn matching_guards_cover_true_false_and_short_circuit_paths() {
    let source="<?php /** @param array{x?:int} $a */ function inspect(array $a){if(isset($a['x'])){echo $a['x'];}if(!empty($a['x'])){echo $a['x'];}if(array_key_exists('x',$a)){echo $a['x'];}isset($a['x'])&&print($a['x']);!isset($a['x'])||print($a['x']);$v=isset($a['x'])?$a['x']:0;}";
    assert!(offsets(source).is_empty());
}
#[test]
fn guards_of_other_arrays_or_keys_do_not_hide_optional_reads() {
    let source="<?php /** @param array{x?:int,y?:int} $a\n * @param array{x?:int} $b */ function inspect(array $a,array $b){if(isset($b['x'])){echo $a['x'];}if(isset($a['y'])){echo $a['x'];}if(!isset($a['x'])){echo $a['x'];}}";
    assert_eq!(
        offsets(source),
        expected(POSSIBLY_UNDEFINED_OFFSET, &["'x'", "'x'", "'x'"])
    );
}
#[test]
fn early_returns_and_throws_establish_presence_for_later_read() {
    let source="<?php /** @param array{x?:int} $a */ function first(array $a){if(!isset($a['x'])){return;}echo $a['x'];}/** @param array{x?:int} $a */ function second(array $a){if(empty($a['x']))throw new Exception();echo $a['x'];}";
    assert!(offsets(source).is_empty());
}
#[test]
fn writes_and_unset_update_later_closed_shape_reads() {
    let source = "<?php $a=[];$a['x']=1;echo $a['x'];unset($a['x']);echo $a['x'];";
    assert_eq!(offsets(source), expected(UNDEFINED_OFFSET, &["'x'"]));
}
#[test]
fn compound_writes_and_increments_read_the_original_receiver() {
    let source = "<?php $a=[];$a['compound']+=1;$b=[];++$b['increment'];$c=[];$c['post']++;";
    assert_eq!(
        offsets(source),
        expected(UNDEFINED_OFFSET, &["'compound'", "'increment'", "'post'"])
    );
}
#[test]
fn resolved_reference_arguments_create_offsets_but_value_arguments_read() {
    let source="<?php function output(&$target){}function input($value){}$a=[];output($a['created']);input($a['missing']);";
    assert_eq!(offsets(source), expected(UNDEFINED_OFFSET, &["'missing'"]));
}
#[test]
fn canonical_php_key_coercions_do_not_confuse_integer_like_strings() {
    let source="<?php $a=[1=>'one',0=>'zero',''=>'empty','01'=>'leading'];echo $a[true];echo $a[false];echo $a[null];echo $a[1.9];echo $a['1'];echo $a['01'];echo $a['+1'];echo $a['-0'];";
    assert_eq!(
        offsets(source),
        expected(UNDEFINED_OFFSET, &["'+1'", "'-0'"])
    );
}
#[test]
fn finite_union_keys_and_receivers_keep_possible_and_unknown_distinct() {
    let source="<?php /** @param array{x:int}|array{y:int} $a\n * @param 'x'|'y' $key */ function inspect(array $a,string $key){echo $a[$key];}/** @param array{x:int}|array<string,int> $a */ function unknown(array $a){echo $a['other'];}";
    assert_eq!(
        offsets(source),
        expected(POSSIBLY_UNDEFINED_OFFSET, &["$key"])
    );
}
#[test]
fn list_bounds_reuse_count_and_nonempty_facts() {
    let source="<?php /** @param non-empty-list<int> $a */ function inspect(array $a){echo $a[0];echo $a[-1];if(count($a)===1){echo $a[1];}}";
    assert_eq!(offsets(source), expected(UNDEFINED_OFFSET, &["-1", "1"]));
}
#[test]
fn unknown_dynamic_keys_arrays_and_arrayaccess_are_not_closed_shapes() {
    let source="<?php function inspect(array $a,$key,ArrayAccess $map){echo $a[$key];echo $a['unknown'];echo $map['dynamic'];}$a=['x'=>1];$key=unknown();echo $a[$key];";
    assert!(offsets(source).is_empty());
}
#[test]
fn string_offsets_use_byte_lengths_and_legal_integer_strings() {
    let source="<?php $s='é';echo $s[0];echo $s[1];echo $s[-1];echo $s[-2];echo $s['01'];echo $s['+1'];echo $s[2];echo $s[-3];echo $s['name'];echo $s['1.0'];echo $s['1x'];";
    assert_eq!(
        offsets(source),
        expected(STRING_OFFSET, &["2", "-3", "'name'", "'1.0'", "'1x'"])
    );
}
#[test]
fn negative_string_offsets_respect_project_language_level() {
    let source = "<?php $s='abc';echo $s[-1];";
    assert_eq!(problems(source, Some((7, 0))).len(), 1);
    assert!(problems(source, Some((7, 1))).is_empty());
    assert!(problems(source, Some((8, 4))).is_empty());
}
#[test]
fn string_probes_and_padding_writes_are_quiet_but_real_illegal_writes_report() {
    let source =
        "<?php $s='abc';isset($s['bad']);empty($s[99]);$x=$s[99]??'';$s[99]='x';$s['bad']='x';";
    assert_eq!(offsets(source), expected(STRING_OFFSET, &["'bad'"]));
}
#[test]
fn native_string_keys_casting_and_illegal_operations_are_diagnosed() {
    let source="<?php function out(&$x){}$s='abc';echo $s[true];echo $s[1.0];echo $s[[]];$s[0].='x';++$s[0];out($s[0]);unset($s[0]);";
    assert_eq!(
        offsets(source),
        expected(STRING_OFFSET, &["true", "1.0", "[]", "0", "0", "0", "0"])
    );
}
#[test]
fn string_unknown_keys_and_union_receivers_are_conservative() {
    let source="<?php function inspect(string $s,$key){echo $s[$key];}/** @param string|array<string,int> $a */function either($a){echo $a['name'];}";
    assert!(offsets(source).is_empty());
}
#[test]
fn string_trailing_whitespace_obeys_php_eight_numeric_string_change() {
    let source = "<?php $s='abc';echo $s['1 '];";
    assert_eq!(problems(source, Some((7, 4))).len(), 1);
    assert!(problems(source, Some((8, 0))).is_empty());
}
#[test]
fn local_same_named_array_key_exists_does_not_prove_builtin_semantics() {
    let source="<?php namespace Custom;function array_key_exists($key,$array){return true;}/** @param array{x?:int} $a */function inspect(array $a){if(array_key_exists('x',$a)){echo $a['x'];}}";
    assert_eq!(
        offsets(source),
        expected(POSSIBLY_UNDEFINED_OFFSET, &["'x'"])
    );
}
#[test]
fn list_integer_keys_are_not_plus_signed_or_zero_prefixed_string_keys() {
    let source="<?php /** @param non-empty-list<int> $a */ function inspect(array $a){echo $a[true];echo $a['0'];echo $a['+0'];echo $a['00'];}";
    assert_eq!(
        offsets(source),
        expected(UNDEFINED_OFFSET, &["'+0'", "'00'"])
    );
}
#[test]
fn closed_optional_shape_count_can_prove_the_optional_key_present() {
    let source="<?php /** @param array{required:int,optional?:int} $a */ function inspect(array $a){if(count($a)===2){echo $a['optional'];}}";
    assert!(offsets(source).is_empty());
}
#[test]
fn nested_string_mutation_and_append_follow_real_string_operations() {
    let source = "<?php $s='abc';$s[0][0]='x';$s[]='x';$empty='';$empty[]='x';";
    assert_eq!(problems(source, Some((8, 0))).len(), 3);
    assert_eq!(problems("<?php $s='';$s[]='x';", Some((7, 0))).len(), 0);
}
#[test]
fn guarded_offsets_with_dynamic_but_identical_finite_local_key_are_quiet() {
    let source="<?php /** @param array{x?:int,y?:int} $a\n * @param 'x'|'y' $key */function inspect(array $a,string $key){if(isset($a[$key])){echo $a[$key];}}";
    assert!(offsets(source).is_empty());
}
#[test]
fn string_padding_and_reference_escapes_invalidate_stale_literal_length_only() {
    let source="<?php $s='abc';$s[99]='x';echo $s[99];$s='abc';echo $s[99];function pad(&$s){$s[99]='x';}$s='abc';pad($s);echo $s[99];";
    assert_eq!(offsets(source), expected(STRING_OFFSET, &["99"]));
}
#[test]
fn native_property_boolean_and_named_builtin_guards_keep_the_same_offset_quiet() {
    let source="<?php use function array_key_exists as has;class C{/** @var array{x?:int} */public array $data;public function inspect(){if(isset($this->data['x'])===true){echo $this->data['x'];}}}/** @param array{x?:int} $a */function inspect(array $a){if(has(array:$a,key:'x')){echo $a['x'];}if(empty($a['x'])===false){echo $a['x'];}}";
    assert!(offsets(source).is_empty());
}

#[test]
fn reference_cell_output_preserves_closed_siblings_and_missing_key_proofs() {
    let source = "<?php function output(&$value){}$a=['kept'=>1];output($a['created']);echo $a['kept'];echo $a['created'];echo $a['missing'];";
    assert_eq!(offsets(source), expected(UNDEFINED_OFFSET, &["'missing'"]));
}

#[test]
fn valid_string_byte_write_does_not_become_array_and_invalid_write_retains_string_kind() {
    let source = "<?php $s='abc';$s[0]='z';$s[0].='x';$s['bad']='x';unset($s[0]);";
    assert_eq!(
        offsets(source),
        expected(STRING_OFFSET, &["0", "'bad'", "0"])
    );
    assert!(offsets("<?php $s='abc';$s[0]='z';echo $s[0];").is_empty());
}

#[test]
fn unset_argument_wrappers_remain_string_unsets_while_array_cells_are_legal() {
    let source = "<?php $s='abc';$a=['x'=>1];unset($s[0],$a['x']);";
    assert_eq!(offsets(source), expected(STRING_OFFSET, &["0"]));
}
