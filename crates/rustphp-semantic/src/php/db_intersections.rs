//! Bounded intersection member composition and explicit callback access scopes.
use super::*;

pub(super) fn components(ty: &PhpType) -> Vec<&PhpType> {
    fn visit<'a>(ty: &'a PhpType, out: &mut Vec<&'a PhpType>, depth: usize) {
        if depth > 16 || out.len() >= 256 {
            return;
        }
        match ty {
            PhpType::Intersection(items) | PhpType::Union(items) => {
                for item in items.iter().take(256) {
                    visit(item, out, depth + 1);
                }
            }
            _ => out.push(ty),
        }
    }
    let mut out = Vec::new();
    visit(ty, &mut out, 0);
    out
}
impl PhpDb {
    pub fn valid_function_scope(&self, scope: &FunctionScope) -> bool {
        let PhpType::Named { fqn, .. } = &scope.base else {
            return false;
        };
        let Some(base) = self.class(fqn) else {
            return false;
        };
        base.kind == ClassKind::Class && !base.is_final && scope.traits.len() <= 64
            && scope.traits.iter().all(|ty| matches!(ty, PhpType::Named { fqn, .. } if self.class(fqn).is_some_and(|class| class.kind == ClassKind::Trait)))
    }

    /// Access from source lexical scope or an explicitly proven generated
    /// subclass. A receiver type, including an annotated intersection, is never
    /// by itself a visibility grant.
    pub fn member_accessible(
        &self,
        member: &MemberRef,
        caller: Option<&ClassInfo>,
        scope: Option<&FunctionScope>,
    ) -> bool {
        if member.visibility == Visibility::Public {
            return true;
        }
        if let Some(caller) = caller {
            let same = caller.fqn.eq_ignore_ascii_case(&member.class.fqn);
            let trait_member = member.class.kind == ClassKind::Trait
                && self.is_subclass(&caller.fqn, &member.class.fqn);
            if same
                || trait_member
                || member.visibility == Visibility::Protected
                    && (self.is_subclass(&caller.fqn, &member.class.fqn)
                        || self.is_subclass(&member.class.fqn, &caller.fqn))
            {
                return true;
            }
        }
        let Some(scope) = scope.filter(|scope| self.valid_function_scope(scope)) else {
            return false;
        };
        let composed = scope.traits.iter().any(|ty| {
            self.hierarchy(ty).iter().any(|(class, _)| {
                class.kind == ClassKind::Trait && class.fqn.eq_ignore_ascii_case(&member.class.fqn)
            })
        });
        if composed {
            return true;
        }
        member.visibility == Visibility::Protected
            && self
                .hierarchy(&scope.base)
                .iter()
                .any(|(class, _)| class.fqn.eq_ignore_ascii_case(&member.class.fqn))
    }

    fn intersection_override_compatible(&self, derived: &MemberRef, base: &MemberRef) -> bool {
        if base.visibility == Visibility::Private {
            return true;
        }
        let (Some(derived_method), Some(base_method)) = (&derived.method, &base.method) else {
            return false;
        };
        let subtype = |value: &PhpType, target: &PhpType| {
            value == target || self.generic_compatible(value, target) == Some(true)
        };
        derived.visibility <= base.visibility
            && derived.is_static == base.is_static
            && derived_method.by_ref == base_method.by_ref
            && subtype(&derived_method.return_type, &base_method.return_type)
            && derived_method
                .params
                .iter()
                .filter(|p| !p.has_default && !p.variadic)
                .count()
                <= base_method
                    .params
                    .iter()
                    .filter(|p| !p.has_default && !p.variadic)
                    .count()
            && base_method.params.iter().enumerate().all(|(index, old)| {
                derived_method
                    .params
                    .get(index)
                    .or_else(|| derived_method.params.last().filter(|p| p.variadic))
                    .is_some_and(|new| {
                        old.by_ref == new.by_ref
                            && (!old.variadic || new.variadic)
                            && subtype(&old.ty, &new.ty)
                    })
            })
    }

    pub(super) fn intersection_members(&self, ty: &PhpType) -> Option<Vec<MemberRef>> {
        let PhpType::Intersection(_) = ty else {
            return None;
        };
        fn within_budget(ty: &PhpType, depth: usize, budget: &mut usize) -> bool {
            if depth > 16 || *budget == 0 {
                return false;
            }
            *budget -= 1;
            match ty {
                PhpType::Intersection(items) => items
                    .iter()
                    .all(|item| within_budget(item, depth + 1, budget)),
                _ => true,
            }
        }
        if !within_budget(ty, 0, &mut 256) {
            return Some(Vec::new());
        }
        fn has_union(ty: &PhpType) -> bool {
            match ty {
                PhpType::Union(_) => true,
                PhpType::Intersection(items) => items.iter().any(has_union),
                _ => false,
            }
        }
        if has_union(ty) {
            return None;
        }
        let parts = components(ty);
        if parts.len() > 65 {
            return Some(Vec::new());
        }
        // Unknown components cannot establish collision precedence.
        if parts.is_empty()
            || parts
                .iter()
                .any(|part| !matches!(part, PhpType::Named {fqn, ..} if self.class(fqn).is_some()))
        {
            // Preserve the existing structural-property refinement path and
            // partial nominal lookup when this is not a proven nominal mix.
            return None;
        }
        let mut parts = parts;
        parts.sort_by_key(|part| match part {
            PhpType::Named { fqn, .. } => match self.class(fqn).map(|class| class.kind) {
                Some(ClassKind::Trait) => 0,
                Some(ClassKind::Class | ClassKind::Enum) => 1,
                _ => 2,
            },
            _ => 3,
        });
        let mut result: Vec<(MemberRef, ClassKind)> = Vec::new();
        let mut conflicts: Vec<(MemberKind, String)> = Vec::new();
        for part in parts {
            let PhpType::Named { fqn, .. } = part else {
                continue;
            };
            let origin = self.class(fqn).unwrap().kind;
            let hierarchy = self.hierarchy(part);
            for mut member in self.members(part).into_iter().take(4096) {
                // Rebind late-static/self return contracts to the complete
                // receiver without discarding this component's generic map.
                if let Some((_, bindings)) = hierarchy
                    .iter()
                    .find(|(class, _)| class.fqn.eq_ignore_ascii_case(&member.class.fqn))
                {
                    if let Some(raw) = member
                        .class
                        .methods
                        .iter()
                        .find(|method| method.location == member.location)
                    {
                        let resolved =
                            resolve_method(raw, &|value| value.substitute(Some(ty), &bindings));
                        member.ty = resolved.return_type.clone();
                        if let Some(method) = &mut member.method {
                            method.params = resolved.params;
                            method.return_type = resolved.return_type;
                        }
                    }
                }
                let same_name = |kind: MemberKind, name: &str| {
                    kind == member.kind
                        && if kind == MemberKind::Method {
                            name.eq_ignore_ascii_case(&member.name)
                        } else {
                            name == member.name
                        }
                };
                if conflicts.iter().any(|(kind, name)| same_name(*kind, name)) {
                    continue;
                }
                let Some(index) = result
                    .iter()
                    .position(|(old, _)| same_name(old.kind, &old.name))
                else {
                    result.push((member, origin));
                    continue;
                };
                let (old, old_origin) = &result[index];
                if old.location == member.location
                    && old.ty == member.ty
                    && same_parameters(old, &member)
                {
                    continue;
                }
                let trait_override = *old_origin == ClassKind::Trait && origin != ClassKind::Trait;
                let valid_trait_override = trait_override
                    && match member.kind {
                        MemberKind::Method => {
                            !member.method.as_ref().is_some_and(|method| method.is_final)
                                && !old.method.as_ref().is_some_and(|method| method.is_abstract)
                                && self.intersection_override_compatible(old, &member)
                        }
                        _ => {
                            old.ty == member.ty
                                && old.is_static == member.is_static
                                && old.visibility == member.visibility
                        }
                    };
                let inherited = !old.class.fqn.eq_ignore_ascii_case(&member.class.fqn)
                    && self.is_subclass(&old.class.fqn, &member.class.fqn);
                let compatible_contract = origin == ClassKind::Interface
                    && if *old_origin == ClassKind::Interface {
                        old.ty == member.ty && same_parameters(old, &member)
                    } else {
                        self.intersection_override_compatible(old, &member)
                    };
                if valid_trait_override || !trait_override && (inherited || compatible_contract) {
                    continue;
                }
                if !trait_override
                    && origin != ClassKind::Trait
                    && *old_origin != ClassKind::Trait
                    && !old.class.fqn.eq_ignore_ascii_case(&member.class.fqn)
                    && self.is_subclass(&member.class.fqn, &old.class.fqn)
                {
                    result[index] = (member, origin);
                    continue;
                }
                // A later component may be the concrete implementation of an
                // abstract trait requirement; independent concrete traits do
                // not gain an arbitrary winner without an adaptation rule.
                if old.method.as_ref().is_some_and(|method| method.is_abstract)
                    && member
                        .method
                        .as_ref()
                        .is_some_and(|method| !method.is_abstract)
                    && same_parameters(old, &member)
                    && old.ty == member.ty
                {
                    result[index] = (member, origin);
                    continue;
                }
                conflicts.push((member.kind, member.name.clone()));
                result.remove(index);
            }
        }
        Some(result.into_iter().map(|(member, _)| member).collect())
    }
}
fn same_parameters(a: &MemberRef, b: &MemberRef) -> bool {
    match (&a.method, &b.method) {
        (Some(a), Some(b)) => {
            a.is_static == b.is_static
                && a.by_ref == b.by_ref
                && a.params.len() == b.params.len()
                && a.params.iter().zip(&b.params).all(|(a, b)| {
                    a.name == b.name
                        && a.ty == b.ty
                        && a.by_ref == b.by_ref
                        && a.variadic == b.variadic
                        && a.has_default == b.has_default
                })
        }
        (None, None) => true,
        _ => false,
    }
}

impl FunctionScope {
    pub fn receiver(&self) -> PhpType {
        if self.traits.is_empty() {
            self.base.clone()
        } else {
            PhpType::Intersection(
                std::iter::once(self.base.clone())
                    .chain(self.traits.iter().cloned())
                    .collect(),
            )
        }
    }
}

#[cfg(test)]
#[path = "db_intersections_tests.rs"]
mod tests;
