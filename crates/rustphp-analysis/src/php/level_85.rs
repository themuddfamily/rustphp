//! PHP 8.5 syntax gates. Format facts: PHP's migration85.new-features manual.
//! These checks describe syntax availability; declaration validity remains the
//! responsibility of the normal semantic inspections.
use super::*;

fn constant_context(node: &PhpSyntaxNode) -> bool {
    let range = node.text_range();
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::Attribute | N::ConstItem | N::EnumCase) => return true,
            Some(N::PropertyItem) => {
                return ast::PropertyItem::cast(parent)
                    .and_then(|item| item.default())
                    .is_some_and(|value| value.syntax().text_range().contains_range(range));
            }
            Some(N::Param) => {
                return ast::Param::cast(parent)
                    .and_then(|param| param.default())
                    .is_some_and(|value| value.syntax().text_range().contains_range(range));
            }
            // A nested closure's body executes later, even when its enclosing
            // closure or default expression is itself evaluated as a constant.
            Some(
                N::Block
                | N::ExprStmt
                | N::Closure
                | N::ArrowFunction
                | N::FunctionDecl
                | N::MethodDecl
                | N::PropertyHook,
            ) => return false,
            _ => {}
        }
    }
    false
}

impl Cx<'_> {
    pub(super) fn php85_language_level(&mut self, node: &PhpSyntaxNode) {
        if self.options.level() >= (8, 5) {
            return;
        }
        let head =
            super::super::first_token(node).map_or(node.text_range(), |token| token.text_range());
        match kind(node) {
            Some(N::CastExpr) => {
                if ast::CastExpr::cast(node.clone())
                    .and_then(|cast| cast.op())
                    .is_some_and(|op| op.kind().token() == Some(T::VoidCast))
                {
                    self.unavailable(head, "The '(void)' cast", (8, 5));
                } else if constant_context(node) {
                    self.unavailable(head, "Casts in constant expressions", (8, 5));
                }
            }
            Some(N::Closure | N::ArrowFunction) if constant_context(node) => {
                self.unavailable(head, "Closures in constant expressions", (8, 5));
            }
            Some(N::ArgList)
                if constant_context(node)
                    && ast::ArgList::cast(node.clone())
                        .is_some_and(|args| args.is_first_class_callable()) =>
            {
                self.unavailable(
                    node.text_range(),
                    "First-class callables in constant expressions",
                    (8, 5),
                );
            }
            Some(N::AttributeGroup)
                if node
                    .parent()
                    .is_some_and(|parent| kind(&parent) == Some(N::ConstDecl)) =>
            {
                self.unavailable(head, "Attributes on non-class constants", (8, 5));
            }
            Some(N::Attribute) => {
                let Some(name) =
                    ast::Attribute::cast(node.clone()).and_then(|attribute| attribute.name())
                else {
                    return;
                };
                let fqn = self
                    .names(node)
                    .resolve_class_name(&name_text(name.syntax()));
                // User-defined compatibility attributes remain valid on older
                // runtimes; only the core attribute carries this availability.
                let custom = self.db.class(&fqn).is_some_and(|class| {
                    !super::super::signature::is_stub_path(&class.location.path)
                });
                if !custom
                    && (fqn.eq_ignore_ascii_case("NoDiscard")
                        || fqn.eq_ignore_ascii_case("DelayedTargetValidation"))
                {
                    self.unavailable(
                        name.syntax().text_range(),
                        &format!("The '#[\\{fqn}]' attribute"),
                        (8, 5),
                    );
                }
                if !custom
                    && fqn.eq_ignore_ascii_case("Override")
                    && node
                        .parent()
                        .and_then(|group| group.parent())
                        .is_some_and(|decl| {
                            kind(&decl) == Some(N::PropertyDecl)
                                || ast::Param::cast(decl).is_some_and(|param| param.is_promoted())
                        })
                {
                    self.unavailable(
                        name.syntax().text_range(),
                        "The '#[\\Override]' attribute on properties",
                        (8, 5),
                    );
                }
            }
            Some(N::Param) => {
                if let Some(modifiers) =
                    ast::Param::cast(node.clone()).and_then(|param| param.modifiers())
                {
                    if modifiers.has(ast::Modifier::Final) {
                        self.unavailable(
                            modifiers.syntax().text_range(),
                            "Final promoted properties",
                            (8, 5),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "level_85_tests.rs"]
mod tests;
