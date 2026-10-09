//! RustPy IDE — interpreters, run configurations and process execution
//! (roadmap §2.12 interpreters, §3.1 run configurations, §3.2 consoles).

pub mod ansi;
pub mod config;
pub mod interpreter;
pub mod process;

pub use config::{RunConfig, RunConfigKind, RunConfigStore};
pub use interpreter::{discover_interpreters, Interpreter};
pub use process::{OutputChunk, OutputKind, RunSession, SessionStatus};
