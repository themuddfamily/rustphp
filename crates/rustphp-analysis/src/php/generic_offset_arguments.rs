//! Implicit ArrayAccess calls use the same physical parameter contracts as
//! explicit offsetGet/offsetSet calls. No PHP engine runs here.
//!
//! Bundled stub parameters are `LanguageLevelTypeAware` and carry no native
//! type, so the receiver-bound PHPDoc contract (`TKey`/`TValue` resolved
//! through `@implements`/`@extends` arguments) is the checked target.
use super::*;

/// Which ArrayAccess method an offset expression invokes, with the value
/// expression of a plain write.
fn invoked_method(node: &PhpSyntaxNode) -> Option<(&'static str, Option<PhpSyntaxNode>)> {
    let mut child = node.clone();
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::ParenExpr | N::Arg | N::ArgList) => {}
            Some(N::IssetExpr | N::EmptyExpr) => return Some(("offsetExists", None)),
            Some(N::UnsetStmt) => return Some(("offsetUnset", None)),
            Some(N::AssignExpr) => {
                let assignment = ast::AssignExpr::cast(parent.clone())?;
                if assignment
                    .target()
                    .is_none_or(|target| target.syntax() != &child)
                {
                    return Some(("offsetGet", None));
                }
                if assignment.by_ref() {
                    return None;
                }
                let plain = matches!(
                    assignment.op().map(|op| op.text().to_string()).as_deref(),
                    Some("=" | "??=")
                );
                // Compound writes read first and then store an unproven
                // computed value; only the read side keeps a checked key.
                return Some(if plain {
                    (
                        "offsetSet",
                        assignment.value().map(|value| value.syntax().clone()),
                    )
                } else {
                    ("offsetGet", None)
                });
            }
            // The receiver of a nested write or probe is itself read.
            Some(N::ArrayDimFetch) if parent.first_child().as_ref() == Some(&child) => {
                return Some(("offsetGet", None));
            }
            _ => return Some(("offsetGet", None)),
        }
        child = parent;
    }
    Some(("offsetGet", None))
}

impl Cx<'_> {
    pub(super) fn generic_offset_arguments(&mut self, node: &PhpSyntaxNode) {
        let Some(base) = node.first_child() else {
            return;
        };
        let receiver = self
            .types(node)
            .offset_receivers
            .get(&node.text_range())
            .cloned()
            .or_else(|| self.type_of(&base));
        let Some(receiver) = receiver else { return };
        if !matches!(receiver, PhpType::Named { .. }) {
            return;
        }
        let Some((method, value)) = invoked_method(node) else {
            return;
        };
        let key = node.children().nth(1);
        let Some(member) = self.db.array_access_method(&receiver, method) else {
            return;
        };
        let Some(info) = member.method else { return };
        let native = self.signature(&member.location);
        let strict = strict_types(&self.root);
        for (index, expression) in [key, value].into_iter().enumerate() {
            let Some(expression) = expression else {
                continue;
            };
            let Some(parameter) = info.params.get(index) else {
                continue;
            };
            // The receiver-bound contract is the target. Unbound templates,
            // implicit dependent parameters and mixed prove nothing.
            let target = &parameter.ty;
            if target.is_mixed()
                || target.contains_dependent()
                || *target != target.erase_templates()
            {
                continue;
            }
            let Some(actual) = self.value_type(&expression) else {
                continue;
            };
            let checked = native
                .as_ref()
                .and_then(|signature| signature.params.get(index))
                .and_then(|declared| declared.ty.as_ref())
                .map(|native| {
                    self.db
                        .coerce_native_argument(&actual, native, target, node)
                })
                .filter(|converted| !converted.is_mixed())
                .unwrap_or_else(|| actual.clone());
            if self.accepts(&checked, target, strict) == Some(false) {
                self.problem(
                    ARGUMENT_TYPE,
                    expression.text_range(),
                    format!(
                        "Expected ArrayAccess::{method} parameter '${}' of type '{}', '{}' provided",
                        parameter.name.trim_start_matches('$'),
                        show(target),
                        show(&actual)
                    ),
                );
            }
        }
    }
}
