use super::*;
use rustphp_semantic::php::MemorySource;
const POSSIBLY: &str = "PhpPossiblyUndefinedVariableInspection";
fn diagnostics(source: &str) -> Vec<(String, String, String)> {
    let files = MemorySource::new();
    let path = Path::new("/project/variables.php");
    files.insert(path, source);
    let db = PhpDb::new(Arc::new(files));
    inspect_with(&db, path, &Options::default())
        .into_iter()
        .filter(|problem| {
            matches!(
                problem.diagnostic.code.as_str(),
                UNDEFINED_VARIABLE | POSSIBLY
            )
        })
        .map(|problem| {
            let range = problem.diagnostic.range;
            (
                problem.diagnostic.code.to_string(),
                problem.diagnostic.message,
                source[u32::from(range.start()) as usize..u32::from(range.end()) as usize]
                    .to_string(),
            )
        })
        .collect()
}
#[test]
fn source_order_and_cfg_definedness_reach_real_inspection_entrypoint() {
    for (body, code) in [
        ("echo $x;$x=1;", Some(UNDEFINED_VARIABLE)),
        ("if($flag){$x=1;}echo $x;", Some(POSSIBLY)),
        ("if($flag){$x=1;}else{$x=2;}echo $x;", None),
        ("$x=unknown();echo $x;", None),
        ("$x=1;unset($x);echo $x;", Some(UNDEFINED_VARIABLE)),
        ("$flag&&($x=1);echo $x;", Some(POSSIBLY)),
        ("$x??=1;echo $x;", None),
        ("while($flag){$x=1;}echo $x;", Some(POSSIBLY)),
        ("do{$x=1;}while($flag);echo $x;", None),
        (
            "try{mayThrow();$x=1;}catch(Throwable $e){}echo $x;",
            Some(POSSIBLY),
        ),
        ("try{mayThrow();}finally{$x=1;}echo $x;", None),
        (
            "try{$x=1;}finally{unset($x);}echo $x;",
            Some(UNDEFINED_VARIABLE),
        ),
        ("goto end;$x=1;end:echo $x;", Some(UNDEFINED_VARIABLE)),
        ("if(!isset($x)){$x=1;}echo $x;", None),
        ("if(empty($x)){return;}echo $x;", None),
    ] {
        let result = diagnostics(&format!("<?php function subject($flag){{{body}}}"));
        let actual = result
            .iter()
            .filter(|(_, message, _)| message.contains("'$x'"))
            .map(|(code, _, _)| code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            code.into_iter().collect::<Vec<_>>(),
            "{body}: {result:?}"
        );
    }
}
#[test]
fn finite_indirection_keeps_other_reads_visible_and_reports_selected_names() {
    let result=diagnostics("<?php function subject(){ $name='written';$$name=1;echo $written;echo $missing;$later=1;echo $later;}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$missing'"));
    let result = diagnostics("<?php function subject(){ $name='missing';echo $$name; }");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$missing'"));
    assert_eq!(result[0].2, "$$name");
    let result =
        diagnostics("<?php function subject($flag){$name=$flag?'x':'y';$$name=1;echo $x;echo $y;}");
    assert_eq!(
        result
            .iter()
            .filter(|(code, _, _)| code == POSSIBLY)
            .count(),
        2,
        "{result:?}"
    );
    assert!(
        diagnostics("<?php function subject(){ $name='x';if(isset($$name)){echo $x;} }").is_empty()
    );
    let result =
        diagnostics("<?php function subject($unknown){echo $before;$$unknown=1;echo $after;}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$before'"));
}
#[test]
fn native_reference_contracts_captures_and_scopes_do_not_hide_plain_reads() {
    assert!(
        diagnostics("<?php function ref(&$p){} function subject(){ref($x);echo $x;}").is_empty()
    );
    let result = diagnostics("<?php function value($p){} function subject(){value($x);echo $x;}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$x'"));
    assert!(
        diagnostics("<?php function subject(){$f=function()use(&$x){echo $x;};echo $x;}")
            .is_empty()
    );
    let result = diagnostics("<?php function subject(){$f=function()use($x){echo $x;};}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$x'"));
    let result = diagnostics("<?php function first(){$x=1;}function second(){echo $x;}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(diagnostics(
        "<?php function subject(){global $g;static $s;echo $g;echo $s;echo $_GET;}"
    )
    .is_empty());
}
#[test]
fn exact_symbol_builtins_use_pre_call_binding_facts_without_whole_scope_suppression() {
    let result=diagnostics("<?php function subject(){compact('later');$later=1;extract(['x'=>1]);echo $x;echo $missing;}");
    assert_eq!(result.len(), 2, "{result:?}");
    assert!(result.iter().any(|(_, m, _)| m.contains("'$later'")));
    assert!(result.iter().any(|(_, m, _)| m.contains("'$missing'")));
    let result =
        diagnostics("<?php function subject($input){echo $before;extract($input);echo $after;}");
    assert_eq!(result.len(), 1, "{result:?}");
    assert!(result[0].1.contains("'$before'"));
}
#[test]
fn overlays_replace_definedness_without_reusing_old_unit_facts() {
    let path = Path::new("/project/overlay.php");
    let files = MemorySource::new();
    files.insert(path, "<?php function subject(){$x=1;echo $x;}");
    let db = PhpDb::new(Arc::new(files));
    assert!(!inspect_with(&db, path, &Options::default())
        .iter()
        .any(|p| p.diagnostic.code == UNDEFINED_VARIABLE));
    db.set_overlay(
        path.to_path_buf(),
        "<?php function subject(){echo $x;$x=1;}",
    );
    assert!(inspect_with(&db, path, &Options::default())
        .iter()
        .any(|p| p.diagnostic.code == UNDEFINED_VARIABLE));
}
