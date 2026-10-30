//! Static Pest test callback contexts. No project bootstrap is executed.
use super::{
    db::{FunctionContext, FunctionScope, PhpDb, PhpExtension},
    names::{NameContext, NameRole},
    types::PhpType,
};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpSyntaxNode,
};
use std::path::{Path, PathBuf};
#[path = "pest_config.rs"]
mod config;
#[cfg(test)]
#[path = "pest_tests.rs"]
mod tests;

pub struct Pest {
    root: PathBuf,
}
impl Pest {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }
}
/// Resolve PHP imports and namespace fallback first; a same-named user function
/// must never acquire a framework callback context.
fn dsl(db: &PhpDb, project: &Path, root: &PhpSyntaxNode, call: &ast::FuncCall) -> Option<String> {
    let name = call.name()?.text();
    let names = NameContext::at(root, call.syntax().text_range().start());
    let function =
        db.first_function(&names.resolve_function_or_constant(&name, NameRole::Function))?;
    let vendor = config::vendor_directory(db, project)?;
    let package = config::normalized(&vendor.join("pestphp/pest/src"))?;
    let path = config::normalized(&function.location.path)?;
    if !path.starts_with(package) || db.text(&function.location.path).is_none() {
        return None;
    }
    Some(function.fqn.rsplit('\\').next()?.to_ascii_lowercase())
}
impl PhpExtension for Pest {
    fn function_context(
        &self,
        db: &PhpDb,
        path: &Path,
        function: &PhpSyntaxNode,
    ) -> Option<FunctionContext> {
        if !path.starts_with(&self.root) {
            return None;
        }
        if ast::Closure::cast(function.clone()).is_some_and(|c| c.is_static())
            || ast::ArrowFunction::cast(function.clone()).is_some_and(|c| c.is_static())
        {
            return None;
        }
        // Only the direct callback argument, never an arbitrary nested closure.
        let argument = function.parent().and_then(ast::Arg::cast)?;
        if argument.value()?.syntax() != function {
            return None;
        }
        let call = argument.syntax().parent()?.parent()?;
        let parsed = db.parse(path)?;
        let root = parsed.syntax_node();
        let kind = ast::FuncCall::cast(call.clone()).and_then(|c| dsl(db, &self.root, &root, &c));
        let position = argument
            .syntax()
            .parent()?
            .children()
            .filter_map(ast::Arg::cast)
            .position(|a| a.syntax() == argument.syntax())?;
        let named = argument.name().map(|name| name.text());
        let callback_position = match kind.as_deref() {
            Some("test" | "it") => Some(1),
            Some("beforeeach" | "aftereach") => Some(0),
            _ => None,
        };
        let allowed = callback_position.is_some_and(|expected| {
            named.as_deref().map_or(position == expected, |name| {
                matches!(name, "closure" | "callback")
            })
        });
        let method_hook = position == 0
            && ast::MethodCall::cast(call.clone()).is_some_and(|c| {
                matches!(
                    c.name().map(|n| n.text().to_ascii_lowercase()).as_deref(),
                    Some("beforeeach" | "aftereach")
                ) && config::chain(db, &self.root, &root, c.syntax()).is_some()
            });
        if !allowed && !method_hook {
            return None;
        }
        let ty = if method_hook {
            config::chain_context(db, &self.root, &root, &call)?
        } else {
            config::context(db, &self.root, path)?
        };
        let bound_scope = proven_scope(db, &ty);
        Some(FunctionContext {
            this_type: Some(ty),
            bound_scope,
            parameters: dataset_parameters(db, &root, function),
        })
    }
}

// Literal datasets contribute only positional argument types. Dynamic datasets,
// closures and named datasets remain unknown rather than executing providers.
fn dataset_parameters(
    db: &PhpDb,
    root: &PhpSyntaxNode,
    function: &PhpSyntaxNode,
) -> Vec<Option<PhpType>> {
    let Some(call) = function
        .parent()
        .and_then(|n| n.parent())
        .and_then(|n| n.parent())
    else {
        return Vec::new();
    };
    let mut node = call;
    for _ in 0..32 {
        let Some(parent) = node.parent() else {
            break;
        };
        let Some(method) = ast::MethodCall::cast(parent.clone()) else {
            break;
        };
        if method.object().is_none_or(|o| o.syntax() != &node) {
            break;
        }
        if method
            .name()
            .is_some_and(|n| n.text().eq_ignore_ascii_case("with"))
        {
            let Some(args) = method.args() else {
                return Vec::new();
            };
            let values = args.args().collect::<Vec<_>>();
            if values.len() != 1 {
                return Vec::new();
            }
            let Some(array) = values[0]
                .value()
                .and_then(|v| ast::ArrayExpr::cast(v.syntax().clone()))
            else {
                return Vec::new();
            };
            let mut columns: Vec<Vec<PhpType>> = Vec::new();
            let mut rows = 0;
            for item in array.items().take(257) {
                rows += 1;
                if rows > 256 {
                    return Vec::new();
                }
                let Some(value) = item.value() else {
                    return Vec::new();
                };
                let values = if let Some(row) = ast::ArrayExpr::cast(value.syntax().clone()) {
                    let items = row.items().collect::<Vec<_>>();
                    if items.iter().any(|i| i.key().is_some()) {
                        return Vec::new();
                    }
                    items.iter().filter_map(|i| i.value()).collect::<Vec<_>>()
                } else {
                    vec![value]
                };
                if rows > 1 && values.len() != columns.len() {
                    return Vec::new();
                }
                if rows == 1 {
                    columns.resize_with(values.len().min(256), Vec::new);
                }
                if values.len() > 256 {
                    return Vec::new();
                }
                for (index, value) in values.into_iter().enumerate() {
                    let names = NameContext::at(root, value.syntax().text_range().start());
                    let ty = if let Some(new) = ast::NewExpr::cast(value.syntax().clone()) {
                        let Some(class) = new.class().and_then(ast::Name::cast) else {
                            return Vec::new();
                        };
                        let class = names.resolve_class_name(&class.text());
                        if db.class(&class).is_none() {
                            return Vec::new();
                        }
                        PhpType::named(class)
                    } else {
                        db.evaluate_constant_expression(value.syntax(), &names, &Default::default())
                    };
                    if matches!(ty, PhpType::Mixed) {
                        return Vec::new();
                    }
                    columns[index].push(ty);
                }
            }
            return columns
                .into_iter()
                .map(|types| Some(PhpType::union(types)))
                .collect();
        }
        node = parent;
    }
    Vec::new()
}

// The DSL/configuration above proves a generated subclass composition, rather
// than merely annotating a receiver. Keep union alternatives correlated: a
// global hook with differing test targets has no single access scope.
fn proven_scope(db: &PhpDb, receiver: &PhpType) -> Option<FunctionScope> {
    let parts = match receiver {
        PhpType::Named { .. } => vec![receiver.clone()],
        PhpType::Intersection(parts) if parts.len() <= 65 => parts.clone(),
        _ => return None,
    };
    let mut parts = parts.into_iter();
    let base = parts.next()?;
    let scope = FunctionScope {
        base,
        traits: parts.collect(),
    };
    (db.valid_function_scope(&scope) && scope.receiver() == *receiver).then_some(scope)
}
