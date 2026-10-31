//! Attribute deprecation consumers beyond function/class availability. Uses the
//! same diagnostic ID, suppression/profile policy and native strikeout styling.
use super::super::*;
use rustphp_semantic::php::{deprecation, model::Location};
impl Cx<'_> {
    pub(super) fn attribute_member_deprecation(&mut self, node: &PhpSyntaxNode) {
        let Some((name, location)) = self.member_declaration(node) else {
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
    /// The declaration a property, class constant or constant reference
    /// names, with the reference's name node. Resolved through the unit's
    /// cached inference (`Cx::types`): a fresh `query::resolve_at` per node
    /// re-infers the enclosing function for every member access, which made
    /// inspections quadratic on large classes.
    fn member_declaration(&mut self, node: &PhpSyntaxNode) -> Option<(PhpSyntaxNode, Location)> {
        let member_location = |member: rustphp_semantic::php::MemberRef| {
            (!member.location.path.as_os_str().is_empty()).then_some(member.location)
        };
        match kind(node)? {
            N::PropertyFetch | N::NullsafePropertyFetch => {
                let receiver = node.first_child()?;
                let name = node
                    .children()
                    .filter(|n| kind(n) == Some(N::Identifier))
                    .last()?;
                let ty = self.type_of(&receiver)?.without_null();
                let member = self
                    .db
                    .member(&ty, MemberKind::Property, &name.text().to_string())?;
                Some((name, member_location(member)?))
            }
            N::StaticPropertyFetch => {
                let class = node.first_child()?;
                let name = node
                    .children()
                    .filter(|n| kind(n) == Some(N::Variable))
                    .last()
                    .filter(|n| *n != class)?;
                let ty = self.static_class_type(&class)?;
                let property = name.text().to_string();
                let member =
                    self.db
                        .member(&ty, MemberKind::Property, property.trim_start_matches('$'))?;
                Some((name, member_location(member)?))
            }
            N::ClassConstFetch => {
                let class = node.first_child()?;
                let name = node
                    .children()
                    .filter(|n| kind(n) == Some(N::Identifier))
                    .last()?;
                let ident = name.text().to_string();
                let ty = self.static_class_type(&class)?;
                if ident.eq_ignore_ascii_case("class") {
                    let fqn = ty.class_names().first()?.to_string();
                    let class = self.db.class(&fqn)?;
                    return Some((name, class.location.clone()));
                }
                let member = self.db.member(&ty, MemberKind::Constant, &ident)?;
                Some((name, member_location(member)?))
            }
            N::ConstFetch => {
                let name = node.children().find(|n| kind(n) == Some(N::Name))?;
                let written = name_text(&name);
                if matches!(
                    written
                        .trim_start_matches('\\')
                        .to_ascii_lowercase()
                        .as_str(),
                    "true" | "false" | "null"
                ) {
                    return None;
                }
                let candidates = self
                    .names(node)
                    .resolve_function_or_constant(&written, NameRole::Constant);
                let constant = self.db.first_constant(&candidates)?;
                Some((name, constant.location))
            }
            _ => None,
        }
    }
    /// The class type of the class part of `X::…` (`self`/`static`/`parent`,
    /// a name, or an expression holding an object or class string).
    fn static_class_type(&mut self, class: &PhpSyntaxNode) -> Option<PhpType> {
        if kind(class) == Some(N::Name) {
            let text = name_text(class);
            return Some(match text.to_ascii_lowercase().as_str() {
                "self" | "static" => self.enclosing_class(class)?.self_type(),
                "parent" => PhpType::named(self.enclosing_class(class)?.parent.clone()?),
                _ => PhpType::named(self.names(class).resolve_class_name(&text)),
            });
        }
        match self.type_of(class)? {
            PhpType::ClassString(Some(t)) => Some(*t),
            t @ PhpType::Named { .. } => Some(t),
            _ => None,
        }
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
