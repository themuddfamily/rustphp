//! Structural Search & Replace dialog (Edit → Find → Search Structurally).

use super::*;
use rustpy_search::structural::{self, PatternOptions};

pub(super) struct StructuralState {
    pub pattern: String,
    pub replacement: String,
    pub replace_mode: bool,
    pub results: Vec<(PathBuf, usize, String, TextRange)>,
    pub selected: usize,
    pub error: Option<String>,
    pub files_searched: usize,
}

impl Default for StructuralState {
    fn default() -> Self {
        Self {
            pattern: "$obj$.$method$($args...$)".into(),
            replacement: String::new(),
            replace_mode: false,
            results: Vec::new(),
            selected: 0,
            error: None,
            files_searched: 0,
        }
    }
}

impl IdeApp {
    /// Text of a project file, preferring the open editor's content.
    fn file_text(&self, path: &Path) -> Result<String, String> {
        if let Some(t) = self
            .tabs
            .iter()
            .find(|t| t.state.path.as_deref() == Some(path))
        {
            return Ok(t.state.doc.text());
        }
        let snapshot = rustpy_core::vfs::Vfs::new()
            .read(path, rustpy_core::vfs::ReadLimits::default())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        rustpy_text::Encoding::decode_python_source(&snapshot.bytes)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub(super) fn structural_search_now(&self, st: &mut StructuralState) {
        self.structural_search(st);
    }

    fn structural_search(&self, st: &mut StructuralState) {
        st.results.clear();
        st.error = None;
        st.selected = 0;
        let pattern = match structural::compile(&st.pattern, &PatternOptions::default()) {
            Ok(p) => p,
            Err(e) => {
                st.error = Some(e);
                return;
            }
        };
        let files: Vec<PathBuf> = self
            .project_files()
            .into_iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py"))
            .collect();
        st.files_searched = files.len();
        for path in files {
            let text = match self.file_text(&path) {
                Ok(text) => text,
                Err(error) => {
                    st.error = Some(error);
                    continue;
                }
            };
            for m in structural::search_text(&pattern, &text) {
                let start = usize::from(m.range.start()).min(text.len());
                let line = text[..start].matches('\n').count();
                let line_text = text.lines().nth(line).unwrap_or("").trim().to_string();
                st.results.push((path.clone(), line, line_text, m.range));
                if st.results.len() >= 2000 {
                    return;
                }
            }
        }
    }

    fn structural_replace_all(&mut self, st: &mut StructuralState) -> usize {
        let Ok(pattern) = structural::compile(&st.pattern, &PatternOptions::default()) else {
            return 0;
        };
        st.error = None;
        let files: Vec<PathBuf> = st
            .results
            .iter()
            .map(|(p, _, _, _)| p.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut n = 0;
        for path in files {
            if let Some(i) = self
                .tabs
                .iter()
                .position(|t| t.state.path.as_deref() == Some(path.as_path()))
            {
                let text = self.tabs[i].state.doc.text();
                let edits = structural::replace_text(&pattern, &st.replacement, &text);
                if edits.is_empty() {
                    continue;
                }
                n += edits.len();
                self.snapshot(i, "Before structural replace");
                self.tabs[i]
                    .state
                    .apply_text_edits(edits, "Structural replace");
            } else {
                match replace_closed_structural(&path, &st.pattern, &st.replacement) {
                    Ok(count) => n += count,
                    Err(error) => st.error = Some(error),
                }
            }
        }
        n
    }

    pub(super) fn structural_dialog(&mut self, ctx: &egui::Context, mut st: Box<StructuralState>) {
        let theme = self.theme.clone();
        let mono = egui::FontId::new(
            self.settings.editor.font_size.max(10.0),
            crate::theme::mono_family(false, false),
        );
        let mut open = true;
        let mut esc = false;
        let mut do_search = false;
        let mut do_replace = false;
        let mut navigate: Option<(PathBuf, TextRange)> = None;
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        egui::Window::new(if st.replace_mode { "Replace Structurally" } else { "Search Structurally" }).collapsible(false).resizable(true).default_size([900.0, 560.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Template:");
                egui::ComboBox::from_id_salt("ssr_templates").selected_text("Choose…").width(260.0).show_ui(ui, |ui| {
                    for (name, pat) in structural::builtin_templates() {
                        if ui.selectable_label(false, format!("{name}  —  {pat}")).clicked() {
                            st.pattern = pat.to_string();
                        }
                    }
                });
                ui.checkbox(&mut st.replace_mode, "Replace");
                ui.label(egui::RichText::new("Placeholders: $x$ matches one node, $xs...$ matches a list; repeated names must match the same text.").color(theme.text_dim).small());
            });
            ui.label("Search template:");
            ui.add(egui::TextEdit::multiline(&mut st.pattern).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY));
            if st.replace_mode {
                ui.label("Replacement template:");
                ui.add(egui::TextEdit::multiline(&mut st.replacement).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY));
            }
            ui.horizontal(|ui| {
                if ui.button("Find").clicked() {
                    do_search = true;
                }
                if st.replace_mode && ui.add_enabled(!st.results.is_empty(), egui::Button::new("Replace All")).clicked() {
                    do_replace = true;
                }
                if let Some(e) = &st.error {
                    ui.colored_label(theme.error, e);
                } else if st.files_searched > 0 {
                    ui.label(egui::RichText::new(format!("{} match(es) in {} file(s) searched", st.results.len(), st.files_searched)).color(theme.text_dim));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("ssr_results").auto_shrink([false, false]).show(ui, |ui| {
                let mut last_path: Option<&PathBuf> = None;
                for (i, (path, line, text, range)) in st.results.iter().enumerate() {
                    if last_path != Some(path) {
                        ui.label(egui::RichText::new(path.strip_prefix(&root).unwrap_or(path).display().to_string()).color(theme.accent));
                        last_path = Some(path);
                    }
                    let resp = ui.selectable_label(st.selected == i, egui::RichText::new(format!("{:>5}  {text}", line + 1)).font(mono.clone()));
                    if resp.clicked() {
                        st.selected = i;
                    }
                    if resp.double_clicked() {
                        navigate = Some((path.clone(), *range));
                    }
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                esc = true;
            }
        });
        if do_search {
            self.structural_search(&mut st);
        }
        if do_replace {
            let n = self.structural_replace_all(&mut st);
            let error = st.error.take();
            self.set_status(match &error {
                Some(error) => format!("Replaced {n} occurrence(s); {error}"),
                None => format!("Replaced {n} occurrence(s)"),
            });
            if let Some(p) = &mut self.project {
                p.tree.invalidate_all();
            }
            self.reload_changed_files();
            self.structural_search(&mut st);
            if error.is_some() {
                st.error = error;
            }
        }
        if let Some((path, range)) = navigate {
            self.navigate_to(&path, range);
            self.focus_editor = true;
            return;
        }
        if open && !esc {
            self.dialog = Dialog::Structural(st);
        } else {
            self.focus_editor = true;
        }
    }
}

fn replace_closed_structural(
    path: &Path,
    pattern: &str,
    replacement: &str,
) -> Result<usize, String> {
    let pattern = structural::compile(pattern, &PatternOptions::default())?;
    super::refactor_ui::transform_closed_file(path, true, |text| {
        // Real Python source must satisfy the same policy as open/index/semantic readers.
        let edits = structural::replace_text(&pattern, replacement, text);
        let count = edits.len();
        Ok((structural::apply_edits(text, &edits), count))
    })
}

#[cfg(test)]
mod encoding_tests {
    use super::*;
    #[test]
    fn closed_structural_replace_preserves_format_and_counts_only_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.py");
        for encoding in [
            rustpy_text::Encoding::Latin1,
            rustpy_text::Encoding::Utf8Bom,
        ] {
            let text = if encoding == rustpy_text::Encoding::Latin1 {
                "# coding: latin-1\r\ns = 'Âª'\r\nx = 1\r\n"
            } else {
                "s = 'é'\r\nx = 1\r\n"
            };
            std::fs::write(&path, encoding.encode(text).unwrap()).unwrap();
            assert_eq!(
                replace_closed_structural(&path, "x = 1", "x = 2").unwrap(),
                1
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                encoding.encode(&text.replace("x = 1", "x = 2")).unwrap()
            );
            if encoding == rustpy_text::Encoding::Latin1 {
                let before = std::fs::read(&path).unwrap();
                assert!(replace_closed_structural(&path, "x = 2", "x = '😀'").is_err());
                assert_eq!(std::fs::read(&path).unwrap(), before);
            }
        }
    }
    #[test]
    fn structural_replace_all_reports_failed_closed_writes_without_counting_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.py");
        let original = b"# coding: latin-1\r\nx = 1\r\n";
        std::fs::write(&path, original).unwrap();
        let mut app = IdeApp::new(Settings::default(), None);
        let mut state = StructuralState {
            pattern: "x = 1".into(),
            replacement: "x = '😀'".into(),
            ..Default::default()
        };
        state.results.push((
            path.clone(),
            1,
            "x = 1".into(),
            TextRange::empty(TextSize::new(0)),
        ));
        assert_eq!(app.structural_replace_all(&mut state), 0);
        assert!(state
            .error
            .as_deref()
            .unwrap()
            .contains("cannot be encoded as Latin-1"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        state.replacement = "x = 2".into();
        assert_eq!(app.structural_replace_all(&mut state), 1);
        assert!(state.error.is_none());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"# coding: latin-1\r\nx = 2\r\n"
        );
    }
}
