//! Native PHP refactorings in PHP editors (roadmap §2.9 / P4): Rename
//! (Shift+F6), Extract Variable / Constant / Field / Method, Inline, Move,
//! Change Signature, Pull Members Up / Push Members Down, Safe Delete,
//! Introduce Parameter, Extract Interface / Superclass / Trait and the
//! Refactor This chooser (Make Static, Copy Class, constructor promotion,
//! Inline Field). The plans come
//! from `rustphp_refactor::php`; the dialog previews them in the shared
//! refactoring preview or applies them as one undoable change. Native is the
//! default PHP engine; the language server keeps its own panel.
use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_refactor::php::{
    self as php_refactor, change_signature::ParamSpec, extract::FieldInit, rename::RenameOptions,
    PhpRefactoring, PhpWorkspace, Psr4Root,
};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::collections::BTreeMap;

#[path = "php_blade_refactor_ui.rs"]
mod blade_views;

#[path = "php_move_ui.rs"]
mod move_ui;
#[path = "php_signature_ui.rs"]
mod signature_table;

/// The semantic database, editable files and PSR-4 roots of the project.
pub(super) struct PhpProjectModel {
    db: Arc<PhpDb>,
    files: Vec<PathBuf>,
    roots: Vec<Psr4Root>,
}

impl PhpProjectModel {
    pub(super) fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &self.roots,
        }
    }
}

fn merge_configured_psr4_roots(roots: &mut Vec<Psr4Root>, model: &rustphp_project::ProjectModel) {
    for dir in model.source_roots.iter().chain(&model.test_roots) {
        let Some(prefix) = model.package_prefixes.get(dir) else {
            continue;
        };
        if let Some(root) = roots.iter_mut().find(|root| root.dir == *dir) {
            root.prefix = prefix.trim_matches('\\').to_string();
        } else {
            roots.push(Psr4Root {
                prefix: prefix.trim_matches('\\').to_string(),
                dir: dir.clone(),
            });
        }
    }
}

fn walk_php(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 24 || out.len() > 20_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if p.is_dir() {
            if !matches!(
                name.as_str(),
                "vendor" | "node_modules" | ".git" | ".rustphp" | ".idea"
            ) {
                walk_php(&p, out, depth + 1);
            }
        } else if p.extension().is_some_and(|e| e == "php") {
            out.push(p);
        }
    }
}

/// What the PHP refactoring dialog does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PhpRefactorKind {
    Rename(Box<php_refactor::rename::RenameTarget>),
    ExtractVariable,
    ExtractConstant,
    ExtractField(FieldInit),
    ExtractMethod,
    Move(move_ui::Kind),
    ChangeSignature,
    PullUp,
    PushDown,
    /// Safe Delete with usages: confirm deleting anyway.
    SafeDelete,
    MakeStatic,
    ClosureToMethod,
    EncapsulateField,
    CopyClass,
    IntroduceParameter,
    ExtractType(php_refactor::other::ExtractKind),
    /// Refactor This: the list of PHP refactorings at the caret.
    Chooser,
}

pub(super) struct PhpRefactorState {
    pub kind: PhpRefactorKind,
    pub path: PathBuf,
    pub offset: TextSize,
    pub selection: TextRange,
    pub name: String,
    /// Auxiliary refactoring input (legacy signature lines remain accepted).
    pub params: String,
    pub signature_rows: Option<signature_table::ParameterTable>,
    pub return_type: String,
    pub options: RenameOptions,
    pub replace_all: bool,
    pub flag: bool,
    pub error: Option<String>,
    pub focused: bool,
    pub rename_inputs: Option<BTreeMap<PathBuf, Option<String>>>,
}

impl IdeApp {
    /// The project model for PHP refactorings: the shared PHP database over
    /// the index ([`IdeApp::php_db`]), or a scan of the project while there is
    /// no index, with open PHP editors as overlays.
    pub(super) fn php_project_model(&mut self) -> Option<PhpProjectModel> {
        let root = self.project.as_ref().map(|p| p.root.clone());
        let (db, files, roots) = match self.php_index.current_for(root.as_deref()) {
            Some(build) => {
                let files: Vec<PathBuf> = build
                    .index
                    .files()
                    .iter()
                    .filter(|f| matches!(f.origin, rustphp_index::php::PhpOrigin::Project))
                    .map(|f| f.path.clone())
                    .collect();
                let roots: Vec<Psr4Root> = build
                    .plan
                    .rules
                    .iter()
                    .filter(|r| {
                        !r.psr0
                            && root.as_ref().is_none_or(|root| {
                                r.dir.starts_with(root)
                                    && !r.dir.components().any(|c| c.as_os_str() == "vendor")
                            })
                    })
                    .map(|r| Psr4Root {
                        prefix: r.prefix.clone(),
                        dir: r.dir.clone(),
                    })
                    .collect();
                (self.php_db(), files, roots)
            }
            None => {
                let root = root.clone()?;
                let mut files = Vec::new();
                walk_php(&root, &mut files, 0);
                let source = MemorySource::new();
                for f in &files {
                    if let Ok(text) = std::fs::read_to_string(f) {
                        source.insert(f.clone(), &text);
                    }
                }
                let roots = rustphp_project::php::composer_autoload::ComposerAutoload::load(&root)
                    .map(|a| {
                        a.psr4
                            .into_iter()
                            .map(|r| Psr4Root {
                                prefix: r.prefix,
                                dir: r.path,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (Arc::new(PhpDb::new(Arc::new(source))), files, roots)
            }
        };
        db.set_model_helper_policy(self.php_model_helper_policy());
        // Explicit source/test-root properties override Composer's mapping for
        // that directory, while unrelated Composer roots stay available.
        let mut roots = roots;
        if let Some(project) = &self.project {
            merge_configured_psr4_roots(&mut roots, &project.tree.model());
        }
        let mut files = files;
        for tab in &self.tabs {
            if tab.state.language != Language::Php {
                continue;
            }
            let Some(path) = &tab.state.path else {
                continue;
            };
            db.set_overlay(path.clone(), &tab.state.doc.text());
            if !files.contains(path) && root.as_ref().is_some_and(|r| path.starts_with(r)) {
                files.push(path.clone());
            }
        }
        Some(PhpProjectModel { db, files, roots })
    }

    fn php_refactor_context(&mut self) -> Option<(usize, PathBuf, TextSize, TextRange)> {
        let index = self.php_editor_tab()?;
        let tab = &self.tabs[index];
        let Some(path) = tab.state.path.clone() else {
            self.set_status("Save the file before refactoring");
            return None;
        };
        let caret = tab.state.primary();
        Some((index, path, caret.head(), caret.range()))
    }

    /// Routes refactoring actions in PHP editors to the native engine.
    /// Returns whether the action was handled.
    pub(super) fn php_refactor_action(&mut self, action: Action) -> bool {
        if action == Action::Rename {
            return self.php_mapped_rename_action();
        }
        if !matches!(
            action,
            Action::Rename
                | Action::ExtractVariable
                | Action::ExtractConstant
                | Action::ExtractField
                | Action::ExtractMethod
                | Action::Inline
                | Action::MoveRefactoring
                | Action::ChangeSignature
                | Action::PullMembersUp
                | Action::PushMembersDown
                | Action::SafeDelete
                | Action::ExtractParameter
                | Action::ExtractSuperclass
        ) {
            return false;
        }
        let Some((index, path, offset, selection)) = self.php_refactor_context() else {
            return self.php_editor_tab().is_some();
        };
        let Some(model) = self.php_project_model() else {
            self.set_status("Open a project to refactor PHP code");
            return true;
        };
        let text = self.tabs[index].state.doc.text();
        let base = PhpRefactorState {
            kind: PhpRefactorKind::ExtractVariable,
            path: path.clone(),
            offset,
            selection,
            name: String::new(),
            params: String::new(),
            signature_rows: None,
            return_type: String::new(),
            options: RenameOptions::default(),
            replace_all: true,
            flag: false,
            error: None,
            focused: false,
            rename_inputs: None,
        };
        // Shift+F6 during an in-place rename: the dialog with the typed name.
        if action == Action::Rename && self.inplace_rename_in(index) {
            if let Some(mut sess) = self.inplace_rename.take() {
                let typed = sess.revert(&mut self.tabs[index].state);
                if let Some(target) =
                    php_refactor::rename::rename_target(&model.ws(), &path, offset)
                {
                    self.dialog = Dialog::PhpRefactor(Box::new(PhpRefactorState {
                        name: if typed.trim().is_empty() {
                            target.old_name.clone()
                        } else {
                            format!("${}", typed.trim_start_matches('$'))
                        },
                        kind: PhpRefactorKind::Rename(Box::new(target)),
                        ..base
                    }));
                }
                return true;
            }
        }
        let state = match action {
            Action::Rename => match php_refactor::rename::rename_target(&model.ws(), &path, offset)
            {
                Some(target)
                    if self.settings.refactoring.rename_in_place
                        && self.settings.refactoring.rename_variables_in_place
                        && matches!(
                            &target.symbol,
                            php_refactor::occurrences::Symbol::Variable { param_of: None, .. }
                        ) =>
                {
                    // Local variables rename in place (every occurrence is in this file).
                    let ranges: Vec<TextRange> = php_refactor::occurrences::occurrences(
                        &model.ws(),
                        &target.symbol,
                        Default::default(),
                    )
                    .into_iter()
                    .filter(|o| o.path == path)
                    .map(|o| {
                        let start = o.range.start()
                            + TextSize::from(u32::from(text[o.range].starts_with('$')));
                        TextRange::new(start, o.range.end())
                    })
                    .collect();
                    let old = target.old_name.trim_start_matches('$').to_string();
                    self.start_inplace_rename(
                        index,
                        ranges,
                        offset,
                        inplace_rename::InplaceKind::Rename,
                        inplace_rename::RenameCheck::identifier_only(&old),
                    );
                    return true;
                }
                Some(target) => PhpRefactorState {
                    name: target.old_name.clone(),
                    kind: PhpRefactorKind::Rename(Box::new(target)),
                    ..base
                },
                None => {
                    self.set_status(
                        "Nothing to rename here (library code or no symbol at the caret)",
                    );
                    return true;
                }
            },
            Action::ExtractVariable
            | Action::ExtractConstant
            | Action::ExtractField
            | Action::ExtractMethod => {
                let suggestion = suggest_name(&text, selection, action);
                let kind = match action {
                    Action::ExtractVariable => PhpRefactorKind::ExtractVariable,
                    Action::ExtractConstant => PhpRefactorKind::ExtractConstant,
                    Action::ExtractField => PhpRefactorKind::ExtractField(FieldInit::CurrentMethod),
                    _ => PhpRefactorKind::ExtractMethod,
                };
                if action == Action::ExtractMethod && selection.is_empty() {
                    self.set_status("Select the statements or the expression to extract");
                    return true;
                }
                // Extract Variable happens in place: the expression is replaced
                // right away and the new name is edited inline (Enter finishes).
                if action == Action::ExtractVariable
                    && self.settings.refactoring.rename_in_place
                    && !self.settings.refactoring.preview_refactoring
                    && !selection.is_empty()
                    && self.php_extract_variable_in_place(
                        index,
                        &path,
                        &text,
                        selection,
                        &suggestion,
                    )
                {
                    return true;
                }
                PhpRefactorState {
                    kind,
                    name: suggestion,
                    replace_all: action != Action::ExtractMethod,
                    ..base
                }
            }
            Action::Inline => {
                self.php_inline(&model, &path, &text, offset);
                return true;
            }
            Action::MoveRefactoring => {
                let (kind, name, destination) = match move_ui::defaults(&model.ws(), &path, offset)
                {
                    Ok(values) => values,
                    Err(error) => {
                        self.set_status(error);
                        return true;
                    }
                };
                PhpRefactorState {
                    kind: PhpRefactorKind::Move(kind),
                    name,
                    params: destination,
                    flag: kind == move_ui::Kind::Instance,
                    ..base
                }
            }
            Action::ChangeSignature => {
                match php_refactor::change_signature::signature_at(&model.ws(), &path, offset) {
                    Some(sig) => PhpRefactorState {
                        kind: PhpRefactorKind::ChangeSignature,
                        name: sig.name.clone(),
                        params: sig
                            .params
                            .iter()
                            .map(|p| {
                                let mut s = String::new();
                                if !p.ty.is_empty() {
                                    s.push_str(&p.ty);
                                    s.push(' ');
                                }
                                if p.by_ref {
                                    s.push('&');
                                }
                                if p.variadic {
                                    s.push_str("...");
                                }
                                s.push('$');
                                s.push_str(&p.name);
                                if !p.default.is_empty() {
                                    s.push_str(" = ");
                                    s.push_str(&p.default);
                                }
                                s
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                        signature_rows: Some(signature_table::ParameterTable::new(
                            sig.params.clone(),
                        )),
                        return_type: sig.return_type.clone(),
                        ..base
                    },
                    None => {
                        self.set_status("Place the caret on a function or method");
                        return true;
                    }
                }
            }
            Action::PullMembersUp => {
                let parent = model
                    .db
                    .file_model(&path)
                    .and_then(|m| {
                        m.classes
                            .iter()
                            .find(|c| c.location.range.start() <= offset)
                            .and_then(|c| {
                                c.parent.clone().or_else(|| c.interfaces.first().cloned())
                            })
                    })
                    .unwrap_or_default();
                let member = rustphp_syntax::php::query::significant_token_at(
                    &rustphp_syntax::php::parse(&text).syntax_node(),
                    offset,
                )
                .and_then(|t| {
                    t.parent_ancestors().find(|a| {
                        matches!(
                            a.kind().node(),
                            Some(
                                rustphp_syntax::php::PhpNodeKind::MethodDecl
                                    | rustphp_syntax::php::PhpNodeKind::PropertyDecl
                                    | rustphp_syntax::php::PhpNodeKind::ClassConstDecl
                            )
                        )
                    })
                })
                .map(|m| php_refactor::members::member_name(&m))
                .unwrap_or_default();
                PhpRefactorState {
                    kind: PhpRefactorKind::PullUp,
                    name: parent,
                    params: member,
                    ..base
                }
            }
            Action::PushMembersDown => PhpRefactorState {
                kind: PhpRefactorKind::PushDown,
                flag: false,
                ..base
            },
            Action::SafeDelete => {
                match php_refactor::other::safe_delete(&model.ws(), &path, offset, false) {
                    Ok(plan) => {
                        self.php_show_plan(plan, self.settings.refactoring.preview_refactoring);
                        return true;
                    }
                    Err(e) if e.contains("usage") => PhpRefactorState {
                        kind: PhpRefactorKind::SafeDelete,
                        error: Some(e),
                        ..base
                    },
                    Err(e) => {
                        self.set_status(format!("Cannot delete: {e}"));
                        return true;
                    }
                }
            }
            Action::ExtractParameter => PhpRefactorState {
                kind: PhpRefactorKind::IntroduceParameter,
                name: suggest_name(&text, selection, Action::ExtractVariable),
                ..base
            },
            Action::ExtractSuperclass => PhpRefactorState {
                kind: PhpRefactorKind::ExtractType(php_refactor::other::ExtractKind::Superclass),
                name: "AbstractBase".into(),
                ..base
            },

            _ => return false,
        };
        self.dialog = Dialog::PhpRefactor(Box::new(state));
        true
    }

    /// Applies Extract Variable with `name` and starts an in-place session on
    /// the introduced name. `false` when the plan fails or touches other files.
    fn php_extract_variable_in_place(
        &mut self,
        index: usize,
        path: &Path,
        text: &str,
        selection: TextRange,
        name: &str,
    ) -> bool {
        let Ok(plan) = php_refactor::extract::extract_variable(path, text, selection, name, true)
        else {
            return false;
        };
        let name = name.trim_start_matches('$');
        let mut edits = match plan.ops.as_slice() {
            [php_refactor::FileOp::Edit(p, edits)] if p == path => edits.clone(),
            _ => return false,
        };
        edits.sort_by_key(|(r, _)| r.start());
        let ranges = introduced_name_ranges(&edits, name);
        if ranges.is_empty() {
            return false;
        }
        let title = plan.title.clone();
        self.snapshot(index, &format!("Before {title}"));
        self.finish_inplace_rename();
        let transaction = self.tabs[index].state.begin_transaction(&title).ok();
        self.tabs[index].state.apply_text_edits(edits, &title);
        let at = ranges[0].start();
        self.start_inplace_rename_transaction(
            index,
            ranges,
            at,
            inplace_rename::InplaceKind::Introduced(title),
            inplace_rename::RenameCheck::identifier_only(name),
            transaction,
        );
        self.focus_editor = true;
        true
    }

    /// The PHP refactorings chooser (Refactor This › More PHP Refactorings…),
    /// or straight to Extract Interface / Superclass / Trait.
    pub(super) fn php_refactor_chooser(&mut self, extract_type: bool) {
        let Some((_, path, offset, selection)) = self.php_refactor_context() else {
            return;
        };
        let kind = if extract_type {
            PhpRefactorKind::ExtractType(php_refactor::other::ExtractKind::Interface)
        } else {
            PhpRefactorKind::Chooser
        };
        self.dialog = Dialog::PhpRefactor(Box::new(PhpRefactorState {
            kind,
            path,
            offset,
            selection,
            name: if extract_type {
                "ExtractedInterface".into()
            } else {
                String::new()
            },
            params: String::new(),
            signature_rows: None,
            return_type: String::new(),
            options: RenameOptions::default(),
            replace_all: true,
            flag: false,
            error: None,
            focused: false,
            rename_inputs: None,
        }));
    }

    fn php_inline(&mut self, model: &PhpProjectModel, path: &Path, text: &str, offset: TextSize) {
        let token_is_variable = rustphp_syntax::php::query::significant_token_at(
            &rustphp_syntax::php::parse(text).syntax_node(),
            offset,
        )
        .is_some_and(|t| t.kind() == rustphp_syntax::php::PhpTokenKind::Variable);
        let ws = model.ws();
        let plan = if token_is_variable {
            php_refactor::inline::inline_variable(path, text, offset)
                .or_else(|e| php_refactor::other::inline_field(&ws, path, offset).map_err(|_| e))
        } else {
            php_refactor::inline::inline_constant(&ws, path, offset)
                .or_else(|_| php_refactor::inline::inline_method(&ws, path, offset, false))
                .or_else(|e| php_refactor::other::inline_field(&ws, path, offset).map_err(|_| e))
        };
        match plan {
            Ok(r) => self.php_show_plan(r, true),
            Err(e) => self.set_status(format!("Cannot inline: {e}")),
        }
    }

    fn php_show_plan(&mut self, r: PhpRefactoring, preview: bool) {
        if !r.warnings.is_empty() {
            self.set_status(r.warnings.join("; "));
        }
        if preview {
            self.preview_file_ops(r.ops, &r.title);
        } else {
            let errors = self.apply_file_ops_atomically(r.ops, &r.title);
            if errors.is_empty() && r.warnings.is_empty() {
                self.set_status(r.title.clone());
            }
        }
    }

    fn php_show_plan_with_inputs(
        &mut self,
        r: PhpRefactoring,
        preview: bool,
        inputs: BTreeMap<PathBuf, Option<String>>,
    ) {
        if inputs.is_empty() {
            self.php_show_plan(r, preview);
            return;
        }
        if !r.warnings.is_empty() {
            self.set_status(r.warnings.join("; "));
        }
        if preview {
            self.preview_file_ops_with_inputs(r.ops, &r.title, &inputs);
        } else {
            let errors = self.apply_file_ops_atomically_with_inputs(r.ops, &r.title, &inputs);
            if errors.is_empty() && r.warnings.is_empty() {
                self.set_status(r.title);
            }
        }
    }

    fn php_plan_checked(
        &mut self,
        st: &PhpRefactorState,
    ) -> Result<(PhpRefactoring, BTreeMap<PathBuf, Option<String>>), String> {
        if matches!(st.kind, PhpRefactorKind::Rename(_)) {
            let checked = self.php_mapped_rename_plan(st)?;
            return Ok((checked.plan, checked.inputs));
        }
        if !matches!(st.kind, PhpRefactorKind::Move(move_ui::Kind::Global)) {
            return self.php_plan(st).map(|plan| (plan, BTreeMap::new()));
        }
        let model = self.php_project_model().ok_or("No project")?;
        let destination = move_ui::destination(
            st,
            self.project.as_ref().map(|project| project.root.as_path()),
        )?;
        // Composer is part of the move transaction. Plan against its unsaved
        // editor text so the captured input guard checks the same document.
        for tab in &self.tabs {
            if let Some(path) = tab.state.path.as_ref().filter(|path| {
                path.file_name().is_some_and(|name| name == "composer.json")
                    && self
                        .project
                        .as_ref()
                        .is_none_or(|project| path.starts_with(&project.root))
            }) {
                model.db.set_overlay(path.clone(), &tab.state.doc.text());
            }
        }
        let checked = php_refactor::movement::move_global_symbol_checked(
            &model.ws(),
            &st.path,
            st.offset,
            &st.name,
            &destination,
        )?;
        Ok((checked.plan, checked.inputs))
    }

    fn php_plan(&mut self, st: &PhpRefactorState) -> Result<PhpRefactoring, String> {
        let model = self.php_project_model().ok_or("No project")?;
        let ws = model.ws();
        let text = self
            .tabs
            .iter()
            .find(|t| t.state.path.as_deref() == Some(st.path.as_path()))
            .map(|t| t.state.doc.text())
            .ok_or("The editor was closed")?;
        match &st.kind {
            PhpRefactorKind::Rename(_) => {
                self.php_mapped_rename_plan(st).map(|checked| checked.plan)
            }
            PhpRefactorKind::ExtractVariable => php_refactor::extract::extract_variable(
                &st.path,
                &text,
                st.selection,
                &st.name,
                st.replace_all,
            ),
            PhpRefactorKind::ExtractConstant => php_refactor::extract::extract_constant(
                &st.path,
                &text,
                st.selection,
                &st.name,
                st.replace_all,
            ),
            PhpRefactorKind::ExtractField(init) => {
                php_refactor::extract::extract_field(&st.path, &text, st.selection, &st.name, *init)
            }
            PhpRefactorKind::ExtractMethod => {
                use php_refactor::extract::{
                    DuplicateStrategy, ExtractMethodOptions, MethodKind, OutputStrategy,
                };
                let options = ExtractMethodOptions {
                    outputs: if st.flag {
                        OutputStrategy::ByReference
                    } else {
                        OutputStrategy::ReturnValues
                    },
                    duplicates: if st.replace_all {
                        DuplicateStrategy::Renamed
                    } else {
                        DuplicateStrategy::None
                    },
                    method_kind: match st.params.as_str() {
                        "static" => MethodKind::Static,
                        "instance" => MethodKind::Instance,
                        _ => MethodKind::Auto,
                    },
                };
                php_refactor::extract::extract_method_with_options(
                    &st.path,
                    &text,
                    st.selection,
                    &st.name,
                    options,
                )
            }
            PhpRefactorKind::Move(kind) => move_ui::plan(
                *kind,
                &ws,
                st,
                self.project.as_ref().map(|project| project.root.as_path()),
            ),
            PhpRefactorKind::ChangeSignature => {
                let current =
                    php_refactor::change_signature::signature_at(&ws, &st.path, st.offset)
                        .ok_or("The function was not found")?;
                let params = match &st.signature_rows {
                    Some(table) => table.parameters(&current.params)?,
                    None => parse_param_lines(&st.params, &current.params)?,
                };
                php_refactor::change_signature::change_signature(
                    &ws,
                    &st.path,
                    st.offset,
                    &st.name,
                    &params,
                    &st.return_type,
                )
            }
            PhpRefactorKind::PullUp => {
                let names: Vec<String> = st
                    .params
                    .split([',', ' ', '\n'])
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from)
                    .collect();
                php_refactor::other::pull_up_members(
                    &ws,
                    &st.path,
                    &names,
                    st.name.trim().trim_start_matches('\\'),
                    st.flag,
                )
            }
            PhpRefactorKind::SafeDelete => {
                php_refactor::other::safe_delete(&ws, &st.path, st.offset, true)
            }
            PhpRefactorKind::MakeStatic => {
                php_refactor::other::make_static(&ws, &st.path, st.offset, &st.name)
            }
            PhpRefactorKind::ClosureToMethod => {
                php_refactor::other::closure_to_method(&ws, &st.path, st.offset, &st.name)
            }
            PhpRefactorKind::EncapsulateField => php_refactor::other::encapsulate_field(
                &ws,
                &st.path,
                st.offset,
                &php_refactor::other::EncapsulateFieldOptions {
                    getter_name: st.name.clone(),
                    setter_name: st.params.clone(),
                    visibility: match st.return_type.as_str() {
                        "public" => rustphp_semantic::php::model::Visibility::Public,
                        "protected" => rustphp_semantic::php::model::Visibility::Protected,
                        _ => rustphp_semantic::php::model::Visibility::Private,
                    },
                },
            ),
            PhpRefactorKind::CopyClass => {
                let ns = st.params.trim();
                php_refactor::other::copy_class(
                    &ws,
                    &st.path,
                    st.offset,
                    st.name.trim(),
                    (!ns.is_empty()).then_some(ns),
                )
            }
            PhpRefactorKind::IntroduceParameter => php_refactor::other::introduce_parameter(
                &ws,
                &st.path,
                st.selection,
                &st.name,
                st.flag,
            ),
            PhpRefactorKind::ExtractType(what) => {
                let names: Vec<String> = st
                    .params
                    .split([',', ' ', '\n'])
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from)
                    .collect();
                php_refactor::other::extract_type_with_options(
                    &ws,
                    &st.path,
                    st.offset,
                    st.name.trim(),
                    *what,
                    &names,
                    &php_refactor::other::ExtractTypeOptions {
                        use_interface_where_possible: st.flag
                            && *what == php_refactor::other::ExtractKind::Interface,
                        concrete_superclass: !st.replace_all
                            && *what == php_refactor::other::ExtractKind::Superclass,
                    },
                )
            }
            PhpRefactorKind::Chooser if st.params == "inline-field" => {
                php_refactor::other::inline_field(&ws, &st.path, st.offset)
            }
            PhpRefactorKind::Chooser if st.flag => {
                php_refactor::other::promote_constructor_properties(&st.path, &text, st.offset)
            }
            PhpRefactorKind::Chooser => Err("Choose a refactoring".into()),
            PhpRefactorKind::PushDown => {
                php_refactor::members::push_down(&ws, &st.path, st.offset, st.flag)
            }
        }
    }

    pub(super) fn php_refactor_dialog(
        &mut self,
        ctx: &egui::Context,
        mut st: Box<PhpRefactorState>,
    ) {
        let mut open = true;
        let mut run: Option<bool> = None;
        let mut cancel = false;
        let title = match &st.kind {
            PhpRefactorKind::Rename(t) => {
                crate::i18n::tr_fmt("Rename {kind}", &[("kind", &crate::i18n::tr(t.what))])
            }
            PhpRefactorKind::ExtractVariable => crate::i18n::tr_static("Extract Variable").into(),
            PhpRefactorKind::ExtractConstant => crate::i18n::tr_static("Extract Constant").into(),
            PhpRefactorKind::ExtractField(_) => crate::i18n::tr_static("Extract Field").into(),
            PhpRefactorKind::ExtractMethod => crate::i18n::tr_static("Extract Method").into(),
            PhpRefactorKind::Move(kind) => crate::i18n::tr_static(kind.title()).into(),
            PhpRefactorKind::ChangeSignature => crate::i18n::tr_static("Change Signature").into(),
            PhpRefactorKind::PullUp => crate::i18n::tr_static("Pull Members Up").into(),
            PhpRefactorKind::PushDown => crate::i18n::tr_static("Push Members Down").into(),
            PhpRefactorKind::SafeDelete => crate::i18n::tr_static("Safe Delete").into(),
            PhpRefactorKind::MakeStatic => crate::i18n::tr_static("Make Static").into(),
            PhpRefactorKind::ClosureToMethod => {
                crate::i18n::tr_static("Convert Closure to Method").into()
            }
            PhpRefactorKind::EncapsulateField => crate::i18n::tr_static("Encapsulate Field").into(),
            PhpRefactorKind::CopyClass => crate::i18n::tr_static("Copy Class").into(),
            PhpRefactorKind::IntroduceParameter => {
                crate::i18n::tr_static("Introduce Parameter").into()
            }
            PhpRefactorKind::ExtractType(_) => {
                crate::i18n::tr_static("Extract Interface / Superclass / Trait").into()
            }
            PhpRefactorKind::Chooser => crate::i18n::tr_static("Refactor This").into(),
        };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.set_min_width(420.0);
                let label = match &st.kind {
                    PhpRefactorKind::Rename(t) => crate::i18n::tr_fmt("Rename {kind} '{name}' and its usages to:", &[("kind", &crate::i18n::tr(t.what)), ("name", &t.old_name)]),
                    PhpRefactorKind::Move(kind) => crate::i18n::tr_static(kind.prompt()).into(),
                    PhpRefactorKind::ClosureToMethod => crate::i18n::tr_static("Method name:").into(),
                    PhpRefactorKind::EncapsulateField => crate::i18n::tr_static("Getter name (empty: automatic):").into(),
                    PhpRefactorKind::ChangeSignature => crate::i18n::tr_static("Name:").into(),
                    PhpRefactorKind::PullUp => crate::i18n::tr_static("To class / interface / trait:").into(),
                    PhpRefactorKind::PushDown => crate::i18n::tr_static("Push the member into every direct subclass.").into(),
                    PhpRefactorKind::SafeDelete => crate::i18n::tr_static("The symbol is still used. Delete it anyway?").into(),
                    PhpRefactorKind::MakeStatic => crate::i18n::tr_static("Parameter replacing $this (when used):").into(),
                    PhpRefactorKind::CopyClass => crate::i18n::tr_static("New class name:").into(),
                    PhpRefactorKind::IntroduceParameter => crate::i18n::tr_static("Parameter name:").into(),
                    PhpRefactorKind::ExtractType(_) => crate::i18n::tr_static("Name of the new type:").into(),
                    PhpRefactorKind::Chooser => crate::i18n::tr_static("Refactorings available at the caret:").into(),
                    _ => crate::i18n::tr_static("Name:").into(),
                };
                ui.label(label);
                if !matches!(st.kind, PhpRefactorKind::PushDown | PhpRefactorKind::SafeDelete | PhpRefactorKind::Chooser) {
                    let response = ui.text_edit_singleline(&mut st.name);
                    if !st.focused {
                        response.request_focus();
                        st.focused = true;
                    }
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        run = Some(false);
                    }
                }
                match &mut st.kind {
                    PhpRefactorKind::Rename(target) => {
                        use rustphp_refactor::php::occurrences::Symbol;
                        match &target.symbol {
                            Symbol::Member { .. } => {
                                ui.checkbox(&mut st.options.hierarchy, crate::i18n::tr_fmt("Rename in the hierarchy ({count} related class(es))", &[("count", &target.related.len())]));
                                if st.options.hierarchy && !target.related.is_empty() {
                                    ui.label(egui::RichText::new(target.related.join(", ")).small().weak());
                                }
                            }
                            Symbol::Class { .. } => {
                                ui.checkbox(&mut st.options.in_comments, crate::i18n::tr_static("Search in comments (PHPDoc)"));
                                ui.checkbox(&mut st.options.in_strings, crate::i18n::tr_static("Search for text occurrences in strings"));
                                ui.checkbox(&mut st.options.rename_file, crate::i18n::tr_static("Rename the file (PSR-4)"));
                            }
                            Symbol::Function { .. } => {
                                ui.checkbox(&mut st.options.in_strings, crate::i18n::tr_static("Search for text occurrences in strings"));
                            }
                            Symbol::Namespace { .. } => {
                                ui.checkbox(&mut st.options.move_directory, crate::i18n::tr_static("Move the directory (PSR-4)"));
                            }
                            _ => {}
                        }
                        if !matches!(&target.symbol, Symbol::Namespace { .. }) {
                            ui.checkbox(&mut st.options.in_text, crate::i18n::tr_static("Search for text occurrences (comments)"));
                        }
                    }
                    PhpRefactorKind::Move(kind) => move_ui::controls(ui, *kind, &mut st.params, &mut st.flag),
                    PhpRefactorKind::ExtractVariable | PhpRefactorKind::ExtractConstant => {
                        ui.checkbox(&mut st.replace_all, crate::i18n::tr_static("Replace all occurrences"));
                    }
                    PhpRefactorKind::ExtractMethod => {
                        if st.replace_all { st.flag = true; }
                        ui.add_enabled(!st.replace_all, egui::Checkbox::new(&mut st.flag, crate::i18n::tr_static("Preserve output bindings by reference")));
                        if ui.checkbox(&mut st.replace_all, crate::i18n::tr_static("Replace equivalent statement fragments")).changed() && st.replace_all { st.flag = true; }
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr_static("Helper kind:"));
                            ui.selectable_value(&mut st.params, String::new(), crate::i18n::tr_static("Automatic"));
                            ui.selectable_value(&mut st.params, "static".to_string(), crate::i18n::tr_static("Static"));
                            ui.selectable_value(&mut st.params, "instance".to_string(), crate::i18n::tr_static("Instance"));
                        });
                    }
                    PhpRefactorKind::ExtractField(init) => {
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr_static("Initialize in:"));
                            ui.radio_value(init, FieldInit::CurrentMethod, crate::i18n::tr_static("current method"));
                            ui.radio_value(init, FieldInit::Declaration, crate::i18n::tr_static("field declaration"));
                            ui.radio_value(init, FieldInit::Constructor, crate::i18n::tr_static("constructor"));
                        });
                    }
                    PhpRefactorKind::ChangeSignature => {
                        if let Some(table) = &mut st.signature_rows {
                            table.ui(ui);
                        } else {
                            ui.label(crate::i18n::tr_static("Parameters, one per line ([type] $name [= default] [=> value for existing calls]):"));
                            ui.add(egui::TextEdit::multiline(&mut st.params).desired_rows(5).code_editor());
                        }
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr_static("Return type:"));
                            ui.text_edit_singleline(&mut st.return_type);
                        });
                    }
                    PhpRefactorKind::PullUp => {
                        ui.label(crate::i18n::tr_static("Members to pull up (comma separated):"));
                        ui.text_edit_singleline(&mut st.params);
                        ui.checkbox(&mut st.flag, crate::i18n::tr_static("Make abstract (keep the implementation here)"));
                    }
                    PhpRefactorKind::PushDown => {
                        ui.checkbox(&mut st.flag, crate::i18n::tr_static("Keep an abstract declaration"));
                    }
                    PhpRefactorKind::EncapsulateField => {
                        ui.label(crate::i18n::tr_static("Setter name (empty: automatic):"));
                        ui.text_edit_singleline(&mut st.params);
                        ui.horizontal(|ui| {
                            let visibility_label = ui.label(crate::i18n::tr_static("Property visibility:"));
                            egui::ComboBox::from_id_salt("php_encapsulation_visibility")
                                .selected_text(if st.return_type.is_empty() { "private" } else { &st.return_type })
                                .show_ui(ui, |ui| {
                                    for value in ["private", "protected", "public"] {
                                        ui.selectable_value(&mut st.return_type, value.to_string(), value);
                                    }
                                }).combo_labelled(&visibility_label);
                        });
                    }
                    PhpRefactorKind::CopyClass => {
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr_static("To namespace (empty: same):"));
                            ui.text_edit_singleline(&mut st.params);
                        });
                    }
                    PhpRefactorKind::IntroduceParameter => {
                        ui.checkbox(&mut st.flag, crate::i18n::tr_static("Optional (the expression becomes the default value)"));
                    }
                    PhpRefactorKind::ExtractType(what) => {
                        use php_refactor::other::ExtractKind;
                        ui.horizontal(|ui| {
                            ui.radio_value(what, ExtractKind::Interface, crate::i18n::tr_static("Interface"));
                            ui.radio_value(what, ExtractKind::Superclass, crate::i18n::tr_static("Superclass"));
                            ui.radio_value(what, ExtractKind::Trait, crate::i18n::tr_static("Trait"));
                        });
                        ui.label(crate::i18n::tr_static("Members (comma separated; empty: all public methods for an interface):"));
                        ui.text_edit_singleline(&mut st.params);
                        if *what == ExtractKind::Interface {
                            ui.checkbox(&mut st.flag, crate::i18n::tr_static("Use interface where possible"));
                        }
                        if *what == ExtractKind::Superclass {
                            ui.checkbox(&mut st.replace_all, crate::i18n::tr_static("Abstract class"));
                        }
                    }
                    PhpRefactorKind::Chooser => {
                        use php_refactor::other::ExtractKind;
                        let choices: [(&str, PhpRefactorKind); 9] = [
                            ("Make Static…", PhpRefactorKind::MakeStatic),
                            ("Convert Closure to Method…", PhpRefactorKind::ClosureToMethod),
                            ("Encapsulate Field…", PhpRefactorKind::EncapsulateField),
                            ("Copy Class…", PhpRefactorKind::CopyClass),
                            ("Introduce Parameter…", PhpRefactorKind::IntroduceParameter),
                            ("Extract Interface…", PhpRefactorKind::ExtractType(ExtractKind::Interface)),
                            ("Extract Superclass…", PhpRefactorKind::ExtractType(ExtractKind::Superclass)),
                            ("Extract Trait…", PhpRefactorKind::ExtractType(ExtractKind::Trait)),
                            ("Safe Delete…", PhpRefactorKind::SafeDelete),
                        ];
                        for (label, kind) in choices {
                            if ui.button(crate::i18n::tr_static(label)).clicked() {
                                st.name = match &kind {
                                    PhpRefactorKind::MakeStatic => "self".into(),
                                    PhpRefactorKind::ClosureToMethod => "extractedMethod".into(),
                                    PhpRefactorKind::ExtractType(ExtractKind::Interface) => "ExtractedInterface".into(),
                                    PhpRefactorKind::ExtractType(ExtractKind::Trait) => "ExtractedTrait".into(),
                                    PhpRefactorKind::ExtractType(_) => "AbstractBase".into(),
                                    PhpRefactorKind::IntroduceParameter => "value".into(),
                                    _ => String::new(),
                                };
                                st.kind = kind;
                                st.focused = false;
                            }
                        }
                        if ui.button(crate::i18n::tr_static("Introduce Constructor Property Promotion")).clicked() {
                            run = Some(true);
                            st.flag = true;
                        }
                        if ui.button(crate::i18n::tr_static("Inline Field")).clicked() {
                            run = Some(true);
                            st.flag = false;
                            st.params = "inline-field".into();
                        }
                    }
                    _ => {}
                }
                if let Some(error) = &st.error {
                    ui.colored_label(egui::Color32::from_rgb(220, 80, 80), error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr_static("Refactor")).clicked() {
                        run = Some(false);
                    }
                    if ui.button(crate::i18n::tr_static("Preview")).clicked() {
                        run = Some(true);
                    }
                    if ui.button(crate::i18n::tr_static("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if let Some(preview) = run {
            match self.php_plan_checked(&st) {
                Ok((plan, inputs)) => {
                    // Warnings are confirmed in the preview.
                    let preview = preview || !plan.warnings.is_empty();
                    self.php_show_plan_with_inputs(plan, preview, inputs);
                    self.focus_editor = true;
                    return;
                }
                Err(e) => st.error = Some(e),
            }
        }
        if open && !cancel {
            self.dialog = Dialog::PhpRefactor(st);
        } else {
            self.focus_editor = true;
        }
    }
}

/// Parses Change Signature parameter lines, matching old parameters by name.
fn parse_param_lines(text: &str, old: &[ParamSpec]) -> Result<Vec<ParamSpec>, String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (decl, call_value) = match line.split_once("=>") {
            Some((d, v)) => (d.trim(), v.trim().to_string()),
            None => (line, String::new()),
        };
        let (head, default) = match decl.split_once('=') {
            Some((h, d)) => (h.trim(), d.trim().to_string()),
            None => (decl, String::new()),
        };
        let dollar = head
            .rfind('$')
            .ok_or_else(|| format!("'{line}' has no $name"))?;
        let name = head[dollar + 1..].trim().to_string();
        let mut ty = head[..dollar].trim().to_string();
        let variadic = ty.ends_with("...");
        if variadic {
            ty = ty.trim_end_matches("...").trim().to_string();
        }
        let by_ref = ty.ends_with('&');
        if by_ref {
            ty = ty.trim_end_matches('&').trim().to_string();
        }
        let old_index = old.iter().position(|p| p.name == name);
        out.push(ParamSpec {
            old_index,
            name,
            ty,
            default,
            call_value,
            by_ref,
            variadic,
        });
    }
    // A renamed parameter keeps its position when exactly one name changed.
    let unmatched_old: Vec<usize> = (0..old.len())
        .filter(|i| !out.iter().any(|p| p.old_index == Some(*i)))
        .collect();
    let unmatched_new: Vec<usize> = (0..out.len())
        .filter(|i| {
            out[*i].old_index.is_none()
                && out[*i].call_value.is_empty()
                && out[*i].default.is_empty()
        })
        .collect();
    if unmatched_old.len() == 1 && unmatched_new.len() == 1 {
        out[unmatched_new[0]].old_index = Some(unmatched_old[0]);
    }
    Ok(out)
}

/// A name suggestion for Extract: the called method or function name, else
/// a generic one.
fn suggest_name(text: &str, selection: TextRange, action: Action) -> String {
    let start = usize::from(selection.start()).min(text.len());
    let end = usize::from(selection.end()).min(text.len());
    let selected = &text[start..end];
    let call = selected
        .rsplit("->")
        .next()
        .and_then(|s| s.split('(').next())
        .map(|s| s.trim().trim_start_matches('$'))
        .filter(|s| php_refactor::is_identifier(s));
    let base = call
        .map(|c| {
            c.strip_prefix("get")
                .filter(|r| !r.is_empty())
                .map_or(c.to_string(), |r| {
                    let mut chars = r.chars();
                    chars
                        .next()
                        .map(|f| f.to_ascii_lowercase().to_string() + chars.as_str())
                        .unwrap_or_default()
                })
        })
        .unwrap_or_else(|| "value".into());
    match action {
        Action::ExtractConstant => base.chars().map(|c| c.to_ascii_uppercase()).collect(),
        Action::ExtractMethod => "extracted".into(),
        _ => base,
    }
}

impl IdeApp {
    /// The active tab when it is a PHP editor.
    pub(super) fn php_editor_tab(&self) -> Option<usize> {
        self.active
            .filter(|&i| i < self.tabs.len() && self.tabs[i].state.language == Language::Php)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn introduced_name_ranges_follow_applied_edits() {
        let edits = vec![
            (
                TextRange::new(10.into(), 10.into()),
                "$label = 'x' . $labels;\n        ".into(),
            ),
            (TextRange::new(30.into(), 40.into()), "$label".into()),
        ];
        let ranges = introduced_name_ranges(&edits, "label");
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0], TextRange::new(11.into(), 16.into()));
        // 32 bytes were inserted before the second edit; its `$` is at 62.
        assert_eq!(ranges[1], TextRange::new(63.into(), 68.into()));
    }

    #[test]
    fn configured_source_and_test_prefixes_override_composer_for_move_paths() {
        let mut model = rustphp_project::ProjectModel::default();
        model.source_roots.push(PathBuf::from("/project/src"));
        model.test_roots.push(PathBuf::from("/project/tests"));
        model
            .package_prefixes
            .insert(PathBuf::from("/project/src"), "Domain".into());
        model
            .package_prefixes
            .insert(PathBuf::from("/project/tests"), "Domain\\Spec".into());
        model
            .package_prefixes
            .insert(PathBuf::from("/project/vendor/pkg"), "Vendor".into());
        let mut roots = vec![
            Psr4Root {
                dir: "/project/src".into(),
                prefix: "App".into(),
            },
            Psr4Root {
                dir: "/project/extra".into(),
                prefix: "Extra".into(),
            },
        ];
        merge_configured_psr4_roots(&mut roots, &model);
        let db = PhpDb::new(Arc::new(MemorySource::new()));
        let workspace = PhpWorkspace {
            db: &db,
            files: &[],
            roots: &roots,
        };
        assert_eq!(
            workspace.psr4_path("Domain\\Service"),
            Some(PathBuf::from("/project/src/Service.php"))
        );
        assert_eq!(
            workspace.psr4_path("Domain\\Spec\\ServiceTest"),
            Some(PathBuf::from("/project/tests/ServiceTest.php"))
        );
        assert_eq!(
            workspace.psr4_path("Extra\\Keep"),
            Some(PathBuf::from("/project/extra/Keep.php"))
        );
        assert_eq!(workspace.psr4_path("App\\Old"), None);
        assert_eq!(workspace.psr4_path("Vendor\\Package"), None);
    }

    #[test]
    fn change_signature_lines_map_old_parameters() {
        let old = vec![
            ParamSpec {
                old_index: Some(0),
                name: "a".into(),
                ..Default::default()
            },
            ParamSpec {
                old_index: Some(1),
                name: "b".into(),
                ..Default::default()
            },
        ];
        let params = parse_param_lines("int $b = 2\nstring $c = '' => 'x'\n$a", &old).unwrap();
        assert_eq!(params[0].old_index, Some(1));
        assert_eq!(
            (params[0].ty.as_str(), params[0].default.as_str()),
            ("int", "2")
        );
        assert_eq!(
            (params[1].old_index, params[1].call_value.as_str()),
            (None, "'x'")
        );
        assert_eq!(params[2].old_index, Some(0));
        let renamed = parse_param_lines("$x\n$b", &old).unwrap();
        assert_eq!(renamed[0].old_index, Some(0));
    }

    #[test]
    fn extract_name_suggestions() {
        let text = "$this->getUserName()";
        assert_eq!(
            suggest_name(
                text,
                TextRange::up_to(TextSize::of(text)),
                Action::ExtractVariable
            ),
            "userName"
        );
        assert_eq!(
            suggest_name(
                "1 + 2",
                TextRange::up_to(TextSize::from(5)),
                Action::ExtractConstant
            ),
            "VALUE"
        );
    }

    #[test]
    fn rename_dialog_renames_a_php_variable() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().to_path_buf();
        let file = dir.join("a.php");
        std::fs::write(&file, "<?php\n$count = 1;\necho $count;\n").unwrap();
        let mut app = IdeApp::new(Settings::default(), None);
        app.project = Some(Project {
            tree: ProjectTree::new(dir.clone()),
            #[cfg(feature = "python")]
            analysis: Arc::new(Analysis::for_project(&dir)),
            root: dir.clone(),
            run_configs: RunConfigStore::default(),
            interpreters: vec![],
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        let mut state = EditorState::from_text("<?php\n$count = 1;\necho $count;\n", Language::Php);
        state.path = Some(file.clone());
        app.push_tab(state);
        app.active = Some(app.tabs.len() - 1);
        let at = TextSize::from(8);
        app.tabs[0].state.carets = vec![crate::editor::Caret::at(at)];
        // Local variables rename in place by default.
        assert!(app.php_refactor_action(Action::Rename));
        assert_eq!(
            app.inplace_rename.as_ref().map(|s| s.occurrences()),
            Some(2)
        );
        // Shift+F6 again opens the dialog.
        assert!(app.php_refactor_action(Action::Rename));
        assert!(app.inplace_rename.is_none());
        let Dialog::PhpRefactor(mut st) = std::mem::replace(&mut app.dialog, Dialog::None) else {
            panic!("rename dialog");
        };
        assert_eq!(st.name, "$count");
        st.name = "$total".into();
        let plan = app.php_plan(&st).unwrap();
        assert_eq!(plan.usages(), 2);
    }

    #[test]
    fn moved_class_editor_saves_to_its_new_path() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().to_path_buf();
        std::fs::write(
            dir.join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src/Model")).unwrap();
        std::fs::create_dir_all(dir.join("src/Service")).unwrap();
        let user = dir.join("src/Model/User.php");
        std::fs::write(
            &user,
            "<?php\n\nnamespace App\\Model;\n\nclass User\n{\n}\n",
        )
        .unwrap();
        let service = dir.join("src/Service/UserService.php");
        std::fs::write(
            &service,
            "<?php\n\nnamespace App\\Service;\n\nuse App\\Model\\User;\n\nclass UserService\n{\n    public function create(): User\n    {\n        return new User();\n    }\n}\n",
        )
        .unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_project(&dir);
        app.open_file(&user);
        let index = app.active.unwrap();
        let text = app.tabs[index].state.doc.text();
        let at = TextSize::from(text.find("User\n").unwrap() as u32 + 1);
        app.tabs[index].state.carets = vec![crate::editor::Caret::at(at)];
        assert!(app.php_refactor_action(Action::MoveRefactoring));
        let Dialog::PhpRefactor(mut st) = std::mem::replace(&mut app.dialog, Dialog::None) else {
            panic!("move dialog, status {:?}", app.status);
        };
        assert_eq!(st.name, "App\\Model");
        st.name = "App\\Service".into();
        let (plan, inputs) = app.php_plan_checked(&st).unwrap();
        app.php_show_plan_with_inputs(plan, false, inputs);
        let moved = dir.join("src/Service/User.php");
        assert!(moved.exists(), "status {:?}", app.status);
        assert!(app.tabs[index]
            .state
            .path
            .as_ref()
            .is_some_and(|path| path.ends_with("src/Service/User.php")));
        assert!(app.tabs[index]
            .state
            .doc
            .text()
            .contains("namespace App\\Service;"));
        let ctx = egui::Context::default();
        app.handle_action(Action::Save, &ctx);
        assert!(
            !app.tabs[index].state.doc.is_modified(),
            "status {:?}",
            app.status
        );
        assert!(std::fs::read_to_string(&moved)
            .unwrap()
            .contains("namespace App\\Service;"));
        assert!(std::fs::read_to_string(&service)
            .unwrap()
            .contains("use App\\Service\\User;"));
    }
}

/// Where `$name` reads after sorted `edits` are applied (the name without `$`).
pub(super) fn introduced_name_ranges(edits: &[(TextRange, String)], name: &str) -> Vec<TextRange> {
    let mut ranges = Vec::new();
    let mut delta: i64 = 0;
    let dollar = format!("${name}");
    for (range, text) in edits {
        let start = i64::from(u32::from(range.start())) + delta;
        for (idx, _) in text.match_indices(&dollar) {
            let after = text[idx + dollar.len()..].chars().next();
            if after.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let s = (start + idx as i64 + 1) as u32;
            ranges.push(TextRange::new(s.into(), (s + name.len() as u32).into()));
        }
        delta += text.len() as i64 - i64::from(u32::from(range.len()));
    }
    ranges
}
