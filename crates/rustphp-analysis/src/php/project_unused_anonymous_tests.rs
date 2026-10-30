//! Whole-snapshot fixtures. No PHP runtime or test engine is executed.
use crate::php::project_unused::{
    inspect_snapshot_detailed, Analysis, Authority, EntryPolicy, Limits, Origin, Snapshot,
    SourceFile,
};
use rustphp_core::CancellationToken;
use std::{path::PathBuf, sync::Arc};
fn path(value: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:{value}"))
    } else {
        PathBuf::from(value)
    }
}
fn snapshot(code: &str) -> Snapshot {
    Snapshot {
        revision: 1,
        files: vec![SourceFile {
            path: path("/project/app.php"),
            text: Arc::from(code),
            origin: Origin::Project,
        }],
        authority: Authority {
            complete_project_php: true,
            complete_external_references: true,
        },
        policy: EntryPolicy {
            closed_world: true,
            ..Default::default()
        },
        external_references: Vec::new(),
        include_paths: Vec::new(),
        path_aliases: Vec::new(),
        archive_aliases: Vec::new(),
        limits: Limits::default(),
    }
}
fn inspect(input: &Snapshot) -> Analysis {
    inspect_snapshot_detailed(input, &CancellationToken::new()).unwrap()
}
fn messages(code: &str) -> Vec<String> {
    inspect(&snapshot(code))
        .problems
        .into_iter()
        .map(|(_, problem)| problem.diagnostic.message)
        .collect()
}
fn has(messages: &[String], suffix: &str) -> bool {
    messages
        .iter()
        .any(|message| message.contains(&format!("::{suffix}'")))
}
#[test]
fn created_instances_report_dead_private_cycles_and_unread_initialized_fields_and_constants() {
    let code = r"<?php
$object=new class {
 private int $unused=10;
 private const UNUSED=3;
 private function left(){return $this->right();}
 private function right(){return $this->left();}
 public function live():int{return 1;}
};$object->live();";
    let found = messages(code);
    for suffix in ["left", "right", "$unused", "UNUSED"] {
        assert!(has(&found, suffix), "{found:?}");
    }
    assert!(!has(&found, "live"), "{found:?}");
    assert!(found
        .iter()
        .all(|message| !message.contains('\0') && !message.contains("anonymous:")));
}
#[test]
fn exact_native_receiver_does_not_keep_unrelated_anonymous_overrides_alive() {
    let code = r"<?php
$a=new class {public function same():int{return 1;}};
$b=new class {private function same(){return $this->other();}private function other(){return $this->same();}};
$a->same();";
    let found = messages(code);
    assert!(has(&found, "same"), "{found:?}");
    assert!(has(&found, "other"), "{found:?}");
    assert_eq!(
        found
            .iter()
            .filter(|message| message.contains("::same'"))
            .count(),
        1
    );
}
#[test]
fn native_trait_and_interface_dispatch_reaches_the_physical_implementation_and_helpers() {
    let code = r"<?php
interface Contract {public function execute():int;}
trait Behavior {public function execute():int{return $this->needed();}}
$value=new class implements Contract {use Behavior;private function needed():int{return 1;}private function dead(){return 2;}};
$value->execute();";
    let found = messages(code);
    assert!(!has(&found, "needed"), "{found:?}");
    assert!(has(&found, "dead"), "{found:?}");
}
#[test]
fn constructor_arguments_use_outer_owners_while_anonymous_and_nested_bodies_use_their_own_class() {
    let code = r"<?php class Outer {
 private function source():int{return 1;}
 public function make():void {
  $value=new class($this->source()) {
   public function __construct(private int $number){}
   private function source():int{return 2;}
   public function make():void {
    $inner=new class($this->number) {
     public function __construct(private int $value){}
     private function source():int{return 3;}
     public function read():int{return $this->value;}
    };$inner->read();
   }
  };$value->make();
 }
}(new Outer())->make();";
    let found = messages(code);
    assert!(
        !found
            .iter()
            .any(|message| message.contains("'Outer::source'")),
        "{found:?}"
    );
    assert_eq!(
        found
            .iter()
            .filter(|message| message.contains("::source'"))
            .count(),
        2,
        "{found:?}"
    );
    assert!(
        !has(&found, "$number") && !has(&found, "$value"),
        "{found:?}"
    );
}
#[test]
fn invokable_objects_and_bound_callable_arrays_reach_only_the_selected_physical_methods() {
    let code = r"<?php
$called=new class {public function __invoke():int{return $this->needed();}private function needed():int{return 1;}private function dead(){}};
$unused=new class {public function __invoke():int{return $this->notCalled();}private function notCalled():int{return 2;}};
$called();
$target=new class {public function chosen():int{return $this->callbackHelper();}private function callbackHelper():int{return 3;}private function notChosen(){}};
$closure=\Closure::fromCallable([$target,'chosen']);";
    let found = messages(code);
    for suffix in ["needed", "callbackHelper", "chosen"] {
        assert!(!has(&found, suffix), "{found:?}");
    }
    for suffix in ["dead", "notCalled", "notChosen"] {
        assert!(has(&found, suffix), "{found:?}");
    }
}
#[test]
fn initializer_dependencies_stay_live_without_treating_a_storage_declaration_as_a_read() {
    let code = r"<?php
class Value {public const NUMBER=3;}
$object=new class {
 private int $unused=Value::NUMBER;
 private const UNUSED=Value::NUMBER;
 public function ok():void{}
};$object->ok();";
    let found = messages(code);
    assert!(has(&found, "$unused") && has(&found, "UNUSED"), "{found:?}");
    assert!(
        !found
            .iter()
            .any(|message| message.contains("'Value'") || message.contains("'Value::NUMBER'")),
        "{found:?}"
    );
}
#[test]
fn promoted_storage_is_not_kept_alive_just_by_a_constructor_named_argument() {
    let code = r"<?php $object=new class(unused:1) {public function __construct(private int $unused){}public function ok():void{}};$object->ok();";
    let found = messages(code);
    assert!(has(&found, "$unused"), "{found:?}");
}
#[test]
fn explicit_private_api_and_used_by_annotations_are_preserved_for_reachable_instances() {
    let code = r"<?php $object=new class {
 /** @api */ private int $annotated=1;
 /** @used-by External::consume */ private function retained(){}
 private function dead(){}
 public function ok():void{}
};$object->ok();";
    let found = messages(code);
    assert!(
        !has(&found, "$annotated") && !has(&found, "retained"),
        "{found:?}"
    );
    assert!(has(&found, "dead"), "{found:?}");
}
#[test]
fn serialization_reflection_and_unknown_consumers_conservatively_keep_private_instance_state() {
    for consumer in [
        "serialize($object);",
        "new ReflectionClass(get_class($object));",
        "unknownConsumer($object);",
    ] {
        let code=format!("<?php $object=new class{{private int $state=1;private function hidden(){{}}}};{consumer}");
        let found = messages(&code);
        assert!(
            !has(&found, "$state") && !has(&found, "hidden"),
            "{consumer}: {found:?}"
        );
    }
}
#[test]
fn unreachable_factory_does_not_become_a_runtime_entry_through_public_anonymous_members() {
    let code = r"<?php function deadFactory(){return new class{public function visible(){}private function hidden(){}};}";
    let found = messages(code);
    assert!(
        found
            .iter()
            .any(|message| message.contains("'deadFactory'")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|message| message.contains("'anonymous class (") && !message.contains("::")),
        "{found:?}"
    );
    assert!(!has(&found, "hidden"), "{found:?}");
}
#[test]
fn frozen_overlay_updates_recompute_physical_liveness_and_dependency_provenance_never_reports_vendor_members(
) {
    let mut input = snapshot("<?php $object=new class{private function changed(){}};");
    let old = inspect(&input);
    assert!(old
        .problems
        .iter()
        .any(|(_, problem)| problem.diagnostic.message.contains("::changed'")));
    input.files[0].text=Arc::from("<?php $object=new class{private function changed(){}public function run(){$this->changed();}};$object->run();");
    input.revision = 2;
    input.files.push(SourceFile {
        path: path("/vendor/library.php"),
        text: Arc::from(
            "<?php function factory(){return new class{private function vendorOnly(){}};}",
        ),
        origin: Origin::Dependency,
    });
    let current = inspect(&input);
    assert_eq!(current.revision, 2);
    assert!(!current.problems.iter().any(|(_, problem)| problem
        .diagnostic
        .message
        .contains("::changed'")
        || problem.diagnostic.message.contains("vendorOnly")));
}

#[test]
fn storage_declaration_tokens_do_not_read_case_colliding_constants_but_initializer_fetches_do() {
    let found = messages("<?php $object=new class {private int $collision=1;private const COLLISION=2;private int $initialized=self::NEEDED;private const NEEDED=3;public function live(){}};$object->live();");
    assert!(
        has(&found, "$collision") && has(&found, "COLLISION"),
        "{found:?}"
    );
    assert!(has(&found, "$initialized"), "{found:?}");
    assert!(!has(&found, "NEEDED"), "{found:?}");
}
