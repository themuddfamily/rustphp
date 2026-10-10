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

/// Where the "Rename element" quick fix (names shadowing an outer scope)
/// starts Rename: its problem under the caret, else the first on the caret's
/// line (Alt+Enter offers the fixes of both).
pub(super) fn rename_fix_target(quick_fixes: &[(TextRange, Vec<QuickFix>)], caret: TextSize, line_of: impl Fn(TextSize) -> usize) -> Option<TextSize> {
    let line = line_of(caret);
    let mut on_line = None;
    for (range, fixes) in quick_fixes {
        if !fixes.iter().any(|f| f.title == inspections::RENAME_ELEMENT_FIX) {
            continue;
        }
        if range.contains_inclusive(caret) {
            return Some(caret);
        }
        if on_line.is_none() && line_of(range.start()) == line {
            on_line = Some(range.start());
        }
    }
    on_line
}

impl IdeApp {
    /// The "Rename element" quick fix: Rename on the shadowing name.
    pub(super) fn rename_element_fix(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let caret = tab.state.primary().head();
        let Some(at) = rename_fix_target(&tab.state.quick_fixes, caret, |o| tab.state.doc.line_of(o)) else { return };
        if at != caret {
            tab.state.set_carets(vec![crate::editor::Caret::at(at)]);
        }
        self.pending_action = Some(Action::Rename);
    }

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

    #[test]
    fn rename_fix_targets_the_shadowing_name() {
        let text = "def load(data, json):\n    return data\n";
        let line_of = |o: TextSize| text[..usize::from(o)].matches('\n').count();
        let rename = || vec![QuickFix { title: inspections::RENAME_ELEMENT_FIX.into(), edits: Vec::new() }];
        let at = |s: &str| TextSize::new(text.find(s).unwrap() as u32);
        let range = |s: &str| TextRange::at(at(s), TextSize::new(s.len() as u32));
        let fixes = vec![(range("data"), rename()), (range("json"), rename()), (range("load"), vec![QuickFix { title: "Other".into(), edits: Vec::new() }])];
        // Under the caret: Rename starts where the caret is.
        assert_eq!(rename_fix_target(&fixes, at("json") + TextSize::new(2), line_of), Some(at("json") + TextSize::new(2)));
        // Elsewhere on the line: the first shadowing name.
        assert_eq!(rename_fix_target(&fixes, at("def"), line_of), Some(at("data")));
        // Another line: nothing.
        assert_eq!(rename_fix_target(&fixes, at("return"), line_of), None);
    }
}
