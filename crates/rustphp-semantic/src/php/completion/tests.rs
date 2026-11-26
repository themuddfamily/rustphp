use super::*;
use crate::php::db::MemorySource;

const MODELS: &[(&str, &str)] = &[
    (
        "/p/src/Models/Model.php",
        "<?php namespace App\\Models;\nabstract class Model {\n public function save(array $options = []): bool {}\n protected function guard(): void {}\n private function secret(): void {}\n public static function query(): Builder {}\n public function __get($name) {}\n abstract public function table(): string;\n}\n",
    ),
    (
        "/p/src/Models/User.php",
        "<?php namespace App\\Models;\n/**\n * @property string $email\n * @method static User firstWhere(string $column, mixed $value)\n */\nclass User extends Model {\n public const ADMIN = 'admin';\n public ?string $name = null;\n public static int $count = 0;\n public function __construct(string $name = '') {}\n public function posts(): array {}\n public function table(): string {}\n}\n",
    ),
    (
        "/p/src/Models/Builder.php",
        "<?php namespace App\\Models;\nclass Builder { public function where(string $c, $v = null): static {} }\n",
    ),
    (
        "/p/src/Status.php",
        "<?php namespace App;\nenum Status: string { case Active = 'a'; case Banned = 'b'; public function label(): string {} }\n",
    ),
    (
        "/p/src/helpers.php",
        "<?php namespace App\\Support;\nfunction format_name(string $n): string {}\nconst VERSION = '1';\n",
    ),
    (
        "/p/vendor/acme/http/src/Client.php",
        "<?php namespace Acme\\Http;\nclass Client { public function get(string $url): Response {} }\nclass Response {}\nclass ClientException extends \\Exception {}\n",
    ),
    (
        "/p/stubs/standard/standard.php",
        "<?php\nfunction strlen(string $string): int {}\nfunction str_contains(string $haystack, string $needle): bool {}\nclass Exception { public function getMessage(): string {} }\ninterface JsonSerializable { public function jsonSerialize(): mixed; }\n",
    ),
];

fn db() -> PhpDb {
    let source = MemorySource::new();
    for (path, text) in MODELS {
        source.insert(*path, text);
    }
    PhpDb::new(Arc::new(source))
}

const PATH: &str = "/p/src/Http/Controller.php";

fn run(db: &PhpDb, code: &str, options: &CompletionOptions) -> (PhpCompletion, String) {
    let offset = code.find('|').expect("caret");
    let text = code.replacen('|', "", 1);
    let c = complete(db, Path::new(PATH), &text, offset, options);
    (c, text)
}

fn labels(c: &PhpCompletion) -> Vec<String> {
    c.items.iter().map(|i| i.label.to_string()).collect()
}

fn basic(db: &PhpDb, code: &str) -> PhpCompletion {
    run(db, code, &CompletionOptions::default()).0
}

fn find<'a>(c: &'a PhpCompletion, label: &str) -> Option<(usize, &'a CompletionItem)> {
    c.items.iter().enumerate().find(|(_, i)| i.label == label)
}

#[test]
fn members_after_arrow_with_visibility_magic_and_static_context() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nfunction f(User $user) {\n    $user->|\n}\n",
    );
    let l = labels(&c);
    for want in ["save", "posts", "table", "name", "email"] {
        assert!(l.contains(&want.to_string()), "{want} in {l:?}");
    }
    for unwanted in [
        "guard",
        "secret",
        "count",
        "ADMIN",
        "__get",
        "__construct",
        "query",
    ] {
        assert!(!l.contains(&unwanted.to_string()), "{unwanted} in {l:?}");
    }
    let (_, save) = find(&c, "save").unwrap();
    assert_eq!(save.insert, "save()");
    assert_eq!(save.caret_offset, Some(5), "caret inside the parentheses");
    assert_eq!(save.detail, "(array $options = []): bool");
    let (_, posts) = find(&c, "posts").unwrap();
    assert_eq!(posts.caret_offset, None);
    assert_eq!(find(&c, "name").unwrap().1.detail, "?string");
    // Inside the class: protected and private members too; `?->` and a prefix.
    let c = basic(
        &db,
        "<?php namespace App\\Models;\nclass Admin extends User {\n public function x(?User $u) {\n  $this->gu|\n }\n}\n",
    );
    assert_eq!(labels(&c), vec!["guard"]);
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nfunction f(?User $u) { $u?->po| }\n",
    );
    assert_eq!(labels(&c), vec!["posts"]);
    // Chained calls through `static` return types.
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nUser::query()->where('a')->|\n",
    );
    assert!(
        labels(&c).contains(&"where".to_string()),
        "{:?}",
        labels(&c)
    );
}

#[test]
fn static_access_constants_enum_cases_and_parent() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nUser::|\n",
    );
    let l = labels(&c);
    for want in ["ADMIN", "query", "firstWhere", "$count", "class"] {
        assert!(l.contains(&want.to_string()), "{want} in {l:?}");
    }
    assert!(!l.contains(&"save".to_string()), "{l:?}");
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nUser::$|\n",
    );
    assert_eq!(labels(&c), vec!["$count"]);
    let c = basic(&db, "<?php namespace App;\nStatus::|\n");
    let l = labels(&c);
    assert!(
        l.contains(&"Active".into()) && l.contains(&"Banned".into()),
        "{l:?}"
    );
    assert_eq!(find(&c, "Active").unwrap().1.detail, "case of Status");
    let c = basic(
        &db,
        "<?php namespace App\\Models;\nclass Admin extends User {\n public function save(array $o = []): bool { return parent::| }\n}\n",
    );
    let l = labels(&c);
    assert!(
        l.contains(&"save".into()) && l.contains(&"__construct".into()),
        "{l:?}"
    );
}

#[test]
fn variables_in_scope_this_and_superglobals() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App\\Models;\nclass Admin extends User {\n public function run(int $limit) {\n  $total = 0;\n  $|\n }\n}\n",
    );
    let l = labels(&c);
    for want in ["$limit", "$total", "$this", "$_GET"] {
        assert!(l.contains(&want.to_string()), "{want} in {l:?}");
    }
    assert_eq!(find(&c, "$limit").unwrap().1.detail, "int");
    assert_eq!(c.prefix_start, TextSize::new(
        "<?php namespace App\\Models;\nclass Admin extends User {\n public function run(int $limit) {\n  $total = 0;\n  ".len() as u32
    ));
    // Parameters at the very start of the body; a typed prefix.
    let c = basic(&db, "<?php\nfunction f(string $name, int $nth) { $n| }\n");
    assert_eq!(labels(&c), vec!["$name", "$nth"]);
    // Parameter names from the type.
    let c = basic(
        &db,
        "<?php\nuse App\\Models\\Builder;\nfunction f(Builder $|) {}\n",
    );
    assert_eq!(labels(&c), vec!["$builder"]);
    assert_eq!(
        names_for_type("UserRepository"),
        vec!["userRepository", "repository"]
    );
    assert_eq!(names_for_type("HTTPClient"), vec!["httpClient", "client"]);
}

#[test]
fn classes_with_auto_import_fqn_and_second_press() {
    let db = db();
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\n\nuse App\\Models\\Model;\n\n$x = new Us|\n",
        &CompletionOptions::default(),
    );
    let (i, user) = find(&c, "User").unwrap();
    assert_eq!(user.insert, "User()");
    assert_eq!(user.caret_offset, Some(5), "constructor has parameters");
    assert_eq!(user.detail, "App\\Models");
    assert_eq!(
        c.imports[i],
        Some(("use".into(), "App\\Models\\User".into()))
    );
    // Already imported: no import.
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\Model;\nMod|\n",
    );
    let (i, _) = find(&c, "Model").unwrap();
    assert_eq!(c.imports[i], None);
    // A file without a namespace inserts the qualified name unless configured.
    let c = basic(&db, "<?php\n$b = new Buil|\n");
    let (i, b) = find(&c, "Builder").unwrap();
    assert_eq!(
        (b.insert.as_str(), &c.imports[i]),
        ("\\App\\Models\\Builder()", &None)
    );
    let options = CompletionOptions {
        import_in_file: true,
        ..Default::default()
    };
    let (c, _) = run(&db, "<?php\n$b = new Buil|\n", &options);
    let (i, b) = find(&c, "Builder").unwrap();
    assert_eq!(b.insert, "Builder()");
    assert_eq!(
        c.imports[i],
        Some(("use".into(), "App\\Models\\Builder".into()))
    );
    // Library classes on the second press (a prefix with no project match also finds them).
    let c = basic(&db, "<?php namespace App;\nfunction f(C| $c) {}\n");
    assert!(
        find(&c, "Client").is_some(),
        "no first-tier match: {:?}",
        labels(&c)
    );
    let c = basic(&db, "<?php namespace App;\nfunction f(| $c) {}\n");
    assert!(find(&c, "Client").is_none() && c.more_on_second_press);
    let (c, _) = run(
        &db,
        "<?php namespace App;\nfunction f(| $c) {}\n",
        &CompletionOptions {
            second_press: true,
            ..Default::default()
        },
    );
    assert!(find(&c, "Client").is_some());
    assert!(find(&c, "int").is_some(), "type keywords");
    // Excluded namespaces.
    let (c, _) = run(
        &db,
        "<?php namespace App;\nnew Cli|\n",
        &CompletionOptions {
            excluded: vec!["Acme\\Http".into()],
            second_press: true,
            ..Default::default()
        },
    );
    assert!(find(&c, "Client").is_none());
}

#[test]
fn functions_constants_keywords_and_qualified_names() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nfunction g() {\n  str|\n}\n",
    );
    let (i, f) = find(&c, "strlen").unwrap();
    assert_eq!((f.insert.as_str(), &c.imports[i]), ("strlen()", &None));
    assert!(find(&c, "str_contains").is_some());
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nstrl|\n",
        &CompletionOptions {
            fqn_global_functions: true,
            ..Default::default()
        },
    );
    assert_eq!(find(&c, "strlen").unwrap().1.insert, "\\strlen()");
    let c = basic(&db, "<?php namespace App\\Http;\nformat|\n");
    let (i, f) = find(&c, "format_name").unwrap();
    assert_eq!(f.insert, "format_name()");
    assert_eq!(
        c.imports[i],
        Some(("use function".into(), "App\\Support\\format_name".into()))
    );
    let c = basic(&db, "<?php namespace App\\Http;\nVERS|\n");
    let (i, _) = find(&c, "VERSION").unwrap();
    assert_eq!(
        c.imports[i],
        Some(("use const".into(), "App\\Support\\VERSION".into()))
    );
    // Statement keywords at a statement start, expression keywords elsewhere.
    let c = basic(&db, "<?php\nfunction g() {\n  fore|\n}\n");
    assert!(find(&c, "foreach").is_some());
    let c = basic(&db, "<?php\n$a = ma|\n");
    assert!(find(&c, "match").is_some() && find(&c, "foreach").is_none());
    let c = basic(&db, "<?php\nfunction g($a) { if ($a ins|) {} }\n");
    assert!(find(&c, "instanceof").is_some(), "{:?}", labels(&c));
    // Qualified: the namespace's declarations and sub-namespaces.
    let c = basic(&db, "<?php\n$u = new \\App\\Models\\U|\n");
    let (i, u) = find(&c, "User").unwrap();
    assert_eq!((u.insert.as_str(), &c.imports[i]), ("User()", &None));
    let c = basic(&db, "<?php\nuse App\\|\n");
    let l = labels(&c);
    assert!(
        l.contains(&"Models".into())
            && l.contains(&"Support".into())
            && l.contains(&"Status".into()),
        "{l:?}"
    );
    let c = basic(&db, "<?php\nuse function App\\Support\\|\n");
    assert_eq!(labels(&c), vec!["format_name"]);
    let c = basic(&db, "<?php\nnamespace App\\|\n");
    assert!(labels(&c).contains(&"Models".into()), "{:?}", labels(&c));
}

#[test]
fn declaration_contexts() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App;\nclass Mine implements Json| {}\n",
    );
    assert_eq!(labels(&c), vec!["JsonSerializable"]);
    let c = basic(&db, "<?php namespace App;\nclass Mine extends Mod| {}\n");
    assert_eq!(labels(&c), vec!["Model"]);
    let c = basic(&db, "<?php namespace App;\ntry {} catch (Cl|) {}\n");
    assert!(
        labels(&c).contains(&"ClientException".into()),
        "{:?}",
        labels(&c)
    );
    let c = basic(&db, "<?php namespace App;\nclass Mine {\n  pub|\n}\n");
    assert_eq!(labels(&c), vec!["public"]);
    let c = basic(&db, "<?php namespace App;\nclass Mine {\n  public |\n}\n");
    assert!(
        find(&c, "function").is_some() && find(&c, "int").is_some() && find(&c, "Status").is_some(),
        "{:?}",
        labels(&c)
    );
    // Overrides and magic methods after `function` in a class body.
    let c = basic(
        &db,
        "<?php namespace App\\Models;\nclass Admin extends Model {\n  public function |\n}\n",
    );
    let (_, t) = find(&c, "table").unwrap();
    assert_eq!(
        (t.insert.as_str(), t.detail.as_str()),
        ("public function table(): string", "implement Model")
    );
    let (_, s) = find(&c, "save").unwrap();
    assert_eq!(s.insert, "public function save(array $options = []): bool");
    assert!(find(&c, "secret").is_none() && find(&c, "__toString").is_some());
}

#[test]
fn named_arguments_doc_comments_and_array_keys() {
    let db = db();
    let c = basic(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nUser::firstWhere(|);\n",
    );
    assert!(
        find(&c, "column:").is_some() && find(&c, "value:").is_some(),
        "{:?}",
        labels(&c)
    );
    assert_eq!(find(&c, "column:").unwrap().1.insert, "column: ");
    let c = basic(&db, "<?php\n/**\n * @pa|\n */\nfunction f($a) {}\n");
    assert!(labels(&c).contains(&"param".into()));
    let c = basic(&db, "<?php\n/**\n * @psalm-sup|\n */\nfunction f($a) {}\n");
    assert!(
        labels(&c).contains(&"psalm-suppress".into()),
        "{:?}",
        labels(&c)
    );
    let c = basic(
        &db,
        "<?php\n/**\n * @phpstan-ign|\n */\nfunction f($a) {}\n",
    );
    assert!(
        labels(&c).contains(&"phpstan-ignore-next-line".into()),
        "{:?}",
        labels(&c)
    );
    let c = basic(&db, "<?php\n/**\n * @dataProv|\n */\nfunction f($a) {}\n");
    assert_eq!(labels(&c), vec!["dataProvider"]);
    let c = basic(&db, "<?php\n/**\n * {@inh|\n */\nfunction f($a) {}\n");
    assert!(
        labels(&c).contains(&"inheritDoc".into()),
        "{:?}",
        labels(&c)
    );
    let c = basic(
        &db,
        "<?php\n/**\n * @phpstan-assert Stri|\n */\nfunction f($a) {}\n",
    );
    assert!(labels(&c).contains(&"string".into()), "{:?}", labels(&c));
    let c = basic(&db, "<?php\n/**\n * @param Stri|\n */\nfunction f($a) {}\n");
    assert!(labels(&c).contains(&"string".into()), "{:?}", labels(&c));
    let c = basic(
        &db,
        "<?php namespace App;\n/**\n * @param Us|\n */\nfunction f($a) {}\n",
    );
    let (i, _) = find(&c, "User").unwrap();
    assert_eq!(
        c.imports[i],
        Some(("use".into(), "App\\Models\\User".into()))
    );
    let c = basic(
        &db,
        "<?php\n/**\n * @param string $|\n */\nfunction f(string $first, int $second) {}\n",
    );
    assert_eq!(labels(&c), vec!["$first", "$second"]);
    let c = basic(
        &db,
        "<?php\n$row = ['id' => 1, 'name' => 'x'];\necho $row['|'];\n",
    );
    assert_eq!(labels(&c), vec!["id", "name"]);
    let c = basic(&db, "<?php\n// $user->|\n");
    assert!(c.items.is_empty());
}

#[test]
fn documented_string_literals_complete_only_for_the_resolved_parameter() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/choices.php",
        &rustphp_index::php::stubs::expand_stub_names(include_str!(
            "../../../tests/fixtures/php-expected-values/completion.php"
        )),
    );
    source.insert(
        "/p/.rustphp.meta.php",
        include_str!("../../../tests/fixtures/php-expected-values/.rustphp.meta.php"),
    );
    let db = PhpDb::new(Arc::new(source));
    let code = "<?php namespace App;\nfunction f() { \\Fixture\\choose('sm|', 'plain'); }\n";
    let (c, text) = run(&db, code, &CompletionOptions::default());
    assert_eq!(labels(&c), vec!["small"]);
    assert_eq!(find(&c, "small").unwrap().1.insert, "small");
    assert_eq!(usize::from(c.prefix_start), text.find("'sm'").unwrap() + 1);
    let c = basic(
        &db,
        "<?php namespace App;\nfunction f() { \\Fixture\\choose(other: 'plain', mode: 'l|'); }\n",
    );
    assert_eq!(labels(&c), vec!["large"]);
    let c = basic(&db, "<?php function f() { \\Fixture\\ordinary('al|'); }");
    assert_eq!(labels(&c), vec!["alpha"]);
    let c = basic(&db, "<?php function f() { \\Fixture\\ordinary(|); }");
    assert!(
        labels(&c).contains(&"'alpha'".into()),
        "ordinary expression completion remains: {:?}",
        labels(&c)
    );
    let c = basic(
        &db,
        "<?php function f() { \\Fixture\\choose(mode: 'small', other: 'sm|'); }",
    );
    assert!(
        c.items.is_empty(),
        "other parameter has no documented literals: {:?}",
        labels(&c)
    );
    let c = basic(&db, "<?php function f() { \\Fixture\\dynamic('fo|'); }");
    assert!(
        c.items.is_empty(),
        "dynamic metadata must not invent a literal"
    );
    let c = basic(&db, "<?php function f() { \\Fixture\\unrelated('gu|'); }");
    assert!(
        c.items.is_empty(),
        "unresolved attribute must not invent a literal"
    );
    let c = basic(&db, "<?php function f() { $value = 'sm|'; }");
    assert!(
        c.items.is_empty(),
        "ordinary strings have no documented values"
    );
}

#[test]
fn attribute_completion_filters_classes_and_known_targets() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/attributes.php",
        include_str!("../../../tests/fixtures/php-attributes/classes.php"),
    );
    let db = PhpDb::new(Arc::new(source));
    let c = basic(&db, "<?php namespace App;\n#[|] class C {}\n");
    let names = labels(&c);
    for expected in ["Entity", "Anywhere", "UnknownTarget"] {
        assert!(names.contains(&expected.into()), "{expected}: {names:?}");
    }
    for excluded in ["Route", "Field", "Regular", "UnresolvedMarker"] {
        assert!(!names.contains(&excluded.into()), "{excluded}: {names:?}");
    }
    let c = basic(&db, "<?php namespace App;\n#[Ro|] function run() {}\n");
    assert!(labels(&c).contains(&"Route".into()), "{:?}", labels(&c));
    assert!(!labels(&c).contains(&"Entity".into()));
    let c = basic(
        &db,
        "<?php namespace App;\nclass C { #[Ro|] public function run() {} }\n",
    );
    assert!(labels(&c).contains(&"Route".into()), "{:?}", labels(&c));
    let c = basic(
        &db,
        "<?php namespace App;\nclass C { #[Fi|] public string $name; }\n",
    );
    assert!(labels(&c).contains(&"Field".into()), "{:?}", labels(&c));
    let c = basic(
        &db,
        "<?php namespace App;\nfunction f(#[Fi|] string $name) {}\n",
    );
    assert!(labels(&c).contains(&"Field".into()), "{:?}", labels(&c));
    let c = basic(
        &db,
        "<?php namespace App;\n#[\\Demo\\Attributes\\En|] class C {}\n",
    );
    assert!(labels(&c).contains(&"Entity".into()), "{:?}", labels(&c));
    assert!(!labels(&c).contains(&"Regular".into()));
}

#[test]
fn attribute_completion_covers_constant_case_closure_and_anonymous_targets() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/attributes.php",
        include_str!("../../../tests/fixtures/php-attributes/classes.php"),
    );
    source.insert(
        "/p/src/more_attributes.php",
        "<?php namespace Demo\\Attributes;\n#[\\Attribute(\\Attribute::TARGET_CLASS_CONSTANT)]\nclass Tag {}\n#[\\Attribute(\\Attribute::TARGET_ALL | \\Attribute::IS_REPEATABLE)]\nclass Repeated {}\n#[\\Attribute(63)]\nclass Numeric {}\n",
    );
    let db = PhpDb::new(Arc::new(source));
    // Class constants and enum cases are TARGET_CLASS_CONSTANT sites.
    let c = basic(&db, "<?php namespace App;\nclass C { #[|] const X = 1; }\n");
    let names = labels(&c);
    for expected in ["Tag", "Repeated", "Numeric", "Anywhere"] {
        assert!(names.contains(&expected.into()), "{expected}: {names:?}");
    }
    for excluded in ["Entity", "Route", "Field", "Regular"] {
        assert!(!names.contains(&excluded.into()), "{excluded}: {names:?}");
    }
    let c = basic(&db, "<?php namespace App;\nenum E { #[Ta|] case A; }\n");
    assert!(labels(&c).contains(&"Tag".into()), "{:?}", labels(&c));
    // Closures and arrow functions take function attributes.
    let c = basic(&db, "<?php namespace App;\n$f = #[|] function () {};\n");
    let names = labels(&c);
    assert!(names.contains(&"Route".into()), "{names:?}");
    assert!(!names.contains(&"Entity".into()), "{names:?}");
    let c = basic(&db, "<?php namespace App;\n$f = #[Ro|] fn () => 1;\n");
    assert!(labels(&c).contains(&"Route".into()), "{:?}", labels(&c));
    // Anonymous classes take class attributes.
    let c = basic(&db, "<?php namespace App;\n$o = new #[|] class {};\n");
    let names = labels(&c);
    assert!(names.contains(&"Entity".into()), "{names:?}");
    assert!(!names.contains(&"Route".into()), "{names:?}");
    // The chosen attribute class is imported like any other class.
    let (c, _) = run(
        &db,
        "<?php namespace App;\n#[Ent|] class C {}\n",
        &CompletionOptions::default(),
    );
    let (index, entity) = find(&c, "Entity").expect("attribute class");
    assert_eq!(entity.insert, "Entity");
    assert_eq!(
        c.imports[index],
        Some(("use".to_string(), "Demo\\Attributes\\Entity".to_string()))
    );
    // Excluded namespaces hide their attribute classes too.
    let (c, _) = run(
        &db,
        "<?php namespace App;\n#[|] class C {}\n",
        &CompletionOptions {
            excluded: vec!["Demo\\Attributes".into()],
            ..CompletionOptions::default()
        },
    );
    assert!(!labels(&c).contains(&"Entity".into()), "{:?}", labels(&c));
}

#[test]
fn attribute_aliases_do_not_hide_regular_class_completion() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/attributes.php",
        include_str!("../../../tests/fixtures/php-attributes/classes.php"),
    );
    let db = PhpDb::new(Arc::new(source));
    let code =
        "<?php namespace App;\nuse Demo\\Attributes\\Entity as Marked;\n#[Mar|] class C {}\n";
    let (c, _) = run(&db, code, &CompletionOptions::default());
    let (index, alias) = find(&c, "marked").expect("imported attribute alias");
    assert_eq!(alias.insert, "marked");
    assert_eq!(c.imports[index], None);
    assert!(!labels(&c).contains(&"Regular".into()));
    let c = basic(&db, "<?php namespace App;\nnew \\Demo\\Attributes\\Reg|\n");
    assert!(labels(&c).contains(&"Regular".into()), "{:?}", labels(&c));
    let c = basic(&db, "<?php namespace App;\n#[Missing|] class C {}\n");
    assert!(
        c.items.is_empty(),
        "unknown attribute is not a known class: {:?}",
        labels(&c)
    );
}

#[test]
fn attribute_shape_keys_and_values_complete_only_for_resolved_literals() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/shape.php",
        &rustphp_index::php::stubs::expand_stub_names(include_str!(
            "../../../tests/fixtures/php-array-shape/completion.php"
        )),
    );
    let db = PhpDb::new(Arc::new(source));
    let root = "<?php namespace App;\nuse Fixture\\Settings;\nfunction f(int $number, bool $flag, string $text, Settings $settings) { ";
    let c = basic(&db, &format!("{root}\\Fixture\\configure(['i|'=>0]); }}"));
    assert_eq!(labels(&c), vec!["id"]);
    assert_eq!(find(&c, "id").unwrap().1.insert, "id");
    let c = basic(
        &db,
        &format!("{root}\\Fixture\\configure(['id'=>0, '|'=>true]); }}"),
    );
    assert_eq!(labels(&c), vec!["enabled"]);
    assert_eq!(find(&c, "enabled").unwrap().1.detail, "optional bool");
    let c = basic(
        &db,
        &format!("{root}\\Fixture\\configure(values: ['|'=>0]); }}"),
    );
    assert!(
        labels(&c).contains(&"id".into()),
        "named array argument: {:?}",
        labels(&c)
    );
    let c = basic(&db, &format!("{root}\\Fixture\\configure([|]); }}"));
    assert!(labels(&c).contains(&"'id' =>".into()), "{:?}", labels(&c));
    assert!(labels(&c).contains(&"'enabled' =>".into()));

    let c = basic(&db, &format!("{root}$settings->options = ['|'=> '']; }}"));
    assert!(labels(&c).contains(&"title".into()), "{:?}", labels(&c));
    assert!(labels(&c).contains(&"active".into()));
    let c = basic(&db, &format!("{root}\\Fixture\\uncertain(['|'=>0]); }}"));
    assert!(!labels(&c).contains(&"guessed".into()), "{:?}", labels(&c));
    let c = basic(&db, &format!("{root}\\Fixture\\unrelated(['|'=>0]); }}"));
    assert!(
        !labels(&c).contains(&"notImported".into()),
        "{:?}",
        labels(&c)
    );
    let c = basic(&db, &format!("{root}\\Fixture\\configure(|); }}"));
    assert!(
        labels(&c).contains(&"values:".into()),
        "named argument completion: {:?}",
        labels(&c)
    );
}

#[test]
fn attribute_shape_field_values_use_expected_type() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/shape.php",
        &rustphp_index::php::stubs::expand_stub_names(include_str!(
            "../../../tests/fixtures/php-array-shape/completion.php"
        )),
    );
    let db = PhpDb::new(Arc::new(source));
    let c = basic(
        &db,
        "<?php namespace App;\nfunction f(int $number, bool $flag, string $text) { \\Fixture\\configure(['id' => |]); }\n",
    );
    let names = labels(&c);
    for present in ["$number", "strlen()", "0"] {
        assert!(names.contains(&present.to_string()), "{present}: {names:?}");
    }
    for absent in ["$flag", "$text", "str_contains()", "''"] {
        assert!(!names.contains(&absent.to_string()), "{absent}: {names:?}");
    }
    let c = basic(
        &db,
        "<?php namespace App;\nfunction f(int $number) { \\Fixture\\configure(['id' => '|']); }\n",
    );
    assert!(
        !labels(&c).contains(&"$number".into()),
        "a quoted value is not a PHP expression"
    );
}

#[test]
fn smart_completion_by_expected_type() {
    let db = db();
    let smart = CompletionOptions {
        smart: true,
        ..Default::default()
    };
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nuse App\\Models\\User;\nuse App\\Models\\Model;\nfunction keep(Model $m) {}\nfunction f(User $user, int $n, Model $base) {\n  keep(|);\n}\n",
        &smart,
    );
    let l = labels(&c);
    assert!(
        l.contains(&"$user".into()) && l.contains(&"$base".into()),
        "{l:?}"
    );
    assert!(!l.contains(&"$n".into()), "{l:?}");
    assert!(
        l.contains(&"new User".into()),
        "subclass instantiation: {l:?}"
    );
    assert!(!l.contains(&"new Model".into()), "abstract: {l:?}");
    let (c, _) = run(
        &db,
        "<?php namespace App;\nfunction s(): Status {\n  return |;\n}\n",
        &smart,
    );
    assert_eq!(labels(&c), vec!["Status::Active", "Status::Banned"]);
    let (c, _) = run(
        &db,
        "<?php namespace App;\nfunction s(): bool {\n  return |;\n}\n",
        &smart,
    );
    assert!(labels(&c).contains(&"true".into()));
    assert!(labels(&c).contains(&"false".into()));
    assert!(labels(&c).contains(&"str_contains()".into()));
    let (c, _) = run(
        &db,
        "<?php namespace App\\Models;\nclass Admin extends User {\n public function rename(string $to) {\n  $this->name = |;\n }\n}\n",
        &smart,
    );
    assert!(
        labels(&c).contains(&"$to".into()) && labels(&c).contains(&"$this->table()".into()),
        "{:?}",
        labels(&c)
    );
    assert!(assignable(
        &db,
        &PhpType::named("App\\Models\\User"),
        &PhpType::nullable(PhpType::named("App\\Models\\Model"))
    ));
    assert!(!assignable(&db, &PhpType::String, &PhpType::Int));
}

#[test]
fn smart_completion_global_functions_require_compatible_known_returns() {
    let source = MemorySource::new();
    for (path, code) in MODELS {
        source.insert(*path, code);
    }
    source.insert(
        "/p/src/Support/typed.php",
        "<?php namespace Tools;\nfunction build_name(string $name): string {}\nfunction unknown() {}\nfunction broad(): mixed {}\nfunction nullable(): ?string {}\nfunction number(): int {}\n",
    );
    let db = PhpDb::new(Arc::new(source));
    let smart = CompletionOptions {
        smart: true,
        ..Default::default()
    };
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nuse function Tools\\build_name as make_name;\nfunction take(string $name) {}\nfunction f() { take(|); }\n",
        &smart,
    );
    let labels = labels(&c);
    assert!(labels.contains(&"make_name()".into()), "{labels:?}");
    for absent in [
        "build_name()",
        "unknown()",
        "broad()",
        "nullable()",
        "number()",
        "strlen()",
    ] {
        assert!(
            !labels.contains(&absent.to_string()),
            "{absent}: {labels:?}"
        );
    }
    let (index, imported) = find(&c, "make_name()").unwrap();
    assert_eq!(imported.insert, "make_name()");
    assert_eq!(imported.detail, "string");
    assert_eq!(imported.caret_offset, Some("make_name(".len()));
    assert_eq!(c.imports[index], None);

    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction f(): string { return |; }\n",
        &smart,
    );
    let (index, proposed) = find(&c, "build_name()").unwrap();
    assert_eq!(proposed.insert, "build_name()");
    assert_eq!(
        c.imports[index],
        Some(("use function".into(), "Tools\\build_name".into()))
    );
    assert!(find(&c, "unknown()").is_none());
    assert!(find(&c, "broad()").is_none());
    assert!(find(&c, "nullable()").is_none());
    assert!(find(&c, "number()").is_none());

    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nclass Editor { public string $value; public function edit() { $this->value = |; } }\n",
        &smart,
    );
    assert!(find(&c, "build_name()").is_some(), "{:?}", self::labels(&c));
}

#[test]
fn smart_global_functions_respect_namespace_collisions_and_do_not_duplicate_locals() {
    let db = db();
    let smart = CompletionOptions {
        smart: true,
        ..Default::default()
    };
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction strlen(): string {}\nfunction take(int $n) {}\nfunction f() { take(|); }\n",
        &smart,
    );
    assert_eq!(find(&c, "strlen()").unwrap().1.insert, "\\strlen()");
    let code = "<?php namespace App\\Http;\nfunction local_name(): string {}\nfunction f(): string { return |; }\n";
    let source = MemorySource::new();
    for (path, text) in MODELS {
        source.insert(*path, text);
    }
    source.insert(PATH, &code.replace('|', ""));
    let db = PhpDb::new(Arc::new(source));
    let (c, _) = run(&db, code, &smart);
    assert_eq!(
        labels(&c)
            .iter()
            .filter(|label| *label == "local_name()")
            .count(),
        1
    );
}

#[test]
fn smart_comparison_matches_both_sides_without_incompatible_candidates() {
    let db = db();
    let smart = CompletionOptions {
        smart: true,
        ..Default::default()
    };
    for code in [
        "<?php namespace App\\Http;\nfunction f(int $left, int $other, string $label, mixed $unknown) { if ($left === |) {} }\n",
        "<?php namespace App\\Http;\nfunction f(int $left, int $other, string $label, mixed $unknown) { if (| === $left) {} }\n",
    ] {
        let (c, _) = run(&db, code, &smart);
        let names = labels(&c);
        for present in ["$left", "$other", "strlen()", "0"] {
            assert!(names.contains(&present.to_string()), "{present}: {names:?}");
        }
        for absent in ["$label", "$unknown", "str_contains()", "format_name()", "''"] {
            assert!(!names.contains(&absent.to_string()), "{absent}: {names:?}");
        }
    }
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction f(int $n) { if (42 > |) {} }\n",
        &smart,
    );
    assert!(labels(&c).contains(&"$n".into()), "{:?}", labels(&c));
    assert!(labels(&c).contains(&"0".into()));
    assert!(!labels(&c).contains(&"str_contains()".into()));
    let (c, _) = run(
        &db,
        "<?php namespace App;\nfunction same(Status $status): bool { return $status === |; }\n",
        &smart,
    );
    assert!(
        labels(&c).contains(&"Status::Active".into()),
        "{:?}",
        labels(&c)
    );
    assert!(labels(&c).contains(&"Status::Banned".into()));
    assert!(!labels(&c).contains(&"strlen()".into()));
}

#[test]
fn smart_comparison_uses_imports_and_ignores_unknown_operands() {
    let db = db();
    let smart = CompletionOptions {
        smart: true,
        ..Default::default()
    };
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nuse function App\\Support\\format_name as make_name;\nfunction f(string $label) { if ($label !== |) {} }\n",
        &smart,
    );
    assert!(
        labels(&c).contains(&"make_name()".into()),
        "{:?}",
        labels(&c)
    );
    assert!(labels(&c).contains(&"''".into()));
    assert!(!labels(&c).contains(&"strlen()".into()));
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction f(mixed $unknown) { if ($unknown === |) {} }\n",
        &smart,
    );
    assert!(
        c.items.is_empty(),
        "unknown operand has no compatible types: {:?}",
        labels(&c)
    );
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction f() { if (mystery() === |) {} }\n",
        &smart,
    );
    assert!(
        c.items.is_empty(),
        "unresolved operand has no compatible types: {:?}",
        labels(&c)
    );
    let (c, _) = run(
        &db,
        "<?php namespace App\\Http;\nfunction f(int $n) { if ($n + |) {} }\n",
        &smart,
    );
    assert!(
        !labels(&c).contains(&"0".into()),
        "arithmetic is not comparison smart completion"
    );
}

#[test]
fn auto_popup_needs_a_trigger() {
    let db = db();
    let quiet = CompletionOptions {
        explicit: false,
        ..Default::default()
    };
    let (c, _) = run(&db, "<?php\n$a = 1 + |\n", &quiet);
    assert!(c.items.is_empty());
    let (c, _) = run(&db, "<?php\n$a = 1;\n$|\n", &quiet);
    assert!(!c.items.is_empty());
}

#[test]
fn use_statements_are_inserted_sorted() {
    let text =
        "<?php\n\nnamespace App\\Http;\n\nuse App\\Models\\Model;\nuse Zed\\Thing;\n\nclass C {}\n";
    let (range, insert) = use_edit(text, text.len() - 2, "use", "App\\Models\\User").unwrap();
    let mut out = text.to_string();
    out.insert_str(usize::from(range.start()), &insert);
    assert!(
        out.contains("use App\\Models\\Model;\nuse App\\Models\\User;\nuse Zed\\Thing;\n"),
        "{out}"
    );
    assert!(use_edit(text, text.len() - 2, "use", "app\\models\\model").is_none());
    let text = "<?php\n\nnamespace App\\Http;\n\nclass C {}\n";
    let (range, insert) = use_edit(text, text.len() - 2, "use function", "App\\f").unwrap();
    let mut out = text.to_string();
    out.insert_str(usize::from(range.start()), &insert);
    assert_eq!(
        out,
        "<?php\n\nnamespace App\\Http;\n\nuse function App\\f;\n\nclass C {}\n"
    );
    let text = "<?php\ndeclare(strict_types=1);\n\nclass C {}\n";
    let (range, insert) = use_edit(text, text.len() - 2, "use", "App\\User").unwrap();
    let mut out = text.to_string();
    out.insert_str(usize::from(range.start()), &insert);
    assert_eq!(
        out,
        "<?php\ndeclare(strict_types=1);\n\nuse App\\User;\n\nclass C {}\n"
    );
    let text = "<?php\nnamespace A {\n    class C {}\n}\n";
    let (range, insert) = use_edit(text, 25, "use", "B\\D").unwrap();
    let mut out = text.to_string();
    out.insert_str(usize::from(range.start()), &insert);
    assert_eq!(
        out,
        "<?php\nnamespace A {\n    use B\\D;\n\n    class C {}\n}\n"
    );
}

#[test]
fn magic_method_completions_follow_configured_php_versions() {
    let db = db();
    for version in [
        (5, 6),
        (7, 0),
        (7, 1),
        (7, 2),
        (7, 3),
        (7, 4),
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
    ] {
        let options = CompletionOptions {
            php_version: version,
            ..Default::default()
        };
        let (result, text) = run(&db, "<?php class Example { function | }", &options);
        assert_eq!(&text[usize::from(result.prefix_start)..], "function  }");
        for name in ["__construct", "__destruct"] {
            let signature = &find(&result, name).unwrap().1.insert;
            assert_eq!(signature, &format!("public function {name}()"));
        }
        let call = &find(&result, "__callStatic").unwrap().1.insert;
        assert!(call.starts_with("public static function __callStatic("));
        assert_eq!(call.contains("string $name"), version >= (7, 0));
        assert_eq!(call.contains(": mixed"), version >= (8, 0));
        assert_eq!(find(&result, "__serialize").is_some(), version >= (7, 4));
        assert_eq!(find(&result, "__unserialize").is_some(), version >= (7, 4));
        assert_eq!(
            find(&result, "__clone")
                .unwrap()
                .1
                .insert
                .contains(": void"),
            version >= (8, 0)
        );
        assert_eq!(
            find(&result, "__debugInfo")
                .unwrap()
                .1
                .insert
                .contains(": ?array"),
            version >= (7, 1)
        );
        assert_eq!(
            find(&result, "__set").unwrap().1.insert.contains(": void"),
            version >= (7, 1)
        );
        let state = &find(&result, "__set_state").unwrap().1.insert;
        assert!(state.starts_with("public static function"));
        assert_eq!(state.contains(": object"), version >= (7, 2));
        for item in &result.items {
            let applied = format!(
                "{}{} {{}}{}",
                &text[..usize::from(result.prefix_start)],
                item.insert,
                &text[text.find("function").unwrap() + "function ".len()..]
            );
            assert!(
                rustphp_syntax::php::parse(&applied).errors().is_empty(),
                "{applied}"
            );
        }
    }
}

#[test]
fn overrides_use_native_contracts_not_inferred_or_phpdoc_types() {
    let source = MemorySource::new();
    source.insert("/p/Base.php","<?php namespace Original; class Value {} class Base { /** @param Value $value @return string */ protected static function &select($value = null) {return $value;} public function take(self $value): self {return $value;} final public function __get(string $name): mixed {return null;} }");
    let db = PhpDb::new(Arc::new(source));
    let (result, text) = run(
        &db,
        "<?php namespace Consumer; class Child extends \\Original\\Base { private function | }",
        &CompletionOptions::default(),
    );
    let select = &find(&result, "select").unwrap().1.insert;
    assert_eq!(select, "protected static function &select($value = null)");
    assert!(!select.contains("Original\\Value"));
    let take = &find(&result, "take").unwrap().1.insert;
    assert!(take.contains("\\Original\\Base $value"), "{take}");
    assert!(take.ends_with(": \\Original\\Base"), "{take}");
    assert!(
        !labels(&result).contains(&"__get".into()),
        "An inherited final magic method must not reappear as a generic template"
    );
    assert_eq!(
        &text[usize::from(result.prefix_start)..],
        "private function  }"
    );
}

#[test]
fn method_completion_retains_attributes_and_refuses_comment_or_existing_signature_loss() {
    let db = db();
    let (result, text) = run(
        &db,
        "<?php class Example { /** Documentation */ #[Marker] private function __ca| }",
        &CompletionOptions::default(),
    );
    let declaration = &find(&result, "__callStatic").unwrap().1.insert;
    let caret = text.find("__ca").unwrap() + 4;
    let applied = format!(
        "{}{}{}",
        &text[..usize::from(result.prefix_start)],
        declaration,
        &text[caret..]
    );
    assert!(
        applied.contains("/** Documentation */ #[Marker] public static function __callStatic"),
        "{applied}"
    );
    for code in [
        "<?php class Example { function /* keep */ __ca| }",
        "<?php class Example { function __ca|($existing): int {} }",
    ] {
        let (result, _) = run(&db, code, &CompletionOptions::default());
        assert!(result.items.is_empty(), "{code}: {:?}", result.items);
    }
    let (result, _) = run(
        &db,
        "<?php enum Example { function | }",
        &CompletionOptions::default(),
    );
    assert_eq!(labels(&result), ["__call", "__callStatic", "__invoke"]);
}
