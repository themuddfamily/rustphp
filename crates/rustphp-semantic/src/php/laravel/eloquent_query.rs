//! Receiver-bound Eloquent scopes and collection contracts.
use super::*;
use crate::php::db::{MemberKind, MemberRef};
use rustphp_syntax::php::{
    ast::{self, FunctionLike, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
pub(super) const SUPPORT: &str = "Illuminate\\Support\\Collection";
pub(super) fn generic(fqn: &str, args: Vec<PhpType>) -> PhpType {
    PhpType::Named {
        fqn: fqn.into(),
        args,
    }
}
pub(super) fn named_type(ty: &PhpType) -> Option<(&str, &[PhpType])> {
    if let PhpType::Named { fqn, args } = ty {
        Some((fqn, args))
    } else {
        None
    }
}
pub(super) fn hierarchy_model(db: &PhpDb, receiver: &PhpType, base: &str) -> Option<PhpType> {
    for (class, bindings) in db.hierarchy(receiver) {
        if class.fqn.eq_ignore_ascii_case(base) {
            let model = bindings
                .iter()
                .find(|(name, _)| matches!(name.as_str(), "TModel" | "TRelatedModel" | "TValue"))
                .map(|(_, ty)| ty.clone())
                .or_else(|| named_type(receiver).and_then(|(_, args)| args.first().cloned()))?;
            if model
                .class_names()
                .iter()
                .all(|name| db.is_subclass(name, MODEL))
                && !model.class_names().is_empty()
            {
                return Some(model);
            }
        }
    }
    None
}
pub(super) fn attribute_class(db: &PhpDb, class: &ClassInfo, attribute: &str) -> Option<PhpType> {
    let parsed = db.parse(&class.location.path)?;
    let node = parsed
        .syntax_node()
        .covering_element(class.location.range)
        .ancestors()
        .find(|node| matches!(node.kind().node(), Some(N::ClassDecl | N::AnonymousClass)))?;
    let names =
        crate::php::names::NameContext::at(&parsed.syntax_node(), class.location.range.start());
    for group in ast::children::<ast::AttributeGroup>(&node) {
        for attr in group.attributes() {
            let name = attr.name()?;
            if !names
                .resolve_class_name(&name.text_name())
                .eq_ignore_ascii_case(attribute)
            {
                continue;
            }
            let argument = attr.args()?.args().next()?.value()?;
            let ty = db.evaluate_constant_expression(
                argument.syntax(),
                &names,
                &crate::php::types::DependentContext::default(),
            );
            return match ty {
                PhpType::ClassString(Some(class)) => Some(*class),
                PhpType::StringLiteral(name) => Some(PhpType::named(name)),
                _ => None,
            };
        }
    }
    None
}
fn scope_name(db: &PhpDb, method: &MethodInfo) -> Option<String> {
    if method.magic || method.is_static || method.visibility == Visibility::Private {
        return None;
    }
    if method.name.len() > 5
        && method
            .name
            .get(..5)
            .is_some_and(|name| name.eq_ignore_ascii_case("scope"))
    {
        let mut name = method.name[5..].to_string();
        let first = name.chars().next()?;
        name.replace_range(..first.len_utf8(), &first.to_lowercase().to_string());
        return Some(name);
    }
    let parsed = db.parse(&method.location.path)?;
    let function = parsed
        .syntax_node()
        .covering_element(method.location.range)
        .ancestors()
        .find_map(FunctionLike::cast)?;
    let names =
        crate::php::names::NameContext::at(&parsed.syntax_node(), method.location.range.start());
    ast::children::<ast::AttributeGroup>(function.syntax())
        .flat_map(|group| group.attributes().collect::<Vec<_>>())
        .any(|attribute| {
            attribute.name().is_some_and(|name| {
                names
                    .resolve_class_name(&name.text_name())
                    .eq_ignore_ascii_case("Illuminate\\Database\\Eloquent\\Attributes\\Scope")
            })
        })
        .then(|| method.name.clone())
}
fn scope_return(ty: &PhpType, model: &PhpType, receiver: &PhpType) -> PhpType {
    match ty {
        PhpType::Mixed | PhpType::Void | PhpType::Null => receiver.clone(),
        PhpType::Union(items) => {
            PhpType::union(items.iter().map(|ty| scope_return(ty, model, receiver)))
        }
        PhpType::Named { fqn, args }
            if fqn.eq_ignore_ascii_case(BUILDER)
                && (args.is_empty() || args.first() == Some(model)) =>
        {
            receiver.clone()
        }
        _ => ty.clone(),
    }
}
pub(super) fn member(owner: Arc<ClassInfo>, method: MethodInfo) -> MemberRef {
    MemberRef {
        kind: MemberKind::Method,
        name: method.name.clone(),
        ty: method.return_type.clone(),
        is_static: method.is_static,
        visibility: method.visibility,
        location: method.location.clone(),
        magic: true,
        method: Some(method),
        class: owner,
    }
}
impl Eloquent {
    pub(super) fn builder_model(&self, db: &PhpDb, receiver: &PhpType) -> Option<PhpType> {
        hierarchy_model(db, receiver, BUILDER).or_else(|| hierarchy_model(db, receiver, RELATION))
    }
    pub(super) fn scopes(&self, db: &PhpDb, receiver: &PhpType, model: &PhpType) -> Vec<MemberRef> {
        let Some((fqn, _)) = named_type(receiver) else {
            return Vec::new();
        };
        let Some(owner) = db.declared_class(fqn) else {
            return Vec::new();
        };
        let mut output = Vec::new();
        for (class, bindings) in db.hierarchy(model).into_iter().take(64) {
            for method in &class.methods {
                let Some(name) = scope_name(db, method) else {
                    continue;
                };
                if output
                    .iter()
                    .any(|member: &MemberRef| member.name.eq_ignore_ascii_case(&name))
                {
                    continue;
                }
                let mut exposed = method.clone();
                exposed.name = name;
                exposed.params = method
                    .params
                    .iter()
                    .skip(1)
                    .map(|parameter| {
                        let mut parameter = parameter.clone();
                        parameter.ty = parameter.ty.substitute(Some(model), &bindings);
                        parameter
                    })
                    .collect();
                exposed.return_type = scope_return(
                    &method.return_type.substitute(Some(model), &bindings),
                    model,
                    receiver,
                );
                exposed.declared_return = Some(exposed.return_type.clone());
                exposed.visibility = Visibility::Public;
                exposed.is_static = false;
                exposed.magic = true;
                exposed.description = "Local Eloquent scope".into();
                output.push(member(owner.clone(), exposed));
            }
        }
        output
    }
    pub(super) fn query_call(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
        name: &str,
        literal: Option<&str>,
        args: &[PhpType],
        call: Option<&PhpSyntaxNode>,
    ) -> Option<PhpType> {
        let model = self.builder_model(db, receiver)?;
        if let Some(scope) = self
            .scopes(db, receiver, &model)
            .into_iter()
            .find(|method| method.name.eq_ignore_ascii_case(name))
        {
            // A concrete builder declaration takes precedence over a model scope.
            if db.hierarchy(receiver).iter().any(|(class, _)| {
                class
                    .methods
                    .iter()
                    .any(|method| !method.magic && method.name.eq_ignore_ascii_case(name))
            }) {
                return None;
            }
            let method = scope.method?;
            if let Some(call) = call {
                let mut context = db.dependent_call_context(
                    Some(&method.location),
                    Some(&model),
                    &method.params,
                    &method.templates,
                    call,
                    args,
                );
                if let Some(original) = db
                    .file_model(&method.location.path)
                    .and_then(|model| {
                        model
                            .classes
                            .iter()
                            .flat_map(|class| &class.methods)
                            .find(|original| original.location == method.location)
                            .cloned()
                    })
                    .and_then(|original| original.params.first().cloned())
                {
                    context.parameters.push((original.name, receiver.clone()));
                }
                return Some(scope_return(
                    &db.evaluate_dependent_type(&method.return_type, &context),
                    &model,
                    receiver,
                ));
            }
            return Some(method.return_type);
        }
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("where") && name.len() > 5 {
            let column = snake(&name[5..]);
            if model.class_names().iter().any(|model| {
                self.column_names(db, model)
                    .iter()
                    .any(|field| field.name == column)
            }) {
                return Some(receiver.clone());
            }
        }
        if matches!(lower.as_str(), "get" | "findmany" | "hydrate" | "fromquery") {
            return Some(self.collection_for_model(db, &model, PhpType::Int));
        }
        if lower == "pluck" {
            let value = self.attribute_type(db, &model, literal, args.first());
            let key = args
                .get(1)
                .map(|key| self.attribute_type(db, &model, key.literal_string(), Some(key)))
                .unwrap_or(PhpType::Int);
            return Some(generic(SUPPORT, vec![key, value]));
        }
        if lower == "value" {
            return Some(PhpType::nullable(self.attribute_type(
                db,
                &model,
                literal,
                args.first(),
            )));
        }
        let (_, ty) = forwarded_methods()
            .into_iter()
            .find(|(method, _)| method.eq_ignore_ascii_case(name))?;
        Some(bind_static(&ty, &model, receiver))
    }
    pub(super) fn attribute_type(
        &self,
        db: &PhpDb,
        model: &PhpType,
        literal: Option<&str>,
        argument: Option<&PhpType>,
    ) -> PhpType {
        let name = argument.and_then(PhpType::literal_string).or(literal);
        let Some(name) = name else {
            return PhpType::Mixed;
        };
        let name = name.rsplit('.').next().unwrap_or(name);
        PhpType::union(model.members().iter().map(|model| {
            db.member(model, MemberKind::Property, name)
                .map_or(PhpType::Mixed, |member| member.ty)
        }))
    }
    pub(super) fn collection_for_model(
        &self,
        db: &PhpDb,
        model: &PhpType,
        key: PhpType,
    ) -> PhpType {
        if model.members().len() > 1 {
            return generic(COLLECTION, vec![key, model.clone()]);
        }
        for (class, _) in db.hierarchy(model).into_iter().take(32) {
            let selected = attribute_class(
                db,
                &class,
                "Illuminate\\Database\\Eloquent\\Attributes\\CollectedBy",
            )
            .or_else(|| {
                class
                    .methods
                    .iter()
                    .find(|method| {
                        method.name.eq_ignore_ascii_case("newCollection") && !method.magic
                    })
                    .map(|method| {
                        super::factories::returned_class(db, method)
                            .unwrap_or_else(|| method.return_type.clone())
                    })
            });
            if let Some(ty) = selected {
                if let Some((fqn, args)) = named_type(&ty) {
                    if !fqn.eq_ignore_ascii_case(COLLECTION) && db.is_subclass(fqn, COLLECTION) {
                        if !args.is_empty() {
                            return ty;
                        }
                        if let Some(class) = db.class(fqn) {
                            return generic(
                                fqn,
                                class
                                    .templates
                                    .iter()
                                    .map(|(name, _)| {
                                        if name == "TKey" {
                                            key.clone()
                                        } else if matches!(name.as_str(), "TModel" | "TValue") {
                                            model.clone()
                                        } else {
                                            PhpType::Mixed
                                        }
                                    })
                                    .collect(),
                            );
                        }
                    }
                }
            }
        }
        generic(COLLECTION, vec![key, model.clone()])
    }
    pub(super) fn collection_context(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
    ) -> Option<(PhpType, PhpType, bool)> {
        let (fqn, args) = named_type(receiver)?;
        let eloquent = fqn.eq_ignore_ascii_case(COLLECTION) || db.is_subclass(fqn, COLLECTION);
        if !(eloquent || fqn.eq_ignore_ascii_case(SUPPORT) || db.is_subclass(fqn, SUPPORT)) {
            return None;
        }
        if args.len() >= 2 {
            return Some((args[0].clone(), args[1].clone(), eloquent));
        }
        for (class, bindings) in db.hierarchy(receiver) {
            if class.fqn.eq_ignore_ascii_case(COLLECTION) || class.fqn.eq_ignore_ascii_case(SUPPORT)
            {
                let key = bindings
                    .iter()
                    .find(|(name, _)| name == "TKey")
                    .map_or(PhpType::Mixed, |(_, ty)| ty.clone());
                let value = bindings
                    .iter()
                    .find(|(name, _)| matches!(name.as_str(), "TModel" | "TValue"))
                    .map_or(PhpType::Mixed, |(_, ty)| ty.clone());
                return Some((key, value, eloquent));
            }
        }
        None
    }
    pub(super) fn collection_call(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
        name: &str,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        let (key, value, eloquent) = self.collection_context(db, receiver)?;
        let collection = || receiver.clone();
        let lower = name.to_ascii_lowercase();
        Some(match lower.as_str() {
            "first" | "last" => {
                PhpType::union([value, args.get(1).cloned().unwrap_or(PhpType::Null)])
            }
            "firstwhere" => PhpType::nullable(value),
            "get" => PhpType::union([value, args.get(1).cloned().unwrap_or(PhpType::Null)]),
            "firstorfail" | "sole" => value,
            "find" | "findorfail" => {
                if args
                    .first()
                    .is_some_and(|argument| argument.collection_view().is_some())
                {
                    collection()
                } else if lower == "findorfail" {
                    value
                } else {
                    PhpType::union([value, args.get(1).cloned().unwrap_or(PhpType::Null)])
                }
            }
            "all" => PhpType::array(key, value),
            "toarray" => PhpType::array(
                key,
                if eloquent {
                    PhpType::array(PhpType::String, PhpType::Mixed)
                } else {
                    value
                },
            ),
            "tobase" => generic(SUPPORT, vec![key, value]),
            "toquery" if eloquent => generic(BUILDER, vec![value]),
            "values" => {
                if eloquent {
                    self.rebind_collection(db, receiver, PhpType::Int, value.clone(), true)
                } else {
                    generic(SUPPORT, vec![PhpType::Int, value])
                }
            }
            "keys" => generic(SUPPORT, vec![PhpType::Int, key]),
            "modelkeys" if eloquent => {
                let ty = primary_key(db, &value)
                    .and_then(|primary| db.member(&value, MemberKind::Property, &primary))
                    .map(|property| property.ty.without_null())
                    .filter(PhpType::is_known)
                    .unwrap_or_else(|| PhpType::union([PhpType::Int, PhpType::String]));
                generic(SUPPORT, vec![PhpType::Int, ty])
            }
            "pluck" => {
                let result = self.attribute_type(db, &value, literal, args.first());
                let key = args
                    .get(1)
                    .map(|key| self.attribute_type(db, &value, key.literal_string(), Some(key)))
                    .unwrap_or(PhpType::Int);
                generic(SUPPORT, vec![key, result])
            }
            "map" | "mapinto" | "mapwithkeys" => {
                let result = if lower == "mapinto" {
                    match args.first() {
                        Some(PhpType::ClassString(Some(class))) => (**class).clone(),
                        _ => PhpType::Mixed,
                    }
                } else {
                    args.first()
                        .and_then(PhpType::callable_signature)
                        .map_or(PhpType::Mixed, |signature| (*signature.return_type).clone())
                };
                let (key, result) = if lower == "mapwithkeys" {
                    result.iteration()
                } else {
                    (key, result)
                };
                if eloquent
                    && result.is_known()
                    && !result.class_names().is_empty()
                    && result.members().iter().all(|ty| {
                        ty.class_names()
                            .iter()
                            .any(|name| db.is_subclass(name, MODEL))
                    })
                {
                    self.rebind_collection(db, receiver, key, result, true)
                } else {
                    generic(SUPPORT, vec![key, result])
                }
            }
            "keyby" => {
                let key = self.attribute_type(db, &value, literal, args.first());
                if eloquent {
                    self.rebind_collection(db, receiver, key, value.clone(), true)
                } else {
                    generic(SUPPORT, vec![key, value])
                }
            }
            "filter" | "reject" | "where" | "wherein" | "wherenotin" | "wherenull"
            | "wherenotnull" | "wherebetween" | "sort" | "sortby" | "sortbydesc" | "reverse"
            | "shuffle" | "take" | "skip" | "slice" | "unique" | "diff" | "intersect"
            | "except" | "only" | "fresh" | "load" | "loadmissing" | "append" | "makevisible"
            | "makehidden" | "setvisible" | "sethidden" | "withoutappends" => collection(),
            "count" => PhpType::Int,
            "isempty" | "isnotempty" | "contains" | "containsstrict" => PhpType::Bool,
            _ => return None,
        })
    }
}

pub(super) fn primary_key(db: &PhpDb, receiver: &PhpType) -> Option<String> {
    if native_override(db, receiver, "getKeyName") {
        return None;
    }
    let Some(property) = db.member(receiver, MemberKind::Property, "primaryKey") else {
        return Some("id".into());
    };
    let parsed = db.parse(&property.location.path)?;
    let item = parsed
        .syntax_node()
        .covering_element(property.location.range)
        .ancestors()
        .find_map(ast::PropertyItem::cast)?;
    let value = item.default()?;
    let names =
        crate::php::names::NameContext::at(&parsed.syntax_node(), property.location.range.start());
    let receiver = PhpType::named(&property.class.fqn);
    let context = db.dependent_context(Some(&property.location), Some(&receiver));
    db.evaluate_constant_expression(value.syntax(), &names, &context)
        .literal_string()
        .map(str::to_string)
}

pub(super) fn native_override(db: &PhpDb, receiver: &PhpType, name: &str) -> bool {
    for (class, _) in db.hierarchy(receiver).into_iter().take(128) {
        if class
            .methods
            .iter()
            .any(|method| !method.magic && method.name.eq_ignore_ascii_case(name))
        {
            return !class
                .fqn
                .eq_ignore_ascii_case("Illuminate\\Database\\Concerns\\BuildsQueries")
                && !class.fqn.starts_with("Illuminate\\Database\\Eloquent\\")
                && !class.fqn.starts_with("Illuminate\\Support\\")
                && !class.fqn.starts_with("Illuminate\\Collections\\")
                && !class.fqn.starts_with("Illuminate\\Database\\Query\\");
        }
    }
    false
}

impl Eloquent {
    fn rebind_collection(
        &self,
        db: &PhpDb,
        receiver: &PhpType,
        key: PhpType,
        value: PhpType,
        eloquent: bool,
    ) -> PhpType {
        if let Some((fqn, args)) = named_type(receiver) {
            if fqn.eq_ignore_ascii_case(COLLECTION)
                || fqn.eq_ignore_ascii_case(SUPPORT)
                || db
                    .declared_class(fqn)
                    .is_some_and(|class| class.templates.len() == 2)
            {
                return generic(fqn, vec![key, value]);
            }
            if let Some((old_key, old_value, _)) = self.collection_context(db, receiver) {
                if old_key == key && old_value == value {
                    return receiver.clone();
                }
            }
            let _ = args;
        }
        generic(
            if eloquent { COLLECTION } else { SUPPORT },
            vec![key, value],
        )
    }
    pub(super) fn collection_methods(&self, db: &PhpDb, receiver: &PhpType) -> Vec<MemberRef> {
        if self.collection_context(db, receiver).is_none() {
            return Vec::new();
        }
        let Some((fqn, _)) = named_type(receiver) else {
            return Vec::new();
        };
        let Some(owner) = db.declared_class(fqn) else {
            return Vec::new();
        };
        [
            "first",
            "last",
            "firstWhere",
            "firstOrFail",
            "sole",
            "find",
            "findOrFail",
            "get",
            "all",
            "toArray",
            "toBase",
            "toQuery",
            "values",
            "keys",
            "modelKeys",
            "pluck",
            "map",
            "mapInto",
            "mapWithKeys",
            "keyBy",
            "filter",
            "reject",
            "where",
            "whereIn",
            "sortBy",
            "take",
            "skip",
            "unique",
            "load",
            "count",
            "isEmpty",
        ]
        .into_iter()
        .filter_map(|name| {
            let ret = self.collection_call(db, receiver, name, None, &[])?;
            let mut args = param("arguments", PhpType::Mixed, false);
            args.variadic = true;
            Some(member(
                owner.clone(),
                magic_method(
                    name,
                    ret,
                    false,
                    vec![args],
                    &owner.location,
                    "Typed Laravel collection",
                ),
            ))
        })
        .collect()
    }
}
