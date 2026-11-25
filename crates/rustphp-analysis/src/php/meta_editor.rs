//! Passive validation of reference-ide metadata calls in the open PHP buffer.
//! This never evaluates metadata or opts an untrusted project into code insight.

use rustphp_core::{Diagnostic, Severity};
use rustphp_semantic::php::names::NameContext;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};

use super::registry::METADATA_DIRECTIVE;
use crate::inspections::Problem;

fn index(arg: &ast::Arg) -> bool {
    arg.value().is_some_and(|value| {
        value
            .syntax()
            .text()
            .to_string()
            .trim()
            .parse::<usize>()
            .is_ok()
    })
}

fn target(arg: &ast::Arg) -> bool {
    arg.value().is_some_and(|value| {
        matches!(
            value.syntax().kind().node(),
            Some(N::FuncCall | N::StaticCall | N::NewExpr)
        )
    })
}

fn override_rule(arg: &ast::Arg) -> bool {
    let Some(rule) = arg
        .value()
        .and_then(|value| ast::FuncCall::cast(value.syntax().clone()))
    else {
        return false;
    };
    let Some(name) = rule.name() else {
        return false;
    };
    let name = super::name_text(name.syntax());
    let args = rule.args().map(|args| args.args().collect::<Vec<_>>());
    match name.as_str() {
        "map" => args.is_some_and(|args| args.len() == 1),
        "type" | "elementType" => args.is_some_and(|args| args.len() == 1 && index(&args[0])),
        _ => false,
    }
}

pub(super) fn inspect(root: &PhpSyntaxNode) -> Vec<Problem> {
    let mut problems = Vec::new();
    for node in root
        .descendants()
        .filter(|node| node.kind().node() == Some(N::FuncCall))
    {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            continue;
        };
        let Some(name) = call.name() else { continue };
        let written = super::name_text(name.syntax());
        let directive = written.trim_start_matches('\\');
        if !matches!(
            directive,
            "override"
                | "expectedArguments"
                | "expectedReturnValues"
                | "registerArgumentsSet"
                | "exitPoint"
        ) {
            continue;
        }
        if !NameContext::at(root, node.text_range().start())
            .namespace
            .eq_ignore_ascii_case("reference-ide_META")
        {
            continue;
        }
        let args = call.args().map(|args| args.args().collect::<Vec<_>>());
        let Some(args) = args else { continue };
        let valid = match directive {
            "override" => args.len() == 2 && target(&args[0]) && override_rule(&args[1]),
            "expectedArguments" => args.len() >= 3 && target(&args[0]) && index(&args[1]),
            "expectedReturnValues" => args.len() >= 2 && target(&args[0]),
            "registerArgumentsSet" => {
                args.len() >= 2
                    && args[0].value().is_some_and(|value| {
                        let text = value.syntax().text().to_string();
                        text.starts_with(['\'', '"']) && text.len() >= 2
                    })
            }
            "exitPoint" => args.len() == 1 && target(&args[0]),
            _ => true,
        };
        if !valid {
            problems.push(Problem {
                diagnostic: Diagnostic::new(
                    name.syntax().text_range(),
                    Severity::Warning,
                    METADATA_DIRECTIVE,
                    format!("Invalid {directive}() metadata arguments"),
                ),
                fixes: Vec::new(),
            });
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use rustphp_semantic::php::{MemorySource, PhpDb, WithoutMeta};

    #[test]
    fn validates_unsaved_metadata_without_enabling_untrusted_overrides() {
        let path = Path::new("/project/.reference-ide.meta.php");
        let source = MemorySource::new();
        source.insert(
            path,
            "<?php namespace reference-ide_META { override(\\Factory::get(0), map(['x' => \\Service::class])); expectedArguments(\\Factory::get(0), 0, 'x'); }",
        );
        let db = PhpDb::new(Arc::new(WithoutMeta(Arc::new(source))));
        assert!(super::super::inspect(&db, path).is_empty());
        db.set_overlay(
            path.to_path_buf(),
            "<?php namespace reference-ide_META { override(\\Factory::get(0), type('bad')); expectedArguments(\\Factory::get(0), 'bad', 'x'); exitPoint(\\Factory::abort()); }",
        );
        let problems = super::super::inspect(&db, path);
        assert_eq!(
            problems
                .iter()
                .map(|problem| problem.diagnostic.message.as_str())
                .collect::<Vec<_>>(),
            [
                "Invalid override() metadata arguments",
                "Invalid expectedArguments() metadata arguments",
            ]
        );
        assert!(
            db.meta().is_empty(),
            "untrusted metadata must not steer inference"
        );
    }

    #[test]
    fn validates_only_meta_namespace_and_meta_paths() {
        let source = MemorySource::new();
        let meta = Path::new("/project/.reference-ide.meta.php/rules.php");
        source.insert(
            meta,
            "<?php namespace App { override(\\Factory::get(0), type('bad')); }",
        );
        let db = PhpDb::new(Arc::new(source));
        assert!(super::super::inspect(&db, meta).is_empty());
    }
}
