//! Live declaration-site variance diagnostics, using the shared nested-type
//! polarity traversal. Class scopes and callable scopes retain shadowing.
use super::{kind, Cx, N};
use rustphp_semantic::php::{
    model::declared_type,
    names::NameContext,
    phpdoc::{self, DocBlock, TemplateDeclaration},
    types::{check_template_variance, PhpType, TemplateTypePosition as Position, TemplateVariance},
};
use rustphp_syntax::php::{
    ast::{self, FunctionLike, PhpAstNode},
    query::doc_comment,
    PhpSyntaxNode,
};
fn classlike(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
    )
}
fn variance_name(variance: TemplateVariance) -> &'static str {
    match variance {
        TemplateVariance::Covariant => "covariant",
        TemplateVariance::Contravariant => "contravariant",
        TemplateVariance::Invariant => "invariant",
    }
}
/// The polarity a template occurrence has: contravariant ones are
/// parameter-like, covariant ones return-like, invariant ones read-write.
fn polarity_name(polarity: TemplateVariance) -> &'static str {
    match polarity {
        TemplateVariance::Contravariant => "a parameter",
        TemplateVariance::Covariant => "a return",
        TemplateVariance::Invariant => "an invariant",
    }
}
fn parsed(node: &PhpSyntaxNode, names: &NameContext) -> DocBlock {
    doc_comment(node)
        .map(|doc| phpdoc::parse(doc.text(), names))
        .unwrap_or_default()
}
impl Cx<'_> {
    pub(super) fn generic_variance_checks(&mut self, node: &PhpSyntaxNode) {
        if !classlike(node)
            && !matches!(
                kind(node),
                Some(N::FunctionDecl | N::MethodDecl | N::PropertyDecl | N::TraitUse)
            )
        {
            return;
        }
        let mut names = (*self.names(node)).clone();
        let owner = node.ancestors().skip(1).find(classlike);
        if let Some(owner) = &owner {
            if let Some(doc) = doc_comment(owner) {
                names.templates.extend(phpdoc::template_names(doc.text()));
            }
        }
        if let Some(doc) = doc_comment(node) {
            names.templates.extend(phpdoc::template_names(doc.text()));
        }
        let class_doc = owner
            .as_ref()
            .map(|owner| parsed(owner, &names))
            .unwrap_or_default();
        let doc = parsed(node, &names);
        let mut templates: Vec<TemplateDeclaration> = class_doc.template_declarations;
        for own in &doc.template_declarations {
            templates.retain(|declaration| declaration.name != own.name);
            templates.push(own.clone());
        }
        if templates
            .iter()
            .all(|declaration| declaration.variance == TemplateVariance::Invariant)
        {
            return;
        }
        let declarations: Vec<_> = templates
            .iter()
            .map(|declaration| (declaration.name.clone(), declaration.variance))
            .collect();
        let lookup = |fqn: &str, index: usize| self.db.template_argument_variance(fqn, index);
        let mut violations = std::collections::BTreeSet::new();
        let mut check = |ty: &PhpType, position: Position| {
            for violation in check_template_variance(ty, position, &declarations, &lookup) {
                violations.insert(format!(
                    "Template '{}' is {} and cannot be used in {} position ({:?})",
                    violation.template,
                    variance_name(violation.declared),
                    polarity_name(violation.actual),
                    violation.position
                ));
            }
        };
        for declaration in &doc.template_declarations {
            for ty in declaration.bound.iter().chain(&declaration.default) {
                check(ty, Position::Bound);
            }
        }
        if classlike(node) || kind(node) == Some(N::TraitUse) {
            for ty in &doc.extends {
                check(ty, Position::Extends);
            }
            for ty in &doc.implements {
                check(ty, Position::Implements);
            }
            for ty in &doc.uses {
                check(ty, Position::Uses);
            }
            for property in &doc.properties {
                check(
                    &property.ty,
                    if property.read_only && !property.write_only {
                        Position::ReadOnlyProperty
                    } else if property.write_only && !property.read_only {
                        Position::WriteOnlyProperty
                    } else {
                        Position::Property
                    },
                );
            }
            for method in &doc.methods {
                check(&method.return_type, Position::Return);
                for (_, ty) in &method.params {
                    check(ty, Position::Parameter);
                }
            }
        }
        if let Some(function) = FunctionLike::cast(node.clone()) {
            for parameter in function.params() {
                let documented = doc
                    .params
                    .iter()
                    .find(|(name, _)| Some(name.as_str()) == parameter.name().as_deref())
                    .map(|(_, ty)| ty.clone());
                let ty = documented.or_else(|| parameter.ty().map(|ty| declared_type(&ty, &names)));
                if let Some(ty) = ty {
                    if parameter.is_promoted() {
                        check(
                            &ty,
                            if parameter
                                .modifiers()
                                .is_some_and(|modifiers| modifiers.has(ast::Modifier::Readonly))
                            {
                                Position::ReadOnlyProperty
                            } else {
                                Position::Property
                            },
                        );
                    }
                    check(
                        &ty,
                        if parameter.by_ref() {
                            Position::Property
                        } else {
                            Position::Parameter
                        },
                    );
                }
            }
            if let Some(ty) = doc
                .return_type
                .clone()
                .or_else(|| function.return_type().map(|ty| declared_type(&ty, &names)))
            {
                let by_ref = node.children_with_tokens().filter_map(|element|element.into_token()).any(|token|matches!(token.kind().token(),Some(rustphp_syntax::php::PhpTokenKind::AmpersandFollowedByVarOrVararg|rustphp_syntax::php::PhpTokenKind::AmpersandNotFollowedByVarOrVararg)));
                check(
                    &ty,
                    if by_ref {
                        Position::Property
                    } else {
                        Position::Return
                    },
                );
            }
        }
        if let Some(property) = ast::PropertyDecl::cast(node.clone()) {
            let readonly_class = owner.as_ref().is_some_and(|owner| {
                owner
                    .children()
                    .find_map(ast::ModifierList::cast)
                    .is_some_and(|modifiers| modifiers.has(ast::Modifier::Readonly))
            });
            let position = if readonly_class
                || property
                    .modifiers()
                    .is_some_and(|modifiers| modifiers.has(ast::Modifier::Readonly))
            {
                Position::ReadOnlyProperty
            } else {
                Position::Property
            };
            if doc.vars.is_empty() {
                if let Some(ty) = property.ty() {
                    check(&declared_type(&ty, &names), position);
                }
            } else {
                for (_, ty) in &doc.vars {
                    check(ty, position);
                }
            }
        }
        if !violations.is_empty() {
            let range = doc_comment(node).map_or_else(|| node.text_range(), |doc| doc.text_range());
            self.problem(
                super::registry::TEMPLATE_VARIANCE,
                range,
                violations.into_iter().collect::<Vec<_>>().join("; "),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::{path::Path, sync::Arc};
    fn issues(code: &str, inspection: &str) -> Vec<String> {
        let source = MemorySource::new();
        source.insert("/p/variance.php", code);
        let db = PhpDb::new(Arc::new(source));
        crate::php::inspect(&db, Path::new("/p/variance.php"))
            .into_iter()
            .filter(|problem| problem.diagnostic.code == inspection)
            .map(|problem| problem.diagnostic.message)
            .collect()
    }
    #[test]
    fn declared_class_trait_function_and_method_variance_is_live() {
        let code = r#"<?php
/**
 * @template-covariant T */ class Producer {
/**
 * @param T $value */ public function put($value) {}
/**
 * @return T */ public function get() {}
/**
 * @var T */ public $mutable;
/**
 * @var T */ public readonly mixed $immutable;
/**
 * @template T
 * @param T $value */ public function shadow($value) {}
}
/**
 * @template-contravariant T */ trait Sink { /**
 * @return T */ public function wrong() {} }
/**
 * @template-covariant U
 * @param U $value */ function invalid($value){}
"#;
        let messages = issues(code, crate::php::registry::TEMPLATE_VARIANCE);
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert!(messages.iter().any(|message| message.contains("Parameter")));
        assert!(messages.iter().any(|message| message.contains("Property")));
        assert!(messages.iter().any(|message| message.contains("Return")));
    }
    #[test]
    fn nested_callable_polarity_composes_and_reference_returns_are_invariant() {
        let code = r#"<?php
/**
 * @template-contravariant T */ class Sink {
/**
 * @param callable():T $callback */ public function accept($callback){}
/**
 * @param callable(T):void $callback */ public function wrong($callback){}
}
/**
 * @template-covariant T */ class Source {
/**
 * @return T */ public function &reference(){static $value;return $value;}
}
"#;
        assert_eq!(
            issues(code, crate::php::registry::TEMPLATE_VARIANCE).len(),
            2
        );
    }
    #[test]
    fn generic_argument_contracts_are_checked_in_live_calls_without_changing_native_signatures() {
        let code = r#"<?php
class Animal {} final class Dog extends Animal {}
/**
 * @template T */ class Box {}
/**
 * @template-covariant T */ interface Producer {}
/**
 * @param Box<Animal> $value */ function invariant(Box $value){}
/**
 * @param Producer<Animal> $value */ function covariant(Producer $value){}
/**
 * @param Box<Dog> $box
 * @param Producer<Dog> $producer */ function use_values(Box $box,Producer $producer){invariant($box);covariant($producer);}
"#;
        assert_eq!(issues(code, crate::php::registry::ARGUMENT_TYPE).len(), 1);
    }
}

#[cfg(test)]
mod variance_position_fixtures {
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::{path::Path, sync::Arc};
    #[test]
    fn bounds_inheritance_pseudo_properties_and_trait_uses_reach_live_inspection() {
        let code = r#"<?php
/**
 * @template-contravariant T
 */ interface Consumer {}
/**
 * @template-covariant T
 * @implements Consumer<T>
 */ class BadEdge implements Consumer {}
/**
 * @template-covariant T
 * @property-read T $read
 * @property-write T $write
 */ class Pseudo {}
/**
 * @template-covariant T
 * @template U of T
 */ class Bound {}
/**
 * @template T
 */ trait Shared {}
/**
 * @template-covariant T
 */ class UsesTrait {
/** @use Shared<T> */ use Shared;
}
"#;
        let source = MemorySource::new();
        source.insert("/p/positions.php", code);
        let db = PhpDb::new(Arc::new(source));
        let messages: Vec<_> = crate::php::inspect(&db, Path::new("/p/positions.php"))
            .into_iter()
            .filter(|problem| problem.diagnostic.code == crate::php::registry::TEMPLATE_VARIANCE)
            .map(|problem| problem.diagnostic.message)
            .collect();
        assert_eq!(messages.len(), 4, "{messages:?}");
        for position in ["Implements", "WriteOnlyProperty", "Bound", "Uses"] {
            assert!(
                messages.iter().any(|message| message.contains(position)),
                "{position}: {messages:?}"
            );
        }
    }
    #[test]
    fn documented_return_and_property_contracts_preserve_generic_arguments() {
        let code = r#"<?php
class Animal {} final class Dog extends Animal {}
/** @template T */ class Box {}
/**
 * @param Box<Dog> $box
 * @return Box<Animal>
 */ function wrong(Box $box):Box{return $box;}
class Holder {
/** @var Box<Animal> */ public Box $box;
/** @param Box<Dog> $value */ public function assign(Box $value){$this->box=$value;}
}
"#;
        let source = MemorySource::new();
        source.insert("/p/contracts.php", code);
        let db = PhpDb::new(Arc::new(source));
        let issues = crate::php::inspect(&db, Path::new("/p/contracts.php"));
        assert_eq!(
            issues
                .iter()
                .filter(|problem| problem.diagnostic.code == crate::php::registry::RETURN_TYPE)
                .count(),
            1
        );
        assert_eq!(
            issues
                .iter()
                .filter(|problem| problem.diagnostic.code == crate::php::registry::PROPERTY_TYPE)
                .count(),
            1
        );
    }
}
