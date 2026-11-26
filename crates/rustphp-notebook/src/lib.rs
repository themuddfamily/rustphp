// The crate is Python-only: without the `python` feature it is empty, and so are
// its docs (their examples use the Python API).
#![cfg_attr(feature = "python", doc = include_str!("lib_docs.md"))]
#![cfg(feature = "python")]
mod model;
mod percent;
mod runner;

pub use model::{
    new_notebook, Cell, CellKind, JsonMap, MimeBundle, Notebook, Output, NBFORMAT, NBFORMAT_MINOR,
};
pub use runner::{CellRunner, CellStatus, KernelState};
pub use rustphp_console::ConsoleEvent;

mod session;
pub use session::Connection;

pub mod virtual_file;

pub mod tasks;
