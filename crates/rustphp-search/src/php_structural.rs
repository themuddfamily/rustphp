//! PHP CST structural search with shared persisted, bounded placeholder filters.
use crate::{
    structural::{NodeKindFilter, PatternOptions},
    structural_script::Script,
};
use regex::Regex;
use rustphp_core::TextRange;
use rustphp_semantic::php::{
    db::{MemorySource, PhpDb},
    query, structural as php,
};
use rustphp_syntax::{
    php::{
        ast::{Expr, PhpAstNode, Stmt},
        PhpNodeKind as N, PhpSyntaxElement, PhpSyntaxNode, PhpTokenKind as T,
    },
    rowan::NodeOrToken,
};
use std::{collections::HashMap, path::Path, sync::Arc};

pub use php::{expand, Match};
#[derive(Clone, Debug)]
struct Filter {
    min: usize,
    max: usize,
    regex: Option<Regex>,
    ty: Option<Regex>,
    kind: Option<NodeKindFilter>,
    script: Option<Script>,
}
#[derive(Clone, Debug)]
pub struct Pattern {
    inner: php::Pattern,
    filters: HashMap<String, Filter>,
}
impl Pattern {
    pub fn placeholder_names(&self) -> Vec<String> {
        self.inner.placeholder_names()
    }
}

pub fn compile(source: &str, options: &PatternOptions) -> Result<Pattern, String> {
    if options.constraints.len() > 64 {
        return Err("At most 64 placeholder filters are supported".into());
    }
    let inner = php::compile(source)?;
    let names = inner.placeholder_names();
    if names.len() > 64 {
        return Err("At most 64 placeholders are supported".into());
    }
    let regex = |value: &Option<String>| -> Result<Option<Regex>, String> {
        value
            .as_ref()
            .map(|source| {
                if source.len() > 4096 {
                    return Err("Filter regex exceeds 4096 bytes".into());
                }
                regex::RegexBuilder::new(source)
                    .size_limit(262_144)
                    .dfa_size_limit(262_144)
                    .build()
                    .map_err(|error| error.to_string())
            })
            .transpose()
    };
    let mut filters = HashMap::new();
    for (name, constraint) in &options.constraints {
        if !names.contains(name) {
            return Err(format!("Unknown placeholder: {name}"));
        }
        if constraint.min > constraint.max {
            return Err(format!("Invalid count range for ${name}$"));
        }
        filters.insert(
            name.clone(),
            Filter {
                min: constraint.min,
                max: constraint.max,
                regex: regex(&constraint.regex)?,
                ty: regex(&constraint.type_regex)?,
                kind: constraint.kind,
                script: constraint
                    .script
                    .as_deref()
                    .map(Script::compile)
                    .transpose()?,
            },
        );
    }
    Ok(Pattern { inner, filters })
}

fn expression(element: &PhpSyntaxElement) -> Option<PhpSyntaxNode> {
    let node = element.as_node()?;
    if Expr::can_cast(node.kind()) {
        Some(node.clone())
    } else {
        node.children().find(|child| Expr::can_cast(child.kind()))
    }
}
fn matches_kind(element: &PhpSyntaxElement, filter: NodeKindFilter) -> bool {
    let expression = expression(element);
    let node = element.as_node();
    let tokens: Vec<_> = match element {
        NodeOrToken::Token(token) => vec![token.clone()],
        NodeOrToken::Node(node) => node
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .filter(|token| !token.kind().is_trivia())
            .collect(),
    };
    let expression_kind = expression.as_ref().and_then(|node| node.kind().node());
    match filter {
        NodeKindFilter::Expression => expression.is_some(),
        NodeKindFilter::Statement => node.is_some_and(|node| Stmt::can_cast(node.kind())),
        NodeKindFilter::Identifier => {
            tokens.len() == 1
                && matches!(
                    tokens[0].kind().token(),
                    Some(
                        T::String
                            | T::Variable
                            | T::NameQualified
                            | T::NameFullyQualified
                            | T::NameRelative
                    )
                )
        }
        NodeKindFilter::Literal => {
            matches!(expression_kind, Some(N::Literal))
                || tokens.len() == 1
                    && matches!(
                        tokens[0].text().to_ascii_lowercase().as_str(),
                        "true" | "false" | "null"
                    )
        }
        NodeKindFilter::Call => matches!(
            expression_kind,
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr)
        ),
        NodeKindFilter::String => {
            matches!(expression_kind, Some(N::InterpolatedString | N::Heredoc))
                || tokens.len() == 1 && tokens[0].kind().token() == Some(T::ConstantEncapsedString)
        }
    }
}

/// Standalone inference covers the current file; use `search_with_db` for project types.
pub fn search(pattern: &Pattern, text: &str) -> Vec<Match> {
    let source = Arc::new(MemorySource::new());
    let path = Path::new("/structural-search.php");
    source.insert(path, text);
    search_with_db(pattern, text, &PhpDb::new(source), path)
}

/// The semantic database must contain the same text (including open-buffer overlays).
pub fn search_with_db(pattern: &Pattern, text: &str, db: &PhpDb, path: &Path) -> Vec<Match> {
    search_with_db_cancellable(pattern, text, db, path, None)
}

pub fn search_with_db_cancellable(
    pattern: &Pattern,
    text: &str,
    db: &PhpDb,
    path: &Path,
    cancellation: Option<&rustphp_core::CancellationToken>,
) -> Vec<Match> {
    let root = rustphp_syntax::php::parse(text).syntax_node();
    let type_cache = std::cell::RefCell::new(HashMap::<TextRange, Vec<String>>::new());
    let matches = php::search_filtered(&pattern.inner, text, &|capture| {
        if cancellation.is_some_and(rustphp_core::CancellationToken::is_cancelled) {
            return false;
        }
        let Some(filter) = pattern.filters.get(capture.name) else {
            return true;
        };
        if capture.count < filter.min
            || capture.count > filter.max
            || filter
                .regex
                .as_ref()
                .is_some_and(|regex| !regex.is_match(capture.text))
            || filter
                .script
                .as_ref()
                .is_some_and(|script| !script.evaluate(capture.text, capture.count))
        {
            return false;
        }
        if let Some(kind) = filter.kind {
            if !capture
                .elements
                .iter()
                .all(|element| matches_kind(element, kind))
            {
                return false;
            }
        }
        if let Some(regex) = &filter.ty {
            if capture.elements.is_empty() {
                return false;
            }
            for element in capture.elements {
                let Some(expression) = expression(element) else {
                    return false;
                };
                let range = expression.text_range();
                let cached = type_cache.borrow().get(&range).cloned();
                let ty = cached.unwrap_or_else(|| {
                    let unit = query::unit_at(db, path, &root, range.start());
                    let value = unit
                        .types
                        .type_of(&expression)
                        .filter(|ty| ty.is_known())
                        .map(|ty| {
                            // Keep exact refinements available to regexes, while
                            // also admitting their proven broad type (42 is int).
                            let exact = ty.to_string();
                            let base = ty.base_type();
                            let mut names = vec![exact.clone()];
                            if exact.starts_with('\\') {
                                names.push(exact.trim_start_matches('\\').to_owned());
                            }
                            if base.is_known() {
                                let base = base.to_string();
                                if !names.contains(&base) {
                                    names.push(base);
                                }
                            }
                            names
                        })
                        .unwrap_or_default();
                    type_cache.borrow_mut().insert(range, value.clone());
                    value
                });
                if !ty.iter().any(|ty| regex.is_match(ty)) {
                    return false;
                }
            }
        }
        true
    });
    if cancellation.is_some_and(rustphp_core::CancellationToken::is_cancelled) {
        Vec::new()
    } else {
        matches
    }
}

pub fn replace_with_db(
    pattern: &Pattern,
    replacement: &str,
    text: &str,
    db: &PhpDb,
    path: &Path,
) -> Vec<(TextRange, String)> {
    edits(search_with_db(pattern, text, db, path), replacement)
}
pub fn replace(pattern: &Pattern, replacement: &str, text: &str) -> Vec<(TextRange, String)> {
    edits(search(pattern, text), replacement)
}
fn edits(matches: Vec<Match>, replacement: &str) -> Vec<(TextRange, String)> {
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    for matched in matches {
        if edits.iter().any(|(range, _)| {
            range
                .intersect(matched.range)
                .is_some_and(|intersection| !intersection.is_empty())
        }) {
            continue;
        }
        edits.push((matched.range, expand(replacement, &matched)));
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::{Constraint, Template};
    fn options(name: &str, constraint: Constraint) -> PatternOptions {
        let mut options = PatternOptions {
            language: Some("php".into()),
            ..Default::default()
        };
        options.constraints.insert(name.into(), constraint);
        options
    }
    #[test]
    fn text_kind_and_count_filters_are_applied_during_variadic_backtracking() {
        let options = options(
            "first",
            Constraint {
                min: 2,
                max: 2,
                kind: Some(NodeKindFilter::Literal),
                script: Some("count == 2 && text.contains(\"π\")".into()),
                ..Default::default()
            },
        );
        let pattern = compile("send($first...$, $rest...$)", &options).unwrap();
        let text = "<?php send('π', 2, $unknown); send('π'); send($unknown, 2, 'π');";
        let matches = search(&pattern, text);
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches[0]
                .bindings
                .iter()
                .find(|(name, _)| name == "first")
                .unwrap()
                .1,
            "'π', 2"
        );
    }
    #[test]
    fn inferred_type_uses_expression_semantics_and_unknowns_do_not_match() {
        let options = options(
            "value",
            Constraint {
                type_regex: Some("^string$".into()),
                ..Default::default()
            },
        );
        let pattern = compile("consume($value$)", &options).unwrap();
        let text = "<?php function f(string $input) { consume($input); consume(42); consume($unknown); consume('a  b'); }";
        let matches = search(&pattern, text);
        assert_eq!(matches.len(), 2);
        assert_eq!(expand("log($value$)", &matches[1]), "log('a  b')");
    }
    #[test]
    fn refined_filters_keep_exact_literals_and_proven_base_types() {
        let text = "<?php consume(42); consume(7); consume('42'); consume($unknown);";
        for (regex, expected) in [("^int$", 2), ("^42$", 1), ("^mixed$", 0)] {
            let pattern = compile(
                "consume($value$)",
                &options(
                    "value",
                    Constraint {
                        type_regex: Some(regex.into()),
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
            assert_eq!(search(&pattern, text).len(), expected, "{regex}");
        }
    }
    #[test]
    fn receiver_filters_accept_fully_qualified_names_without_losing_namespace() {
        let text = "<?php namespace App; class User {} $u=new User; $u->save();";
        for (regex, expected) in [(r"^App\\User$", 1), (r"^\\App\\User$", 1), ("^User$", 0)] {
            let pattern = compile(
                "$receiver$->save()",
                &options(
                    "receiver",
                    Constraint {
                        type_regex: Some(regex.into()),
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
            assert_eq!(search(&pattern, text).len(), expected, "{regex}");
        }
    }
    #[test]
    fn name_regex_empty_lists_and_statement_kinds() {
        let pattern = compile(
            "$object$->$method$($args...$)",
            &options(
                "method",
                Constraint {
                    regex: Some("^save$".into()),
                    ..Default::default()
                },
            ),
        )
        .unwrap();
        assert_eq!(search(&pattern, "<?php $x->save(); $x->load();").len(), 1);
        let pattern = compile(
            "send($args...$)",
            &options(
                "args",
                Constraint {
                    min: 0,
                    max: 0,
                    ..Default::default()
                },
            ),
        )
        .unwrap();
        assert_eq!(search(&pattern, "<?php send(); send(1);").len(), 1);
        let pattern = compile(
            "$statement$;",
            &options(
                "statement",
                Constraint {
                    kind: Some(NodeKindFilter::Statement),
                    regex: Some("^return".into()),
                    ..Default::default()
                },
            ),
        )
        .unwrap();
        assert_eq!(
            search(&pattern, "<?php function f() { return 1; }").len(),
            1
        );
    }
    #[test]
    fn invalid_filters_are_errors_and_php_libraries_round_trip_without_python() {
        assert!(compile("send($value$)", &options("missing", Constraint::default())).is_err());
        assert!(compile(
            "send($value$)",
            &options(
                "value",
                Constraint {
                    min: 2,
                    max: 1,
                    ..Default::default()
                }
            )
        )
        .is_err());
        assert!(compile(
            "send($value$)",
            &options(
                "value",
                Constraint {
                    script: Some("file_get_contents(\"/secret\")".into()),
                    ..Default::default()
                }
            )
        )
        .is_err());
        assert!(compile(
            "send($value$)",
            &options(
                "value",
                Constraint {
                    regex: Some("[".into()),
                    ..Default::default()
                }
            )
        )
        .is_err());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("templates.json");
        let rule = Template {
            name: "PHP rule".into(),
            pattern: "$object$->save($args...$)".into(),
            options: PatternOptions {
                language: Some("php".into()),
                ..Default::default()
            },
            inspection: true,
            ..Default::default()
        };
        crate::structural::save_library(&path, &[rule]).unwrap();
        let rules = crate::structural::load_library(&path).unwrap();
        assert_eq!(rules[0].options.language.as_deref(), Some("php"));
        assert!(rules[0].inspection);
    }
}
