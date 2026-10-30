//! Attribute deprecation consumers beyond function/class availability. Uses the
//! same diagnostic ID, suppression/profile policy and native strikeout styling.
use super::super::*;
use rustphp_semantic::php::{deprecation, model::Location};
impl Cx<'_> {
    pub(super) fn attribute_member_deprecation(&mut self, node: &PhpSyntaxNode) {
        if !matches!(
            kind(node),
            Some(
                N::PropertyFetch
                    | N::NullsafePropertyFetch
                    | N::StaticPropertyFetch
                    | N::ClassConstFetch
                    | N::ConstFetch
            )
        ) {
            return;
        }
        let Some(name) = node
            .children()
            .filter(|n| matches!(kind(n), Some(N::Identifier | N::Name | N::Variable)))
            .last()
        else {
            return;
        };
        let Some(resolved) =
            rustphp_semantic::php::query::resolve_at(self.db, self.path, name.text_range().start())
        else {
            return;
        };
        let Some(location) = resolved.location() else {
            return;
        };
        let Some(metadata) = deprecation::declaration(self.db, &location)
            .filter(|m| m.active_at(self.options.level()))
        else {
            return;
        };
        if self.inside_deprecated(name.text_range()) {
            return;
        }
        self.problem(
            registry::DEPRECATED,
            name.text_range(),
            metadata.message(&name.text().to_string()),
        );
    }
    pub(super) fn attribute_parameter_deprecation(&mut self, node: &PhpSyntaxNode) {
        let Some(callee) = self.callee(node) else {
            return;
        };
        let Some(parse) = self.db.parse(&callee.location.path) else {
            return;
        };
        let root = parse.syntax_node();
        let Some(decl) = deprecation::declaration_node(&root, callee.location.range) else {
            return;
        };
        let Some(function) = ast::FunctionLike::cast(decl) else {
            return;
        };
        let parameters: Vec<_> = function.params().collect();
        let Some(arguments) = node.children().find_map(ast::ArgList::cast) else {
            return;
        };
        for (index, arg) in arguments.args().enumerate() {
            if arg.is_spread() {
                return;
            }
            let name = arg.name().map(|n| n.name());
            let parameter = if let Some(name) = name {
                parameters
                    .iter()
                    .position(|p| p.name().as_deref() == Some(name.as_str()))
            } else {
                Some(index)
            };
            let parameter = parameter
                .filter(|index| *index < parameters.len())
                .or_else(|| {
                    parameters
                        .last()
                        .filter(|p| p.is_variadic())
                        .map(|_| parameters.len() - 1)
                });
            let Some(parameter) = parameter.and_then(|i| parameters.get(i)) else {
                continue;
            };
            let Some(variable) = parameter.variable() else {
                continue;
            };
            let location = Location {
                path: callee.location.path.clone(),
                range: variable.text_range(),
            };
            let Some(metadata) =
                deprecation::on_node(self.db, &location, &root, parameter.syntax())
                    .filter(|m| m.active_at(self.options.level()))
            else {
                continue;
            };
            if self.inside_deprecated(arg.syntax().text_range()) {
                continue;
            }
            self.problem(
                registry::DEPRECATED,
                arg.syntax().text_range(),
                metadata.message(&format!("parameter {}", variable.text())),
            );
        }
    }
}

#[cfg(test)]
#[path = "deprecation_tests.rs"]
mod tests;
