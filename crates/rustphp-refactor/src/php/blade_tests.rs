use super::*;
use crate::php::{apply_edits, occurrences::OccurrenceKind};
use rustphp_semantic::php::MemorySource;
struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
    texts: BTreeMap<PathBuf, String>,
}
impl Fixture {
    fn new(input: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        let mut texts = BTreeMap::new();
        for (path, text) in input {
            source.insert(*path, text);
            texts.insert(PathBuf::from(path), text.to_string());
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: texts.keys().cloned().collect(),
            texts,
        }
    }
    fn view(&self) -> Workspace {
        Workspace::capture(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            &[],
            Vec::new(),
            None,
        )
        .unwrap()
    }
    fn after(&self, plan: &PhpRefactoring, path: &str) -> String {
        apply_edits(
            &self.texts[Path::new(path)],
            &plan.edits_for(Path::new(path)),
        )
    }
}
fn at(source: &str, needle: &str) -> TextSize {
    TextSize::new(source.find(needle).unwrap() as u32)
}
#[test]
fn php_origin_member_rename_and_usages_include_real_blade_references_only() {
    let php = "<?php namespace App;class User{public function greet():string{return '';}}";
    let blade = "<p>greet remains text</p>@php $user=new \\App\\User; @endphp{{ $user->greet() }}";
    let other = "@php $u=new \\App\\User; @endphp{!! $u->greet() !!}";
    let fixture = Fixture::new(&[
        ("/p/User.php", php),
        ("/p/a.blade.php", blade),
        ("/p/b.blade.php", other),
    ]);
    let view = fixture.view();
    let (_, found) = view
        .occurrences(
            Path::new("/p/User.php"),
            at(php, "greet"),
            Search {
                docs: true,
                strings: true,
                text: false,
            },
        )
        .unwrap();
    assert_eq!(found.len(), 3);
    assert!(found
        .iter()
        .any(|o| o.path == Path::new("/p/a.blade.php") && &blade[o.range] == "greet"));
    let checked = view
        .rename(
            Path::new("/p/User.php"),
            at(php, "greet"),
            "welcome",
            RenameOptions::default(),
        )
        .unwrap();
    assert_eq!(
        fixture.after(&checked.plan, "/p/a.blade.php"),
        blade.replace("->greet()", "->welcome()")
    );
    assert!(fixture
        .after(&checked.plan, "/p/b.blade.php")
        .contains("->welcome()"));
    assert_eq!(
        checked.inputs[Path::new("/p/a.blade.php")].as_deref(),
        Some(blade)
    );
    assert_eq!(
        fixture
            .db
            .text(Path::new("/p/a.blade.php"))
            .unwrap()
            .as_ref(),
        blade
    );
}
#[test]
fn blade_origin_local_rename_maps_scope_identity_and_keeps_other_templates_separate() {
    let first = "<p>$value</p>@php $value=1; @endphp {{ $value }} {!! $value !!}";
    let other = "@php $value=2; @endphp {{ $value }}";
    let fixture = Fixture::new(&[("/p/a.blade.php", first), ("/p/b.blade.php", other)]);
    let view = fixture.view();
    let caret = at(first, "$value=1");
    let target = view.target(Path::new("/p/a.blade.php"), caret).unwrap();
    let Symbol::Variable { scopes, .. } = target.symbol else {
        panic!("local")
    };
    assert_eq!(
        scopes,
        [TextRange::new(
            TextSize::new(0),
            TextSize::new(first.len() as u32)
        )]
    );
    let checked = view
        .rename(
            Path::new("/p/a.blade.php"),
            caret,
            "count",
            RenameOptions::default(),
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert!(after.starts_with("<p>$value</p>"));
    assert_eq!(after.matches("$count").count(), 3);
    assert!(checked
        .plan
        .edits_for(Path::new("/p/b.blade.php"))
        .is_empty());
}
#[test]
fn import_and_service_class_words_map_without_wrapper_or_duplicate_edits() {
    let php = "<?php namespace App;class User{}";
    let blade = "@use('App\\User','Person') @inject('user','App\\User') {{ new Person }}";
    let fixture = Fixture::new(&[("/p/User.php", php), ("/p/a.blade.php", blade)]);
    let view = fixture.view();
    let options = RenameOptions {
        rename_file: false,
        ..Default::default()
    };
    let checked = view
        .rename(
            Path::new("/p/User.php"),
            at(php, "User{}"),
            "Account",
            options,
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert!(after.contains("@use('App\\Account','Person')"), "{after}");
    assert!(after.contains("@inject('user','App\\Account')"), "{after}");
    assert!(
        after.contains("new Person"),
        "Alias usage remains bound through the directive"
    );
    let (_, found) = view
        .occurrences(
            Path::new("/p/User.php"),
            at(php, "User{}"),
            Search {
                docs: true,
                strings: true,
                text: false,
            },
        )
        .unwrap();
    let mut unique = std::collections::BTreeSet::new();
    assert!(found
        .iter()
        .all(|o| unique.insert((o.path.clone(), o.range.start(), o.range.end()))));
    assert!(found.iter().any(|o| o.kind == OccurrenceKind::Import));
}
#[test]
fn wrapper_crossing_edits_refuse_the_entire_plan_and_cancellation_is_bounded() {
    let blade = "{{ $a }}text{{ $b }}";
    let fixture = Fixture::new(&[("/p/a.blade.php", blade)]);
    let view = fixture.view();
    let projection = &view.projections[Path::new("/p/a.blade.php")];
    let range = TextRange::new(
        projection.host_to_php(at(blade, "$a")).unwrap(),
        projection.host_to_php(at(blade, "$b")).unwrap(),
    );
    let plan = PhpRefactoring {
        title: "unsafe".into(),
        ops: vec![FileOp::Edit(
            PathBuf::from("/p/a.blade.php"),
            vec![(range, "bad".into())],
        )],
        warnings: Vec::new(),
    };
    assert!(view.map_plan(plan).is_err());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(Workspace::capture(&view.ws(), &[], Vec::new(), Some(&cancel)).is_err());
}

#[test]
fn explicit_same_spelling_class_and_function_aliases_remain_bound_after_target_rename() {
    let php = "<?php namespace App;class User{} function greet():string{return '';}";
    let host =
        "@use('App\\User','User') @use(function App\\greet,'greet') {{ new User }} {{ greet() }}";
    let fixture = Fixture::new(&[("/p/User.php", php), ("/p/a.blade.php", host)]);
    let view = fixture.view();
    let options = RenameOptions {
        rename_file: false,
        in_comments: false,
        ..Default::default()
    };
    let checked = view
        .rename(
            Path::new("/p/User.php"),
            at(php, "User{}"),
            "Account",
            options,
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert!(after.contains("@use('App\\Account','User')"), "{after}");
    assert!(after.contains("new User"), "{after}");
    let checked = view
        .rename(
            Path::new("/p/User.php"),
            at(php, "greet()"),
            "welcome",
            options,
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert!(
        after.contains("@use(function App\\welcome,'greet')"),
        "{after}"
    );
    assert!(after.contains("{{ greet() }}"), "{after}");
}

#[test]
fn copied_annotation_and_proven_service_binding_names_follow_variable_rename() {
    let host = "@php $user=1; /** @var int $user */ @endphp {{ $user }}";
    let fixture = Fixture::new(&[("/p/a.blade.php", host)]);
    let view = fixture.view();
    let checked = view
        .rename(
            Path::new("/p/a.blade.php"),
            at(host, "$user=1"),
            "count",
            Default::default(),
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert_eq!(after.matches("$count").count(), 3, "{after}");
    let host = "@inject('user','App\\User') {{ $user }}";
    let fixture = Fixture::new(&[
        ("/p/User.php", "<?php namespace App;class User{}"),
        ("/p/a.blade.php", host),
    ]);
    let view = fixture.view();
    let checked = view
        .rename(
            Path::new("/p/a.blade.php"),
            at(host, "$user }}"),
            "account",
            Default::default(),
        )
        .unwrap();
    let after = fixture.after(&checked.plan, "/p/a.blade.php");
    assert!(
        after.contains("@inject('account','App\\User') {{ $account }}"),
        "{after}"
    );
}

#[test]
fn service_binding_direct_selection_and_uses_keep_quotes_and_other_templates() {
    let host = "@inject(\"metrics\",'App\\User') {{ $metrics }} @php $copy=$metrics; @endphp";
    let other = "@inject('metrics','App\\User') {{ $metrics }}";
    let fixture = Fixture::new(&[
        ("/p/User.php", "<?php namespace App;class User{}"),
        ("/p/a.blade.php", host),
        ("/p/b.blade.php", other),
    ]);
    let view = fixture.view();
    for caret in [at(host, "metrics\""), at(host, "$metrics }}")] {
        let checked = view
            .rename(
                Path::new("/p/a.blade.php"),
                caret,
                "$account",
                Default::default(),
            )
            .unwrap();
        let after = fixture.after(&checked.plan, "/p/a.blade.php");
        assert_eq!(
            after,
            "@inject(\"account\",'App\\User') {{ $account }} @php $copy=$account; @endphp"
        );
        assert!(checked
            .plan
            .edits_for(Path::new("/p/b.blade.php"))
            .is_empty());
        assert_eq!(
            checked.inputs[Path::new("/p/a.blade.php")].as_deref(),
            Some(host)
        );
    }
}

#[test]
fn unproven_service_names_and_nonvariable_binding_edits_refuse_atomically() {
    for host in [
        "@inject(\"us\\x65r\",'App\\User') {{ $user }}",
        "@inject($dynamic,'App\\User') {{ $user }}",
        "@inject(('user'),'App\\User') {{ $user }}",
    ] {
        let fixture = Fixture::new(&[("/p/a.blade.php", host)]);
        let view = fixture.view();
        assert!(view
            .rename(
                Path::new("/p/a.blade.php"),
                at(host, "$user }}"),
                "account",
                Default::default()
            )
            .is_err());
    }
    let host = "@inject('user', resolve_service()) {{ $user }}";
    let fixture = Fixture::new(&[("/p/a.blade.php", host)]);
    let view = fixture.view();
    let binding = view.projections[Path::new("/p/a.blade.php")]
        .service_bindings
        .last()
        .unwrap();
    for invalid in ["account", "$bad-name", "$this", "$$dynamic"] {
        let plan = PhpRefactoring {
            title: "invalid".into(),
            ops: vec![FileOp::Edit(
                PathBuf::from("/p/a.blade.php"),
                vec![(binding.php, invalid.into())],
            )],
            warnings: Vec::new(),
        };
        assert!(view.map_plan(plan).is_err(), "{invalid}");
    }
    assert!(view
        .rename(
            Path::new("/p/a.blade.php"),
            at(host, "user'"),
            "account",
            Default::default()
        )
        .unwrap()
        .plan
        .edits_for(Path::new("/p/a.blade.php"))
        .iter()
        .any(|(range, text)| &host[*range] == "user" && text == "account"));
}

#[test]
fn configured_argument_rename_preserves_literal_payload_and_checked_host_bytes() {
    let php = "<?php class User { public function greet(){} }";
    let blade = "@php($user = new User) @invoke($user->greet()) @literal($user->greet())";
    let fixture = Fixture::new(&[("/p/User.php", php), ("/p/a.blade.php", blade)]);
    let custom = vec![
        rustphp_syntax::blade::CustomDirective {
            name: "invoke".into(),
            ..Default::default()
        },
        rustphp_syntax::blade::CustomDirective {
            name: "literal".into(),
            php_arguments: false,
            ..Default::default()
        },
    ];
    let view = Workspace::capture_with_directives(
        &PhpWorkspace {
            db: &fixture.db,
            files: &fixture.files,
            roots: &[],
        },
        &[],
        Vec::new(),
        &custom,
        None,
    )
    .unwrap();
    let checked = view
        .rename(
            Path::new("/p/User.php"),
            at(php, "greet"),
            "welcome",
            RenameOptions::default(),
        )
        .unwrap();
    assert_eq!(
        fixture.after(&checked.plan, "/p/a.blade.php"),
        "@php($user = new User) @invoke($user->welcome()) @literal($user->greet())"
    );
    assert_eq!(
        checked.inputs[Path::new("/p/a.blade.php")].as_deref(),
        Some(blade)
    );
}
