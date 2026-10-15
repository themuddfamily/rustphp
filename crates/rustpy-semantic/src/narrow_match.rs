//! Captured match predicates. Canonical empty builtin class patterns only in this slice.
use super::*;
impl Inferer<'_> {
    pub(crate) fn narrow_match_predicate(
        &self,
        file: &Arc<FileInfo>,
        ty: &Type,
        pattern: &SyntaxNode,
        positive: bool,
        name: &str,
    ) -> Type {
        let Some(case) = pattern.ancestors().take(32).find_map(ast::CaseClause::cast) else {
            return ty.clone();
        };
        let Some(statement) = case
            .syntax()
            .ancestors()
            .take(32)
            .find_map(ast::MatchStmt::cast)
        else {
            return ty.clone();
        };
        let Some(ast::Expr::Name(subject)) = statement.subject().map(|subject| subject.unparen())
        else {
            return ty.clone();
        };
        if subject.name_text() != name {
            return ty.clone();
        }
        self.narrow_match_value(file, ty, pattern, positive, 0)
    }
    fn narrow_match_value(
        &self,
        file: &Arc<FileInfo>,
        ty: &Type,
        pattern: &SyntaxNode,
        positive: bool,
        depth: usize,
    ) -> Type {
        if depth >= 16 || pattern.text_range().len() > rustpy_core::TextSize::new(4096) {
            return ty.clone();
        }
        match pattern.kind() {
            SyntaxKind::MATCH_AS_PATTERN | SyntaxKind::MATCH_GROUP_PATTERN => pattern
                .children()
                .find(|node| node.kind().is_pattern())
                .map_or_else(
                    || ty.clone(),
                    |inner| self.narrow_match_value(file, ty, &inner, positive, depth + 1),
                ),
            SyntaxKind::MATCH_CLASS_PATTERN
                if !pattern.children().any(|node| {
                    matches!(
                        node.kind(),
                        SyntaxKind::MATCH_CLASS_ARG | SyntaxKind::MATCH_KEYWORD_PATTERN
                    )
                }) =>
            {
                let Some(token) = ast::token(pattern, SyntaxKind::IDENT) else {
                    return ty.clone();
                };
                if !matches!(token.text(), "int" | "str" | "bytes" | "bool" | "float")
                    || pattern
                        .children_with_tokens()
                        .filter_map(|item| item.into_token())
                        .any(|token| token.kind() == SyntaxKind::DOT)
                {
                    return ty.clone();
                }
                if !crate::match_support::member_source_stable(file, token.text()) {
                    return ty.clone();
                }
                let scope = self.scope_of(file, pattern);
                // Any user binding shadows the builtin class and cannot certify a pattern.
                if file.scopes.resolve(scope, token.text()).is_some() {
                    return ty.clone();
                }
                let Some(definition) = self.resolve_name(file, scope, token.text()) else {
                    return ty.clone();
                };
                if definition.file.path != std::path::Path::new("<typeshed>/builtins.pyi")
                    || !definition.file.is_stub
                {
                    return ty.clone();
                }
                let Type::Class(class, args) =
                    self.type_of_binding(&definition.file, definition.binding)
                else {
                    return ty.clone();
                };
                self.narrow_to_classes(ty, &[Type::Instance(class, args)], positive, false)
            }
            SyntaxKind::MATCH_VALUE_PATTERN => {
                let Some(value) = crate::match_support::integer_pattern(pattern) else {
                    return ty.clone();
                };
                let filtered = members(ty)
                    .into_iter()
                    .filter(|member| match member {
                        Type::Literal(LiteralValue::Int(integer)) => {
                            (*integer == value) == positive
                        }
                        Type::Literal(LiteralValue::Bool(boolean)) => {
                            (i64::from(*boolean) == value) == positive
                        }
                        Type::Literal(_) | Type::None => !positive,
                        _ => true,
                    })
                    .collect();
                union_live(filtered)
            }
            SyntaxKind::MATCH_WILDCARD_PATTERN | SyntaxKind::MATCH_CAPTURE_PATTERN => {
                if positive {
                    ty.clone()
                } else {
                    Type::Never
                }
            }
            _ => ty.clone(),
        }
    }
    pub(crate) fn match_capture_type(
        &self,
        file: &Arc<FileInfo>,
        binding: &crate::scope::Binding,
    ) -> Type {
        let Some(pattern) = crate::match_support::pattern_at(file, binding.node_range) else {
            return Type::Unknown;
        };
        if !matches!(
            pattern.kind(),
            SyntaxKind::MATCH_AS_PATTERN | SyntaxKind::MATCH_CAPTURE_PATTERN
        ) {
            return Type::Unknown;
        }
        let Some(case) = pattern.ancestors().take(32).find_map(ast::CaseClause::cast) else {
            return Type::Unknown;
        };
        // Nested captures need an element/attribute projection; never give them the whole subject.
        if case
            .pattern()
            .is_none_or(|top| top.text_range() != pattern.text_range())
        {
            return Type::Unknown;
        }
        let Some(statement) = case
            .syntax()
            .ancestors()
            .take(32)
            .find_map(ast::MatchStmt::cast)
        else {
            return Type::Unknown;
        };
        let Some(subject) = statement.subject() else {
            return Type::Unknown;
        };
        if !matches!(subject.clone().unparen(), ast::Expr::Name(_)) {
            return Type::Unknown;
        }
        let current = self.db.file(file.id);
        if current
            .as_ref()
            .is_none_or(|current| !Arc::ptr_eq(current, file))
        {
            return Type::Unknown;
        }
        let ty = self.type_of_expr(file, &subject);
        self.narrow_match_value(file, &ty, &pattern, true, 0)
    }
}
