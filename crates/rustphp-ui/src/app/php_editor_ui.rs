//! PHP editor intelligence on the native engine (roadmap "PHP inlay hints",
//! "PHP exit-point / exception highlighting", "Complete Current Statement for
//! PHP", "PHP Copy Reference", "PHP smart paste", "PHP postfix templates",
//! "PHP Generate menu", PHP hover documentation): the editor glue around
//! `rustphp_semantic::php::{editing, hints, postfix, generate}`.

use super::*;
use crate::a11y::DialogWindow;
use rustphp_semantic::php::generate::{self, Candidate, ClassFacts, GenerateOptions};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{editing, hints, postfix};
use rustphp_settings::editor_pages::ImportOnPaste;

/// What the PHP Generate dialog generates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GenerateMode {
    Constructor,
    Getters,
    Setters,
    GettersSetters,
    Implement,
    Override,
    ToString,
}

impl GenerateMode {
    fn title(self) -> &'static str {
        match self {
            GenerateMode::Constructor => "Generate Constructor",
            GenerateMode::Getters => "Generate Getters",
            GenerateMode::Setters => "Generate Setters",
            GenerateMode::GettersSetters => "Generate Getters and Setters",
            GenerateMode::Implement => "Implement Methods",
            GenerateMode::Override => "Override Methods",
            GenerateMode::ToString => "Generate __toString()",
        }
    }
    fn methods(self) -> bool {
        matches!(self, GenerateMode::Implement | GenerateMode::Override)
    }
}

/// "Add imports for pasted code?": the names a paste left unresolved, each
/// with a checkbox (Settings › Editor › General › Auto Import › PHP › Insert
/// imports on paste = Ask).
pub(super) struct PasteImportsDialog {
    document: rustphp_text::DocumentId,
    /// Document version right after the paste: qualifying offsets inside the
    /// pasted text are only valid while it is unchanged.
    version: u64,
    /// Where the pasted text starts.
    start: TextSize,
    pub(super) rows: Vec<(hints::PasteImport, bool)>,
}

pub(super) struct GenerateDialog {
    document: rustphp_text::DocumentId,
    version: u64,
    pub(super) mode: GenerateMode,
    facts: ClassFacts,
    pub(super) fields: Vec<(String, bool)>,
    pub(super) methods: Vec<(Candidate, bool)>,
    pub(super) options: GenerateOptions,
    prefixes: String,
    parent_params: Option<Vec<rustphp_semantic::php::model::ParamInfo>>,
    /// The project language level is PHP 8.3+, so `#[\Override]` exists.
    pub(super) override_supported: bool,
}

#[derive(PartialEq, Eq)]
struct PhpDocProviderKey {
    document: rustphp_text::DocumentId,
    generation: u64,
    native: bool,
    trusted: bool,
    native_types: bool,
    throws: bool,
    depth: u32,
    unchecked: Vec<String>,
}

/// Background inlay hints: the `(document, version, index generation)` they
/// are computed for and where they arrive.
type HintsJob = (
    (rustphp_text::DocumentId, u64, u64),
    rustphp_core::TaskHandle<Vec<rustphp_semantic::features::InlayHint>>,
);

#[derive(Default)]
pub(super) struct PhpEditorUi {
    /// Text input has arrived but the editor has not applied it yet.
    pub(super) edit_pending: bool,
    /// `(document, version)` the inlay hints were computed for.
    hints_for: Option<(rustphp_text::DocumentId, u64, u64)>,
    /// Inlay hints being computed off the UI thread for that key.
    hints_job: Option<HintsJob>,
    /// Caret the exit-point highlights were computed for, and whether they are shown.
    exit_for: Option<(rustphp_text::DocumentId, u64, TextSize)>,
    exit_shown: bool,
    /// The last text copied from a PHP editor and the names in effect there.
    copied: Option<(String, NameContext)>,
    /// The last reference copied with Copy Reference.
    copied_reference: Option<String>,
    /// Imports offered for a paste (Insert imports on paste = Ask).
    pub(super) paste_imports: Option<PasteImportsDialog>,
    pub(super) generate: Option<GenerateDialog>,
    /// Inputs captured by the PHPDoc provider.
    doc_provider_for: Option<PhpDocProviderKey>,
    /// Incremental overlays for reader-mode inherited docs.
    reader_generation: Option<u64>,
    reader_overlays: std::collections::HashMap<PathBuf, (rustphp_text::DocumentId, u64)>,
    reader_revision: u64,
}

impl PhpEditorUi {
    pub(super) fn note_input(&mut self, events: &[egui::Event]) {
        self.edit_pending = events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut
            )
        });
    }

    /// Inlay hints are being computed off the UI thread.
    #[cfg(test)]
    pub(super) fn hints_busy(&self) -> bool {
        self.hints_job.is_some()
    }
}

fn indent_unit(options: &EditOptions) -> String {
    if options.use_tabs {
        "\t".into()
    } else {
        " ".repeat(options.indent_size.max(1))
    }
}

impl IdeApp {
    pub(super) fn php_tab(&self, i: usize) -> bool {
        self.tabs
            .get(i)
            .is_some_and(|t| t.state.language == Language::Php && !t.state.is_large_file())
    }

    /// Supplies the indexed project hierarchy to reader mode without rebuilding
    /// it per frame; only editors whose text changed update their overlays.
    fn php_reader_provider(&mut self, i: usize, now: f64) {
        // While typing, edited files' overlays wait for the reparse delay
        // like the other background analyses (each is a parse and model of
        // the whole file); reader mode shows the text as of the last pause.
        let typing = now - self.last_edit_time
            <= self.settings.editor.preferences.reparse_delay_ms.min(5000) as f64 / 1000.0;
        if typing && self.php_editor.reader_generation.is_some() {
            return;
        }
        let db = self.php_index_db();
        let generation = db
            .as_ref()
            .map(|_| self.php_index.generation() * 2 + u64::from(!self.project_safe_mode()));
        if self.php_editor.reader_generation != generation {
            self.php_editor.reader_generation = generation;
            self.php_editor.reader_overlays.clear();
            self.php_editor.reader_revision = self.php_editor.reader_revision.wrapping_add(1);
        }
        let mut overlays = std::collections::HashMap::new();
        if let Some(db) = &db {
            for tab in &self.tabs {
                if tab.state.language != Language::Php || !tab.has_unsaved_changes() {
                    continue;
                }
                let Some(path) = &tab.state.path else {
                    continue;
                };
                let stamp = (tab.state.doc.identity(), tab.state.doc.version());
                if self.php_editor.reader_overlays.get(path) != Some(&stamp) {
                    db.set_overlay(path.clone(), &tab.state.doc.text());
                }
                overlays.insert(path.clone(), stamp);
            }
            for path in self.php_editor.reader_overlays.keys() {
                if !overlays.contains_key(path) {
                    db.remove_overlay(path);
                }
            }
        }
        if self.php_editor.reader_overlays != overlays {
            self.php_editor.reader_overlays = overlays;
            self.php_editor.reader_revision = self.php_editor.reader_revision.wrapping_add(1);
        }
        let project = db
            .zip(generation)
            .map(|(db, generation)| (generation, self.php_editor.reader_revision, db));
        crate::editor::doc_render::set_project_php_db(&mut self.tabs[i].state, project);
    }

    /// Background-analysis tick for the active PHP editor: inlay hints,
    /// exit-point highlights and the imports of the last paste.
    pub(super) fn php_editor_tick(&mut self, i: usize, now: f64) {
        if !self.php_tab(i) {
            return;
        }
        self.php_plugin_inspections(i);
        crate::performance_trace::phase("php_plugin_inspections");
        if let Some((start, text)) = self.tabs[i].state.last_paste.take() {
            self.php_after_paste(i, start, &text);
        }
        self.php_reader_provider(i, now);
        crate::performance_trace::phase("php_reader");
        let native = self.settings.php_language_server.native_code_insight();
        let identity = self.tabs[i].state.doc.identity();
        let version = self.tabs[i].state.doc.version();
        let doc_options = &self.settings.editor.preferences.php_doc;
        let provider_key = Some(PhpDocProviderKey {
            document: identity,
            generation: self.php_index.generation(),
            native,
            trusted: !self.project_safe_mode(),
            native_types: doc_options.native_types,
            throws: doc_options.throws,
            depth: self.settings.inspections.php_doc_throws_depth,
            unchecked: self.settings.inspections.php_unchecked_exceptions.clone(),
        });
        if self.php_editor.doc_provider_for != provider_key {
            self.php_editor.doc_provider_for = provider_key;
            self.php_doc_provider(i);
        }
        // Inlay hints, after the reparse delay.
        let options = hints::HintOptions {
            parameters: self.settings.editor.inlay_parameter_hints,
            types: self.settings.editor.inlay_type_hints,
        };
        let key = (identity, version, self.php_index.generation());
        // A finished background computation: kept only for the current text.
        if let Some((for_key, result)) = &mut self.php_editor.hints_job {
            match result.try_result() {
                Some(Ok(found)) => {
                    if *for_key == key {
                        self.tabs[i].state.inlay_hints = found;
                    }
                    self.php_editor.hints_job = None;
                }
                Some(Err(_)) => self.php_editor.hints_job = None,
                None => {}
            }
        }
        if native
            && !self.php_editor.edit_pending
            && self.php_editor.hints_for != Some(key)
            && self.php_editor.hints_job.is_none()
            // A completion being computed has the CPU first.
            && !self.php_native.completion_busy()
            && now - self.last_edit_time
                > self.settings.editor.preferences.reparse_delay_ms.min(5000) as f64 / 1000.0
        {
            self.php_editor.hints_for = Some(key);
            if options.parameters || options.types {
                let path = self.tabs[i]
                    .state
                    .path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("untitled.php"));
                let db = self.php_db();
                db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
                if cfg!(test) && !self.php_native.async_in_tests {
                    self.tabs[i].state.inlay_hints = hints::inlay_hints(&db, &path, options);
                } else {
                    // Off the UI thread: a long script's analysis never
                    // delays typing; a stale result is dropped above. The
                    // task's end repaints the UI to show the hints.
                    let handle = rustphp_core::TaskManager::global()
                        .task("PHP inlay hints")
                        .hidden()
                        .spawn(move |_| Ok(hints::inlay_hints(&db, &path, options)));
                    self.php_editor.hints_job = Some((key, handle));
                }
            } else {
                self.tabs[i].state.inlay_hints = Vec::new();
            }
        }
        crate::performance_trace::phase("php_hints");
        // Exit points / thrown exceptions at the caret.
        let caret = self.tabs[i].state.primary().head();
        let key = (identity, version, caret);
        if self.settings.editor.highlight_usages_on_caret_move
            && self.php_editor.exit_for != Some(key)
            && now - self.last_edit_time > 0.2
        {
            self.php_editor.exit_for = Some(key);
            let db = native.then(|| self.php_db());
            let text = self.tabs[i].state.doc.text();
            let path = self.tabs[i].state.path.clone();
            if let (Some(db), Some(path)) = (db.as_deref(), path.as_ref()) {
                db.set_overlay(path.clone(), &text);
            }
            // Exit points win; otherwise the usages of the symbol under the
            // caret in this file (read / write), like the Python editor.
            let found =
                editing::exit_point_highlights_in(&text, caret, db.as_deref(), path.as_deref())
                    .map(|ranges| ranges.into_iter().map(|r| (r, false)).collect::<Vec<_>>())
                    .or_else(|| {
                        let (db, path) = (db.as_deref()?, path.as_deref()?);
                        if self.tabs[i].state.has_selection()
                            || self.tabs[i].state.is_large_file()
                            || text.len() >= analysis_jobs::BACKGROUND_SYNC_BYTES
                        {
                            return None;
                        }
                        let found = php_usages_in_file(db, path, &text, caret);
                        (!found.is_empty()).then_some(found)
                    });
            match found {
                Some(ranges) => {
                    self.tabs[i].state.usage_highlights = ranges;
                    self.php_editor.exit_shown = true;
                }
                None if self.php_editor.exit_shown => {
                    self.tabs[i].state.usage_highlights.clear();
                    self.php_editor.exit_shown = false;
                }
                None => {}
            }
        }
        crate::performance_trace::phase("php_exit_points");
    }

    /// Ctrl+Shift+F7 in a PHP editor: sticky highlights of the usages of the
    /// symbol at the caret in this file. False when `i` is not a PHP editor.
    pub(super) fn php_highlight_usages_sticky(&mut self, i: usize) -> bool {
        if !self.php_tab(i) {
            return false;
        }
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        let caret = self.tabs[i].state.primary().head();
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        let usages = php_usages_in_file(&db, &path, &text, caret);
        if usages.is_empty() {
            self.set_status("No usages found at the caret");
            self.clear_sticky_highlights();
        } else {
            self.set_status(format!(
                "{} usages highlighted (Esc to clear)",
                usages.len()
            ));
            self.set_sticky_highlights(i, usages.into_iter().map(|(r, _)| r).collect());
        }
        true
    }

    /// Ctrl+Shift+Enter in a PHP editor.
    pub(super) fn php_complete_statement(&mut self, i: usize) -> bool {
        if !self.php_tab(i) {
            return false;
        }
        let unit = indent_unit(&self.edit_options_for(i));
        let state = &mut self.tabs[i].state;
        let text = state.doc.text();
        let caret = state.primary().head();
        if let Some((edits, caret)) = editing::complete_statement(&text, caret, &unit) {
            let edits = edits
                .into_iter()
                .map(|(r, t)| rustphp_text::Edit::replace(r, t))
                .collect();
            if state.apply(
                edits,
                vec![crate::editor::Caret::at(caret)],
                rustphp_text::EditGroup::Separate,
                Some("Complete statement"),
            ) {
                state.last_op = crate::editor::state::LastOp::Other;
                self.completion.visible = false;
            }
        }
        true
    }

    /// Postfix completion in a PHP editor (`expr.key`).
    pub(super) fn php_apply_postfix(&mut self, i: usize, key: &str, dot: usize) -> bool {
        if !self.php_tab(i) {
            return false;
        }
        let unit = indent_unit(&self.edit_options_for(i));
        let tab = &mut self.tabs[i];
        let text = tab.state.doc.text();
        let line = tab.state.doc.line_of(TextSize::new(dot as u32));
        let indent: String = tab
            .state
            .doc
            .line_text(line)
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if let Some(e) = postfix::apply(&text, dot, key, &indent, &unit) {
            let caret = e.range.start() + TextSize::new(e.caret as u32);
            tab.state.apply(
                vec![rustphp_text::Edit::replace(e.range, e.text)],
                vec![crate::editor::Caret::at(caret)],
                rustphp_text::EditGroup::Separate,
                Some("Postfix completion"),
            );
            tab.state.last_op = crate::editor::state::LastOp::Other;
        }
        true
    }

    /// Postfix template items for `expr.|` in PHP code.
    pub(super) fn php_postfix_items(
        &mut self,
        text: &str,
        prefix_start: usize,
    ) -> Vec<CompletionItem> {
        let prefs = &self.settings.editor.preferences;
        let receiver = prefix_start
            .checked_sub(1)
            .and_then(|dot| rustphp_templates::postfix::php_expression_before_dot(text, dot))
            .is_some_and(|(start, dot)| postfix::expression_before_dot(text, dot) == Some(start));
        if !prefs.postfix_enabled || !receiver {
            return Vec::new();
        }
        let prefix = &text[prefix_start..];
        let prefix: String = prefix
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let disabled = prefs.postfix_disabled.clone();
        let db = self.php_db();
        postfix::TEMPLATES
            .iter()
            .filter(|t| t.key.starts_with(&prefix) && !disabled.iter().any(|d| d == t.key))
            // `dd`/`dump` where the project has them (Laravel, Symfony VarDumper).
            .filter(|t| !matches!(t.key, "dd" | "dump") || db.function(t.key).is_some())
            .map(|t| CompletionItem {
                label: t.key.into(),
                kind: CompletionKind::Postfix,
                detail: t.description.into(),
                insert: t.key.into(),
                caret_offset: None,
                priority: 3,
            })
            .collect()
    }

    // ----- Copy Reference and paste -------------------------------------------------------

    /// Copy Reference in a PHP editor: the FQN of the symbol at the caret.
    pub(super) fn php_copy_reference(&mut self, i: usize) -> bool {
        if !self.php_tab(i) {
            return false;
        }
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        let caret = self.tabs[i].state.primary().head();
        match hints::copy_reference(&db, &path, caret) {
            Some(reference) => {
                self.set_status(format!("Copied: {reference}"));
                self.php_editor.copied_reference = Some(reference.clone());
                self.pending_copy = Some(reference);
                true
            }
            None => false,
        }
    }

    /// Remembers the names in effect where PHP code was copied.
    pub(super) fn php_remember_copy(&mut self, i: usize, text: &str) {
        if !self.php_tab(i) || text.is_empty() {
            return;
        }
        let source = self.tabs[i].state.doc.text();
        let at = self.tabs[i].state.primary().range().start();
        let root = rustphp_syntax::php::parse(&source).syntax_node();
        self.php_editor.copied = Some((text.to_string(), NameContext::at(&root, at)));
    }

    /// After a paste into PHP code: a copied reference becomes its short
    /// name plus a `use`; classes of pasted code get their imports
    /// (Settings › Editor › General › Auto Import › PHP › Insert imports on paste).
    fn php_after_paste(&mut self, i: usize, start: TextSize, pasted: &str) {
        let text = self.tabs[i].state.doc.text();
        let s = usize::from(start);
        if s + pasted.len() > text.len() || &text[s..s + pasted.len()] != pasted {
            return;
        }
        if crate::editor::php_editing::in_html(&text, s)
            || pasted.trim_start().starts_with("<?php")
            || pasted.trim_start().starts_with("<?=")
        {
            // A new PHP island has its own scope; importing into another
            // island here could move an import into executable markup.
            return;
        }
        let db = self.php_db();
        if self.php_editor.copied_reference.as_deref() == Some(pasted.trim()) {
            if let Some((insert, kind, fqn)) = hints::reference_paste(&db, pasted) {
                let range = TextRange::new(start, start + TextSize::of(pasted));
                let mut edits = vec![(range, insert.clone())];
                if let Some(edit) =
                    rustphp_semantic::php::completion::use_edit(&text, s, &kind, &fqn)
                {
                    edits.push(edit);
                }
                self.tabs[i]
                    .state
                    .apply_text_edits(edits, "Paste reference");
                return;
            }
        }
        let auto_import = &self.settings.editor.preferences.php_auto_import;
        let mode = auto_import.on_paste;
        if mode == ImportOnPaste::Never || !pasted.contains(|c: char| c.is_alphabetic()) {
            return;
        }
        let options = hints::PasteImportOptions {
            fqn_global_functions: auto_import.prefer_fqn_global_functions,
            excluded: auto_import.excluded.clone(),
        };
        let source = self
            .php_editor
            .copied
            .as_ref()
            .filter(|(copied, _)| copied == pasted)
            .map(|(_, ctx)| ctx.clone());
        let imports = hints::paste_imports(&db, source.as_ref(), pasted, &text, s, &options);
        if imports.is_empty() {
            return;
        }
        let version = self.tabs[i].state.doc.version();
        match mode {
            ImportOnPaste::Always => self.php_apply_paste_imports(i, start, version, &imports),
            _ => {
                self.php_editor.paste_imports = Some(PasteImportsDialog {
                    document: self.tabs[i].state.doc.identity(),
                    version,
                    start,
                    rows: imports.into_iter().map(|import| (import, true)).collect(),
                });
            }
        }
    }

    /// The Ask dialog's answer: the checked rows.
    pub(super) fn php_paste_imports_accept(&mut self) {
        let Some(dialog) = self.php_editor.paste_imports.take() else {
            return;
        };
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.state.doc.identity() == dialog.document)
        else {
            return;
        };
        let chosen: Vec<hints::PasteImport> = dialog
            .rows
            .into_iter()
            .filter_map(|(import, on)| on.then_some(import))
            .collect();
        self.php_apply_paste_imports(i, dialog.start, dialog.version, &chosen);
        self.focus_editor = true;
    }

    /// Qualifies global names inside the pasted text (`\strlen`) and adds
    /// the `use` statements, one at a time so each lands sorted into the
    /// current import block.
    fn php_apply_paste_imports(
        &mut self,
        i: usize,
        start: TextSize,
        version: u64,
        imports: &[hints::PasteImport],
    ) {
        let mut qualified = Vec::new();
        if self.tabs[i].state.doc.version() == version {
            let mut edits: Vec<(TextRange, String)> = Vec::new();
            for import in imports {
                for offset in &import.qualify {
                    let at = start + TextSize::new(*offset as u32);
                    edits.push((TextRange::empty(at), "\\".into()));
                }
                if !import.qualify.is_empty() {
                    qualified.push(format!("\\{}", import.fqn));
                }
            }
            if !edits.is_empty()
                && !self.tabs[i]
                    .state
                    .apply_text_edits(edits, "Qualify pasted names")
            {
                qualified.clear();
            }
        }
        let mut added = Vec::new();
        for import in imports.iter().filter(|import| import.qualify.is_empty()) {
            let text = self.tabs[i].state.doc.text();
            let caret = usize::from(self.tabs[i].state.primary().head());
            if let Some(edit) = rustphp_semantic::php::completion::use_edit(
                &text,
                caret,
                import.use_kind(),
                &import.fqn,
            ) {
                if self.tabs[i]
                    .state
                    .apply_text_edits(vec![edit], "Add import")
                {
                    added.push(format!("{} {}", import.use_kind(), import.fqn));
                }
            }
        }
        let mut parts = Vec::new();
        if !added.is_empty() {
            parts.push(format!("Added {}", added.join(", ")));
        }
        if !qualified.is_empty() {
            parts.push(format!("Qualified {}", qualified.join(", ")));
        }
        if !parts.is_empty() {
            self.set_status(parts.join("; "));
        }
    }

    /// The "Add imports for pasted code?" dialog.
    pub(super) fn php_paste_imports_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.php_editor.paste_imports.as_mut() else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let mut open = true;
        egui::Window::new(crate::i18n::tr_static("Add imports for pasted code?"))
            .id(egui::Id::new("php_paste_imports"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(420.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show_modal(ctx, |ui| {
                ui.label(crate::i18n::tr_static(
                    "The pasted code references names this file does not import yet.",
                ));
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (import, on) in &mut dialog.rows {
                            ui.checkbox(on, import.label());
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr_static("OK")).clicked() {
                        ok = true;
                    }
                    if ui.button(crate::i18n::tr_static("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        } else if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            ok = true;
        }
        if ok {
            self.php_paste_imports_accept();
        } else if cancel || !open {
            self.php_editor.paste_imports = None;
            self.focus_editor = true;
        }
    }

    // ----- hover documentation ----------------------------------------------------------------

    /// Hover documentation in a PHP editor: the identifier at `offset` and
    /// its documentation from the native engine.
    pub(super) fn php_hover_target(&self, i: usize, offset: TextSize) -> Option<TextSize> {
        if self.tabs[i].state.language == Language::Blade {
            let text = self.tabs[i].state.doc.text();
            let projection = rustphp_syntax::blade::php::project_with(
                &text,
                self.tabs[i].state.blade_directives(),
                None,
            )?;
            let at = projection.host_to_php(offset)?;
            let (tokens, _) = rustphp_syntax::php::tokenize(&projection.text);
            let token = tokens.iter().find(|token| token.range.contains(at))?;
            use rustphp_syntax::php::PhpTokenKind as K;
            if !matches!(
                token.kind,
                K::String | K::Variable | K::NameQualified | K::NameFullyQualified
            ) {
                return None;
            }
            return projection
                .host_range(token.range)
                .map(|range| range.start());
        }
        if !self.php_tab(i) || !self.settings.php_language_server.native_code_insight() {
            return None;
        }
        let text = self.tabs[i].state.doc.text();
        let (tokens, _) = rustphp_syntax::php::tokenize(&text);
        use rustphp_syntax::php::PhpTokenKind as K;
        tokens
            .iter()
            .find(|t| t.range.start() <= offset && offset < t.range.end())
            .filter(|t| {
                matches!(
                    t.kind,
                    K::String | K::Variable | K::NameQualified | K::NameFullyQualified
                )
            })
            .map(|t| t.range.start())
    }

    pub(super) fn php_hover_documentation(&mut self, i: usize, offset: TextSize) {
        if self.tabs[i].state.language == Language::Blade {
            self.blade_php_documentation(i, offset);
            return;
        }
        let path = self.tabs[i]
            .state
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.php"));
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        if let Some(doc) = rustphp_semantic::php::docs::documentation(&db, &path, offset) {
            let origin = if doc.origin.is_empty() {
                "PHP".to_string()
            } else {
                doc.origin
            };
            self.show_language_server_documentation(i, offset, &doc.contents, origin);
        }
    }

    // ----- Generate ---------------------------------------------------------------------------

    pub(super) fn php_generate_items(&self) -> Vec<(String, String)> {
        [
            ("Constructor", "pick properties"),
            ("Getters", "pick properties"),
            ("Setters", "pick properties"),
            ("Getters and Setters", "pick properties"),
            ("Implement Methods…", "Ctrl+I"),
            ("Override Methods…", "parent:: call, #[\\Override]"),
            ("PHPDoc Comment", "generate or update at the caret"),
            ("PHPDoc Blocks", "selection, class or file"),
            ("__toString()", "pick properties"),
            ("Test…", "create a PHPUnit / Pest test"),
            ("Copyright", "update the header"),
        ]
        .into_iter()
        .map(|(k, l)| (k.to_string(), l.to_string()))
        .collect()
    }

    /// Runs a PHP Generate item (keys of [`Self::php_generate_items`]).
    pub(super) fn php_generate(&mut self, key: &str) -> bool {
        let Some(i) = self.active.filter(|i| self.php_tab(*i)) else {
            return false;
        };
        if self.tabs[i].state.doc.is_read_only() {
            self.set_status("Cannot generate in a read-only document");
            return true;
        }
        let mode = match key {
            "Constructor" => GenerateMode::Constructor,
            "Getters" => GenerateMode::Getters,
            "Setters" => GenerateMode::Setters,
            "Getters and Setters" => GenerateMode::GettersSetters,
            "Implement Methods…" => GenerateMode::Implement,
            "Override Methods…" => GenerateMode::Override,
            "__toString()" => GenerateMode::ToString,
            "Copyright" => {
                self.update_copyright();
                return true;
            }
            "Test…" => {
                match self.tabs[i].state.path.clone() {
                    Some(path) => self.open_php_create_test(path),
                    None => self.set_status("Save the file before creating its test"),
                }
                return true;
            }
            "PHPDoc Comment" => {
                self.php_generate_phpdoc(i);
                return true;
            }
            "PHPDoc Blocks" => {
                self.php_generate_phpdoc_blocks(i);
                return true;
            }
            _ => return false,
        };
        self.open_php_generate(i, mode);
        true
    }

    pub(super) fn open_php_generate(&mut self, i: usize, mode: GenerateMode) {
        let unit = indent_unit(&self.edit_options_for(i));
        let state = &self.tabs[i].state;
        let text = state.doc.text();
        let (document, version) = (state.doc.identity(), state.doc.version());
        let tab_path = state.path.clone();
        let Some(facts) = generate::class_at(&text, state.primary().head(), &unit) else {
            self.set_status("Place the caret inside a class");
            return;
        };
        let prefs = self.settings.editor.preferences.php_generate.clone();
        let override_supported = self.php_generate_override_supported();
        let mut options = GenerateOptions {
            fluent: prefs.fluent_setters,
            override_attribute: prefs.override_attribute && override_supported,
            prefixes: prefs.field_prefixes.clone(),
            ..Default::default()
        };
        let mut methods = Vec::new();
        let mut parent_params = None;
        if mode.methods() || mode == GenerateMode::Constructor {
            let path = tab_path.unwrap_or_else(|| PathBuf::from("untitled.php"));
            let db = self.php_db();
            db.set_overlay(path, &text);
            if mode.methods() {
                methods = generate::candidates(&db, &facts, mode == GenerateMode::Implement)
                    .into_iter()
                    .map(|c| {
                        let on = mode == GenerateMode::Implement;
                        (c, on)
                    })
                    .collect();
                if methods.is_empty() {
                    self.set_status(if mode == GenerateMode::Implement {
                        "No methods to implement"
                    } else {
                        "No methods to override"
                    });
                    return;
                }
            } else if let Some(parent) = &facts.parent {
                parent_params = db
                    .class(parent)
                    .and_then(|c| {
                        db.member(
                            &c.self_type(),
                            rustphp_semantic::php::MemberKind::Method,
                            "__construct",
                        )
                    })
                    .and_then(|m| m.method)
                    .map(|m| m.params);
                options.parent_call = parent_params.is_some();
            }
        }
        let fields: Vec<(String, bool)> = facts
            .fields
            .iter()
            .filter(|f| match mode {
                GenerateMode::Constructor | GenerateMode::ToString => !f.is_static,
                GenerateMode::Setters => !f.readonly,
                _ => true,
            })
            .map(|f| (f.name.clone(), true))
            .collect();
        if !mode.methods() && fields.is_empty() && mode != GenerateMode::Constructor {
            self.set_status("The class has no properties to use");
            return;
        }
        self.php_editor.generate = Some(GenerateDialog {
            document,
            version,
            mode,
            facts,
            fields,
            methods,
            options,
            prefixes: prefs.field_prefixes.join(", "),
            parent_params,
            override_supported,
        });
        self.choice = None;
        self.completion.visible = false;
    }

    /// `#[\Override]` exists from PHP 8.3: gate the option on the project's
    /// effective language level (no project: allowed).
    pub(super) fn php_generate_override_supported(&self) -> bool {
        self.project.as_ref().is_none_or(|project| {
            rustphp_project::php::project_settings::PhpProjectSettings::load(&project.root)
                .effective_level(&project.root)
                .version()
                >= (8, 3)
        })
    }

    /// Applies the dialog's choices.
    pub(super) fn apply_php_generate(&mut self) {
        let Some(dialog) = self.php_editor.generate.take() else {
            return;
        };
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.state.doc.identity() == dialog.document)
        else {
            return;
        };
        if self.tabs[i].state.doc.version() != dialog.version {
            self.set_status("The file changed; run Generate again");
            return;
        }
        let mut options = dialog.options.clone();
        options.override_attribute &= dialog.override_supported;
        options.prefixes = dialog
            .prefixes
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        // Remember the dialog's options.
        let prefs = &mut self.settings.editor.preferences.php_generate;
        prefs.field_prefixes = options.prefixes.clone();
        prefs.fluent_setters = options.fluent;
        if dialog.override_supported {
            prefs.override_attribute = options.override_attribute;
        }
        let fields: Vec<String> = dialog
            .fields
            .iter()
            .filter(|(_, on)| *on)
            .map(|(f, _)| f.clone())
            .collect();
        let facts = &dialog.facts;
        // The code templates (Settings › Editor › File and Code Templates ›
        // Code: "PHP Getter Method", "PHP Implemented Method Body", …).
        let template_set = {
            use rustphp_templates::file as ft;
            let ide = ft::load_store(&ft::ide_store_path(&Settings::config_dir()));
            let project = self
                .project
                .as_ref()
                .map(|p| ft::load_store(&ft::project_store_path(&p.root)));
            ft::TemplateSet::merged(&ide, project.as_ref())
        };
        let render = |name: &str, vars: &[(&str, String)]| {
            let template = template_set.include(name)?;
            let vars = vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            Some(template_set.render(template, &vars))
        };
        let php_version = self.php_options().level();
        let db = self.php_db();
        let result: Result<Vec<(TextRange, String)>, String> = (|| match dialog.mode {
            GenerateMode::Constructor => {
                generate::constructor_checked(&db, facts, &fields, &options, php_version, &render)
            }
            GenerateMode::Getters | GenerateMode::Setters | GenerateMode::GettersSetters => {
                let getters = dialog.mode != GenerateMode::Setters;
                let setters = dialog.mode != GenerateMode::Getters;
                Ok(vec![(
                    TextRange::empty(facts.end),
                    generate::accessors_checked(
                        facts,
                        &fields,
                        getters,
                        setters,
                        &options,
                        php_version,
                        &render,
                    )?,
                )])
            }
            GenerateMode::ToString => Ok(vec![(
                TextRange::empty(facts.end),
                generate::to_string_checked(facts, &fields, php_version),
            )]),
            GenerateMode::Implement | GenerateMode::Override => {
                let chosen: Vec<Candidate> = dialog
                    .methods
                    .iter()
                    .filter(|(_, selected)| *selected)
                    .map(|(candidate, _)| candidate.clone())
                    .collect();
                if chosen.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(vec![(
                    TextRange::empty(facts.end),
                    generate::method_stubs_checked(
                        &db,
                        facts,
                        &chosen,
                        &options,
                        php_version,
                        &render,
                    )?,
                )])
            }
        })();
        let edits = match result {
            Ok(edits) => edits,
            Err(error) => {
                self.set_status(error);
                return;
            }
        };
        if self.tabs[i]
            .state
            .apply_text_edits(edits, dialog.mode.title())
        {
            self.focus_editor = true;
        }
    }

    /// The PHP Generate dialog.
    pub(super) fn php_generate_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.php_editor.generate.as_mut() else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let mut open = true;
        egui::Window::new(crate::i18n::tr_static(dialog.mode.title()))
            .id(egui::Id::new("php_generate"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show_modal(ctx, |ui| {
                ui.label(crate::i18n::tr_fmt(
                    "Class {name}",
                    &[("name", &dialog.facts.name)],
                ));
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        if dialog.mode.methods() {
                            for (c, on) in &mut dialog.methods {
                                let label = format!(
                                    "{}() — {}{}",
                                    c.method.name,
                                    c.owner.rsplit('\\').next().unwrap_or(&c.owner),
                                    if c.abstract_() { " (abstract)" } else { "" }
                                );
                                ui.checkbox(on, label);
                            }
                        } else {
                            for (f, on) in &mut dialog.fields {
                                ui.checkbox(on, format!("${f}"));
                            }
                        }
                    });
                ui.separator();
                match dialog.mode {
                    GenerateMode::Constructor => {
                        ui.checkbox(
                            &mut dialog.options.promoted,
                            crate::i18n::tr_static("Promote properties to constructor parameters"),
                        );
                        ui.checkbox(
                            &mut dialog.options.phpdoc,
                            crate::i18n::tr_static("Add PHPDoc"),
                        );
                        if dialog.parent_params.is_some() {
                            ui.checkbox(
                                &mut dialog.options.parent_call,
                                crate::i18n::tr_static("Call parent::__construct()"),
                            );
                        }
                    }
                    GenerateMode::Setters | GenerateMode::GettersSetters => {
                        ui.checkbox(
                            &mut dialog.options.fluent,
                            crate::i18n::tr_static("Fluent setters (return $this)"),
                        );
                    }
                    GenerateMode::Override => {
                        ui.add_enabled(
                            dialog.override_supported,
                            egui::Checkbox::new(
                                &mut dialog.options.override_attribute,
                                crate::i18n::tr_static("Add #[\\Override] (PHP 8.3+)"),
                            ),
                        )
                        .on_disabled_hover_text(crate::i18n::tr_static(
                            "Requires PHP language level 8.3 or later",
                        ));
                        ui.checkbox(
                            &mut dialog.options.phpdoc,
                            crate::i18n::tr_static("Add PHPDoc"),
                        );
                    }
                    GenerateMode::Implement => {
                        ui.checkbox(
                            &mut dialog.options.phpdoc,
                            crate::i18n::tr_static("Add PHPDoc"),
                        );
                    }
                    _ => {}
                }
                if !dialog.mode.methods() && dialog.mode != GenerateMode::ToString {
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Field name prefixes"));
                        ui.text_edit_singleline(&mut dialog.prefixes).on_hover_text(
                            crate::i18n::tr_static(
                                "Stripped from accessor and parameter names, e.g. m_, _",
                            ),
                        );
                    });
                }
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr_static("OK")).clicked() {
                        ok = true;
                    }
                    if ui.button(crate::i18n::tr_static("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        } else if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            ok = true;
        }
        if ok {
            self.apply_php_generate();
        } else if cancel || !open {
            self.php_editor.generate = None;
        }
    }
}

/// The usages of the PHP symbol at `caret` in `path` only (declaration
/// included when it is in this file), each with whether it writes: the
/// declaration, an assignment target or an increment / decrement. Resolved
/// through the native model, so only references to the same declaration.
fn php_usages_in_file(
    db: &rustphp_semantic::php::db::PhpDb,
    path: &Path,
    text: &str,
    caret: TextSize,
) -> Vec<(TextRange, bool)> {
    use rustphp_refactor::php::occurrences::{self as occ, OccurrenceKind};
    let files = [path.to_path_buf()];
    let ws = rustphp_refactor::php::PhpWorkspace {
        db,
        files: &files,
        roots: &[],
    };
    let Some(symbol) = occ::symbol_at(&ws, path, caret, false) else {
        return Vec::new();
    };
    let mut found: Vec<(TextRange, bool)> = occ::occurrences(&ws, &symbol, Default::default())
        .into_iter()
        .filter(|o| o.path == path)
        .filter(|o| {
            matches!(
                o.kind,
                OccurrenceKind::Declaration | OccurrenceKind::Reference | OccurrenceKind::Import
            )
        })
        .filter(|o| usize::from(o.range.end()) <= text.len())
        .map(|o| {
            let write = o.kind == OccurrenceKind::Declaration || php_writes_at(text, o.range);
            (o.range, write)
        })
        .collect();
    found.sort_by_key(|(r, _)| r.start());
    found.dedup_by_key(|(r, _)| *r);
    found
}

/// Whether the name at `range` is written: followed by an assignment
/// operator, or next to `++` / `--`, or a `foreach … as` target.
fn php_writes_at(text: &str, range: TextRange) -> bool {
    let after = text[usize::from(range.end())..].trim_start();
    let before = text[..usize::from(range.start())].trim_end();
    const COMPOUND: [&str; 13] = [
        "+=", "-=", "*=", "/=", ".=", "%=", "**=", "??=", "|=", "&=", "^=", "<<=", ">>=",
    ];
    let assigns = after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>");
    // `foreach (… as $key => $value)`: the value after `=>` is written too.
    let foreach_value = before.ends_with("=>")
        && before
            .rfind("foreach")
            .is_some_and(|at| before[at..].contains(" as "));
    assigns
        || COMPOUND.iter().any(|op| after.starts_with(op))
        || after.starts_with("++")
        || after.starts_with("--")
        || before.ends_with("++")
        || before.ends_with("--")
        || before.ends_with(" as")
        || foreach_value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_input_defers_hint_preparation_until_the_next_quiet_frame() {
        let (mut app, _dir, _) = php_app("<?php strlen('hello');");
        let i = app.active.unwrap();
        app.last_edit_time = -10.0;
        app.settings.editor.inlay_parameter_hints = true;
        for event in [
            egui::Event::Text("x".into()),
            egui::Event::Paste("y".into()),
            egui::Event::Cut,
        ] {
            app.php_editor.note_input(&[event]);
            app.php_editor_tick(i, 100.0);
            assert!(app.php_editor.hints_for.is_none());
            assert!(!app.php_editor.hints_busy());
        }
        app.php_editor.note_input(&[]);
        app.php_editor_tick(i, 101.0);
        assert!(app.php_editor.hints_for.is_some());
    }

    #[test]
    fn php_caret_highlights_in_file_usages_with_write_access() {
        let code = "<?php\nfunction run(int $count): int\n{\n    $total = 0;\n    foreach ([1, 2] as $n) {\n        $total += $n * $count;\n    }\n    $total++;\n    return $total;\n}\n";
        let (mut app, _dir, _) = php_app(code);
        let i = app.active.unwrap();
        app.last_edit_time = -10.0;
        caret(&mut app, code.find("$total = 0").unwrap() + 2);
        app.php_editor_tick(i, 100.0);
        let marks: Vec<(usize, bool)> = app.tabs[i]
            .state
            .usage_highlights
            .iter()
            .map(|(r, w)| (usize::from(r.start()), *w))
            .collect();
        let at = |needle: &str| code.find(needle).unwrap();
        assert_eq!(
            marks,
            vec![
                (at("$total = 0"), true),
                (at("$total +="), true),
                (at("$total++"), true),
                (at("$total;"), false),
            ]
        );
        // Moving onto another symbol re-targets; a keyword clears.
        caret(&mut app, code.find("$count;").unwrap() + 1);
        app.php_editor_tick(i, 100.5);
        let reads: Vec<bool> = app.tabs[i]
            .state
            .usage_highlights
            .iter()
            .map(|(_, w)| *w)
            .collect();
        assert_eq!(reads, vec![true, false], "parameter declaration + one read");
        caret(&mut app, code.find("return").unwrap() + 1);
        app.php_editor_tick(i, 101.0);
        assert!(
            app.tabs[i].state.usage_highlights.is_empty() || {
                // `return` is an exit point of `run`: those highlights replace usages.
                app.tabs[i].state.usage_highlights.iter().all(|(_, w)| !*w)
            }
        );
        // Ctrl+Shift+F7 makes them sticky without Python support.
        caret(&mut app, code.find("$n *").unwrap() + 1);
        assert!(app.php_highlight_usages_sticky(i));
        let status = app
            .status
            .as_ref()
            .map(|(t, _)| t.clone())
            .unwrap_or_default();
        assert!(status.contains("2 usages highlighted"), "{status}");
    }

    fn php_app(text: &str) -> (IdeApp, tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.php");
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        (app, dir, path)
    }

    fn caret(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }

    const CODE: &str = "<?php\nnamespace App;\n\nclass User\n{\n    private string $name;\n    private bool $active = false;\n\n    public function rename(string $to): void\n    {\n        $this->name = $to;\n    }\n}\n\nfunction run(User $u): void\n{\n    $u->rename('x');\n}\n";

    #[test]
    fn phpdoc_provider_refreshes_after_tag_and_exception_policy_changes() {
        let source = "<?php namespace App; class Failure extends \\Exception {} function leaf(): void { throw new Failure(); } function target(int $value): void { leaf(); }";
        let (mut app, _dir, _) = php_app(source);
        let i = app.active.unwrap();
        let offset = source.find("function target").unwrap();
        app.settings.inspections.php_unchecked_exceptions.clear();
        app.settings.inspections.php_doc_throws_depth = 0;
        app.settings.editor.preferences.php_doc.native_types = true;
        app.settings.editor.preferences.php_doc.throws = true;
        app.php_editor_tick(i, 100.0);
        let tags = (app.tabs[i].state.phpdoc_tags.as_ref().unwrap().0)(source, offset)
            .expect("PHPDoc target declaration");
        assert!(
            tags.iter().any(|tag| tag.contains("@param int $value")),
            "{tags:?}"
        );
        assert!(
            !tags.iter().any(|tag| tag.starts_with("@throws")),
            "{tags:?}"
        );

        app.settings.editor.preferences.php_doc.native_types = false;
        app.settings.inspections.php_doc_throws_depth = 1;
        app.php_editor_tick(i, 101.0);
        let tags = (app.tabs[i].state.phpdoc_tags.as_ref().unwrap().0)(source, offset)
            .expect("PHPDoc target declaration");
        assert!(
            !tags.iter().any(|tag| tag.starts_with("@param")),
            "{tags:?}"
        );
        assert!(
            tags.iter().any(|tag| tag.contains("@throws Failure")),
            "{tags:?}"
        );

        app.settings.inspections.php_unchecked_exceptions = vec!["App\\Failure".into()];
        app.php_editor_tick(i, 102.0);
        let tags = (app.tabs[i].state.phpdoc_tags.as_ref().unwrap().0)(source, offset)
            .expect("PHPDoc target declaration");
        assert!(
            !tags.iter().any(|tag| tag.starts_with("@throws")),
            "{tags:?}"
        );
    }

    #[test]
    fn php_postfix_popup_requires_a_real_php_code_receiver() {
        let (mut app, _dir, _) = php_app(CODE);
        for (source, offered) in [
            ("<?php\n$svc->fetch($ids[0])->items[1].if", true),
            ("<?php\n($label['π']).if", true),
            ("<?php\nnew Order().if", true),
            ("<p>$value.if</p>", false),
            ("<?php\n// $value.if", false),
            ("<?php\n$text = '$value.if';", false),
            ("<?php\n$text = \"{$value.if}\";", false),
            ("<?php\n$value .if", false),
        ] {
            let dot = source.find(".if").unwrap();
            assert_eq!(
                app.php_postfix_items(source, dot + 1)
                    .iter()
                    .any(|item| item.label == "if"),
                offered,
                "{source}"
            );
        }
    }

    #[test]
    fn inlay_hints_and_exit_points_in_a_php_editor() {
        let (mut app, _dir, _) = php_app(CODE);
        let i = app.active.unwrap();
        app.last_edit_time = -10.0;
        app.php_editor_tick(i, 100.0);
        let hints: Vec<String> = app.tabs[i]
            .state
            .inlay_hints
            .iter()
            .map(|h| h.label.clone())
            .collect();
        assert_eq!(hints, vec!["to:".to_string()]);
        caret(&mut app, CODE.find("function run").unwrap() + 1);
        app.php_editor_tick(i, 100.5);
        let marks: Vec<&str> = app.tabs[i]
            .state
            .usage_highlights
            .iter()
            .map(|(r, _)| &CODE[*r])
            .collect();
        assert_eq!(marks, vec!["function"]);
    }

    #[test]
    fn php_editor_shows_known_factory_chain_types_without_unknown_hints() {
        let code = "<?php\nclass Chain { public static function start(): Chain {} public function next(string $label): Chain {} }\nfunction run() {\n    $item = Chain::start()\n        ->next('ok');\n    $unknown = missingFactory()\n        ->next('x');\n    $f = fn(int $n) => $n + 1;\n}\n";
        let (mut app, _dir, _) = php_app(code);
        let i = app.active.unwrap();
        app.settings.editor.inlay_parameter_hints = true;
        app.settings.editor.inlay_type_hints = true;
        app.last_edit_time = -10.0;
        app.php_editor_tick(i, 100.0);
        let hints = &app.tabs[i].state.inlay_hints;
        let at = |needle: &str, label: &str| {
            let offset = code.find(needle).unwrap() + needle.len();
            hints
                .iter()
                .any(|hint| usize::from(hint.offset) == offset && hint.label == label)
        };
        assert!(at("Chain::start()", " Chain"), "{hints:?}");
        assert!(at("'ok'", "label:") || hints.iter().any(|hint| hint.label == "label:"));
        // Arithmetic on an unbounded `int` stays `int` (as in the reference IDE and
        // PHPStan). This typed operand is known; do not confuse it with the
        // unresolved chain.
        assert!(at("fn(int $n)", ": int"), "{hints:?}");
        assert!(!hints.iter().any(|hint| {
            usize::from(hint.offset)
                == code.find("missingFactory()").unwrap() + "missingFactory()".len()
        }));
    }

    #[test]
    fn override_attribute_follows_project_language_level() {
        let code = "<?php\nnamespace App;\n\nclass Base\n{\n    public function save(): bool { return true; }\n}\n\nclass Child extends Base\n{\n}\n";
        let (mut app, dir, _) = php_app(code);
        let i = app.active.unwrap();
        let mut project = rustphp_project::php::project_settings::PhpProjectSettings::default();
        project.synchronize_with_composer = false;
        project.language_level = rustphp_project::php::PhpLanguageLevel::Php82;
        project.save(dir.path()).unwrap();
        app.settings
            .editor
            .preferences
            .php_generate
            .override_attribute = true;
        caret(&mut app, code.rfind("{\n}").unwrap() + 1);
        assert!(app.php_generate("Override Methods…"));
        {
            let d = app.php_editor.generate.as_mut().unwrap();
            assert!(!d.override_supported);
            assert!(
                !d.options.override_attribute,
                "PHP 8.2 has no #[\\Override]"
            );
            d.options.override_attribute = true;
            d.methods[0].1 = true;
        }
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(text.contains("return parent::save();"), "{text}");
        assert!(!text.contains("#[\\Override]"), "{text}");
        assert!(
            app.settings
                .editor
                .preferences
                .php_generate
                .override_attribute,
            "the remembered choice survives a pre-8.3 project"
        );
        let (mut app, dir, _) = php_app(code);
        let i = app.active.unwrap();
        project.language_level = rustphp_project::php::PhpLanguageLevel::Php83;
        project.save(dir.path()).unwrap();
        app.settings
            .editor
            .preferences
            .php_generate
            .override_attribute = true;
        caret(&mut app, code.rfind("{\n}").unwrap() + 1);
        assert!(app.php_generate("Override Methods…"));
        {
            let d = app.php_editor.generate.as_mut().unwrap();
            assert!(d.override_supported && d.options.override_attribute);
            d.methods[0].1 = true;
        }
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(text.contains("#[\\Override]"), "{text}");
    }

    #[test]
    fn generate_getters_setters_and_constructor() {
        let (mut app, _dir, _) = php_app(CODE);
        let i = app.active.unwrap();
        caret(&mut app, CODE.find("private string").unwrap());
        assert!(app.php_generate("Getters and Setters"));
        {
            let d = app.php_editor.generate.as_mut().unwrap();
            assert_eq!(
                d.fields.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>(),
                vec!["name", "active"]
            );
            d.options.fluent = true;
        }
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(
            text.contains(
                "    public function getName(): string\n    {\n        return $this->name;\n    }"
            ),
            "{text}"
        );
        assert!(
            text.contains("    public function isActive(): bool\n"),
            "{text}"
        );
        assert!(text.contains("    public function setActive(bool $active): static\n    {\n        $this->active = $active;\n        return $this;\n    }\n}\n"), "{text}");
        assert!(
            app.settings.editor.preferences.php_generate.fluent_setters,
            "remembered"
        );
        assert!(app.php_generate("Constructor"));
        app.php_editor.generate.as_mut().unwrap().fields[1].1 = false;
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(text.contains("    private bool $active = false;\n\n    public function __construct(string $name)\n    {\n        $this->name = $name;\n    }\n"), "{text}");
        // Generate items for PHP.
        app.open_generate();
        let keys: Vec<String> = app
            .choice
            .as_ref()
            .unwrap()
            .items
            .iter()
            .map(|(k, _)| k.clone())
            .collect();
        assert!(
            keys.contains(&"Implement Methods…".to_string())
                && keys.contains(&"PHPDoc Comment".to_string())
        );
    }

    #[test]
    fn project_code_template_override_generates_undoable_psr12_constructor_and_accessors() {
        use rustphp_templates::file::{self as ft, FileTemplate, TemplateStore};
        let (mut app, dir, _) = php_app(CODE);
        let mut store = TemplateStore::default();
        store.upsert(true, FileTemplate::new(
            "PHP Constructor", "php", "",
            "public function __construct(${PARAM_LIST})\n{\n    // project constructor\n${BODY}\n}", "",
        ));
        store.upsert(true, FileTemplate::new(
            "PHP Getter Method", "php", "",
            "public function ${GET_OR_IS}${NAME}(): ${RETURN_TYPE}\n{\n    // project getter\n    return \\$this->${FIELD_NAME};\n}", "",
        ));
        store.upsert(true, FileTemplate::new(
            "PHP Setter Method", "php", "",
            "public function set${NAME}(${TYPE_HINT} \\$${PARAM_NAME}): ${RETURN_TYPE}\n{\n    // project setter\n    \\$this->${FIELD_NAME} = \\$${PARAM_NAME};\n}", "",
        ));
        ft::save_store(&ft::project_store_path(dir.path()), &store).unwrap();
        let i = app.active.unwrap();
        caret(&mut app, CODE.find("private string").unwrap());
        assert!(app.php_generate("Constructor"));
        app.php_editor.generate.as_mut().unwrap().fields[1].1 = false;
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(text.contains("    public function __construct(string $name)\n    {\n        // project constructor\n        $this->name = $name;\n    }"), "{text}");
        assert!(app.tabs[i].state.undo());
        assert_eq!(app.tabs[i].state.doc.text(), CODE);
        assert!(app.php_generate("Getters and Setters"));
        app.php_editor.generate.as_mut().unwrap().options.fluent = true;
        app.apply_php_generate();
        let text = app.tabs[i].state.doc.text();
        assert!(
            text.contains("        // project getter\n        return $this->name;"),
            "{text}"
        );
        assert!(
            text.contains(
                "        // project setter\n        $this->name = $name;\n        return $this;"
            ),
            "{text}"
        );
        assert!(app.tabs[i].state.undo());
        assert_eq!(app.tabs[i].state.doc.text(), CODE);
    }

    #[test]
    fn statement_completion_postfix_reference_and_paste_imports() {
        let (mut app, _dir, path) = php_app(CODE);
        let i = app.active.unwrap();
        // Complete Current Statement.
        let at = CODE.find("$u->rename('x');").unwrap() + "$u->rename('x'".len();
        app.tabs[i].state.apply_text_edits(
            vec![(
                TextRange::new(TextSize::new(at as u32), TextSize::new(at as u32 + 2)),
                String::new(),
            )],
            "t",
        );
        caret(&mut app, at);
        assert!(app.php_complete_statement(i));
        assert!(app.tabs[i].state.doc.text().contains("$u->rename('x');\n}"));
        // Postfix: `$u.if`.
        let text = app.tabs[i].state.doc.text();
        let end = text.find("$u->rename('x');").unwrap() + "$u->rename('x');".len();
        app.tabs[i].state.apply_text_edits(
            vec![(
                TextRange::empty(TextSize::new(end as u32)),
                "\n    $u.if".into(),
            )],
            "t",
        );
        let text = app.tabs[i].state.doc.text();
        let dot = text.find("$u.if").unwrap() + 2;
        let items = app.php_postfix_items(&text, dot + 1);
        assert!(items.iter().any(|i| i.label == "if"));
        assert!(
            !items.iter().any(|i| i.label == "dd"),
            "no dd() in this project"
        );
        assert!(app.php_apply_postfix(i, "if", dot));
        assert!(
            app.tabs[i]
                .state
                .doc
                .text()
                .contains("    if ($u) {\n        \n    }"),
            "{}",
            app.tabs[i].state.doc.text()
        );
        // Copy Reference on the method name, then paste it in another namespace.
        let text = app.tabs[i].state.doc.text();
        caret(&mut app, text.find("rename(string").unwrap() + 1);
        assert!(app.php_copy_reference(i));
        assert_eq!(app.pending_copy.as_deref(), Some("\\App\\User::rename()"));
        let other = path.with_file_name("other.php");
        std::fs::write(&other, "<?php\nnamespace Web;\n\n").unwrap();
        app.open_file(&other);
        let j = app.active.unwrap();
        let end = app.tabs[j].state.doc.len();
        caret(&mut app, usize::from(end));
        let opts = app.edit_options();
        app.tabs[j].state.paste("\\App\\User::rename()", &opts);
        app.php_editor_tick(j, 200.0);
        let text = app.tabs[j].state.doc.text();
        assert_eq!(
            text,
            "<?php\nnamespace Web;\n\nuse App\\User;\n\nUser::rename()"
        );
        // Imports of pasted code (Always).
        app.settings.editor.preferences.php_auto_import.on_paste = ImportOnPaste::Always;
        app.php_remember_copy(i, "new User();");
        let end = app.tabs[j].state.doc.len();
        caret(&mut app, usize::from(end));
        app.tabs[j].state.paste("\nnew User();", &opts);
        app.php_editor_tick(j, 201.0);
        assert!(
            app.tabs[j]
                .state
                .doc
                .text()
                .matches("use App\\User;")
                .count()
                == 1
        );
    }

    #[test]
    fn paste_imports_never_ask_always_fqn_and_exclusions() {
        let (mut app, _dir, path) = php_app(CODE);
        let i = app.active.unwrap();
        let opts = app.edit_options();
        // Unsaved edits keep the declaring files overlaid on the cold index.
        let end = app.tabs[i].state.doc.len();
        app.tabs[i]
            .state
            .apply_text_edits(vec![(TextRange::empty(end), "\n".into())], "t");
        let end = app.tabs[i].state.doc.len();
        caret(&mut app, usize::from(end));
        let lib = path.with_file_name("lib.php");
        std::fs::write(&lib, "<?php\nfunction g_helper() {}\nconst G_LIMIT = 1;\n").unwrap();
        app.open_file(&lib);
        let k = app.active.unwrap();
        let end = app.tabs[k].state.doc.len();
        app.tabs[k]
            .state
            .apply_text_edits(vec![(TextRange::empty(end), "\n".into())], "t");
        let other = path.with_file_name("other.php");
        std::fs::write(&other, "<?php\nnamespace Web;\n\n").unwrap();
        app.open_file(&other);
        let j = app.active.unwrap();
        let mut now = 300.0;
        let mut paste = |app: &mut IdeApp, copied: &str| {
            app.php_remember_copy(i, copied);
            let end = app.tabs[j].state.doc.len();
            caret(app, usize::from(end));
            app.tabs[j].state.paste(copied, &opts);
            now += 1.0;
            app.php_editor_tick(j, now);
        };
        // Never: the paste is left alone.
        app.settings.editor.preferences.php_auto_import.on_paste = ImportOnPaste::Never;
        paste(&mut app, "run(new User());\n");
        assert!(!app.tabs[j].state.doc.text().contains("use "));
        assert!(app.php_editor.paste_imports.is_none());
        // Ask: one checkbox per name; globals are qualified under "prefer FQN".
        app.settings.editor.preferences.php_auto_import.on_paste = ImportOnPaste::Ask;
        app.settings
            .editor
            .preferences
            .php_auto_import
            .prefer_fqn_global_functions = true;
        paste(&mut app, "run(new User()); g_helper(G_LIMIT);\n");
        let rows: Vec<String> = app
            .php_editor
            .paste_imports
            .as_ref()
            .expect("Ask dialog")
            .rows
            .iter()
            .map(|(import, on)| format!("{}{}", if *on { "[x] " } else { "[ ] " }, import.label()))
            .collect();
        assert_eq!(
            rows,
            vec![
                "[x] use function App\\run;",
                "[x] use App\\User;",
                "[x] \\g_helper (global function, fully qualified)",
                "[x] \\G_LIMIT (global constant, fully qualified)",
            ]
        );
        app.php_editor.paste_imports.as_mut().unwrap().rows[0].1 = false;
        app.php_paste_imports_accept();
        let text = app.tabs[j].state.doc.text();
        assert!(text.contains("use App\\User;"), "{text}");
        assert!(!text.contains("use function App\\run;"), "{text}");
        assert!(
            text.contains("run(new User()); \\g_helper(\\G_LIMIT);"),
            "{text}"
        );
        assert!(app.php_editor.paste_imports.is_none());
        // Always with an excluded namespace: nothing is imported, no dialog.
        app.settings.editor.preferences.php_auto_import.on_paste = ImportOnPaste::Always;
        app.settings.editor.preferences.php_auto_import.excluded = vec!["App".into()];
        paste(&mut app, "run(1);\n");
        let text = app.tabs[j].state.doc.text();
        assert!(!text.contains("use function App\\run;"), "{text}");
        assert!(app.php_editor.paste_imports.is_none());
        // Always without exclusions: inserted silently, existing imports kept once.
        app.settings
            .editor
            .preferences
            .php_auto_import
            .excluded
            .clear();
        paste(&mut app, "run(new User());\n");
        let text = app.tabs[j].state.doc.text();
        assert!(text.contains("use function App\\run;"), "{text}");
        assert_eq!(text.matches("use App\\User;").count(), 1, "{text}");
        assert!(app.php_editor.paste_imports.is_none());
        assert!(app.tabs[j].state.undo());
    }
}
