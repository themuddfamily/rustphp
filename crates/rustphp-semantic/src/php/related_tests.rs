use super::*;
use crate::php::db::MemorySource;
use std::sync::Arc;
fn setup(
    files: &[(&str, &str)],
    views: &[(&str, &str)],
) -> (PhpDb, Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let memory = MemorySource::new();
    let mut php = Vec::new();
    for (path, text) in files {
        memory.insert(*path, text);
        if !path.contains("/vendor/") {
            php.push(PathBuf::from(path))
        }
    }
    let templates = views
        .iter()
        .map(|(path, text)| {
            memory.insert(*path, text);
            (PathBuf::from(path), text.to_string())
        })
        .collect();
    (PhpDb::new(Arc::new(memory)), php, templates)
}
fn with_project<T>(
    db: &PhpDb,
    php: &[PathBuf],
    templates: &[(PathBuf, String)],
    laravel: bool,
    symfony: bool,
    f: impl FnOnce(&Project<'_>, Graph) -> T,
) -> T {
    let config = vec![twig::loader::ConfigInput {
        path: "/project/config/packages/twig.yaml".into(),
        text: "twig:\n  paths:\n    '%kernel.project_dir%/templates/admin': Admin\n".into(),
    }];
    let loader = twig::loader::discover(&twig::loader::LoaderProject {
        root: Path::new("/project"),
        db,
        php_files: php,
        configs: &config,
        environment: None,
        cancellation: None,
    });
    let project = Project {
        root: Path::new("/project"),
        db,
        php_files: php,
        templates,
        doctrine_xml: &[],
        twig_loader: Some(&loader),
        laravel,
        symfony,
        blade_directives: &[],
        cancellation: None,
    };
    let graph = collect(&project);
    f(&project, graph)
}
#[test]
fn laravel_alias_named_arguments_first_existing_and_reverse_controller_links() {
    let source = r"<?php namespace App;use function view as template;use Illuminate\Support\Facades\View as Views;class Controller{function index(){return template(view:'home',data:[]);}function fallback(){return Views::first(['absent','mail::index']);}}";
    let (db, files, templates) = setup(
        &[
            (
                "/project/vendor/laravel/framework/src/Illuminate/Foundation/helpers.php",
                r"<?php function view($view,$data=[],$mergeData=[]){}",
            ),
            ("/project/app/Controller.php", source),
        ],
        &[
            (
                "/project/resources/views/home.blade.php",
                "@include('partials.footer')",
            ),
            (
                "/project/resources/views/partials/footer.blade.php",
                "footer",
            ),
            (
                "/project/resources/views/vendor/mail/index.blade.php",
                "mail",
            ),
        ],
    );
    with_project(&db, &files, &templates, true, false, |p, g| {
        let main = g.related(
            p,
            Path::new("/project/app/Controller.php"),
            TextSize::new(source.find("index()").unwrap() as u32),
        );
        assert_eq!(main.len(), 1);
        assert!(main[0].location.path.ends_with("home.blade.php"));
        let reverse = g.related(
            p,
            Path::new("/project/resources/views/home.blade.php"),
            0.into(),
        );
        assert!(reverse
            .iter()
            .any(|h| h.kind == Kind::Render && h.location.path.ends_with("Controller.php")));
        assert!(reverse
            .iter()
            .any(|h| h.kind == Kind::Template && h.location.path.ends_with("footer.blade.php")));
        let fallback = g.related(
            p,
            Path::new("/project/app/Controller.php"),
            TextSize::new(source.find("fallback()").unwrap() as u32),
        );
        assert_eq!(fallback.len(), 1);
        assert!(fallback[0]
            .location
            .path
            .ends_with("vendor/mail/index.blade.php"));
    });
}
#[test]
fn symfony_proven_receivers_template_attribute_aliases_formats_and_loader_namespaces() {
    let source = r"<?php namespace App;use Symfony\Bundle\FrameworkBundle\Controller\AbstractController as Base;use Symfony\Bridge\Twig\Attribute\Template as Page;class Controller extends Base{function index(){return $this->render(view:'@Admin/data.xml.twig',parameters:[]);}#[Page(template:'page.html.twig')]function annotated(){return [];}}";
    let (db, files, templates) = setup(
        &[
            (
                "/project/vendor/symfony/framework-bundle/Controller/AbstractController.php",
                r"<?php namespace Symfony\Bundle\FrameworkBundle\Controller;class AbstractController{function render($view,$parameters=[],$response=null){}}",
            ),
            ("/project/src/Controller.php", source),
        ],
        &[
            (
                "/project/templates/admin/data.xml.twig",
                "{% include 'part.html.twig' %}",
            ),
            ("/project/templates/part.html.twig", "part"),
            ("/project/templates/page.html.twig", "page"),
        ],
    );
    with_project(&db, &files, &templates, false, true, |p, g| {
        let main = g.related(
            p,
            Path::new("/project/src/Controller.php"),
            TextSize::new(source.find("index()").unwrap() as u32),
        );
        assert!(
            main.iter()
                .any(|h| h.location.path.ends_with("admin/data.xml.twig")),
            "{main:?}"
        );
        let annotated = g.related(
            p,
            Path::new("/project/src/Controller.php"),
            TextSize::new(source.find("annotated()").unwrap() as u32),
        );
        assert!(
            annotated
                .iter()
                .any(|h| h.location.path.ends_with("page.html.twig")),
            "{annotated:?}"
        );
        let reverse = g.related(
            p,
            Path::new("/project/templates/admin/data.xml.twig"),
            0.into(),
        );
        assert!(reverse.iter().any(|h| h.kind == Kind::Render));
        assert!(reverse
            .iter()
            .any(|h| h.location.path.ends_with("part.html.twig")));
    });
}
#[test]
fn unrelated_render_methods_shadowed_helpers_route_names_and_literals_do_not_create_links() {
    let source = r"<?php namespace App;function view($name){}class Other{function render($name){}}class Controller{function index(Other $other){$other->render('home.html.twig');view('home');$label='home';}}";
    let (db, files, templates) = setup(
        &[
            ("/project/app/Controller.php", source),
            (
                "/project/routes/web.php",
                r"<?php Route::get('/home','Controller@index')->name('home');",
            ),
        ],
        &[
            ("/project/templates/home.html.twig", "home"),
            ("/project/resources/views/home.blade.php", "home"),
        ],
    );
    with_project(&db, &files, &templates, true, true, |p, g| {
        assert!(g
            .related(
                p,
                Path::new("/project/app/Controller.php"),
                TextSize::new(source.find("index(").unwrap() as u32)
            )
            .is_empty())
    });
}
#[test]
fn model_migration_edges_use_proven_tables_connections_aliases_and_physical_argument_ranges() {
    let user = r"<?php namespace App;class User extends \Illuminate\Database\Eloquent\Model{public function getConnectionName(){return 'tenant';}}";
    let migration = r"<?php use Illuminate\Support\Facades\Schema as S;S::connection('tenant')->create('users',function($t){$t->id();});";
    let (db, files, templates) = setup(
        &[
            (
                "/project/vendor/laravel/framework/src/Illuminate/Database/Eloquent/Model.php",
                r"<?php namespace Illuminate\Database\Eloquent;class Model{}",
            ),
            ("/project/app/User.php", user),
            ("/project/database/migrations/create_users.php", migration),
            (
                "/project/database/migrations/other_connection.php",
                r"<?php use Illuminate\Support\Facades\Schema;Schema::connection('other')->create('users',function($t){$t->id();});",
            ),
        ],
        &[],
    );
    with_project(&db, &files, &templates, true, false, |p, g| {
        let hits = g.related(
            p,
            Path::new("/project/app/User.php"),
            TextSize::new(user.find("User").unwrap() as u32),
        );
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].location.path.ends_with("create_users.php"));
        assert_eq!(&migration[hits[0].location.range], "'users'");
        let back = g.related(
            p,
            Path::new("/project/database/migrations/create_users.php"),
            0.into(),
        );
        assert!(back
            .iter()
            .any(|h| h.kind == Kind::Model && h.location.path.ends_with("User.php")));
    });
}
#[test]
fn model_migration_edges_survive_polyfilled_interfaces_and_anonymous_migrations() {
    // A real Laravel vendor: Model implements \Stringable, declared by the
    // PHP stubs and by symfony/polyfill-php80.
    let post = "<?php\nnamespace App\\Models;\n\nuse Illuminate\\Database\\Eloquent\\Model;\n\nclass Post extends Model\n{\n    protected $fillable = ['title'];\n}\n";
    let migration = "<?php\n\nuse Illuminate\\Database\\Migrations\\Migration;\nuse Illuminate\\Database\\Schema\\Blueprint;\nuse Illuminate\\Support\\Facades\\Schema;\n\nreturn new class extends Migration\n{\n    public function up(): void\n    {\n        Schema::create('posts', function (Blueprint $table) {\n            $table->id();\n        });\n    }\n};\n";
    let (db, files, templates) = setup(
        &[
            (
                "/project/vendor/laravel/framework/src/Illuminate/Database/Eloquent/Model.php",
                r"<?php namespace Illuminate\Database\Eloquent;abstract class Model implements \Stringable, \JsonSerializable{protected $connection;protected $table;public function getConnectionName(){return $this->connection;}}",
            ),
            (
                "/project/vendor/symfony/polyfill-php80/Resources/stubs/Stringable.php",
                r"<?php interface Stringable{}",
            ),
            (
                "/stubs/Core/Core_c.php",
                r"<?php interface Stringable{} interface JsonSerializable{}",
            ),
            (
                "/project/vendor/symfony/polyfill-php80/Resources/stubs/JsonSerializable.php",
                r"<?php interface JsonSerializable{}",
            ),
            ("/project/app/Models/Post.php", post),
            (
                "/project/database/migrations/2026_create_posts_table.php",
                migration,
            ),
        ],
        &[],
    );
    with_project(&db, &files, &templates, true, false, |p, g| {
        let hits = g.related(
            p,
            Path::new("/project/app/Models/Post.php"),
            TextSize::new(post.find("Post extends").unwrap() as u32),
        );
        assert!(
            hits.iter().any(|h| h.kind == Kind::Migration
                && h.location.path.ends_with("2026_create_posts_table.php")),
            "{hits:?}"
        );
    });
}
#[test]
fn doctrine_canonical_entity_metadata_aliases_associations_and_static_ddl_are_related() {
    let entity = r"<?php namespace App;use Doctrine\ORM\Mapping as ORM;use Doctrine\ORM\Mapping\Table as Storage;#[ORM\Entity]#[Storage(name:'widgets')]class Widget{#[ORM\ManyToOne(targetEntity:Other::class)]public Other $other;}#[ORM\Entity]class Other{}";
    let migration = r"<?php namespace Migrations;class Version extends \Doctrine\Migrations\AbstractMigration{function up(){ $this->addSql('CREATE TABLE widgets (id INT)');}function down(){$this->addSql('DROP TABLE unrelated');}}";
    let (db, files, templates) = setup(
        &[
            ("/project/src/Widget.php", entity),
            ("/project/migrations/Version.php", migration),
            (
                "/project/vendor/doctrine/migrations/AbstractMigration.php",
                r"<?php namespace Doctrine\Migrations;class AbstractMigration{function addSql($sql,$params=[],$types=[]){}}",
            ),
        ],
        &[],
    );
    with_project(&db, &files, &templates, false, true, |p, g| {
        let hits = g.related(
            p,
            Path::new("/project/src/Widget.php"),
            TextSize::new(entity.find("class Widget").unwrap() as u32),
        );
        assert!(
            hits.iter()
                .any(|h| h.kind == Kind::Migration && h.location.path.ends_with("Version.php")),
            "{hits:?}"
        );
        let assoc = hits.iter().find(|h| h.kind == Kind::Entity).unwrap();
        assert_eq!(&entity[assoc.location.range], "Other");
        assert_eq!(&entity[assoc.evidence.range], "$other");
    });
}
#[test]
fn dynamic_storage_fake_schema_and_sql_data_words_do_not_guess_migrations() {
    let user = r"<?php namespace App;class User extends \Illuminate\Database\Eloquent\Model{function getTable(){return getenv('TABLE');}}";
    let (db, files, templates) = setup(
        &[
            ("/project/app/User.php", user),
            (
                "/project/vendor/laravel/framework/src/Illuminate/Database/Eloquent/Model.php",
                r"<?php namespace Illuminate\Database\Eloquent;class Model{}",
            ),
            (
                "/project/database/migrations/create_users.php",
                r"<?php class Schema{static function create($n,$f){}}Schema::create('users',function($t){$t->id();});",
            ),
        ],
        &[],
    );
    with_project(&db, &files, &templates, true, false, |p, g| {
        assert!(g
            .related(p, Path::new("/project/app/User.php"), 0.into())
            .is_empty())
    });
    assert_eq!(storage::ddl_table("SELECT 'CREATE TABLE widgets'"), None);
    assert_eq!(
        storage::ddl_table("/* CREATE TABLE wrong */ ALTER TABLE `widgets` ADD x INT"),
        Some("widgets".into())
    );
}
#[test]
fn unknown_framework_or_loader_context_never_falls_back_to_coincident_paths() {
    let (db, files, templates) = setup(
        &[(
            "/project/app/C.php",
            r"<?php function index(){return view($runtime);} ",
        )],
        &[("/project/resources/views/index.blade.php", "index")],
    );
    with_project(&db, &files, &templates, false, false, |p, g| {
        assert!(g
            .related(p, Path::new("/project/app/C.php"), 0.into())
            .is_empty())
    });
}

#[test]
fn xml_entity_mapping_uses_native_table_metadata_without_treating_comments_as_records() {
    let (db, files, templates) = setup(
        &[
            (
                "/project/src/Widget.php",
                r"<?php namespace App; class Widget {}",
            ),
            (
                "/project/migrations/Version.php",
                r"<?php class Version extends \Doctrine\Migrations\AbstractMigration { function up() { $this->addSql('ALTER TABLE widgets ADD label TEXT'); } }",
            ),
            (
                "/project/vendor/doctrine/migrations/AbstractMigration.php",
                r"<?php namespace Doctrine\Migrations;class AbstractMigration{function addSql($sql,$params=[],$types=[]){}}",
            ),
        ],
        &[],
    );
    let mappings = vec![(PathBuf::from("/project/config/doctrine/Widget.orm.xml"), r#"<doctrine-mapping><!-- <entity name="App\Missing" table="widgets"/> --><entity name="App\Widget" table="widgets"/></doctrine-mapping>"#.into())];
    with_project(&db, &files, &templates, false, true, |base, _| {
        let project = Project {
            doctrine_xml: &mappings,
            ..*base
        };
        let graph = collect(&project);
        let hits = graph.related(
            &project,
            Path::new("/project/src/Widget.php"),
            TextSize::new(28),
        );
        assert!(
            hits.iter().any(|hit| hit.kind == Kind::Migration),
            "{hits:?}"
        );
    });
}
