//! Code insight glue: the module resolver for a project and interpreter, and
//! keeping module lookups in step with packages installed into a virtual
//! environment inside the project (roadmap §2.2 "Module index").

use super::*;
use rustpy_semantic::module::ModuleResolver;

/// The resolver for the project `roots` (content root first, then source
/// roots) and the selected interpreter. Without an interpreter, source roots
/// still apply (Python 3.12 on the host platform is assumed).
pub(super) fn resolver_for(roots: Vec<PathBuf>, interpreter: Option<&Interpreter>) -> ModuleResolver {
    match interpreter {
        Some(i) => ModuleResolver::new(roots, i.search_paths(), i.major_minor()).with_platform(&i.platform),
        None => ModuleResolver::new(roots, Vec::new(), (3, 12)),
    }
}

/// Whether a file-system event for `path` adds or removes an importable
/// top-level entry of a `site-packages` / `dist-packages` directory (a
/// package being installed or uninstalled), e.g. `.venv/lib/python3.12/
/// site-packages/requests` or `…/site-packages/ujson.cpython-312-x86_64-linux-gnu.so`.
pub(super) fn is_installed_package_entry(path: &Path) -> bool {
    let in_site = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).is_some_and(|n| n == "site-packages" || n == "dist-packages");
    if !in_site {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    !name.ends_with(".dist-info") && !name.ends_with(".egg-info") && name != "__pycache__" && !name.ends_with(".pth") && !name.starts_with('~')
}

/// Whether `path` is a file the module index cares about: Python sources,
/// stubs and compiled extension modules.
pub(super) fn is_module_file(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some("py" | "pyi") => true,
        Some("so" | "pyd") => path.file_name().and_then(|n| n.to_str()).and_then(rustpy_semantic::module::extension_module_name).is_some(),
        _ => false,
    }
}

impl IdeApp {
    /// Packages were installed or removed in an environment the project
    /// contains: failed (and successful) imports are resolved again.
    pub(super) fn installed_packages_changed(&mut self) {
        if let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) {
            analysis.invalidate_modules();
            for t in &mut self.tabs {
                t.state.semantic_version = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_package_installs_and_module_files() {
        assert!(is_installed_package_entry(Path::new("/p/.venv/lib/python3.12/site-packages/requests")));
        assert!(is_installed_package_entry(Path::new("/p/.venv/lib/python3.12/site-packages/ujson.cpython-312-x86_64-linux-gnu.so")));
        assert!(is_installed_package_entry(Path::new("/usr/lib/python3/dist-packages/yaml")));
        assert!(!is_installed_package_entry(Path::new("/p/.venv/lib/python3.12/site-packages/requests-2.31.0.dist-info")));
        assert!(!is_installed_package_entry(Path::new("/p/.venv/lib/python3.12/site-packages/requests/api.py")));
        assert!(!is_installed_package_entry(Path::new("/p/.venv/bin/python")));
        assert!(is_module_file(Path::new("/p/pkg/fast.cpython-312-x86_64-linux-gnu.so")));
        assert!(is_module_file(Path::new("/p/pkg/mod.pyi")));
        assert!(!is_module_file(Path::new("/p/lib/libfoo.so.1")));
        assert!(!is_module_file(Path::new("/p/README.md")));
        let r = resolver_for(vec![PathBuf::from("/p"), PathBuf::from("/p/src")], None);
        assert_eq!(r.roots.len(), 2);
        assert!(r.search_paths.is_empty());
    }
}
