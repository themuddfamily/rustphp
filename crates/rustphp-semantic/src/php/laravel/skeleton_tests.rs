//! Acceptance fixtures against a real Laravel 12 skeleton (gated: they pass
//! trivially when the skeleton under `~/.local/share/rustphp-tools/laravel-app`
//! is absent). The skeleton was created with `composer create-project
//! laravel/laravel` (12.x), `composer require --dev barryvdh/laravel-ide-helper
//! pestphp/pest-plugin-laravel livewire/livewire spatie/laravel-route-attributes`,
//! an SQLite database with the default migrations run, `php artisan
//! ide-helper:models -N`, and a handful of application fixtures (a controller
//! with attribute routes, a `scopeActive` on `User`, a Livewire `Counter`
//! component, a Pest feature test and a Blade view with `asset()`/`@vite`).
use super::*;
use crate::php::{
    db::{MemberKind, MemorySource, PhpSource},
    laravel::{
        actions::{ActionProject, ActionTarget},
        eloquent::{Eloquent, BUILDER, COLLECTION},
        livewire::LivewireProject,
        model_helpers::ModelHelperPolicy,
        routes::{project_routes_with_sources, Route},
    },
    pest::Pest,
    query::type_at,
    PhpDb, PhpType,
};
use rustphp_core::TextSize;

fn generic(fqn: &str, args: Vec<PhpType>) -> PhpType {
    PhpType::Named {
        fqn: fqn.into(),
        args,
    }
}
use std::{collections::BTreeMap, sync::Arc, sync::OnceLock};

const ROOT: &str = "/root/.local/share/rustphp-tools/laravel-app";
const USER: &str = "App\\Models\\User";
const CONTROLLER: &str = "App\\Http\\Controllers\\UserController";

fn root() -> Option<&'static Path> {
    let root = Path::new(ROOT);
    (root
        .join("vendor/laravel/framework/src/Illuminate")
        .is_dir()
        && root.join("_ide_helper_models.php").is_file()
        && root
            .join("app/Http/Controllers/UserController.php")
            .is_file())
    .then_some(root)
}

/// The skeleton's application, test and relevant vendor sources, parsed once.
fn memory(root: &Path) -> Arc<MemorySource> {
    static SOURCE: OnceLock<Arc<MemorySource>> = OnceLock::new();
    SOURCE
        .get_or_init(|| {
            let source = MemorySource::new();
            for dir in ["app", "bootstrap", "routes", "database", "tests", "config"] {
                source.insert_dir(&root.join(dir));
            }
            let framework = root.join("vendor/laravel/framework/src/Illuminate");
            for dir in [
                "Auth",
                "Collections",
                "Container",
                "Contracts",
                "Database",
                "Foundation",
                "Http",
                "Notifications",
                "Routing",
                "Support",
                "Testing",
            ] {
                source.insert_dir(&framework.join(dir));
            }
            source.insert_dir(&root.join("vendor/pestphp/pest-plugin-laravel/src"));
            source.insert_dir(&root.join("vendor/pestphp/pest/src"));
            source.insert_dir(&root.join("vendor/livewire/livewire/src"));
            source.insert_dir(&root.join("vendor/spatie/laravel-route-attributes/src"));
            if let Ok(text) = std::fs::read_to_string(root.join("_ide_helper_models.php")) {
                source.insert(root.join("_ide_helper_models.php"), &text);
            }
            Arc::new(source)
        })
        .clone()
}

/// Like the IDE's index source: declarations from the parsed files, project
/// or library provenance by location, other file texts (Blade views) from disk.
struct SkeletonSource {
    root: PathBuf,
    memory: Arc<MemorySource>,
}

impl PhpSource for SkeletonSource {
    fn origin(&self, path: &Path) -> Option<crate::php::db::SymbolScope> {
        use crate::php::db::SymbolScope;
        path.starts_with(&self.root).then(|| {
            if path.starts_with(self.root.join("vendor")) {
                SymbolScope::Library
            } else {
                SymbolScope::Project
            }
        })
    }
    fn namespace_files(&self, namespace: &str) -> Option<crate::php::db::NamespaceFiles> {
        self.memory.namespace_files(namespace)
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.class_files(fqn)
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.function_files(fqn)
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.memory.constant_files(fqn)
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        self.memory.read(path).or_else(|| {
            path.starts_with(&self.root)
                .then(|| std::fs::read_to_string(path).ok().map(Arc::from))
                .flatten()
        })
    }
    fn reads_disk(&self) -> bool {
        true
    }
    fn revision(&self) -> u64 {
        self.memory.revision()
    }
}

fn database(root: &Path) -> (PhpDb, Arc<Eloquent>) {
    let db = PhpDb::new(Arc::new(SkeletonSource {
        root: root.to_path_buf(),
        memory: memory(root),
    }));
    let eloquent = Arc::new(Eloquent::new(root));
    db.add_extension(eloquent.clone());
    db.add_extension(Arc::new(Pest::new(root)));
    db.set_model_helper_policy(ModelHelperPolicy::from_project(root, true));
    (db, eloquent)
}

fn at(db: &PhpDb, path: &Path, src: &str, needle: &str) -> String {
    let offset = src
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} not in source"));
    format!("{:?}", type_at(db, path, TextSize::new(offset as u32)))
}

fn empty_aliases() -> &'static BTreeMap<String, String> {
    static ALIASES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    ALIASES.get_or_init(BTreeMap::new)
}

fn skeleton_routes(root: &Path) -> Vec<Route> {
    project_routes_with_sources(root, &BTreeMap::new())
}

#[test]
fn generated_model_helper_overlays_the_real_model_without_replacing_it() {
    let Some(root) = root() else { return };
    let (db, _) = database(root);
    let policy = ModelHelperPolicy::from_project(root, true).expect("policy");
    assert!(policy.admitted, "{policy:?}");
    assert_eq!(
        policy.files,
        [root.join("_ide_helper_models.php")],
        "{policy:?}"
    );
    let physical = db.declared_class(USER).expect("User");
    assert!(
        physical.location.path.ends_with("app/Models/User.php"),
        "{:?}",
        physical.location.path
    );
    assert_eq!(
        db.class_declaration_files(USER),
        [root.join("app/Models/User.php")]
    );
    let user = PhpType::named(USER);
    let email = db
        .member(&user, MemberKind::Property, "email")
        .expect("@property string $email from the helper");
    assert!(email.magic);
    assert_eq!(email.ty, PhpType::String);
    assert!(email.location.path.ends_with("_ide_helper_models.php"));
    let verified = db
        .member(&user, MemberKind::Property, "email_verified_at")
        .expect("nullable Carbon property");
    assert!(
        format!("{:?}", verified.ty).contains("Carbon"),
        "{:?}",
        verified.ty
    );
    let where_email = db
        .member(&user, MemberKind::Method, "whereEmail")
        .expect("@method static … whereEmail()");
    assert!(where_email.magic);
    let factory = db
        .member(&user, MemberKind::Method, "factory")
        .expect("factory()");
    assert!(
        format!("{:?}", factory.ty).contains("UserFactory"),
        "{:?}",
        factory.ty
    );
    // The real method keeps its physical declaration.
    let scope = db
        .member(&user, MemberKind::Method, "scopeActive")
        .expect("scopeActive");
    assert!(!scope.magic);
    assert!(scope.location.path.ends_with("app/Models/User.php"));
}

/// `php artisan route:list --json` of the application's own routes.
fn artisan_route_list(root: &Path) -> Option<Vec<serde_json::Value>> {
    let mut child = std::process::Command::new("php")
        .args(["artisan", "route:list", "--json"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut stdout, &mut text).ok()?;
        Some(text)
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let text = reader.join().ok()??;
    let routes: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
    Some(
        routes
            .into_iter()
            // Application routes: closures report their routes/ file, controller
            // actions report no path but an `App\` action; framework/package
            // routes (Livewire, storage, health) report vendor/ or a vendor class.
            .filter(|route| match route["path"].as_str() {
                Some(path) => !path.starts_with("vendor/"),
                None => route["action"]
                    .as_str()
                    .is_some_and(|action| action.starts_with("App\\")),
            })
            .collect(),
    )
}

#[test]
fn routes_index_matches_artisan_route_list() {
    let Some(root) = root() else { return };
    let listed = match artisan_route_list(root) {
        Some(listed) => listed,
        None => {
            eprintln!("php artisan route:list unavailable; skipping the cross-check");
            return;
        }
    };
    assert!(listed.len() >= 6, "{listed:?}");
    let routes = skeleton_routes(root);
    for entry in &listed {
        let uri = entry["uri"].as_str().unwrap_or_default();
        let name = entry["name"].as_str();
        let action = entry["action"].as_str().unwrap_or_default();
        let methods: Vec<&str> = entry["method"]
            .as_str()
            .unwrap_or_default()
            .split('|')
            .collect();
        let found = routes
            .iter()
            .find(|route| route.uri == uri && route.name.as_deref() == name)
            .unwrap_or_else(|| {
                panic!(
                    "artisan route {methods:?} {uri} {name:?} missing: {:?}",
                    routes
                        .iter()
                        .map(|r| (r.uri.as_str(), r.name.as_deref()))
                        .collect::<Vec<_>>()
                )
            });
        for method in methods {
            assert!(
                found.methods.iter().any(|m| m == method),
                "{uri}: {method} not in {:?}",
                found.methods
            );
        }
        match action {
            "Closure" => assert!(found.controller.is_none(), "{found:?}"),
            action => {
                let (class, method) = action.split_once('@').unwrap();
                assert_eq!(
                    found
                        .controller
                        .as_ref()
                        .map(|(c, m)| (c.as_str(), m.as_str())),
                    Some((class, method)),
                    "{uri}"
                );
            }
        }
    }
    // Nothing is registered in the index that Artisan does not know.
    for route in routes
        .iter()
        .filter(|r| !r.file.starts_with(root.join("vendor")))
    {
        assert!(
            listed
                .iter()
                .any(|entry| entry["uri"].as_str() == Some(route.uri.as_str())
                    && entry["name"].as_str() == route.name.as_deref()),
            "{route:?} is not listed by artisan"
        );
    }
}

#[test]
fn attribute_routes_are_collected_from_the_controller() {
    let Some(root) = root() else { return };
    let routes = skeleton_routes(root);
    let edit = routes
        .iter()
        .find(|r| r.name.as_deref() == Some("users.edit"))
        .unwrap_or_else(|| panic!("{routes:?}"));
    assert_eq!(edit.uri, "admin/users/{user}/edit");
    assert_eq!(edit.methods, ["GET", "HEAD"]);
    assert_eq!(
        edit.controller,
        Some((CONTROLLER.to_string(), "edit".to_string()))
    );
    assert!(edit
        .file
        .ends_with("app/Http/Controllers/UserController.php"));
    assert!(edit.details.method_location.is_some());
    assert_eq!(
        edit.details.provider.as_deref(),
        Some("spatie/laravel-route-attributes")
    );
    let update = routes
        .iter()
        .find(|r| r.name.as_deref() == Some("users.update"))
        .unwrap();
    assert_eq!(update.uri, "admin/users/{user}");
    assert_eq!(update.methods, ["POST"]);
}

fn action_targets(root: &Path, marked: &str) -> Vec<ActionTarget> {
    let (db, _) = database(root);
    let routes = skeleton_routes(root);
    let offset = TextSize::new(marked.find('¦').unwrap() as u32);
    let text = marked.replacen('¦', "", 1);
    let path = root.join("routes/demo.php");
    db.set_overlay(&path, &text);
    let project = ActionProject {
        db: &db,
        routes: &routes,
        facade_aliases: empty_aliases(),
        source_paths: &[],
        cancellation: None,
    };
    let context = project.context(&path, offset).expect("action context");
    project.complete(&context)
}

#[test]
fn action_array_completion_lists_the_real_controller_methods() {
    let Some(root) = root() else { return };
    let targets = action_targets(
        root,
        "<?php use App\\Http\\Controllers\\UserController;\n$url = action([UserController::class, '¦']);\n",
    );
    let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
    for method in ["index", "show", "edit", "update"] {
        assert!(names.contains(&method), "{method}: {names:?}");
    }
    assert!(!names.contains(&"__construct"), "{names:?}");
    let index = targets.iter().find(|t| t.name == "index").unwrap();
    assert!(index.registered, "{index:?}");
    assert!(index
        .location
        .path
        .ends_with("app/Http/Controllers/UserController.php"));
}

#[test]
fn scopes_factories_and_collections_type_on_the_real_models() {
    let Some(root) = root() else { return };
    let (db, eloquent) = database(root);
    let path = root.join("app/demo.php");
    let src = "<?php\nuse App\\Models\\User;\n$q = User::query()->active();\n$w = User::where('name', 'x')->active()->whereEmail('a');\n$u = User::factory()->create();\n$n = User::factory()->count(3)->create();\n$all = User::query()->active()->get();\n$first = $all->first();\n";
    db.set_overlay(&path, src);
    let builder = format!("{:?}", generic(BUILDER, vec![PhpType::named(USER)]));
    assert_eq!(at(&db, &path, src, "$q ="), format!("Some({builder})"));
    assert_eq!(at(&db, &path, src, "$w ="), format!("Some({builder})"));
    assert_eq!(
        at(&db, &path, src, "$u ="),
        format!("Some({:?})", PhpType::named(USER))
    );
    let collection = format!(
        "{:?}",
        generic(COLLECTION, vec![PhpType::Int, PhpType::named(USER)])
    );
    assert_eq!(at(&db, &path, src, "$n ="), format!("Some({collection})"));
    assert_eq!(at(&db, &path, src, "$all ="), format!("Some({collection})"));
    assert_eq!(
        at(&db, &path, src, "$first ="),
        format!("Some({:?})", PhpType::nullable(PhpType::named(USER)))
    );
    let active = db
        .member(
            &generic(BUILDER, vec![PhpType::named(USER)]),
            MemberKind::Method,
            "active",
        )
        .expect("scopeActive as a builder method");
    assert!(active.location.path.ends_with("app/Models/User.php"));
    let columns: Vec<String> = eloquent
        .column_names(&db, USER)
        .into_iter()
        .map(|c| c.name)
        .collect();
    for column in ["id", "name", "email", "email_verified_at", "remember_token"] {
        assert!(columns.contains(&column.to_string()), "{columns:?}");
    }
}

#[test]
fn asset_mix_and_vite_paths_resolve_against_public_and_resources() {
    use crate::php::frontend::{
        asset_problems, asset_query_at, candidates_for_query, resolve_query,
    };
    let Some(root) = root() else { return };
    let view = root.join("resources/views/users/index.blade.php");
    let text = std::fs::read_to_string(&view).unwrap();
    let logo = text.find("images/logo.png").unwrap() + 3;
    let query = asset_query_at(&text, logo).expect("asset() query");
    assert_eq!(
        resolve_query(root, &query, &[]),
        [root.join("public/images/logo.png")]
    );
    let names = candidates_for_query(root, &query, &[]);
    assert!(names.iter().any(|n| n == "images/logo.png"), "{names:?}");
    let css = text.find("resources/css/app.css").unwrap() + 3;
    let query = asset_query_at(&text, css).expect("@vite query");
    // The entry source first, then its built file from public/build/manifest.json.
    assert_eq!(
        resolve_query(root, &query, &[]),
        [
            root.join("resources/css/app.css"),
            root.join("public/build/assets/app.css")
        ]
    );
    let names = candidates_for_query(root, &query, &[]);
    assert!(
        names.iter().any(|n| n == "resources/js/app.js"),
        "{names:?}"
    );
    assert!(asset_problems(root, &text, &[]).is_empty());
    let broken = text.replace("images/logo.png", "images/missing.png");
    let problems = asset_problems(root, &broken, &[]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].message.contains("missing.png"), "{problems:?}");
    let mixed = "<?php echo mix('css/app.css'); echo asset('images/logo.png'); echo Vite::asset('resources/js/app.js');";
    assert!(asset_query_at(mixed, mixed.find("css/app").unwrap()).is_some());
    let vite = asset_query_at(mixed, mixed.find("resources/js").unwrap()).unwrap();
    assert_eq!(
        resolve_query(root, &vite, &[]),
        [
            root.join("resources/js/app.js"),
            root.join("public/build/assets/app.js")
        ]
    );
}

#[test]
fn validation_rule_strings_complete_and_validate_against_the_framework() {
    use crate::php::laravel::validation::{contexts, Index};
    let Some(root) = root() else { return };
    let index = Index::build(root, &[]);
    for rule in [
        "required",
        "email",
        "unique",
        "max",
        "string",
        "exists",
        "confirmed",
    ] {
        let found = index.find(rule).unwrap_or_else(|| panic!("{rule}"));
        assert!(!found.custom, "{rule}: {found:?}");
        assert!(
            found
                .file
                .starts_with(root.join("vendor/laravel/framework")),
            "{found:?}"
        );
    }
    let controller =
        std::fs::read_to_string(root.join("app/Http/Controllers/UserController.php")).unwrap();
    let found: Vec<String> = contexts(&controller).into_iter().map(|c| c.name).collect();
    for rule in ["required", "string", "max", "email"] {
        assert!(found.contains(&rule.to_string()), "{found:?}");
    }
    // `'unique:users,email,'.$user->id` is a computed rule: opaque, not guessed.
    assert!(!found.contains(&"unique".to_string()), "{found:?}");
    assert!(index.problems(&contexts(&controller)).is_empty());
    let request =
        std::fs::read_to_string(root.join("app/Http/Requests/StoreUserRequest.php")).unwrap();
    let found: Vec<String> = contexts(&request).into_iter().map(|c| c.name).collect();
    assert!(found.contains(&"unique".to_string()), "{found:?}");
    assert!(index.problems(&contexts(&request)).is_empty());
    let typo = request.replace("required|email", "requird|email");
    let problems = index.problems(&contexts(&typo));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].message.contains("requird"), "{problems:?}");
}

#[test]
fn pest_laravel_plugin_functions_type_responses_and_test_case() {
    let Some(root) = root() else { return };
    let (db, _) = database(root);
    let path = root.join("tests/Feature/UserPageTest.php");
    let src = std::fs::read_to_string(&path).unwrap();
    assert!(
        at(&db, &path, &src, "$user = User").contains("App\\\\Models\\\\User"),
        "{}",
        at(&db, &path, &src, "$user = User")
    );
    let response = at(&db, &path, &src, "$response =");
    assert!(
        response.contains("Illuminate\\\\Testing\\\\TestResponse"),
        "{response}"
    );
    let acting = at(&db, &path, &src, "actingAs($user)");
    assert!(
        acting.contains("Illuminate\\\\Foundation\\\\Testing\\\\TestCase"),
        "{acting}"
    );
    let direct = at(&db, &path, &src, "get('/users')->assertOk");
    assert!(
        direct.contains("Illuminate\\\\Testing\\\\TestResponse"),
        "{direct}"
    );
}

#[test]
fn livewire_component_properties_and_actions_complete_in_blade() {
    use crate::php::laravel::livewire::{complete, resolve_at};
    let Some(root) = root() else { return };
    let (db, _) = database(root);
    let files = vec![root.join("app/Livewire/Counter.php")];
    let project = LivewireProject {
        db: &db,
        root,
        php_files: &files,
        cancellation: None,
    };
    let view = root.join("resources/views/livewire/counter.blade.php");
    let ctx = project
        .component_context(&view)
        .expect("Counter component context");
    assert!(
        ctx.properties.contains_key("count"),
        "{:?}",
        ctx.properties.keys()
    );
    assert!(ctx.properties.contains_key("title"));
    assert!(
        ctx.actions.contains_key("increment"),
        "{:?}",
        ctx.actions.keys()
    );
    assert!(ctx.actions.contains_key("clear"));
    assert!(!ctx.actions.contains_key("render"));
    let text = r#"<button wire:click="inc"><input wire:model="ti">"#;
    let completion = complete(&project, &ctx, text, text.find("inc\"").unwrap() + 3).unwrap();
    assert_eq!(
        completion
            .items
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["increment"]
    );
    let completion = complete(&project, &ctx, text, text.find("ti\"").unwrap() + 2).unwrap();
    assert_eq!(
        completion
            .items
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["title"]
    );
    let text = r#"<button wire:click="increment">"#;
    let symbol = resolve_at(&project, &ctx, text, text.find("increment").unwrap() + 3).unwrap();
    assert!(symbol.callable);
    assert!(symbol.location.path.ends_with("app/Livewire/Counter.php"));
}

/// Go to Related Symbol on the skeleton's `User` model, which the generated
/// `_ide_helper_models.php` duplicates, still reaches the users migration.
#[test]
fn related_symbol_links_the_helper_duplicated_user_model_to_its_migration() {
    let Some(root) = root() else { return };
    let (db, _) = database(root);
    let mut php_files = Vec::new();
    for dir in ["app", "database"] {
        collect_php(&root.join(dir), &mut php_files);
    }
    php_files.push(root.join("_ide_helper_models.php"));
    php_files.sort();
    let project = crate::php::related::Project {
        root,
        db: &db,
        php_files: &php_files,
        templates: &[],
        doctrine_xml: &[],
        twig_loader: None,
        laravel: true,
        symfony: false,
        blade_directives: &[],
        cancellation: None,
    };
    let graph = crate::php::related::collect(&project);
    let user = root.join("app/Models/User.php");
    let src = std::fs::read_to_string(&user).unwrap();
    let offset = src.find("class User").unwrap() + "class ".len();
    let hits = graph.related(&project, &user, TextSize::new(offset as u32));
    assert!(
        hits.iter()
            .any(|h| h.kind == crate::php::related::Kind::Migration
                && h.location
                    .path
                    .ends_with("database/migrations/0001_01_01_000000_create_users_table.php")),
        "{hits:?}"
    );
}

fn collect_php(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_php(&path, out);
        } else if path.extension().is_some_and(|e| e == "php") {
            out.push(path);
        }
    }
}
