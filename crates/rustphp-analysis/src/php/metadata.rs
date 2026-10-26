//! Conservative, syntax-only consumers of rustphp metadata and attributes.
//! Never load or execute PHP code to interpret attribute arguments.

use rustphp_semantic::php::meta::{Called, MetaValue};
use rustphp_semantic::php::model::Location;
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::PhpType;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::{kind, name_text, signature, Cx, N};

/// Only literal scalar values are compared. Unknown expressions are not guesses.
pub(super) fn literal(text: &str) -> Option<MetaValue> {
    let text = text.trim();
    if text.len() >= 2
        && (text.starts_with('\'') && text.ends_with('\'')
            || text.starts_with('"') && text.ends_with('"'))
    {
        // Escape decoding differs between PHP's single- and double-quoted
        // strings; avoid asserting equality from their raw source spelling.
        if text.contains('\\') {
            return None;
        }
        return Some(MetaValue::String(text[1..text.len() - 1].to_owned()));
    }
    if matches!(
        text.to_ascii_lowercase().as_str(),
        "true" | "false" | "null"
    ) || text.parse::<i64>().is_ok()
    {
        return Some(MetaValue::Expr(text.to_ascii_lowercase()));
    }
    None
}

fn comparable(value: &MetaValue) -> Option<MetaValue> {
    match value {
        MetaValue::String(s) if s.contains('\\') => None,
        MetaValue::String(_) => Some(value.clone()),
        MetaValue::Expr(s) => literal(s),
    }
}

/// Recognize only the actual rustphp attribute, including aliases, not a
/// same-named application attribute. Project PHP source is never evaluated.
fn attribute_is(attr: &ast::Attribute, names: &NameContext, name: &str) -> bool {
    attr.name().is_some_and(|n| {
        names
            .resolve_class_name(&name_text(n.syntax()))
            .eq_ignore_ascii_case(&format!("rustphp\\rustphp\\{name}"))
    })
}

fn attribute_values(attr: &ast::Attribute) -> Vec<MetaValue> {
    let Some(args) = attr.args() else {
        return Vec::new();
    };
    let Some(arg) = args.args().find(|arg| {
        arg.name()
            .is_none_or(|n| n.name().eq_ignore_ascii_case("values"))
    }) else {
        return Vec::new();
    };
    let Some(value) = arg.value() else {
        return Vec::new();
    };
    // The documented `values: [...]` form; flags and constants are not
    // comparable without executing user code, so skip the entire set.
    let Some(array) = ast::ArrayExpr::cast(value.syntax().clone()) else {
        return Vec::new();
    };
    let entries: Vec<_> = array
        .syntax()
        .children()
        .filter(|n| kind(n) == Some(N::ArrayItem))
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .map(|item| literal(&item.text().to_string()))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

impl Cx<'_> {
    /// Resolved call plus declaration, so names and attributes are bound to
    /// actual symbols rather than matching arbitrary call text.
    fn metadata_callee(&mut self, node: &PhpSyntaxNode) -> Option<(Called, Location)> {
        let callee = self.callee(node)?;
        let call = match kind(node)? {
            N::FuncCall => {
                let func = ast::FuncCall::cast(node.clone())?;
                let written = name_text(func.name()?.syntax());
                let candidates = self.names(node).resolve_function_or_constant(
                    &written,
                    rustphp_semantic::php::names::NameRole::Function,
                );
                Called::Function(self.db.first_function(&candidates)?.fqn.clone())
            }
            N::MethodCall | N::NullsafeMethodCall => {
                let receiver = self.type_of(&node.first_child()?)?.without_null();
                let name = node
                    .children()
                    .find(|n| kind(n) == Some(N::Identifier))?
                    .text()
                    .to_string();
                Called::Method(receiver, name)
            }
            N::StaticCall => {
                let class = node.first_child()?;
                let fqn = self.class_name_at(&class)?;
                let name = ast::StaticCall::cast(node.clone())?.name()?.name();
                Called::Method(PhpType::named(fqn), name)
            }
            _ => return None,
        };
        Some((call, callee.location))
    }

    fn rustphp_attribute(
        &self,
        location: &Location,
        name: &str,
        parameter: Option<usize>,
    ) -> Vec<MetaValue> {
        let Some(parse) = self.db.parse(&location.path) else {
            return Vec::new();
        };
        let root = parse.syntax_node();
        let Some(decl) = signature::declaration_at(&root, location.range) else {
            return Vec::new();
        };
        let names = NameContext::at(&root, decl.text_range().start());
        let target = match parameter {
            Some(index) => ast::FunctionLike::cast(decl)
                .and_then(|f| f.params().nth(index))
                .map(|p| p.syntax().clone()),
            None => Some(decl),
        };
        let Some(target) = target else {
            return Vec::new();
        };
        ast::children::<ast::AttributeGroup>(&target)
            .flat_map(|group| group.attributes().collect::<Vec<_>>())
            .filter(|attr| attribute_is(attr, &names, name))
            .flat_map(|attr| {
                if name == "ExpectedValues" {
                    attribute_values(&attr)
                } else {
                    vec![MetaValue::Expr("true".into())]
                }
            })
            .collect()
    }

    /// Known literal outcomes for a call. A nonliteral member makes the set
    /// unsuitable for an impossible-comparison warning.
    pub(super) fn comparison_values(&mut self, node: &PhpSyntaxNode) -> Vec<MetaValue> {
        let Some((call, location)) = self.metadata_callee(node) else {
            return Vec::new();
        };
        let mut values = self.db.meta().expected_returns(self.db, &call);
        values.extend(self.rustphp_attribute(&location, "ExpectedValues", None));
        if values.is_empty() || values.iter().any(|v| comparable(v).is_none()) {
            return Vec::new();
        }
        values.iter().filter_map(comparable).collect()
    }

    pub(super) fn terminating_call(&mut self, node: &PhpSyntaxNode) -> bool {
        let Some((call, location)) = self.metadata_callee(node) else {
            return false;
        };
        self.db.meta().is_exit_point(self.db, &call)
            || !self
                .rustphp_attribute(&location, "NoReturn", None)
                .is_empty()
    }
}
