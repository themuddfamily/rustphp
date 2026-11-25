//! PHP Runtime stub policy on a Laravel-like project: every bundled
//! reference-ide-stubs extension is enabled by default (PDO resolves without a
//! composer `ext-pdo` requirement), and version-dependent stub signatures
//! follow the project's language level (`explode()` is `array` on PHP 8).
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_core::TextSize;
use rustphp_semantic::php::query::type_at;
use std::path::Path;

fn project(require_php: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::write(
        root.join("composer.json"),
        format!(
            r#"{{"require":{{"php":"{require_php}","laravel/framework":"^11"}},"autoload":{{"psr-4":{{"App\\":"app/"}}}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("app/Db.php"),
        "<?php\nnamespace App;\n\nclass Db\n{\n    public function parts(): void\n    {\n        $pdo = new \\PDO('sqlite::memory:');\n        $parts = explode(',', 'a,b');\n        $parts;\n        $pdo;\n    }\n}\n",
    )
    .unwrap();
    (dir, root)
}

fn type_of(index: &ProjectIndex, root: &Path, needle: &str) -> String {
    let path = root.join("app/Db.php");
    let text = std::fs::read_to_string(&path).unwrap();
    let offset = text.find(needle).unwrap();
    type_at(&index.db(), &path, TextSize::new(offset as u32))
        .map(|ty| ty.to_string())
        .unwrap_or_default()
}

#[test]
fn pdo_resolves_and_explode_has_no_false_on_php_8() {
    let (dir, root) = project("^8.2");
    let cache = dir.path().join("cache");
    let index = ProjectIndex::build(&root, Some(&cache), None);
    let filter = &index.plan.filter;
    assert_eq!(filter.language_level, Some((8, 2)));
    assert!(
        index.index.class("PDO", filter).is_some(),
        "PDO is a bundled stub extension, enabled by default"
    );
    assert!(index.db().class("PDO").is_some());
    let pdo = type_of(&index, &root, "$pdo;");
    assert!(pdo.contains("PDO"), "{pdo}");
    let parts = type_of(&index, &root, "$parts;");
    assert!(!parts.is_empty() && !parts.contains("false"), "{parts}");
}

#[test]
fn explode_may_return_false_below_php_8() {
    let (dir, root) = project("^7.4");
    let cache = dir.path().join("cache");
    let index = ProjectIndex::build(&root, Some(&cache), None);
    assert_eq!(index.plan.filter.language_level, Some((7, 4)));
    let parts = type_of(&index, &root, "$parts;");
    assert!(parts.contains("false"), "{parts}");
}
