//! New › PHP Class / Interface / Trait / Enum (the reference IDE's "Create New PHP
//! Class" dialog): name, namespace pre-filled from the PSR-4 root of the
//! target directory (with completion from the project's namespaces), file
//! name, directory following the namespace, parent class, interfaces and
//! template. Creating makes the PSR-4 directories and opens the file.

use super::*;
use crate::a11y::AccessibleCombo;
use crate::i18n::tr_static;
use rustphp_project::php::new_class::{self as nc, ClassKind, NewClassRequest};
use rustphp_semantic::php::generate;

pub(super) struct NewPhpClassState {
    pub request: NewClassRequest,
    pub interfaces: String,
    /// Directory the file goes to; follows the namespace until edited.
    pub directory: String,
    pub directory_edited: bool,
    pub file_name: String,
    pub file_name_edited: bool,
    /// Template used for the kind (defaults to the bundled one).
    pub template: String,
    /// Optional private typed property generated in the new class.
    pub field_name: String,
    pub field_type: String,
    pub suggestions: Vec<String>,
    /// Classes and interfaces of the project and `vendor`, for the parent
    /// and interfaces fields.
    pub types: Vec<nc::DeclaredType>,
    pub focused: bool,
    pub error: Option<String>,
}

/// Whether a field's completion list shows: while it has the focus, and
/// while nothing else has it (a click on a suggestion button takes the focus
/// away from the field before the click completes).
fn completion_open(ui: &egui::Ui, field: &egui::Response) -> bool {
    let id = field.id.with("completion-open");
    let focused = ui.memory(|m| m.focused());
    let open = field.has_focus()
        || (focused.is_none() && ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false)));
    ui.data_mut(|d| d.insert_temp(id, open));
    open
}

/// Class / interface names matching what is typed in a focused field, as
/// buttons in the next grid row; a click puts the qualified name in.
fn type_completion(
    ui: &mut egui::Ui,
    field: &egui::Response,
    types: &[nc::DeclaredType],
    text: &mut String,
    kinds: &[ClassKind],
) {
    if !completion_open(ui, field) {
        return;
    }
    let matches = nc::complete_type(types, text, kinds, 8);
    if matches.is_empty() {
        return;
    }
    let mut picked = None;
    ui.label("");
    ui.vertical(|ui| {
        for t in matches {
            if ui.small_button(&t.name).clicked() {
                picked = Some(t.name.clone());
            }
        }
    });
    ui.end_row();
    if let Some(name) = picked {
        *text = nc::accept_type(text, &name);
    }
}

impl IdeApp {
    /// Opens the dialog for `dir` (Project view › New › PHP Class).
    pub(super) fn open_new_php_class(&mut self, dir: PathBuf, kind: ClassKind) {
        let model = self
            .project
            .as_ref()
            .map(|p| p.tree.model())
            .unwrap_or_default();
        let namespace = model.namespace_for_dir(&dir).unwrap_or_default();
        self.dialog = Dialog::NewPhpClass(Box::new(NewPhpClassState {
            request: NewClassRequest {
                kind,
                namespace,
                ..Default::default()
            },
            interfaces: String::new(),
            directory: dir.display().to_string(),
            directory_edited: false,
            file_name: String::new(),
            file_name_edited: false,
            template: kind.template().into(),
            field_name: String::new(),
            field_type: "mixed".into(),
            suggestions: nc::namespace_suggestions(&model),
            types: nc::type_suggestions(&model, 3000),
            focused: false,
            error: None,
        }));
    }

    pub(super) fn new_php_class_dialog(
        &mut self,
        ctx: &egui::Context,
        mut st: Box<NewPhpClassState>,
    ) {
        let theme = self.theme.clone();
        let templates: Vec<String> = self
            .template_set()
            .templates
            .iter()
            .filter(|(t, _)| t.enabled && t.extension == "php")
            .map(|(t, _)| t.name.clone())
            .collect();
        let model = self
            .project
            .as_ref()
            .map(|p| p.tree.model())
            .unwrap_or_default();
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new(tr_static("Create New PHP Class"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.horizontal(|ui| {
                    for kind in ClassKind::ALL {
                        if ui
                            .selectable_label(st.request.kind == kind, tr_static(kind.label()))
                            .clicked()
                            && st.request.kind != kind
                        {
                            if st.template == st.request.kind.template() {
                                st.template = kind.template().into();
                            }
                            st.request.kind = kind;
                        }
                    }
                });
                let before_namespace = st.request.namespace.clone();
                egui::Grid::new("new_php_class_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        let label = ui.label(tr_static("Name:"));
                        let name = ui
                            .add(
                                egui::TextEdit::singleline(&mut st.request.name)
                                    .desired_width(320.0),
                            )
                            .labelled_by(label.id);
                        // Ask until the field has it: the click that opened the
                        // dialog (a menu item) can take the focus away again.
                        if !st.focused {
                            name.request_focus();
                            st.focused = name.has_focus()
                                && !ui.input(|i| {
                                    i.pointer.any_down()
                                        || i.pointer.any_released()
                                        || i.pointer.any_click()
                                });
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) && name.lost_focus() {
                            create = true;
                        }
                        ui.end_row();
                        let label = ui.label(tr_static("Namespace:"));
                        let namespace = ui
                            .add(
                                egui::TextEdit::singleline(&mut st.request.namespace)
                                    .desired_width(320.0),
                            )
                            .labelled_by(label.id);
                        ui.end_row();
                        // Namespace completion: matches of the typed text below the field.
                        if completion_open(ui, &namespace) {
                            let typed = st
                                .request
                                .namespace
                                .trim()
                                .trim_start_matches('\\')
                                .to_ascii_lowercase();
                            let matches: Vec<String> = st
                                .suggestions
                                .iter()
                                .filter(|s| {
                                    s.to_ascii_lowercase().starts_with(&typed)
                                        && s.len() > typed.len()
                                })
                                .take(8)
                                .cloned()
                                .collect();
                            if !matches.is_empty() {
                                ui.label("");
                                ui.vertical(|ui| {
                                    for suggestion in matches {
                                        if ui.small_button(&suggestion).clicked() {
                                            st.request.namespace = suggestion;
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        }
                        let label = ui.label(tr_static("File name:"));
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut st.file_name)
                                    .hint_text(st.request.file_name())
                                    .desired_width(320.0),
                            )
                            .labelled_by(label.id)
                            .changed()
                        {
                            st.file_name_edited = !st.file_name.trim().is_empty();
                        }
                        ui.end_row();
                        let label = ui.label(tr_static("Directory:"));
                        if ui
                            .add(egui::TextEdit::singleline(&mut st.directory).desired_width(320.0))
                            .labelled_by(label.id)
                            .changed()
                        {
                            st.directory_edited = true;
                        }
                        ui.end_row();
                        if matches!(st.request.kind, ClassKind::Class | ClassKind::Interface) {
                            let label =
                                ui.label(tr_static(if st.request.kind == ClassKind::Interface {
                                    "Extends:"
                                } else {
                                    "Parent class:"
                                }));
                            let field = ui
                                .add(
                                    egui::TextEdit::singleline(&mut st.request.parent)
                                        .desired_width(320.0),
                                )
                                .labelled_by(label.id);
                            ui.end_row();
                            let kinds: &[ClassKind] = if st.request.kind == ClassKind::Interface {
                                &[ClassKind::Interface]
                            } else {
                                &[ClassKind::Class]
                            };
                            type_completion(ui, &field, &st.types, &mut st.request.parent, kinds);
                        }
                        if matches!(st.request.kind, ClassKind::Class | ClassKind::Enum) {
                            let label = ui.label(tr_static("Interfaces:"));
                            let field = ui
                                .add(
                                    egui::TextEdit::singleline(&mut st.interfaces)
                                        .hint_text("Countable, \\JsonSerializable")
                                        .desired_width(320.0),
                                )
                                .labelled_by(label.id);
                            ui.end_row();
                            type_completion(
                                ui,
                                &field,
                                &st.types,
                                &mut st.interfaces,
                                &[ClassKind::Interface],
                            );
                        }
                        if st.request.kind == ClassKind::Enum {
                            let label = ui.label(tr_static("Backed type:"));
                            egui::ComboBox::from_id_salt("php_enum_backed")
                                .selected_text(if st.request.backed_type.is_empty() {
                                    tr_static("Pure enum")
                                } else {
                                    st.request.backed_type.as_str()
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut st.request.backed_type,
                                        String::new(),
                                        tr_static("Pure enum"),
                                    );
                                    ui.selectable_value(
                                        &mut st.request.backed_type,
                                        "string".into(),
                                        "string",
                                    );
                                    ui.selectable_value(
                                        &mut st.request.backed_type,
                                        "int".into(),
                                        "int",
                                    );
                                })
                                .response
                                .combo_labelled(&label);
                            ui.end_row();
                        }
                        let label = ui.label(tr_static("Template:"));
                        egui::ComboBox::from_id_salt("php_class_template")
                            .selected_text(st.template.clone())
                            .show_ui(ui, |ui| {
                                for name in &templates {
                                    ui.selectable_value(&mut st.template, name.clone(), name);
                                }
                            })
                            .response
                            .combo_labelled(&label);
                        ui.end_row();
                    });
                if st.request.kind == ClassKind::Class {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut st.request.is_abstract, tr_static("Abstract"));
                        ui.checkbox(&mut st.request.is_final, tr_static("Final"));
                    });
                    ui.label(crate::i18n::tr_static(
                        "Add a private property (optional; uses PHP Field Doc Comment)",
                    ));
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr_static("Name:"));
                        ui.text_edit_singleline(&mut st.field_name)
                            .on_hover_text(crate::i18n::tr_static("Without the $ prefix"));
                        ui.label(crate::i18n::tr_static("Type:"));
                        ui.text_edit_singleline(&mut st.field_type);
                    });
                }
                if let Some(e) = &st.error {
                    ui.colored_label(theme.error, e);
                }
                ui.horizontal(|ui| {
                    create |= ui.button(tr_static("OK")).clicked();
                    cancel = ui.button(tr_static("Cancel")).clicked();
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                if st.request.namespace != before_namespace && !st.directory_edited {
                    if let Some(dir) = nc::directory_for_namespace(&model, &st.request.namespace) {
                        st.directory = dir.display().to_string();
                    }
                }
            });
        if create {
            match self.create_php_class(&st) {
                Ok(()) => {
                    self.focus_editor = true;
                    return;
                }
                Err(e) => st.error = Some(e),
            }
        }
        if open && !cancel {
            self.dialog = Dialog::NewPhpClass(st);
        } else {
            self.focus_editor = true;
        }
    }

    pub(super) fn create_php_class(&mut self, st: &NewPhpClassState) -> Result<(), String> {
        let mut request = st.request.clone();
        request.interfaces = nc::split_names(&st.interfaces);
        request.validate()?;
        let field = if request.kind == ClassKind::Class && !st.field_name.trim().is_empty() {
            let name = st.field_name.trim();
            let ty = st.field_type.trim();
            if !nc::is_identifier(name) {
                return Err("Enter a valid property name without $".into());
            }
            if !generate::valid_new_field_type(ty) {
                return Err("Enter a valid PHP property type".into());
            }
            Some((name, ty))
        } else {
            None
        };
        let dir = PathBuf::from(st.directory.trim());
        if !dir.is_absolute() {
            return Err("Choose an absolute directory".into());
        }
        if let Some(project) = &self.project {
            if dir
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                return Err("The directory must be inside the project".into());
            }
            let existing = dir
                .ancestors()
                .find(|path| path.exists())
                .ok_or("Invalid directory")?;
            let real_directory = existing
                .canonicalize_plain()
                .map_err(|e| format!("Cannot resolve {}: {e}", existing.display()))?;
            let real_root = project
                .root
                .canonicalize_plain()
                .map_err(|e| format!("Cannot resolve {}: {e}", project.root.display()))?;
            if !real_directory.starts_with(real_root) {
                return Err("The directory must be inside the project".into());
            }
        }
        let file_name = if st.file_name_edited && !st.file_name.trim().is_empty() {
            st.file_name.trim().to_string()
        } else {
            request.file_name()
        };
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let created = self.create_from_template_with(
            &dir,
            &st.template,
            &file_name,
            &request.template_vars(),
        )?;
        let path = created.path.clone();
        if let Some(p) = &mut self.project {
            p.tree.invalidate_all();
            for ancestor in dir.ancestors().take_while(|a| a.starts_with(&p.root)) {
                p.tree.expanded.insert(ancestor.to_path_buf());
            }
        }
        self.open_file(&path);
        if request.kind == ClassKind::Class {
            let set = self.template_set();
            let render = |name: &str, vars: &[(&str, String)]| {
                let template = set.include(name)?;
                let vars = vars
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect();
                Some(set.render(template, &vars))
            };
            if let Some(i) = self
                .tabs
                .iter()
                .position(|tab| tab.state.path.as_deref() == Some(path.as_path()))
            {
                let text = self.tabs[i].state.doc.text();
                let options = self.edit_options_for(i);
                let unit = if options.use_tabs {
                    "\t".to_string()
                } else {
                    " ".repeat(options.indent_size.max(1))
                };
                if let Some(edits) = generate::new_class_declarations(
                    &text,
                    request.name.trim(),
                    &unit,
                    field,
                    &render,
                ) {
                    self.tabs[i]
                        .state
                        .apply_text_edits(edits, "Generate PHP class declarations");
                }
            }
        }
        self.vcs_file_created(&path);
        self.start_file_template_fields(&created);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_class_renders_project_doc_overrides_and_undoes_both_declarations() {
        use rustphp_templates::file::{self as ft, FileTemplate, TemplateStore};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"autoload":{"psr-4":{"Shop\\":"src/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        let mut store = TemplateStore::default();
        store.upsert(
            true,
            FileTemplate::new(
                "PHP Class Doc Comment",
                "php",
                "",
                "/** Class ${NAME} in ${NAMESPACE} */",
                "",
            ),
        );
        store.upsert(
            true,
            FileTemplate::new(
                "PHP Field Doc Comment",
                "php",
                "",
                "/** ${TYPE_HINT} ${FIELD_NAME} on ${NAME} in ${NAMESPACE} */",
                "",
            ),
        );
        ft::save_store(&ft::project_store_path(&root), &store).unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_project(&root);
        app.open_new_php_class(root.join("src"), ClassKind::Class);
        let Dialog::NewPhpClass(mut st) = std::mem::replace(&mut app.dialog, Dialog::None) else {
            panic!("new-class dialog not open");
        };
        st.request.name = "Item".into();
        st.field_name = "sku".into();
        st.field_type = "?string".into();
        app.create_php_class(&st).unwrap();
        let path = root.join("src/Item.php");
        let i = app
            .tabs
            .iter()
            .position(|tab| tab.state.path.as_deref() == Some(path.as_path()))
            .unwrap();
        let result = app.tabs[i].state.doc.text();
        assert!(
            result.contains("/** Class Item in Shop */\nclass Item"),
            "{result}"
        );
        assert!(
            result.contains("    /** ?string sku on Item in Shop */\n    private ?string $sku;"),
            "{result}"
        );
        assert!(
            rustphp_syntax::php::parse(&result).errors().is_empty(),
            "{result}"
        );
        assert!(app.tabs[i].state.undo());
        let original = app.tabs[i].state.doc.text();
        assert!(!original.contains("private ?string $sku;"));
        assert!(!original.contains("/** Class Item in Shop */"));

        st.request.name = "Invalid".into();
        st.field_type = "string; public $injected".into();
        assert!(app.create_php_class(&st).is_err());
        assert!(!root.join("src/Invalid.php").exists());
    }

    #[test]
    fn new_php_class_creates_the_psr4_file_and_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("src/Http")).unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_project(&root);
        app.open_new_php_class(root.join("src/Http"), ClassKind::Class);
        let Dialog::NewPhpClass(mut st) = std::mem::replace(&mut app.dialog, Dialog::None) else {
            panic!("dialog not open");
        };
        assert_eq!(st.request.namespace, "App\\Http");
        assert!(st.suggestions.contains(&"App\\Http".to_string()));
        st.request.name = "OrderController".into();
        // A deeper namespace moves the file to the matching PSR-4 directory.
        st.request.namespace = "App\\Http\\Controllers".into();
        st.directory = root.join("src/Http/Controllers").display().to_string();
        st.request.parent = "Controller".into();
        st.interfaces = "Countable".into();
        st.request.is_final = true;
        app.create_php_class(&st).unwrap();
        let path = root.join("src/Http/Controllers/OrderController.php");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("namespace App\\Http\\Controllers;"), "{text}");
        assert!(
            text.contains("final class OrderController extends Controller implements Countable"),
            "{text}"
        );
        assert!(app
            .tabs
            .iter()
            .any(|tab| tab.state.path.as_deref() == Some(path.as_path())));
        // The plain New › PHP File flow also fills NAMESPACE.
        let created = app
            .create_from_template(&root.join("src/Http"), "PHP Interface", "Repo")
            .unwrap();
        let text = std::fs::read_to_string(created.path).unwrap();
        assert!(
            text.contains("namespace App\\Http;\n\ninterface Repo"),
            "{text}"
        );
        // An invalid name is refused.
        st.request.name = "class".into();
        assert!(app.create_php_class(&st).is_err());

        for (kind, name, declaration) in [
            (
                ClassKind::Interface,
                "Repository",
                "interface Repository extends BaseRepository",
            ),
            (ClassKind::Trait, "TracksChanges", "trait TracksChanges"),
            (
                ClassKind::Enum,
                "Status",
                "enum Status: string implements Countable",
            ),
        ] {
            app.open_new_php_class(root.join("src/Http"), kind);
            let Dialog::NewPhpClass(mut state) = std::mem::replace(&mut app.dialog, Dialog::None)
            else {
                panic!("{kind:?} dialog not open");
            };
            assert_eq!(state.template, kind.template());
            assert_eq!(state.request.namespace, "App\\Http");
            state.request.name = name.into();
            if kind == ClassKind::Interface {
                state.request.parent = "BaseRepository".into();
            }
            if kind == ClassKind::Enum {
                state.request.backed_type = "string".into();
                state.interfaces = "Countable".into();
            }
            app.create_php_class(&state).unwrap();
            let path = root.join(format!("src/Http/{name}.php"));
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("namespace App\\Http;"), "{text}");
            assert!(text.contains(declaration), "{text}");
            assert!(app
                .tabs
                .iter()
                .any(|tab| tab.state.path.as_deref() == Some(path.as_path())));
        }

        st.request.name = "Escaped".into();
        st.directory = root.join("src/../outside").display().to_string();
        assert!(
            app.create_php_class(&st).is_err(),
            "parent traversal is not a project directory"
        );
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join("src/linked")).unwrap();
            st.directory = root.join("src/linked").display().to_string();
            assert!(
                app.create_php_class(&st).is_err(),
                "a symlink cannot leave the project"
            );
            assert!(!outside.path().join("Escaped.php").exists());
        }
    }
}
