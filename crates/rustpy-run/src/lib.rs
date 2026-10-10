//! RustPy IDE — interpreters, run configurations and process execution
//! (roadmap §2.12 interpreters, §3.1 run configurations, §3.2 consoles).

pub mod ansi;
pub mod config;
pub mod console_buffer;
pub mod coverage;
pub mod docs;
pub mod interpreter;
pub mod process;
pub mod profile;
pub mod typecollect;
mod streamed;

pub use config::{RunConfig, RunConfigKind, RunConfigStore};
pub use coverage::{coverage_available, load_json as load_coverage_json, run_with_coverage, CoverageReport, CoverageRun, FileCoverage, LineCoverage};
pub use interpreter::{discover_interpreters, discover_interpreters_with, Interpreter};
pub use process::{OutputChunk, OutputKind, RunSession, SessionStatus};
pub use streamed::PythonCommand;
pub use profile::{load_json_lines as load_profile_json_lines, run_with_profiler, CallerRef, FunctionStats, ProfileReport, ProfileRun};
