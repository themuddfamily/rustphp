use super::*;
use crate::php::db::MemorySource;
use std::sync::Arc;

fn with_project(php: &str, templates: &[(&str, &str)], run: impl FnOnce(&TwigProject<'_>)) {
    let source = Arc::new(MemorySource::new());
    let path = PathBuf::from("/project/app.php");
    source.insert(path.clone(), php);
    let db = PhpDb::new(source);
    let templates: Vec<_> = templates
        .iter()
        .map(|(p, t)| {
            (
                PathBuf::from(format!("/project/templates/{p}")),
                t.to_string(),
            )
        })
        .collect();
    run(&TwigProject {
        db: &db,
        php_files: &[path],
        templates: &templates,
        roots: &[PathBuf::from("/project/templates")],
        loader: None,
        cancellation: None,
    })
}
fn at(p: &TwigProject<'_>, name: &str, needle: &str) -> Vec<TwigSymbol> {
    let (path, text) = p
        .templates
        .iter()
        .find(|(path, _)| path.ends_with(name))
        .unwrap();
    let offset = text.find(needle).unwrap() + needle.len();
    complete(p, path, text, offset).unwrap().items
}
const MODEL: &str = r#"<?php
namespace App {
class User {
    public string $name;
    private string $secret;
    public function getEmail(): string { return ''; }
    public function isActive(): bool { return true; }
    public function manager(): User { return $this; }
    public function lookup(int $id): User { return $this; }
}
}
"#;
#[test]
fn annotations_getters_chains_visibility_and_method_arguments() {
    let text =
        r#"{# @var user \App\User #}{{ user. }} {{ user.manager(). }} {{ user.lookup(1). }}"#;
    with_project(MODEL, &[("page.twig", text)], |p| {
        let items = at(p, "page.twig", "{{ user.");
        assert!(items
            .iter()
            .any(|s| s.name == "name" && s.ty == PhpType::String));
        assert!(items
            .iter()
            .any(|s| s.name == "email" && s.locations.len() == 1));
        assert!(items.iter().any(|s| s.name == "active"));
        assert!(!items.iter().any(|s| s.name == "secret"));
        assert!(items.iter().any(|s| s.name == "lookup" && s.callable));
        assert!(at(p, "page.twig", "{{ user.manager().")
            .iter()
            .any(|s| s.name == "email"));
        assert!(at(p, "page.twig", "{{ user.lookup(1).")
            .iter()
            .any(|s| s.name == "name"));
        let (path, text) = &p.templates[0];
        let s = resolve_at(p, path, text, text.find("manager").unwrap() + 2).unwrap();
        assert_eq!(s.locations[0].path, Path::new("/project/app.php"));
    });
}
#[test]
fn render_context_from_real_controller_arguments_and_local_assignment() {
    let php=format!("{}\nnamespace Symfony\\Bundle\\FrameworkBundle\\Controller {{ class AbstractController {{}} }}\nnamespace App {{ class PageController extends \\Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController {{ function page(User $user) {{ $data=['person'=>$user]; return $this->render('page.twig',$data); }} }} }}",MODEL);
    let text = "{% set alias = person %}{{ alias. }}";
    with_project(&php, &[("page.twig", text)], |p| {
        assert!(at(p, "page.twig", "{{ alias.")
            .iter()
            .any(|s| s.name == "email"))
    });
}
#[test]
fn unknown_render_receivers_do_not_invent_controller_context() {
    let php=format!("{}\nnamespace App {{ function page($unknown, \\App\\User $user) {{ $unknown->render('page.twig',['person'=>$user]); }} }}",MODEL);
    with_project(&php, &[("page.twig", "{{ person. }}")], |p| {
        assert!(at(p, "page.twig", "{{ person.").is_empty())
    });
}
#[test]
fn loops_and_branches_do_not_leak_bindings_or_guarantee_one_branch() {
    let text="{# @var users list<\\App\\User> #}{% for user in users %}{{ user. }}{% endfor %}{{ user }}{% if ready %}{% set choice = users|first %}{% endif %}{{ choice }}";
    with_project(MODEL, &[("page.twig", text)], |p| {
        assert!(at(p, "page.twig", "{{ user.")
            .iter()
            .any(|s| s.name == "email"));
        let (path, text) = &p.templates[0];
        let after = text.find("{{ user }}").unwrap() + 7;
        assert!(!complete(p, path, text, after)
            .unwrap()
            .items
            .iter()
            .any(|s| s.name == "user"));
        assert!(!at(p, "page.twig", "{{ choice")
            .iter()
            .any(|s| s.name == "choice"));
    });
}
#[test]
fn macro_isolation_defaults_import_alias_navigation_and_local_annotations() {
    let macros="{% macro badge(label = 'default') %}{{ label }}{{ user }}{# @var local \\App\\User #}{{ local. }}{% endmacro %}";
    let page="{# @var user \\App\\User #}{% import 'macros.twig' as ui %}{% from 'macros.twig' import badge as show %}{{ ui.badge }}{{ show }}";
    with_project(
        MODEL,
        &[("macros.twig", macros), ("page.twig", page)],
        |p| {
            assert!(at(p, "macros.twig", "{{ label")
                .iter()
                .any(|s| s.name == "label" && s.ty == PhpType::String));
            assert!(!at(p, "macros.twig", "{{ user")
                .iter()
                .any(|s| s.name == "user"));
            assert!(at(p, "macros.twig", "{{ local.")
                .iter()
                .any(|s| s.name == "email"));
            assert!(at(p, "page.twig", "{{ ui.ba")
                .iter()
                .any(|s| s.name == "badge" && s.callable));
            let (path, text) = p
                .templates
                .iter()
                .find(|(p, _)| p.ends_with("page.twig"))
                .unwrap();
            let s = resolve_at(p, path, text, text.find("ui.ba").unwrap() + 4).unwrap();
            assert!(s.locations[0].path.ends_with("macros.twig"));
            assert!(at(p, "page.twig", "{{ show")
                .iter()
                .any(|s| s.name == "show" && s.locations[0].path.ends_with("macros.twig")));
        },
    );
}
#[test]
fn inherited_blocks_see_child_controller_context_and_parent_navigation() {
    let php=format!("{}\nnamespace Twig {{ class Environment {{}} }}\nnamespace App {{ function page(\\Twig\\Environment $twig, User $user) {{ $twig->render('child.twig',['person'=>$user]); }} }}",MODEL);
    with_project(&php,&[("base.twig","{% block body %}{{ person. }}{% endblock %}"),("child.twig","{% extends 'base.twig' %}{% block body %}{{ parent() }}{% endblock %}{{ block('body') }}")],|p|{
        assert!(at(p,"base.twig","{{ person.").iter().any(|s|s.name=="email"));
        let(path,text)=p.templates.iter().find(|(p,_)|p.ends_with("child.twig")).unwrap();let s=resolve_at(p,path,text,text.find("parent").unwrap()+2).unwrap();assert!(s.locations[0].path.ends_with("base.twig"));
    });
}
const EXTENSIONS: &str = r#"<?php
namespace Twig { class Environment {} class TwigFunction {} class TwigFilter {} }
namespace Twig\Extension { interface ExtensionInterface {} abstract class AbstractExtension implements ExtensionInterface {} }
namespace App {
use Twig\TwigFunction as TF; use Twig\TwigFilter;
class User { public string $name; }
class Runtime {
 /** Find a user. */ public function find(int $id): User { return new User; }
 /** Format a user. */ public function format(\Twig\Environment $env, array $context, User $input, string $suffix=''): string { return ''; }
}
class Extension extends \Twig\Extension\AbstractExtension {
 function getFunctions(): array { return [new TF('person', [Runtime::class,'find'])]; }
 function getFilters(): array { return [new TwigFilter('label', [Runtime::class,'format'], ['needs_environment'=>true,'needs_context'=>true])]; }
}
}
"#;
#[test]
fn extension_registration_callable_signatures_filter_offsets_docs_and_navigation() {
    with_project(
        EXTENSIONS,
        &[("page.twig", "{{ per }}{{ person(1). }}{{ person(1)|lab }}")],
        |p| {
            let f = at(p, "page.twig", "{{ per")
                .into_iter()
                .find(|s| s.name == "person")
                .unwrap();
            assert!(f.detail.contains("id: int"));
            assert!(f.documentation.contains("Find a user"));
            assert!(f.locations[0].path.ends_with("app.php"));
            assert!(at(p, "page.twig", "{{ person(1).")
                .iter()
                .any(|s| s.name == "name"));
            let f = at(p, "page.twig", "|lab").pop().unwrap();
            assert_eq!(f.name, "label");
            assert!(f.detail.contains("suffix: string"));
            assert!(!f.detail.contains("input:"));
            assert!(!f.detail.contains("context:"));
            assert!(!f.detail.contains("env:"));
        },
    );
}
#[test]
fn attribute_extensions_register_filters_and_functions_with_injected_parameters() {
    let php = r#"<?php
namespace Twig { class Environment {} }
namespace Twig\Attribute { class AsTwigFilter {} class AsTwigFunction {} }
namespace App {
use Twig\Attribute\AsTwigFilter;
use Twig\Attribute\AsTwigFunction;
class User { public string $name; }
final class Markers {
 /** Reverse the words. */
 #[AsTwigFilter('reverse_words')]
 public function reverseWords(string $value, string $separator = ' '): string { return ''; }
 #[AsTwigFunction('site_user', needsEnvironment: true)]
 public function siteUser(\Twig\Environment $env, int $id): User { return new User; }
 #[AsTwigFunction(name: 'hidden')]
 private function hidden(): string { return ''; }
 #[AsTwigFunction($dynamic)]
 public function dynamic(): string { return ''; }
 #[AsTwigFilter('ctx', needsContext: $unknown)]
 public function ctx(array $context, string $value): string { return ''; }
}
}
"#;
    with_project(
        php,
        &[(
            "page.twig",
            "{{ site_ }}{{ site_user(1). }}{{ 'a b'|rev }}{{ hid }}",
        )],
        |p| {
            let f = at(p, "page.twig", "{{ site_")
                .into_iter()
                .find(|s| s.name == "site_user")
                .expect("site_user");
            assert!(f.callable);
            assert!(
                f.detail.contains("id: int") && !f.detail.contains("env:"),
                "{}",
                f.detail
            );
            assert!(f.locations[0].path.ends_with("app.php"));
            assert!(at(p, "page.twig", "{{ site_user(1).")
                .iter()
                .any(|s| s.name == "name"));
            let filter = at(p, "page.twig", "|rev").pop().expect("reverse_words");
            assert_eq!(filter.name, "reverse_words");
            assert!(
                filter.detail.contains("separator: string"),
                "{}",
                filter.detail
            );
            assert!(!filter.detail.contains("value:"));
            assert!(filter.documentation.contains("Reverse the words"));
            let all = at(p, "page.twig", "{{ hid");
            assert!(
                all.is_empty(),
                "{:?}",
                all.iter().map(|s| &s.name).collect::<Vec<_>>()
            );
            assert!(!at(p, "page.twig", "{{ site_")
                .iter()
                .any(|s| matches!(s.name.as_str(), "dynamic" | "ctx")));
        },
    );
}
#[test]
fn dynamic_unused_and_conflicting_extensions_are_not_guessed() {
    let php=format!("{}\nnamespace App {{ function unused() {{ new \\Twig\\TwigFunction('unused',[Runtime::class,'find']); }} class Other extends \\Twig\\Extension\\AbstractExtension {{ function getFunctions(): array {{return [new \\Twig\\TwigFunction('person',fn(): string => ''),new \\Twig\\TwigFunction($dynamic,[Runtime::class,'find'])];}} }} }}",EXTENSIONS);
    with_project(&php, &[("page.twig", "{{  }}")], |p| {
        let all = at(p, "page.twig", "{{ ");
        assert!(!all
            .iter()
            .any(|s| matches!(s.name.as_str(), "unused" | "person" | "dynamic")));
    });
}
#[test]
fn cancellation_and_unsaved_dependency_replacement_are_observed() {
    with_project(
        MODEL,
        &[("page.twig", "{# @var user \\App\\User #}{{ user. }}")],
        |p| {
            assert!(at(p, "page.twig", "{{ user.")
                .iter()
                .any(|s| s.name == "email"));
            p.db.set_overlay(
                PathBuf::from("/project/app.php"),
                "<?php namespace App; class User { public int $changed; }",
            );
            let changed = at(p, "page.twig", "{{ user.");
            assert!(changed.iter().any(|s| s.name == "changed"));
            assert!(!changed.iter().any(|s| s.name == "email"));
            let cancel = CancellationToken::new();
            cancel.cancel();
            let cancelled = TwigProject {
                cancellation: Some(&cancel),
                ..*p
            };
            assert!(complete(&cancelled, &p.templates[0].0, &p.templates[0].1, 10).is_none());
        },
    );
}

#[test]
fn template_attribute_return_arrays_and_environment_registration() {
    let php = r#"<?php
namespace Twig {class Environment {} class TwigFunction {} class TwigFilter {}}
namespace Symfony\Bridge\Twig\Attribute {class Template {}}
namespace App {
class User {public string $name;}
class Controller {
 #[\Symfony\Bridge\Twig\Attribute\Template('page.twig')]
 function page(User $user): array {return ['person'=>$user];}
}
/** User factory docs. */ function find_user(int $id): User {return new User;}
function configure(\Twig\Environment $twig): void {
 $twig->addFunction(new \Twig\TwigFunction('lookup','App\\find_user'));
 $twig->addFilter(new \Twig\TwigFilter('identity',fn(User $value): User => $value));
}
}"#;
    with_project(
        php,
        &[(
            "page.twig",
            "{{ person. }}{{ lookup(1). }}{{ person|identity. }}",
        )],
        |p| {
            assert!(at(p, "page.twig", "{{ person.")
                .iter()
                .any(|s| s.name == "name"));
            assert!(at(p, "page.twig", "{{ lookup(1).")
                .iter()
                .any(|s| s.name == "name"));
            assert!(at(p, "page.twig", "{{ person|identity.")
                .iter()
                .any(|s| s.name == "name"));
        },
    );
}
#[test]
fn mapping_scopes_block_names_and_unknown_reassignments() {
    with_project(MODEL,&[("page.twig","{% block heading %}Title{% endblock %}{% with {city: 'Paris'} only %}{{ city }}{% endwith %}{{ city }}{# @var user \\App\\User #}{% set user = missing %}{{ user. }}{% block hea %}{% endblock %}")],|p|{
        assert!(at(p,"page.twig","{{ city").iter().any(|s|s.name=="city"&&s.ty==PhpType::String));
        assert!(at(p,"page.twig","{{ user.").is_empty());
        assert!(at(p,"page.twig","{% block hea").iter().any(|s|s.name=="heading"));
    });
}

#[test]
fn named_render_arguments_dynamic_context_collisions_and_nested_expression_receivers() {
    let php=format!("{}\nnamespace Twig {{ class Environment {{}} }}\nnamespace App {{ function page(\\Twig\\Environment $twig,User $user) {{ $twig->render(context:['person'=>$user],name:'page.twig'); $twig->render('unknown.twig',['person'=>$user,...$dynamic]); }} }}",MODEL);
    with_project(
        &php,
        &[
            (
                "page.twig",
                "{% set alias = person %}{{ wrapper(alias. ) }}",
            ),
            ("unknown.twig", "{{ person. }}"),
        ],
        |p| {
            assert!(at(p, "page.twig", "wrapper(alias.")
                .iter()
                .any(|s| s.name == "email"));
            assert!(at(p, "unknown.twig", "{{ person.").is_empty());
        },
    );
}
#[test]
fn imported_blocks_keep_renamed_source_and_macros_do_not_leak_imports() {
    let macros = "{% macro badge() %}ok{% endmacro %}";
    let page="{% use 'blocks.twig' with heading as title %}{% import 'macros.twig' as ui %}{% macro local() %}{{ ui.badge() }}{% endmacro %}{% block ti %}{% endblock %}";
    with_project(
        MODEL,
        &[
            ("blocks.twig", "{% block heading %}Title{% endblock %}"),
            ("macros.twig", macros),
            ("page.twig", page),
        ],
        |p| {
            let s = at(p, "page.twig", "{% block ti")
                .into_iter()
                .find(|s| s.name == "title")
                .unwrap();
            assert!(s.locations[0].path.ends_with("blocks.twig"));
            let (path, text) = p
                .templates
                .iter()
                .find(|(p, _)| p.ends_with("page.twig"))
                .unwrap();
            assert!(resolve_at(p, path, text, text.find("ui.badge").unwrap() + 4).is_none());
        },
    );
}
