use super::*;
use crate::php::FileOp;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
    texts: BTreeMap<PathBuf, String>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        let mut texts = BTreeMap::new();
        for (path, text) in files {
            source.insert(*path, text);
            texts.insert(PathBuf::from(path), text.to_string());
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
            texts,
        }
    }
    fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &[],
        }
    }
    fn plan(
        &self,
        path: &str,
        name: &str,
        receiver: &str,
        keep: bool,
    ) -> Result<PhpRefactoring, String> {
        let offset = self.texts[Path::new(path)]
            .find(&format!("function {name}"))
            .or_else(|| self.texts[Path::new(path)].find(&format!("function &{name}")))
            .unwrap();
        move_instance_method_with_options(
            &self.ws(),
            Path::new(path),
            TextSize::new(offset as u32 + 10),
            receiver,
            &MoveInstanceOptions {
                keep_forwarder: keep,
            },
        )
    }
    fn apply(&self, plan: &PhpRefactoring) -> BTreeMap<PathBuf, String> {
        let mut result = self.texts.clone();
        for op in &plan.ops {
            let FileOp::Edit(path, edits) = op else {
                panic!("instance moves only plan text edits: {op:?}")
            };
            result.insert(
                path.clone(),
                rustphp_syntax::printer::apply_text_edits(&result[path], edits).unwrap(),
            );
        }
        for (path, text) in &result {
            assert!(
                rustphp_syntax::php::parse(text).errors().is_empty(),
                "{}: {text}",
                path.display()
            );
            assert_eq!(
                self.db.text(path).unwrap().as_ref(),
                self.texts[path],
                "planning must not mutate overlays"
            );
        }
        result
    }
}

#[test]
fn parameter_transfer_qualifies_types_and_rewrites_proven_reference_calls() {
    let source = r#"<?php
namespace Domain;
use Target\Worker as W;
use Model\Result as R;
final class Source {
    public int $factor=2;
    /**
     * @param W $worker
     * @return R
     */
    public function calculate(W $worker, int &$count=0): R {
        ++$count;
        return $worker->build($this->factor, $count);
    }
}
"#;
    let target = r#"<?php namespace Target; use Elsewhere\Result as R;
final class Worker { public function build(int $factor,int $count): \Model\Result {return new \Model\Result();} }
"#;
    let caller = r#"<?php function invoke(\Domain\Source $owner,\Target\Worker $worker,int &$count): \Model\Result {return $owner->calculate($worker,$count);} "#;
    let fixture = Fixture::new(&[
        ("/p/Source.php", source),
        ("/p/Worker.php", target),
        (
            "/p/Result.php",
            "<?php namespace Model; final class Result {}",
        ),
        ("/p/use.php", caller),
    ]);
    let plan = fixture
        .plan("/p/Source.php", "calculate", "$worker", true)
        .unwrap();
    let result = fixture.apply(&plan);
    assert!(
        result[Path::new("/p/Source.php")].contains("return $worker->calculate($this, $count);")
    );
    let moved = &result[Path::new("/p/Worker.php")];
    assert!(
        moved.contains(
            "function calculate(\\Domain\\Source $source, int &$count=0): \\Model\\Result"
        ),
        "{moved}"
    );
    assert!(
        moved.contains("return $this->build($source->factor, $count);"),
        "{moved}"
    );
    assert!(moved.contains("@param \\Domain\\Source $source"));
    assert!(moved.contains("@return \\Model\\Result"));
    assert!(result[Path::new("/p/use.php")].contains("$worker->calculate($owner, $count)"));
    assert!(plan.warnings.iter().any(|w| w.contains("Rewrote 1")));
    let files = MemorySource::new();
    for (path, text) in &result {
        files.insert(path, text);
    }
    let changed = PhpDb::new(Arc::new(files));
    let call = &result[Path::new("/p/use.php")];
    let at = TextSize::new(call.find("calculate(").unwrap() as u32);
    assert!(
        matches!(resolve_at(&changed,Path::new("/p/use.php"),at),Some(Resolved::Member(member)) if member.class.fqn=="Target\\Worker")
    );
}

#[test]
fn named_arguments_preserve_reference_parameters_and_return_references() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php final class S {public int $value=1; public function &pick(T $target, int &$count): int {++$count; return $this->value;} }"),
        ("/p/T.php","<?php final class T {}"),
        ("/p/use.php","<?php function f(S $owner,T $target,int &$n) {$alias =& $owner->pick(count:$n,target:$target);}"),
    ]);
    let plan = fixture.plan("/p/S.php", "pick", "target", true).unwrap();
    let result = fixture.apply(&plan);
    assert!(result[Path::new("/p/T.php")].contains("function &pick(\\S $source, int &$count): int"));
    assert!(
        result[Path::new("/p/use.php")]
            .contains("$alias =& $target->pick(count:$n, source: $owner)"),
        "{}",
        result[Path::new("/p/use.php")]
    );
    assert!(result[Path::new("/p/S.php")].contains("return $target->pick($this, $count);"));
}

#[test]
fn private_readonly_field_uses_forwarder_and_only_accessible_calls_are_rewritten() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php final class S {public function __construct(private readonly T $worker) {} public function run(int $n): int {return $this->worker->work($n);} public function inside(int $n):int {return $this->run($n);} }"),
        ("/p/T.php","<?php final class T {public function work(int $n):int {return $n;}}"),
        ("/p/use.php","<?php function f(S $owner):int {return $owner->run(1);}"),
    ]);
    let plan = fixture
        .plan("/p/S.php", "run", "$this->worker", true)
        .unwrap();
    let result = fixture.apply(&plan);
    let source = &result[Path::new("/p/S.php")];
    let target = &result[Path::new("/p/T.php")];
    assert!(
        source.contains("return $this->worker->run($this, $n);"),
        "{source}"
    );
    assert!(
        target.contains("function run(\\S $source, int $n): int"),
        "{target}"
    );
    assert!(target.contains("return $this->work($n);"));
    assert!(source.contains("$this->worker->run($this, $n)"));
    assert!(result[Path::new("/p/use.php")].contains("$owner->run(1)"));
    assert!(plan.warnings.iter().any(|w| w.contains("1 effectful")));
}

#[test]
fn public_field_and_explicit_constructor_initialization_support_direct_calls() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php final class S {public readonly T $worker; public function __construct(T $worker) {$this->worker=$worker;} public function run(string $url):string {return $this->worker->work($url);} }"),
        ("/p/T.php","<?php final class T {public function work(string $url):string {return $url;}}"),
        ("/p/use.php","<?php function f(S $owner):string {return $owner->run('http://example.test');}"),
    ]);
    let result = fixture.apply(
        &fixture
            .plan("/p/S.php", "run", "this->worker", true)
            .unwrap(),
    );
    assert!(result[Path::new("/p/use.php")]
        .contains("$owner->worker->run($owner, 'http://example.test')"));
}

#[test]
fn effectful_nullable_and_first_class_calls_keep_the_original_evaluation_order() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php final class S {public function run(T $target,int $n):int {return $target->work($n);} }"),
        ("/p/T.php","<?php final class T {public function work(int $n):int {return $n;}}"),
        ("/p/use.php","<?php function factory():S {return new S();} function target():T {return new T();} function f(?S $maybe,S $owner,T $object) {factory()->run(target(),1); $maybe?->run($object,1); $callback=$owner->run(...);}"),
    ]);
    let result = fixture.apply(&fixture.plan("/p/S.php", "run", "target", true).unwrap());
    assert_eq!(
        result[Path::new("/p/use.php")],
        fixture.texts[Path::new("/p/use.php")]
    );
}

#[test]
fn ordinary_nonfinal_classes_keep_source_virtual_dispatch_and_check_target_descendants() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php class S {public function run(T $target):int {return $target->work();}} class ChildS extends S {public function run(T $target):int {return 42;}}"),
        ("/p/T.php","<?php class T {public function work():int {return 1;}} class ChildT extends T {}"),
        ("/p/use.php","<?php function f(S $owner,T $target):int {return $owner->run($target);}"),
    ]);
    let plan = fixture.plan("/p/S.php", "run", "target", true).unwrap();
    let result = fixture.apply(&plan);
    assert!(result[Path::new("/p/S.php")].contains("return $target->run($this);"));
    assert!(result[Path::new("/p/use.php")].contains("$owner->run($target)"));
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("Source virtual dispatch")));
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("external subclasses")));
    let conflict = Fixture::new(&[
        (
            "/p/S.php",
            "<?php class S {public function run(T $t):int {return 1;}}",
        ),
        (
            "/p/T.php",
            "<?php class T {} class ChildT extends T {public function run():int{return 2;}}",
        ),
    ]);
    assert!(conflict
        .plan("/p/S.php", "run", "t", true)
        .unwrap_err()
        .contains("descendant"));
}

#[test]
fn removal_only_private_method_moves_when_every_direct_call_is_proven() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php class S {private function calculate(T $target,int $n):int {return $target->work($n);} public function invoke(T $target):int {return $this->calculate($target,1);} }"),
        ("/p/T.php","<?php class T {public function work(int $n):int {return $n;}}"),
    ]);
    let result = fixture.apply(
        &fixture
            .plan("/p/S.php", "calculate", "target", false)
            .unwrap(),
    );
    assert!(!result[Path::new("/p/S.php")].contains("function calculate"));
    assert!(result[Path::new("/p/S.php")].contains("$target->calculate($this, 1)"));
    assert!(result[Path::new("/p/T.php")]
        .contains("public function calculate(\\S $source, int $n):int"));
    let unsafe_calls=Fixture::new(&[("/p/S.php","<?php class S {private function calculate(T $target):int{return 1;} public function invoke(T $target):int {return $this->calculate((clone $target));}}"),("/p/T.php","<?php class T {}")]);
    assert!(unsafe_calls
        .plan("/p/S.php", "calculate", "target", false)
        .unwrap_err()
        .contains("requires a source forwarder"));
    let public = Fixture::new(&[
        (
            "/p/S.php",
            "<?php class S {public function calculate(T $target):int{return 1;}}",
        ),
        ("/p/T.php", "<?php class T {}"),
    ]);
    assert!(public
        .plan("/p/S.php", "calculate", "target", false)
        .unwrap_err()
        .contains("overridable"));
}

#[test]
fn unsafe_receivers_visibility_late_binding_and_local_introspection_are_refused() {
    for method in [
        "public function run(?T $target):int {return 1;}",
        "public function run(T &$target):int {return 1;}",
        "public function run(T $target,...$arguments):int {return 1;}",
        "public function run(T $target):int {$target=new T();return 1;}",
        "public function run(T $target):int {[$target]=[new T()];return 1;}",
        "public function run(T $target):int {try {} catch(T $target) {} return 1;}",
        "private int $hidden=1; public function run(T $target):int {return $this->hidden;}",
        "public function run(T $target):array {return compact('target');}",
        "public function run(T $target):string {return static::class;}",
        "private function hidden():int {return 1;} public function run(T $target):int {return \\call_user_func([$this,'hidden']);}",
        "private function hidden():int {return 1;} public function run(T $target):int {return call_user_func([$this,'hidden']);}",
        "protected function hidden():int {return 1;} public function run(T $target):int {return \\call_user_func_array([$this,'hidden'],[]);}",
    ] {
        let text=format!("<?php class S {{{method}}}");let fixture=Fixture::new(&[("/p/S.php",&text),("/p/T.php","<?php class T {}")]);
        assert!(fixture.plan("/p/S.php","run","target",true).is_err(),"{method}");
    }
    for declaration in [
        "public T $worker;",
        "public readonly ?T $worker;",
        "public readonly T $worker;",
    ] {
        let text=format!("<?php class S {{{declaration} public function run():int {{return $this->worker->work();}} }}");
        let fixture = Fixture::new(&[
            ("/p/S.php", &text),
            (
                "/p/T.php",
                "<?php class T {public function work():int{return 1;}}",
            ),
        ]);
        assert!(
            fixture
                .plan("/p/S.php", "run", "this->worker", true)
                .is_err(),
            "{declaration}"
        );
    }
}

#[test]
fn strict_types_conflicts_and_unowned_targets_fail_without_operations() {
    let fixture=Fixture::new(&[("/p/S.php","<?php declare(strict_types=1); final class S {public function run(T $target):int{return 1;}}"),("/p/T.php","<?php final class T {}")]);
    assert!(fixture
        .plan("/p/S.php", "run", "target", true)
        .unwrap_err()
        .contains("strict_types"));
    let fixture = Fixture::new(&[
        (
            "/p/S.php",
            "<?php final class S {public function run(T $target):int{return 1;}}",
        ),
        (
            "/p/T.php",
            "<?php final class T {public function run():int{return 1;}}",
        ),
    ]);
    assert!(fixture
        .plan("/p/S.php", "run", "target", true)
        .unwrap_err()
        .contains("already declares"));
    let fixture = Fixture::new(&[
        (
            "/p/S.php",
            "<?php final class S {public function run(T $target):int{return 1;}}",
        ),
        ("/p/T.php", "<?php final class T {}"),
    ]);
    let files = vec![PathBuf::from("/p/S.php")];
    let ws = PhpWorkspace {
        db: &fixture.db,
        files: &files,
        roots: &[],
    };
    assert!(
        move_instance_method(&ws, Path::new("/p/S.php"), TextSize::new(45), "target")
            .unwrap_err()
            .contains("editable workspace")
    );
}

#[test]
fn same_file_plan_preserves_magic_identity_void_signatures_and_overlays() {
    let text="<?php final class S {public function run(T $target):void {$target->record(__CLASS__,__METHOD__,__FILE__,__LINE__);}} final class T {public function record(string $class,string $method,string $file,int $line):void {}}";
    let fixture = Fixture::new(&[("/p/both.php", text)]);
    let result = fixture.apply(&fixture.plan("/p/both.php", "run", "target", true).unwrap());
    let changed = &result[Path::new("/p/both.php")];
    assert!(changed.contains("$target->run($this);"));
    assert!(!changed.contains("return $target->run($this);"));
    assert!(
        changed.contains("$this->record('S','S::run','/p/both.php',1)"),
        "{changed}"
    );
}

#[test]
fn nonfinal_field_transfer_preserves_helper_dispatch_and_checks_constructor_invariants() {
    let fixture=Fixture::new(&[
        ("/p/S.php","<?php class S {public function __construct(private readonly T $worker) {} public function run():int {return $this->worker->work();}} class ChildS extends S {}"),
        ("/p/T.php","<?php class T {public function work():int{return 1;}} class ChildT extends T {public function work():int{return 2;}}"),
    ]);
    let plan = fixture
        .plan("/p/S.php", "run", "this->worker", true)
        .unwrap();
    let result = fixture.apply(&plan);
    assert!(result[Path::new("/p/T.php")].contains("function run(\\S $source):int"));
    assert!(result[Path::new("/p/T.php")].contains("return $this->work();"));
    let unsafe_child=Fixture::new(&[
        ("/p/S.php","<?php class S {public function __construct(private readonly T $worker) {} public function run(bool $skip):int {if($skip)return 0;return $this->worker->work();}} class ChildS extends S {public function __construct(){}}"),
        ("/p/T.php","<?php class T {public function work():int{return 1;}}"),
    ]);
    assert!(unsafe_child
        .plan("/p/S.php", "run", "this->worker", true)
        .unwrap_err()
        .contains("initialization"));
    let safe_child=Fixture::new(&[
        ("/p/S.php","<?php class S {public function __construct(private readonly T $worker) {} public function run():int {return $this->worker->work();}} class ChildS extends S {public function __construct(T $worker){parent::__construct($worker);}}"),
        ("/p/T.php","<?php class T {public function work():int{return 1;}}"),
    ]);
    assert!(safe_child
        .plan("/p/S.php", "run", "this->worker", true)
        .is_ok());
}

#[test]
fn removal_supports_fixed_public_dispatch_with_explicit_external_api_warning() {
    for declaration in [
        "final class S {public function run(T $target):int {return $target->work();}}",
        "class S {final public function run(T $target):int {return $target->work();}}",
    ] {
        let source = format!("<?php {declaration}");
        let fixture = Fixture::new(&[
            ("/p/S.php", &source),
            (
                "/p/T.php",
                "<?php class T {public function work():int{return 1;}}",
            ),
            (
                "/p/use.php",
                "<?php function f(S $source,T $target):int {return $source->run($target);}",
            ),
        ]);
        let plan = fixture.plan("/p/S.php", "run", "target", false).unwrap();
        let result = fixture.apply(&plan);
        assert!(!result[Path::new("/p/S.php")].contains("function run"));
        assert!(result[Path::new("/p/use.php")].contains("$target->run($source)"));
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("is removed")
                && warning.contains("outside this editable workspace")));
    }
}

#[test]
fn removal_retains_required_interface_and_parent_contracts() {
    let fixture=Fixture::new(&[("/p/S.php","<?php interface I {public function run(T $target):int;} final class S implements I {public function run(T $target):int{return 1;}}"),("/p/T.php","<?php class T {}")]);
    let offset = TextSize::new(
        fixture.texts[Path::new("/p/S.php")]
            .rfind("function run")
            .unwrap() as u32
            + 10,
    );
    assert!(move_instance_method_with_options(
        &fixture.ws(),
        Path::new("/p/S.php"),
        offset,
        "target",
        &MoveInstanceOptions {
            keep_forwarder: false
        }
    )
    .unwrap_err()
    .contains("contract"));
    assert!(move_instance_method(&fixture.ws(), Path::new("/p/S.php"), offset, "target").is_ok());
    let fixture=Fixture::new(&[("/p/S.php","<?php class Base {public function run(T $target):int{return 2;}} final class S extends Base {public function run(T $target):int{return 1;}}"),("/p/T.php","<?php class T {}")]);
    let text = &fixture.texts[Path::new("/p/S.php")];
    let offset = TextSize::new(text.rfind("function run").unwrap() as u32 + 10);
    assert!(move_instance_method_with_options(
        &fixture.ws(),
        Path::new("/p/S.php"),
        offset,
        "target",
        &MoveInstanceOptions {
            keep_forwarder: false
        }
    )
    .unwrap_err()
    .contains("contract"));
}
