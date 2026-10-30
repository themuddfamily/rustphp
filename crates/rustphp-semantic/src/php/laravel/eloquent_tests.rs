use super::*;
use crate::php::{
    db::{MemberKind, MemorySource},
    query::type_at,
    signature::signature_help,
};
use rustphp_core::TextSize;
fn generic(fqn: &str, args: Vec<PhpType>) -> PhpType {
    query::generic(fqn, args)
}
const USER: &str = "App\\Models\\User";
const POST: &str = "App\\Models\\Post";
const FRAMEWORK: &str = r#"<?php
namespace Illuminate\Support;
/**
 * @template TKey
 * @template TValue
 */ class Collection {}
namespace Illuminate\Database\Eloquent;
abstract class Model {}
/** @template TModel */ class Builder {
 /** @return $this */public function where($column,$value=null){return $this;}
 public function collision():string{return 'native';}
}
/**
 * @template TKey
 * @template TModel
 * @extends \Illuminate\Support\Collection<TKey,TModel>
 */ class Collection extends \Illuminate\Support\Collection {}
namespace Illuminate\Database\Eloquent\Factories;
/** @template TModel */ class Factory {}
trait HasFactory {}
namespace Illuminate\Database\Eloquent\Relations;
/** @template TRelatedModel */abstract class Relation{}
/**
 * @template TRelatedModel
 * @extends Relation<TRelatedModel>
 */ class HasMany extends Relation{}
"#;
const MODELS: &str = r#"<?php namespace App\Models;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Factories\HasFactory;
trait Published {public function scopePublished(Builder $query):void{}}
class User extends Model {
 use HasFactory,Published;
 protected $casts=['rank'=>'integer'];
 public function scopeActive(Builder $query,bool $strict=true):void{}
 public function scopeConfigured(Builder $query,string $label='default',int &$counter=0):void{}
 public function scopeCollision(Builder $query):void{}
 private function scopeSecret(Builder $query):void{}
 #[Scope]protected function popular(Builder $query,int $minimum=1):void{}
 public function getTitleAttribute():int{return 42;}
 public function posts(){return $this->hasMany(Post::class);}
}
class Post extends Model{use HasFactory;public function scopeReviewed(Builder $query):void{}}
class AnalyticsUser extends User {protected $table='users';protected $connection='analytics';}
class UnknownConnection extends User {protected $table='users';protected $connection=UNKNOWN_CONNECTION;}
class UnknownTable extends User {protected $table=UNKNOWN_TABLE;}
/** @extends \Illuminate\Database\Eloquent\Collection<int,User> */
class UserCollection extends \Illuminate\Database\Eloquent\Collection{}
#[\Illuminate\Database\Eloquent\Attributes\UseFactory(\Database\Factories\UserFactory::class)]
class Explicit extends User{}
class CustomFactory extends User {protected static function newFactory():\Illuminate\Database\Eloquent\Factories\Factory{return \Database\Factories\UserFactory::new();}}
class Special extends User {/** @return UserCollection */public function newCollection(array $models=[]){return new UserCollection($models);}}
"#;
fn database(code: &str) -> (tempfile::TempDir, PhpDb, Arc<Eloquent>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::create_dir_all(root.join("database/migrations")).unwrap();
    std::fs::write(root.join("database/migrations/1.php"),"<?php use Illuminate\\Support\\Facades\\Schema;Schema::create('users',function($t){$t->id();$t->string('name');$t->string('email');$t->string('title');});").unwrap();
    let source = MemorySource::new();
    source.insert(root.join("vendor/illuminate.php"), FRAMEWORK);
    source.insert(root.join("app/Models/Models.php"), MODELS);
    source.insert(root.join("database/factories/UserFactory.php"),"<?php namespace Database\\Factories;class UserFactory extends \\Illuminate\\Database\\Eloquent\\Factories\\Factory {protected $model=\\App\\Models\\User::class;}");
    source.insert(root.join("app/main.php"), code);
    let db = PhpDb::new(Arc::new(source));
    let extension = Arc::new(Eloquent::new(root));
    db.add_extension(extension.clone());
    (directory, db, extension)
}
fn inferred(db: &PhpDb, root: &Path, code: &str, needle: &str) -> PhpType {
    type_at(
        db,
        &root.join("app/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn user() -> PhpType {
    PhpType::named(USER)
}
fn builder() -> PhpType {
    generic(BUILDER, vec![user()])
}
fn users() -> PhpType {
    generic(COLLECTION, vec![PhpType::Int, user()])
}
#[test]
fn collection_keys_follow_the_declaring_property_and_inherited_default() {
    let code = "<?php $keys=\\App\\Models\\User::get()->modelKeys();$keys;";
    let (dir, db, _) = database(code);
    db.set_overlay(
        dir.path().join("app/Models/Models.php"),
        r#"<?php namespace App\Models;
class Unrelated extends \Illuminate\Database\Eloquent\Model {protected $primaryKey='wrong';}
class BaseUser extends \Illuminate\Database\Eloquent\Model {protected $primaryKey='uuid';}
/** @property string $uuid */ class User extends BaseUser {}
class DynamicKey extends BaseUser {protected $primaryKey=UNKNOWN_KEY;}
class OverrideKey extends BaseUser {public function getKeyName():string{return 'other';}}
"#,
    );
    assert_eq!(query::primary_key(&db, &user()).as_deref(), Some("uuid"));
    assert_eq!(
        inferred(&db, dir.path(), code, "$keys;"),
        generic(query::SUPPORT, vec![PhpType::Int, PhpType::String])
    );
    assert!(query::primary_key(&db, &PhpType::named("App\\Models\\DynamicKey")).is_none());
    assert!(query::primary_key(&db, &PhpType::named("App\\Models\\OverrideKey")).is_none());
}
#[test]
fn builder_scopes_are_bound_inherited_and_visible_to_native_member_and_signature_consumers() {
    let code="<?php $builder=\\App\\Models\\User::where('name','x')->active()->published()->popular();$builder;$counter=0;$builder->configured('label',$counter);$native=$builder->collision();$native;$related=(new \\App\\Models\\User())->posts()->reviewed()->first();$related;";
    let (dir, db, _) = database(code);
    assert_eq!(inferred(&db, dir.path(), code, "$builder;"), builder());
    assert_eq!(inferred(&db, dir.path(), code, "$native;"), PhpType::String);
    assert_eq!(
        inferred(&db, dir.path(), code, "$related;"),
        PhpType::nullable(PhpType::named(POST))
    );
    let methods = db.members(&builder());
    for name in ["active", "published", "popular", "configured", "whereEmail"] {
        assert!(methods.iter().any(|method| method.name == name), "{name}");
    }
    assert!(!methods.iter().any(|method| method.name == "secret"));
    let active = db.member(&builder(), MemberKind::Method, "active").unwrap();
    let method = active.method.unwrap();
    assert_eq!(method.params.len(), 1);
    assert_eq!(method.params[0].name, "strict");
    assert_eq!(method.params[0].default.as_deref(), Some("true"));
    assert!(method.location.path.ends_with("Models.php"));
    let collision = db
        .member(&builder(), MemberKind::Method, "collision")
        .unwrap();
    assert!(!collision.magic);
    assert_eq!(collision.ty, PhpType::String);
    let post = generic(BUILDER, vec![PhpType::named(POST)]);
    assert!(db.member(&post, MemberKind::Method, "reviewed").is_some());
    assert!(db.member(&post, MemberKind::Method, "active").is_none());
    let offset = TextSize::new((code.find("configured(").unwrap() + "configured(".len()) as u32);
    let help = signature_help(&db, &dir.path().join("app/main.php"), offset).unwrap();
    assert!(help.label.contains("label") && help.label.contains("counter"));
    assert!(!help.label.contains("$query"));
}
#[test]
fn factories_preserve_model_association_and_direct_chain_count_proofs() {
    let code="<?php $one=\\App\\Models\\User::factory()->create();$one;$many=\\App\\Models\\User::factory()->count(2)->state([])->make();$many;$zero=\\App\\Models\\User::factory(count:0)->create();$zero;$single=\\App\\Models\\User::factory()->count(null)->make();$single;$factory=\\App\\Models\\User::factory()->count(2);$assigned=$factory->create();$assigned;$forced=$factory->makeOne();$forced;$explicit=\\App\\Models\\Explicit::factory()->makeOne();$explicit;$custom=\\App\\Models\\CustomFactory::factory()->makeOne();$custom;";
    let (dir, db, _) = database(code);
    for marker in ["$one;", "$single;", "$forced;", "$explicit;", "$custom;"] {
        assert_eq!(inferred(&db, dir.path(), code, marker), user(), "{marker}");
    }
    for marker in ["$many;", "$zero;"] {
        assert_eq!(inferred(&db, dir.path(), code, marker), users(), "{marker}");
    }
    assert_eq!(
        inferred(&db, dir.path(), code, "$assigned;"),
        PhpType::union([user(), users()])
    );
    let factory = PhpType::named("Database\\Factories\\UserFactory");
    assert!(db.member(&factory, MemberKind::Method, "makeOne").is_some());
    let hierarchy = db.hierarchy(&factory);
    assert!(hierarchy
        .iter()
        .any(|(class, bindings)| class.fqn == factories::FACTORY
            && bindings.iter().any(|(_, ty)| *ty == user())));
}
#[test]
fn typed_collections_keep_models_and_convert_scalar_operations_to_base_collections() {
    let code="<?php $all=\\App\\Models\\User::get();$first=$all->filter()->first();$first;$names=$all->pluck('name');$names;$keys=$all->modelKeys();$keys;$array=$all->all();$array;$query=$all->toQuery();$query;$mapped=$all->map(fn():string=>'text');$mapped;$models=$all->map(fn():\\App\\Models\\Post=>new \\App\\Models\\Post());$models;foreach($all as $item){$item;}";
    let (dir, db, _) = database(code);
    assert_eq!(
        inferred(&db, dir.path(), code, "$first;"),
        PhpType::nullable(user())
    );
    assert_eq!(
        inferred(&db, dir.path(), code, "$names;"),
        generic(query::SUPPORT, vec![PhpType::Int, PhpType::String])
    );
    assert_eq!(
        inferred(&db, dir.path(), code, "$keys;"),
        generic(query::SUPPORT, vec![PhpType::Int, PhpType::Int])
    );
    assert_eq!(
        inferred(&db, dir.path(), code, "$array;"),
        PhpType::array(PhpType::Int, user())
    );
    assert_eq!(inferred(&db, dir.path(), code, "$query;"), builder());
    assert_eq!(
        inferred(&db, dir.path(), code, "$mapped;"),
        generic(query::SUPPORT, vec![PhpType::Int, PhpType::String])
    );
    assert_eq!(
        inferred(&db, dir.path(), code, "$models;"),
        generic(COLLECTION, vec![PhpType::Int, PhpType::named(POST)])
    );
    assert_eq!(inferred(&db, dir.path(), code, "$item;}"), user());
    let custom = PhpType::named("App\\Models\\Special");
    assert_eq!(
        Eloquent::new(dir.path()).collection_for_model(&db, &custom, PhpType::Int),
        PhpType::named("App\\Models\\UserCollection")
    );
}
fn cached(name: &str, columns: Vec<CachedColumn>, connection: Option<&str>) -> CachedTable {
    CachedTable {
        name: name.into(),
        connection: connection.map(str::to_owned),
        columns,
    }
}
fn column(name: &str, ty: &str, nullable: bool) -> CachedColumn {
    CachedColumn {
        name: name.into(),
        data_type: ty.into(),
        nullable,
        location: None,
    }
}
#[test]
fn optional_cached_schema_is_authoritative_nullable_and_source_accessors_override_storage() {
    let (dir, db, extension) = database("<?php");
    assert!(extension
        .column_names(&db, USER)
        .iter()
        .any(|column| column.name == "name"));
    extension.set_cached_schema(Some(CachedSchema {
        revision: 1,
        tables: vec![cached(
            "users",
            vec![
                column("email", "varchar(100)", true),
                column("rank", "varchar", true),
                column("title", "varchar", true),
                column("runtime_only", "bigint", false),
            ],
            None,
        )],
    }));
    assert_eq!(
        db.member(&user(), MemberKind::Property, "email")
            .unwrap()
            .ty,
        PhpType::nullable(PhpType::String)
    );
    assert_eq!(
        db.member(&user(), MemberKind::Property, "rank").unwrap().ty,
        PhpType::nullable(PhpType::Int)
    );
    assert_eq!(
        db.member(&user(), MemberKind::Property, "title")
            .unwrap()
            .ty,
        PhpType::Int
    );
    assert!(db.member(&user(), MemberKind::Property, "name").is_none());
    let runtime = db
        .member(&user(), MemberKind::Property, "runtime_only")
        .unwrap();
    assert_eq!(runtime.ty, PhpType::Int);
    assert!(runtime.location.path.ends_with("Models.php"));
    extension.set_cached_schema(Some(CachedSchema {
        revision: 1,
        tables: vec![cached(
            "users",
            vec![column("changed", "boolean", false)],
            None,
        )],
    }));
    assert!(db
        .member(&user(), MemberKind::Property, "runtime_only")
        .is_none());
    assert_eq!(
        db.member(&user(), MemberKind::Property, "changed")
            .unwrap()
            .ty,
        PhpType::Bool
    );
    extension.set_cached_schema(None);
    assert!(extension
        .column_names(&db, USER)
        .iter()
        .any(|column| column.name == "name"));
    let _ = dir;
}
#[test]
fn cached_table_matching_keeps_connections_qualifiers_and_ambiguity_separate() {
    let (_, db, extension) = database("<?php");
    extension.set_cached_schema(Some(CachedSchema {
        revision: 2,
        tables: vec![
            cached("users", vec![column("default_only", "int", false)], None),
            cached(
                "users",
                vec![column("analytics_only", "text", false)],
                Some("analytics"),
            ),
        ],
    }));
    assert_eq!(
        extension
            .column_names(&db, USER)
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["default_only"]
    );
    assert_eq!(
        extension
            .column_names(&db, "App\\Models\\AnalyticsUser")
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["analytics_only"]
    );
    assert!(extension
        .column_names(&db, "App\\Models\\UnknownConnection")
        .is_empty());
    assert!(extension
        .column_names(&db, "App\\Models\\UnknownTable")
        .is_empty());
    extension.set_cached_schema(Some(CachedSchema {
        revision: 3,
        tables: vec![cached(
            "db.public.users",
            vec![column("foreign", "int", false)],
            None,
        )],
    }));
    assert!(extension.column_names(&db, USER).is_empty());
    extension.set_cached_schema(Some(CachedSchema {
        revision: 4,
        tables: vec![
            cached("users", vec![column("a", "int", false)], None),
            cached("users", vec![column("b", "text", false)], None),
        ],
    }));
    assert!(extension.column_names(&db, USER).is_empty());
}

#[test]
fn framework_builds_queries_trait_is_not_a_user_override_but_custom_builder_is() {
    let source = MemorySource::new();
    source.insert("/p/framework.php", r#"<?php
namespace Illuminate\Database\Concerns;
trait BuildsQueries {public function first($columns=['*']) {}}
namespace Illuminate\Database\Eloquent;
class Model {}
/** @template TModel */ class Builder {use \Illuminate\Database\Concerns\BuildsQueries;}
namespace App;
class User extends \Illuminate\Database\Eloquent\Model {}
/** @extends \Illuminate\Database\Eloquent\Builder<User> */
class CustomBuilder extends \Illuminate\Database\Eloquent\Builder {public function first():string{return 'custom';}}
"#);
    let db = PhpDb::new(Arc::new(source));
    let extension = Eloquent::new(Path::new("/p"));
    let receiver = generic(BUILDER, vec![PhpType::named("App\\User")]);
    assert!(!query::native_override(&db, &receiver, "first"));
    assert_eq!(
        extension.call_type(
            &db,
            &Callee::Method {
                receiver: &receiver,
                name: "first"
            },
            None,
            &[]
        ),
        Some(PhpType::nullable(PhpType::named("App\\User")))
    );
    let custom = PhpType::named("App\\CustomBuilder");
    assert!(query::native_override(&db, &custom, "first"));
    assert!(extension
        .call_type(
            &db,
            &Callee::Method {
                receiver: &custom,
                name: "first"
            },
            None,
            &[]
        )
        .is_none());
}
