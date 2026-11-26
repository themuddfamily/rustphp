use super::*;
use crate::php::{db::PhpExtension, MemorySource};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
fn db(source: &str) -> PhpDb {
    let files = MemorySource::new();
    files.insert("/p/expressions.php", source);
    PhpDb::new(Arc::new(files))
}
fn expression(source: &str, env: Env) -> (PhpType, Env, Vec<Edge>, BodyTypes) {
    expression_context(source, env, false)
}
fn expression_context(
    source: &str,
    mut env: Env,
    unwind: bool,
) -> (PhpType, Env, Vec<Edge>, BodyTypes) {
    let db = db(source);
    let root = db
        .parse(Path::new("/p/expressions.php"))
        .unwrap()
        .syntax_node();
    let expression = root
        .children()
        .filter(|node| kind(node) == Some(N::ExprStmt))
        .last()
        .and_then(|node| exprs(&node).first().cloned())
        .unwrap();
    let mut analyzer = Analyzer::new(
        &db,
        NameContext::at(&root, expression.text_range().start()),
        None,
    );
    analyzer.unwind_depth = usize::from(unwind);
    let ty = analyzer.expr(&expression, &mut env);
    (ty, env, analyzer.abrupt, analyzer.out)
}
fn returns(source: &str) -> PhpType {
    let db = db(source);
    let root = db
        .parse(Path::new("/p/expressions.php"))
        .unwrap()
        .syntax_node();
    let function = root
        .descendants()
        .filter_map(FunctionLike::cast)
        .find(|function| function.name().is_some_and(|name| name.name() == "subject"))
        .unwrap();
    Analyzer::new(
        &db,
        NameContext::at(&root, function.syntax().text_range().start()),
        None,
    )
    .function(&function, Env::default())
}
#[test]
fn evaluated_arguments_receivers_names_arrays_and_operators_propagate_without_later_effects() {
    for source in [
        "<?php consume($first=1,throw new Boom(),$late=2);",
        "<?php (throw new Boom())->run($late=2);",
        "<?php (throw new Boom())($late=2);",
        "<?php $object->{throw new Boom()}($late=2);",
        "<?php [throw new Boom() => ($late=2)];",
        "<?php [throw new Boom(),($late=2)];",
        "<?php -(throw new Boom());",
        "<?php (string)(throw new Boom());",
        "<?php print(throw new Boom());",
        "<?php new (throw new Boom())($late=2);",
    ] {
        let (ty, env, edges, _) = expression(source, Env::default());
        assert_eq!(ty, PhpType::Never, "{source}");
        assert!(!env.contains_key("late"), "{source}");
        assert!(
            edges
                .iter()
                .all(|edge| matches!(edge.outcome, Outcome::Throw(_))),
            "{source}"
        );
    }
    let (_, env, _, _) = expression(
        "<?php consume($first=1,throw new Boom(),$first=2);",
        Env::default(),
    );
    assert_eq!(env.get("first"), Some(&PhpType::IntLiteral(1)));
}
#[test]
fn lazy_and_conditional_paths_evaluate_only_live_operands_and_keep_normal_writes() {
    for source in [
        "<?php false && ($late=1);",
        "<?php true || ($late=1);",
        "<?php 42 ?? ($late=1);",
        "<?php true ? 42 : ($late=1);",
        "<?php false ? ($late=1) : 42;",
    ] {
        let (ty, env, edges, _) = expression(source, Env::default());
        assert_ne!(ty, PhpType::Never);
        assert!(!env.contains_key("late"));
        assert!(edges.is_empty());
    }
    let (ty, env, edges, _) = expression(
        "<?php $flag ? exit : ($kept=42);",
        Env::from_iter([("flag".into(), PhpType::Bool)]),
    );
    assert_eq!(ty, PhpType::IntLiteral(42));
    assert_eq!(env.get("kept"), Some(&PhpType::IntLiteral(42)));
    assert!(edges.iter().any(|edge| edge.outcome == Outcome::Exit));
    let (_, env, edges, _) = expression("<?php $missing ?? ($kept=42);", Env::default());
    assert!(!env.contains_key("missing"));
    assert!(env.contains_key("kept"));
    assert!(edges.is_empty());
    let (ty, env, edges, _) = expression("<?php $missing ??= exit;", Env::default());
    assert_eq!(ty, PhpType::Never);
    assert!(!env.contains_key("missing"));
    assert!(edges.iter().all(|edge| edge.outcome == Outcome::Exit));
    let (_, env, edges, _) = expression(
        "<?php isset($missing,$array[throw new Boom()]);",
        Env::default(),
    );
    assert!(!env.contains_key("missing"));
    assert!(edges.is_empty());
}
#[test]
fn nullsafe_chains_skip_dynamic_names_arguments_static_access_and_offsets_but_not_outer_calls() {
    for source in [
        "<?php $object?->run($late=1);",
        "<?php $object?->run()->next($late=1);",
        "<?php ($object?->run())->next($late=1);",
        "<?php $object?->run()[throw new Boom()];",
        "<?php $object?->run()::next($late=1);",
        "<?php $object?->{throw new Boom()}($late=1);",
    ] {
        let (ty, env, edges, _) =
            expression(source, Env::from_iter([("object".into(), PhpType::Null)]));
        assert_eq!(ty, PhpType::Null, "{source}");
        assert!(!env.contains_key("late"));
        assert!(edges.is_empty(), "{source}");
    }
    let (_, env, _, _) = expression(
        "<?php consume($object?->run(),$after=1);",
        Env::from_iter([("object".into(), PhpType::Null)]),
    );
    assert_eq!(env.get("after"), Some(&PhpType::IntLiteral(1)));
    let (ty, env, edges, _) = expression(
        "<?php class C{function run():void{}} $object?->run()->next($late=1);",
        Env::from_iter([("object".into(), PhpType::named("C"))]),
    );
    assert_eq!(ty, PhpType::Never);
    assert!(!env.contains_key("late"));
    assert!(edges
        .iter()
        .all(|edge| matches!(edge.outcome, Outcome::Throw(_))));
}
#[test]
fn exit_never_becomes_a_catchable_throw_or_runs_finally_through_expression_wrappers() {
    for value in [
        "consume(exit)",
        "[exit]",
        "42 + exit",
        "true ? exit : 0",
        "(int)(exit)",
    ] {
        let code = format!(
            "<?php function subject(){{try{{return {value};}}finally{{return 'must-not-run';}}}}"
        );
        assert_eq!(returns(&code), PhpType::Never, "{value}");
    }
    assert_eq!(returns("<?php function subject(){try{return consume(throw new Boom());}finally{return 'cleanup';}}").base_type(),PhpType::String);
}
#[test]
fn match_evaluates_conditions_in_order_and_only_selected_result_and_defers_default() {
    let (ty,env,edges,_)=expression("<?php match(2){default=>($wrong=1),1=>($wrong=2),2=>($right=42),throw new Boom()=>($wrong=3)};",Env::default());
    assert_eq!(ty, PhpType::IntLiteral(42));
    assert!(env.contains_key("right"));
    assert!(!env.contains_key("wrong"));
    assert!(edges.is_empty());
    let (ty, env, edges, _) = expression(
        "<?php match(2){1=>($wrong=1),throw new Boom()=>($wrong=2),default=>($wrong=3)};",
        Env::default(),
    );
    assert_eq!(ty, PhpType::Never);
    assert!(!env.contains_key("wrong"));
    assert!(edges
        .iter()
        .all(|edge| matches!(edge.outcome, Outcome::Throw(_))));
}
#[test]
fn eager_unspecified_order_keeps_both_abrupt_environments_and_addresses_are_not_evaluated_twice() {
    let (ty, _, edges, _) = expression(
        "<?php ($state=1) + (throw new Boom());",
        Env::from_iter([("state".into(), PhpType::IntLiteral(0))]),
    );
    assert_eq!(ty, PhpType::Never);
    assert!(edges
        .iter()
        .any(|edge| edge.env.get("state") == Some(&PhpType::IntLiteral(0))));
    assert!(edges
        .iter()
        .any(|edge| edge.env.get("state") == Some(&PhpType::IntLiteral(1))));
    let array = PhpType::Shape(vec![("1".into(), PhpType::IntLiteral(0), false)]);
    let (_, env, _, _) = expression(
        "<?php ++$array[++$index];",
        Env::from_iter([
            ("array".into(), array),
            ("index".into(), PhpType::IntLiteral(0)),
        ]),
    );
    assert_eq!(env.get("index"), Some(&PhpType::IntLiteral(1)));
}
#[test]
fn real_noreturn_metadata_contributes_to_inference_and_unrelated_names_do_not() {
    let (ty,env,_,_)=expression(&rustphp_index::php::stubs::expand_stub_names("<?php use @STUBNS@\\NoReturn as Stop; #[Stop] function halt(){} consume(halt(),$late=1);"),Env::default());
    assert_eq!(ty, PhpType::Never);
    assert!(!env.contains_key("late"));
    let (ty, env, _, _) = expression(
        "<?php namespace Demo; #[NoReturn] function halt(){} consume(halt(),$after=1);",
        Env::default(),
    );
    assert_ne!(ty, PhpType::Never);
    assert!(env.contains_key("after"));
    let files = MemorySource::new();
    let source = "<?php function halt(){} function subject(){halt();return 42;}";
    files.insert("/p/expressions.php", source);
    files.insert(
        "/p/.rustphp.meta.php",
        "<?php namespace RUSTPHP_META {exitPoint(\\halt());}",
    );
    let db = PhpDb::new(Arc::new(files));
    let root = db
        .parse(Path::new("/p/expressions.php"))
        .unwrap()
        .syntax_node();
    let function = root
        .descendants()
        .filter_map(FunctionLike::cast)
        .find(|function| function.name().is_some_and(|name| name.name() == "subject"))
        .unwrap();
    assert_eq!(
        Analyzer::new(&db, NameContext::default(), None).function(&function, Env::default()),
        PhpType::Never
    );
}
#[derive(Default)]
struct AstCalls(Mutex<Vec<(String, Vec<PhpType>)>>);
impl PhpExtension for AstCalls {
    fn call_type_at(
        &self,
        _db: &PhpDb,
        callee: &Callee,
        _literal: Option<&str>,
        args: &[PhpType],
        call: &PhpSyntaxNode,
    ) -> Option<PhpType> {
        if matches!(callee,Callee::Function(name)if *name=="chosen") {
            self.0
                .lock()
                .unwrap()
                .push((call.text().to_string(), args.to_vec()));
            Some(PhpType::Int)
        } else {
            None
        }
    }
}
#[test]
fn extension_ast_hook_receives_original_call_only_after_arguments_finish() {
    let source = "<?php chosen(9);";
    let db = db(source);
    let extension = Arc::new(AstCalls::default());
    db.add_extension(extension.clone());
    let root = db
        .parse(Path::new("/p/expressions.php"))
        .unwrap()
        .syntax_node();
    let call = root
        .descendants()
        .find(|node| kind(node) == Some(N::FuncCall))
        .unwrap();
    let mut analyzer = Analyzer::new(&db, NameContext::default(), None);
    assert_eq!(analyzer.expr(&call, &mut Env::default()), PhpType::Int);
    let calls = extension.0.lock().unwrap();
    assert_eq!(calls[0].0, "chosen(9)");
    assert_eq!(calls[0].1, [PhpType::IntLiteral(9)]);
}

#[test]
fn coalesce_abrupt_rhs_narrows_continuing_values_without_defining_missing_locals() {
    for source in ["<?php $value ?? exit;", "<?php $value ??= exit;"] {
        let (ty, env, _, _) = expression(
            source,
            Env::from_iter([("value".into(), PhpType::nullable(PhpType::Int))]),
        );
        assert_eq!(ty, PhpType::Int);
        assert_eq!(env.get("value"), Some(&PhpType::Int));
    }
    let (_, env, _, _) = expression("<?php $_SERVER ?? ($fallback=1);", Env::default());
    assert!(!env.contains_key("fallback"));
}

#[test]
fn builtin_exception_path_preserves_argument_effects_without_definite_success_writes() {
    let (_, normal, edges, _) = expression_context(
        "<?php extract(['x'=>($argument=7)]);",
        Env::from_iter([("x".into(), PhpType::String)]),
        true,
    );
    assert_eq!(normal.get("x"), Some(&PhpType::IntLiteral(7)));
    let call = edges.last().expect("potential call exception");
    assert_eq!(call.env.get("argument"), Some(&PhpType::IntLiteral(7)));
    assert_eq!(
        call.env.get("x"),
        Some(&PhpType::union([PhpType::String, PhpType::IntLiteral(7)]))
    );
    let (_, _, edges, _) =
        expression_context("<?php extract(['introduced'=>7]);", Env::default(), true);
    assert_eq!(
        edges.last().unwrap().env.get("introduced"),
        Some(&PhpType::Mixed)
    );
}

#[test]
fn match_true_predicates_refine_selected_operands_and_remaining_defaults() {
    assert_eq!(returns("<?php function subject(int|string $value){return match(true){is_int($value)=>$value,default=>throw new Boom()};}"), PhpType::Int);
    assert_eq!(returns("<?php function subject(int|string $value){return match(true){is_int($value)=>throw new Boom(),default=>$value};}"), PhpType::String);
    assert_eq!(returns("<?php function subject(int|string|null $value){return match(true){is_int($value),is_string($value)=>$value,default=>throw new Boom()};}"), PhpType::union([PhpType::Int,PhpType::String]));
    assert_eq!(returns("<?php function subject(int|string|null $value){return match(true){!is_null($value)&&(is_int($value)||is_string($value))=>$value,default=>throw new Boom()};}"), PhpType::union([PhpType::Int,PhpType::String]));
    assert_eq!(returns("<?php function subject(?int $value){return match(true){isset($value)=>$value,default=>throw new Boom()};}"), PhpType::Int);
    assert_eq!(returns("<?php class Item{} function subject(Item|string $value){return match(true){$value instanceof Item=>$value,default=>throw new Boom()};}"), PhpType::named("Item"));
}

#[test]
fn match_true_preserves_strictness_unknowns_and_lazy_predicate_effects() {
    let (ty, env, _, _) = expression(
        "<?php match(true){1=>($wrong=1),'yes'=>($wrong=2),default=>($right=3)};",
        Env::default(),
    );
    assert_eq!(ty, PhpType::IntLiteral(3));
    assert!(!env.contains_key("wrong"));
    assert_eq!(env.get("right"), Some(&PhpType::IntLiteral(3)));
    assert_eq!(returns("<?php function subject(int|string $value,$condition){return match(true){$condition=>$value,default=>throw new Boom()};}"),PhpType::union([PhpType::Int,PhpType::String]));
    let mut input = Env::default();
    input.insert("count".into(), PhpType::IntLiteral(0));
    let (ty, env, edges, _) = expression("<?php match(true){(++$count===1)=>($chosen=$count),(++$count===2)=>($wrong=1),default=>($wrong=2)};",input);
    assert_eq!(ty, PhpType::IntLiteral(1));
    assert_eq!(env.get("count"), Some(&PhpType::IntLiteral(1)));
    assert!(!env.contains_key("wrong"));
    assert!(edges.is_empty());
    let (ty, env, edges, _) = expression(
        "<?php match(true){throw new Boom()=>($wrong=1),default=>($wrong=2)};",
        Env::default(),
    );
    assert_eq!(ty, PhpType::Never);
    assert!(!env.contains_key("wrong"));
    assert!(!edges.is_empty());
}

#[test]
fn match_true_does_not_restore_predicate_facts_over_later_mutations_or_shadowed_helpers() {
    assert_eq!(returns("<?php function subject(int|string $value){return match(true){is_int($value)&&(($value='changed')==='changed')=>$value,default=>throw new Boom()};}"),PhpType::StringLiteral("changed".into()));
    assert_eq!(returns("<?php function is_int($value):bool{return true;}function subject(int|string $value){return match(true){is_int($value)=>$value,default=>throw new Boom()};}"),PhpType::union([PhpType::Int,PhpType::String]));
}
