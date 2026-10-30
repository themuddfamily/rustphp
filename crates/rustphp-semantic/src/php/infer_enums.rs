use super::*;
impl Analyzer<'_> {
    fn enum_intersect(&self, current: &PhpType, case: &PhpType) -> PhpType {
        if *current == PhpType::Never {
            return PhpType::Never;
        }
        PhpType::union(current.members().into_iter().map(|member| {
            match self.db.enum_case_compatible(member, case) {
                Some(false) => PhpType::Never,
                _ => case.clone(),
            }
        }))
    }
    fn enum_exclude(&self, current: &PhpType, case: &PhpType) -> PhpType {
        PhpType::union(current.members().into_iter().flat_map(|member| {
            if member.enum_identity().is_some() {
                return if self.db.enum_case_compatible(member, case) == Some(true) {
                    vec![]
                } else {
                    vec![member.clone()]
                };
            }
            if let PhpType::Named { fqn, .. } = member {
                if case
                    .class_names()
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(fqn))
                {
                    if let Some(cases) = self.db.enum_cases(fqn) {
                        return cases
                            .into_iter()
                            .filter(|member| {
                                self.db.enum_case_compatible(member, case) != Some(true)
                            })
                            .collect();
                    }
                }
            }
            vec![member.clone()]
        }))
    }
    pub(super) fn enum_narrow(
        &mut self,
        a: &PhpSyntaxNode,
        b: &PhpSyntaxNode,
        operator: T,
        env: &Env,
    ) -> Option<(Env, Env)> {
        if !matches!(
            operator,
            T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual
        ) {
            return None;
        }
        let (place, literal) = if place_key(a).is_some()
            && self
                .out
                .type_of(b)
                .is_some_and(|ty| ty.enum_identity().is_some())
        {
            (a, b)
        } else {
            (b, a)
        };
        let case = self.out.type_of(literal)?.clone();
        case.enum_identity()?;
        let key = place_key(place)?;
        let current = self.place_type(place, &key, env);
        if matches!(operator, T::IsEqual | T::IsNotEqual)
            && !current.members().iter().all(|member| {
                member.enum_identity().is_some()
                    || matches!(member,PhpType::Named{fqn,..}if self.db.enum_cases(fqn).is_some())
            })
        {
            return None;
        }
        let (mut yes, mut no) = (env.clone(), env.clone());
        yes.insert(key.clone(), self.enum_intersect(&current, &case));
        no.insert(key, self.enum_exclude(&current, &case));
        Some(if matches!(operator, T::IsNotEqual | T::IsNotIdentical) {
            (no, yes)
        } else {
            (yes, no)
        })
    }
    pub(super) fn enum_match(
        &mut self,
        node: &PhpSyntaxNode,
        subject: &PhpSyntaxNode,
        ty: &PhpType,
        env: &Env,
    ) -> Option<PhpType> {
        if !ty.members().iter().all(|member| {
            member.enum_identity().is_some()
                || matches!(member,PhpType::Named{fqn,..}if self.db.enum_cases(fqn).is_some())
        }) {
            return None;
        }
        let expression = ast::MatchExpr::cast(node.clone())?;
        if expression.arms().take(257).count() > 256 {
            return None;
        }
        let place = place_key(subject);
        let mut remaining = ty.clone();
        let mut types = Vec::new();
        let mut default = None;
        for arm in expression.arms().take(256) {
            let parts = arm.exprs();
            let Some(body) = parts.last() else {
                continue;
            };
            if arm.is_default() {
                default = Some(body.syntax().clone());
                continue;
            }
            let mut candidates = Vec::new();
            let mut scratch = env.clone();
            for condition in parts.iter().take(parts.len().saturating_sub(1)) {
                let condition = self.expr(condition.syntax(), &mut scratch);
                if condition.enum_identity().is_some() {
                    candidates.push(self.enum_intersect(&remaining, &condition));
                    remaining = self.enum_exclude(&remaining, &condition);
                } else {
                    candidates.push(remaining.clone());
                }
            }
            let branch = PhpType::union(candidates);
            let mut branch_env = env.clone();
            if let Some(place) = &place {
                branch_env.insert(place.clone(), branch.clone());
            }
            let body = self.expr(body.syntax(), &mut branch_env);
            if branch != PhpType::Never {
                types.push(body);
            }
        }
        if let Some(default) = default {
            let mut branch_env = env.clone();
            if let Some(place) = place {
                branch_env.insert(place, remaining.clone());
            }
            let body = self.expr(&default, &mut branch_env);
            if remaining != PhpType::Never {
                types.push(body);
            }
        }
        Some(PhpType::union(types))
    }
}
pub(super) fn enum_compare(a: &PhpType, b: &PhpType, operator: T) -> Option<PhpType> {
    if !matches!(
        operator,
        T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual
    ) {
        return None;
    }
    if matches!(a, PhpType::Union(_)) || matches!(b, PhpType::Union(_)) {
        let left = a.members();
        let right = b.members();
        if left.len().saturating_mul(right.len()) > 4096 {
            return None;
        }
        let mut values = Vec::new();
        for a in left {
            for b in &right {
                values.push(enum_compare(a, b, operator)?);
            }
        }
        return Some(PhpType::union(values));
    }
    let equal = if let (Some((af, ac)), Some((bf, bc))) = (a.enum_identity(), b.enum_identity()) {
        Some(af.eq_ignore_ascii_case(bf) && ac == bc)
    } else if matches!(operator, T::IsIdentical | T::IsNotIdentical)
        && (a.enum_identity().is_some()
            && matches!(
                b.base_type(),
                PhpType::Null
                    | PhpType::Int
                    | PhpType::Float
                    | PhpType::String
                    | PhpType::Bool
                    | PhpType::True
                    | PhpType::False
                    | PhpType::Array { .. }
                    | PhpType::Shape(_)
            )
            || b.enum_identity().is_some()
                && matches!(
                    a.base_type(),
                    PhpType::Null
                        | PhpType::Int
                        | PhpType::Float
                        | PhpType::String
                        | PhpType::Bool
                        | PhpType::True
                        | PhpType::False
                        | PhpType::Array { .. }
                        | PhpType::Shape(_)
                ))
    {
        Some(false)
    } else {
        None
    }?;
    Some(
        if equal ^ matches!(operator, T::IsNotIdentical | T::IsNotEqual) {
            PhpType::True
        } else {
            PhpType::False
        },
    )
}
