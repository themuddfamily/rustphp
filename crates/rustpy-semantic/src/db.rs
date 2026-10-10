//! The analysis database: files, parses and scope models shared between the
//! editor and language services (roadmap §2.2 "Project-wide index").
//!
//! Files come from two places: open editors push their text with
//! [`Analysis::set_file_text`], everything else is read from disk on demand.
//! Disk copies remember the size and modification time they were read with,
//! so a file changed outside the editor (git, a formatter, a multi-file
//! refactoring, ...) is re-read instead of serving stale text and offsets.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use parking_lot::RwLock;
use rustc_hash::{FxHashMap, FxHashSet};
use rustpy_core::{FileId, FileIdAllocator};
use rustpy_syntax::Parse;

use crate::module::{ModuleResolver, ModuleSource};
use crate::scope::{self, ScopeModel};

/// Size and modification time of a file as it was read from disk; a
/// different stamp means the file changed since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    pub len: u64,
    pub mtime: Option<SystemTime>,
}

impl DiskStamp {
    /// The current stamp of the regular file at `path` (`None` when missing).
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        meta.is_file().then(|| Self { len: meta.len(), mtime: meta.modified().ok() })
    }
}

/// Module lookups made during inference trust a disk file for this long
/// before comparing its stamp again (explicit path lookups always compare).
const RECHECK_MS: u64 = 1000;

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
    /// Stamp of the disk contents the text was read from (`None` for editor
    /// text and for virtual files such as bundled stubs).
    pub disk_stamp: Option<DiskStamp>,
    /// When the stamp was last compared with the disk (database clock, ms).
    checked_ms: AtomicU64,
    /// Flow analysis of this version's scopes, computed on demand.
    pub(crate) flow: crate::flow::FlowCache,
    /// Names of this version's `@deprecated` definitions, computed on demand
    /// (`PyDeprecation` consults every loaded file on each inspection).
    pub(crate) deprecated_names: std::sync::OnceLock<Vec<smol_str::SmolStr>>,
}

impl FileInfo {
    fn new(id: FileId, path: PathBuf, module_name: Option<String>, text: String, is_stub: bool, is_open: bool, env: &crate::static_cond::StaticEnv) -> Self {
        let parse = rustpy_syntax::parse(&text);
        Self::with_parse(id, path, module_name, text, parse, is_stub, is_open, env)
    }

    /// Like [`FileInfo::new`] with an existing parse of `text`.
    #[allow(clippy::too_many_arguments)]
    fn with_parse(id: FileId, path: PathBuf, module_name: Option<String>, text: String, parse: Parse, is_stub: bool, is_open: bool, env: &crate::static_cond::StaticEnv) -> Self {
        let static_env = is_stub.then(|| env.clone());
        let scopes = scope::build_with(&parse, static_env.as_ref());
        Self { id, path, module_name, text: Arc::from(text), parse, scopes, is_stub, is_open, static_env, disk_stamp: None, checked_ms: AtomicU64::new(0), flow: Default::default(), deprecated_names: std::sync::OnceLock::new() }
    }
    pub fn is_package_init(&self) -> bool {
        self.path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s == "__init__")
    }
}

#[derive(Default)]
struct Files {
    by_id: FxHashMap<FileId, Arc<FileInfo>>,
    by_path: FxHashMap<PathBuf, FileId>,
    /// Module name -> file. `None` caches a failed lookup until the next
    /// structural change (a file appearing or disappearing).
    by_module: FxHashMap<String, Option<FileId>>,
}

impl Files {
    /// Drops the cached copy of `path` unless an editor owns it (module
    /// lookups pointing at it are left to the caller). Returns the copy, to
    /// be freed once the lock is released.
    fn drop_disk_entry(&mut self, path: &Path) -> Option<(FileId, Option<Arc<FileInfo>>)> {
        let id = self.by_path.get(path).copied()?;
        if self.by_id.get(&id).is_some_and(|f| f.is_open) {
            return None;
        }
        self.by_path.remove(path);
        Some((id, self.by_id.remove(&id)))
    }
}

/// Thread-safe analysis world.
pub struct Analysis {
    pub resolver: ModuleResolver,
    files: RwLock<Files>,
    ids: FileIdAllocator,
    runtime_types: RwLock<Arc<crate::runtime_types::RuntimeTypes>>,
    runtime_docs: RwLock<Arc<crate::runtime_docs::RuntimeDocs>>,
    clock: Instant,
}

impl Analysis {
    pub fn new(resolver: ModuleResolver) -> Self {
        Self { resolver, files: RwLock::new(Files::default()), ids: FileIdAllocator::new(), runtime_types: RwLock::new(Arc::default()), runtime_docs: RwLock::new(Arc::default()), clock: Instant::now() }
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

    /// Replaces the interpreter's docstrings (see `runtime_docs`).
    pub fn set_runtime_docs(&self, docs: Arc<crate::runtime_docs::RuntimeDocs>) {
        *self.runtime_docs.write() = docs;
    }

    pub fn runtime_docs(&self) -> Arc<crate::runtime_docs::RuntimeDocs> {
        self.runtime_docs.read().clone()
    }

    /// Milliseconds on the database clock (never 0, which means "never checked").
    fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64 + 1
    }

    /// Registers or updates the text of a file (open editor content).
    pub fn set_file_text(&self, path: &Path, text: &str) -> FileId {
        let path = path.to_path_buf();
        // Reparse incrementally from the previous version, outside the lock.
        let previous = {
            let files = self.files.read();
            files.by_path.get(&path).and_then(|id| files.by_id.get(id)).cloned()
        };
        let parse = match &previous {
            Some(old) if &*old.text == text => old.parse.clone(),
            Some(old) => rustpy_syntax::reparse::reparse_text(&old.parse, &old.text, text).0,
            None => rustpy_syntax::parse(text),
        };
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
        let info = Arc::new(FileInfo::with_parse(id, path, module_name.clone(), text.to_string(), parse, is_stub, true, &self.resolver.static_env()));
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
            files.by_module.retain(|_, v| *v != Some(id));
        }
    }

    /// Forgets what is cached for `path` (a file, or a directory and
    /// everything below it) after it changed, appeared or disappeared on
    /// disk; it is re-read on next access. Files open in an editor keep
    /// their editor text. When the set of files changed (rather than the
    /// contents of a known file), module lookups are recomputed too: a new
    /// file can make a failed import resolvable, a deleted one can unshadow
    /// another module.
    pub fn invalidate_path(&self, path: &Path) {
        self.invalidate_paths(&[path.to_path_buf()]);
    }

    /// [`Analysis::invalidate_path`] for a batch of paths (a burst of file
    /// watcher events after `git checkout` or a formatter run), in one pass
    /// over the cache rather than one per path. A path whose cached copy is a
    /// placeholder (a namespace package's `__init__.py`) changes the set of
    /// files when it appears.
    pub fn invalidate_paths(&self, paths: &[PathBuf]) {
        // Ask the file system before taking the lock.
        let mut seen: FxHashSet<&Path> = FxHashSet::default();
        let touched: Vec<(&Path, bool)> = paths.iter().map(PathBuf::as_path).filter(|p| seen.insert(p)).map(|p| (p, p.is_file())).collect();
        if touched.is_empty() {
            return;
        }
        // Directories, and deleted paths that may have been directories.
        let dirs: FxHashSet<&Path> = touched.iter().filter(|(_, is_file)| !is_file).map(|(p, _)| *p).collect();
        let mut files = self.files.write();
        let mut dropped: FxHashSet<FileId> = FxHashSet::default();
        let mut freed: Vec<Arc<FileInfo>> = Vec::new();
        let mut structural = false;
        for &(path, is_file) in &touched {
            let Some(id) = files.by_path.get(path).copied() else {
                // A file the analysis never read: a new file, or a directory.
                structural = true;
                continue;
            };
            let read_from_disk = files.by_id.get(&id).is_some_and(|f| f.disk_stamp.is_some());
            if !is_file || (!read_from_disk && files.by_id.get(&id).is_some_and(|f| !f.is_open)) {
                structural = true;
            }
            if let Some((id, f)) = files.drop_disk_entry(path) {
                dropped.insert(id);
                freed.extend(f);
            }
        }
        if !dirs.is_empty() {
            let below: Vec<PathBuf> = files.by_path.keys().filter(|p| p.ancestors().skip(1).any(|a| dirs.contains(a))).cloned().collect();
            for p in &below {
                if let Some((id, f)) = files.drop_disk_entry(p) {
                    dropped.insert(id);
                    freed.extend(f);
                }
                structural = true;
            }
        }
        if structural {
            files.by_module.clear();
        } else if !dropped.is_empty() {
            files.by_module.retain(|_, v| v.is_none_or(|id| !dropped.contains(&id)));
        }
        drop(files);
        if structural {
            self.resolver.invalidate();
        }
        drop(freed);
    }

    /// Forgets every file read from disk (and every namespace-package
    /// placeholder) and every module lookup (File › Synchronize, bulk
    /// changes): everything is re-read on next access. Editor texts and
    /// bundled stubs stay.
    pub fn invalidate_disk_files(&self) {
        let mut files = self.files.write();
        let disk: Vec<PathBuf> = files.by_id.values().filter(|f| !f.is_open && !f.path.starts_with("<typeshed>")).map(|f| f.path.clone()).collect();
        for p in &disk {
            let _ = files.drop_disk_entry(p);
        }
        files.by_module.clear();
        drop(files);
        self.resolver.invalidate();
    }

    /// Forgets every module lookup (successful or failed) without dropping
    /// file contents: after packages were installed or removed outside the
    /// project (a virtual environment's `site-packages`), imports are
    /// resolved again on next access.
    pub fn invalidate_modules(&self) {
        self.files.write().by_module.clear();
        self.resolver.invalidate();
    }

    pub fn file(&self, id: FileId) -> Option<Arc<FileInfo>> {
        self.files.read().by_id.get(&id).cloned()
    }

    fn cached(&self, path: &Path) -> Option<Arc<FileInfo>> {
        let files = self.files.read();
        files.by_path.get(path).and_then(|id| files.by_id.get(id)).cloned()
    }

    /// File for a path, loading it from disk if it is not open. A cached
    /// disk copy is re-read when the file changed on disk since it was read,
    /// and forgotten when the file was deleted.
    pub fn file_for_path(&self, path: &Path) -> Option<Arc<FileInfo>> {
        match self.cached(path) {
            Some(f) => self.fresh(f, true),
            None => self.load(path, None),
        }
    }

    /// `f`, or its current contents when the disk copy changed since it was
    /// read (`force`: compare even if the stamp was compared moments ago).
    fn fresh(&self, f: Arc<FileInfo>, force: bool) -> Option<Arc<FileInfo>> {
        let Some(stamp) = f.disk_stamp else { return Some(f) };
        let now = self.now_ms();
        if !force && now.saturating_sub(f.checked_ms.load(Ordering::Relaxed)) < RECHECK_MS {
            return Some(f);
        }
        match DiskStamp::of(&f.path) {
            Some(s) if s == stamp => {
                f.checked_ms.store(now, Ordering::Relaxed);
                Some(f)
            }
            Some(_) => self.load(&f.path, Some(f.id)),
            None => {
                self.invalidate_path(&f.path);
                None
            }
        }
    }

    /// Reads `path` from disk (re-using `reuse` as its id when re-reading a
    /// cached file, so ids held elsewhere stay valid).
    fn load(&self, path: &Path, reuse: Option<FileId>) -> Option<Arc<FileInfo>> {
        // Stamp before reading: a write racing the read is noticed next time.
        let stamp = DiskStamp::of(path);
        let Ok(text) = std::fs::read_to_string(path) else {
            if reuse.is_some() {
                self.invalidate_path(path);
            }
            return None;
        };
        let id = reuse.unwrap_or_else(|| self.ids.alloc());
        let module_name = self.resolver.module_name_of(path);
        let is_stub = path.extension().and_then(|e| e.to_str()) == Some("pyi");
        let mut info = FileInfo::new(id, path.to_path_buf(), module_name.clone(), text, is_stub, false, &self.resolver.static_env());
        info.disk_stamp = Some(stamp.unwrap_or(DiskStamp { len: info.text.len() as u64, mtime: None }));
        info.checked_ms = AtomicU64::new(self.now_ms());
        let info = Arc::new(info);
        let mut files = self.files.write();
        // An editor opened the file meanwhile: its text wins.
        if let Some(open) = files.by_path.get(path).and_then(|id| files.by_id.get(id)).filter(|f| f.is_open) {
            return Some(open.clone());
        }
        if let Some(old) = files.by_path.insert(path.to_path_buf(), id).filter(|old| *old != id) {
            files.by_id.remove(&old);
        }
        files.by_id.insert(id, info.clone());
        if let Some(m) = module_name {
            let entry = files.by_module.entry(m).or_insert(None);
            if entry.is_none() {
                *entry = Some(id);
            }
        }
        Some(info)
    }

    /// The file implementing a dotted module name, if resolvable.
    pub fn module(&self, name: &str) -> Option<Arc<FileInfo>> {
        let hit = self.files.read().by_module.get(name).copied();
        match hit {
            Some(None) => return None,
            Some(Some(id)) => {
                if let Some(f) = self.file(id).and_then(|f| self.fresh(f, false)) {
                    return Some(f);
                }
                // The file is gone: resolve the name again.
                self.files.write().by_module.remove(name);
            }
            None => {}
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
            Some(ModuleSource::Binary(path)) => self.binary_module(&path, Some(name.to_string())),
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
            ModuleSource::File { path, .. } => match self.cached(&path) {
                Some(f) => self.fresh(f, false),
                None => self.load(&path, None),
            },
            ModuleSource::Namespace(dir) => self.insert_virtual(dir.join("__init__.py"), None, String::new(), false),
            ModuleSource::Stub(s) => self.module(&s),
            ModuleSource::Binary(path) => {
                let name = self.resolver.module_name_of(&path);
                self.binary_module(&path, name)
            }
        }
    }

    /// The placeholder stub of a compiled extension module (see
    /// [`crate::module::BINARY_MODULE_STUB`]): a virtual read-only file.
    fn binary_module(&self, path: &Path, module_name: Option<String>) -> Option<Arc<FileInfo>> {
        let file_name = path.file_name()?.to_string_lossy().into_owned();
        let shown = module_name.clone().unwrap_or_else(|| crate::module::extension_module_name(&file_name).unwrap_or("module").to_string());
        let virtual_path = PathBuf::from(format!("<typeshed>/@compiled/{shown}.pyi"));
        let text = format!("# {}\n{}", path.display(), crate::module::BINARY_MODULE_STUB);
        self.insert_virtual(virtual_path, module_name, text, true)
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

    #[test]
    fn closed_files_follow_the_disk() {
        let dir = tempdir::TempDir::new("rustpy-db").unwrap();
        let path = dir.path().join("util.py");
        std::fs::write(&path, "def f():\n    pass\n").unwrap();
        let db = Analysis::for_project(dir.path());
        let first = db.file_for_path(&path).unwrap();
        assert!(first.disk_stamp.is_some() && !first.is_open);
        // Unchanged on disk: the cached copy is served.
        assert!(Arc::ptr_eq(&first, &db.file_for_path(&path).unwrap()));
        // Rewritten outside the editor: re-read under the same id.
        std::fs::write(&path, "import os\n\n\ndef f():\n    return os.sep\n").unwrap();
        let second = db.file_for_path(&path).unwrap();
        assert_eq!(&*second.text, "import os\n\n\ndef f():\n    return os.sep\n");
        assert_eq!(second.id, first.id);
        assert_eq!(db.file(first.id).unwrap().text, second.text);
        // Module lookups see the new text once the path is invalidated.
        std::fs::write(&path, "X = 1\n").unwrap();
        db.invalidate_path(&path);
        assert_eq!(&*db.module("util").unwrap().text, "X = 1\n");
        // Deleted: forgotten.
        std::fs::remove_file(&path).unwrap();
        assert!(db.file_for_path(&path).is_none());
        db.invalidate_path(&path);
        assert!(db.module("util").is_none());
    }

    #[test]
    fn failed_module_lookups_recover_when_the_file_appears() {
        let dir = tempdir::TempDir::new("rustpy-db").unwrap();
        let db = Analysis::for_project(dir.path());
        assert!(db.module("late").is_none());
        assert!(db.module("late").is_none(), "cached miss");
        let path = dir.path().join("late.py");
        std::fs::write(&path, "VALUE = 2\n").unwrap();
        db.invalidate_path(&path);
        assert_eq!(&*db.module("late").expect("resolvable after the file appeared").text, "VALUE = 2\n");
        // A new package directory is picked up as well.
        assert!(db.module("pkg.mod").is_none());
        std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
        std::fs::write(dir.path().join("pkg/__init__.py"), "").unwrap();
        std::fs::write(dir.path().join("pkg/mod.py"), "Y = 3\n").unwrap();
        assert!(db.module("pkg.mod").is_none(), "cached miss");
        db.invalidate_path(&dir.path().join("pkg"));
        assert_eq!(&*db.module("pkg.mod").unwrap().text, "Y = 3\n");
        // A namespace package that gains an `__init__.py` stops being a placeholder.
        std::fs::create_dir_all(dir.path().join("ns")).unwrap();
        std::fs::write(dir.path().join("ns/m.py"), "").unwrap();
        assert_eq!(&*db.module("ns").unwrap().text, "");
        std::fs::write(dir.path().join("ns/__init__.py"), "Z = 4\n").unwrap();
        db.invalidate_disk_files();
        assert_eq!(&*db.module("ns").unwrap().text, "Z = 4\n");
    }

    #[test]
    fn editor_text_wins_until_closed() {
        let dir = tempdir::TempDir::new("rustpy-db").unwrap();
        let path = dir.path().join("m.py");
        std::fs::write(&path, "on_disk = 1\n").unwrap();
        let db = Analysis::for_project(dir.path());
        db.set_file_text(&path, "unsaved = 2\n");
        db.invalidate_path(&path);
        db.invalidate_disk_files();
        assert_eq!(&*db.file_for_path(&path).unwrap().text, "unsaved = 2\n");
        assert_eq!(&*db.module("m").unwrap().text, "unsaved = 2\n");
        // Closing the tab without saving falls back to the disk text.
        db.close_file(&path);
        assert_eq!(&*db.file_for_path(&path).unwrap().text, "on_disk = 1\n");
        assert_eq!(&*db.module("m").unwrap().text, "on_disk = 1\n");
    }
}
