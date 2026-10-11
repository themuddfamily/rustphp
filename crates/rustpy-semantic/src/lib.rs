//! RustPy IDE — semantic model: scopes, bindings, name resolution, module
//! index, typeshed stubs and type inference (roadmap §2.2).

pub mod edit_helpers;
pub mod import_placement;
pub mod endpoints;
pub mod external_docs;
pub mod runtime_docs;
pub mod runtime_types;
pub mod call_help;
pub mod calls;
pub mod change_signature;
pub mod classes;
pub mod completion2;
pub mod completion_ctx;
pub mod db;
pub mod doc_blocks;
pub mod docstrings;
pub mod features;
pub mod flow;
pub mod hierarchy;
pub mod infer;
pub mod inspections;
pub mod intentions;
pub mod module;
pub mod narrow;
pub mod refactor;
pub mod refactor2;
pub mod scope;
pub mod static_cond;
pub mod structural;
pub mod stub_docs;
pub mod typeshed;
pub mod types;
pub mod usages;

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod insight_tests;
#[cfg(test)]
mod refactor_tests;

pub use db::{Analysis, FileInfo};
pub use infer::{Definition, Inferer};
pub use types::Type;

pub use rustpy_core::{TextRange, TextSize};

/// Clamps an editor offset to the analysed text (the editor may be a keystroke
/// ahead of the analysis copy of a file).
pub fn clamp_offset(file: &db::FileInfo, offset: rustpy_core::TextSize) -> rustpy_core::TextSize {
    offset.min(rustpy_core::TextSize::of(&*file.text))
}
