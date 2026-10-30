//! Goto labels are case-sensitive and local to one file/function context.
//! https://www.php.net/manual/en/control-structures.goto.php
use super::*;

fn context(node: &PhpSyntaxNode) -> Option<TextRange> {
    node.ancestors()
        .skip(1)
        .find(|node| {
            matches!(
                kind(node),
                Some(
                    N::FunctionDecl
                        | N::MethodDecl
                        | N::Closure
                        | N::ArrowFunction
                        | N::PropertyHook
                        | N::SourceFile
                )
            )
        })
        .map(|node| node.text_range())
}

fn identifier(node: &PhpSyntaxNode) -> Option<ast::Identifier> {
    node.children()
        .find_map(ast::Identifier::cast)
        .filter(|id| !id.name().is_empty())
}

impl Cx<'_> {
    pub(super) fn goto_labels(&mut self, nodes: &[PhpSyntaxNode]) {
        let mut labels: HashMap<TextRange, HashSet<String>> = HashMap::new();
        for node in nodes {
            if self.options.cancelled() {
                return;
            }
            if kind(node) != Some(N::LabelStmt) {
                continue;
            }
            if let (Some(scope), Some(id)) = (context(node), identifier(node)) {
                labels.entry(scope).or_default().insert(id.name());
            }
        }
        for node in nodes {
            if self.options.cancelled() {
                return;
            }
            if kind(node) != Some(N::GotoStmt) {
                continue;
            }
            let (Some(scope), Some(id)) = (context(node), identifier(node)) else {
                continue;
            };
            if !labels
                .get(&scope)
                .is_some_and(|labels| labels.contains(&id.name()))
            {
                self.problem(
                    UNDEFINED_GOTO_LABEL,
                    id.syntax().text_range(),
                    format!("Undefined goto label '{}'", id.name()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_semantic::php::MemorySource;

    fn missing(code: &str) -> Vec<String> {
        let path = Path::new("/project/labels.php");
        let source = Arc::new(MemorySource::new());
        source.insert(path, code);
        let db = PhpDb::new(source);
        inspect(&db, path)
            .into_iter()
            .filter(|p| p.diagnostic.code == UNDEFINED_GOTO_LABEL)
            .map(|p| code[p.diagnostic.range].to_string())
            .collect()
    }

    #[test]
    fn forward_backward_and_conditional_labels_share_the_function_scope() {
        let code = "<?php function target($flag) { first: if ($flag) { goto later; } goto first; if (!$flag) { later: return; } }";
        assert!(missing(code).is_empty());
        assert_eq!(missing("<?php goto absent;"), ["absent"]);
        assert_eq!(missing("<?php goto Done; done: echo 1;"), ["Done"]);
    }

    #[test]
    fn nested_functions_closures_methods_and_files_do_not_supply_outer_labels() {
        let code = "<?php goto shared; function first() { shared: goto other; } function second() { other: goto shared; } $closure = function() { closure_only: }; goto closure_only; class C { function one() { method_only: } function two() { goto method_only; } }";
        assert_eq!(
            missing(code),
            ["shared", "other", "shared", "closure_only", "method_only"]
        );
        let source = Arc::new(MemorySource::new());
        source.insert("/project/a.php", "<?php goto elsewhere;");
        source.insert("/project/b.php", "<?php elsewhere: echo 1;");
        let db = PhpDb::new(source);
        assert!(inspect(&db, Path::new("/project/a.php"))
            .iter()
            .any(|p| p.diagnostic.code == UNDEFINED_GOTO_LABEL));
    }

    #[test]
    fn php_islands_remain_in_the_same_file_context() {
        assert!(missing("<?php goto after; ?>html<?php after: echo 1; ?>").is_empty());
        assert!(
            missing("<?php function a() { same: } function b() { same: goto same; }").is_empty()
        );
        assert!(missing("<?php goto ;").is_empty());
    }
}
