//! RustPy IDE — semantic model: scopes, bindings, name resolution, module
//! index, typeshed stubs and type inference (roadmap §2.2).

pub mod endpoints;
pub mod runtime_types;
pub mod classes;
pub mod completion2;
pub mod db;
pub mod docstrings;
pub mod features;
pub mod hierarchy;
pub mod infer;
pub mod inspections;
pub mod intentions;
pub mod module;
pub mod refactor;
pub mod refactor2;
pub mod scope;
pub mod structural;
pub mod typeshed;
pub mod types;
pub mod usages;

pub use db::{Analysis, FileInfo};
pub use infer::{Definition, Inferer};
pub use types::Type;

pub use rustpy_core::{TextRange, TextSize};
