//! RustPHP IDE — semantic model: scopes, bindings, name resolution, module
//! index, typeshed stubs and type inference (roadmap §2.2).

// Python inference, scope/index-backed queries and their presentation helpers
// form one feature boundary. PHP uses its independent `php` semantic frontend.
#[cfg(feature = "python")]
pub mod basic_completion;
#[cfg(not(feature = "python"))]
pub mod basic_completion {
    pub use crate::presentation::replacement_end;
}
#[cfg(feature = "python")]
pub mod call_help;
#[cfg(feature = "python")]
pub mod calls;
#[cfg(feature = "python")]
pub mod classes;
#[cfg(feature = "python")]
pub mod completion2;
#[cfg(feature = "python")]
pub mod completion_ctx;
#[cfg(feature = "python")]
pub mod db;
#[cfg(feature = "python")]
pub mod deprecation;
#[cfg(feature = "python")]
pub mod doc_blocks;
#[cfg(feature = "python")]
pub mod docstrings;
#[cfg(feature = "python")]
pub mod edit_helpers;
pub mod endpoint_model;
#[cfg(feature = "python")]
pub mod endpoints;
#[cfg(feature = "python")]
pub mod enum_authority;
#[cfg(feature = "python")]
pub mod external_docs;
#[cfg(feature = "python")]
pub mod features;
#[cfg(not(feature = "python"))]
#[path = "features_php.rs"]
pub mod features;
#[cfg(feature = "python")]
pub mod flow;
#[cfg(feature = "python")]
pub mod hierarchy;
#[cfg(not(feature = "python"))]
pub mod hierarchy {
    pub use crate::presentation::HierarchyNode;
}
#[cfg(feature = "python")]
pub mod import_placement;
#[cfg(feature = "python")]
pub mod imports;
#[cfg(feature = "python")]
pub mod infer;
#[cfg(feature = "python")]
pub mod match_support;
#[cfg(feature = "python")]
pub mod module;
#[cfg(feature = "python")]
pub mod narrow;
#[cfg(feature = "python")]
pub mod native_skeletons;
#[cfg(feature = "python")]
pub mod native_state;
pub mod php;
pub mod presentation;
#[cfg(feature = "python")]
pub mod pytest_fixtures;
#[cfg(feature = "python")]
pub mod return_hints;
#[cfg(feature = "python")]
pub mod runtime_docs;
#[cfg(feature = "python")]
pub mod runtime_types;
#[cfg(feature = "python")]
pub mod scope;
#[cfg(feature = "python")]
pub mod static_cond;
#[cfg(feature = "python")]
mod stub_annotations;
#[cfg(feature = "python")]
pub mod stub_docs;
#[cfg(feature = "python")]
pub mod template_context;
#[cfg(feature = "python")]
pub mod template_jinja;
#[cfg(feature = "python")]
pub mod types;
#[cfg(all(feature = "python", feature = "typeshed"))]
pub mod typeshed;
#[cfg(all(feature = "python", not(feature = "typeshed")))]
#[path = "typeshed_disabled.rs"]
pub mod typeshed;
#[cfg(feature = "python")]
pub mod usages;
#[cfg(not(feature = "python"))]
pub mod usages {
    pub use crate::presentation::Usage;
}

#[cfg(feature = "python")]
pub use db::{Analysis, FileInfo};
#[cfg(feature = "python")]
pub use infer::{Definition, Inferer};
#[cfg(feature = "python")]
pub use types::Type;

pub use rustphp_core::{TextRange, TextSize};

/// Clamps an editor offset to the analysed text (the editor may be a keystroke
/// ahead of the analysis copy of a file).
#[cfg(feature = "python")]
pub fn clamp_offset(file: &db::FileInfo, offset: rustphp_core::TextSize) -> rustphp_core::TextSize {
    offset.min(rustphp_core::TextSize::of(&*file.text))
}

#[cfg(feature = "python")]
pub mod cython;
#[cfg(feature = "python")]
pub mod framework_names;
#[cfg(feature = "python")]
pub mod framework_templates;
#[cfg(feature = "python")]
pub mod frameworks;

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
