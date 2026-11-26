use super::*;
use crate::php::db::{MemorySource, PhpSource};
use std::{path::PathBuf, sync::Arc};
struct Source {
    memory: MemorySource,
    origins: Vec<(PathBuf, SymbolScope)>,
}
impl PhpSource for Source {
    fn read(&self, p: &Path) -> Option<Arc<str>> {
        self.memory.read(p)
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.class_files(fqn)
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.function_files(fqn)
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.constant_files(fqn)
    }
    fn origin(&self, p: &Path) -> Option<SymbolScope> {
        self.origins
            .iter()
            .find(|(path, _)| path == p)
            .map(|(_, scope)| *scope)
    }
}
fn fixture(code: &str, path: &str, scope: SymbolScope) -> PhpDb {
    let source = Source {
        memory: MemorySource::new(),
        origins: vec![(PathBuf::from(path), scope)],
    };
    source.memory.insert(path, code);
    PhpDb::new(Arc::new(source))
}
fn function(db: &PhpDb, name: &str) -> Deprecation {
    declaration(db, &db.function(name).unwrap().location).unwrap()
}
#[test]
fn rustphp_alias_positional_named_and_source_since_contract() {
    let code = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Lib;use @STUBNS@\Deprecated as Old;
 #[Old('Use modern', '\\Lib\\modern(%parametersList%)','99.4')]function old($x){}
 #[\@STUBNS@\Deprecated(since:'100.0',reason:'named reason',replacement:'\\Lib\\modern(%parametersList%)')]function named($x){}
 function modern($x){}"#,
    );
    let db = fixture(code, "/project/vendor/acme/api.php", SymbolScope::Library);
    let old = function(&db, "Lib\\old");
    assert!(old.active_at((8, 0)));
    assert_eq!(old.reason.as_deref(), Some("Use modern"));
    assert_eq!(
        old.replacement.as_deref(),
        Some("\\Lib\\modern(%parametersList%)")
    );
    assert!(!old.message("old").contains("99.4"));
    assert_eq!(
        function(&db, "Lib\\named").reason.as_deref(),
        Some("named reason")
    );
}
#[test]
fn exact_index_provenance_not_path_names_or_class_name_controls_stub_since() {
    let code = &rustphp_index::php::stubs::expand_stub_names(
        "<?php #[\\@STUBNS@\\Deprecated(reason:'old',since:'8.4')]function legacy(){}",
    );
    let project = fixture(
        code,
        "/project/php-runtime-stubs/pretend.php",
        SymbolScope::Project,
    );
    assert!(function(&project, "legacy").active_at((8, 0)));
    let runtime = fixture(code, "/runtime/core/native.php", SymbolScope::Runtime);
    assert!(!function(&runtime, "legacy").active_at((8, 3)));
    assert!(function(&runtime, "legacy").active_at((8, 4)));
    let source = Source {
        memory: MemorySource::new(),
        origins: vec![
            (PathBuf::from("/one.php"), SymbolScope::Runtime),
            (PathBuf::from("/two.php"), SymbolScope::Project),
        ],
    };
    source.memory.insert("/one.php", code);
    source.memory.insert("/two.php", code);
    let db = PhpDb::new(Arc::new(source));
    let root = db.parse(Path::new("/two.php")).unwrap().syntax_node();
    let node = root
        .descendants()
        .find(|n| n.kind() == N::FunctionDecl)
        .unwrap();
    let location = Location {
        path: PathBuf::from("/two.php"),
        range: node.text_range(),
    };
    assert!(declaration(&db, &location).unwrap().active_at((7, 4)));
}
#[test]
fn native_since_is_descriptive_and_native_target_version_is_respected() {
    let db=fixture("<?php #[\\Deprecated(message:'Use safe',since:'9999-future')]function old(){} #[\\Deprecated]trait OldTrait{}","/project/native.php",SymbolScope::Project);
    let old = function(&db, "old");
    assert!(!old.active_at((8, 3)));
    assert!(old.active_at((8, 4)));
    assert!(old.replacement.is_none());
    assert_eq!(old.since.as_deref(), Some("9999-future"));
    let tr = declaration(&db, &db.class("OldTrait").unwrap().location).unwrap();
    assert!(!tr.active_at((8, 4)));
    assert!(tr.active_at((8, 5)));
}
#[test]
fn unrelated_short_names_and_dynamic_replacement_are_not_evaluated() {
    let db=fixture(&rustphp_index::php::stubs::expand_stub_names("<?php namespace App;class Deprecated{} #[Deprecated(reason:'fake')]function current(){} #[\\@STUBNS@\\Deprecated(replacement: replacement(),reason:'old')]function old(){}"),"/project/app.php",SymbolScope::Project);
    assert!(declaration(&db, &db.function("App\\current").unwrap().location).is_none());
    let old = function(&db, "App\\old");
    assert!(old.active_at((8, 4)));
    assert!(old.replacement.is_none());
}
fn replacement(declarations: &str, caller: &str) -> Option<ReplacementEdit> {
    let source = MemorySource::new();
    source.insert("/project/api.php", declarations);
    source.insert("/project/caller.php", caller);
    let db = PhpDb::new(Arc::new(source));
    let path = Path::new("/project/caller.php");
    let parse = db.parse(path).unwrap();
    let root = parse.syntax_node();
    let call = root.descendants().find(|n| {
        matches!(
            n.kind().node(),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
        )
    })?;
    let unit = query::unit_at(&db, path, &root, call.text_range().start());
    let callee = crate::php::signature::callee_of(&db, &unit, &call)?;
    let meta = declaration(&db, &callee.location?)?;
    replacement_edit(&db, path, &call, &meta, (8, 4))
}
#[test]
fn whole_argument_forwarding_preserves_effect_order_and_source_namespace_binding() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Api;function modern($a,$b){} #[\@STUBNS@\Deprecated(replacement:'modern(%parametersList%)')]function old($a,$b){}"#,
    );
    let edit = replacement(
        api,
        "<?php namespace App;use function Api\\old as alias;alias(first(),second());",
    )
    .unwrap();
    assert_eq!(edit.replacement, "\\Api\\modern(first(),second())");
}
#[test]
fn safe_indexed_literal_permutation_supports_documented_wrapping_template() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function wrap($x){} #[\@STUBNS@\Deprecated(replacement:'wrap(%name%(%parameter1%, %parameter0%))')]function old($a,$b){}"#,
    );
    assert_eq!(
        replacement(api, "<?php old(1,2);").unwrap().replacement,
        "\\wrap(old(2, 1))"
    );
    assert!(replacement(api, "<?php old(first(),second());").is_none());
}
#[test]
fn duplicate_dropped_effects_arbitrary_eval_and_unknown_callee_are_refused() {
    for template in [
        "modern(%parameter0%,%parameter0%)",
        "modern(%parameter1%)",
        "eval(%parameter0%)",
        "missing(%parametersList%)",
        "modern(%parametersList%);evil()",
    ] {
        let api=rustphp_index::php::stubs::expand_stub_names(&format!("<?php function modern($a,$b){{}} #[\\@STUBNS@\\Deprecated(replacement:'{template}')]function old($a,$b){{}}"));
        assert!(
            replacement(&api, "<?php old(first(),second());").is_none(),
            "{template}"
        );
    }
}
#[test]
fn reference_modes_and_named_arguments_must_match_native_target_contract() {
    let good = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern(&$value){} #[\@STUBNS@\Deprecated(replacement:'modern(%parametersList%)')]function old(&$value){}"#,
    );
    assert!(replacement(good, "<?php old($value);").is_some());
    assert!(replacement(good, "<?php old(value:$value);").is_some());
    let mismatch = good.replace("modern(&$value)", "modern($value)");
    assert!(replacement(&mismatch, "<?php old($value);").is_none());
    let renamed = good.replace("modern(&$value)", "modern(&$different)");
    assert!(replacement(&renamed, "<?php old(value:$value);").is_none());
}
#[test]
fn instance_receiver_is_once_only_and_nullsafe_short_circuit_is_preserved() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php class Service {#[\@STUBNS@\Deprecated(replacement:'%class%->modern(%parametersList%)')]public function old($value){} public function modern($value){} }"#,
    );
    assert!(replacement(api, "<?php (new Service())->old(effect());").is_some());
    assert!(replacement(
        api,
        "<?php function f(?Service $service){$service?->old(effect());}"
    )
    .is_none());
    let safe = api.replace("%class%->modern", "%class%?->modern");
    assert!(replacement(
        &safe,
        "<?php function f(?Service $service){$service?->old(effect());}"
    )
    .is_some());
}
#[test]
fn metadata_and_documentation_read_current_overlays() {
    let db = fixture(
        &rustphp_index::php::stubs::expand_stub_names(
            "<?php #[\\@STUBNS@\\Deprecated(reason:'old reason')]function old(){}old();",
        ),
        "/project/app.php",
        SymbolScope::Project,
    );
    let location = db.function("old").unwrap().location.clone();
    assert_eq!(
        declaration(&db, &location).unwrap().reason.as_deref(),
        Some("old reason")
    );
    db.set_overlay(
        PathBuf::from("/project/app.php"),
        &rustphp_index::php::stubs::expand_stub_names(
            "<?php #[\\@STUBNS@\\Deprecated(reason:'new reason')]function old(){}old();",
        ),
    );
    assert_eq!(function(&db, "old").reason.as_deref(), Some("new reason"));
    let text = db.text(Path::new("/project/app.php")).unwrap();
    let offset = TextSize::new(text.rfind("old();").unwrap() as u32);
    assert!(
        crate::php::docs::documentation(&db, Path::new("/project/app.php"), offset)
            .unwrap()
            .contents
            .contains("new reason")
    );
}

#[test]
fn receiver_adapters_preserve_evaluation_and_interpolated_or_composed_values_are_not_reordered() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function adapter(Service $receiver,$value){}class Service {#[\@STUBNS@\Deprecated(replacement:'adapter(%class%,%parametersList%)')]public function old($value){}}"#,
    );
    assert_eq!(
        replacement(api, "<?php (new Service())->old(effect());")
            .unwrap()
            .replacement,
        "\\adapter((new Service()),effect())"
    );
    let swap = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern($a,$b){}#[\@STUBNS@\Deprecated(replacement:'modern(%parameter1%,%parameter0%)')]function old($a,$b){}"#,
    );
    assert!(replacement(swap, "<?php old('a'.effect().'b',1);").is_none());
}

#[test]
fn static_method_templates_and_method_name_placeholders_resolve_native_signatures() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php class Service {#[\@STUBNS@\Deprecated(replacement:'%class%::modern(%parametersList%)')]public static function old($value){}public static function modern($value){}}"#,
    );
    assert_eq!(
        replacement(api, "<?php Service::old(effect());")
            .unwrap()
            .replacement,
        "Service::modern(effect())"
    );
}
#[test]
fn unsupported_named_templates_reference_return_changes_and_spreads_refuse_fixes() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern($a,$b){} #[\@STUBNS@\Deprecated(replacement:'modern(a:%parameter0%,a:%parameter1%)')]function old($a,$b){}"#,
    );
    assert!(replacement(api, "<?php old(1,2);").is_none());
    let refs = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern($value){} #[\@STUBNS@\Deprecated(replacement:'modern(%parametersList%)')]function &old($value){return $value;}"#,
    );
    assert!(replacement(refs, "<?php $ref =& old($value);").is_none());
    let spread = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern(...$values){}#[\@STUBNS@\Deprecated(replacement:'modern(%parametersList%)')]function old(...$values){}"#,
    );
    assert!(replacement(spread, "<?php old(...$values);").is_none());
}

#[test]
fn official_receiver_negation_template_preserves_operand_precedence_and_once_only_effects() {
    let api = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php class Definition {#[\@STUBNS@\Deprecated(reason:'use setPublic',replacement:'%class%->setPublic(!%parameter0%)')]public function setPrivate($private){}public function setPublic($public){}}"#,
    );
    let source = "<?php (new Definition())->setPrivate(first() || second());";
    assert_eq!(
        replacement(api, source).unwrap().replacement,
        "(new Definition())->setPublic(!(first() || second()))"
    );
}
