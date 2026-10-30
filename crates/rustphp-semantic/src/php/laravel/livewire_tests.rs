use super::*;
use crate::php::{blade::Session, db::MemorySource};
use std::sync::Arc;
const VIEW: &str = "/app/resources/views/livewire/counter.blade.php";
const COMPONENT: &str = "/app/app/Livewire/Counter.php";
fn database(source: &str, host: &str) -> (Arc<MemorySource>, PhpDb, Vec<PathBuf>) {
    let memory = Arc::new(MemorySource::new());
    memory.insert(COMPONENT, source);
    memory.insert(VIEW, host);
    let db = PhpDb::new(memory.clone());
    (memory, db, vec![PathBuf::from(COMPONENT)])
}
fn project<'a>(db: &'a PhpDb, files: &'a [PathBuf]) -> LivewireProject<'a> {
    LivewireProject {
        db,
        root: Path::new("/app"),
        php_files: files,
        cancellation: None,
    }
}
fn context(db: &PhpDb, files: &[PathBuf]) -> ComponentContext {
    project(db, files)
        .component_context(Path::new(VIEW))
        .unwrap()
}
const SOURCE: &str = r#"<?php namespace App\Livewire;use Livewire\Component;use Livewire\Attributes\{Locked,Computed};class Counter extends Component{public string $title='';#[Locked] public int $id;public readonly string $immutable;protected string $secret;public static string $shared;public function save(int $id=0):void{}public function updatedTitle():void{}public function mount():void{}protected function hidden():void{}#[Computed]public function total():int{return 1;}public function render(){return view('livewire.counter',['answer'=>42]);}}"#;
#[test]
fn public_state_actions_computed_and_real_locations() {
    let (_, db, files) = database(SOURCE, "");
    let ctx = context(&db, &files);
    assert!(ctx.properties.contains_key("title"));
    assert!(!ctx.properties.contains_key("secret"));
    assert!(!ctx.properties.contains_key("shared"));
    assert!(!ctx.properties["id"].writable);
    assert!(!ctx.properties["immutable"].writable);
    assert!(ctx.actions.contains_key("save"));
    assert!(!ctx.actions.contains_key("mount"));
    assert!(!ctx.actions.contains_key("updatedTitle"));
    assert!(!ctx.actions.contains_key("total"));
    assert!(ctx.computed.contains_key("total"));
    assert!(!ctx.bindings().iter().any(|(n, _)| n == "total"));
    assert_eq!(ctx.view_bindings["answer"].ty, PhpType::IntLiteral(42));
    assert_eq!(&SOURCE[ctx.actions["save"].location.range], "save");
}
#[test]
fn model_modifiers_actions_and_navigation() {
    let (_, db, files) = database(SOURCE, "");
    let ctx = context(&db, &files);
    let p = project(&db, &files);
    let text = r#"<input wire:model.live.debounce.150ms="ti"><button wire:click.prevent="sa(1)">"#;
    let at = text.find("ti\"").unwrap() + 2;
    let c = complete(&p, &ctx, text, at).unwrap();
    assert_eq!(
        c.items.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["title"]
    );
    let at = text.find("sa(").unwrap() + 2;
    assert_eq!(complete(&p, &ctx, text, at).unwrap().items[0].name, "save");
    let text = r#"<button wire:click="save(1)">"#;
    let s = resolve_at(&p, &ctx, text, text.find("save").unwrap() + 2).unwrap();
    assert_eq!(&SOURCE[s.location.range], "save");
    let text = r#"<input wire:model="">"#;
    assert!(!complete(&p, &ctx, text, text.find("\"\"").unwrap() + 1)
        .unwrap()
        .items
        .iter()
        .any(|s| s.name == "id"));
}
#[test]
fn no_bindings_in_text_comments_scripts_raw_or_dynamic_blade() {
    for text in [
        r#"wire:click="save""#,
        r#"{{ '<b wire:click="save">' }}"#,
        r#"@php($html='<b wire:click="save">')"#,
        r#"<!-- <b wire:click="save"> -->"#,
        r#"{{-- <b wire:click="save"> --}}"#,
        r#"<script>const a='<b wire:click="save">';</script>"#,
        r#"@verbatim <b wire:click="save"> @endverbatim"#,
        r#"<b wire:click="{{ $handler }}save">"#,
    ] {
        let at = text.find("save").unwrap() + 2;
        assert!(queries_context(text, at).is_none(), "{text}");
    }
}
#[test]
fn unknown_render_does_not_guess_conventional_view() {
    let (_,db,files)=database("<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public function render(){return view($runtime);}}","");
    assert!(project(&db, &files)
        .component_context(Path::new(VIEW))
        .is_none());
}
#[test]
fn shared_view_distinct_components_is_ambiguous() {
    let (memory, db, mut files) = database(SOURCE, "");
    let other = "/app/app/Livewire/Other.php";
    memory.insert(other,"<?php namespace App\\Livewire;class Other extends \\Livewire\\Component{public function render(){return view('livewire.counter');}}");
    files.push(other.into());
    assert!(project(&db, &files)
        .component_context(Path::new(VIEW))
        .is_none());
}
#[test]
fn inherited_state_and_actions_exclude_base_component_implementation() {
    let (memory, db, mut files) = database(
        "<?php namespace App\\Livewire;class Counter extends Base{}",
        "",
    );
    let base = "/app/app/Livewire/Base.php";
    memory.insert(base,"<?php namespace App\\Livewire;abstract class Base extends \\Livewire\\Component{public string $title;public function save():void{}}");
    files.push(base.into());
    let ctx = context(&db, &files);
    assert!(ctx.properties.contains_key("title"));
    assert!(ctx.actions.contains_key("save"));
    assert_eq!(ctx.actions["save"].location.path, Path::new(base));
}
#[test]
fn typed_form_paths_and_literal_state_helpers() {
    let (memory,db,files)=database("<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public \\App\\Form $form;}","");
    memory.insert("/app/Form.php","<?php namespace App;class Form{public string $email;private string $secret;public readonly string $id;}");
    let ctx = context(&db, &files);
    let p = project(&db, &files);
    let text = r#"<input wire:model="form.">"#;
    let at = text.find("form.").unwrap() + 5;
    let c = complete(&p, &ctx, text, at).unwrap();
    assert_eq!(
        c.items.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["email"]
    );
    let text = r#"<button wire:click="$set('form.em', 'x')">"#;
    let at = text.find("form.em").unwrap() + 7;
    assert_eq!(complete(&p, &ctx, text, at).unwrap().items[0].name, "email");
}
#[test]
fn alpine_wire_paths_but_not_arbitrary_javascript() {
    let (_, db, files) = database(SOURCE, "");
    let ctx = context(&db, &files);
    let p = project(&db, &files);
    let text = r#"<button x-on:click="$wire.sa()">"#;
    assert_eq!(
        complete(&p, &ctx, text, text.find("sa()").unwrap() + 2)
            .unwrap()
            .items[0]
            .name,
        "save"
    );
    let text = r#"<button x-on:click="save()">"#;
    assert!(complete(&p, &ctx, text, text.find("save").unwrap() + 2).is_none());
}
#[test]
fn fresh_overlay_changes_members_and_view_ownership() {
    let (_, db, files) = database(SOURCE, "");
    assert!(context(&db, &files).properties.contains_key("title"));
    db.set_overlay(Path::new(COMPONENT),"<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public string $fresh;}");
    let ctx = context(&db, &files);
    assert!(!ctx.properties.contains_key("title"));
    assert!(ctx.properties.contains_key("fresh"));
    db.set_overlay(Path::new(COMPONENT),"<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public function render(){return view('other');}}");
    assert!(project(&db, &files)
        .component_context(Path::new(VIEW))
        .is_none());
}
#[test]
fn configured_namespace_and_view_root_are_literal_only() {
    let(memory,db,files)=database("<?php namespace App\\Widgets;class Counter extends \\Livewire\\Component{public string $title;}","");
    memory.insert(
        "/app/config/livewire.php",
        "<?php return ['class_namespace'=>'App\\\\Widgets','view_path'=>resource_path('custom')];",
    );
    let p = project(&db, &files);
    assert!(p
        .component_context(Path::new("/app/resources/custom/counter.blade.php"))
        .is_some());
    memory.insert(
        "/app/config/livewire.php",
        "<?php return ['class_namespace'=>env('LIVEWIRE_NAMESPACE')];",
    );
    assert!(p.component_context(Path::new(VIEW)).is_none());
}
#[test]
fn anonymous_component_has_physical_member_identity_and_no_fake_fqn() {
    let host = r#"<?php use Livewire\Component;use Livewire\Attributes\Computed;new class extends Component{public string $title='';#[Computed]public function total():int{return 1;}public function save():void{}};?><input wire:model="title">"#;
    let (_, db, files) = database("<?php", host);
    let ctx = context(&db, &files);
    assert!(ctx.class.is_empty());
    assert!(ctx.actions.contains_key("save"));
    assert!(ctx.computed.contains_key("total"));
    assert_eq!(&host[ctx.properties["title"].location.range], "$title");
    assert!(matches!(
        ctx.bindings()
            .into_iter()
            .find(|(n, _)| n == "this")
            .unwrap()
            .1,
        PhpType::ObjectShape(_)
    ));
}
#[test]
fn context_seeding_preserves_every_host_mapping_and_refuses_generated_edits() {
    let host = "{{ $title }} @inject('service', 'App\\Service') {{ $this->total }}";
    let (memory, db, files) = database(SOURCE, host);
    let ctx = context(&db, &files);
    let mut session = Session::new(memory, Path::new(VIEW), host, &[], vec![], None).unwrap();
    let old = session.projection.clone();
    session.seed_context(&ctx.bindings());
    session.db.add_extension(computed_extension(&ctx));
    for old in old.segments {
        let host_start = old.host.start();
        let php = session.offset(host_start).unwrap();
        assert_eq!(session.projection.php_to_host(php), Some(host_start));
        assert_eq!(
            &host[old.host],
            &session.projection.text[session
                .projection
                .segments
                .iter()
                .find(|s| s.host == old.host)
                .unwrap()
                .php]
        );
    }
    assert!(session.projection.host_range(range(6, 10)).is_none());
    assert_eq!(
        session.type_at(TextSize::new(host.find("$title").unwrap() as u32 + 2)),
        Some(PhpType::String)
    );
    let generated = (range(6, 10), "x".to_string());
    assert!(session.edits(&[generated]).is_none());
}
#[test]
fn cancellation_refuses_partial_context() {
    let (_, db, files) = database(SOURCE, "");
    let token = CancellationToken::new();
    token.cancel();
    let p = LivewireProject {
        db: &db,
        root: Path::new("/app"),
        php_files: &files,
        cancellation: Some(&token),
    };
    assert!(p.component_context(Path::new(VIEW)).is_none());
}

#[test]
fn computed_and_action_this_references_use_backing_declarations_only_in_render_scope() {
    let host = "{{ $this->total }} {{ $this->save() }}";
    let (_, db, files) = database(SOURCE, host);
    let ctx = context(&db, &files);
    let s = this_symbol_at(&ctx, host, host.find("total").unwrap() + 2).unwrap();
    assert_eq!(&SOURCE[s.location.range], "total");
    assert!(this_symbol_at(
        &ctx,
        "@php function unrelated(){ $this->total; } @endphp",
        43
    )
    .is_none());
}
#[test]
fn unicode_and_javascript_literal_text_are_not_wire_expressions() {
    let (_, db, files) = database(SOURCE, "");
    let ctx = context(&db, &files);
    let p = project(&db, &files);
    let host = "<p>日本語</p><input wire:model=\"ti\">";
    let offset = host.find("ti\"").unwrap() + 2;
    assert_eq!(
        complete(&p, &ctx, host, offset).unwrap().items[0].name,
        "title"
    );
    let host = r#"<button x-on:click="'plain text $wire.save'">"#;
    assert!(queries_context(host, host.find("save").unwrap() + 2).is_none());
}
#[test]
fn unresolved_or_local_attributes_do_not_hide_real_state() {
    let source="<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{#[Locked] public string $title;}";
    let (_, db, files) = database(source, "");
    assert!(context(&db, &files).properties["title"].writable);
}
#[test]
fn literal_render_named_arguments_and_view_data_do_not_guess_dynamic_overrides() {
    let source="<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public function render(){return view(data:['label'=>'hello'],view:'livewire.counter');}}";
    let (memory, db, files) = database(source, "");
    assert!(context(&db, &files).view_bindings.contains_key("label"));
    memory.insert(
        "/app/config/view.php",
        "<?php return ['paths'=>[env('CUSTOM_VIEWS',resource_path('views'))]];",
    );
    assert!(project(&db, &files)
        .component_context(Path::new(VIEW))
        .is_none());
}
#[test]
fn phpdoc_virtual_members_are_not_hydratable_state_or_actions() {
    let source="<?php namespace App\\Livewire;/** @property string $imaginary\n * @method void invented() */class Counter extends \\Livewire\\Component{public string $title;}";
    let (_, db, files) = database(source, "");
    let ctx = context(&db, &files);
    assert!(!ctx.properties.contains_key("imaginary"));
    assert!(!ctx.actions.contains_key("invented"));
}

#[test]
fn registered_provider_alias_controls_default_view_without_executing_provider() {
    let(memory,db,mut files)=database("<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public string $title;}","");
    let provider = "/app/app/Providers/AppServiceProvider.php";
    memory.insert(provider,"<?php namespace App\\Providers;use Livewire\\Livewire;use App\\Livewire\\Counter;class AppServiceProvider extends \\Illuminate\\Support\\ServiceProvider{public function boot(){Livewire::component('custom.counter',Counter::class);}}");
    files.push(provider.into());
    memory.insert(
        "/app/bootstrap/providers.php",
        "<?php return [App\\Providers\\AppServiceProvider::class];",
    );
    let p = project(&db, &files);
    assert!(p.component_context(Path::new(VIEW)).is_none());
    assert!(p
        .component_context(Path::new(
            "/app/resources/views/livewire/custom/counter.blade.php"
        ))
        .is_some());
    memory.insert(provider,"<?php namespace App\\Providers;class AppServiceProvider extends \\Illuminate\\Support\\ServiceProvider{public function boot(){if($dynamic){\\Livewire\\Livewire::component('custom.counter',\\App\\Livewire\\Counter::class);}}}");
    assert!(p.component_context(Path::new(VIEW)).is_none());
}
#[test]
fn public_component_properties_override_duplicate_explicit_view_data() {
    let source="<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public string $title;public function render(){return view('livewire.counter',['title'=>42]);}}";
    let (_, db, files) = database(source, "");
    let ctx = context(&db, &files);
    assert_eq!(
        ctx.bindings()
            .into_iter()
            .find(|(n, _)| n == "title")
            .unwrap()
            .1,
        PhpType::String
    );
    assert_eq!(
        &source[ctx.variable("title").unwrap().location.range],
        "$title"
    );
}

#[test]
fn registered_provider_parent_edges_and_anonymous_parent_aliases_are_physical() {
    let host = r#"<?php use Livewire\Component as BaseComponent;new class extends BaseComponent { public int $count=0;public function save():void{} }; ?>"#;
    let (memory, db, mut files) = database("<?php", host);
    let ctx = context(&db, &files);
    assert_eq!(&host[ctx.properties["count"].location.range], "$count");
    assert_eq!(&host[ctx.actions["save"].location.range], "save");

    memory.insert(COMPONENT, "<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public string $title;}");
    memory.insert(VIEW, "");
    let base = "/app/app/Providers/BaseProvider.php";
    let provider = "/app/app/Providers/ChildProvider.php";
    memory.insert(base, "<?php namespace App\\Providers;class BaseProvider extends \\Illuminate\\Support\\ServiceProvider{}");
    memory.insert(provider, "<?php namespace App\\Providers;class ChildProvider extends BaseProvider{public function boot(){\\Livewire\\Livewire::component('custom.counter',\\App\\Livewire\\Counter::class);}}");
    files.extend([base.into(), provider.into()]);
    memory.insert(
        "/app/bootstrap/providers.php",
        "<?php return [App\\Providers\\ChildProvider::class];",
    );
    let p = project(&db, &files);
    let custom = Path::new("/app/resources/views/livewire/custom/counter.blade.php");
    assert!(p.component_context(Path::new(VIEW)).is_none());
    assert!(p.component_context(custom).is_some());
    // An unrelated parent must not gain provider authority through a similar
    // name; changing the captured parent invalidates the registration proof.
    memory.insert(
        base,
        "<?php namespace App\\Providers;class BaseProvider extends \\Other\\ServiceProvider{}",
    );
    assert!(p.component_context(custom).is_none());
    assert!(p.component_context(Path::new(VIEW)).is_some());
}
