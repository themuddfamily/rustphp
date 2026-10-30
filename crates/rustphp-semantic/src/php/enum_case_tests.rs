use crate::php::{
    completion,
    names::NameContext,
    query::type_at,
    types::{self, DependentContext},
    MemberKind, MemorySource, PhpDb, PhpType as P,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const LIB: &str = r#"<?php namespace Fixture;
interface Marker{}
enum State:string implements Marker {case Open='open';case Closed='closed';public const Alias=self::Open;public function label():string{return $this->name;}}
enum Mode{case A;case B;}
enum Other:string{case Open='open';}
enum EmptyEnum{}
/** @return State::Open */ function documented(){return State::Open;}
/**
 * @template T
 * @param T $state
 * @return (T is State::Open ? 'yes' : 'no')
 */ function classify($state){return $state===State::Open?'yes':'no';}
/** @return value-of<State> */ function values(){return State::Open->value;}
/** @return value-of<State::Open> */ function oneValue(){return State::Open->value;}
/** @return value-of<State::*> */ function selectedValues(){return State::Open->value;}
"#;
fn database(code: &str) -> (Arc<MemorySource>, PhpDb) {
    let source = Arc::new(MemorySource::new());
    source.insert("/p/lib.php", LIB);
    source.insert("/p/main.php", code);
    let db = PhpDb::new(source.clone());
    (source, db)
}
fn inferred(db: &PhpDb, code: &str, needle: &str) -> P {
    type_at(
        db,
        Path::new("/p/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn case(name: &str) -> P {
    P::enum_case("Fixture\\State", name)
}
fn parse(text: &str) -> P {
    types::parse_doc_type_str(text, &NameContext::default()).unwrap()
}
#[test]
fn model_static_expressions_aliases_and_pure_cases_retain_identity() {
    let code="<?php namespace Fixture;$a=State::Open;$a;$b=State::Alias;$b;$c=Mode::A;$c;$same=(State::Open===State::Alias);$same;$other=(State::Open===Other::Open);$other;$scalar=(State::Open==='open');$scalar;";
    let (_, db) = database(code);
    assert_eq!(
        db.class("Fixture\\State")
            .unwrap()
            .constant("Open")
            .unwrap()
            .ty,
        case("Open")
    );
    assert_eq!(inferred(&db, code, "$a;"), case("Open"));
    assert_eq!(inferred(&db, code, "$b;"), case("Open"));
    assert_eq!(
        inferred(&db, code, "$c;"),
        P::enum_case("Fixture\\Mode", "A")
    );
    assert_eq!(inferred(&db, code, "$same;"), P::True);
    assert_eq!(inferred(&db, code, "$other;"), P::False);
    assert_eq!(inferred(&db, code, "$scalar;"), P::False);
}
#[test]
fn native_projection_members_properties_and_unions_keep_correct_family() {
    let code="<?php namespace Fixture;$a=State::Open->name;$a;$b=State::Open->value;$b;$c=Mode::A->name;$c;$d=State::Open->label();$d;";
    let (_, db) = database(code);
    assert_eq!(inferred(&db, code, "$a;"), P::string_literal("Open".into()));
    assert_eq!(inferred(&db, code, "$b;"), P::string_literal("open".into()));
    assert_eq!(inferred(&db, code, "$c;"), P::string_literal("A".into()));
    assert_eq!(inferred(&db, code, "$d;"), P::String);
    assert_eq!(case("Open").base_type(), P::named("Fixture\\State"));
    assert_eq!(
        P::union([case("Open"), case("Closed")]).class_names(),
        ["Fixture\\State"]
    );
    assert_eq!(
        P::union([case("Open"), P::named("Fixture\\State")]),
        P::named("Fixture\\State")
    );
    assert!(db
        .member(&case("Open"), MemberKind::Method, "label")
        .is_some());
    assert!(completion::assignable(
        &db,
        &case("Open"),
        &P::named("Fixture\\Marker")
    ));
    assert!(!completion::assignable(&db, &case("Closed"), &case("Open")));
}
#[test]
fn phpdoc_case_conditional_templates_and_value_of_evaluate_live() {
    let code="<?php namespace Fixture;$a=documented();$a;$b=classify(State::Open);$b;$c=classify(State::Closed);$c;$d=values();$d;$e=oneValue();$e;$f=selectedValues();$f;function unknown(State $state){$uncertain=classify($state);$uncertain;}";
    let (_, db) = database(code);
    assert_eq!(inferred(&db, code, "$a;"), case("Open"));
    assert_eq!(inferred(&db, code, "$b;"), P::string_literal("yes".into()));
    assert_eq!(inferred(&db, code, "$c;"), P::string_literal("no".into()));
    let values = P::union([
        P::string_literal("open".into()),
        P::string_literal("closed".into()),
    ]);
    assert_eq!(inferred(&db, code, "$d;"), values);
    assert_eq!(inferred(&db, code, "$e;"), P::string_literal("open".into()));
    assert_eq!(inferred(&db, code, "$f;"), values);
    assert_eq!(
        inferred(&db, code, "$uncertain;"),
        P::union([
            P::string_literal("yes".into()),
            P::string_literal("no".into())
        ])
    );
}
#[test]
fn equality_guards_early_exit_and_match_narrow_to_remaining_cases() {
    let code="<?php namespace Fixture;function guard(State $state){if($state===State::Open){$state;}else{$remaining=$state;$remaining;}}function early(State $state){if($state===State::Open)return;$state;}function matching(State $state){return match($state){State::Open=>$state,default=>$state};}$chosen=match(State::Open){State::Closed=>'closed',State::Open=>'open',default=>'fallback'};$chosen;";
    let (_, db) = database(code);
    assert_eq!(inferred(&db, code, "$state;}else"), case("Open"));
    assert_eq!(inferred(&db, code, "$remaining;"), case("Closed"));
    assert_eq!(
        inferred(&db, code, "$state;}function matching"),
        case("Closed")
    );
    assert_eq!(
        inferred(&db, code, "$chosen;"),
        P::string_literal("open".into())
    );
}
#[test]
fn cases_and_backed_factory_methods_keep_singletons_in_lists_and_returns() {
    let code="<?php namespace Fixture;$all=State::cases();$all;$a=State::from('open');$a;$b=State::tryFrom('closed');$b;$c=State::tryFrom('absent');$c;$empty=EmptyEnum::cases();$empty;";
    let (_, db) = database(code);
    let all = inferred(&db, code, "$all;").collection_view().unwrap();
    assert_eq!((all.min_len, all.max_len), (2, Some(2)));
    assert_eq!(all.array.element(Some("0")), case("Open"));
    assert_eq!(all.iteration().1, P::union([case("Open"), case("Closed")]));
    assert_eq!(inferred(&db, code, "$a;"), case("Open"));
    assert_eq!(inferred(&db, code, "$b;"), case("Closed"));
    assert_eq!(inferred(&db, code, "$c;"), P::Null);
    assert_eq!(
        inferred(&db, code, "$empty;")
            .collection_view()
            .unwrap()
            .max_len,
        Some(0)
    );
}
#[test]
fn unknown_case_spelling_and_overlay_changes_do_not_create_false_identity() {
    let code = "<?php namespace Fixture;$a=State::open;$a;";
    let (_, db) = database(code);
    assert_eq!(inferred(&db, code, "$a;"), P::Mixed);
    let annotation = parse("\\Fixture\\State::Missing");
    assert_eq!(
        db.evaluate_dependent_type(&annotation, &DependentContext::default()),
        P::Mixed
    );
    db.set_overlay(
        "/p/lib.php",
        &LIB.replace(
            "case Closed='closed';",
            "case Closed='closed';case Missing='new';",
        ),
    );
    assert_eq!(
        db.evaluate_dependent_type(&annotation, &DependentContext::default()),
        case("Missing")
    );
    assert_eq!(
        db.evaluate_dependent_type(
            &parse("value-of<\\Fixture\\Mode::A>"),
            &DependentContext::default()
        ),
        P::Mixed
    );
}
