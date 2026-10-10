//! File and Code Templates in the application (roadmap §1.7): the Project
//! view's *New* menu creates files from templates (`${NAME}`, `${DATE}`, …,
//! and the *File Header* include with the copyright notice), Tools › Save
//! File as Template, and Settings › Editor › File and Code Templates.

use std::collections::BTreeMap;

use super::*;
use rustpy_templates::file::{self as ft, FileTemplate, Origin, TemplateSet, TemplateStore};

/// New › <template> and File › New File…: the template and the name of the file to create.
pub(super) struct NewFromTemplateState {
    pub dir: PathBuf,
    /// Template name; empty: an empty file.
    pub template: String,
    pub name: String,
    /// The name proposed for the template (replaced when another template is picked, unless edited).
    pub proposed: String,
    /// Templates of the New menu, to pick another one.
    pub templates: Vec<String>,
    pub error: Option<String>,
    /// The name field was focused and its text selected.
    pub focused: bool,
}

/// Which templates the settings page edits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Scope {
    /// `<config>/fileTemplates.json`, for every project.
    #[default]
    Ide,
    /// `<project>/.rustpy/fileTemplates.json`, wins over the IDE's.
    Project,
}

/// State of Settings › Editor › File and Code Templates.
#[derive(Default)]
pub(super) struct FileTemplatesPage {
    pub scope: Scope,
    /// The Includes tab (else Files).
    pub includes: bool,
    pub selected: Option<String>,
    /// The template being edited and the name it had when loaded (`None`: a new one).
    pub draft: Option<(FileTemplate, Option<String>)>,
    pub message: Option<String>,
    /// Merged templates, with the store generation and project they were loaded for.
    cache: Option<(u64, Option<PathBuf>, TemplateSet)>,
}

impl FileTemplatesPage {
    fn set(&mut self, project: Option<&Path>) -> &TemplateSet {
        let generation = ft::generation();
        let stale = !matches!(&self.cache, Some((g, p, _)) if *g == generation && p.as_deref() == project);
        if stale {
            self.cache = Some((generation, project.map(Path::to_path_buf), ft::load(&Settings::config_dir(), project)));
        }
        &self.cache.as_ref().expect("loaded above").2
    }
}

fn is_python(file_name: &str) -> bool {
    file_name.ends_with(".py") || file_name.ends_with(".pyw")
}

/// The file name the New dialog proposes for `template` (empty: an empty file).
fn proposed_name(set: &TemplateSet, template: &str) -> String {
    if template.is_empty() {
        return "file.txt".into();
    }
    set.template(template).map(FileTemplate::default_file_name).unwrap_or_else(|| "untitled".into())
}

/// Template variables for a new file at `path` in the project at `root`, with
/// the copyright notice (Code Style › Copyright) when it goes into new files.
fn file_vars(path: &Path, root: Option<&Path>, copyright: &rustpy_settings::CopyrightSettings, user: &str, now: chrono::NaiveDateTime) -> BTreeMap<String, String> {
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = match (path.parent(), root) {
        (Some(d), Some(r)) => d.strip_prefix(r).map(Path::to_path_buf).unwrap_or_default(),
        _ => PathBuf::new(),
    };
    let project_name = root.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let c = copyright;
    let copyright = (c.enabled && c.add_to_new_files).then(|| ft::expand_copyright(&c.text, now, &project_name, user, &file_name)).and_then(|notice| ft::copyright_comment(&notice, &file_name));
    ft::variables(&ft::NewFile { file_name, dir, project_name, user: user.to_string(), copyright }, now)
}

/// Creates `typed` in `dir` from template `template` of `set` (empty: an empty
/// file): the template's extension is added when `typed` has none, an existing
/// file is never overwritten, and Python templates marked *Reformat according
/// to style* go through the formatter.
fn create_file(set: &TemplateSet, dir: &Path, template: &str, typed: &str, vars: impl Fn(&Path) -> BTreeMap<String, String>, format: &rustpy_format::FormatOptions) -> Result<PathBuf, String> {
    let t = if template.is_empty() { None } else { Some(set.template(template).cloned().ok_or_else(|| format!("No file template named \"{template}\""))?) };
    let file_name = match &t {
        Some(t) => t.file_name_for(typed),
        None => typed.trim().to_string(),
    };
    if file_name.is_empty() {
        return Err("Enter a file name".into());
    }
    let path = dir.join(&file_name);
    if path.exists() {
        return Err(format!("{file_name} already exists"));
    }
    let mut text = match &t {
        Some(t) => set.render(t, &vars(&path)),
        None => String::new(),
    };
    if t.as_ref().is_some_and(|t| t.reformat) && is_python(&file_name) {
        if let Ok(formatted) = rustpy_format::format_source(&text, format) {
            text = formatted;
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("Cannot create {}: {e}", path.display()))?;
    Ok(path)
}

impl IdeApp {
    fn template_set(&self) -> TemplateSet {
        ft::load(&Settings::config_dir(), self.project.as_ref().map(|p| p.root.as_path()))
    }

    /// New › <template> (or New › File for an empty `template`) in `dir`.
    pub(super) fn open_new_file_dialog(&mut self, dir: PathBuf, template: String) {
        let set = self.template_set();
        let name = proposed_name(&set, &template);
        self.dialog = Dialog::NewFromTemplate(Box::new(NewFromTemplateState { dir, template, proposed: name.clone(), name, templates: set.new_menu(), error: None, focused: false }));
    }

    /// File › New File… (Ctrl+Alt+Insert): in the Project view's selected
    /// folder (a selected file's folder, else the project root), from a
    /// template picked in the dialog (first: the Python File template).
    pub(super) fn new_file_from_action(&mut self) {
        let dir = match &self.project {
            Some(p) => match &p.tree.selected {
                Some(s) if s.is_dir() => s.clone(),
                Some(s) => s.parent().filter(|d| d.starts_with(&p.root)).map(Path::to_path_buf).unwrap_or_else(|| p.root.clone()),
                None => p.root.clone(),
            },
            None => PathBuf::from("."),
        };
        let first = self.template_set().new_menu().into_iter().next().unwrap_or_default();
        self.open_new_file_dialog(dir, first);
    }

    /// Template variables for a new file at `path`.
    fn new_file_vars(&self, path: &Path) -> BTreeMap<String, String> {
        let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "user".into());
        file_vars(path, self.project.as_ref().map(|p| p.root.as_path()), &self.settings.copyright, &user, chrono::Local::now().naive_local())
    }

    /// The code style's formatter options (Reformat according to style).
    fn template_format_options(&self) -> rustpy_format::FormatOptions {
        let cs = &self.settings.code_style;
        let mut opts = rustpy_format::FormatOptions::pep8();
        opts.max_line_length = self.settings.editor.right_margin.max(40);
        opts.indent = self.settings.editor.indent_size.max(1);
        opts.quote = match cs.quote_style.as_str() {
            "double" => rustpy_format::QuoteStyle::Double,
            "single" => rustpy_format::QuoteStyle::Single,
            _ => rustpy_format::QuoteStyle::Preserve,
        };
        opts.magic_trailing_comma = cs.magic_trailing_comma;
        opts.blank_lines_top_level = cs.blank_lines_top_level;
        opts.blank_lines_in_class = cs.blank_lines_in_class;
        opts
    }

    /// Creates `typed` in `dir` from `template` (empty: an empty file).
    fn create_from_template(&self, dir: &Path, template: &str, typed: &str) -> Result<PathBuf, String> {
        create_file(&self.template_set(), dir, template, typed, |p| self.new_file_vars(p), &self.template_format_options())
    }

    pub(super) fn new_from_template_dialog(&mut self, ctx: &egui::Context, mut st: Box<NewFromTemplateState>) {
        let mut open = true;
        let (mut create, mut cancel) = (false, false);
        let theme = self.theme.clone();
        let title = if st.template.is_empty() { "New File".to_string() } else { format!("New {}", st.template) };
        let mut picked: Option<String> = None;
        egui::Window::new(title).id(egui::Id::new("new_from_template")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.label(egui::RichText::new(format!("in {}", st.dir.display())).color(theme.text_dim).small());
            if !st.templates.is_empty() {
                ui.horizontal(|ui| {
                    ui.label("Template");
                    let shown = if st.template.is_empty() { "File (empty)".to_string() } else { st.template.clone() };
                    egui::ComboBox::from_id_salt("new_file_template").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                        for name in std::iter::once(String::new()).chain(st.templates.iter().cloned()) {
                            let label = if name.is_empty() { "File (empty)".to_string() } else { name.clone() };
                            if ui.selectable_label(st.template == name, label).clicked() {
                                picked = Some(name);
                            }
                        }
                    });
                });
            }
            let r = ui.add(egui::TextEdit::singleline(&mut st.name).desired_width(320.0));
            if !st.focused {
                r.request_focus();
                crate::theme::select_all_text(ui, &r, &st.name);
                st.focused = true;
            }
            if r.changed() {
                st.error = None;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                create = true;
            }
            if let Some(e) = &st.error {
                ui.colored_label(theme.error, e);
            }
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    create = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if let Some(name) = picked.filter(|n| *n != st.template) {
            let proposed = proposed_name(&self.template_set(), &name);
            // A name the user typed stays; the proposed one follows the template.
            if st.name == st.proposed {
                st.name = proposed.clone();
            }
            st.proposed = proposed;
            st.template = name;
            st.error = None;
        }
        if create {
            match self.create_from_template(&st.dir, &st.template, &st.name) {
                Ok(path) => {
                    if let Some(p) = &mut self.project {
                        p.tree.invalidate_all();
                        p.tree.expanded.insert(st.dir.clone());
                    }
                    self.open_file(&path);
                    self.focus_editor = true;
                }
                Err(e) => {
                    st.error = Some(e);
                    self.dialog = Dialog::NewFromTemplate(st);
                }
            }
        } else if open && !cancel {
            self.dialog = Dialog::NewFromTemplate(st);
        } else {
            self.focus_editor = true;
        }
    }

    /// Tools › Save File as Template: the active file becomes an IDE-level template.
    pub(super) fn save_file_as_template(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else {
            self.set_status("Open a file to save it as a template");
            return;
        };
        let path = tab.state.path.clone().unwrap_or_else(|| PathBuf::from("untitled.py"));
        let text = tab.state.doc.text();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
        let extension = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let set = self.template_set();
        let mut name = stem.clone();
        let mut n = 2;
        while set.template(&name).is_some() {
            name = format!("{stem} {n}");
            n += 1;
        }
        let store_path = ft::ide_store_path(&Settings::config_dir());
        let mut store = ft::load_store(&store_path);
        store.upsert(false, FileTemplate { name: name.clone(), extension, file_name: stem, body: ft::escape_literal(&text), description: format!("Saved from {}", path.display()), ..Default::default() });
        if let Err(e) = ft::save_store(&store_path, &store) {
            self.set_status(format!("Cannot save the template: {e}"));
            return;
        }
        self.settings_ui.file_templates.scope = Scope::Ide;
        self.settings_ui.file_templates.includes = false;
        self.settings_ui.file_templates.selected = Some(name.clone());
        self.settings_ui.file_templates.draft = None;
        self.settings_ui.page = settings_ui::SettingsPage::FileTemplates;
        self.dialog = Dialog::Settings;
        self.set_status(format!("Saved as file template \"{name}\""));
    }

    /// Settings › Editor › File and Code Templates.
    pub(super) fn page_file_templates(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let root = self.project.as_ref().map(|p| p.root.clone());
        let page = &mut self.settings_ui.file_templates;
        if root.is_none() {
            page.scope = Scope::Ide;
        }
        ui.horizontal(|ui| {
            ui.label("Scheme:");
            ui.selectable_value(&mut page.scope, Scope::Ide, "Default").on_hover_text("Templates for every project (stored with the IDE settings)");
            ui.add_enabled_ui(root.is_some(), |ui| {
                ui.selectable_value(&mut page.scope, Scope::Project, "Project").on_hover_text("Templates of this project (.rustpy/fileTemplates.json); they win over the default ones");
            });
            ui.separator();
            let before = page.includes;
            ui.selectable_value(&mut page.includes, false, "Files");
            ui.selectable_value(&mut page.includes, true, "Includes");
            if before != page.includes {
                page.selected = None;
                page.draft = None;
            }
        });
        let store_path = match (page.scope, &root) {
            (Scope::Project, Some(r)) => ft::project_store_path(r),
            _ => ft::ide_store_path(&Settings::config_dir()),
        };
        ui.label(egui::RichText::new(format!("Saved to {}", store_path.display())).color(theme.text_dim).small());
        ui.separator();
        let includes = page.includes;
        let set = page.set(root.as_deref()).clone();
        let list: Vec<(FileTemplate, Origin)> = if includes { set.includes.clone() } else { set.templates.clone() };
        let builtin_names: Vec<String> = if includes { ft::builtin_includes() } else { ft::builtin_templates() }.into_iter().map(|t| t.name).collect();
        let mut save: Option<FileTemplate> = None;
        let mut remove: Option<String> = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(230.0);
                ui.horizontal(|ui| {
                    if ui.button("+").on_hover_text(if includes { "New include" } else { "New template" }).clicked() {
                        let t = if includes { FileTemplate::new("New Include", "py", "", "", "") } else { FileTemplate::new("New Template", "py", "untitled", "#parse(\"File Header.py\")\n", "") };
                        page.selected = None;
                        page.draft = Some((t, None));
                    }
                    let selected = page.selected.clone().and_then(|s| list.iter().find(|(t, _)| t.name == s).cloned());
                    if ui.add_enabled(selected.is_some(), egui::Button::new("Copy")).clicked() {
                        if let Some((mut t, _)) = selected.clone() {
                            t.name = format!("{} copy", t.name);
                            page.selected = None;
                            page.draft = Some((t, None));
                        }
                    }
                    // Only what this scheme stores can be removed: a builtin comes back.
                    let stored = selected.as_ref().is_some_and(|(t, origin)| match page.scope {
                        Scope::Ide => matches!(origin, Origin::Modified | Origin::Custom),
                        Scope::Project => *origin == Origin::Project,
                    } && !t.name.is_empty());
                    let is_builtin = selected.as_ref().is_some_and(|(t, _)| builtin_names.contains(&t.name));
                    let label = if is_builtin { "Reset" } else { "Delete" };
                    if ui.add_enabled(stored, egui::Button::new(label)).on_hover_text(if is_builtin { "Back to the builtin template" } else { "Delete this template" }).clicked() {
                        remove = selected.map(|(t, _)| t.name);
                    }
                });
                egui::ScrollArea::vertical().id_salt("file_templates_list").max_height(420.0).show(ui, |ui| {
                    for (t, origin) in &list {
                        let selected = page.selected.as_deref() == Some(t.name.as_str());
                        let mut text = egui::RichText::new(&t.name);
                        // Colors mark changed and project templates (not on the selection, where they would be hard to read).
                        text = match origin {
                            Origin::Builtin => text,
                            Origin::Modified if !selected => text.color(theme.accent),
                            Origin::Custom => text.italics(),
                            Origin::Project if !selected => text.color(theme.success),
                            Origin::Modified | Origin::Project => text,
                        };
                        if !includes && !t.enabled && !selected {
                            text = text.color(theme.text_disabled);
                        }
                        let hint = match origin {
                            Origin::Builtin => "Builtin",
                            Origin::Modified => "Builtin, changed",
                            Origin::Custom => "Your template",
                            Origin::Project => "Project template",
                        };
                        if ui.selectable_label(selected, text).on_hover_text(hint).clicked() {
                            page.selected = Some(t.name.clone());
                            page.draft = Some((t.clone(), Some(t.name.clone())));
                        }
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                if page.draft.is_none() {
                    if let Some((t, _)) = page.selected.as_ref().and_then(|s| list.iter().find(|(t, _)| &t.name == s)) {
                        page.draft = Some((t.clone(), Some(t.name.clone())));
                    }
                }
                let Some((draft, original)) = page.draft.as_mut() else {
                    ui.label(egui::RichText::new("Select a template, or + to add one.").color(theme.text_dim));
                    return;
                };
                egui::Grid::new("file_template_edit").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(260.0));
                    ui.end_row();
                    ui.label("Extension");
                    ui.add(egui::TextEdit::singleline(&mut draft.extension).desired_width(80.0).hint_text("none"));
                    ui.end_row();
                    if !includes {
                        ui.label("File name");
                        ui.add(egui::TextEdit::singleline(&mut draft.file_name).desired_width(200.0).hint_text("proposed in the New dialog"));
                        ui.end_row();
                    }
                    ui.label("Description");
                    ui.add(egui::TextEdit::singleline(&mut draft.description).desired_width(360.0));
                    ui.end_row();
                });
                if !includes {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut draft.enabled, "Show in the New menu");
                        ui.checkbox(&mut draft.reformat, "Reformat according to style");
                    });
                }
                ui.add(egui::TextEdit::multiline(&mut draft.body).font(egui::TextStyle::Monospace).code_editor().desired_rows(14).desired_width(f32::INFINITY));
                let stored = original.as_ref().and_then(|o| list.iter().find(|(t, _)| t.name == *o)).map(|(t, _)| t.clone());
                let dirty = stored.as_ref() != Some(&*draft);
                let mut discard = false;
                ui.horizontal(|ui| {
                    if ui.add_enabled(dirty && !draft.name.trim().is_empty(), egui::Button::new("Save")).clicked() {
                        save = Some(draft.clone());
                    }
                    if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                        match &stored {
                            Some(t) => *draft = t.clone(),
                            // A new template that was never saved: drop it.
                            None => discard = true,
                        }
                    }
                    if dirty {
                        ui.label(egui::RichText::new("not saved").color(theme.warning).small());
                    }
                });
                if discard {
                    page.draft = None;
                    return;
                }
                ui.collapsing("Variables", |ui| {
                    egui::Grid::new("file_template_vars").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                        for (name, what) in ft::VARIABLES {
                            ui.label(egui::RichText::new(format!("${{{name}}}")).monospace());
                            ui.label(egui::RichText::new(*what).color(theme.text_dim));
                            ui.end_row();
                        }
                    });
                    ui.label(egui::RichText::new("#parse(\"File Header.py\") inserts an include; #if (${VAR}) … #else … #end, #set ($VAR = \"…\"), ## comment. ${DS} or \\$ writes a $.").color(theme.text_dim).small());
                });
            });
        });
        if let Some(m) = &page.message {
            ui.label(egui::RichText::new(m).color(theme.text_dim));
        }
        // Preview with this project's values (outside the borrow of the page state).
        let preview = self.settings_ui.file_templates.draft.as_ref().map(|(t, _)| t.clone());
        if let Some(t) = preview {
            ui.collapsing("Preview", |ui| {
                let file_name = if includes { "example.py".to_string() } else { t.default_file_name() };
                let path = root.clone().unwrap_or_default().join(&file_name);
                let vars = self.new_file_vars(&path);
                let mut with_draft = set.clone();
                let slot = if includes { &mut with_draft.includes } else { &mut with_draft.templates };
                match slot.iter_mut().find(|(x, _)| x.name == t.name) {
                    Some(x) => x.0 = t.clone(),
                    None => slot.push((t.clone(), Origin::Custom)),
                }
                let text = with_draft.render(&t, &vars);
                ui.label(egui::RichText::new(format!("{file_name}:")).color(theme.text_dim).small());
                ui.add(egui::Label::new(egui::RichText::new(if text.is_empty() { "(empty)".to_string() } else { text }).monospace()).wrap());
            });
        }
        let page = &mut self.settings_ui.file_templates;
        if let Some(name) = remove {
            let mut store: TemplateStore = ft::load_store(&store_path);
            store.remove(includes, &name);
            page.message = Some(match ft::save_store(&store_path, &store) {
                Ok(()) => format!("{name}: {}", if builtin_names.contains(&name) { "back to the builtin" } else { "deleted" }),
                Err(e) => format!("Cannot save {}: {e}", store_path.display()),
            });
            page.draft = None;
            if !builtin_names.contains(&name) {
                page.selected = None;
            }
        }
        if let Some(t) = save {
            let mut store: TemplateStore = ft::load_store(&store_path);
            let original = page.draft.as_ref().and_then(|(_, o)| o.clone());
            // A renamed template replaces its old entry (a builtin's name stays builtin).
            if let Some(old) = original.filter(|o| *o != t.name) {
                store.remove(includes, &old);
            }
            let name = t.name.trim().to_string();
            store.upsert(includes, FileTemplate { name: name.clone(), ..t });
            page.message = Some(match ft::save_store(&store_path, &store) {
                Ok(()) => format!("Saved \"{name}\" to {}", store_path.display()),
                Err(e) => format!("Cannot save {}: {e}", store_path.display()),
            });
            page.selected = Some(name.clone());
            page.draft = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 10, 10).unwrap().and_hms_opt(9, 30, 0).unwrap()
    }

    /// A fresh directory, removed again when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("rustpy-file-templates-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn new_files_get_the_project_variables_and_the_copyright_header() {
        let dir = TempDir::new("vars");
        let root = dir.path().join("shop");
        let pkg = root.join("orders").join("api");
        std::fs::create_dir_all(&pkg).unwrap();
        let mut copyright = rustpy_settings::CopyrightSettings { enabled: true, text: "(c) $today.year $user, $project".into(), add_to_new_files: false };
        let set = TemplateSet::merged(&TemplateStore::default(), None);
        let opts = rustpy_format::FormatOptions::pep8();
        // Without "Add to new files" there is no header; the extension is added.
        let path = create_file(&set, &pkg, "Python Unit Test", "test_refunds", |p| file_vars(p, Some(&root), &copyright, "jane", now()), &opts).unwrap();
        assert_eq!(path, pkg.join("test_refunds.py"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("import unittest\n\n\nclass TestRefunds(unittest.TestCase):"), "{text}");
        // An existing file is not overwritten.
        let again = create_file(&set, &pkg, "Python Unit Test", "test_refunds.py", |p| file_vars(p, Some(&root), &copyright, "jane", now()), &opts);
        assert_eq!(again, Err("test_refunds.py already exists".to_string()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        // With it, the File Header include writes the notice as a comment of the file's language.
        copyright.add_to_new_files = true;
        let vars = |p: &Path| file_vars(p, Some(&root), &copyright, "jane", now());
        let py = std::fs::read_to_string(create_file(&set, &pkg, "Python File", "views.py", vars, &opts).unwrap()).unwrap();
        assert!(py.starts_with("# (c) 2026 jane, shop\n\n\"\"\"views.\n\nCreated on 2026-10-10."), "{py}");
        let docker = std::fs::read_to_string(create_file(&set, &root, "Dockerfile", "Dockerfile", vars, &opts).unwrap()).unwrap();
        assert!(docker.starts_with("# (c) 2026 jane, shop\n\nFROM python:"), "{docker}");
        // JSON has no comments: no header.
        let json = std::fs::read_to_string(create_file(&set, &root, "JSON File", "data", vars, &opts).unwrap()).unwrap();
        assert_eq!(json, "{\n}\n");
        let v = file_vars(&pkg.join("models.py"), Some(&root), &copyright, "jane", now());
        assert_eq!((v["PACKAGE_NAME"].as_str(), v["PROJECT_NAME"].as_str(), v["DIR_PATH"].as_str()), ("orders.api", "shop", "orders/api"));
        // An empty template name creates an empty file (New › File); subdirectories are created.
        let empty = create_file(&set, &root, "", "notes/todo.txt", vars, &opts).unwrap();
        assert_eq!(std::fs::read_to_string(empty).unwrap(), "");
        assert!(create_file(&set, &root, "", "  ", vars, &opts).is_err());
        assert!(create_file(&set, &root, "No Such Template", "x", vars, &opts).is_err());
    }

    #[test]
    fn reformat_according_to_style_runs_the_formatter_on_python_templates() {
        let dir = TempDir::new("reformat");
        let mut store = TemplateStore::default();
        let mut t = FileTemplate::new("Messy", "py", "messy", "x=[1,2 ,3]\n", "");
        store.upsert(false, t.clone());
        t.name = "Messy Formatted".into();
        t.reformat = true;
        store.upsert(false, t);
        let set = TemplateSet::merged(&store, None);
        let opts = rustpy_format::FormatOptions::pep8();
        let copyright = rustpy_settings::CopyrightSettings::default();
        let vars = |p: &Path| file_vars(p, Some(dir.path()), &copyright, "jane", now());
        let raw = std::fs::read_to_string(create_file(&set, dir.path(), "Messy", "a", vars, &opts).unwrap()).unwrap();
        assert_eq!(raw, "x=[1,2 ,3]\n");
        let formatted = std::fs::read_to_string(create_file(&set, dir.path(), "Messy Formatted", "b", vars, &opts).unwrap()).unwrap();
        assert_eq!(formatted, "x = [1, 2, 3]\n");
    }
}
