//! Blade-only static section/stack providers. All ranges are captured host bytes.
use super::*;
use rustphp_semantic::php::blade_symbols::{self, Kind, Workspace};
impl IdeApp {
    fn blade_symbols(&self, path: &Path, root: &Path) -> Workspace {
        let views = views_dir(path, root);
        let mut files = std::collections::BTreeMap::new();
        let mut remaining = 32 * 1024 * 1024usize;
        for relative in files_under(&views, &[".blade.php"]) {
            let path = views.join(relative);
            if let Ok(metadata) = std::fs::metadata(&path) {
                if metadata.len() > 2 * 1024 * 1024 {
                    continue;
                }
            }
            use std::io::Read;
            if let Ok(file) = std::fs::File::open(&path) {
                let mut bytes = Vec::new();
                let limit = remaining.min(2 * 1024 * 1024);
                if file.take(limit as u64 + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() <= limit
                {
                    remaining -= bytes.len();
                    if let Ok(text) = String::from_utf8(bytes) {
                        files.insert(path, text);
                    }
                }
            }
            if remaining == 0 {
                break;
            }
        }
        for tab in &self.tabs {
            if tab.state.language == Language::Blade && !tab.state.is_large_file() {
                if let Some(path) = tab
                    .state
                    .path
                    .as_ref()
                    .filter(|path| path.starts_with(&views))
                {
                    files.insert(path.clone(), tab.state.doc.text());
                }
            }
        }
        Workspace::capture(&views, &files)
    }
    pub(super) fn blade_slot_completion(
        &self,
        path: &Path,
        root: &Path,
        text: &str,
        caret: usize,
    ) -> Option<Proposals> {
        let context = blade_symbols::context(text, TextSize::new(caret as u32))?;
        let graph = self.blade_symbols(path, root);
        let detail = if context.kind == Kind::Section {
            "section"
        } else {
            "stack"
        };
        Some(Proposals {
            start: usize::from(context.range.start()),
            items: graph
                .names(path, &context)
                .into_iter()
                .map(|name| {
                    let insert = blade_symbols::encode(&name, context.quote);
                    (name, insert, detail.to_string())
                })
                .collect(),
        })
    }
    pub(super) fn blade_slot_navigation(&mut self, i: usize, offset: TextSize) -> bool {
        let tab = &self.tabs[i];
        if tab.state.language != Language::Blade || tab.state.is_large_file() {
            return false;
        }
        let Some(path) = tab.state.path.clone() else {
            return false;
        };
        let text = tab.state.doc.text();
        let root = self.project_root();
        let graph = self.blade_symbols(&path, &root);
        let Some(targets) = graph.targets(&path, &text, offset) else {
            return false;
        };
        self.navigate_locations(
            targets
                .into_iter()
                .map(|target| features::Location {
                    path: target.path,
                    range: target.range,
                    is_stub: false,
                })
                .collect(),
            crate::i18n::tr_static("No matching Blade section or stack found."),
        );
        true
    }
}
