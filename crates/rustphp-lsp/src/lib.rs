//! RustPHP IDE — Language Server Protocol server (`rustphp lsp`, roadmap §8
//! "Command-line launcher").
//!
//! Exposes the IDE's Python intelligence to other editors over stdio:
//! diagnostics from syntax errors and inspections, completion, signature
//! help, hover (Quick Documentation), navigation, find usages, rename,
//! formatting, document/workspace symbols, folding, extend selection, code
//! actions (quick fixes, intentions, optimize imports), semantic tokens,
//! inlay hints and call hierarchy.
//!
//! The analysis is built the way the IDE builds it for a project (workspace
//! folders as content roots, marked Sources Roots, the interpreter's search
//! paths, version and platform) and honours the IDE's settings. Requests run
//! on worker threads and can be cancelled; nothing but protocol messages is
//! ever written to stdout (logs go to stderr and the IDE log file).

mod background;
mod caps;
#[cfg(feature = "python")]
mod code_actions;
#[cfg(feature = "python")]
mod completion;
#[cfg(feature = "python")]
mod config;
#[cfg(feature = "python")]
mod diagnostics;
mod docs;
#[cfg(feature = "python")]
mod formatting;
pub mod gateway;
#[cfg(feature = "python")]
mod handlers;
mod line_index;
mod paths;
mod php;
mod php_actions;
mod php_presentation;
#[cfg(feature = "python")]
mod project;
#[cfg(feature = "python")]
mod semantic_tokens;
#[cfg(feature = "python")]
mod server;
#[cfg(not(feature = "python"))]
#[path = "server_php.rs"]
mod server;
#[cfg(feature = "python")]
mod snapshot;
#[cfg(not(feature = "python"))]
#[path = "snapshot_php.rs"]
mod snapshot;
#[cfg(feature = "python")]
mod symbols;
#[cfg(feature = "python")]
mod syntax;
mod watcher;

#[cfg(test)]
mod php_tests;
#[cfg(all(test, feature = "python"))]
mod tests;

pub use server::{run, run_stdio, ServerOptions};
