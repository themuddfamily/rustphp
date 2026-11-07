//! Source-authored fixtures; execution is deferred to final verification.
use super::*;
use rustphp_core::CancellationToken;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::sync::Arc;
struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(path, _)| PathBuf::from(path)).collect(),
        }
    }
    fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &[],
        }
    }
    fn symbol(&self, path: &str, needle: &str) -> Symbol {
        let source = self.db.text(Path::new(path)).unwrap();
        symbol_at(
            &self.ws(),
            Path::new(path),
            TextSize::from(source.find(needle).unwrap() as u32),
            true,
        )
        .unwrap()
    }
    fn snippet(&self, hit: &PotentialOccurrence) -> String {
        self.db.text(&hit.path).unwrap()
            [usize::from(hit.range.start())..usize::from(hit.range.end())]
            .to_owned()
    }
}
#[test]
fn unknown_and_union_receivers_are_potential_but_known_unrelated_receivers_are_absent() {
    let declarations="<?php namespace App; class A {public function save(){}} class B {public function save(){}}";
    let calls="<?php namespace App; function calls(A $a,B $b,A|B $either,$unknown){$a->save();$b->save();$either->save();$unknown->save();}";
    let f = Fixture::new(&[("/p/classes.php", declarations), ("/p/calls.php", calls)]);
    let symbol = f.symbol("/p/classes.php", "save");
    let confirmed = occurrences(
        &f.ws(),
        &symbol,
        Search {
            docs: true,
            strings: true,
            text: false,
        },
    );
    let actual = confirmed
        .iter()
        .filter(|hit| hit.path == Path::new("/p/calls.php"))
        .map(|hit| usize::from(hit.range.start()))
        .collect::<Vec<_>>();
    assert_eq!(actual, vec![calls.find("$a->save").unwrap() + 4]);
    let potential = potential_references(&f.ws(), &symbol, &CancellationToken::new());
    assert!(!potential.partial);
    assert_eq!(potential.occurrences.len(), 2);
    assert!(potential
        .occurrences
        .iter()
        .any(|hit| hit.reason == PotentialReason::AmbiguousReceiver));
    assert!(potential
        .occurrences
        .iter()
        .all(|hit| f.snippet(hit) == "save"));
}
#[test]
fn runtime_callable_strings_do_not_expand_imports_and_arrays_keep_real_class_aliases() {
    let declarations="<?php namespace App; class Handler {public function save(){}} class Other {public function save(){}}";
    let calls = r#"<?php use App\Handler as Alias; function refs($unknown) {$a=[Alias::class,'save'];$u=[$unknown,'save'];$wrong=[\App\Other::class,'save'];$s='UnknownHandler::save';$alias='Alias::save';$real='App\\Handler::save';$plain='save';}"#;
    let f = Fixture::new(&[("/p/classes.php", declarations), ("/p/calls.php", calls)]);
    let symbol = f.symbol("/p/classes.php", "save");
    let confirmed = occurrences(
        &f.ws(),
        &symbol,
        Search {
            docs: false,
            strings: true,
            text: false,
        },
    );
    let starts = confirmed
        .iter()
        .filter(|hit| hit.path == Path::new("/p/calls.php"))
        .map(|hit| usize::from(hit.range.start()))
        .collect::<Vec<_>>();
    assert!(starts.contains(&(calls.find("Alias::class,'save'").unwrap() + "Alias::class,'".len())));
    assert!(!starts.contains(&(calls.find("Alias::save").unwrap() + "Alias::".len())));
    let potential = potential_references(&f.ws(), &symbol, &CancellationToken::new());
    assert_eq!(potential.occurrences.len(), 3);
    assert!(potential
        .occurrences
        .iter()
        .all(|hit| hit.kind == OccurrenceKind::String
            && hit.reason == PotentialReason::UnresolvedCallable));
    assert!(!potential
        .occurrences
        .iter()
        .any(|hit| usize::from(hit.range.start())
            == calls.find("$plain='save'").unwrap() + "$plain='".len()));
}
#[test]
fn dynamic_literal_method_names_have_truthful_host_ranges_and_never_become_rename_edits() {
    let declarations = "<?php namespace App; class A {function save(){}}";
    let calls = r#"<?php namespace App; function refs(A $a,$unknown){$method="s\x61ve";$a->$method();$cb=[$unknown,"s\x61ve"]; }"#;
    let f = Fixture::new(&[("/p/a.php", declarations), ("/p/calls.php", calls)]);
    let symbol = f.symbol("/p/a.php", "save");
    let confirmed = occurrences(
        &f.ws(),
        &symbol,
        Search {
            docs: true,
            strings: true,
            text: false,
        },
    );
    assert!(!confirmed
        .iter()
        .any(|hit| hit.path == Path::new("/p/calls.php")));
    let potential = potential_references(&f.ws(), &symbol, &CancellationToken::new());
    assert!(
        potential
            .occurrences
            .iter()
            .any(|hit| f.snippet(hit) == "$method"
                && hit.reason == PotentialReason::DynamicMethodName)
    );
    assert!(potential
        .occurrences
        .iter()
        .any(|hit| f.snippet(hit) == r#"s\x61ve"# && hit.kind == OccurrenceKind::String));
}
#[test]
fn all_union_targets_in_one_inheritance_family_remain_confirmed() {
    let declarations = "<?php namespace App; class A {function save(){}} class Child extends A {}";
    let calls = "<?php namespace App; function refs(A|Child $value){$value->save();}";
    let f = Fixture::new(&[("/p/a.php", declarations), ("/p/calls.php", calls)]);
    let symbol = f.symbol("/p/a.php", "save");
    assert!(occurrences(&f.ws(), &symbol, Search::default())
        .iter()
        .any(|hit| hit.path == Path::new("/p/calls.php")));
    assert!(
        potential_references(&f.ws(), &symbol, &CancellationToken::new())
            .occurrences
            .is_empty()
    );
}
#[test]
fn trait_and_anonymous_member_identities_do_not_merge_same_named_declarations() {
    let source="<?php trait Commands {function save(){}} class A {use Commands;} $first=new class {function save(){}}; $second=new class {function save(){}}; $first->save();$second->save(); function unknown($receiver){$receiver->save();}";
    let f = Fixture::new(&[("/p/a.php", source)]);
    let offset = source.find("$first=new class {function save").unwrap()
        + "$first=new class {function ".len();
    let symbol = symbol_at(
        &f.ws(),
        Path::new("/p/a.php"),
        TextSize::from(offset as u32),
        true,
    )
    .unwrap();
    let confirmed = occurrences(&f.ws(), &symbol, Search::default());
    assert!(confirmed
        .iter()
        .any(|hit| usize::from(hit.range.start()) == source.find("$first->save").unwrap() + 8));
    assert!(!confirmed
        .iter()
        .any(|hit| usize::from(hit.range.start()) == source.find("$second->save").unwrap() + 9));
    assert_eq!(
        potential_references(&f.ws(), &symbol, &CancellationToken::new())
            .occurrences
            .len(),
        1
    );
}
#[test]
fn bounded_dynamic_function_and_class_names_are_read_only_candidates() {
    let source = r#"<?php namespace App; function run(){} class Target{} $callback='App\\run';$callback();$class='App\\Target';new $class();"#;
    let f = Fixture::new(&[("/p/a.php", source)]);
    for (needle, expected) in [("run(){}", "$callback"), ("Target{}", "$class")] {
        let symbol = f.symbol("/p/a.php", needle);
        let potential = potential_references(&f.ws(), &symbol, &CancellationToken::new());
        assert!(potential
            .occurrences
            .iter()
            .any(|hit| f.snippet(hit) == expected));
    }
}
#[test]
fn cancellation_bad_syntax_and_source_budgets_report_partial_without_claiming_complete_results() {
    let f = Fixture::new(&[
        ("/p/a.php", "<?php class A {function save(){}}"),
        ("/p/bad.php", "<?php $x->save(;"),
    ]);
    let symbol = f.symbol("/p/a.php", "save");
    assert!(potential_references(&f.ws(), &symbol, &CancellationToken::new()).partial);
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = potential_references(&f.ws(), &symbol, &token);
    assert!(cancelled.partial && cancelled.occurrences.is_empty());
    let huge = format!("<?php {}", " ".repeat(2 * 1024 * 1024));
    let f = Fixture::new(&[
        ("/p/a.php", "<?php class A {function save(){}}"),
        ("/p/huge.php", &huge),
    ]);
    let symbol = f.symbol("/p/a.php", "save");
    assert!(potential_references(&f.ws(), &symbol, &CancellationToken::new()).partial);
}

#[test]
fn rename_edits_only_confirmed_references_even_when_potential_results_are_requested() {
    let declaration =
        "<?php namespace App; class A {function save(){}} class B {function save(){}}";
    let calls="<?php namespace App; function refs(A $known,A|B $either,$unknown){$known->save();$either->save();$unknown->save();$cb=[$unknown,'save'];}";
    let f = Fixture::new(&[("/p/a.php", declaration), ("/p/calls.php", calls)]);
    let symbol = f.symbol("/p/a.php", "save");
    assert_eq!(
        potential_references(&f.ws(), &symbol, &CancellationToken::new())
            .occurrences
            .len(),
        3
    );
    let plan = super::super::rename::rename_symbol(
        &f.ws(),
        &symbol,
        "renamed",
        super::super::rename::RenameOptions {
            in_strings: true,
            rename_file: false,
            ..Default::default()
        },
    )
    .unwrap();
    let after = super::super::apply_edits(calls, &plan.edits_for(Path::new("/p/calls.php")));
    assert!(after.contains("$known->renamed()"));
    assert!(after.contains("$either->save()"));
    assert!(after.contains("$unknown->save()"));
    assert!(after.contains("[$unknown,'save']"));
}
