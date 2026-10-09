//! RustPy IDE — semantic model: scopes, bindings, name resolution, module
//! index, typeshed stubs and type inference (roadmap §2.2).

pub mod module;
pub mod scope;
pub mod typeshed;

pub use rustpy_core::{TextRange, TextSize};
