//! Resolved Immutable write scopes; attribute expressions are never executed.
use rustphp_semantic::php::model::{ClassKind, Location};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::registry::IMMUTABLE_PROPERTY_WRITE;
use super::{kind, name_text, Cx, N};

#[derive(Clone, Copy)]
enum WriteScope {
    Constructor,
    Private,
    Protected,
}

/// Outer None means no attribute; inner None means an unresolved policy.
fn policy(decl: &PhpSyntaxNode, names: &NameContext) -> Option<Option<WriteScope>> {
    for group in ast::children::<ast::AttributeGroup>(decl) {
        for attr in group.attributes() {
            if !attr.name().is_some_and(|name| {
                rustphp_core::php_names::is_stub_attribute(
                    &names.resolve_class_name(&name_text(name.syntax())),
                    "Immutable",
                )
            }) {
                continue;
            }
            let args: Vec<_> = attr
                .args()
                .map(|args| args.args().collect())
                .unwrap_or_default();
            if args.is_empty() {
                return Some(Some(WriteScope::Constructor));
            }
            if args.len() != 1
                || args[0].is_spread()
                || args[0]
                    .name()
                    .is_some_and(|name| name.name() != "allowedWriteScope")
            {
                return Some(None);
            }
            let Some(value) = args[0].value() else {
                return Some(None);
            };
            let scope = if let Some(fetch) = ast::ClassConstFetch::cast(value.syntax().clone()) {
                let class = fetch.class()?;
                if !rustphp_core::php_names::is_stub_attribute(
                    &names.resolve_class_name(&name_text(&class)),
                    "Immutable",
                ) {
                    return Some(None);
                }
                match fetch.name()?.name().as_str() {
                    "CONSTRUCTOR_WRITE_SCOPE" => Some(WriteScope::Constructor),
                    "PRIVATE_WRITE_SCOPE" => Some(WriteScope::Private),
                    "PROTECTED_WRITE_SCOPE" => Some(WriteScope::Protected),
                    _ => None,
                }
            } else {
                match value.syntax().text().to_string().trim() {
                    "'constructor'" | "\"constructor\"" => Some(WriteScope::Constructor),
                    "'private'" | "\"private\"" => Some(WriteScope::Private),
                    "'protected'" | "\"protected\"" => Some(WriteScope::Protected),
                    _ => None,
                }
            };
            return Some(scope);
        }
    }
    None
}

impl Cx<'_> {
    fn immutable_policy(&self, location: &Location) -> Option<Option<WriteScope>> {
        let root = self.db.parse(&location.path)?.syntax_node();
        let decl = rustphp_syntax::php::query::covering_node(&root, location.range)
            .ancestors()
            .find(|decl| matches!(kind(decl), Some(N::PropertyDecl | N::Param)))?;
        if !matches!(kind(&decl), Some(N::PropertyDecl | N::Param)) {
            return None;
        }
        let names = NameContext::at(&root, decl.text_range().start());
        if let Some(scope) = policy(&decl, &names) {
            return Some(scope);
        }
        let class = decl.ancestors().skip(1).find(|parent| {
            matches!(
                kind(parent),
                Some(N::ClassDecl | N::TraitDecl | N::EnumDecl)
            )
        })?;
        policy(&class, &names)
    }

    /// Follow only writable storage paths. Mutating an object's own field
    /// through a stored object does not reassign the immutable outer property.
    pub(super) fn is_immutable_mutation(&mut self, node: &PhpSyntaxNode) -> bool {
        let mut storage = node.clone();
        for _ in 0..64 {
            let Some(parent) = storage.parent() else {
                return false;
            };
            match kind(&parent) {
                Some(N::ParenExpr | N::ArrayDimFetch)
                    if parent.first_child().as_ref() == Some(&storage) =>
                {
                    storage = parent;
                }
                Some(N::AssignExpr) => {
                    let Some(assign) = ast::AssignExpr::cast(parent) else {
                        return false;
                    };
                    return assign
                        .target()
                        .is_some_and(|target| target.syntax() == &storage)
                        || assign.by_ref()
                            && assign
                                .value()
                                .is_some_and(|value| value.syntax() == &storage);
                }
                Some(N::PrefixExpr) => {
                    return ast::PrefixExpr::cast(parent)
                        .and_then(|prefix| prefix.op())
                        .is_some_and(|op| matches!(op.text(), "++" | "--" | "&"))
                }
                Some(N::PostfixExpr) => {
                    return ast::PostfixExpr::cast(parent)
                        .and_then(|postfix| postfix.op())
                        .is_some_and(|op| matches!(op.text(), "++" | "--"))
                }
                Some(N::UnsetStmt) => return true,
                Some(N::ReturnStmt) => {
                    return parent
                        .ancestors()
                        .skip(1)
                        .find_map(ast::FunctionLike::cast)
                        .is_some_and(|function| function.by_ref());
                }
                Some(N::ArrayItem) => {
                    return ast::ArrayItem::cast(parent).is_some_and(|item| {
                        item.by_ref()
                            && item.value().is_some_and(|value| value.syntax() == &storage)
                    })
                }
                Some(N::ForeachStmt) => {
                    let Some(loop_) = ast::ForeachStmt::cast(parent.clone()) else {
                        return false;
                    };
                    let expressions: Vec<_> = loop_.exprs().collect();
                    // Key/value targets are assignments on every iteration.
                    if expressions
                        .iter()
                        .skip(1)
                        .any(|value| value.syntax() == &storage)
                    {
                        return true;
                    }
                    return expressions
                        .first()
                        .is_some_and(|value| value.syntax() == &storage)
                        && ast::significant_tokens(&parent).any(|token| token.text() == "&");
                }
                Some(N::Arg) => {
                    let Some(arg) = ast::Arg::cast(parent.clone()) else {
                        return false;
                    };
                    if arg.is_spread() {
                        return false;
                    }
                    let Some(args) = parent.parent().and_then(ast::ArgList::cast) else {
                        return false;
                    };
                    let Some(call) = args.syntax().parent() else {
                        return false;
                    };
                    if kind(&call) == Some(N::UnsetStmt) {
                        return true;
                    }
                    let Some(callee) = self.callee(&call) else {
                        return false;
                    };
                    let Some(signature) = self.signature(&callee.location) else {
                        return false;
                    };
                    let index = if let Some(name) = arg.name() {
                        signature
                            .params
                            .iter()
                            .position(|param| param.name == name.name())
                            .or_else(|| {
                                signature
                                    .params
                                    .last()
                                    .filter(|param| param.variadic)
                                    .map(|_| signature.params.len() - 1)
                            })
                    } else {
                        let preceding: Vec<_> = args
                            .args()
                            .take_while(|other| other.syntax() != &parent)
                            .collect();
                        if preceding
                            .iter()
                            .any(|other| other.is_spread() || other.name().is_some())
                        {
                            return false;
                        }
                        Some(preceding.len())
                    };
                    return index
                        .and_then(|index| {
                            signature
                                .params
                                .get(index)
                                .or_else(|| signature.params.last().filter(|param| param.variadic))
                        })
                        .is_some_and(|param| param.by_ref);
                }
                _ => return false,
            }
        }
        false
    }

    pub(super) fn immutable_write(&mut self, node: &PhpSyntaxNode) {
        if !self.is_immutable_mutation(node) {
            return;
        }
        let (receiver, name, range, is_static) = if let Some(fetch) =
            ast::PropertyFetch::cast(node.clone())
        {
            let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
                return;
            };
            let Some(receiver) = self.type_of(object.syntax()).map(|ty| ty.without_null()) else {
                return;
            };
            (receiver, name.name(), name.syntax().text_range(), false)
        } else if kind(node) == Some(N::StaticPropertyFetch) {
            let Some(class) = node
                .first_child()
                .and_then(|class| self.class_name_at(&class))
            else {
                return;
            };
            let Some(variable) = node
                .children()
                .find(|child| kind(child) == Some(N::Variable))
            else {
                return;
            };
            let written = variable.text().to_string();
            let Some(name) = written.strip_prefix('$').filter(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            }) else {
                return;
            };
            (
                rustphp_semantic::php::PhpType::named(class),
                name.to_string(),
                variable.text_range(),
                true,
            )
        } else {
            return;
        };
        if self
            .known_classes(&receiver)
            .is_none_or(|classes| classes.len() != 1)
        {
            return;
        }
        let Some(member) = self
            .db
            .member(&receiver, MemberKind::Property, &name)
            .filter(|member| !member.magic && member.is_static == is_static)
        else {
            return;
        };
        let receiver_class = self
            .known_classes(&receiver)
            .and_then(|classes| classes.into_iter().next());
        let own_policy = self.immutable_policy(&member.location);
        let receiver_policy = receiver_class.as_ref().and_then(|class| {
            let root = self.db.parse(&class.location.path)?.syntax_node();
            let declaration = super::signature::declaration_at(&root, class.location.range)?;
            policy(
                &declaration,
                &NameContext::at(&root, declaration.text_range().start()),
            )
        });
        let receiver_policy_applies = own_policy.is_none() && receiver_policy.is_some();
        let Some(Some(scope)) = own_policy.or(receiver_policy) else {
            return;
        };
        // Trait storage belongs to its effective consuming class. The member
        // location remains in the trait for the attribute lookup above.
        let owner = if receiver_policy_applies {
            receiver_class
                .as_ref()
                .map(|class| class.fqn.clone())
                .unwrap_or_else(|| member.class.fqn.clone())
        } else if member.class.kind == ClassKind::Trait {
            self.db
                .hierarchy(&receiver)
                .into_iter()
                .find(|(class, _)| {
                    class.kind == ClassKind::Class
                        && class
                            .traits
                            .iter()
                            .any(|used| self.db.is_subclass(used, &member.class.fqn))
                })
                .map(|(class, _)| class.fqn.clone())
                .unwrap_or_else(|| member.class.fqn.clone())
        } else {
            member.class.fqn.clone()
        };
        let lexical_class = self.enclosing_class(node);
        let same_class = lexical_class
            .as_ref()
            .is_some_and(|class| class.fqn.eq_ignore_ascii_case(&owner));
        let permitted = match scope {
            WriteScope::Private => same_class,
            WriteScope::Protected => lexical_class.as_ref().is_some_and(|class| {
                self.db.is_subclass(&class.fqn, &owner) || self.db.is_subclass(&owner, &class.fqn)
            }),
            WriteScope::Constructor => {
                same_class
                    && node
                        .ancestors()
                        .take_while(|ancestor| {
                            !matches!(
                                kind(ancestor),
                                Some(N::Closure | N::ArrowFunction | N::FunctionDecl)
                            )
                        })
                        .find_map(ast::MethodDecl::cast)
                        .is_some_and(|method| {
                            method
                                .name()
                                .is_some_and(|name| name.name().eq_ignore_ascii_case("__construct"))
                        })
            }
        };
        if !permitted {
            self.problem(
                IMMUTABLE_PROPERTY_WRITE,
                range,
                format!(
                    "Immutable property '${}' cannot be reassigned here",
                    member.name
                ),
            );
        }
    }
}
