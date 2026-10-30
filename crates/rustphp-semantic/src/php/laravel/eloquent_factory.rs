//! Source-only factory/model association and bounded direct-chain mode proofs.
use super::query::{attribute_class, generic, hierarchy_model, member, named_type};
use super::*;
use crate::php::db::MemberRef;
use rustphp_syntax::php::{
    ast::{self, FunctionLike, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
pub(super) const FACTORY: &str = "Illuminate\\Database\\Eloquent\\Factories\\Factory";
const HAS_FACTORY: &str = "Illuminate\\Database\\Eloquent\\Factories\\HasFactory";
#[derive(Clone, Copy)]
enum Mode {
    One,
    Many,
    Unknown,
}
pub(super) fn returned_class(db: &PhpDb, method: &MethodInfo) -> Option<PhpType> {
    let parsed = db.parse(&method.location.path)?;
    let function = parsed
        .syntax_node()
        .covering_element(method.location.range)
        .ancestors()
        .find_map(FunctionLike::cast)?;
    let body = function.body()?;
    let returns = body
        .syntax()
        .children()
        .filter(|node| node.kind().node() == Some(N::ReturnStmt))
        .collect::<Vec<_>>();
    if returns.len() != 1 {
        return None;
    }
    let value = returns[0].children().find_map(ast::Expr::cast)?;
    let class = match value {
        ast::Expr::NewExpr(expression) => expression.class()?,
        ast::Expr::StaticCall(call) => {
            if !call.name().is_some_and(|name| {
                matches!(
                    name.name().to_ascii_lowercase().as_str(),
                    "new" | "newinstance"
                )
            }) {
                return None;
            }
            call.class()?
        }
        _ => return None,
    };
    if class.kind().node() != Some(N::Name) {
        return None;
    }
    let names =
        crate::php::names::NameContext::at(&parsed.syntax_node(), method.location.range.start());
    Some(PhpType::named(
        names.resolve_class_name(&class.text().to_string()),
    ))
}
fn property_class(db: &PhpDb, class: &ClassInfo, property: &str) -> Option<PhpType> {
    let source = db.text(&class.location.path)?;
    let tokens = Toks::new(&source);
    let imports = Imports::of(&tokens);
    let at =
        (0..tokens.len()).find(|&i| tokens.is(i, T::Class) && tokens.text(i + 1) == class.name)?;
    let open = (at..tokens.len()).find(|&i| tokens.is(i, T::LBrace))?;
    let close = tokens.close_of(open)?;
    let mut i = open + 1;
    while i < close {
        if tokens.is(i, T::Function) {
            if let Some(body) =
                (i..close).find(|&j| tokens.is(j, T::LBrace) || tokens.is(j, T::Semicolon))
            {
                i = if tokens.is(body, T::LBrace) {
                    tokens.close_of(body).unwrap_or(close)
                } else {
                    body
                };
            }
        }
        if tokens.is(i, T::Variable)
            && tokens.text(i) == format!("${property}")
            && tokens.is(i + 1, T::Eq)
        {
            let end = (i + 2..close).find(|&j| tokens.is(j, T::Semicolon))?;
            let name = tokens.class_constant(i + 2, end)?;
            return Some(PhpType::named(imports.resolve(name)));
        }
        i += 1;
    }
    None
}
impl Eloquent {
    pub(super) fn factory_for_model(&self, db: &PhpDb, model: &PhpType) -> Option<PhpType> {
        let mut has_factory = false;
        for (class, _) in db.hierarchy(model).into_iter().take(64) {
            has_factory |= class.fqn.eq_ignore_ascii_case(HAS_FACTORY)
                || class
                    .traits
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(HAS_FACTORY));
            let explicit = attribute_class(
                db,
                &class,
                "Illuminate\\Database\\Eloquent\\Attributes\\UseFactory",
            )
            .or_else(|| {
                class
                    .supertype_args
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(HAS_FACTORY))
                    .and_then(|(_, args)| args.first().cloned())
            })
            .or_else(|| {
                class
                    .methods
                    .iter()
                    .find(|method| method.name.eq_ignore_ascii_case("newFactory") && !method.magic)
                    .and_then(|method| {
                        let ty = &method.return_type;
                        if ty.class_names().iter().any(|name| {
                            !name.eq_ignore_ascii_case(FACTORY) && db.is_subclass(name, FACTORY)
                        }) {
                            Some(ty.clone())
                        } else {
                            returned_class(db, method)
                        }
                    })
            });
            if let Some(factory) = explicit {
                if let Some((fqn, args)) = named_type(&factory) {
                    if fqn.eq_ignore_ascii_case(FACTORY) || db.is_subclass(fqn, FACTORY) {
                        return Some(if fqn.eq_ignore_ascii_case(FACTORY) {
                            generic(FACTORY, vec![model.clone()])
                        } else {
                            generic(fqn, args.to_vec())
                        });
                    }
                }
                return None;
            }
        }
        if !has_factory {
            return None;
        }
        let class = model.class_names().first()?.to_string();
        let class = class
            .strip_prefix("App\\Models\\")
            .or_else(|| class.strip_prefix("App\\"))
            .unwrap_or(&class);
        let candidate = format!("Database\\Factories\\{class}Factory");
        if db.is_subclass(&candidate, FACTORY) {
            Some(PhpType::named(candidate))
        } else {
            Some(generic(FACTORY, vec![model.clone()]))
        }
    }
    pub(super) fn factory_model(&self, db: &PhpDb, receiver: &PhpType) -> Option<PhpType> {
        for (class, _) in db.hierarchy(receiver).into_iter().take(64) {
            if class.fqn.eq_ignore_ascii_case(FACTORY) || db.is_subclass(&class.fqn, FACTORY) {
                if let Some(model) = property_class(db, &class, "model") {
                    if model
                        .class_names()
                        .iter()
                        .all(|name| db.is_subclass(name, MODEL))
                    {
                        return Some(model);
                    }
                }
            }
        }
        hierarchy_model(db, receiver, FACTORY)
    }
    pub(super) fn augment_factory(&self, db: &PhpDb, class: &ClassInfo) -> Option<ClassInfo> {
        let parent = class.parent.as_ref()?;
        if !parent.eq_ignore_ascii_case(FACTORY) {
            return None;
        }
        if class
            .supertype_args
            .iter()
            .any(|(name, args)| name.eq_ignore_ascii_case(parent) && !args.is_empty())
        {
            return None;
        }
        let model = property_class(db, class, "model")?;
        if model.class_names().is_empty()
            || !model
                .class_names()
                .iter()
                .all(|name| db.is_subclass(name, MODEL))
        {
            return None;
        }
        let mut out = class.clone();
        out.supertype_args
            .retain(|(name, _)| !name.eq_ignore_ascii_case(parent));
        out.supertype_args.push((parent.clone(), vec![model]));
        Some(out)
    }
    pub(super) fn factory_methods(&self, db: &PhpDb, receiver: &PhpType) -> Vec<MemberRef> {
        let Some(model) = self.factory_model(db, receiver) else {
            return Vec::new();
        };
        let Some((fqn, _)) = named_type(receiver) else {
            return Vec::new();
        };
        let Some(owner) = db.declared_class(fqn) else {
            return Vec::new();
        };
        let mut output = Vec::new();
        for name in [
            "make",
            "create",
            "createQuietly",
            "makeOne",
            "createOne",
            "createOneQuietly",
            "makeMany",
            "createMany",
            "createManyQuietly",
            "raw",
            "count",
            "state",
            "sequence",
            "afterMaking",
            "afterCreating",
            "for",
            "has",
            "recycle",
            "connection",
            "withoutParents",
        ] {
            let ty = self
                .factory_result(db, receiver, &model, name, Mode::Unknown, &[])
                .unwrap_or_else(|| receiver.clone());
            let mut args = param("arguments", PhpType::Mixed, false);
            args.variadic = true;
            output.push(member(
                owner.clone(),
                magic_method(
                    name,
                    ty,
                    false,
                    vec![args],
                    &owner.location,
                    "Eloquent factory",
                ),
            ));
        }
        output
    }
    fn factory_result(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
        model: &PhpType,
        name: &str,
        mode: Mode,
        args: &[PhpType],
    ) -> Option<PhpType> {
        let lower = name.to_ascii_lowercase();
        Some(match lower.as_str() {
            "makeone" | "createone" | "createonequietly" => model.clone(),
            "makemany" | "createmany" | "createmanyquietly" => {
                self.collection_for_model(db, model, PhpType::Int)
            }
            "make" | "create" | "createquietly" => match mode {
                Mode::One => model.clone(),
                Mode::Many => self.collection_for_model(db, model, PhpType::Int),
                Mode::Unknown => PhpType::union([
                    model.clone(),
                    self.collection_for_model(db, model, PhpType::Int),
                ]),
            },
            "raw" => {
                let attributes = PhpType::array(PhpType::String, PhpType::Mixed);
                match mode {
                    Mode::One => attributes.clone(),
                    Mode::Many => PhpType::list(attributes, false),
                    Mode::Unknown => {
                        PhpType::union([attributes.clone(), PhpType::list(attributes, false)])
                    }
                }
            }
            "count" | "state" | "sequence" | "aftermaking" | "aftercreating" | "for" | "has"
            | "recycle" | "connection" | "withoutparents" | "trashed" => receiver.clone(),
            "new" | "times" => receiver.clone(),
            _ if lower.starts_with("has") || lower.starts_with("for") => {
                let relation = relationship_name(name)?;
                let relation = relation.as_str();
                if model
                    .class_names()
                    .iter()
                    .any(|model| relation_exists(db, &PhpType::named(*model), relation))
                {
                    receiver.clone()
                } else {
                    return None;
                }
            }
            _ => {
                let _ = args;
                return None;
            }
        })
    }
    pub(super) fn factory_call(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
        name: &str,
        args: &[PhpType],
        call: Option<&PhpSyntaxNode>,
    ) -> Option<PhpType> {
        if let Some(model) = self.factory_model(db, receiver) {
            let mode = call
                .map(|node| factory_mode(db, node, self, receiver, 0))
                .unwrap_or(Mode::Unknown);
            return self.factory_result(db, receiver, &model, name, mode, args);
        }
        if name.eq_ignore_ascii_case("factory") {
            let (fqn, _) = named_type(receiver)?;
            if db.is_subclass(fqn, MODEL) {
                return self.factory_for_model(db, &PhpType::named(fqn));
            }
        }
        // Custom factory::new()/times() source classes often omit @extends,
        // so the $model association also supplies its bound base factory API.
        None
    }
}
fn literal_count(node: &PhpSyntaxNode, allow_state: bool) -> Mode {
    let Some(list) = node.children().find_map(ast::ArgList::cast) else {
        return Mode::Unknown;
    };
    let mut argument = None;
    for (index, arg) in list.args().enumerate() {
        if arg.is_spread() {
            return Mode::Unknown;
        }
        let name = arg.name().map(|name| name.name());
        if name.as_deref() == Some("count") || name.is_none() && index == 0 {
            argument = arg.value();
        }
    }
    match argument {
        None => Mode::One,
        Some(value) if allow_state && matches!(value, ast::Expr::ArrayExpr(_)) => Mode::One,
        Some(value) => match crate::php::model::literal_type(&value) {
            PhpType::Null => Mode::One,
            PhpType::IntLiteral(_) => Mode::Many,
            _ => Mode::Unknown,
        },
    }
}
fn factory_mode(
    db: &PhpDb,
    call: &PhpSyntaxNode,
    extension: &Eloquent,
    factory: &PhpType,
    depth: usize,
) -> Mode {
    if depth > 32 {
        return Mode::Unknown;
    }
    let Some(receiver) = call.first_child() else {
        return Mode::Unknown;
    };
    if receiver.kind().node() == Some(N::ParenExpr) {
        return factory_mode(db, &receiver, extension, factory, depth + 1);
    }
    match receiver.kind().node() {
        Some(N::StaticCall) => {
            let Some(method) = ast::StaticCall::cast(receiver.clone()) else {
                return Mode::Unknown;
            };
            let Some(name) = method.name() else {
                return Mode::Unknown;
            };
            let Some(class) = method
                .class()
                .filter(|class| class.kind().node() == Some(N::Name))
            else {
                return Mode::Unknown;
            };
            let root = receiver
                .ancestors()
                .last()
                .unwrap_or_else(|| receiver.clone());
            let names = crate::php::names::NameContext::at(&root, receiver.text_range().start());
            let fqn = names.resolve_class_name(&class.text().to_string());
            if super::query::native_override(db, &PhpType::named(&fqn), &name.name()) {
                return Mode::Unknown;
            }
            if name.name().eq_ignore_ascii_case("factory")
                && db.is_subclass(&fqn, MODEL)
                && extension
                    .factory_for_model(db, &PhpType::named(&fqn))
                    .is_some()
            {
                literal_count(&receiver, true)
            } else if matches!(name.name().to_ascii_lowercase().as_str(), "new" | "times")
                && db.is_subclass(&fqn, FACTORY)
            {
                if name.name().eq_ignore_ascii_case("times") {
                    Mode::Many
                } else {
                    Mode::One
                }
            } else {
                Mode::Unknown
            }
        }
        Some(N::MethodCall) => {
            let Some(method) = ast::MethodCall::cast(receiver.clone()) else {
                return Mode::Unknown;
            };
            let Some(name) = method.name() else {
                return Mode::Unknown;
            };
            if super::query::native_override(db, factory, &name.name()) {
                return Mode::Unknown;
            }
            if name.name().eq_ignore_ascii_case("count") {
                literal_count(&receiver, false)
            } else if matches!(
                name.name().to_ascii_lowercase().as_str(),
                "state"
                    | "sequence"
                    | "aftermaking"
                    | "aftercreating"
                    | "for"
                    | "has"
                    | "recycle"
                    | "connection"
                    | "withoutparents"
                    | "trashed"
            ) {
                factory_mode(db, &receiver, extension, factory, depth + 1)
            } else if let Some(relation) = relationship_name(&name.name()) {
                if extension
                    .factory_model(db, factory)
                    .is_some_and(|model| relation_exists(db, &model, &relation))
                {
                    factory_mode(db, &receiver, extension, factory, depth + 1)
                } else {
                    Mode::Unknown
                }
            } else {
                Mode::Unknown
            }
        }
        _ => Mode::Unknown,
    }
}

fn relation_exists(db: &PhpDb, model: &PhpType, name: &str) -> bool {
    if db
        .member(model, crate::php::db::MemberKind::Method, name)
        .is_some_and(|method| {
            method
                .ty
                .class_names()
                .iter()
                .any(|class| db.is_subclass(class, RELATION))
        })
    {
        return true;
    }
    db.hierarchy(model).into_iter().take(32).any(|(class, _)| {
        db.text(&class.location.path).is_some_and(|text| {
            model_source(&text, &class.name)
                .related
                .contains_key(&name.to_ascii_lowercase())
        })
    })
}

fn relationship_name(name: &str) -> Option<String> {
    if !(name.to_ascii_lowercase().starts_with("has")
        || name.to_ascii_lowercase().starts_with("for"))
    {
        return None;
    }
    let suffix = name.get(3..)?;
    let first = suffix.chars().next()?;
    Some(first.to_lowercase().to_string() + &suffix[first.len_utf8()..])
}
