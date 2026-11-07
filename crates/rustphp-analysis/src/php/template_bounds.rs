//! `@template T of Bound` at call sites: an argument bound to a function- or
//! method-local template parameter must satisfy the template's declared
//! bound. Arguments whose value type is unknown, templates without a bound,
//! spread arguments and class-level (receiver) templates stay silent.
use super::signature::{declaration_at, strict_types};
use super::*;
use rustphp_semantic::php::phpdoc;
use rustphp_syntax::php::query::doc_comment;

/// A declared parameter and the bound of its template-typed PHPDoc type.
struct BoundParam {
    name: String,
    variadic: bool,
    bound: Option<(String, PhpType)>,
}

impl Cx<'_> {
    pub(super) fn template_bounds(&mut self, node: &PhpSyntaxNode) {
        if !matches!(
            kind(node),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr)
        ) {
            return;
        }
        let Some(args) = node.children().find_map(ast::ArgList::cast) else {
            return;
        };
        if args.is_first_class_callable()
            || args.is_partial_application()
            || args.args().any(|a| a.is_spread())
        {
            return;
        }
        let Some(callee) = self.callee(node) else {
            return;
        };
        let Some(parse) = self.db.parse(&callee.location.path) else {
            return;
        };
        let root = parse.syntax_node();
        let Some(decl) = declaration_at(&root, callee.location.range) else {
            return;
        };
        let Some(doc) = doc_comment(&decl) else {
            return;
        };
        let Some(func) = FunctionLike::cast(decl.clone()) else {
            return;
        };
        let mut names = NameContext::at(&root, decl.text_range().start());
        let local_templates = phpdoc::template_names(doc.text());
        if local_templates.is_empty() {
            return;
        }
        names.templates.extend(local_templates.iter().cloned());
        let block = phpdoc::parse(doc.text(), &names);
        let bounds: Vec<(String, PhpType)> = block
            .template_declarations
            .iter()
            .filter_map(|t| t.bound.clone().map(|bound| (t.name.clone(), bound)))
            .filter(|(_, bound)| bound.is_known() && !matches!(bound, PhpType::Mixed))
            .collect();
        if bounds.is_empty() {
            return;
        }
        // Parameter name → the bound of its template-typed PHPDoc type.
        let params: Vec<BoundParam> = func
            .params()
            .map(|param| {
                let name = param.name().unwrap_or_default();
                let documented = block
                    .params
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, ty)| ty);
                let bound = documented.and_then(|ty| match ty {
                    PhpType::Template(t) => bounds.iter().find(|(n, _)| n == t).cloned(),
                    _ => None,
                });
                BoundParam {
                    name,
                    variadic: param.is_variadic(),
                    bound,
                }
            })
            .collect();
        let strict = strict_types(&self.root);
        let mut position = 0usize;
        for arg in args.args() {
            let Some(value) = arg.value() else { continue };
            let param = match arg.name() {
                Some(name) => {
                    let name = name.name();
                    params.iter().find(|p| p.name == name)
                }
                None => {
                    let found = params
                        .get(position)
                        .or_else(|| params.last().filter(|p| p.variadic));
                    position += 1;
                    found
                }
            };
            let Some((template, bound)) = param.and_then(|p| p.bound.as_ref()) else {
                continue;
            };
            let Some(ty) = self.value_type(value.syntax()) else {
                continue;
            };
            if self.assignable(&ty, bound, strict) == Some(false) {
                self.problem(
                    ARGUMENT_TYPE,
                    value.syntax().text_range(),
                    format!(
                        "Expected parameter of type '{template} of {}', '{}' provided",
                        super::signature::show(bound),
                        super::signature::show(&ty)
                    ),
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "template_bounds_tests.rs"]
mod tests;
