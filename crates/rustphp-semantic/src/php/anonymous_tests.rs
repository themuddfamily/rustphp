use crate::php::{
    completion::{self, CompletionOptions},
    docs,
    phpdoc_gen::{self, DocOptions},
    query::{self, Resolved},
    signature, MemberKind, MemorySource, PhpDb, PhpType as P,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const LIB: &str = r"<?php namespace Fixture;
interface Contract {public function label():string;}
class Base {public function parentSelf():self{return new self();}public function inherited():static{return $this;}protected function protectedValue():int{return 9;}}
trait Helper {public function traitValue():int{return 1;}public function traitRead(){return $this->name;}}
";
fn db(code: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/project/library.php", LIB);
    source.insert("/project/main.php", code);
    PhpDb::new(Arc::new(source))
}
fn ty(db: &PhpDb, code: &str, needle: &str) -> P {
    query::type_at(
        db,
        Path::new("/project/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
const CODE: &str = r"<?php
$value=new class('hello') extends \Fixture\Base implements \Fixture\Contract {
 use \Fixture\Helper;
 public const CODE=42;
 public function __construct(public string $name){}
 public function label():string{return $this->name;}
 public function raw(){return $this->name;}
 public function same():self{return $this;}
};
$value;$result=$value->label();$result;$copy=$value->inherited();$copy;
$raw=$value->raw();$raw;$trait=$value->traitRead();$trait;
";
#[test]
fn physical_anonymous_model_keeps_native_members_promotion_hierarchy_and_return_inference() {
    let db = db(CODE);
    let value = ty(&db, CODE, "$value;");
    let P::AnonymousClass(identity) = &value else {
        panic!("{value:?}");
    };
    let class = db.anonymous_class(identity).unwrap();
    assert_eq!(identity.path(), Path::new("/project/main.php"));
    assert_eq!(class.parent.as_deref(), Some("Fixture\\Base"));
    assert_eq!(class.interfaces, vec!["Fixture\\Contract"]);
    assert_eq!(class.traits, vec!["Fixture\\Helper"]);
    assert_eq!(class.self_type(), value);
    assert!(db.file_model(identity.path()).unwrap().classes.is_empty());
    for member in [
        "label",
        "raw",
        "same",
        "traitValue",
        "traitRead",
        "inherited",
    ] {
        assert!(
            db.member(&value, MemberKind::Method, member).is_some(),
            "{member}"
        );
    }
    assert_eq!(
        db.member(&value, MemberKind::Property, "name").unwrap().ty,
        P::String
    );
    assert_eq!(
        db.member(&value, MemberKind::Constant, "CODE").unwrap().ty,
        P::IntLiteral(42)
    );
    assert_eq!(ty(&db, CODE, "$result;"), P::String);
    assert_eq!(ty(&db, CODE, "$raw;"), P::String);
    assert_eq!(ty(&db, CODE, "$trait;"), P::String);
    assert_eq!(ty(&db, CODE, "$copy;"), value);
    assert_eq!(
        db.member(&value, MemberKind::Method, "parentSelf")
            .unwrap()
            .ty,
        P::named("Fixture\\Base")
    );
    assert_eq!(
        db.member(&value, MemberKind::Method, "same").unwrap().ty,
        value
    );
    assert_eq!(
        db.generic_compatible(&value, &P::named("Fixture\\Contract")),
        Some(true)
    );
    assert_eq!(
        db.generic_compatible(&value, &P::named("Fixture\\Base")),
        Some(true)
    );
}

#[test]
fn inherited_generic_methods_preserve_late_static_and_lexical_self_independently() {
    let source = MemorySource::new();
    source.insert(
        "/project/library.php",
        r"<?php namespace Fixture;
class GenericBase {
    /**
     * @template T
     * @param T $value
     */
    public function late($value): static { return $this; }
    /**
     * @template T
     * @param T $value
     */
    public function lexical($value): self { return $this; }
}
",
    );
    let code = "<?php $value=new class extends \\Fixture\\GenericBase {}; $value;";
    source.insert("/project/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    let receiver = ty(&db, code, "$value;");
    assert!(matches!(receiver, P::AnonymousClass(_)));
    let late = db.member(&receiver, MemberKind::Method, "late").unwrap();
    let lexical = db.member(&receiver, MemberKind::Method, "lexical").unwrap();
    assert_eq!(late.ty, receiver);
    assert_eq!(lexical.ty, P::named("Fixture\\GenericBase"));
    for member in [late, lexical] {
        let method = member.method.unwrap();
        assert_eq!(method.params[0].ty, P::Template("T".into()));
        assert_eq!(method.templates, vec!["T"]);
    }
}
#[test]
fn member_navigation_hover_and_constructor_parameter_info_use_physical_ranges() {
    let db = db(CODE);
    let offset = TextSize::new((CODE.find("$value->label").unwrap() + "$value->".len()) as u32);
    let resolved = query::resolve_at(&db, Path::new("/project/main.php"), offset).unwrap();
    let Resolved::Member(member) = resolved else {
        panic!("{resolved:?}");
    };
    assert_eq!(member.location.path, Path::new("/project/main.php"));
    assert_eq!(&CODE[member.location.range], "label");
    let doc = docs::documentation(&db, Path::new("/project/main.php"), offset).unwrap();
    assert!(doc.contents.contains("label"));
    assert_eq!(doc.origin, "anonymous class");
    assert!(!doc.contents.contains('\0'));
    let ctor = signature::signature_help(
        &db,
        Path::new("/project/main.php"),
        TextSize::new((CODE.find("'hello'").unwrap() + 1) as u32),
    )
    .unwrap();
    assert!(ctor.label.contains("string $name"), "{ctor:?}");
    assert!(!ctor.label.contains('\0'));
}
#[test]
fn same_expression_retains_identity_but_distinct_expressions_files_and_overlays_do_not_alias() {
    let code="<?php $first=new class{public int $a;};$first;$second=new class{public string $b;};$second;";
    let db = db(code);
    let first = ty(&db, code, "$first;");
    let second = ty(&db, code, "$second;");
    assert_ne!(first, second);
    assert_eq!(first, ty(&db, code, "$first;"));
    db.set_overlay("/project/other.php", code);
    let other = query::type_at(
        &db,
        Path::new("/project/other.php"),
        TextSize::new(code.find("$first;").unwrap() as u32),
    )
    .unwrap();
    assert_ne!(first, other);
    let changed = code.replace("public int $a", "public string $changed");
    db.set_overlay("/project/main.php", &changed);
    let current = ty(&db, &changed, "$first;");
    assert_ne!(first, current);
    assert!(db.member(&first, MemberKind::Property, "a").is_none());
    assert_eq!(
        db.member(&current, MemberKind::Property, "changed")
            .unwrap()
            .ty,
        P::String
    );
}
#[test]
fn constructor_arguments_use_enclosing_this_and_anonymous_method_bodies_use_their_own_this() {
    let code = r"<?php class Outer {
 public function outerMethod():string{return 'outer';}
 public function make(){return new class($this->outerMethod()) extends \Fixture\Base {
   public function __construct(public string $name){}
   public function ownMethod():int{return 1;}
   public function read(){return $this->ownMethod();}
   public function nested(){return new class($this->ownMethod()) {
     public function __construct(public int $number){}
     public function inside(){return $this->number;}
   };}
 };}
}";
    let db = db(code);
    let outer = ty(&db, code, "$this->outerMethod");
    assert_eq!(outer, P::named("Outer"));
    let own = ty(&db, code, "$this->ownMethod");
    assert!(matches!(own, P::AnonymousClass(_)));
    let nested_argument = TextSize::new(code.rfind("$this->ownMethod").unwrap() as u32);
    assert_eq!(
        query::type_at(&db, Path::new("/project/main.php"), nested_argument),
        Some(own)
    );
    let nested = ty(&db, code, "$this->number");
    assert!(matches!(nested, P::AnonymousClass(_)));
    assert_ne!(nested, ty(&db, code, "$this->ownMethod"));
    for needle in ["outerMethod())", "ownMethod();", "ownMethod())", "number;"] {
        let at = TextSize::new(code.find(needle).unwrap() as u32);
        assert!(
            query::resolve_at(&db, Path::new("/project/main.php"), at).is_some(),
            "{needle}"
        );
    }
}
#[test]
fn completion_and_generation_never_publish_internal_runtime_names() {
    let code="<?php $value=new class{public function visible():self{return $this;}private function hidden(){}};$value->vis";
    let db = db(code);
    let completion = completion::complete(
        &db,
        Path::new("/project/main.php"),
        code,
        code.len(),
        &CompletionOptions::default(),
    );
    assert!(
        completion.items.iter().any(|item| item.label == "visible"),
        "{completion:?}"
    );
    assert!(completion.receiver.is_empty());
    for item in &completion.items {
        assert!(!item.label.contains('\0'));
        assert!(!item.insert.contains('\0'));
        assert!(!item.detail.contains('\0'));
    }
    let generation = "<?php function produce(){return new class{public int $field;};}";
    db.set_overlay("/project/main.php", generation);
    let (range, doc) = phpdoc_gen::generate_or_update(
        &db,
        Path::new("/project/main.php"),
        TextSize::new(generation.find("produce").unwrap() as u32),
        DocOptions::default(),
    )
    .unwrap();
    assert!(range.is_empty());
    assert!(doc.contains("@return object"), "{doc}");
    assert!(!doc.contains('\0'));
    let value = ty(&db, generation, "new class");
    assert!(value.class_names().is_empty());
    assert_eq!(value.base_type(), P::Object);
    assert_eq!(value.to_string(), "object");
}
#[test]
fn invokable_anonymous_instances_and_cross_file_factory_returns_keep_members() {
    let code="<?php function make(){return new class{public function __invoke():string{return 'x';}public function result():int{return 3;}};}$value=make();$value;$called=$value();$called;";
    let db = db(code);
    let value = ty(&db, code, "$value;");
    assert!(matches!(value, P::AnonymousClass(_)));
    assert_eq!(ty(&db, code, "$called;"), P::String);
    db.set_overlay("/project/caller.php", "<?php $made=make();$made;");
    let result = query::type_at(&db, Path::new("/project/caller.php"), TextSize::new(20)).unwrap();
    assert!(db.member(&result, MemberKind::Method, "result").is_some());
}

#[test]
fn native_signature_relocation_refuses_anonymous_self_bindings_instead_of_emitting_a_lookup_key() {
    let db = db(CODE);
    let value = ty(&db, CODE, "$value;");
    let P::AnonymousClass(id) = value else {
        panic!()
    };
    let class = db.anonymous_class(&id).unwrap();
    let method = class.method("same").unwrap();
    let result = crate::php::generate::native_method_signature(
        &db,
        &class.fqn,
        method,
        &crate::php::names::NameContext::default(),
        (8, 2),
    );
    assert!(result.unwrap_err().contains("Anonymous"));
}

#[test]
fn copy_reference_refuses_anonymous_runtime_names_instead_of_falling_back_to_outer_class() {
    let code="<?php class Outer{public function make(){return new class{public function own(){return 1;}};}}";
    let db = db(code);
    let at = TextSize::new(code.find("own()").unwrap() as u32);
    assert!(crate::php::hints::copy_reference(&db, Path::new("/project/main.php"), at).is_none());
    assert!(crate::php::hints::copy_reference(
        &db,
        Path::new("/project/main.php"),
        TextSize::new((code.find("new class").unwrap() + 4) as u32)
    )
    .is_none());
}

#[test]
fn anonymous_interface_implementation_completion_uses_legal_named_contracts() {
    let code = "<?php $value=new class implements \\Fixture\\Contract{public function lab};";
    let db = db(code);
    let offset = code.find("lab}").unwrap() + 3;
    let result = completion::complete(
        &db,
        Path::new("/project/main.php"),
        code,
        offset,
        &CompletionOptions::default(),
    );
    let item = result
        .items
        .iter()
        .find(|item| item.label == "label")
        .unwrap();
    assert!(item.insert.contains("label("));
    assert!(item.insert.contains("string"));
    assert!(!item.insert.contains('\0'));
}

#[test]
fn anonymous_first_class_callables_keep_receiver_identity_and_trait_property_types() {
    let code = format!("{CODE}\n$reader=$value->raw(...);$read=$reader();$read;\n$traitReader=$value->traitRead(...);$traitRead=$traitReader();$traitRead;\n$factory=$value->same(...);$created=$factory();$created;\n");
    let db = db(&code);
    assert_eq!(ty(&db, &code, "$read;"), P::String);
    assert_eq!(ty(&db, &code, "$traitRead;"), P::String);
    let original = ty(&db, &code, "$value;");
    assert_eq!(ty(&db, &code, "$created;"), original);
}
