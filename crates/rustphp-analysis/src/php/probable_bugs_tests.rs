//! Production inspect_with fixtures; deliberately unexecuted during source work.
use super::*;
use rustphp_semantic::php::MemorySource;
fn inspect_source(source: &str, level: Option<(u8, u8)>) -> Vec<(String, String, String)> {
    let files = MemorySource::new();
    files.insert("/p/bugs.php", source);
    let db = PhpDb::new(Arc::new(files));
    inspect_with(
        &db,
        Path::new("/p/bugs.php"),
        &Options {
            level,
            ..Options::default()
        },
    )
    .into_iter()
    .filter(|p| {
        matches!(
            p.diagnostic.code.as_str(),
            FOREACH_NON_ITERABLE
                | SWITCH_FALLTHROUGH
                | INFINITE_RECURSION
                | LOOP_VARIABLE_OVERWRITE
                | TERNARY_COALESCE_PRECEDENCE
                | INCOMPATIBLE_COMPARISON
                | UNUSED_MATCH_RESULT
                | INVALID_PREG_PATTERN
        )
    })
    .map(|p| {
        (
            p.diagnostic.code.to_string(),
            source[p.diagnostic.range].to_owned(),
            p.diagnostic.message,
        )
    })
    .collect()
}
fn ranges(source: &str, code: &str) -> Vec<String> {
    inspect_source(source, None)
        .into_iter()
        .filter(|p| p.0 == code)
        .map(|p| p.1)
        .collect()
}
#[test]
fn foreach_uses_actual_scalar_union_facts() {
    let src = "<?php $n=42;foreach($n as $v){} function f(int|string $x){foreach($x as $v){}}";
    assert_eq!(ranges(src, FOREACH_NON_ITERABLE), ["$n", "$x"]);
}
#[test]
fn foreach_objects_shapes_lists_and_unknown_union_remain_valid() {
    let src="<?php class C{public $x=1;} $c=new C;foreach($c as $v){}foreach([1,2] as $v){} function f(mixed $a,array|int $b,iterable $c){foreach($a as $v){}foreach($b as $v){}foreach($c as $v){}}";
    assert!(ranges(src, FOREACH_NON_ITERABLE).is_empty());
}
#[test]
fn unreachable_foreach_has_no_invented_value_fact() {
    assert!(ranges(
        "<?php function f(){return;foreach(42 as $v){}}",
        FOREACH_NON_ITERABLE
    )
    .is_empty());
}
#[test]
fn completion_only_nested_foreach_is_suppressed_but_live_labeled_and_callback_units_are_checked() {
    assert!(ranges(
        "<?php function f(){return;{foreach(42 as $v){}}}",
        FOREACH_NON_ITERABLE
    )
    .is_empty());
    assert_eq!(
        ranges(
            "<?php function f(){goto live;return;live:foreach(42 as $v){}}",
            FOREACH_NON_ITERABLE
        ),
        ["42"]
    );
    assert_eq!(
        ranges(
            "<?php function f(){ $callback=function(){foreach(42 as $v){}}; }",
            FOREACH_NON_ITERABLE
        ),
        ["42"]
    );
}

#[test]
fn loop_overwrite_reports_only_discarded_initial_plain_values() {
    let src="<?php foreach([1] as $key=>$value){$value=0;}foreach([1] as $v){$v=$v+1;}foreach([1] as &$v){$v=0;}foreach([1] as $v){echo $v;$v=0;}";
    assert_eq!(ranges(src, LOOP_VARIABLE_OVERWRITE), ["$value"]);
}
#[test]
fn switch_reports_only_nonempty_reachable_fallthrough() {
    let src =
        "<?php switch($x){case 1: echo 1;case 2: return;case 3:case 4: break;default: echo 5;}";
    let findings = ranges(src, SWITCH_FALLTHROUGH);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].contains("echo 1"));
}
#[test]
fn documented_fallthrough_comments_are_honored_but_strings_are_not_comments() {
    let src="<?php switch($x){case 1:echo 1; // falls through\ncase 2:echo 2;/* no break */case 3:echo 'fallthrough';case 4:break;}";
    let findings = ranges(src, SWITCH_FALLTHROUGH);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].contains("'fallthrough'"));
}
#[test]
fn switch_nested_loop_breaks_and_unknown_try_do_not_claim_case_termination() {
    let src =
        "<?php switch($x){case 1:while($run){break;}case 2:try{f();}finally{g();}case 3:break;}";
    assert!(ranges(src, SWITCH_FALLTHROUGH).is_empty());
}
#[test]
fn switch_all_returning_branches_throw_exit_and_never_calls_terminate() {
    let src="<?php function stop():never{throw new Exception;} switch($x){case 1:if($ok){return;}else{throw new Exception;}case 2:stop();case 3:exit;case 4:if(true){return;}case 5:break;}";
    assert!(ranges(src, SWITCH_FALLTHROUGH).is_empty());
}
#[test]
fn conditional_case_return_still_exposes_the_other_fallthrough_path() {
    let src = "<?php switch($x){case 1:if($ok){return;}case 2:break;}";
    assert_eq!(ranges(src, SWITCH_FALLTHROUGH).len(), 1);
}
#[test]
fn direct_and_all_branch_recursion_require_every_normal_path() {
    let src="<?php function a(){return a();}function b($x){if($x){return b($x);}else{b($x);}}function c($x){if($x){return 1;}return c($x);}";
    let names: Vec<_> = ranges(src, INFINITE_RECURSION)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect();
    assert_eq!(names, ["a", "b"]);
}
#[test]
fn conditional_recursive_path_followed_by_recursion_is_unconditional() {
    let src = "<?php function f($x){if($x){f($x);}f($x);}function g(){if(false){return 0;}g();}";
    let names: Vec<_> = ranges(src, INFINITE_RECURSION)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect();
    assert_eq!(names, ["f", "g"]);
}
#[test]
fn recursion_respects_namespace_aliases_and_physical_locations() {
    let src="<?php namespace A;function f(){return \\A\\f();}namespace B;function f(){return \\A\\f();}";
    assert_eq!(ranges(src, INFINITE_RECURSION).len(), 1);
}
#[test]
fn methods_require_nonvirtual_self_dispatch() {
    let src="<?php class C{private function p(){return $this->p();}public function q(){return $this->q();}final public function f(){return $this->f();}public static function s(){return self::s();}public static function t(){return static::t();}}";
    let names: Vec<_> = ranges(src, INFINITE_RECURSION)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect();
    assert_eq!(names, ["p", "f", "s"]);
}
#[test]
fn effectful_arguments_type_errors_dynamic_calls_generators_and_partial_sources_are_not_proofs() {
    let src="<?php function a(){return a(side_effect());}function b(int $x){return b('wrong');}function c($f){return $f();}function d(){yield 1;d();}function e(){try{e();}catch(Exception $e){return;}}";
    assert!(ranges(src, INFINITE_RECURSION).is_empty());
    assert!(ranges(
        "<?php function incomplete(){incomplete( ;}",
        INFINITE_RECURSION
    )
    .is_empty());
}
#[test]
fn duplicate_physical_function_declarations_withhold_recursion() {
    assert!(ranges(
        "<?php function f(){return f();}function f(){return 1;}",
        INFINITE_RECURSION
    )
    .is_empty());
}
#[test]
fn mixed_precedence_requires_explicit_parentheses() {
    let src = "<?php $x=$a??$b?$c:$d; $y=($a??$b)?$c:$d; $z=$a??($b?$c:$d);";
    assert_eq!(ranges(src, TERNARY_COALESCE_PRECEDENCE).len(), 1);
}
#[test]
fn incompatible_identity_is_distinct_from_legal_php_coercion() {
    let src="<?php function f(int $a,string $b){$a===$b;$a==$b;$a!==1;} []=='text'; []==false; []==null;";
    assert_eq!(ranges(src, INCOMPATIBLE_COMPARISON).len(), 2);
}
#[test]
fn mixed_or_overlapping_union_comparisons_do_not_warn() {
    assert!(ranges(
        "<?php function f(mixed $a,int|string $b){$a===1;$b===1;}",
        INCOMPATIBLE_COMPARISON
    )
    .is_empty());
}
#[test]
fn unused_match_checks_value_only_arms_and_retains_statement_dispatch() {
    let src="<?php match($x){1=>'a',default=>'b'};match($x){1=>f(),default=>g()};$v=match($x){default=>'used'};";
    assert_eq!(ranges(src, UNUSED_MATCH_RESULT).len(), 1);
}
#[test]
fn native_pcre_validates_advanced_syntax_without_python_dialect_rejection() {
    let src = r#"<?php preg_match('~(?|(a)|(b))\K\p{L}++~u',$s);preg_match('~(*UTF)(?<x>a)(?<x>b)~J',$s);preg_match('~(?<x>a)(?&x)~',$s);"#;
    assert!(ranges(src, INVALID_PREG_PATTERN).is_empty());
}
#[test]
fn invalid_pcre_delimiters_syntax_and_named_pattern_are_inspected() {
    let src="<?php preg_match('abc',$s);preg_match('/[a-/',$s);preg_match(subject:$s,pattern:'/(/');preg_replace(['/ok/','/(/'],'x',$s);";
    assert_eq!(ranges(src, INVALID_PREG_PATTERN).len(), 4);
}
#[test]
fn paired_delimiters_escaping_and_unicode_pattern_decoding_follow_php() {
    let src = r#"<?php preg_match('{a{2}}',$s);preg_match('/a\/b/',$s);preg_match("/\u{41}/u",$s);preg_match('/ok/\t',$s);"#;
    assert_eq!(ranges(src, INVALID_PREG_PATTERN).len(), 1);
}
#[test]
fn regex_modifier_availability_tracks_selected_php_version() {
    let src = "<?php preg_match('/(a)/n',$s);preg_match('/a/ir',$s);preg_match('/a/e',$s);";
    let count = |level| {
        inspect_source(src, Some(level))
            .into_iter()
            .filter(|p| p.0 == INVALID_PREG_PATTERN)
            .count()
    };
    assert_eq!(count((8, 1)), 3);
    assert_eq!(count((8, 4)), 1);
}
#[test]
fn dynamic_patterns_and_namespaced_shadow_functions_are_unknown() {
    let src="<?php namespace P;function preg_match($pattern,$subject){}preg_match('/(/',$s);\\preg_match($runtime,$s);";
    assert!(ranges(src, INVALID_PREG_PATTERN).is_empty());
}
#[test]
fn pattern_resource_limits_are_not_misreported_as_invalid_regex() {
    assert!(pcre::invalid(&format!("/{}/", "a".repeat(65537)), (8, 4)).is_none());
    assert!(pcre::invalid(
        &format!("/{}a{}/", "(".repeat(150), ")".repeat(150)),
        (8, 4)
    )
    .is_none());
}

#[test]
fn preg_builtin_import_aliases_and_callback_array_pattern_keys_are_live_consumers() {
    let src="<?php namespace P;use function preg_match as matches;matches('/(/',$s);\\preg_replace_callback_array(['/(/'=>fn($m)=>$m],$s);";
    assert_eq!(ranges(src, INVALID_PREG_PATTERN).len(), 2);
}
#[test]
fn unused_match_array_values_are_discarded_but_new_objects_remain_effectful() {
    let src = "<?php match($x){default=>[1,'x']};match($x){default=>new C};";
    assert_eq!(ranges(src, UNUSED_MATCH_RESULT).len(), 1);
}
