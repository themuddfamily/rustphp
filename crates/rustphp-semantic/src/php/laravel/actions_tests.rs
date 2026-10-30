//! Live native context/completion/navigation fixtures; execution deferred.
use super::*;
use crate::php::MemorySource;
const CONTROLLERS: &str = r#"<?php namespace App;
trait Exports {public function export(){} }
class Base {public function inherited(){} protected function hidden(){} }
class Users extends Base {use Exports {export as download;} public function show(){} public function __invoke(){} public static function staticAction(){} private function secret(){} public function __construct(){} }
class Other {public function unrelated(){} }
trait A {public function clash(){} } trait B {public function clash(){} }
class Ambiguous {use A,B;} class Chosen {use A,B {A::clash insteadof B; B::clash as alternate;} }
"#;
fn database(marked: &str) -> (PhpDb, TextSize) {
    let offset = TextSize::new(marked.find('¦').unwrap() as u32);
    let source = marked.replacen('¦', "", 1);
    let files = MemorySource::new();
    files.insert("/p/controllers.php", CONTROLLERS);
    files.insert("/p/use.php", &source);
    (PhpDb::new(Arc::new(files)), offset)
}
fn project(db: &PhpDb) -> ActionProject<'_> {
    ActionProject {
        db,
        routes: &[],
        facade_aliases: empty_aliases(),
        source_paths: &[],
        cancellation: None,
    }
}
fn empty_aliases() -> &'static BTreeMap<String, String> {
    static ALIASES: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    ALIASES.get_or_init(BTreeMap::new)
}
fn targets(marked: &str) -> Vec<ActionTarget> {
    let (db, at) = database(marked);
    let p = project(&db);
    let context = p.context(Path::new("/p/use.php"), at).unwrap();
    p.complete(&context)
}
fn names(marked: &str) -> Vec<String> {
    targets(marked).into_iter().map(|t| t.name).collect()
}
#[test]
fn method_tuple_completion_uses_physical_public_inherited_trait_and_invoke_methods() {
    let names = names("<?php use App\\Users as U;action([U::class,'¦']);");
    for method in [
        "show",
        "inherited",
        "export",
        "download",
        "__invoke",
        "staticAction",
    ] {
        assert!(names.contains(&method.into()), "{method}: {names:?}");
    }
    for hidden in ["secret", "hidden", "__construct", "unrelated"] {
        assert!(!names.contains(&hidden.into()));
    }
}
#[test]
fn method_navigation_resolves_inherited_and_aliased_backing_declarations() {
    for (written, declared) in [
        ("inherited", "inherited"),
        ("download", "export"),
        ("SHOW", "show"),
    ] {
        let (db, at) = database(&format!(
            "<?php use App\\Users;action([Users::class,'{written}¦']);"
        ));
        let p = project(&db);
        let ctx = p.context(Path::new("/p/use.php"), at).unwrap();
        let location = p.resolve(&ctx).unwrap();
        assert_eq!(location.path, PathBuf::from("/p/controllers.php"));
        assert_eq!(
            db.text(&location.path).unwrap()[location.range].trim(),
            declared
        );
    }
}
#[test]
fn class_strings_keep_runtime_fqn_semantics_instead_of_use_aliases() {
    assert!(
        names("<?php namespace Elsewhere;use App\\Users as U;action(['App\\\\Users','sh¦']);")
            .contains(&"show".into())
    );
    let (db, at) = database("<?php namespace Elsewhere;use App\\Users as U;action(['U','sh¦']);");
    assert!(project(&db).context(Path::new("/p/use.php"), at).is_none());
}
#[test]
fn class_slot_completion_is_filtered_by_real_method_and_escapes_inserted_names() {
    let result = targets("<?php action(['App¦','show']);");
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].name, "App\\Users");
    assert_eq!(result[0].insert, "App\\\\Users");
}
#[test]
fn namespaces_function_import_aliases_and_named_argument_positions_are_respected() {
    assert!(names("<?php namespace P;use function action as link;use App\\Users;link(parameters:[],name:[Users::class,'sh¦']);").contains(&"show".into()));
    for source in [
        "<?php action(parameters:[App\\Users::class,'sh¦']);",
        "<?php action(action:[App\\Users::class,'sh¦']);",
        "<?php action([], [App\\Users::class,'sh¦']);",
        "<?php action(...[App\\Users::class,'sh¦']);",
    ] {
        let (db, at) = database(source);
        assert!(
            project(&db).context(Path::new("/p/use.php"), at).is_none(),
            "{source}"
        );
    }
}
#[test]
fn facade_and_redirect_helpers_use_their_distinct_named_parameters() {
    for source in ["<?php use Illuminate\\Support\\Facades\\URL as Link;Link::action(parameters:[],action:[App\\Users::class,'sh¦']);","<?php redirect()->action(status:302,action:[App\\Users::class,'sh¦']);","<?php url()->action([App\\Users::class,'sh¦']);"]{assert!(names(source).contains(&"show".into()),"{source}");}
}
#[test]
fn lookalikes_and_shadowed_helper_functions_do_not_acquire_laravel_context() {
    for source in [
        "<?php namespace Local;function action($name){} action([\\App\\Users::class,'sh¦']);",
        "<?php function action($name){} action([App\\Users::class,'sh¦']);",
        "<?php class URL{static function action($a){}} URL::action([App\\Users::class,'sh¦']);",
        "<?php class X{function action($a){}} $x=new X;$x->action([App\\Users::class,'sh¦']);",
        "<?php use function Vendor\\action as link;link([App\\Users::class,'sh¦']);",
    ] {
        let (db, at) = database(source);
        assert!(
            project(&db).context(Path::new("/p/use.php"), at).is_none(),
            "{source}"
        );
    }
}
#[test]
fn configured_global_facade_aliases_are_used_but_project_classes_win() {
    let (db, at) = database("<?php URL::action([App\\Users::class,'sh¦']);");
    let aliases = BTreeMap::from([("URL".into(), "Illuminate\\Support\\Facades\\URL".into())]);
    let p = ActionProject {
        facade_aliases: &aliases,
        ..project(&db)
    };
    assert!(p
        .complete(&p.context(Path::new("/p/use.php"), at).unwrap())
        .iter()
        .any(|t| t.name == "show"));
    db.set_overlay(
        "/p/shadow.php",
        "<?php class URL{static function action($a){}}",
    );
    assert!(p.context(Path::new("/p/use.php"), at).is_none());
}
#[test]
fn dynamic_classes_methods_concatenation_and_duplicate_tuple_keys_stay_unknown() {
    for source in [
        "<?php action([$controller,'sh¦']);",
        "<?php action([App\\Users::class,$method.'sh¦']);",
        "<?php action([0=>App\\Users::class,'0'=>'sh¦']);",
        "<?php action([App\\Users::class,'sh¦','extra']);",
        "<?php action(['App¦',$method]);",
    ] {
        let (db, at) = database(source);
        assert!(
            project(&db).context(Path::new("/p/use.php"), at).is_none(),
            "{source}"
        );
    }
}
#[test]
fn keyed_tuple_values_follow_insertion_order_and_numeric_key_coercion() {
    for source in [
        "<?php action([1=>App\\Users::class,0=>'sh¦']);",
        "<?php action(['0'=>App\\Users::class,'sh¦']);",
        "<?php action(['controller'=>App\\Users::class,'method'=>'sh¦']);",
    ] {
        assert!(names(source).contains(&"show".into()), "{source}");
    }
}
#[test]
fn direct_and_nested_trait_conflicts_have_no_arbitrary_navigation_target() {
    assert!(names("<?php action([App\\Ambiguous::class,'cl¦']);").is_empty());
    assert!(names("<?php action([App\\Chosen::class,'al¦']);").contains(&"alternate".into()));
    let (db, at) = database("<?php action([App\\NestedBad::class,'cl¦']);");
    db.set_overlay(
        "/p/nested.php",
        "<?php namespace App;trait Nested{use A,B;}class NestedBad{use Exports,Nested;}",
    );
    let p = project(&db);
    assert!(p
        .complete(&p.context(Path::new("/p/use.php"), at).unwrap())
        .is_empty());
}
#[test]
fn editor_overlays_invalidate_context_and_refresh_physical_method_queries() {
    let (db, at) = database("<?php action([App\\Users::class,'sh¦']);");
    let p = project(&db);
    let old = p.context(Path::new("/p/use.php"), at).unwrap();
    assert!(p.complete(&old).iter().any(|m| m.name == "show"));
    db.set_overlay(
        "/p/controllers.php",
        "<?php namespace App;class Users{public function shifted(){}}",
    );
    assert!(p.complete(&old).iter().any(|m| m.name == "shifted"));
    assert!(p.complete(&old).iter().all(|m| m.name != "show"));
    db.set_overlay("/p/use.php", "<?php unrelated();");
    assert!(p.complete(&old).is_empty());
    assert!(p.resolve(&old).is_none());
}
#[test]
fn unclosed_eof_method_string_has_private_recovery_and_keeps_original_text() {
    let (db, at) = database("<?php action([App\\Users::class,'sh¦");
    let before = db.text(Path::new("/p/use.php")).unwrap();
    let p = project(&db);
    let ctx = p.context(Path::new("/p/use.php"), at).unwrap();
    assert!(p.complete(&ctx).iter().any(|m| m.name == "show"));
    assert_eq!(db.text(Path::new("/p/use.php")).unwrap(), before);
}
#[test]
fn mid_string_completion_preserves_the_existing_tail() {
    let result = targets("<?php action([App\\Users::class,'sh¦ow']);");
    let show = result.iter().find(|m| m.name == "show").unwrap();
    assert_eq!(show.insert, "sh");
}
#[test]
fn duplicate_class_declarations_withhold_binding() {
    let (db, at) = database("<?php action([App\\Users::class,'sh¦']);");
    db.set_overlay(
        "/p/duplicate.php",
        "<?php namespace App;class Users{function show(){}}",
    );
    // Index-backed duplicate declarations are not resolved to an arbitrary winner.
    let source = MemorySource::new();
    source.insert("/p/controllers.php", CONTROLLERS);
    source.insert(
        "/p/duplicate.php",
        "<?php namespace App;class Users{function show(){}}",
    );
    source.insert("/p/use.php", &db.text(Path::new("/p/use.php")).unwrap());
    let db = PhpDb::new(Arc::new(source));
    assert!(project(&db).context(Path::new("/p/use.php"), at).is_none());
}
#[test]
fn cancellation_returns_no_stale_proposals() {
    let (db, at) = database("<?php action([App\\Users::class,'sh¦']);");
    let token = CancellationToken::new();
    token.cancel();
    let p = ActionProject {
        cancellation: Some(&token),
        ..project(&db)
    };
    assert!(p.context(Path::new("/p/use.php"), at).is_none());
}
#[test]
fn current_route_evidence_prioritizes_real_registered_methods_without_changing_binding() {
    let (db, at) = database("<?php action([App\\Users::class,'¦']);");
    let routes = super::super::routes::parse_routes(
        Path::new("/p/routes/web.php"),
        "<?php Route::get('/users',[App\\Users::class,'show']);",
    );
    let p = ActionProject {
        routes: &routes,
        ..project(&db)
    };
    let ctx = p.context(Path::new("/p/use.php"), at).unwrap();
    let items = p.complete(&ctx);
    assert_eq!(items[0].name, "show");
    assert!(items[0].registered);
    assert!(items[0].detail.contains("/users"));
}
#[test]
fn overlay_route_walker_preserves_included_group_context_and_new_unsaved_files() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    std::fs::create_dir_all(r.join("routes")).unwrap();
    std::fs::write(
        r.join("routes/web.php"),
        "<?php Route::prefix('old')->group(function(){require __DIR__.'/extra.php';});",
    )
    .unwrap();
    std::fs::write(
        r.join("routes/extra.php"),
        "<?php Route::get('/disk',[App\\Users::class,'show']);",
    )
    .unwrap();
    let overlays = BTreeMap::from([
        (
            r.join("routes/web.php"),
            Arc::<str>::from(
                "<?php Route::prefix('new')->group(function(){require __DIR__.'/extra.php';});",
            ),
        ),
        (
            r.join("routes/extra.php"),
            Arc::<str>::from("<?php Route::get('/overlay',[App\\Users::class,'inherited']);"),
        ),
        (
            r.join("routes/unsaved.php"),
            Arc::<str>::from("<?php Route::get('/brand-new',[App\\Users::class,'show']);"),
        ),
    ]);
    let routes = super::super::routes::project_routes_with_sources(r, &overlays);
    assert!(routes
        .iter()
        .any(|route| route.uri == "new/overlay"
            && route.controller.as_ref().unwrap().1 == "inherited"));
    assert!(routes.iter().any(|route| route.uri == "brand-new"));
    assert!(routes
        .iter()
        .all(|route| !route.uri.contains("disk") && !route.uri.contains("old")));
    assert!(!r.join("routes/unsaved.php").exists());
}

#[test]
fn typed_url_generator_properties_are_proven_but_overrides_and_union_receivers_are_not() {
    let source="<?php namespace Illuminate\\Routing;class UrlGenerator{public function action($action,$parameters=[],$absolute=true){}}";
    let(db,at)=database("<?php class Owner{public \\Illuminate\\Routing\\UrlGenerator $url;function f(){$this->url->action([App\\Users::class,'sh¦']);}}");
    db.set_overlay("/p/framework.php", source);
    let p = project(&db);
    assert!(p
        .complete(&p.context(Path::new("/p/use.php"), at).unwrap())
        .iter()
        .any(|m| m.name == "show"));
    let(db,at)=database("<?php class Custom extends \\Illuminate\\Routing\\UrlGenerator{public function action($action){}}function f(Custom $u){$u->action([App\\Users::class,'sh¦']);}");
    db.set_overlay("/p/framework.php", source);
    assert!(project(&db).context(Path::new("/p/use.php"), at).is_none());
}
#[test]
fn late_static_class_names_are_only_resolved_for_final_enclosing_classes() {
    let(db,at)=database("<?php final class FinalController{function show(){}function url(){return action([static::class,'sh¦']);}}");
    assert!(project(&db).context(Path::new("/p/use.php"), at).is_some());
    let(db,at)=database("<?php class OpenController{function show(){}function url(){return action([static::class,'sh¦']);}}");
    assert!(project(&db).context(Path::new("/p/use.php"), at).is_none());
}
