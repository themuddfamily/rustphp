//! RustPHP project structure, interpreter discovery and run configuration persistence.

pub mod config;
pub mod configuration_types;
pub mod document_tools;
pub mod env;
pub mod environment_manager;
pub mod files;
#[cfg(feature = "python")]
pub mod framework_catalog;
pub mod interpreter;
#[cfg(feature = "python")]
mod interpreter_probe;
#[cfg(all(test, unix, feature = "python"))]
mod interpreter_provider_fixture;
pub mod interpreter_remote;
pub mod manager_layouts;
pub mod native_skeleton;
pub mod php;
pub mod php_config;
pub mod php_run;
pub mod probe;
pub mod project;
pub mod project_templates;
pub mod run_workflow;
pub mod schema_store;
pub mod scope;
pub mod setup;
#[cfg(all(test, unix))]
mod test_executable;
pub mod workspace;

pub use config::{RunConfig, RunConfigKind, RunConfigStore};
pub use interpreter::{discover_interpreters, discover_interpreters_with, Interpreter};
pub use project::{ProjectModel, RootKind};

pub use scope::ProjectScope;
pub use workspace::WorkspaceSnapshot;

pub mod sphinx;

pub mod data_formats;

pub mod data_schemas;
#[cfg(feature = "python")]
pub mod frameworks;
#[cfg(feature = "python")]
pub mod manage_py;

/// [`std::fs::canonicalize`] in the ordinary spelling: on Windows `C:\x` and
/// `\\server\share\x` instead of the verbatim `\\?\C:\x` / `\\?\UNC\…`, so canonical
/// paths compare equal to paths from editors, URIs and settings.
pub fn canonicalize_plain(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let canonical = path.canonicalize()?;
    Ok(std::path::PathBuf::from(
        crate::php::remote::without_verbatim_prefix(&canonical.to_string_lossy()).as_ref(),
    ))
}

/// Platform-neutral absolute paths for tests written with POSIX paths.
#[cfg(test)]
pub(crate) mod test_paths {
    use std::path::PathBuf;

    /// An absolute host path for a POSIX-style test path: `/work/a.php` on Unix,
    /// `C:\work\a.php` on Windows (where `/work` is not absolute).
    pub(crate) fn abs(posix: &str) -> PathBuf {
        assert!(posix.starts_with('/'), "{posix}");
        if cfg!(windows) {
            PathBuf::from(format!("C:{}", posix.replace('/', "\\")))
        } else {
            PathBuf::from(posix)
        }
    }

    /// The `file:` URL of [`abs`].
    pub(crate) fn file_url(posix: &str) -> String {
        url::Url::from_file_path(abs(posix)).unwrap().to_string()
    }

    /// [`abs`] as a string.
    pub(crate) fn abs_str(posix: &str) -> String {
        abs(posix).to_string_lossy().into_owned()
    }
}
