//! RustPHP IDE — semantic model: scopes, bindings, name resolution, module
//! index, typeshed stubs and type inference (roadmap §2.2).

pub mod basic_completion;
pub mod call_help;
pub mod calls;
pub mod classes;
pub mod completion2;
pub mod completion_ctx;
pub mod db;
#[cfg(feature = "python")]
pub mod deprecation;
#[cfg(not(feature = "python"))]
#[path = "deprecation_disabled.rs"]
pub mod deprecation;
pub mod doc_blocks;
pub mod docstrings;
pub mod edit_helpers;
pub mod endpoints;
pub mod enum_authority;
pub mod external_docs;
pub mod features;
pub mod flow;
pub mod hierarchy;
pub mod import_placement;
pub mod imports;
pub mod infer;
pub mod match_support;
pub mod module;
pub mod narrow;
pub mod native_skeletons;
pub mod native_state;
pub mod php;
#[cfg(feature = "python")]
pub mod pytest_fixtures;
pub mod return_hints;
pub mod runtime_docs;
pub mod runtime_types;
pub mod scope;
pub mod static_cond;
#[cfg(feature = "python")]
mod stub_annotations;
#[cfg(not(feature = "python"))]
#[path = "stub_annotations_disabled.rs"]
mod stub_annotations;
pub mod stub_docs;
pub mod template_context;
pub mod template_jinja;
pub mod types;
#[cfg(feature = "typeshed")]
pub mod typeshed;
#[cfg(not(feature = "typeshed"))]
#[path = "typeshed_disabled.rs"]
pub mod typeshed;
pub mod usages;

pub use db::{Analysis, FileInfo};
pub use infer::{Definition, Inferer};
pub use types::Type;

pub use rustphp_core::{TextRange, TextSize};

/// Clamps an editor offset to the analysed text (the editor may be a keystroke
/// ahead of the analysis copy of a file).
pub fn clamp_offset(file: &db::FileInfo, offset: rustphp_core::TextSize) -> rustphp_core::TextSize {
    offset.min(rustphp_core::TextSize::of(&*file.text))
}

pub mod frameworks;

pub mod framework_templates;

pub mod framework_names;

#[cfg(feature = "python")]
pub mod cython;

#[cfg(all(test, not(feature = "python")))]
mod php_only_tests {
    #[test]
    fn native_php_semantics_work_without_cython_or_pytest() {
        let source = crate::php::MemorySource::new();
        source.insert(
            "/p/Greeter.php",
            "<?php class Greeter { public function hello(): string { return 'hello'; } }",
        );
        let db = crate::php::PhpDb::new(std::sync::Arc::new(source));
        assert!(db.class("Greeter").is_some());
        assert!(db
            .member(
                &crate::php::PhpType::named("Greeter"),
                crate::php::MemberKind::Method,
                "hello",
            )
            .is_some());
    }
}
