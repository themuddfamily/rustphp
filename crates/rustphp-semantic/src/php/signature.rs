//! Native PHP Parameter Info (Ctrl+P) and the callee lookup shared with
//! completion (named arguments, expected argument types) and Quick
//! Documentation: which function, method or constructor a call invokes, its
//! parameters (types resolved for the receiver, defaults, variadics, by-ref)
//! and the parameter the argument at the caret fills.

use std::path::Path;
use std::sync::Arc;

use rustphp_core::TextSize;
use rustphp_syntax::php::ast::{ArgList, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::db::{MemberKind, PhpDb};
use super::model::{ClassInfo, Location, ParamInfo};
use super::names::{NameContext, NameRole};
use super::query::{unit_at, Unit};
use super::types::{CallableParameter, CallableSignature, PhpType};
use crate::features::{SignatureHelp, SignatureLabel};

/// One callee's parameter declarations and retained coercion/default metadata.
/// Keeping these aligned prevents callers from losing native input semantics
/// while constructing dependent PHPDoc bindings.
pub(crate) struct CallParameterContext<'a> {
    pub params: &'a [ParamInfo],
    pub templates: &'a [String],
    pub native: &'a [Option<PhpType>],
    pub defaults: &'a [Option<PhpType>],
    /// Template declarations of a callable value (a call through a location
    /// reads its own declarations instead).
    pub declarations: &'a [super::phpdoc::TemplateDeclaration],
}

/// A function, method or constructor a call invokes.
#[derive(Clone, Debug, PartialEq)]
pub struct Callee {
    /// `strlen`, `User::find`, `User::__construct`.
    pub display: String,
    pub name: String,
    pub params: Vec<ParamInfo>,
    pub return_type: PhpType,
    pub location: Option<Location>,
    pub description: String,
    pub deprecated: bool,
    /// A constructor (`new`, attributes): no return type is shown.
    pub constructor: bool,
    /// `@throws` classes of the callee.
    pub throws: Vec<String>,
}

pub(crate) fn first_name_text(node: &PhpSyntaxNode) -> Option<String> {
    let name = node.children().find(|c| c.kind().node() == Some(N::Name))?;
    rustphp_syntax::php::ast::significant_tokens(&name)
        .next()
        .map(|t| t.text().to_string())
}

pub(crate) fn identifier_text(node: &PhpSyntaxNode) -> Option<String> {
    let ident = node
        .children()
        .find(|c| c.kind().node() == Some(N::Identifier))?;
    rustphp_syntax::php::ast::significant_tokens(&ident)
        .next()
        .map(|t| t.text().to_string())
}

/// The class a `self`/`static`/`parent`/class name refers to.
pub(crate) fn class_of_name(
    text: &str,
    names: &NameContext,
    class: Option<&Arc<ClassInfo>>,
) -> Option<String> {
    match text.to_ascii_lowercase().as_str() {
        "self" | "static" => class.map(|c| c.fqn.clone()),
        "parent" => class.and_then(|c| c.parent.clone()),
        _ => Some(names.resolve_class_name(text)),
    }
}

/// The receiver type of a static access (`A::`, `self::`, `$obj::`).
pub(crate) fn static_receiver(unit: &Unit, receiver: &PhpSyntaxNode) -> Option<PhpType> {
    if receiver.kind().node() == Some(N::Name) {
        let text = rustphp_syntax::php::ast::significant_tokens(receiver)
            .next()?
            .text()
            .to_string();
        let fqn = class_of_name(&text, &unit.names, unit.class.as_ref())?;
        return Some(PhpType::named(fqn));
    }
    let ty = unit.types.type_of(receiver)?.without_null();
    match ty {
        PhpType::ClassString(Some(inner)) => Some(*inner),
        t => Some(t),
    }
}

fn constructor(db: &PhpDb, fqn: &str) -> Option<Callee> {
    let class = db.class(fqn)?;
    let ty = class.self_type();
    let ctor = db.member(&ty, MemberKind::Method, "__construct");
    let (params, location, description, deprecated, throws) = match ctor.and_then(|m| m.method) {
        Some(m) => (
            m.params,
            Some(m.location),
            m.description,
            m.deprecated,
            m.throws,
        ),
        None => (
            Vec::new(),
            Some(class.location.clone()),
            class.description.clone(),
            class.deprecated,
            Vec::new(),
        ),
    };
    Some(Callee {
        display: class.name.clone(),
        name: "__construct".into(),
        params,
        return_type: ty,
        location,
        description,
        deprecated,
        constructor: true,
        throws,
    })
}

/// The callee of a call-like node (`FuncCall`, `MethodCall`,
/// `NullsafeMethodCall`, `StaticCall`, `NewExpr`, `Attribute`).
fn callee_of_raw(db: &PhpDb, unit: &Unit, call: &PhpSyntaxNode) -> Option<Callee> {
    match call.kind().node()? {
        N::FuncCall => {
            if let Some(receiver) = call
                .first_child()
                .filter(|n| n.kind().node() != Some(N::Name))
            {
                let ty = unit.types.type_of(&receiver)?;
                if let Some(signature) = ty.members().iter().find_map(|t| t.callable_signature()) {
                    return Some(callable_callee(
                        signature,
                        receiver.text().to_string().trim(),
                    ));
                }
                let member = db.member(ty, MemberKind::Method, "__invoke")?;
                let method = member.method?;
                return Some(Callee {
                    display: receiver.text().to_string().trim().to_string(),
                    name: "__invoke".into(),
                    params: method.params,
                    return_type: member.ty,
                    location: Some(method.location),
                    description: method.description,
                    deprecated: method.deprecated,
                    constructor: false,
                    throws: method.throws,
                });
            }
            let text = first_name_text(call)?;
            let candidates = unit
                .names
                .resolve_function_or_constant(&text, NameRole::Function);
            let f = db.first_function(&candidates)?;
            Some(Callee {
                display: f.name.clone(),
                name: f.name.clone(),
                params: f.params.clone(),
                return_type: f.return_type.clone(),
                location: Some(f.location.clone()),
                description: f.description.clone(),
                deprecated: f.deprecated,
                constructor: false,
                throws: f.throws.clone(),
            })
        }
        N::MethodCall | N::NullsafeMethodCall | N::StaticCall => {
            let receiver = call.first_child()?;
            let name = identifier_text(call)?;
            let ty = if call.kind().node() == Some(N::StaticCall) {
                static_receiver(unit, &receiver)?
            } else {
                unit.types.type_of(&receiver)?.without_null()
            };
            if name.eq_ignore_ascii_case("__invoke") {
                if let Some(signature) = ty.callable_signature() {
                    return Some(callable_callee(signature, "__invoke"));
                }
            }
            let m = db.member(&ty, MemberKind::Method, &name)?;
            let method = m.method?;
            Some(Callee {
                display: format!("{}::{}", m.class.name, method.name),
                name: method.name.clone(),
                params: method.params.clone(),
                return_type: m.ty.clone(),
                location: Some(method.location.clone()),
                description: method.description.clone(),
                deprecated: method.deprecated,
                constructor: false,
                throws: method.throws.clone(),
            })
        }
        N::NewExpr | N::AnonymousClass | N::Attribute => {
            if call.kind().node() == Some(N::AnonymousClass)
                || call
                    .children()
                    .any(|n| n.kind().node() == Some(N::AnonymousClass))
            {
                let expression = if call.kind().node() == Some(N::AnonymousClass) {
                    call.parent()?
                } else {
                    call.clone()
                };
                if let Some(PhpType::AnonymousClass(identity)) = unit.types.type_of(&expression) {
                    return constructor(db, identity.key());
                }
                return None;
            }
            let text = first_name_text(call)?;
            let fqn = class_of_name(&text, &unit.names, unit.class.as_ref())?;
            constructor(db, &fqn)
        }
        _ => None,
    }
}

/// Resolve dependent return/parameter types against this actual invocation.
pub fn callee_of(db: &PhpDb, unit: &Unit, call: &PhpSyntaxNode) -> Option<Callee> {
    let mut callee = callee_of_raw(db, unit, call)?;
    let receiver = call
        .first_child()
        .and_then(|node| match call.kind().node() {
            Some(N::StaticCall) => static_receiver(unit, &node),
            Some(N::MethodCall | N::NullsafeMethodCall) => unit.types.type_of(&node).cloned(),
            _ => None,
        });
    let list = call.children().find_map(ArgList::cast);
    let args = list
        .as_ref()
        .map(|list| {
            list.args()
                .map(|argument| {
                    argument
                        .value()
                        .and_then(|value| unit.types.type_of(value.syntax()).cloned())
                        .unwrap_or(PhpType::Mixed)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let declarations = callee
        .location
        .as_ref()
        .map(|location| db.call_template_declarations(location, receiver.as_ref()))
        .unwrap_or_default();
    let templates = declarations
        .iter()
        .map(|declaration| declaration.name.clone())
        .collect::<Vec<_>>();
    let mut context = if list
        .as_ref()
        .is_some_and(|list| list.is_first_class_callable())
    {
        let mut context = db.dependent_context(callee.location.as_ref(), receiver.as_ref());
        context.preserve_unbound = true;
        context
    } else {
        db.dependent_call_context(
            callee.location.as_ref(),
            receiver.as_ref(),
            &callee.params,
            &templates,
            call,
            &args,
        )
    };
    // A dynamic callable owns its generic declarations without a source location.
    if callee.location.is_none() {
        if let Some(signature) = call
            .first_child()
            .and_then(|node| unit.types.type_of(&node))
            .and_then(PhpType::callable_signature)
        {
            context = callable_call_context(db, signature, call, &args);
        }
    }
    for param in &mut callee.params {
        param.ty = db.evaluate_dependent_type(&param.ty, &context);
    }
    callee.return_type = db.evaluate_dependent_type(&callee.return_type, &context);
    Some(callee)
}

/// Every declaration of the called method through the receiver's
/// hierarchy with a distinct parameter list (a real method next to an
/// `@method` overload, a parent's different signature): Parameter Info
/// overloads. Functions and constructors have one.
pub fn overloads_of(db: &PhpDb, unit: &Unit, call: &PhpSyntaxNode) -> Vec<Callee> {
    let args = call
        .children()
        .find_map(ArgList::cast)
        .map(|list| {
            list.args()
                .map(|argument| {
                    argument
                        .value()
                        .and_then(|value| unit.types.type_of(value.syntax()).cloned())
                        .unwrap_or(PhpType::Mixed)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if call.kind().node() == Some(N::FuncCall) {
        if let Some(receiver) = call
            .first_child()
            .filter(|n| n.kind().node() != Some(N::Name))
        {
            if let Some(ty) = unit.types.type_of(&receiver) {
                let signatures = ty
                    .members()
                    .iter()
                    .filter_map(|t| t.callable_signature())
                    .map(|signature| {
                        let mut callee =
                            callable_callee(signature, receiver.text().to_string().trim());
                        let context = callable_call_context(db, signature, call, &args);
                        for param in &mut callee.params {
                            param.ty = db.evaluate_dependent_type(&param.ty, &context);
                        }
                        callee.return_type =
                            db.evaluate_dependent_type(&callee.return_type, &context);
                        callee
                    })
                    .collect::<Vec<_>>();
                if !signatures.is_empty() {
                    return signatures;
                }
            }
        }
    }
    let Some(first) = callee_of(db, unit, call) else {
        return Vec::new();
    };
    let mut out = vec![first];
    // Runtime stubs can declare a function more than once (`strtr` has
    // signatures with two and three arguments). Preserve both in Parameter Info.
    if call.kind().node() == Some(N::FuncCall) {
        if let Some(location) = out[0].location.clone() {
            if let Some(model) = db.file_model(&location.path) {
                let name = out[0].name.clone();
                let display = out[0].display.clone();
                for function in model
                    .functions
                    .iter()
                    .filter(|f| f.name.eq_ignore_ascii_case(&name))
                {
                    let same = out.iter().any(|c| {
                        c.params.len() == function.params.len()
                            && c.params
                                .iter()
                                .zip(&function.params)
                                .all(|(a, b)| a.name == b.name && a.ty == b.ty)
                    });
                    if !same {
                        out.push(Callee {
                            display: display.clone(),
                            name: function.name.clone(),
                            params: function.params.clone(),
                            return_type: function.return_type.clone(),
                            location: Some(function.location.clone()),
                            description: function.description.clone(),
                            deprecated: function.deprecated,
                            constructor: false,
                            throws: function.throws.clone(),
                        });
                    }
                }
            }
        }
        return out;
    }
    if !matches!(
        call.kind().node(),
        Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
    ) {
        return out;
    }
    let Some(receiver) = call.first_child() else {
        return out;
    };
    let ty = if call.kind().node() == Some(N::StaticCall) {
        static_receiver(unit, &receiver)
    } else {
        unit.types.type_of(&receiver).map(|t| t.without_null())
    };
    let (Some(ty), Some(name)) = (ty, identifier_text(call)) else {
        return out;
    };
    let receiver_ty = ty.clone();
    for (class, bindings) in db.hierarchy(&ty) {
        for method in class
            .methods
            .iter()
            .filter(|m| m.name.eq_ignore_ascii_case(&name))
        {
            let resolve = |t: &PhpType| t.substitute(Some(&receiver_ty), &bindings);
            let params: Vec<ParamInfo> = method
                .params
                .iter()
                .map(|p| ParamInfo {
                    ty: resolve(&p.ty),
                    ..p.clone()
                })
                .collect();
            let same = out.iter().any(|c| {
                c.params.len() == params.len()
                    && c.params
                        .iter()
                        .zip(&params)
                        .all(|(a, b)| a.name == b.name && a.ty == b.ty)
            });
            if same {
                continue;
            }
            out.push(Callee {
                display: format!("{}::{}", class.name, method.name),
                name: method.name.clone(),
                params,
                return_type: resolve(&method.return_type),
                location: Some(method.location.clone()),
                description: method.description.clone(),
                deprecated: method.deprecated,
                constructor: false,
                throws: method.throws.clone(),
            });
        }
        // A declared method wins name resolution, but class PHPDoc can still
        // document additional signatures of that same method.
        if let Some(doc) = super::docs::doc_comment_at(db, &class.location) {
            if let Some(parse) = db.parse(&class.location.path) {
                let names = NameContext::at(&parse.syntax_node(), class.location.range.start());
                for method in super::phpdoc::parse(&doc, &names)
                    .methods
                    .into_iter()
                    .filter(|m| m.name.eq_ignore_ascii_case(&name))
                {
                    let params: Vec<ParamInfo> = method
                        .params
                        .iter()
                        .map(|(name, ty)| ParamInfo {
                            name: name.clone(),
                            ty: ty.substitute(Some(&receiver_ty), &bindings),
                            has_default: false,
                            default: None,
                            variadic: false,
                            by_ref: false,
                            promoted: false,
                        })
                        .collect();
                    if out.iter().any(|c| {
                        c.params.len() == params.len()
                            && c.params
                                .iter()
                                .zip(&params)
                                .all(|(a, b)| a.name == b.name && a.ty == b.ty)
                    }) {
                        continue;
                    }
                    out.push(Callee {
                        display: format!("{}::{}", class.name, method.name),
                        name: method.name,
                        params,
                        return_type: method.return_type.substitute(Some(&receiver_ty), &bindings),
                        location: Some(class.location.clone()),
                        description: String::new(),
                        deprecated: class.deprecated,
                        constructor: false,
                        throws: Vec::new(),
                    });
                }
            }
        }
    }
    out
}

/// Renders a type with short names where the context resolves them
/// (`User` when imported, else `\App\Models\User`).
pub fn short_type(ty: &PhpType, names: &NameContext) -> String {
    if let PhpType::Union(items) = ty {
        if let [a, b] = items.as_slice() {
            let other = match (a, b) {
                (PhpType::Null, t) | (t, PhpType::Null) => Some(t),
                _ => None,
            };
            if let Some(t) = other.filter(|t| !matches!(t, PhpType::Union(_) | PhpType::Mixed)) {
                return format!("?{}", short_type(t, names));
            }
        }
    }
    let text = ty.to_string();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    let mut quote = None;
    while let Some((i, c)) = chars.next() {
        if let Some(delimiter) = quote {
            out.push(c);
            if c == '\\' {
                if let Some((_, next)) = chars.next() {
                    out.push(next)
                }
            } else if c == delimiter {
                quote = None;
            }
            continue;
        }
        if matches!(c, '\'' | '"') {
            quote = Some(c);
            out.push(c);
            continue;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut end = i + 1;
        while let Some(&(j, d)) = chars.peek() {
            if d.is_alphanumeric() || d == '_' || d == '\\' || !d.is_ascii() {
                end = j + d.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        let fqn = &text[i + 1..end];
        let short = fqn.rsplit('\\').next().unwrap_or(fqn);
        if names.resolve_class_name(short).eq_ignore_ascii_case(fqn) {
            out.push_str(short);
        } else {
            out.push('\\');
            out.push_str(fqn);
        }
    }
    out
}

/// One parameter as PHP declares it: `?User $user = null`, `string ...$parts`.
pub fn param_text(p: &ParamInfo, names: &NameContext) -> String {
    let mut out = String::new();
    let ty = if p.variadic {
        match &p.ty {
            PhpType::Array { value, .. } => (**value).clone(),
            t => t.clone(),
        }
    } else {
        p.ty.clone()
    };
    if ty.is_known() {
        out.push_str(&short_type(&ty, names));
        out.push(' ');
    }
    if p.by_ref {
        out.push('&');
    }
    if p.variadic {
        out.push_str("...");
    }
    if !p.name.is_empty() {
        out.push('$');
        out.push_str(&p.name);
    } else {
        out = out.trim_end().to_string();
    }
    if let Some(default) = &p.default {
        out.push_str(" = ");
        out.push_str(default);
    }
    out
}

/// The signature label and parameter ranges of `callee`.
pub fn signature_label(callee: &Callee, names: &NameContext) -> SignatureLabel {
    let mut label = String::new();
    let mut params = Vec::new();
    label.push_str(&callee.display);
    label.push('(');
    for (i, p) in callee.params.iter().enumerate() {
        if i > 0 {
            label.push_str(", ");
        }
        let start = label.len();
        label.push_str(&param_text(p, names));
        params.push((start, label.len()));
    }
    label.push(')');
    if !callee.constructor && callee.return_type.is_known() {
        label.push_str(": ");
        label.push_str(&short_type(&callee.return_type, names));
    }
    SignatureLabel {
        label,
        params,
        active: None,
    }
}

/// The call whose argument list contains `offset` and the argument index
/// (commas before the offset) or the named argument at it.
pub fn call_at(
    root: &PhpSyntaxNode,
    offset: TextSize,
) -> Option<(PhpSyntaxNode, usize, Option<String>)> {
    let mut token = significant_token_at(root, offset)?;
    // Trailing whitespace may hang off an outer node: use the token before it.
    while token.kind().is_trivia() {
        token = token.prev_token()?;
    }
    let start = token.parent()?;
    for node in start.ancestors() {
        if node.kind().node() != Some(N::ArgList) {
            continue;
        }
        let open = node
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind().token() == Some(T::LParen))?;
        let close = node
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind().token() == Some(T::RParen));
        if offset <= open.text_range().start()
            || close.is_some_and(|c| offset > c.text_range().start())
        {
            continue;
        }
        let index = node
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind().token() == Some(T::Comma) && t.text_range().end() <= offset)
            .count();
        // `name: value` at the caret.
        let named = node
            .children()
            .filter(|a| a.kind().node() == Some(N::Arg))
            .filter(|a| a.text_range().start() <= offset)
            .last()
            // The caret's argument: no comma between it and the caret.
            .filter(|a| {
                !node
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .any(|t| {
                        t.kind().token() == Some(T::Comma)
                            && t.text_range().start() >= a.text_range().end()
                            && t.text_range().end() <= offset
                    })
            })
            .and_then(|arg| {
                let mut tokens = arg
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| !t.kind().is_trivia());
                let name = tokens.next()?;
                let colon = tokens.next()?;
                (colon.kind().token() == Some(T::Colon)
                    && matches!(name.kind().token(), Some(T::String))
                    && colon.text_range().end() <= offset)
                    .then(|| name.text().to_string())
            });
        let call = node.parent()?;
        return Some((call, index, named));
    }
    None
}

/// The parameter an argument fills.
pub fn active_param(params: &[ParamInfo], index: usize, named: Option<&str>) -> Option<usize> {
    if let Some(name) = named {
        return params.iter().position(|p| p.name == name);
    }
    if index < params.len() {
        return Some(index);
    }
    params
        .last()
        .filter(|p| p.variadic)
        .map(|_| params.len() - 1)
}

/// Parameter Info at `offset` of `path` (the text is the database's
/// current one for the file: set its overlay first).
pub fn signature_help(db: &PhpDb, path: &Path, offset: TextSize) -> Option<SignatureHelp> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let (call, index, named) = call_at(&root, offset)?;
    let unit = unit_at(db, path, &root, call.text_range().start());
    let callees = overloads_of(db, &unit, &call);
    let labels: Vec<SignatureLabel> = callees
        .iter()
        .map(|callee| {
            let mut label = signature_label(callee, &unit.names);
            label.active = active_param(&callee.params, index, named.as_deref());
            label
        })
        .collect();
    // The first overload that takes the argument at the caret.
    let active_signature = labels.iter().position(|l| l.active.is_some()).unwrap_or(0);
    let callee = callees.get(active_signature)?;
    let label = labels.get(active_signature)?.clone();
    let docstring = Some(callee.description.trim().to_string()).filter(|d| !d.is_empty());
    Some(SignatureHelp {
        label: label.label.clone(),
        params: label.params.clone(),
        active: label.active,
        docstring,
        overloads: labels.len(),
        signatures: labels,
        active_signature,
    })
}

/// Bind dynamic callable arguments without treating an omitted optional value
/// as an unknown supplied value. Generic defaults may depend on these values.
pub fn callable_call_context(
    db: &PhpDb,
    signature: &CallableSignature,
    call: &PhpSyntaxNode,
    args: &[PhpType],
) -> super::types::DependentContext {
    let params = callable_parameters(signature);
    let mut templates = signature
        .templates
        .iter()
        .map(|d| d.name.clone())
        .collect::<Vec<_>>();
    super::infer::callable::collect_templates(&signature.return_type, &mut templates);
    for parameter in &signature.params {
        super::infer::callable::collect_templates(&parameter.ty, &mut templates);
    }

    let mut context = db.dependent_call_context_with_native(
        None,
        None,
        CallParameterContext {
            params: &params,
            templates: &templates,
            native: &signature.native_params,
            defaults: &signature.defaults,
            declarations: &signature.templates,
        },
        call,
        args,
    );
    let mut symbolic = context.clone();
    symbolic.preserve_unbound = true;
    let declarations = signature
        .templates
        .iter()
        .map(|declaration| super::phpdoc::TemplateDeclaration {
            name: declaration.name.clone(),
            variance: declaration.variance,
            bound: declaration
                .bound
                .as_ref()
                .map(|t| db.evaluate_dependent_type(t, &symbolic)),
            default: declaration
                .default
                .as_ref()
                .map(|t| db.evaluate_dependent_type(t, &symbolic)),
        })
        .collect::<Vec<_>>();
    context.bindings = super::phpdoc::complete_template_bindings(
        &declarations,
        &context.bindings,
        |value, bound| db.template_default_compatible(value, bound),
    );
    context
}

/// Parameter metadata for signature help, named arguments and generic binding.
pub fn callable_parameters(signature: &CallableSignature) -> Vec<ParamInfo> {
    signature
        .params
        .iter()
        .map(|p| ParamInfo {
            name: p.name.clone().unwrap_or_default(),
            ty: if p.variadic {
                PhpType::array(PhpType::Int, p.ty.clone())
            } else {
                p.ty.clone()
            },
            has_default: p.optional,
            default: if p.optional && !p.variadic {
                Some("...".into())
            } else {
                None
            },
            variadic: p.variadic,
            by_ref: p.by_ref,
            promoted: false,
        })
        .collect()
}
fn callable_callee(signature: &CallableSignature, display: &str) -> Callee {
    Callee {
        display: display.into(),
        name: display.into(),
        params: callable_parameters(signature),
        return_type: (*signature.return_type).clone(),
        location: None,
        description: String::new(),
        deprecated: false,
        constructor: false,
        throws: Vec::new(),
    }
}
/// Return-by-reference belongs to the header; references in parameter types or
/// the body must not turn an ordinary closure into a reference-returning one.
pub fn returns_by_reference(node: &PhpSyntaxNode) -> bool {
    use rustphp_syntax::php::ast::{FunctionLike, PhpAstNode};
    FunctionLike::cast(node.clone()).is_some_and(|function| function.by_ref())
}
/// A first-class callable retains the callable's documented contract, including
/// generic defaults, rather than invoking its body when the value is created.
pub fn callable_contract(
    db: &PhpDb,
    callee: &Callee,
    receiver: Option<&PhpType>,
    is_closure: bool,
) -> CallableSignature {
    let by_ref = callee
        .location
        .as_ref()
        .and_then(|location| db.parse(&location.path).map(|p| (location, p)))
        .is_some_and(|(location, parse)| {
            parse
                .syntax_node()
                .covering_element(location.range)
                .ancestors()
                .find(|n| matches!(n.kind().node(), Some(N::FunctionDecl | N::MethodDecl)))
                .is_some_and(|node| returns_by_reference(&node))
        });
    CallableSignature {
        params: callee
            .params
            .iter()
            .map(|p| CallableParameter {
                name: Some(p.name.clone()),
                ty: if p.variadic {
                    match &p.ty {
                        PhpType::Array { value, .. } => (**value).clone(),
                        t => t.clone(),
                    }
                } else {
                    p.ty.clone()
                },
                optional: p.has_default || p.variadic,
                variadic: p.variadic,
                by_ref: p.by_ref,
            })
            .collect(),
        return_type: Box::new(callee.return_type.clone()),
        is_closure,
        by_ref,
        native_params: db.dependent_native_parameters(callee.location.as_ref(), &callee.params),
        defaults: db.dependent_parameter_defaults(
            callee.location.as_ref(),
            receiver,
            &callee.params,
        ),
        templates: callee
            .location
            .as_ref()
            .map(|l| db.call_template_declarations(l, receiver))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;

    fn db(files: &[(&str, &str)]) -> PhpDb {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        PhpDb::new(Arc::new(source))
    }

    fn help_at(db: &PhpDb, path: &str, text: &str) -> Option<SignatureHelp> {
        let offset = text.find('|').unwrap();
        let text = text.replace('|', "");
        db.set_overlay(path, &text);
        signature_help(db, Path::new(path), TextSize::new(offset as u32))
    }

    #[test]
    fn global_function_overloads_and_real_method_doc_overloads() {
        let db = db(&[
            (
                "/p/stubs.php",
                "<?php\nfunction strtr(string $string, string $from, string $to): string {}\nfunction strtr(string $string, array $replace_pairs): string {}\n",
            ),
            (
                "/p/Repo.php",
                "<?php namespace App;\n/**\n * @method static find(int $id, string $by)\n */\nclass Repo {\n public function find(int $id) {}\n}\n",
            ),
        ]);
        let h = help_at(&db, "/p/main.php", "<?php\nstrtr('a', |);\n").unwrap();
        assert_eq!(h.overloads, 2);
        let h = help_at(&db, "/p/main.php", "<?php\nstrtr('a', 'b', |);\n").unwrap();
        assert_eq!(h.active, Some(2));
        let h = help_at(
            &db,
            "/p/main.php",
            "<?php namespace App;\n(new Repo)->find(1, |);\n",
        )
        .unwrap();
        assert_eq!(h.overloads, 2, "{:?}", h.signatures);
        assert!(h.label.contains("string $by"), "{}", h.label);
        assert_eq!(
            h.active_signature, 1,
            "the extra argument selects the PHPDoc overload"
        );
        assert_eq!(h.active, Some(1));
        let named = help_at(
            &db,
            "/p/main.php",
            "<?php namespace App;\n(new Repo)->find(by: |'name', id: 1);\n",
        )
        .unwrap();
        assert_eq!(named.active_signature, 1);
        assert_eq!(
            named.active,
            Some(1),
            "named argument picks $by, not its call position"
        );
        assert_eq!(
            &named.label[named.params[1].0..named.params[1].1],
            "string $by"
        );
        let declared = help_at(
            &db,
            "/p/main.php",
            "<?php namespace App;\n(new Repo)->find(id: |1);\n",
        )
        .unwrap();
        assert_eq!(
            declared.active_signature, 0,
            "the real declaration remains first"
        );
        assert_eq!(declared.active, Some(0));
    }

    #[test]
    fn method_and_magic_method_overloads() {
        let db = db(&[(
            "/p/Q.php",
            "<?php namespace App;\nclass Base {\n public static function where(string $column, mixed $value = null): static {}\n}\n/** @method static static where(array $conditions) */\nclass Q extends Base {}\n",
        )]);
        let h = help_at(&db, "/p/m.php", "<?php namespace App;\nQ::where('a', |);\n").unwrap();
        assert_eq!(h.overloads, 2);
        assert_eq!(h.signatures.len(), 2);
        assert!(h
            .signatures
            .iter()
            .any(|s| s.label.contains("array $conditions")));
        // The second argument fits only the real method.
        assert!(h.label.contains("string $column"), "{}", h.label);
        assert_eq!(h.active, Some(1));
    }

    #[test]
    fn functions_methods_constructors_and_named_arguments() {
        let db = db(&[
            (
                "/p/User.php",
                "<?php namespace App;\nclass User {\n /** Creates a user. */\n public function __construct(string $name, int $age = 18, string ...$tags) {}\n /** Renames. */\n public function rename(string $to, bool &$changed = false): static { return $this; }\n public static function find(int $id): ?User {}\n}\n/** Greets. */\nfunction greet(User $user, string $greeting = 'Hello'): string {}\n",
            ),
        ]);
        let path = "/p/main.php";
        let h = help_at(&db, path, "<?php namespace App;\n$u = new User('a', |);\n").unwrap();
        assert_eq!(
            h.label,
            "User(string $name, int $age = 18, string ...$tags)"
        );
        assert_eq!(h.active, Some(1));
        assert_eq!(h.docstring.as_deref(), Some("Creates a user."));
        let h = help_at(&db, path, "<?php namespace App;\nnew User('a', 1, 'x', |\n").unwrap();
        assert_eq!(h.active, Some(2), "variadic");
        let h = help_at(
            &db,
            path,
            "<?php namespace App;\n$u = new User('a');\n$u->rename(|);\n",
        )
        .unwrap();
        assert_eq!(
            h.label,
            "User::rename(string $to, bool &$changed = false): User"
        );
        assert_eq!(
            &h.label[h.params[1].0..h.params[1].1],
            "bool &$changed = false"
        );
        let h = help_at(&db, path, "<?php namespace App;\ngreet(greeting: |);\n").unwrap();
        assert_eq!(h.active, Some(1), "named argument");
        assert_eq!(
            h.label,
            "greet(User $user, string $greeting = 'Hello'): string"
        );
        let h = help_at(&db, path, "<?php\nApp\\User::find(|);\n").unwrap();
        assert_eq!(h.label, "User::find(int $id): ?\\App\\User");
        assert!(help_at(&db, path, "<?php\nunknown(|);\n").is_none());
    }
}
