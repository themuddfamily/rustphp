//! The analysis database: files, parses and scope models shared between the
//! editor and language services (roadmap §2.2 "Project-wide index").

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use rustpy_core::{FileId, FileIdAllocator};
use rustpy_syntax::Parse;

use crate::module::{ModuleResolver, ModuleSource};
use crate::scope::{self, ScopeModel};

/// Everything the analyzer knows about one file.
#[derive(Debug)]
pub struct FileInfo {
    pub id: FileId,
    /// Real path, or `<typeshed>/<module>.pyi` for bundled stubs.
    pub path: PathBuf,
    pub module_name: Option<String>,
    pub text: Arc<str>,
    pub parse: Parse,
    pub scopes: ScopeModel,
    pub is_stub: bool,
    /// Whether the text comes from an open editor (vs. loaded from disk).
    pub is_open: bool,
    /// For stubs: the interpreter version/platform their `if sys.version_info`
    /// / `sys.platform` branches are evaluated for (dead branches bind nothing).
    pub static_env: Option<crate::static_cond::StaticEnv>,
}

impl FileInfo {
    fn new(id: FileId, path: PathBuf, module_name: Option<String>, text: String, is_stub: bool, is_open: bool, env: &crate::static_cond::StaticEnv) -> Self {
        let parse = rustpy_syntax::parse(&text);
        let static_env = is_stub.then(|| env.clone());
        let scopes = scope::build_with(&parse, static_env.as_ref());
        Self { id, path, module_name, text: Arc::from(text), parse, scopes, is_stub, is_open, static_env }
    }
    pub fn is_package_init(&self) -> bool {
        self.path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s == "__init__")
    }
}

#[derive(Default)]
struct Files {
    by_id: FxHashMap<FileId, Arc<FileInfo>>,
    by_path: FxHashMap<PathBuf, FileId>,
    by_module: FxHashMap<String, Option<FileId>>,
}

/// Thread-safe analysis world.
pub struct Analysis {
    pub resolver: ModuleResolver,
    files: RwLock<Files>,
    ids: FileIdAllocator,
    runtime_types: RwLock<Arc<crate::runtime_types::RuntimeTypes>>,
}

impl Analysis {
    pub fn new(resolver: ModuleResolver) -> Self {
        Self { resolver, files: RwLock::new(Files::default()), ids: FileIdAllocator::new(), runtime_types: RwLock::new(Arc::default()) }
    }

    /// Convenience: a project rooted at `root` targeting Python 3.12.
    pub fn for_project(root: &Path) -> Self {
        Self::new(ModuleResolver::new(vec![root.to_path_buf()], Vec::new(), (3, 12)))
    }

    /// Replaces the collected run-time types (see `runtime_types`).
    pub fn set_runtime_types(&self, rt: crate::runtime_types::RuntimeTypes) {
        *self.runtime_types.write() = Arc::new(rt);
    }

    pub fn runtime_types(&self) -> Arc<crate::runtime_types::RuntimeTypes> {
        self.runtime_types.read().clone()
    }

    /// Registers or updates the text of a file (open editor content).
    pub fn set_file_text(&self, path: &Path, text: &str) -> FileId {
        let path = path.to_path_buf();
        let mut files = self.files.write();
        let id = match files.by_path.get(&path) {
            Some(id) => *id,
            None => {
                let id = self.ids.alloc();
                files.by_path.insert(path.clone(), id);
                id
            }
        };
        let module_name = self.resolver.module_name_of(&path);
        let is_stub = path.extension().and_then(|e| e.to_str()) == Some("pyi");
        let info = Arc::new(FileInfo::new(id, path, module_name.clone(), text.to_string(), is_stub, true, &self.resolver.static_env()));
        files.by_id.insert(id, info);
        if let Some(m) = module_name {
            files.by_module.insert(m, Some(id));
        }
        id
    }

    /// Removes an open file's content (falls back to disk on next access).
    pub fn close_file(&self, path: &Path) {
        let mut files = self.files.write();
        if let Some(id) = files.by_path.remove(path) {
            let module = files.by_id.remove(&id).and_then(|f| f.module_name.clone());
            if let Some(m) = module {
                files.by_module.remove(&m);
            }
        }
    }

    pub fn file(&self, id: FileId) -> Option<Arc<FileInfo>> {
        self.files.read().by_id.get(&id).cloned()
    }

    /// File for a path, loading it from disk if it is not open.
    pub fn file_for_path(&self, path: &Path) -> Option<Arc<FileInfo>> {
        if let Some(id) = self.files.read().by_path.get(path) {
            return self.file(*id);
        }
        let text = std::fs::read_to_string(path).ok()?;
        let id = self.ids.alloc();
        let module_name = self.resolver.module_name_of(path);
        let is_stub = path.extension().and_then(|e| e.to_str()) == Some("pyi");
        let info = Arc::new(FileInfo::new(id, path.to_path_buf(), module_name.clone(), text, is_stub, false, &self.resolver.static_env()));
        let mut files = self.files.write();
        files.by_path.insert(path.to_path_buf(), id);
        files.by_id.insert(id, info.clone());
        if let Some(m) = module_name {
            files.by_module.entry(m).or_insert(Some(id));
        }
        Some(info)
    }

    /// The file implementing a dotted module name, if resolvable.
    pub fn module(&self, name: &str) -> Option<Arc<FileInfo>> {
        if let Some(hit) = self.files.read().by_module.get(name) {
            return hit.and_then(|id| self.file(id));
        }
        let src = self.resolver.resolve(name);
        let result = match src {
            Some(ModuleSource::File { path, .. }) => self.file_for_path(&path),
            Some(ModuleSource::Namespace(dir)) => {
                let path = dir.join("__init__.py");
                self.insert_virtual(path, Some(name.to_string()), String::new(), false)
            }
            Some(ModuleSource::Stub(stub)) => {
                let text = crate::typeshed::stub_for_module(&stub).unwrap_or("").to_string();
                let path = PathBuf::from(format!("<typeshed>/{}.pyi", stub.replace('.', "/")));
                self.insert_virtual(path, Some(name.to_string()), text, true)
            }
            None => None,
        };
        self.files.write().by_module.insert(name.to_string(), result.as_ref().map(|f| f.id));
        result
    }

    fn insert_virtual(&self, path: PathBuf, module_name: Option<String>, text: String, is_stub: bool) -> Option<Arc<FileInfo>> {
        if let Some(id) = self.files.read().by_path.get(&path) {
            return self.file(*id);
        }
        let id = self.ids.alloc();
        let info = Arc::new(FileInfo::new(id, path.clone(), module_name, text, is_stub, false, &self.resolver.static_env()));
        let mut files = self.files.write();
        files.by_path.insert(path, id);
        files.by_id.insert(id, info.clone());
        Some(info)
    }

    /// Resolves `from <level dots><module> import` relative to `from_file`.
    pub fn module_relative(&self, from_file: &FileInfo, level: usize, module: &str) -> Option<Arc<FileInfo>> {
        if level == 0 {
            return self.module(module);
        }
        if from_file.path.starts_with("<typeshed>") {
            // Relative imports inside stubs: compute from the module name.
            let base = from_file.module_name.as_deref()?;
            let mut parts: Vec<&str> = base.split('.').collect();
            if !from_file.is_package_init() && !crate::typeshed::is_package(base) {
                parts.pop();
            }
            for _ in 1..level {
                parts.pop();
            }
            let mut name = parts.join(".");
            if !module.is_empty() {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(module);
            }
            return self.module(&name);
        }
        match self.resolver.resolve_relative(&from_file.path, level, module)? {
            ModuleSource::File { path, .. } => self.file_for_path(&path),
            ModuleSource::Namespace(dir) => self.insert_virtual(dir.join("__init__.py"), None, String::new(), false),
            ModuleSource::Stub(s) => self.module(&s),
        }
    }

    /// The `builtins` stub.
    pub fn builtins(&self) -> Option<Arc<FileInfo>> {
        self.module("builtins")
    }

    pub fn open_files(&self) -> Vec<Arc<FileInfo>> {
        self.files.read().by_id.values().filter(|f| f.is_open).cloned().collect()
    }

    pub fn all_files(&self) -> Vec<Arc<FileInfo>> {
        self.files.read().by_id.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_builtins_and_open_files() {
        let db = Analysis::for_project(Path::new("/nonexistent-root"));
        let b = db.builtins().unwrap();
        assert!(b.is_stub);
        assert!(b.scopes.scope(b.scopes.module_scope()).bindings.contains_key("int"));
        assert!(b.scopes.scope(b.scopes.module_scope()).bindings.contains_key("len"));
        let id = db.set_file_text(Path::new("/nonexistent-root/m.py"), "x = 1\n");
        let f = db.file(id).unwrap();
        assert_eq!(f.module_name.as_deref(), Some("m"));
        assert!(db.module("m").is_some());
        let os_path = db.module("os.path").unwrap();
        assert!(os_path.path.starts_with("<typeshed>"));
        // relative import inside a stub package
        let rel = db.module_relative(&os_path, 1, "").unwrap();
        assert_eq!(rel.module_name.as_deref(), Some("os"));
    }
}
