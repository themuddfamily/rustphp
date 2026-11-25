//! Namespace references, never namespace declarations. Matches the native
//! inspection contract: https://www.reference-vendor.com/help/inspectopedia/PhpUndefinedNamespaceInspection.html
use super::*;
use rustphp_semantic::php::names::compact_text;

/// Map compact name bytes back through trivia to the original CST. Group-use
/// prefixes may end with a separate separator token; no synthetic offsets leak.
fn written_range(node: &PhpSyntaxNode, start: usize, end: usize) -> Option<TextRange> {
    if start >= end {
        return None;
    }
    let mut cursor = 0;
    let mut from = None;
    let mut to = None;
    for token in node
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
    {
        let len = token.text().len();
        if cursor <= start && start < cursor + len {
            from = Some(token.text_range().start() + TextSize::new((start - cursor) as u32));
        }
        if cursor < end && end <= cursor + len {
            to = Some(token.text_range().start() + TextSize::new((end - cursor) as u32));
        }
        cursor += len;
    }
    Some(TextRange::new(from?, to?))
}
fn prefix_start(written: &str) -> usize {
    if written
        .get(..10)
        .is_some_and(|p| p.eq_ignore_ascii_case("namespace\\"))
    {
        10
    } else {
        usize::from(written.starts_with('\\'))
    }
}
impl Cx<'_> {
    pub(super) fn undefined_namespace_references(&mut self, nodes: &[PhpSyntaxNode]) {
        let mut known: HashMap<String, Option<bool>> = HashMap::new();
        for node in nodes {
            if self.options.cancelled() {
                return;
            }
            if kind(node) == Some(N::UseDecl) {
                let Some(decl) = ast::UseDecl::cast(node.clone()) else {
                    continue;
                };
                for clause in decl.clauses() {
                    if let Some(name) = clause.name() {
                        self.import_namespace(name.syntax(), None, &mut known);
                    }
                }
                for group in decl.groups() {
                    let Some(prefix) = group.prefix() else {
                        continue;
                    };
                    let written = compact_text(prefix.syntax());
                    let namespace = written.trim_matches('\\');
                    self.namespace_reference(
                        prefix.syntax(),
                        written.trim_end_matches('\\').len(),
                        namespace,
                        &mut known,
                    );
                    // A missing group prefix already explains all its children. Keep separate
                    // diagnostics only for additional qualified namespace paths in valid groups.
                    if known.get(&namespace.to_ascii_lowercase()) == Some(&Some(false)) {
                        continue;
                    }
                    for clause in group.clauses() {
                        if let Some(name) = clause.name() {
                            self.import_namespace(name.syntax(), Some(namespace), &mut known);
                        }
                    }
                }
                continue;
            }
            // Braced namespace bodies remain ordinary reference scopes; only
            // the NamespaceDecl's direct declaration name is excluded.
            if kind(node) != Some(N::Name)
                || node
                    .parent()
                    .is_some_and(|p| kind(&p) == Some(N::NamespaceDecl))
                || node
                    .ancestors()
                    .skip(1)
                    .any(|p| kind(&p) == Some(N::UseDecl))
            {
                continue;
            }
            let written = compact_text(node);
            if written.ends_with('\\') {
                continue;
            }
            let Some((written_prefix, _)) = written.rsplit_once('\\') else {
                continue;
            };
            let resolved = self.names(node).resolve_class_name(&written);
            let Some((namespace, _)) = resolved.rsplit_once('\\') else {
                continue;
            };
            self.namespace_reference(node, written_prefix.len(), namespace, &mut known);
        }
    }
    fn import_namespace(
        &mut self,
        node: &PhpSyntaxNode,
        group: Option<&str>,
        known: &mut HashMap<String, Option<bool>>,
    ) {
        let written = compact_text(node);
        if written.ends_with('\\') {
            return;
        }
        let Some((prefix, _)) = written.rsplit_once('\\') else {
            return;
        };
        let namespace = match group {
            Some(group) => format!(
                "{}\\{}",
                group.trim_end_matches('\\'),
                prefix.trim_start_matches('\\')
            ),
            None => prefix.trim_start_matches('\\').into(),
        };
        self.namespace_reference(node, prefix.len(), &namespace, known);
    }
    fn namespace_reference(
        &mut self,
        node: &PhpSyntaxNode,
        prefix_end: usize,
        namespace: &str,
        known: &mut HashMap<String, Option<bool>>,
    ) {
        if namespace.is_empty() {
            return;
        }
        let written = compact_text(node);
        let Some(range) = written_range(node, prefix_start(&written), prefix_end) else {
            return;
        };
        let exists = *known
            .entry(namespace.to_ascii_lowercase())
            .or_insert_with(|| self.db.namespace_exists(namespace));
        if exists == Some(false) {
            self.problem(
                UNDEFINED_NAMESPACE,
                range,
                format!("Undefined namespace '{namespace}'"),
            );
        }
    }
}
#[cfg(test)]
#[path = "namespaces_tests.rs"]
mod tests;
