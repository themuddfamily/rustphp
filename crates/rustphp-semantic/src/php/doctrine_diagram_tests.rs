use super::*;
use crate::php::MemorySource;
use std::sync::Arc;
fn graph(php: &[(&str, &str)], xml: &[(&str, &str)]) -> EntityGraph {
    let source = MemorySource::new();
    let php: Vec<_> = php
        .iter()
        .map(|(p, t)| (PathBuf::from(p), t.to_string()))
        .collect();
    for (path, text) in &php {
        source.insert(path.clone(), text)
    }
    let db = PhpDb::new(Arc::new(source));
    let xml: Vec<_> = xml
        .iter()
        .map(|(p, t)| (PathBuf::from(p), t.to_string()))
        .collect();
    capture(&CaptureInput {
        db: &db,
        php: &php,
        xml: &xml,
        cancellation: None,
        limits: Limits::default(),
    })
}
const ENTITIES: &str = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;
#[ORM\MappedSuperclass]abstract class Record {#[ORM\Id,ORM\Column(type:'integer')]protected int $id;}
#[ORM\Entity,ORM\Table(name:'users'),ORM\InheritanceType('JOINED')]class User extends Record {
 #[ORM\Column(type:'string',nullable:false)]public string $email;
 #[ORM\OneToMany(mappedBy:'author',targetEntity:Post::class)]public $posts;
 #[ORM\ManyToMany(targetEntity:Group::class,inversedBy:'users')]public $groups;
}
#[ORM\Entity]class Post extends Record {#[ORM\ManyToOne(targetEntity:User::class,inversedBy:'posts'),ORM\JoinColumn(nullable:false)]public User $author;}
#[ORM\Entity]class Group {#[ORM\ManyToMany(targetEntity:User::class,mappedBy:'groups')]public $users;}
"#;
#[test]
fn entity_fields_associations_multiplicity_and_mapped_inheritance_are_real() {
    let graph = graph(&[("/p/entities.php", ENTITIES)], &[]);
    assert_eq!(graph.nodes.len(), 4);
    let record = graph
        .nodes
        .iter()
        .find(|n| n.class == "App\\Record")
        .unwrap();
    assert_eq!(record.kind, EntityKind::MappedSuperclass);
    assert!(record.table.is_none());
    assert!(record.fields.iter().any(|f| f.id && f.name == "id"));
    let user = graph.nodes.iter().find(|n| n.class == "App\\User").unwrap();
    assert_eq!(user.table.as_deref(), Some("users"));
    assert_eq!(user.parent.as_deref(), Some("App\\Record"));
    assert_eq!(user.inheritance_strategy.as_deref(), Some("JOINED"));
    let posts = graph.relations.iter().find(|r| r.field == "posts").unwrap();
    assert_eq!(
        (&*posts.source_cardinality, &*posts.target_cardinality),
        ("1", "0..*")
    );
    let author = graph
        .relations
        .iter()
        .find(|r| r.field == "author")
        .unwrap();
    assert_eq!(
        (&*author.source_cardinality, &*author.target_cardinality),
        ("0..*", "1")
    );
    assert!(graph
        .relations
        .iter()
        .any(|r| r.kind == AssociationKind::ManyToMany));
    assert!(graph.sources.contains_key(Path::new("/p/entities.php")));
}
#[test]
fn single_line_and_imported_annotations_are_bounded_mapping_evidence() {
    let text = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;
/** @ORM\Entity @ORM\Table(name="accounts") */class Account {
 /** @ORM\Id @ORM\Column(type="integer") */public $id;
 /** @ORM\ManyToOne(targetEntity="Account") @ORM\JoinColumn(nullable=true) */public $parent;
}"#;
    let graph = graph(&[("/p/account.php", text)], &[]);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].table.as_deref(), Some("accounts"));
    assert!(graph.nodes[0].fields[0].id);
    assert_eq!(graph.relations[0].source, graph.relations[0].target);
    assert_eq!(graph.relations[0].target_cardinality, "0..1");
}
#[test]
fn same_named_application_attributes_do_not_invent_doctrine_entities() {
    let text="<?php namespace App;class Entity{}class Column{}#[Entity]class Fake{#[Column]public $name;}";
    let graph = graph(&[("/p/fake.php", text)], &[]);
    assert!(graph.nodes.is_empty());
    assert!(graph.relations.is_empty());
}
#[test]
fn promoted_properties_and_implicit_to_one_native_target_are_preserved() {
    let text = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;#[ORM\Entity]class User{}#[ORM\Entity]class Token {function __construct(#[ORM\Id,ORM\Column(type:'integer')]public int $id,#[ORM\ManyToOne,ORM\JoinColumn(nullable:false)]public User $user){}}"#;
    let graph = graph(&[("/p/promoted.php", text)], &[]);
    let token = graph
        .nodes
        .iter()
        .find(|n| n.class == "App\\Token")
        .unwrap();
    assert!(token.fields.iter().any(|f| f.name == "id" && f.id));
    assert!(graph
        .relations
        .iter()
        .any(|r| r.field == "user" && r.target == "app\\user"));
}
#[test]
fn namespaced_single_quoted_xml_has_source_navigation_and_required_to_one_edges() {
    let php = "<?php namespace App;class User {public $id;}class Post {public $author;}";
    let xml = r#"<?xml version='1.0'?><orm:doctrine-mapping xmlns:orm='http://doctrine-project.org/schemas/orm/doctrine-mapping'><orm:entity name='App\User' table='users'><orm:id name='id' type='integer'/></orm:entity><orm:entity name='App\Post'><orm:many-to-one field='author' target-entity='User'><orm:join-column nullable='false'/></orm:many-to-one></orm:entity></orm:doctrine-mapping>"#;
    let graph = graph(
        &[("/p/plain.php", php)],
        &[("/p/config/model.orm.xml", xml)],
    );
    assert_eq!(graph.nodes.len(), 2);
    assert!(graph
        .nodes
        .iter()
        .all(|n| n.location.path == Path::new("/p/plain.php")));
    assert!(graph
        .nodes
        .iter()
        .all(|n| n.mapping.path == Path::new("/p/config/model.orm.xml")));
    assert_eq!(graph.relations[0].target_cardinality, "1");
    assert_eq!(graph.relations[0].location.path, Path::new("/p/plain.php"));
    assert_eq!(graph.sources.len(), 2);
}
#[test]
fn xml_only_declarations_navigate_to_actual_mapping_ranges() {
    let xml = r#"<doctrine-mapping><entity name="App\Only" table="a&amp;b"><field name="label" type="string" nullable="true"/></entity></doctrine-mapping>"#;
    let graph = graph(&[], &[("/p/only.orm.xml", xml)]);
    assert_eq!(graph.nodes[0].table.as_deref(), Some("a&b"));
    assert_eq!(graph.nodes[0].location.path, Path::new("/p/only.orm.xml"));
    assert!(
        xml[std::ops::Range::<usize>::from(graph.nodes[0].fields[0].location.range)]
            .contains("name=\"label\"")
    );
}
#[test]
fn unresolved_dynamic_and_mapped_superclass_targets_never_create_phantom_nodes() {
    let text = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;#[ORM\MappedSuperclass]class Base{}#[ORM\Entity]class Item{#[ORM\ManyToOne(targetEntity:missing())]public $dynamic;#[ORM\ManyToOne(targetEntity:'Absent')]public $absent;#[ORM\ManyToOne(targetEntity:Base::class)]public $base;}"#;
    let graph = graph(&[("/p/dynamic.php", text)], &[]);
    assert!(graph.relations.is_empty());
    assert_eq!(graph.nodes.len(), 2);
    assert!(graph.issues.iter().any(|s| s.contains("dynamic target")));
    assert!(graph.issues.iter().any(|s| s.contains("mapped superclass")));
}
#[test]
fn conflicting_php_and_xml_driver_candidates_are_reported_not_arbitrarily_chosen() {
    let php = "<?php #[\\Doctrine\\ORM\\Mapping\\Entity]class User{}";
    let xml = "<doctrine-mapping><entity name='User'/></doctrine-mapping>";
    let graph = graph(&[("/p/user.php", php)], &[("/p/user.orm.xml", xml)]);
    assert!(graph.nodes.is_empty());
    assert!(graph.issues.iter().any(|s| s.contains("Ambiguous")));
}
#[test]
fn malformed_foreign_or_entity_expanding_xml_does_not_return_partial_entities() {
    for xml in ["<doctrine-mapping><entity name='Fake'></doctrine-mapping>","<doctrine-mapping xmlns='not-doctrine'><entity name='Fake'/></doctrine-mapping>","<!DOCTYPE entity [<!ENTITY x 'Fake'>]><doctrine-mapping><entity name='&x;'/></doctrine-mapping>","<doctrine-mapping><other:entity xmlns:other='foreign' name='Fake'/></doctrine-mapping>"]{let graph=graph(&[],&[("/p/bad.orm.xml",xml)]);assert!(graph.nodes.is_empty(),"{xml}");assert!(!graph.issues.is_empty());}
}
#[test]
fn cancellation_and_limits_produce_explicit_partial_snapshots() {
    let source = MemorySource::new();
    source.insert("/p/entities.php", ENTITIES);
    let db = PhpDb::new(Arc::new(source));
    let inputs = vec![(PathBuf::from("/p/entities.php"), ENTITIES.to_string())];
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = capture(&CaptureInput {
        db: &db,
        php: &inputs,
        xml: &[],
        cancellation: Some(&token),
        limits: Limits::default(),
    });
    assert!(cancelled.cancelled && cancelled.nodes.is_empty());
    let limited = capture(&CaptureInput {
        db: &db,
        php: &inputs,
        xml: &[],
        cancellation: None,
        limits: Limits {
            nodes: 2,
            ..Limits::default()
        },
    });
    assert!(limited.truncated);
    assert_eq!(limited.nodes.len(), 2);
}
#[test]
fn overlay_capture_changes_entity_edges_without_reusing_stale_orm_cache() {
    let source = MemorySource::new();
    source.insert("/p/entities.php", ENTITIES);
    let db = PhpDb::new(Arc::new(source));
    let changed = ENTITIES.replace("targetEntity:Group::class", "targetEntity:Post::class");
    db.set_overlay(PathBuf::from("/p/entities.php"), &changed);
    let inputs = vec![(PathBuf::from("/p/entities.php"), changed.clone())];
    let graph = capture(&CaptureInput {
        db: &db,
        php: &inputs,
        xml: &[],
        cancellation: None,
        limits: Limits::default(),
    });
    let groups = graph
        .relations
        .iter()
        .find(|r| r.field == "groups")
        .unwrap();
    assert_eq!(groups.target, "app\\post");
    assert_eq!(graph.sources[Path::new("/p/entities.php")], changed);
}

#[test]
fn composite_join_columns_and_dynamic_nullable_flags_never_invent_requiredness() {
    let text = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;#[ORM\Entity]class Owner{}#[ORM\Entity]class Item {
 #[ORM\ManyToOne(targetEntity:Owner::class),ORM\JoinColumns([new ORM\JoinColumn(nullable:false),new ORM\JoinColumn(nullable:false)])]public $owner;
 #[ORM\ManyToOne(targetEntity:Owner::class),ORM\JoinColumn(nullable:'false')]public $unknown;
}"#;
    let graph = graph(&[("/p/composite.php", text)], &[]);
    assert_eq!(
        graph
            .relations
            .iter()
            .find(|r| r.field == "owner")
            .unwrap()
            .target_cardinality,
        "1"
    );
    assert_eq!(
        graph
            .relations
            .iter()
            .find(|r| r.field == "unknown")
            .unwrap()
            .target_cardinality,
        "?"
    );
}
#[test]
fn table_and_target_class_constants_resolve_from_captured_native_declarations() {
    let text = r#"<?php namespace App;use Doctrine\ORM\Mapping as ORM;#[ORM\Entity,ORM\Table(name:self::TABLE)]class User {public const TABLE='people';}#[ORM\Entity]class Post{#[ORM\ManyToOne(targetEntity:User::class)]public $author;}"#;
    let graph = graph(&[("/p/constants.php", text)], &[]);
    assert_eq!(
        graph
            .nodes
            .iter()
            .find(|n| n.class == "App\\User")
            .unwrap()
            .table
            .as_deref(),
        Some("people")
    );
    assert!(graph.relations.iter().any(|r| r.target == "app\\user"));
}
