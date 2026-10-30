use super::*;
use crate::php::{
    query::{type_at, variables_at},
    MemorySource,
};
use std::path::Path;

fn database(text: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/project/flow.php", text);
    PhpDb::new(Arc::new(source))
}
fn returns(text: &str) -> PhpType {
    let db = database(text);
    let path = Path::new("/project/flow.php");
    let root = db.parse(path).unwrap().syntax_node();
    let function = root
        .descendants()
        .filter_map(FunctionLike::cast)
        .find(|f| f.name().is_some_and(|n| n.name() == "subject"))
        .unwrap();
    let names = NameContext::at(&root, function.syntax().text_range().start());
    Analyzer::new(&db, names, None).function(&function, Env::default())
}
fn inferred(text: &str, needle: &str) -> PhpType {
    type_at(
        &database(text),
        Path::new("/project/flow.php"),
        TextSize::new(text.find(needle).unwrap() as u32),
    )
    .unwrap()
}

// Union branch traversal order is not a semantic contract. Retain every exact
// member and cardinality, so missing, widened or duplicate outcomes still fail.
macro_rules! assert_union_eq {
    ($actual:expr, $expected:expr $(,)?) => {{
        let actual = $actual;
        let expected = $expected;
        let actual_members = actual.members();
        let expected_members = expected.members();
        assert_eq!(actual_members.len(), expected_members.len(), "{actual:?}");
        for member in expected_members {
            assert!(
                actual_members.contains(&member),
                "{actual:?}: missing {member:?}"
            );
        }
    }};
}

#[test]
fn labeled_edges_skip_dead_assignments_and_reach_a_bounded_backward_fixpoint() {
    assert_eq!(
        returns("<?php function subject() {$x=1; goto done; $x='dead'; done: return $x;}"),
        PhpType::IntLiteral(1)
    );
    assert_union_eq!(returns("<?php function subject(bool $again) {$x=1; start: if($again) {$x='s'; goto start;} return $x;}"),PhpType::union([PhpType::IntLiteral(1),PhpType::StringLiteral("s".into())]));
    assert_eq!(
        returns("<?php function subject() {again: goto again; return 1;}"),
        PhpType::Never
    );
    assert_eq!(returns("<?php function subject() {$x=1; goto inside; if(false) {$x='dead'; inside: return $x;} return false;}"),PhpType::IntLiteral(1));
    assert_eq!(
        returns("<?php function subject() {{$x=1; goto outside; $x='dead';} outside:return $x;}"),
        PhpType::IntLiteral(1)
    );
}

#[test]
fn finally_replaces_or_resumes_return_values_without_reevaluating_them() {
    assert_eq!(
        returns("<?php function subject() {try {return 1;} finally {return 'replacement';}}"),
        PhpType::StringLiteral("replacement".into())
    );
    assert_union_eq!(returns("<?php function subject(bool $override) {try {return 1;} finally {if($override) return 'replacement';}}"),PhpType::union([PhpType::IntLiteral(1),PhpType::StringLiteral("replacement".into())]));
    assert_eq!(
        returns("<?php function subject() {$x=1; try {return $x;} finally {$x='later';}}"),
        PhpType::IntLiteral(1)
    );
    assert_eq!(returns("<?php class Failure extends \\Exception {} function subject(Failure $e) {try {return 1;} finally {throw $e;}}"),PhpType::Never);
    assert_eq!(
        returns("<?php function subject() {try {exit(0);} finally {return 'unreachable';}}"),
        PhpType::Never
    );
    assert_eq!(
        returns("<?php function subject() {try {while(true) {}} finally {return 'unreachable';}}"),
        PhpType::Never
    );
}

#[test]
fn finally_environment_reaches_break_continue_and_multilevel_loop_edges() {
    assert_eq!(returns("<?php function subject() {while(true) {try {break;} finally {return 'after';}} return 1;}"),PhpType::StringLiteral("after".into()));
    assert_eq!(returns("<?php function subject() {do {try {continue;} finally {return 'after';}} while(true); return 1;}"),PhpType::StringLiteral("after".into()));
    assert_eq!(returns("<?php function subject() {$x=0; while(true) {while(true) {try {break 2;} finally {$x='after';}} $x=false;} return $x;}"),PhpType::StringLiteral("after".into()));
    assert_eq!(
        returns("<?php function subject() {do {$x='once'; break;} while(true); return $x;}"),
        PhpType::StringLiteral("once".into())
    );
    assert_eq!(
        returns("<?php function subject() {while(false) {return 'dead';} return 1;}"),
        PhpType::IntLiteral(1)
    );
    assert_union_eq!(returns("<?php function subject($value) {switch($value) {case 1: try {break;} finally {$x='after';} default: $x=1;} return $x;}"),PhpType::union([PhpType::IntLiteral(1),PhpType::StringLiteral("after".into())]));
}

#[test]
fn goto_edges_unwind_finally_and_can_be_replaced_by_finally() {
    assert_eq!(returns("<?php function subject() {$x=1; try {goto done;} finally {$x='after';} $x=false; done:return $x;}"),PhpType::StringLiteral("after".into()));
    assert_eq!(returns("<?php function subject() {try {return 1;} finally {goto local; return 2; local:return 'after';}}"),PhpType::StringLiteral("after".into()));
    assert_eq!(returns("<?php class Failure extends \\Exception {} function subject(Failure $e) {try {try {goto done;} finally {throw $e;}} catch(Failure $caught) {return 'caught';} done:return 1;}"),PhpType::StringLiteral("caught".into()));
    assert_eq!(
        returns("<?php function subject() {goto missing; return 1;}"),
        PhpType::Mixed
    );
}

#[test]
fn catch_dispatch_preserves_rethrows_and_does_not_catch_sibling_handler_failures() {
    let prefix = "<?php class First extends \\Exception {} class Second extends \\Exception {} ";
    assert_eq!(returns(&format!("{prefix} function subject(First $one,Second $two) {{try {{throw $one;}} catch(First $e) {{throw $two;}} catch(Second $e) {{return 1;}}}}")),PhpType::Never);
    assert_eq!(returns(&format!("{prefix} function subject(First $one) {{try {{throw $one;}} catch(First $e) {{return 1;}} finally {{$x='after';}}}}")),PhpType::IntLiteral(1));
    assert_eq!(returns(&format!("{prefix} function subject(First $one) {{try {{try {{throw $one;}} finally {{$x='after';}}}} catch(First $e) {{return $x;}}}}")),PhpType::StringLiteral("after".into()));
    assert_eq!(returns("<?php function subject() {try {return 1;} catch(Throwable $e) {return 'unreachable';}}"),PhpType::IntLiteral(1));
}

#[test]
fn repeated_finally_paths_join_expression_and_completion_types() {
    let text="<?php function subject(bool $flag) {try {if($flag) {$x=1; return $x;} else {$x='s'; return $x;}} finally {$seen=$x; /*completion*/ }}";
    assert_union_eq!(
        inferred(text, "$x; /*completion*/"),
        PhpType::union([PhpType::IntLiteral(1), PhpType::StringLiteral("s".into())])
    );
    let vars = variables_at(
        &database(text),
        Path::new("/project/flow.php"),
        TextSize::new(text.find("/*completion*/").unwrap() as u32),
    );
    assert_union_eq!(
        vars.into_iter().find(|(name, _)| name == "seen").unwrap().1,
        PhpType::union([PhpType::IntLiteral(1), PhpType::StringLiteral("s".into())])
    );
}

#[test]
fn abrupt_flow_preserves_compact_extract_and_separates_closure_returns() {
    let text="<?php function subject() {extract(['value'=>1]); $closure=function() {return 'closure';}; try {return compact('value');} finally {$ignored=false;}}";
    assert_eq!(
        returns(text),
        PhpType::Shape(vec![("value".into(), PhpType::IntLiteral(1), false)])
    );
    assert_eq!(returns("<?php function stop():never {throw new \\Exception();} function subject() {try {stop(); return 'dead';} finally {return 1;}}"),PhpType::IntLiteral(1));
}

#[test]
fn legal_entry_and_budget_exhaustion_are_distinguished() {
    assert_eq!(
        returns("<?php function subject() {goto inside; try {inside:return 1;} finally {}}"),
        PhpType::IntLiteral(1)
    );
    let body = (0..MAX_STEPS + 1).map(|_| "$x=1;").collect::<String>();
    assert_eq!(
        returns(&format!("<?php function subject() {{{body}return 1;}}")),
        PhpType::Mixed
    );
}

#[test]
fn implicit_exception_edges_use_evaluation_locals_and_stay_in_their_catch_context() {
    assert_union_eq!(returns("<?php function maybe():void {} function subject() {try {$x=1; maybe(); return 0;} catch(Throwable $e) {return $x;}}"),PhpType::union([PhpType::IntLiteral(0), PhpType::IntLiteral(1)]));
    assert_eq!(returns("<?php function maybe():void {} function subject() {try {try {maybe();} catch(Throwable $e) {} return 1;} catch(Throwable $e) {return 'unreachable';}}"),PhpType::IntLiteral(1));
    assert_eq!(returns("<?php function maybe():void {} function subject() {try {$callback=fn()=>maybe(); return 1;} catch(Throwable $e) {return 'unreachable';}}"),PhpType::IntLiteral(1));
}

#[test]
fn parenthesized_exit_keeps_its_immediate_termination_semantics() {
    assert_eq!(
        returns("<?php function subject() {try {(exit(0));} finally {return 'unreachable';}}"),
        PhpType::Never
    );
}

#[test]
fn legal_try_catch_entries_and_cross_case_gotos_keep_their_unwind_contexts() {
    assert_eq!(returns("<?php function subject() {$x=1; goto inside; try {$x=false; inside:return $x;} finally {$seen=true;}}"),PhpType::IntLiteral(1));
    assert_eq!(returns("<?php function subject() {$x=1; goto handler; try {$x=false;} catch(Throwable $e) {handler:return $x;} finally {$seen=true;}}"),PhpType::IntLiteral(1));
    assert_eq!(returns("<?php function subject() {$x=1; try {goto handler;} catch(Throwable $e) {handler:return $x;} finally {$x='later';}}"),PhpType::IntLiteral(1));
    assert_eq!(returns("<?php function subject() {$x=1; try {goto handler;} catch(Throwable $e) {handler:$x='s';} finally {$x=true;} return $x;}"),PhpType::True);
    assert_union_eq!(returns("<?php function subject($value) {switch($value) {case 1: goto next; case 2:$x='s'; next:return 1; default:return false;}}"),PhpType::union([PhpType::IntLiteral(1),PhpType::False]));
    assert_eq!(returns("<?php function subject() {try {return 1;} finally {goto outside;} outside:return 'illegal';}"),PhpType::Mixed);
    assert_eq!(
        returns(
            "<?php function subject() {goto inside; try {} finally {inside:return 'illegal';}}"
        ),
        PhpType::Mixed
    );
}

#[test]
fn overridden_returns_do_not_leak_and_untyped_terminal_callees_stay_never() {
    let text = "<?php function subject() {try {return 1;} finally {return 'after';}}";
    let db = database(text);
    let root = db
        .parse(Path::new("/project/flow.php"))
        .unwrap()
        .syntax_node();
    let function = root.descendants().find_map(FunctionLike::cast).unwrap();
    let mut analyzer = Analyzer::new(
        &db,
        NameContext::at(&root, function.syntax().text_range().start()),
        None,
    );
    assert_eq!(
        analyzer.function(&function, Env::default()),
        PhpType::StringLiteral("after".into())
    );
    assert_eq!(
        analyzer.out.returns,
        vec![PhpType::StringLiteral("after".into())]
    );
    assert_eq!(
        returns("<?php function spin() {again:goto again;} function subject() {spin(); return 1;}"),
        PhpType::Never
    );
    assert_eq!(
        returns("<?php function nothing() {} function subject() {return nothing();}"),
        PhpType::Null
    );
}

#[test]
fn catch_entry_does_not_bind_an_exception_and_can_jump_back_into_try() {
    assert_eq!(returns("<?php function subject() {$e=1; goto handler; try {} catch(Throwable $e) {handler:return $e;}}"),PhpType::IntLiteral(1));
    assert_eq!(returns("<?php function subject() {$x=1; goto handler; try {again:return $x;} catch(Throwable $e) {handler:$x='s'; goto again;} finally {$seen=true;}}"),PhpType::StringLiteral("s".into()));
}

#[test]
fn statement_reachability_is_separate_from_dead_code_completion_types() {
    let source = "<?php function subject(){foreach([1] as $live){}return;{foreach(42 as $dead){}}}";
    let db = database(source);
    let path = Path::new("/project/flow.php");
    let root = db.parse(path).unwrap().syntax_node();
    let unit = crate::php::query::unit_at(
        &db,
        path,
        &root,
        TextSize::new(source.find("foreach").unwrap() as u32),
    );
    let loops = root
        .descendants()
        .filter(|node| kind(node) == Some(N::ForeachStmt))
        .collect::<Vec<_>>();
    assert_eq!(unit.types.statement_is_reachable(&loops[0]), Some(true));
    assert_eq!(unit.types.statement_is_reachable(&loops[1]), Some(false));
    let literal = loops[1].children().find_map(ast::Expr::cast).unwrap();
    assert_eq!(
        unit.types.type_of(literal.syntax()),
        Some(&PhpType::IntLiteral(42))
    );
}
