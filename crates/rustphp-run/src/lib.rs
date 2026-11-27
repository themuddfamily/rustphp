//! RustPHP IDE — process execution, output and execution tools
//! (roadmap §3.2 consoles). Project-owned models remain re-exported for API compatibility.

pub mod ansi;
pub use rustphp_project::config;
pub mod concurrency;
pub mod console_buffer;
pub mod coverage;
pub mod coverage_clover;
pub mod coverage_suites;
pub mod docs;
pub use rustphp_project::interpreter;
pub mod process;
mod process_tree;
pub mod redirect_input;
pub use process_tree::ProcessTree;
pub mod pty_owner;
pub use pty_owner::PtyOwner;
pub mod output_encoding;
pub mod php;
pub mod process_owner;
pub mod profile;
pub mod profile_tools;
mod streamed;
pub mod typecollect;
#[cfg(windows)]
mod windows_pty;

pub use coverage::{
    coverage_available, load_json as load_coverage_json, run_with_coverage, CoverageReport,
    CoverageRun, FileCoverage, LineCoverage,
};
pub use process::{OutputChunk, OutputKind, RunSession, SessionStatus};
pub use profile::{
    load_json_lines as load_profile_json_lines, run_with_profiler, CallerRef, FunctionStats,
    ProfileReport, ProfileRun,
};
pub use rustphp_project::config::{RunConfig, RunConfigKind, RunConfigStore};
pub use rustphp_project::configuration_types::LegacyDockerBuildResources;
pub use rustphp_project::interpreter::{
    discover_interpreters, discover_interpreters_with, Interpreter,
};
pub use rustphp_project::interpreter_remote::{path_mapping_script, DockerResources};
#[cfg(feature = "python")]
pub use streamed::PythonCommand;

pub mod language_server;
pub mod php_language_server;

/// Platform-neutral absolute host paths for tests written with POSIX paths.
#[cfg(test)]
pub(crate) mod test_paths {
    use std::path::PathBuf;

    /// An absolute host path for a POSIX-style test path: `/work/a.php` on Unix,
    /// `C:\work\a.php` on Windows (where `/work` is not absolute). Remote (container,
    /// SSH, VM) paths stay POSIX and do not use this.
    pub(crate) fn abs(posix: &str) -> PathBuf {
        assert!(posix.starts_with('/'), "{posix}");
        if cfg!(windows) {
            PathBuf::from(format!("C:{}", posix.replace('/', "\\")))
        } else {
            PathBuf::from(posix)
        }
    }

    /// [`abs`] as a string.
    pub(crate) fn abs_str(posix: &str) -> String {
        abs(posix).to_string_lossy().into_owned()
    }
}
