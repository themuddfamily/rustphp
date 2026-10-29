//! One Move entry point routes the selected PHP symbol to its native planner.
use super::*;
use rustphp_refactor::php::occurrences::{symbol_at, Symbol};
use rustphp_semantic::php::{MemberKind, PhpType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Kind {
    Class,
    Namespace,
    Global,
    Static,
    Instance,
}
impl Kind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Class => "Move Class",
            Self::Namespace => "Move Namespace",
            Self::Global => "Move Function or Constant",
            Self::Static => "Move Static Member",
            Self::Instance => "Move Instance Method",
        }
    }
    pub(super) fn prompt(self) -> &'static str {
        match self {
            Self::Class | Self::Namespace | Self::Global => "To namespace:",
            Self::Static => "To class:",
            Self::Instance => "Target parameter or field:",
        }
    }
}

pub(super) fn defaults(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
) -> Result<(Kind, String, String), String> {
    let symbol = symbol_at(ws, path, offset, false)
        .filter(|symbol| !matches!(symbol, Symbol::Variable { .. }))
        .or_else(|| {
            let model = ws.db.file_model(path)?;
            if model.classes.len() == 1 {
                return Some(Symbol::Class {
                    fqn: model.classes[0].fqn.clone(),
                });
            }
            model
                .functions
                .iter()
                .find(|function| function.location.range.contains_inclusive(offset))
                .map(|function| Symbol::Function {
                    fqn: function.fqn.clone(),
                })
        })
        .ok_or_else(|| crate::i18n::tr_static("Select a PHP declaration to move").to_string())?;
    let namespace = |fqn: &str| {
        fqn.rsplit_once('\\')
            .map_or(String::new(), |(name, _)| name.to_string())
    };
    match symbol {
        Symbol::Class { fqn } => Ok((Kind::Class, namespace(&fqn), String::new())),
        Symbol::Namespace { name } => Ok((Kind::Namespace, name, String::new())),
        Symbol::Function { fqn } | Symbol::Constant { fqn } => {
            let short = fqn.rsplit('\\').next().unwrap_or(&fqn);
            let target = ws
                .psr4_path(&fqn)
                .unwrap_or_else(|| path.with_file_name(format!("{short}.php")));
            let target = if target == path {
                path.with_file_name(format!("{short}.moved.php"))
            } else {
                target
            };
            Ok((Kind::Global, namespace(&fqn), target.display().to_string()))
        }
        Symbol::Member {
            kind,
            name,
            declaring,
            ..
        } => {
            if kind == MemberKind::EnumCase {
                return Err(
                    crate::i18n::tr_static("Enum cases cannot be moved to another class").into(),
                );
            }
            let member = ws
                .db
                .member(&PhpType::named(&declaring), kind, &name)
                .ok_or("The member declaration was not found")?;
            if member.is_static || kind == MemberKind::Constant {
                return Ok((Kind::Static, declaring, String::new()));
            }
            if kind != MemberKind::Method {
                return Err(crate::i18n::tr_static(
                    "Select a static member or an instance method to move",
                )
                .into());
            }
            let receiver = member
                .method
                .as_ref()
                .and_then(|method| {
                    method
                        .params
                        .iter()
                        .find(|param| param.ty.class_names().len() == 1)
                        .map(|param| format!("${}", param.name))
                })
                .or_else(|| {
                    member
                        .class
                        .properties
                        .iter()
                        .find(|field| !field.is_static && field.ty.class_names().len() == 1)
                        .map(|field| format!("$this->{}", field.name))
                })
                .unwrap_or_default();
            Ok((Kind::Instance, receiver, String::new()))
        }
        _ => Err(crate::i18n::tr_static("Select a PHP declaration to move").into()),
    }
}

pub(super) fn destination(st: &PhpRefactorState, root: Option<&Path>) -> Result<PathBuf, String> {
    let text = st.params.trim();
    if text.is_empty() {
        return Err(crate::i18n::tr_static("Choose a destination PHP file").into());
    }
    let target = PathBuf::from(text);
    Ok(if target.is_absolute() {
        target
    } else {
        root.or_else(|| st.path.parent())
            .unwrap_or(Path::new("."))
            .join(target)
    })
}

pub(super) fn plan(
    kind: Kind,
    ws: &PhpWorkspace,
    st: &PhpRefactorState,
    root: Option<&Path>,
) -> Result<PhpRefactoring, String> {
    use php_refactor::movement;
    match kind {
        Kind::Class => movement::move_class(ws, &st.path, st.offset, &st.name),
        Kind::Namespace => movement::move_namespace(ws, &st.path, st.offset, &st.name),
        Kind::Global => {
            movement::move_global_symbol(ws, &st.path, st.offset, &st.name, &destination(st, root)?)
        }
        Kind::Static => movement::move_static_member(ws, &st.path, st.offset, &st.name),
        Kind::Instance => movement::move_instance_method_with_options(
            ws,
            &st.path,
            st.offset,
            &st.name,
            &movement::MoveInstanceOptions {
                keep_forwarder: st.flag,
            },
        ),
    }
}

pub(super) fn controls(ui: &mut egui::Ui, kind: Kind, file: &mut String, forwarder: &mut bool) {
    use crate::i18n::tr_static as tr;
    match kind {
        Kind::Global => {
            ui.label(tr("Destination PHP file:"));
            ui.text_edit_singleline(file);
        }
        Kind::Static => {
            ui.small(tr("Use a fully qualified class name."));
        }
        Kind::Instance => {
            ui.small(tr("Use a parameter name or $this->field."));
            ui.checkbox(forwarder, tr("Keep a forwarding method"));
        }
        Kind::Namespace => {
            ui.small(tr(
                "Namespace usages and matching PSR-4 directories will be moved.",
            ));
        }
        Kind::Class => {}
    }
}

#[cfg(test)]
#[path = "php_move_ui_tests.rs"]
mod tests;
