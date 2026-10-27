//! Package management backends: Composer ([`composer`]) and Python (PyCharm "Python Packages" tool window,
//! `requirements.txt` inspections): installed-package listing through pip (or
//! `importlib.metadata` when pip is missing), `pip show` details, background
//! install/uninstall/upgrade tasks with streamed output, PyPI JSON lookups,
//! PEP 440-ish version handling and known-vulnerability checks against OSV
//! ("Vulnerable Dependencies", see [`vuln`]).
//!
//! All functions that run the interpreter block until the command finishes
//! (typically well under a second for `list`, longer for `--outdated`, which
//! talks to the index); call them from a worker thread in the UI.

pub mod composer;
#[cfg(feature = "python")]
pub mod distributions;
pub mod npm;
mod package_name;
#[cfg(feature = "python")]
pub mod pip;
#[cfg(feature = "python")]
pub mod project;
#[cfg(feature = "python")]
pub mod pypi;
#[cfg(feature = "python")]
pub mod requirements;
#[cfg(feature = "python")]
pub mod requirements_file;
pub mod task;
pub mod version;
pub mod vuln;

#[cfg(feature = "python")]
pub use python_backend::*;

pub use package_name::normalize_name;
#[cfg(feature = "python")]
pub use requirements::{parse_requirements, unsatisfied, Requirement};
pub use version::{parse_version, specifier_matches, Version};
pub use vuln::{
    check_vulnerabilities_in, parse_osv_batch, parse_osv_vuln, parse_osv_vuln_in, severity_rank,
    suggested_upgrade, Ecosystem, Vulnerability, MAX_DETAIL_LOOKUPS,
};

#[cfg(feature = "python")]
mod python_backend;
