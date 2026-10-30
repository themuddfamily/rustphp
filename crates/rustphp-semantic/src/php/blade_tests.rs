use super::super::{completion::CompletionOptions, db::MemorySource, MemberKind};
use super::*;
const MODEL:&str="<?php namespace App; /** A user. */ class User {public string $name; /** Greet somebody. */ public function greet(int $count, string $suffix='!'): string {return '';}}";
fn session(host: &str) -> Session {
    let source = MemorySource::new();
    source.insert("/p/User.php", MODEL);
    Session::new(
        Arc::new(source),
        Path::new("/p/view.blade.php"),
        host,
        &[],
        Vec::new(),
        None,
    )
    .unwrap()
}
fn at(host: &str, needle: &str) -> TextSize {
    TextSize::new(host.find(needle).unwrap() as u32)
}
#[test]
fn cross_fragment_loops_aliases_and_native_member_completion() {
    let host="@use('App\\User', 'Person')\r\n@php $users=[new Person]; @endphp\r\n@foreach($users as $user)\r\n{{ $user->na }}\r\n@endforeach";
    let view = session(host);
    let caret = at(host, "na }}") + TextSize::new(2);
    let result = view
        .completion(caret, &CompletionOptions::default())
        .unwrap();
    let member = result
        .items
        .iter()
        .find(|item| item.label == "name")
        .unwrap();
    assert_eq!(member.detail, "string");
    assert_eq!(&host[TextRange::new(result.prefix_start, caret)], "na");
    assert!(result.imports.iter().all(Option::is_none));
    assert_eq!(
        view.db
            .member(&PhpType::named("App\\User"), MemberKind::Property, "name")
            .unwrap()
            .ty,
        PhpType::String
    );
}
#[test]
fn documentation_signature_and_definitions_use_project_declarations() {
    let host = "@php $user=new \\App\\User; @endphp <b>{{ $user->greet(3) }}</b>";
    let view = session(host);
    let caret = at(host, "greet(3)");
    let doc = view.documentation(caret).unwrap();
    assert!(doc.contents.contains("Greet somebody"));
    let location = view
        .resolve(caret)
        .unwrap()
        .location()
        .and_then(|location| view.location(location))
        .unwrap();
    assert_eq!(location.path, Path::new("/p/User.php"));
    let (call, help) = view.signature(caret + TextSize::new(6)).unwrap();
    assert_eq!(usize::from(call), host.find("$user->greet").unwrap());
    assert!(help.label.contains("count"));
    let token = view.token_start(caret).unwrap();
    assert_eq!(token, caret);
}
#[test]
fn isolated_snapshots_read_unsaved_php_without_mutating_shared_host() {
    let source = Arc::new(MemorySource::new());
    source.insert("/p/User.php", MODEL);
    let base = PhpDb::new(source.clone());
    let host = "@php $user=new \\App\\User; @endphp {{ $user->edited }}";
    base.set_overlay("/p/view.blade.php", host);
    let overlays = vec![(
        PathBuf::from("/p/User.php"),
        "<?php namespace App;class User {public int $edited;}".into(),
    )];
    let view = Session::new(
        base.source().clone(),
        Path::new("/p/view.blade.php"),
        host,
        &overlays,
        Vec::new(),
        None,
    )
    .unwrap();
    assert_eq!(view.type_at(at(host, "edited")).unwrap(), PhpType::Int);
    assert_eq!(
        base.text(Path::new("/p/view.blade.php")).unwrap().as_ref(),
        host
    );
    assert!(base
        .member(&PhpType::named("App\\User"), MemberKind::Property, "edited")
        .is_none());
}
#[test]
fn native_fixes_cannot_cross_generated_or_foreign_fragments() {
    let host = "{{ $one }}<p>hi</p>{!! $two !!}";
    let view = session(host);
    let first = view.offset(at(host, "$one")).unwrap();
    let second = view.offset(at(host, "$two")).unwrap();
    assert!(view
        .edits(&[(TextRange::new(first, second), "bad".into())])
        .is_none());
    assert!(view
        .edits(&[(TextRange::empty(TextSize::new(0)), "use Bad;".into())])
        .is_none());
    assert_eq!(
        view.edits(&[(
            TextRange::new(first, first + TextSize::new(4)),
            "$renamed".into()
        )])
        .unwrap()[0]
            .0,
        TextRange::new(at(host, "$one"), at(host, "$one") + TextSize::new(4))
    );
}
#[test]
fn renderer_annotations_service_injection_and_branches_keep_types() {
    for host in [
        "{{-- @var \\App\\User $user --}}{{ $user->name }}",
        "@inject('user','App\\User'){{ $user->name }}",
        "@php $user=new \\App\\User; @endphp @if($user!==null){{ $user->name }}@else none @endif",
    ] {
        let view = session(host);
        assert_eq!(
            view.type_at(at(host, "name")).unwrap(),
            PhpType::String,
            "{}",
            view.projection.text
        );
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(Session::new(
        Arc::new(MemorySource::new()),
        Path::new("/p/x.blade.php"),
        "{{ $x }}",
        &[],
        Vec::new(),
        Some(&cancel)
    )
    .is_none());
}

#[test]
fn configured_directives_keep_native_cross_fragment_types_and_exact_completion_ranges() {
    let source = MemorySource::new();
    source.insert("/p/User.php", MODEL);
    let host =
        "@php($user = new \\App\\User) @approved($user) {{ $user->na }} @done @literal($hidden)";
    let custom = vec![
        rustphp_syntax::blade::CustomDirective {
            name: "approved".into(),
            end: Some("done".into()),
            ..Default::default()
        },
        rustphp_syntax::blade::CustomDirective {
            name: "literal".into(),
            php_arguments: false,
            ..Default::default()
        },
    ];
    let view = Session::with_directives(
        Arc::new(source),
        Path::new("/p/a.blade.php"),
        host,
        &[],
        Vec::new(),
        &custom,
        None,
    )
    .unwrap();
    let caret = at(host, "na }}") + TextSize::new(2);
    let completion = view
        .completion(caret, &CompletionOptions::default())
        .unwrap();
    assert!(completion.items.iter().any(|item| item.label == "name"));
    assert_eq!(&host[TextRange::new(completion.prefix_start, caret)], "na");
    assert!(view.offset(at(host, "$hidden")).is_none());
}
