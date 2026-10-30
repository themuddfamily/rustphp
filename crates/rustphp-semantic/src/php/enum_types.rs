//! Bounded enum singleton facts; backing values never replace object identity.
use super::{
    db::{MemberKind, PhpDb},
    model::ClassKind,
    types::{ArrayFacts, PhpType as P},
};
impl PhpDb {
    pub fn enum_cases(&self, fqn: &str) -> Option<Vec<P>> {
        let class = self.class(fqn)?;
        if class.kind != ClassKind::Enum {
            return None;
        }
        let cases = class
            .constants
            .iter()
            .filter(|c| c.is_case)
            .take(257)
            .collect::<Vec<_>>();
        if cases.len() > 256 {
            return None;
        }
        Some(
            cases
                .into_iter()
                .map(|case| P::enum_case(&class.fqn, &case.name))
                .collect(),
        )
    }
    pub fn enum_case_backing(&self, ty: &P) -> P {
        let P::EnumCase { fqn, case } = ty else {
            return P::Mixed;
        };
        let Some(class) = self.class(fqn) else {
            return P::Mixed;
        };
        if class.kind != ClassKind::Enum || class.backing.is_none() {
            return P::Mixed;
        }
        let Some(constant) = class
            .constants
            .iter()
            .find(|c| c.is_case && c.name == *case)
        else {
            return P::Mixed;
        };
        self.evaluate_constant_value(&constant.location, Some(&class.fqn))
    }
    pub fn enum_property_type(&self, receiver: &P, name: &str) -> Option<P> {
        if !matches!(name, "name" | "value") {
            return None;
        }
        let mut values = Vec::new();
        for member in receiver.members() {
            let cases = match member {
                P::EnumCase { fqn, case } => {
                    let all = self.enum_cases(fqn)?;
                    if !all
                        .iter()
                        .any(|item| matches!(item,P::EnumCase{case:name,..} if name==case))
                    {
                        return Some(P::Mixed);
                    }
                    vec![member.clone()]
                }
                P::Named { fqn, .. } => self.enum_cases(fqn)?,
                _ => return None,
            };
            for case in cases {
                if name == "name" {
                    if let P::EnumCase { case, .. } = case {
                        values.push(P::string_literal(case));
                    }
                } else {
                    let value = self.enum_case_backing(&case);
                    if value.is_mixed() {
                        let fqn = case.class_names().first()?.to_string();
                        values.push(self.class(&fqn)?.backing.clone()?);
                    } else {
                        values.push(value);
                    }
                }
            }
        }
        Some(P::union(values))
    }
    /// Conservative acceptance/disjointness for case contracts. A broad enum
    /// may be the requested case, so it is unknown rather than a rejection.
    pub fn enum_case_compatible(&self, value: &P, target: &P) -> Option<bool> {
        match (value, target) {
            (P::EnumCase { fqn: a, case: ac }, P::EnumCase { fqn: b, case: bc }) => {
                Some(a.eq_ignore_ascii_case(b) && ac == bc)
            }
            (P::EnumCase { fqn, .. }, P::Named { fqn: target, args }) if args.is_empty() => {
                if fqn.eq_ignore_ascii_case(target) || self.is_subclass(fqn, target) {
                    Some(true)
                } else {
                    self.class(target).map(|_| false)
                }
            }
            (P::EnumCase { .. }, P::Object) => Some(true),
            (P::Named { fqn, .. }, P::EnumCase { fqn: target, case }) => {
                if fqn.eq_ignore_ascii_case(target) {
                    let cases = self.enum_cases(fqn)?;
                    if cases.len() == 1 {
                        Some(matches!(&cases[0],P::EnumCase{case:name,..}if name==case))
                    } else {
                        None
                    }
                } else if self
                    .class(fqn)
                    .is_some_and(|class| class.kind == ClassKind::Enum || class.is_final)
                {
                    Some(false)
                } else {
                    None
                }
            }
            (P::EnumCase { .. }, P::Callable) => self
                .member(value, MemberKind::Method, "__invoke")
                .map(|_| true),
            (P::EnumCase { .. }, other) | (other, P::EnumCase { .. })
                if matches!(
                    other.base_type(),
                    P::Int
                        | P::Float
                        | P::String
                        | P::Bool
                        | P::True
                        | P::False
                        | P::Null
                        | P::Array { .. }
                        | P::Shape(_)
                        | P::Collection(_)
                        | P::Resource
                ) =>
            {
                Some(false)
            }
            _ => None,
        }
    }
    pub(crate) fn enum_builtin_call(
        &self,
        receiver: &P,
        name: &str,
        args: &[P],
        call: &rustphp_syntax::php::PhpSyntaxNode,
    ) -> Option<P> {
        let names = receiver.class_names();
        if names.len() != 1 {
            return None;
        }
        let class = self.class(names[0])?;
        if class.kind != ClassKind::Enum {
            return None;
        }
        let cases = self.enum_cases(&class.fqn)?;
        if name.eq_ignore_ascii_case("cases") && args.is_empty() {
            let mut facts = ArrayFacts::empty();
            for case in cases {
                facts = facts.write(None, case);
            }
            return Some(facts.into_type());
        }
        if !matches!(name.to_ascii_lowercase().as_str(), "from" | "tryfrom") || args.len() != 1 {
            return None;
        }
        let backing = class.backing.as_ref()?;
        let actual = self.coerce_native_argument(&args[0], backing, backing, call);
        if actual.is_mixed() {
            return Some(if name.eq_ignore_ascii_case("tryFrom") {
                P::nullable(P::union(cases))
            } else {
                P::union(cases)
            });
        }
        let backing_values = cases
            .iter()
            .map(|case| self.enum_case_backing(case))
            .collect::<Vec<_>>();
        let mut values = Vec::new();
        let mut may_miss = false;
        let mut budget = 8192usize;
        for input in actual.members() {
            let mut exact = false;
            let mut uncertain = false;
            for (case, value) in cases.iter().zip(&backing_values) {
                if budget == 0 {
                    return Some(if name.eq_ignore_ascii_case("tryFrom") {
                        P::nullable(P::union(cases.iter().cloned()))
                    } else {
                        P::union(cases.iter().cloned())
                    });
                }
                budget -= 1;
                if value.is_mixed() {
                    uncertain = true;
                    values.push(case.clone());
                } else if super::types::scalar_compatible(input, value) == Some(true) {
                    exact = true;
                    values.push(case.clone());
                } else if super::types::scalar_disjoint(input, value) != Some(true) {
                    uncertain = true;
                    values.push(case.clone());
                }
            }
            may_miss |= !exact || uncertain;
        }
        if name.eq_ignore_ascii_case("tryFrom") && may_miss {
            values.push(P::Null);
        }
        Some(P::union(values))
    }
}
impl P {
    pub fn enum_case(fqn: impl Into<String>, case: impl Into<String>) -> P {
        P::EnumCase {
            fqn: fqn.into().trim_start_matches('\\').into(),
            case: case.into(),
        }
    }
    pub fn enum_identity(&self) -> Option<(&str, &str)> {
        if let P::EnumCase { fqn, case } = self {
            Some((fqn, case))
        } else {
            None
        }
    }
}
