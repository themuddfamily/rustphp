use super::*;
use crate::php::{query, MemorySource};
use std::path::Path;
fn facts(source: &str) -> (BodyTypes, TextSize) {
    let source_path = Path::new("/project/variables.php");
    let files = MemorySource::new();
    files.insert(source_path, source);
    let db = PhpDb::new(Arc::new(files));
    let root = db.parse(source_path).unwrap().syntax_node();
    let offset = TextSize::new((source.find("/*read*/").unwrap() + "/*read*/".len()) as u32);
    (
        query::unit_at(&db, source_path, &root, offset).types,
        offset,
    )
}
fn state(source: &str, name: &str) -> DefinitionState {
    let (types, offset) = facts(source);
    types
        .variable_accesses
        .iter()
        .find(|(range, _)| range.start() == offset)
        .unwrap_or_else(|| panic!("missing variable access after marker: {source}"))
        .1
        .iter()
        .find(|access| access.name == name && access.kind == VariableAccessKind::Read)
        .unwrap()
        .definition
}
#[test]
fn actual_cfg_tracks_binding_existence_independently_of_mixed_and_source_order() {
    for (body, expected) in [
        ("/*read*/$x; $x=1;", DefinitionState::Undefined),
        ("$x=unknown(); /*read*/$x;", DefinitionState::Defined),
        (
            "if($flag){$x=1;} /*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "if($flag){$x=1;}else{$x=null;} /*read*/$x;",
            DefinitionState::Defined,
        ),
        ("$x=1;unset($x);/*read*/$x;", DefinitionState::Undefined),
        (
            "while($flag){$x=1;break;}/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "do{$x=1;}while($flag);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "foreach($values as &$x){}/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "if($flag){return;}$x=1;/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "goto skip;$x=1;skip:/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "try{$x=1;}finally{unset($x);}/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "try{mayThrow();$x=1;}catch(Throwable $e){}/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "try{mayThrow();}finally{$x=1;}/*read*/$x;",
            DefinitionState::Defined,
        ),
        ("$flag&&($x=1);/*read*/$x;", DefinitionState::MaybeUndefined),
        ("$flag||($x=1);/*read*/$x;", DefinitionState::MaybeUndefined),
        ("$x??=1;/*read*/$x;", DefinitionState::Defined),
        ("if(!isset($x)){$x=1;}/*read*/$x;", DefinitionState::Defined),
        ("global $x;/*read*/$x;", DefinitionState::Defined),
        ("static $x;/*read*/$x;", DefinitionState::Defined),
    ] {
        assert_eq!(
            state(
                &format!("<?php function subject($flag,$values){{{body}}}"),
                "x"
            ),
            expected,
            "{body}"
        );
    }
}
#[test]
fn finite_indirect_symbols_share_normal_reference_and_binding_cells() {
    for (body, expected) in [
        ("$name='x';$$name=1;/*read*/$x;", DefinitionState::Defined),
        (
            "${'x'}=1;unset(${'x'});/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "$name=$flag?'x':'y';$$name=1;/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "$name='x';$alias=&$$name;$alias=2;/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "$name='x';$$name['a']=1;/*read*/$x;",
            DefinitionState::Defined,
        ),
        ("$x=1;$$unknown=2;/*read*/$x;", DefinitionState::Defined),
        ("$$unknown=2;/*read*/$x;", DefinitionState::Unknown),
        (
            "$x=1;unset($$unknown);/*read*/$x;",
            DefinitionState::Unknown,
        ),
        (
            "$name='x';if($flag){$x=1;}if(isset($$name)){/*read*/$x;}",
            DefinitionState::Defined,
        ),
    ] {
        assert_eq!(
            state(
                &format!("<?php function subject($flag,$unknown){{{body}}}"),
                "x"
            ),
            expected,
            "{body}"
        );
    }
    let text = "<?php function subject(){ $name='x';$$name=41;++$$name;/*read*/$x;}";
    let (types, offset) = facts(text);
    let ty = types
        .exprs
        .iter()
        .find(|((range, _), _)| range.start() == offset)
        .unwrap()
        .1;
    assert_eq!(ty, &PhpType::IntLiteral(42));
}
#[test]
fn references_create_null_but_byvalue_arguments_do_not_create_bindings() {
    for (declarations, body, expected) in [
        (
            "function value($p){}",
            "value($x);/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "function reference(&$p){}",
            "reference($x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "function reference(&$p){}",
            "reference(p:$x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "function reference(&...$p){}",
            "reference($x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "class C{static function f(&$p){}}",
            "C::f($x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "class C{function f(&$p){}}",
            "$c=new C;$c->f($x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "class C{function __construct(&$p){}}",
            "new C($x);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "",
            "$f=function()use(&$x){};/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "",
            "$f=function()use($x){};/*read*/$x;",
            DefinitionState::Undefined,
        ),
        ("", "$a=&$x;unset($a);/*read*/$x;", DefinitionState::Defined),
    ] {
        assert_eq!(
            state(
                &format!("<?php {declarations} function subject(){{{body}}}"),
                "x"
            ),
            expected,
            "{body}"
        );
    }
    let text = "<?php function subject(){$alias=&$missing;/*read*/$missing;}";
    let (types, offset) = facts(text);
    assert_eq!(
        types
            .exprs
            .iter()
            .find(|((range, _), _)| range.start() == offset)
            .unwrap()
            .1,
        &PhpType::Null
    );
}
#[test]
fn symbol_builtins_and_unknown_tables_affect_only_their_flow_suffix() {
    for (body, expected) in [
        ("extract(['x'=>1]);/*read*/$x;", DefinitionState::Defined),
        ("extract($input);/*read*/$x;", DefinitionState::Unknown),
        ("$x=1;extract($input);/*read*/$x;", DefinitionState::Defined),
        ("eval($input);/*read*/$x;", DefinitionState::Unknown),
        ("eval($input);$x=1;/*read*/$x;", DefinitionState::Defined),
        ("/*read*/$x;eval($input);", DefinitionState::Undefined),
    ] {
        assert_eq!(
            state(&format!("<?php function subject($input){{{body}}}"), "x"),
            expected,
            "{body}"
        );
    }
}
#[test]
fn impossible_indirect_isset_branch_does_not_invent_access_events() {
    let source = "<?php function subject(){$name='x';if(isset($$name)){/*read*/$x;}}";
    let (types, offset) = facts(source);
    assert!(
        !types.variable_accesses.iter().any(|(range, accesses)| {
            range.start() == offset && accesses.iter().any(|access| access.name == "x")
        }),
        "dead branch must not create a live variable read"
    );
}

#[test]
fn finite_name_budget_never_turns_an_unbounded_symbol_table_into_proven_locals() {
    assert_eq!(
        finite_variable_names(&PhpType::union([
            PhpType::StringLiteral("x".into()),
            PhpType::StringLiteral("y".into())
        ])),
        Some(vec!["x".into(), "y".into()])
    );
    assert!(finite_variable_names(&PhpType::String).is_none());
    assert!(finite_variable_names(&PhpType::StringLiteral("x".repeat(65537))).is_none());
    assert!(finite_variable_names(&PhpType::StringLiteral("this".into())).is_none());
}

#[test]
fn nested_indirection_array_unset_and_alias_detachment_use_the_same_places() {
    for (body, expected) in [
        (
            "$name='pointer';$pointer='x';$$$name=2;/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "$name='x';$$name=['k'=>1];unset($$name['k']);/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "$name='x';$$name=1;$alias=&$$name;unset($$name);/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "$name='x';$$name=1;$alias=&$$name;unset($$name);/*read*/$alias;",
            DefinitionState::Defined,
        ),
    ] {
        let variable = if body.contains("/*read*/$alias") {
            "alias"
        } else {
            "x"
        };
        assert_eq!(
            state(&format!("<?php function subject(){{{body}}}"), variable),
            expected,
            "{body}"
        );
    }
}
#[test]
fn callable_constructor_and_bound_callback_contexts_keep_reference_and_this_bindings() {
    for (declarations, body) in [
        ("function byref(&$p){}", "$f=byref(...);$f($x);/*read*/$x;"),
        (
            "class Invokable{function __invoke(&$p){}}",
            "$f=new Invokable;$f($x);/*read*/$x;",
        ),
        ("", "new class($x){function __construct(&$p){}};/*read*/$x;"),
        ("function byref(&...$p){}", "byref(named:$x);/*read*/$x;"),
    ] {
        assert_eq!(
            state(
                &format!("<?php {declarations} function subject(){{{body}}}"),
                "x"
            ),
            DefinitionState::Defined,
            "{body}"
        );
    }
    struct Bound;
    impl crate::php::PhpExtension for Bound {
        fn function_context(
            &self,
            _: &PhpDb,
            _: &Path,
            _: &PhpSyntaxNode,
        ) -> Option<crate::php::FunctionContext> {
            Some(crate::php::FunctionContext {
                this_type: Some(PhpType::named("TestCase")),
                parameters: Vec::new(),
                bound_scope: None,
            })
        }
    }
    let source = "<?php $test=function(){/*read*/$this;};";
    let files = MemorySource::new();
    let path = Path::new("/project/pest.php");
    files.insert(path, source);
    let db = PhpDb::new(Arc::new(files));
    db.add_extension(Arc::new(Bound));
    let offset = TextSize::new((source.find("/*read*/").unwrap() + 8) as u32);
    let root = db.parse(path).unwrap().syntax_node();
    let types = query::unit_at(&db, path, &root, offset).types;
    assert!(types
        .variable_accesses
        .values()
        .flatten()
        .any(|access| access.name == "this" && access.definition == DefinitionState::Defined));
}

#[test]
fn concrete_collection_and_switch_paths_preserve_zero_vs_positive_iterations() {
    for (body, expected) in [
        ("foreach([] as $x){}/*read*/$x;", DefinitionState::Undefined),
        ("foreach([1] as $x){}/*read*/$x;", DefinitionState::Defined),
        (
            "foreach([1] as $x){unset($x);}/*read*/$x;",
            DefinitionState::Undefined,
        ),
        (
            "switch($flag){case 1:$x=1;break;default:$x=2;}/*read*/$x;",
            DefinitionState::Defined,
        ),
        (
            "switch($flag){case 1:$x=1;break;}/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "$flag?($x=1):0;/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "$object?->f($x=1);/*read*/$x;",
            DefinitionState::MaybeUndefined,
        ),
        (
            "$name='x';$other=$$name??1;/*read*/$x;",
            DefinitionState::Undefined,
        ),
        ("if(false){$x=1;}/*read*/$x;", DefinitionState::Undefined),
    ] {
        assert_eq!(
            state(
                &format!("<?php function subject($flag,?object $object){{{body}}}"),
                "x"
            ),
            expected,
            "{body}"
        );
    }
}

#[test]
fn named_reference_outputs_keep_definedness_and_append_keeps_nested_facts() {
    let source = "<?php function output(&$value){} function subject(){output(value:$missing);/*read*/$missing;}";
    assert_eq!(state(source, "missing"), DefinitionState::Defined);
    let source = "<?php function subject(){$name='data';$$name=['items'=>[]];$$name['items'][]=7;/*read*/$data;}";
    let (types, offset) = facts(source);
    let ty = types
        .exprs
        .iter()
        .find(|((range, _), _)| range.start() == offset)
        .unwrap()
        .1;
    let nested = ty.element(Some("items"));
    let facts = nested
        .collection_view()
        .expect("append retains nested collection");
    assert_eq!((facts.min_len, facts.max_len), (1, Some(1)));
    assert_eq!(facts.array.element(Some("0")), PhpType::IntLiteral(7));
}

#[test]
fn implicit_setter_input_is_defined_from_native_property_contract() {
    for (source, name, expected, definition) in [
        (
            "<?php class C{public string $label{set{/*read*/$value;}}}",
            "value",
            PhpType::String,
            DefinitionState::Defined,
        ),
        (
            "<?php class C{public $label='initial'{set{/*read*/$value;}}}",
            "value",
            PhpType::Mixed,
            DefinitionState::Defined,
        ),
        (
            "<?php class C{public string $label{set(int $input){/*read*/$input;}}}",
            "input",
            PhpType::Int,
            DefinitionState::Defined,
        ),
        (
            "<?php class C{public string $label{get{/*read*/$value;}}}",
            "value",
            PhpType::Mixed,
            DefinitionState::Undefined,
        ),
        (
            "<?php class C{public self $label{set{/*read*/$value;}}}",
            "value",
            PhpType::named("C"),
            DefinitionState::Defined,
        ),
        (
            "<?php $c=new class{public string $label{set{/*read*/$value;}}};",
            "value",
            PhpType::String,
            DefinitionState::Defined,
        ),
    ] {
        assert_eq!(state(source, name), definition, "{source}");
        let (types, offset) = facts(source);
        assert!(
            types
                .exprs
                .iter()
                .any(|((range, _), ty)| range.start() == offset && *ty == expected),
            "{source}: {:?}",
            types.exprs
        );
    }
}
