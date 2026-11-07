//! Native queries against a real Symfony 7 skeleton (webapp + Doctrine ORM).
//! Skipped when it is absent: `RUSTPHP_SYMFONY_PROJECT` or
//! `/root/.local/share/rustphp-tools/symfony-app`.
use super::db::MemorySource;
use super::doctrine::Doctrine;
use super::orm_context::{orm_context, OrmTarget};
use super::symfony_forms;
use super::twig::{self, TwigProject};
use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn skeleton_root() -> Option<PathBuf> {
    let dir = std::env::var_os("RUSTPHP_SYMFONY_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root/.local/share/rustphp-tools/symfony-app"));
    (dir.join("bin/console").is_file() && dir.join("src/Controller/PostController.php").is_file())
        .then_some(dir)
}

fn insert_tree(source: &MemorySource, dir: &Path, files: &mut Vec<PathBuf>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if !path.ends_with("Tests") && !path.ends_with("tests") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "php") {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    source.insert(path.clone(), &text);
                    files.push(path);
                }
            }
        }
    }
}

const VENDOR: &[&str] = &[
    "symfony/framework-bundle/Controller",
    "symfony/dependency-injection",
    "symfony/http-foundation",
    "symfony/form",
    "symfony/options-resolver",
    "psr/container/src",
    "psr/log/src",
    "twig/twig/src",
    "doctrine/orm/src",
    "doctrine/persistence/src",
    "doctrine/collections/src",
    "doctrine/doctrine-bundle/src/Repository",
];

fn project(root: &Path) -> (PhpDb, Vec<PathBuf>) {
    let source = Arc::new(MemorySource::new());
    let mut files = Vec::new();
    insert_tree(&source, &root.join("src"), &mut files);
    for dir in VENDOR {
        insert_tree(&source, &root.join("vendor").join(dir), &mut files);
    }
    (PhpDb::new(source), files)
}

fn names<'a>(items: impl IntoIterator<Item = &'a twig::TwigSymbol>) -> Vec<String> {
    items.into_iter().map(|s| s.name.clone()).collect()
}

#[test]
fn twig_render_variables_entity_attributes_and_extension_symbols() {
    let Some(root) = skeleton_root() else { return };
    let (db, files) = project(&root);
    let templates_dir = root.join("templates");
    let index = templates_dir.join("post/index.html.twig");
    let probe = "{% extends 'base.html.twig' %}{% block body %}{{ gr }} {{ greeting| }} {{ app_ }} {{ site_ }}{% for post in posts %}{{ post. }}{% endfor %}{% endblock %}";
    let templates = vec![
        (
            templates_dir.join("base.html.twig"),
            std::fs::read_to_string(templates_dir.join("base.html.twig")).unwrap(),
        ),
        (index.clone(), probe.to_string()),
    ];
    let roots = vec![templates_dir.clone()];
    let p = TwigProject {
        db: &db,
        php_files: &files,
        templates: &templates,
        roots: &roots,
        loader: None,
        cancellation: None,
    };
    let at = |needle: &str| {
        let offset = probe.find(needle).unwrap() + needle.len();
        twig::complete(&p, &index, probe, offset)
            .unwrap_or_else(|| panic!("no completion at {needle:?}"))
            .items
    };
    // Variables from the controller's `render('post/index.html.twig', [...])` array.
    let vars = names(&at("{{ gr"));
    assert_eq!(vars, ["greeting"], "{vars:?}");
    let all = twig::complete(&p, &index, probe, probe.find("{{ gr").unwrap() + 3).unwrap();
    for name in ["greeting", "posts", "total"] {
        assert!(all.items.iter().any(|s| s.name == name), "{name} missing");
    }
    assert!(all
        .items
        .iter()
        .any(|s| s.name == "greeting" && s.ty == PhpType::String));
    // Extension filter/function from `App\Twig\AppExtension`.
    let filters = names(&at("{{ greeting|"));
    assert!(filters.iter().any(|f| f == "shout"), "{filters:?}");
    let functions = at("{{ app_");
    assert!(
        functions
            .iter()
            .any(|s| s.name == "app_version" && s.callable),
        "{:?}",
        names(&functions)
    );
    assert!(functions.iter().any(|s| s
        .locations
        .iter()
        .any(|l| l.path.ends_with("src/Twig/AppExtension.php"))));
    // Twig 3.21 attribute extensions (`#[AsTwigFilter]`/`#[AsTwigFunction]`).
    assert!(filters.iter().any(|f| f == "reverse_words"), "{filters:?}");
    let site = at("{{ site_");
    assert!(
        site.iter()
            .any(|s| s.name == "site_name" && s.detail.contains("suffix: string")),
        "{:?}",
        site.iter().map(|s| &s.detail).collect::<Vec<_>>()
    );
    // `post` from `{% for post in posts %}` with `list<Post>` from the repository docblock.
    let attributes = names(&at("{{ post."));
    for name in ["id", "title", "body", "author", "comments"] {
        assert!(
            attributes.iter().any(|a| a == name),
            "{name}: {attributes:?}"
        );
    }
    // Render sites prove the controller ↔ template link.
    let sites = twig::render_sites(&p);
    assert!(sites.iter().any(
        |s| s.template == index && s.caller.path.ends_with("src/Controller/PostController.php")
    ));
}

fn orm_at(db: &PhpDb, doctrine: &Doctrine, path: &Path, needle: &str) -> Vec<String> {
    let text = db.parse(path).unwrap().syntax_node().text().to_string();
    let offset = text.find(needle).unwrap() + needle.len();
    let ctx = orm_context(db, path, offset, None, Some(doctrine))
        .unwrap_or_else(|| panic!("no ORM context at {needle:?}"));
    let OrmTarget::DoctrineField(entity) = ctx.target else {
        panic!("{:?}", ctx.target);
    };
    doctrine
        .entity(db, &entity)
        .unwrap_or_else(|| panic!("entity {entity}"))
        .property_names()
}

#[test]
fn dql_select_join_and_query_builder_alias_fields() {
    let Some(root) = skeleton_root() else { return };
    let (db, _) = project(&root);
    let doctrine = Doctrine::new(&root);
    let post = doctrine
        .entity(&db, "App\\Entity\\Post")
        .expect("Post mapping");
    assert_eq!(
        post.repository.as_deref(),
        Some("App\\Repository\\PostRepository")
    );
    assert_eq!(post.table.as_deref(), Some("post"));
    let repository = root.join("src/Repository/PostRepository.php");
    // `JOIN p.author a WHERE a.` → Author fields.
    let author = orm_at(&db, &doctrine, &repository, "WHERE a.");
    assert!(author.contains(&"email".to_string()) && author.contains(&"posts".to_string()));
    // `JOIN p.` → Post associations/fields.
    let joined = orm_at(&db, &doctrine, &repository, "JOIN p.");
    assert!(joined.contains(&"author".to_string()));
    // `SELECT p, a FROM App\Entity\Post p` — selecting `p.` before FROM.
    let text = std::fs::read_to_string(&repository).unwrap();
    let edited = text.replace("'SELECT p, a FROM", "'SELECT p.title, a FROM");
    db.set_overlay(repository.clone(), &edited);
    let offset = edited.find("SELECT p.title").unwrap() + "SELECT p.".len();
    let ctx = orm_context(&db, &repository, offset, None, Some(&doctrine)).expect("SELECT p.");
    assert_eq!(
        ctx.target,
        OrmTarget::DoctrineField("App\\Entity\\Post".into())
    );
    // Entity names after FROM.
    let offset = edited.find("FROM App\\Entity\\Post p").unwrap() + "FROM App\\En".len();
    let ctx = orm_context(&db, &repository, offset, None, Some(&doctrine)).expect("FROM entity");
    assert_eq!(ctx.target, OrmTarget::DoctrineEntity);
    assert!(doctrine
        .entity_names(&db, "App\\En")
        .iter()
        .any(|n| n == "App\\Entity\\Post"));
    db.set_overlay(repository.clone(), &text);
    // QueryBuilder `createQueryBuilder('p')` alias fields.
    let qb = orm_at(&db, &doctrine, &repository, "->orderBy('p.");
    assert!(qb.contains(&"createdAt".to_string()), "{qb:?}");
    // The controller's `$em->createQuery('… WHERE p.title …')`.
    let controller = root.join("src/Controller/PostController.php");
    let fields = orm_at(&db, &doctrine, &controller, "WHERE p.");
    assert!(fields.contains(&"title".to_string()), "{fields:?}");
}

#[test]
fn type_specific_form_options_for_core_types() {
    let Some(root) = skeleton_root() else { return };
    let (db, _) = project(&root);
    let core = "Symfony\\Component\\Form\\Extension\\Core\\Type\\";
    let option_names = |ty: &str| -> Vec<String> {
        symfony_forms::options(&db, &format!("{core}{ty}"))
            .into_iter()
            .map(|o| o.name)
            .collect()
    };
    let text = option_names("TextType");
    for name in ["label", "required", "attr", "empty_data", "trim"] {
        assert!(
            text.contains(&name.to_string()),
            "TextType {name}: {text:?}"
        );
    }
    assert!(!text.contains(&"choices".to_string()));
    let choice = option_names("ChoiceType");
    for name in [
        "choices",
        "expanded",
        "multiple",
        "choice_label",
        "placeholder",
        "label",
    ] {
        assert!(
            choice.contains(&name.to_string()),
            "ChoiceType {name}: {choice:?}"
        );
    }
    let date = option_names("DateType");
    for name in ["widget", "format", "input", "years", "label"] {
        assert!(
            date.contains(&name.to_string()),
            "DateType {name}: {date:?}"
        );
    }
    assert!(!date.contains(&"choices".to_string()));
    let entity = option_names("Symfony\\Bridge\\Doctrine\\Form\\Type\\EntityType").is_empty();
    let _ = entity;
    // Context inside the skeleton's PostType: `->add('status', ChoiceType::class, ['ex|'])`.
    let form = root.join("src/Form/PostType.php");
    let text = std::fs::read_to_string(&form).unwrap();
    let offset = text.find("'expanded'").unwrap() + 3;
    let ctx = symfony_forms::context(&db, &form, offset).expect("form option context");
    assert_eq!(ctx.type_class, format!("{core}ChoiceType"));
    let offset = text.find("'widget'").unwrap() + 2;
    let ctx = symfony_forms::context(&db, &form, offset).expect("date option context");
    assert_eq!(ctx.type_class, format!("{core}DateType"));
}

#[test]
fn container_get_typing_through_di_bindings_on_real_container_interfaces() {
    let Some(root) = skeleton_root() else { return };
    let (db, _) = project(&root);
    db.add_extension(Arc::new(symfony_di::SymfonyDi::new(
        vec![("app.newsletter".into(), "App\\Service\\Newsletter".into())],
        1,
    )));
    let ty = db.extension_call_type(
        &db::Callee::Method {
            receiver: &PhpType::named(
                "Symfony\\Component\\DependencyInjection\\ContainerInterface",
            ),
            name: "get",
        },
        Some("app.newsletter"),
        &[],
    );
    assert_eq!(ty, Some(PhpType::named("App\\Service\\Newsletter")));
    let psr = db.extension_call_type(
        &db::Callee::Method {
            receiver: &PhpType::named("Psr\\Container\\ContainerInterface"),
            name: "get",
        },
        Some("app.newsletter"),
        &[],
    );
    assert_eq!(psr, Some(PhpType::named("App\\Service\\Newsletter")));
    assert_eq!(
        db.extension_call_type(
            &db::Callee::Method {
                receiver: &PhpType::named("App\\Service\\Newsletter"),
                name: "get",
            },
            Some("app.newsletter"),
            &[],
        ),
        None
    );
}
