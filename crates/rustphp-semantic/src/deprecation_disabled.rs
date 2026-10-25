//! PHP-only build: retain the shared semantic API without scanning Python
//! decorators or linking the Python stdlib deprecation tables.

use crate::db::FileInfo;
use crate::typeshed::PyVersion;
use rustphp_syntax::SyntaxNode;
use smol_str::SmolStr;

pub fn deprecated_names(_file: &FileInfo) -> &[SmolStr] {
    &[]
}

pub fn deprecation_message(_def: &SyntaxNode) -> Option<String> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeprecatedModule {
    pub name: &'static str,
    pub since: PyVersion,
    pub removed: Option<PyVersion>,
    pub advice: &'static str,
}

pub static DEPRECATED_MODULES: &[DeprecatedModule] = &[];
pub static COLLECTIONS_ABC_ALIASES: &[&str] = &[];
pub const COLLECTIONS_ABC_REMOVED: PyVersion = (3, 10);

pub fn deprecated_module(_name: &str, _version: PyVersion) -> Option<&'static DeprecatedModule> {
    None
}

pub fn is_collections_abc_alias(_name: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Analysis;
    use std::path::Path;

    #[test]
    fn php_only_semantics_do_not_scan_python_deprecations() {
        let db = Analysis::for_project(Path::new("/p"));
        let id = db.set_file_text(
            Path::new("/p/api.py"),
            "from typing_extensions import deprecated\n@deprecated('gone')\ndef old(): pass\n",
        );
        let file = db.file(id).unwrap();
        assert!(deprecated_names(&file).is_empty());
        assert!(file.deprecated_names.get().is_none());
        assert!(deprecated_module("imp", (3, 12)).is_none());
        assert!(!is_collections_abc_alias("Mapping"));

        let source = crate::php::MemorySource::new();
        source.insert(
            "/p/Example.php",
            "<?php class Example { public function run(): int { return 1; } }",
        );
        let php = crate::php::PhpDb::new(std::sync::Arc::new(source));
        assert!(php.class("Example").is_some());
    }
}
