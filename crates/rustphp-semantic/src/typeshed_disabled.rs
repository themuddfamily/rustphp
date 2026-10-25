//! PHP-only builds do not compile the Python stdlib/third-party stub catalogue.
//! The shared module resolution API reports absent stubs instead of inventing
//! a Python module or affecting native PHP runtime stubs.

pub type PyVersion = (u32, u32);

/// No Python stdlib stubs are embedded in PHP-only builds.
pub static TYPESHED_STDLIB: &[(&str, &str)] = &[];

pub fn is_stdlib(_module: &str) -> bool {
    false
}

pub fn stub_for_module(_module: &str) -> Option<&'static str> {
    None
}

pub fn is_package(_module: &str) -> bool {
    false
}

pub fn module_available(_module: &str, _version: PyVersion) -> bool {
    false
}

pub fn top_level_modules() -> impl Iterator<Item = &'static str> {
    std::iter::empty()
}

pub fn all_modules() -> Vec<String> {
    Vec::new()
}
