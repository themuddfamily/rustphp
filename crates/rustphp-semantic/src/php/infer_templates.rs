//! Call argument association for generic bindings. Unknown supplied arguments
//! block defaults; omitted arguments permit declaration-order fallbacks.
use super::*;
use crate::php::model::ParamInfo;

pub(crate) fn call_bindings(
    templates: &[String],
    params: &[ParamInfo],
    call: &PhpSyntaxNode,
    args: &[PhpType],
) -> Vec<(String, PhpType)> {
    let list = call.children().find_map(ast::ArgList::cast);
    let Some(list) = list else {
        return bind_templates(templates, params.iter().map(|p| &p.ty), args);
    };
    let mut out: Vec<(String, PhpType)> = Vec::new();
    let mut position = 0;
    let mut uncertain_spread = false;
    for (argument, value) in list.args().zip(args) {
        if argument.is_spread() {
            uncertain_spread = true;
            continue;
        }
        let parameter = if let Some(name) = argument.name() {
            params
                .iter()
                .find(|p| p.name == name.name())
                .or_else(|| params.iter().find(|p| p.variadic))
        } else {
            let parameter = params
                .get(position)
                .or_else(|| params.last().filter(|p| p.variadic));
            if !parameter.is_some_and(|p| p.variadic) {
                position += 1;
            }
            parameter
        };
        let Some(parameter) = parameter else { continue };
        let ty = if parameter.variadic {
            match &parameter.ty {
                PhpType::Array { value, .. } => value.as_ref(),
                t => t,
            }
        } else {
            &parameter.ty
        };
        let inferred = bind_templates(templates, std::iter::once(ty), std::slice::from_ref(value));
        for (name, ty) in inferred {
            if let Some((_, existing)) = out.iter_mut().find(|(n, _)| n == &name) {
                if existing.is_mixed() && ty.is_known() {
                    *existing = ty;
                } else if existing.is_known() && ty.is_known() {
                    *existing = PhpType::union([existing.clone(), ty]);
                }
            } else {
                out.push((name, ty));
            }
        }
        // A supplied value that cannot determine its template must not be
        // mistaken for an omitted argument and replaced by a default.
        {
            for name in templates {
                if contains(ty, name) && !out.iter().any(|(n, _)| n == name) {
                    out.push((name.clone(), PhpType::Mixed));
                }
            }
        }
    }
    if uncertain_spread {
        for name in templates {
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), PhpType::Mixed));
            }
        }
    }
    out
}
fn contains(ty: &PhpType, name: &str) -> bool {
    match ty {
        PhpType::Collection(facts) => {
            contains(&facts.array, name)
                || facts
                    .tail
                    .as_ref()
                    .is_some_and(|(k, v)| contains(k, name) || contains(v, name))
        }
        PhpType::Template(n) => n == name,
        PhpType::Dependent(operator) => operator.operands().iter().any(|ty| contains(ty, name)),
        PhpType::CallableSignature(signature) => {
            signature.params.iter().any(|p| contains(&p.ty, name))
                || contains(&signature.return_type, name)
        }
        PhpType::Array { key, value } | PhpType::Iterable { key, value } => {
            contains(key, name) || contains(value, name)
        }
        PhpType::Named { args, .. } | PhpType::Union(args) | PhpType::Intersection(args) => {
            args.iter().any(|t| contains(t, name))
        }
        PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
            fields.iter().any(|(_, t, _)| contains(t, name))
        }
        PhpType::ClassString(Some(t)) => contains(t, name),
        _ => false,
    }
}
