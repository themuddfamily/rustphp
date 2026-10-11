//! RustPy IDE — process execution, output and execution tools
//! (roadmap §3.2 consoles). Project-owned models remain re-exported for API compatibility.

pub mod ansi;
pub use rustpy_project::config;
pub mod console_buffer;
pub mod coverage;
pub mod docs;
pub use rustpy_project::interpreter;
pub mod process;
pub mod profile;
pub mod typecollect;
mod streamed;

pub use rustpy_project::config::{RunConfig, RunConfigKind, RunConfigStore};
pub use coverage::{coverage_available, load_json as load_coverage_json, run_with_coverage, CoverageReport, CoverageRun, FileCoverage, LineCoverage};
pub use rustpy_project::interpreter::{discover_interpreters, discover_interpreters_with, Interpreter};
pub use process::{OutputChunk, OutputKind, RunSession, SessionStatus};
pub use streamed::PythonCommand;
pub use profile::{load_json_lines as load_profile_json_lines, run_with_profiler, CallerRef, FunctionStats, ProfileReport, ProfileRun};
