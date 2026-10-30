//! Undefined reads come from the same CFG and symbol cells as native inference.
use super::*;
use rustphp_semantic::php::infer::{DefinitionState, VariableAccessKind};

impl Cx<'_> {
    pub(super) fn variable_definition_problems(
        &mut self,
        node: &PhpSyntaxNode,
        body: &PhpSyntaxNode,
    ) {
        let types = self.types(node);
        let ranges = own_descendants(body)
            .map(|node| node.text_range())
            .collect::<HashSet<_>>();
        let mut accesses = types
            .variable_accesses
            .iter()
            .filter(|(range, _)| ranges.contains(range))
            .collect::<Vec<_>>();
        accesses.sort_by_key(|(range, _)| (range.start(), range.end()));
        let mut reported = HashSet::new();
        for (range, events) in accesses {
            for event in events {
                if event.kind != VariableAccessKind::Read
                    || event.name == "this"
                    || !matches!(
                        event.definition,
                        DefinitionState::Undefined | DefinitionState::MaybeUndefined
                    )
                {
                    continue;
                }
                if !reported.insert((event.name.clone(), event.definition)) {
                    continue;
                }
                let (id, message) = if event.definition == DefinitionState::Undefined {
                    (
                        UNDEFINED_VARIABLE,
                        format!("Undefined variable '${}'", event.name),
                    )
                } else {
                    (
                        "PhpPossiblyUndefinedVariableInspection",
                        format!("Variable '${}' may be undefined", event.name),
                    )
                };
                self.problem(id, *range, message);
            }
        }
    }
}
#[cfg(test)]
#[path = "variable_definitions_tests.rs"]
mod tests;
