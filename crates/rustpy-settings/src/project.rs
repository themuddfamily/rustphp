//! Shareable project structure: `.rustpy/project.json`, the equivalent of
//! PyCharm's `.iml` file (roadmap §4 "Project structure").
//!
//! It lists the extra content roots and the folders marked Sources, Test
//! Sources, Resources, Templates, Namespace Package or Excluded. Paths are
//! written relative to the project directory so the file can be committed and
//! teammates get the same layout; per-user state (open files, breakpoints,
//! tool-window layout) stays in `workspace.json`.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Workspace, PROJECT_DIR_NAME};

pub const PROJECT_FILE: &str = "project.json";

/// `.rustpy/.gitignore` written next to a new `project.json`: everything in
/// `.rustpy` except the project structure is per-user (and may hold secrets,
/// such as deployment passwords).
const DIR_GITIGNORE: &str = "# Per-user RustPy files. project.json (content roots and folder marks) is meant\n# to be shared through version control.\n*\n!.gitignore\n!project.json\n";

/// What a directory is marked as (Project view › Mark Directory as).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RootKind {
    Sources,
    Tests,
    Resources,
    Templates,
    NamespacePackage,
    Excluded,
}

impl RootKind {
    pub const ALL: [RootKind; 6] = [RootKind::Sources, RootKind::Tests, RootKind::Resources, RootKind::Templates, RootKind::NamespacePackage, RootKind::Excluded];

    /// Menu label ("Mark Directory as" entry).
    pub fn label(self) -> &'static str {
        match self {
            RootKind::Sources => "Sources Root",
            RootKind::Tests => "Test Sources Root",
            RootKind::Resources => "Resource Root",
            RootKind::Templates => "Template Folder",
            RootKind::NamespacePackage => "Namespace Package",
            RootKind::Excluded => "Excluded",
        }
    }

    /// Heading for the folders of this kind (Project Structure page).
    pub fn plural(self) -> &'static str {
        match self {
            RootKind::Sources => "Source Folders",
            RootKind::Tests => "Test Source Folders",
            RootKind::Resources => "Resource Folders",
            RootKind::Templates => "Template Folders",
            RootKind::NamespacePackage => "Namespace Packages",
            RootKind::Excluded => "Excluded Folders",
        }
    }

    /// Folders of this kind are import roots (added to module resolution and `PYTHONPATH`).
    pub fn is_import_root(self) -> bool {
        matches!(self, RootKind::Sources | RootKind::Tests)
    }
}

/// The project structure. In memory every path is absolute; on disk paths
/// inside (or next to) the project directory are relative.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectModel {
    /// Content roots besides the project directory (attached folders, other parts of a monorepo).
    pub content_roots: Vec<PathBuf>,
    pub source_roots: Vec<PathBuf>,
    pub test_roots: Vec<PathBuf>,
    pub resource_roots: Vec<PathBuf>,
    pub template_dirs: Vec<PathBuf>,
    pub namespace_packages: Vec<PathBuf>,
    /// Left out of the file index, search, navigation and refactoring.
    pub excluded: Vec<PathBuf>,
}

impl ProjectModel {
    pub fn path_for(project: &Path) -> PathBuf {
        project.join(PROJECT_DIR_NAME).join(PROJECT_FILE)
    }

    pub fn exists(project: &Path) -> bool {
        Self::path_for(project).is_file()
    }

    /// Reads `.rustpy/project.json`. Without one, the Sources roots and
    /// excluded folders older builds kept in `workspace.json` are used. A file
    /// that cannot be read or parsed (a merge conflict in the shared file) is an
    /// error, so the IDE can tell the user instead of showing an empty structure.
    pub fn try_load(project: &Path) -> Result<ProjectModel, String> {
        let path = Self::path_for(project);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<ProjectModel>(&text).map(|m| m.resolved(project)).map_err(|e| format!("{} is not valid: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::from_workspace(project)),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    /// [`ProjectModel::try_load`]; an unreadable file gives an empty structure.
    pub fn load(project: &Path) -> ProjectModel {
        Self::try_load(project).unwrap_or_else(|e| {
            log::warn!("{e}");
            ProjectModel::default()
        })
    }

    /// [`ProjectModel::try_load`], writing `project.json` when the roots came from
    /// `workspace.json` (once, so they are not lost when that file stops listing them).
    pub fn load_migrating(project: &Path) -> Result<ProjectModel, String> {
        let model = Self::try_load(project)?;
        if !Self::exists(project) && !model.is_empty() {
            if let Err(e) = model.save(project) {
                log::warn!("cannot write {}: {e}", Self::path_for(project).display());
            }
        }
        Ok(model)
    }

    fn from_workspace(project: &Path) -> ProjectModel {
        let ws = Workspace::load(project);
        ProjectModel { source_roots: ws.source_roots, excluded: ws.excluded_dirs, ..Default::default() }.resolved(project)
    }

    /// Writes `project.json` (relative, sorted paths). The first time it also adds a
    /// `.rustpy/.gitignore` that keeps the per-user files out of version control.
    pub fn save(&self, project: &Path) -> anyhow::Result<()> {
        let path = Self::path_for(project);
        let dir = project.join(PROJECT_DIR_NAME);
        std::fs::create_dir_all(&dir)?;
        let ignore = dir.join(".gitignore");
        if !path.exists() && !ignore.exists() {
            std::fs::write(&ignore, DIR_GITIGNORE)?;
        }
        let stored = self.relative_to(project);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&stored)? + "\n")?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        *self == ProjectModel::default()
    }

    pub fn dirs(&self, kind: RootKind) -> &[PathBuf] {
        match kind {
            RootKind::Sources => &self.source_roots,
            RootKind::Tests => &self.test_roots,
            RootKind::Resources => &self.resource_roots,
            RootKind::Templates => &self.template_dirs,
            RootKind::NamespacePackage => &self.namespace_packages,
            RootKind::Excluded => &self.excluded,
        }
    }

    fn dirs_mut(&mut self, kind: RootKind) -> &mut Vec<PathBuf> {
        match kind {
            RootKind::Sources => &mut self.source_roots,
            RootKind::Tests => &mut self.test_roots,
            RootKind::Resources => &mut self.resource_roots,
            RootKind::Templates => &mut self.template_dirs,
            RootKind::NamespacePackage => &mut self.namespace_packages,
            RootKind::Excluded => &mut self.excluded,
        }
    }

    /// How `dir` itself is marked.
    pub fn kind_of(&self, dir: &Path) -> Option<RootKind> {
        RootKind::ALL.into_iter().find(|k| self.dirs(*k).iter().any(|d| d == dir))
    }

    /// Marks `dir` as `kind`, replacing any other mark (`None` unmarks it).
    pub fn mark(&mut self, dir: &Path, kind: Option<RootKind>) {
        for k in RootKind::ALL {
            self.dirs_mut(k).retain(|d| d != dir);
        }
        if let Some(k) = kind {
            let list = self.dirs_mut(k);
            list.push(dir.to_path_buf());
            list.sort();
        }
    }

    /// Attaches a content root; false when it is already one.
    pub fn add_content_root(&mut self, dir: &Path) -> bool {
        if self.content_roots.iter().any(|d| d == dir) {
            return false;
        }
        self.content_roots.push(dir.to_path_buf());
        self.content_roots.sort();
        true
    }

    /// Detaches a content root together with the marks inside it.
    pub fn remove_content_root(&mut self, dir: &Path) {
        self.content_roots.retain(|d| d != dir);
        for k in RootKind::ALL {
            self.dirs_mut(k).retain(|d| !d.starts_with(dir));
        }
    }

    /// Directories imports resolve from (and `PYTHONPATH` lists): the project
    /// directory, the extra content roots, then Sources and Test Sources roots.
    pub fn import_roots(&self, project: &Path) -> Vec<PathBuf> {
        let mut roots = vec![project.to_path_buf()];
        for r in self.content_roots.iter().chain(&self.source_roots).chain(&self.test_roots) {
            if !roots.contains(r) {
                roots.push(r.clone());
            }
        }
        roots
    }

    /// Absolute paths for a model read from disk.
    fn resolved(mut self, project: &Path) -> ProjectModel {
        for list in self.lists_mut() {
            for p in list.iter_mut() {
                *p = resolve(project, p);
            }
            list.sort();
            list.dedup();
        }
        self
    }

    /// Paths as written to disk: relative to the project when they are inside it or
    /// share a parent directory with it, else absolute; `/` separators.
    fn relative_to(&self, project: &Path) -> ProjectModel {
        let mut m = self.clone();
        for list in m.lists_mut() {
            for p in list.iter_mut() {
                *p = relativize(project, p);
            }
            list.sort();
            list.dedup();
        }
        m
    }

    fn lists_mut(&mut self) -> [&mut Vec<PathBuf>; 7] {
        [&mut self.content_roots, &mut self.source_roots, &mut self.test_roots, &mut self.resource_roots, &mut self.template_dirs, &mut self.namespace_packages, &mut self.excluded]
    }
}

/// `stored` (relative to `project`, or absolute) as an absolute, lexically
/// normalized path. Relative paths are split on `/` and `\` and joined part by
/// part: a Windows verbatim project path (`\\?\C:\…`, from `canonicalize`)
/// does not treat `/` as a separator.
fn resolve(project: &Path, stored: &Path) -> PathBuf {
    if stored.is_absolute() {
        let mut out = PathBuf::new();
        for c in stored.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other.as_os_str()),
            }
        }
        return out;
    }
    let mut out = project.to_path_buf();
    for part in stored.to_string_lossy().split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            name => out.push(name),
        }
    }
    out
}

/// `path` relative to `project` (`.` for the project itself, `../x` for a
/// sibling); absolute when the two only share the file-system root.
fn relativize(project: &Path, path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix(project) {
        let s = rest.to_string_lossy().replace('\\', "/");
        return PathBuf::from(if s.is_empty() { ".".to_string() } else { s });
    }
    let p: Vec<Component> = project.components().collect();
    let t: Vec<Component> = path.components().collect();
    let common = p.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let shares_dir = p[..common].iter().any(|c| matches!(c, Component::Normal(_)));
    if !shares_dir {
        return path.to_path_buf();
    }
    let mut parts: Vec<String> = vec!["..".to_string(); p.len() - common];
    parts.extend(t[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    PathBuf::from(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_exclusive_and_saved_relative() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut m = ProjectModel::default();
        m.mark(&root.join("src"), Some(RootKind::Sources));
        m.mark(&root.join("tests"), Some(RootKind::Tests));
        m.mark(&root.join("build"), Some(RootKind::Excluded));
        m.mark(&root.join("tests"), Some(RootKind::Resources));
        assert_eq!(m.kind_of(&root.join("tests")), Some(RootKind::Resources), "one mark per folder");
        assert!(m.test_roots.is_empty());
        assert!(m.add_content_root(&dir.path().join("shared")));
        assert!(!m.add_content_root(&dir.path().join("shared")));
        m.mark(&dir.path().join("shared/lib"), Some(RootKind::Sources));
        m.save(&root).unwrap();

        let text = std::fs::read_to_string(ProjectModel::path_for(&root)).unwrap();
        assert!(text.contains("\"src\""), "{text}");
        assert!(text.contains("\"../shared\""), "siblings are relative: {text}");
        assert!(!text.contains(&root.display().to_string()), "no absolute paths: {text}");
        let ignore = std::fs::read_to_string(root.join(".rustpy/.gitignore")).unwrap();
        assert!(ignore.contains("!project.json"));

        let loaded = ProjectModel::load(&root);
        assert_eq!(loaded, m);
        assert_eq!(loaded.import_roots(&root), vec![root.clone(), dir.path().join("shared"), root.join("src"), dir.path().join("shared/lib")]);
        m.remove_content_root(&dir.path().join("shared"));
        assert_eq!(m.source_roots, vec![root.join("src")], "marks inside a removed content root go too");
        m.mark(&root.join("src"), None);
        assert_eq!(m.kind_of(&root.join("src")), None);
    }

    #[test]
    fn roots_move_from_workspace_json_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let ws = Workspace { source_roots: vec![root.join("src")], excluded_dirs: vec![root.join("vendor")], ..Default::default() };
        ws.save(&root).unwrap();
        assert!(!ProjectModel::exists(&root));
        let m = ProjectModel::load_migrating(&root).unwrap();
        assert_eq!(m.source_roots, vec![root.join("src")]);
        assert_eq!(m.excluded, vec![root.join("vendor")]);
        assert!(ProjectModel::exists(&root), "migrated into project.json");
        // workspace.json no longer lists the roots once they were moved.
        let ws = Workspace { source_roots: Vec::new(), excluded_dirs: Vec::new(), ..Workspace::load(&root) };
        ws.save(&root).unwrap();
        assert!(!std::fs::read_to_string(Workspace::path_for(&root)).unwrap().contains("excluded_dirs"));
        assert_eq!(ProjectModel::load(&root), m);
        // A project without either file has an empty model and writes nothing.
        let empty = tempfile::tempdir().unwrap();
        assert!(ProjectModel::load_migrating(empty.path()).unwrap().is_empty());
        assert!(!ProjectModel::exists(empty.path()));
    }

    #[test]
    fn relative_paths_resolve_lexically() {
        assert_eq!(resolve(Path::new("/w/proj"), Path::new("../shared/./lib")), PathBuf::from("/w/shared/lib"));
        assert_eq!(resolve(Path::new("/w/proj"), Path::new("/abs/dir")), PathBuf::from("/abs/dir"));
        assert_eq!(relativize(Path::new("/w/proj"), Path::new("/w/proj")), PathBuf::from("."));
        assert_eq!(relativize(Path::new("/w/proj"), Path::new("/w/proj/a/b")), PathBuf::from("a/b"));
        assert_eq!(relativize(Path::new("/w/proj"), Path::new("/w/other/x")), PathBuf::from("../other/x"));
        assert_eq!(relativize(Path::new("/w/proj"), Path::new("/opt/lib")), PathBuf::from("/opt/lib"), "only the root in common");
        // Files written on Windows (or edited by hand) may use backslashes; parts are joined one by one.
        assert_eq!(resolve(Path::new("/w/proj"), Path::new("..\\shared\\lib")), PathBuf::from("/w/shared/lib"));
        assert_eq!(resolve(Path::new("/w/proj"), Path::new("src//pkg/")), PathBuf::from("/w/proj/src/pkg"));
        assert_eq!(resolve(Path::new("/w/proj"), Path::new(".")), PathBuf::from("/w/proj"));
    }

    #[test]
    fn unreadable_project_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join(".rustpy")).unwrap();
        std::fs::write(ProjectModel::path_for(&root), "<<<<<<< HEAD\n{\"source_roots\": [\"src\"]}\n=======\n").unwrap();
        let err = ProjectModel::try_load(&root).unwrap_err();
        assert!(err.contains("project.json is not valid"), "{err}");
        assert!(ProjectModel::load_migrating(&root).is_err(), "nothing is migrated over a broken file");
        assert!(ProjectModel::load(&root).is_empty());
        assert!(std::fs::read_to_string(ProjectModel::path_for(&root)).unwrap().starts_with("<<<<<<<"), "the file is left for the user to fix");
    }
}
