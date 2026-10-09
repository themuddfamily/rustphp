//! Module name resolution: project source roots, extra search paths
//! (site-packages), and the bundled typeshed stubs (roadmap §2.2 "Module index").

use std::path::{Path, PathBuf};

use parking_lot::RwLock;
use rustc_hash::FxHashMap;

use crate::typeshed;

/// Where a module's source comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModuleSource {
    /// A `.py` / `.pyi` file on disk. `is_package` marks `__init__` files.
    File { path: PathBuf, is_package: bool },
    /// A directory without `__init__.py` (PEP 420 namespace package).
    Namespace(PathBuf),
    /// A bundled typeshed stdlib stub, identified by dotted module name.
    Stub(String),
}

impl ModuleSource {
    pub fn path(&self) -> Option<&Path> {
        match self {
            ModuleSource::File { path, .. } => Some(path),
            ModuleSource::Namespace(p) => Some(p),
            ModuleSource::Stub(_) => None,
        }
    }
    pub fn is_package(&self) -> bool {
        match self {
            ModuleSource::File { is_package, .. } => *is_package,
            ModuleSource::Namespace(_) => true,
            ModuleSource::Stub(name) => typeshed::is_package(name),
        }
    }
    pub fn text(&self) -> Option<String> {
        match self {
            ModuleSource::File { path, .. } => std::fs::read_to_string(path).ok(),
            ModuleSource::Namespace(_) => Some(String::new()),
            ModuleSource::Stub(name) => typeshed::stub_for_module(name).map(str::to_owned),
        }
    }
}

/// Resolves dotted module names to sources.
#[derive(Debug)]
pub struct ModuleResolver {
    /// Project source roots (content roots + marked source roots), highest priority first.
    pub roots: Vec<PathBuf>,
    /// Interpreter search paths (site-packages, …).
    pub search_paths: Vec<PathBuf>,
    pub python_version: typeshed::PyVersion,
    /// `sys.platform` of the target interpreter (the host's by default).
    pub platform: String,
    cache: RwLock<FxHashMap<String, Option<ModuleSource>>>,
}

impl ModuleResolver {
    pub fn new(roots: Vec<PathBuf>, search_paths: Vec<PathBuf>, python_version: typeshed::PyVersion) -> Self {
        Self { roots, search_paths, python_version, platform: crate::static_cond::host_platform().to_string(), cache: RwLock::new(FxHashMap::default()) }
    }

    /// Targets the interpreter's `sys.platform` (an empty value keeps the host's).
    pub fn with_platform(mut self, platform: &str) -> Self {
        if !platform.is_empty() {
            self.platform = platform.to_string();
        }
        self
    }

    /// The environment version/platform branches of stubs are evaluated in.
    pub fn static_env(&self) -> crate::static_cond::StaticEnv {
        crate::static_cond::StaticEnv::new(self.python_version, &self.platform)
    }

    pub fn invalidate(&self) {
        self.cache.write().clear();
    }

    /// Resolves an absolute dotted name such as `os.path` or `pkg.mod`.
    pub fn resolve(&self, name: &str) -> Option<ModuleSource> {
        if name.is_empty() {
            return None;
        }
        if let Some(hit) = self.cache.read().get(name) {
            return hit.clone();
        }
        let result = self.resolve_uncached(name);
        self.cache.write().insert(name.to_string(), result.clone());
        result
    }

    fn resolve_uncached(&self, name: &str) -> Option<ModuleSource> {
        let parts: Vec<&str> = name.split('.').collect();
        // Project files shadow the stdlib (like sys.path[0]), except for `builtins`/`typing` core modules.
        let protected = matches!(parts[0], "builtins" | "typing" | "typing_extensions" | "_typeshed" | "collections" | "abc");
        if !protected {
            for root in &self.roots {
                if let Some(src) = Self::resolve_in_dir(root, &parts) {
                    return Some(src);
                }
            }
        }
        // The typed stdlib stubs win over the interpreter's untyped sources
        // (its sys.path includes the stdlib directory itself).
        if typeshed::stub_for_module(name).is_some() && typeshed::module_available(name, self.python_version) {
            return Some(ModuleSource::Stub(name.to_string()));
        }
        let dirs: Vec<&PathBuf> = if protected { self.roots.iter().chain(self.search_paths.iter()).collect() } else { self.search_paths.iter().collect() };
        for root in dirs {
            if let Some(src) = Self::resolve_in_dir(root, &parts) {
                return Some(src);
            }
        }
        None
    }

    /// The Python source of `name` in the interpreter's search paths only
    /// (bypassing stubs), e.g. for documentation that stubs do not carry.
    pub fn resolve_source(&self, name: &str) -> Option<PathBuf> {
        let parts: Vec<&str> = name.split('.').collect();
        for root in &self.search_paths {
            if let Some(ModuleSource::File { path, .. }) = Self::resolve_in_dir(root, &parts) {
                if path.extension().and_then(|e| e.to_str()) == Some("py") {
                    return Some(path);
                }
                // A `.pyi` beside the source: use the source.
                let py = path.with_extension("py");
                if py.is_file() {
                    return Some(py);
                }
            }
        }
        None
    }

    fn resolve_in_dir(root: &Path, parts: &[&str]) -> Option<ModuleSource> {
        let mut dir = root.to_path_buf();
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            let pkg_dir = dir.join(part);
            if last {
                for (file, is_package) in [(pkg_dir.join("__init__.pyi"), true), (pkg_dir.join("__init__.py"), true), (dir.join(format!("{part}.pyi")), false), (dir.join(format!("{part}.py")), false)] {
                    if file.is_file() {
                        return Some(ModuleSource::File { path: file, is_package });
                    }
                }
                if pkg_dir.is_dir() {
                    return Some(ModuleSource::Namespace(pkg_dir));
                }
                return None;
            }
            if !pkg_dir.is_dir() {
                return None;
            }
            dir = pkg_dir;
        }
        None
    }

    /// Resolves `from <dots><module> import …` relative to `from_file`.
    /// `level` is the number of leading dots.
    pub fn resolve_relative(&self, from_file: &Path, level: usize, module: &str) -> Option<ModuleSource> {
        if level == 0 {
            return self.resolve(module);
        }
        let mut dir = from_file.parent()?.to_path_buf();
        // `.` refers to the package directory of the current file (its parent
        // dir, which for `__init__.py` is the package itself).
        for _ in 1..level {
            dir = dir.parent()?.to_path_buf();
        }
        if module.is_empty() {
            for init in ["__init__.pyi", "__init__.py"] {
                let p = dir.join(init);
                if p.is_file() {
                    return Some(ModuleSource::File { path: p, is_package: true });
                }
            }
            return Some(ModuleSource::Namespace(dir));
        }
        let parts: Vec<&str> = module.split('.').collect();
        Self::resolve_in_dir(&dir, &parts)
    }

    /// Dotted module name of a file inside one of the roots, e.g. `pkg.mod`.
    pub fn module_name_of(&self, file: &Path) -> Option<String> {
        for root in self.roots.iter().chain(self.search_paths.iter()) {
            if let Ok(rel) = file.strip_prefix(root) {
                let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                if let Some(last) = parts.last_mut() {
                    if let Some(stem) = Path::new(last).file_stem().map(|s| s.to_string_lossy().into_owned()) {
                        *last = stem;
                    }
                }
                if parts.last().map(String::as_str) == Some("__init__") {
                    parts.pop();
                }
                if parts.is_empty() {
                    return None;
                }
                return Some(parts.join("."));
            }
        }
        None
    }

    /// Names of importable submodules of `package` (for completion).
    pub fn submodules(&self, package: &str) -> Vec<String> {
        let mut out = Vec::new();
        match self.resolve(package) {
            Some(ModuleSource::File { path, is_package: true }) => {
                if let Some(dir) = path.parent() {
                    out.extend(list_dir_modules(dir));
                }
            }
            Some(ModuleSource::File { is_package: false, .. }) => {}
            Some(ModuleSource::Namespace(dir)) => out.extend(list_dir_modules(&dir)),
            Some(ModuleSource::Stub(name)) => {
                let prefix = format!("{name}.");
                for m in typeshed::all_modules() {
                    if let Some(rest) = m.strip_prefix(&prefix) {
                        if !rest.contains('.') {
                            out.push(rest.to_string());
                        }
                    }
                }
            }
            None => {}
        }
        out.sort();
        out.dedup();
        out
    }

    /// Top-level importable names: project modules, search-path modules and stdlib.
    pub fn top_level_modules(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for root in self.roots.iter().chain(self.search_paths.iter()) {
            out.extend(list_dir_modules(root));
        }
        out.extend(typeshed::top_level_modules().filter(|m| !m.starts_with('_') && typeshed::module_available(m, self.python_version)).map(str::to_owned));
        out.sort();
        out.dedup();
        out
    }
}

fn list_dir_modules(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.starts_with('.') && name != "__pycache__" {
                out.push(name);
            }
        } else if let Some(stem) = name.strip_suffix(".py").or_else(|| name.strip_suffix(".pyi")) {
            if stem != "__init__" && stem.chars().all(|c| c.is_alphanumeric() || c == '_') {
                out.push(stem.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempdir::TempDir, ModuleResolver) {
        let dir = tempdir::TempDir::new("rustpy-mod").unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("pkg/sub")).unwrap();
        std::fs::write(root.join("main.py"), "").unwrap();
        std::fs::write(root.join("pkg/__init__.py"), "").unwrap();
        std::fs::write(root.join("pkg/util.py"), "").unwrap();
        std::fs::write(root.join("pkg/util.pyi"), "").unwrap();
        std::fs::write(root.join("pkg/sub/const.py"), "").unwrap();
        std::fs::create_dir_all(root.join("ns/inner")).unwrap();
        std::fs::write(root.join("ns/inner/x.py"), "").unwrap();
        let r = ModuleResolver::new(vec![root], vec![], (3, 12));
        (dir, r)
    }

    #[test]
    fn resolves_project_modules_and_stubs() {
        let (dir, r) = project();
        let root = dir.path();
        assert_eq!(r.resolve("main"), Some(ModuleSource::File { path: root.join("main.py"), is_package: false }));
        assert_eq!(r.resolve("pkg"), Some(ModuleSource::File { path: root.join("pkg/__init__.py"), is_package: true }));
        assert_eq!(r.resolve("pkg.util"), Some(ModuleSource::File { path: root.join("pkg/util.pyi"), is_package: false }), "stub beside source wins");
        assert_eq!(r.resolve("pkg.sub.const").and_then(|s| s.path().map(Path::to_path_buf)), Some(root.join("pkg/sub/const.py")));
        assert!(matches!(r.resolve("ns.inner"), Some(ModuleSource::Namespace(_))));
        assert_eq!(r.resolve("os.path"), Some(ModuleSource::Stub("os.path".into())));
        assert_eq!(r.resolve("nope.nothing"), None);
        assert_eq!(r.module_name_of(&root.join("pkg/sub/const.py")).as_deref(), Some("pkg.sub.const"));
        assert_eq!(r.module_name_of(&root.join("pkg/__init__.py")).as_deref(), Some("pkg"));
        assert_eq!(r.resolve_relative(&root.join("pkg/sub/const.py"), 2, "util").and_then(|s| s.path().map(Path::to_path_buf)), Some(root.join("pkg/util.pyi")));
        assert_eq!(r.resolve_relative(&root.join("pkg/__init__.py"), 1, "util").and_then(|s| s.path().map(Path::to_path_buf)), Some(root.join("pkg/util.pyi")));
        assert!(r.submodules("pkg").contains(&"util".to_string()));
        assert!(r.submodules("os").contains(&"path".to_string()));
        assert!(r.top_level_modules().contains(&"json".to_string()));
        assert!(r.top_level_modules().contains(&"pkg".to_string()));
    }
}
