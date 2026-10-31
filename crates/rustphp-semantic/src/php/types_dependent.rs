//! Retained, execution-free dependent PHPDoc operators.
use super::{scalar_compatible, scalar_disjoint, PhpType};
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DependentType {
    Opaque {
        spelling: String,
        base: PhpType,
    },
    KeyOf(PhpType),
    ValueOf(PhpType),
    Offset {
        container: PhpType,
        key: PhpType,
    },
    Conditional {
        subject: PhpType,
        target: PhpType,
        then_type: PhpType,
        else_type: PhpType,
        negated: bool,
    },
    /// A parameter name, without `$`; separate from template names.
    Parameter(String),
    ClassConstant {
        class: PhpType,
        member: String,
    },
    /// `static<A, B>` / `self<A, B>`: the late-bound receiver class with
    /// explicit generic arguments, reduced once the receiver is known.
    Instance {
        receiver: PhpType,
        args: Vec<PhpType>,
    },
}
#[derive(Clone, Debug, Default)]
pub struct DependentContext {
    pub receiver: Option<PhpType>,
    pub lexical_class: Option<String>,
    pub bindings: Vec<(String, PhpType)>,
    pub parameters: Vec<(String, PhpType)>,
    pub origin: Option<crate::php::model::Location>,
    /// Keep unresolved template operators symbolic until a later instantiation.
    pub preserve_unbound: bool,
}
impl DependentType {
    pub fn map_types(&self, map: impl Fn(&PhpType) -> PhpType) -> Self {
        match self {
            Self::Opaque { spelling, base } => Self::Opaque {
                spelling: spelling.clone(),
                base: map(base),
            },
            Self::KeyOf(t) => Self::KeyOf(map(t)),
            Self::ValueOf(t) => Self::ValueOf(map(t)),
            Self::Offset { container, key } => Self::Offset {
                container: map(container),
                key: map(key),
            },
            Self::Conditional {
                subject,
                target,
                then_type,
                else_type,
                negated,
            } => Self::Conditional {
                subject: map(subject),
                target: map(target),
                then_type: map(then_type),
                else_type: map(else_type),
                negated: *negated,
            },
            Self::ClassConstant { class, member } => Self::ClassConstant {
                class: if matches!(class, PhpType::SelfType | PhpType::Parent | PhpType::Static) {
                    class.clone()
                } else {
                    map(class)
                },
                member: member.clone(),
            },
            Self::Parameter(name) => Self::Parameter(name.clone()),
            Self::Instance { receiver, args } => Self::Instance {
                receiver: map(receiver),
                args: args.iter().map(&map).collect(),
            },
        }
    }
    pub fn operands(&self) -> Vec<&PhpType> {
        match self {
            Self::Opaque { base, .. } => vec![base],
            Self::KeyOf(t) | Self::ValueOf(t) => vec![t],
            Self::Offset { container, key } => vec![container, key],
            Self::Conditional {
                subject,
                target,
                then_type,
                else_type,
                ..
            } => vec![subject, target, then_type, else_type],
            Self::ClassConstant { class, .. } => vec![class],
            Self::Parameter(_) => Vec::new(),
            Self::Instance { receiver, args } => std::iter::once(receiver).chain(args).collect(),
        }
    }
    /// Reductions that need no project index. Unknown operands remain symbolic.
    pub fn reduce(&self) -> Option<PhpType> {
        use PhpType as P;
        match self {
            // A resolved receiver takes the written arguments; receivers
            // without a generic shape (anonymous classes, `object`) keep theirs.
            Self::Instance { receiver, args } => match receiver {
                P::Named { fqn, .. } => Some(P::Named {
                    fqn: fqn.clone(),
                    args: args.clone(),
                }),
                P::Union(items) => Some(P::union(items.iter().map(|item| {
                    Self::Instance {
                        receiver: item.clone(),
                        args: args.clone(),
                    }
                    .reduce()
                    .unwrap_or_else(|| {
                        P::dependent(Self::Instance {
                            receiver: item.clone(),
                            args: args.clone(),
                        })
                    })
                }))),
                P::Static | P::SelfType | P::Parent | P::Template(_) | P::Dependent(_) => None,
                other => Some(other.clone()),
            },
            Self::KeyOf(P::Collection(facts)) => {
                let key = facts.iteration().0;
                // An untyped open tail admits every legal PHP array key,
                // not arbitrary values from mixed (objects, arrays, null).
                Some(if key.is_mixed() {
                    P::union([P::Int, P::String])
                } else {
                    key
                })
            }
            Self::ValueOf(P::Collection(facts)) => Some(facts.iteration().1),
            Self::Offset {
                container: P::Collection(facts),
                key,
            } => {
                let name = super::array_key(key);
                if let Some(name) = name {
                    if let P::Shape(fields) = facts.array.as_ref() {
                        if fields.iter().any(|(k, _, _)| *k == name) {
                            return Self::Offset {
                                container: (*facts.array).clone(),
                                key: key.clone(),
                            }
                            .reduce();
                        }
                    }
                }
                if facts.list == super::ArrayListness::List {
                    if let P::IntLiteral(index) = key {
                        if *index >= 0 {
                            return Some(
                                P::Collection(facts.clone()).element(Some(&index.to_string())),
                            );
                        }
                    }
                }
                let (allowed, value) = facts.iteration();
                if super::scalar_compatible(key, &allowed) == Some(true) {
                    Some(value)
                } else {
                    None
                }
            }
            Self::KeyOf(P::Shape(fields)) => {
                Some(P::union(fields.iter().map(|(key, _, _)| shape_key(key))))
            }
            Self::ValueOf(P::Shape(fields)) => {
                Some(P::union(fields.iter().map(|(_, value, _)| value.clone())))
            }
            Self::KeyOf(P::Array { key, .. }) => Some(if key.is_mixed() {
                P::union([P::Int, P::String])
            } else {
                (**key).clone()
            }),
            Self::ValueOf(P::Array { value, .. }) => Some((**value).clone()),
            Self::KeyOf(P::Union(items)) | Self::ValueOf(P::Union(items)) => {
                let values = items
                    .iter()
                    .map(|item| match self {
                        Self::KeyOf(_) => Self::KeyOf(item.clone()).reduce(),
                        _ => Self::ValueOf(item.clone()).reduce(),
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(P::union(values))
            }
            Self::Offset {
                container: P::Shape(fields),
                key,
            } => {
                if let P::Union(keys) = key {
                    return Some(P::union(keys.iter().map(|key| {
                        Self::Offset {
                            container: P::Shape(fields.clone()),
                            key: key.clone(),
                        }
                        .reduce()
                        .unwrap_or(P::Mixed)
                    })));
                }
                let name = match key {
                    P::StringLiteral(name) => name.clone(),
                    P::IntLiteral(value) => value.to_string(),
                    _ => return None,
                };
                let (_, value, optional) = fields.iter().find(|(key, _, _)| key == &name)?;
                Some(if *optional {
                    P::nullable(value.clone())
                } else {
                    value.clone()
                })
            }
            Self::Offset {
                container:
                    P::Array {
                        key: allowed,
                        value,
                    },
                key,
            } => {
                if key.has_unbound_dependent() {
                    return None;
                }
                if allowed.is_mixed() || scalar_compatible(key, allowed) == Some(true) {
                    Some((**value).clone())
                } else {
                    None
                }
            }
            Self::Offset {
                container: P::Union(items),
                key,
            } => Some(P::union(items.iter().map(|item| {
                Self::Offset {
                    container: item.clone(),
                    key: key.clone(),
                }
                .reduce()
                .unwrap_or(P::Mixed)
            }))),
            Self::Conditional {
                subject,
                target,
                then_type,
                else_type,
                negated,
            } => {
                if let P::Union(items) = subject {
                    return Some(P::union(
                        items
                            .iter()
                            .map(|member| {
                                Self::Conditional {
                                    subject: member.clone(),
                                    target: target.clone(),
                                    then_type: replace_type(then_type, subject, member),
                                    else_type: replace_type(else_type, subject, member),
                                    negated: *negated,
                                }
                                .reduce()
                            })
                            .collect::<Option<Vec<_>>>()?,
                    ));
                }
                if matches!(subject, P::Never) {
                    return Some(P::Never);
                }
                if matches!((subject, target), (P::Bool, P::True | P::False)) {
                    return None;
                }
                let strict_numeric = subject.integer_bounds().is_some()
                    && matches!(target, P::Float)
                    || matches!(subject, P::Float) && target.integer_bounds().is_some();
                let yes = if strict_numeric {
                    Some(false)
                } else if subject == target || matches!(target, P::Mixed) {
                    Some(true)
                } else if matches!(subject, P::Template(_) | P::Dependent(_) | P::Mixed) {
                    None
                } else if scalar_compatible(subject, target) == Some(true) {
                    Some(true)
                } else if scalar_disjoint(subject, target) == Some(true)
                    || matches!(subject, P::Null)
                        && !matches!(
                            target,
                            P::Mixed | P::Template(_) | P::Dependent(_) | P::Union(_)
                        )
                {
                    Some(false)
                } else {
                    None
                }?;
                Some(if yes ^ *negated {
                    then_type.clone()
                } else {
                    else_type.clone()
                })
            }
            _ => None,
        }
    }
    pub fn unresolved_base(&self) -> PhpType {
        match self {
            Self::Opaque { base, .. } => base.base_type(),
            Self::KeyOf(_) => PhpType::union([PhpType::Int, PhpType::String]),
            Self::Conditional {
                then_type,
                else_type,
                ..
            } => PhpType::union([then_type.base_type(), else_type.base_type()]),
            _ => PhpType::Mixed,
        }
    }
}
pub fn shape_key(key: &str) -> PhpType {
    key.parse::<i64>()
        .ok()
        .filter(|value| value.to_string() == key)
        .map_or_else(|| PhpType::string_literal(key.into()), PhpType::IntLiteral)
}
impl PhpType {
    pub fn dependent(operator: DependentType) -> Self {
        Self::Dependent(Box::new(operator))
    }
    pub fn contains_dependent(&self) -> bool {
        match self {
            Self::Collection(facts) => {
                facts.array.contains_dependent()
                    || facts
                        .tail
                        .as_ref()
                        .is_some_and(|(k, v)| k.contains_dependent() || v.contains_dependent())
            }
            Self::Dependent(_) => true,
            Self::Array { key, value } | Self::Iterable { key, value } => {
                key.contains_dependent() || value.contains_dependent()
            }
            Self::Named { args, .. } | Self::Union(args) | Self::Intersection(args) => {
                args.iter().any(Self::contains_dependent)
            }
            Self::Shape(fields) | Self::ObjectShape(fields) => {
                fields.iter().any(|(_, ty, _)| ty.contains_dependent())
            }
            Self::ClassString(Some(inner)) => inner.contains_dependent(),
            Self::CallableSignature(signature) => {
                signature.params.iter().any(|p| p.ty.contains_dependent())
                    || signature.return_type.contains_dependent()
            }
            _ => false,
        }
    }
    pub fn has_unbound_dependent(&self) -> bool {
        match self {
            Self::Template(_) => true,
            Self::Collection(facts) => {
                facts.array.has_unbound_dependent()
                    || facts.tail.as_ref().is_some_and(|(k, v)| {
                        k.has_unbound_dependent() || v.has_unbound_dependent()
                    })
            }
            Self::Dependent(operator) => {
                matches!(**operator, DependentType::Parameter(_))
                    || operator
                        .operands()
                        .iter()
                        .any(|t| t.has_unbound_dependent())
            }
            Self::Array { key, value } | Self::Iterable { key, value } => {
                key.has_unbound_dependent() || value.has_unbound_dependent()
            }
            Self::Named { args, .. } | Self::Union(args) | Self::Intersection(args) => {
                args.iter().any(Self::has_unbound_dependent)
            }
            Self::Shape(fields) | Self::ObjectShape(fields) => {
                fields.iter().any(|(_, ty, _)| ty.has_unbound_dependent())
            }
            Self::ClassString(Some(inner)) => inner.has_unbound_dependent(),
            Self::CallableSignature(signature) => {
                signature
                    .params
                    .iter()
                    .any(|p| p.ty.has_unbound_dependent())
                    || signature.return_type.has_unbound_dependent()
            }
            _ => false,
        }
    }
}

/// Replace a tested type expression inside a branch, preserving correlations
/// such as `(T is int ? array<T> : never)` when T is a union.
pub fn replace_type(ty: &PhpType, subject: &PhpType, replacement: &PhpType) -> PhpType {
    if ty == subject {
        return replacement.clone();
    }
    let map = |ty: &PhpType| replace_type(ty, subject, replacement);
    match ty {
        PhpType::Collection(facts) => facts.map_types(map).into_type(),
        PhpType::Dependent(operator) => PhpType::dependent(operator.map_types(map)),
        PhpType::Array { key, value } => PhpType::array(map(key), map(value)),
        PhpType::Iterable { key, value } => PhpType::Iterable {
            key: Box::new(map(key)),
            value: Box::new(map(value)),
        },
        PhpType::Named { fqn, args } => PhpType::Named {
            fqn: fqn.clone(),
            args: args.iter().map(map).collect(),
        },
        PhpType::Union(items) => PhpType::union(items.iter().map(map)),
        PhpType::Intersection(items) => PhpType::Intersection(items.iter().map(map).collect()),
        PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
            let fields = fields
                .iter()
                .map(|(key, value, optional)| (key.clone(), map(value), *optional))
                .collect();
            if matches!(ty, PhpType::Shape(_)) {
                PhpType::Shape(fields)
            } else {
                PhpType::ObjectShape(fields)
            }
        }
        PhpType::CallableSignature(signature) => {
            PhpType::CallableSignature(Box::new(signature.map_types(map)))
        }
        PhpType::ClassString(Some(inner)) => PhpType::ClassString(Some(Box::new(map(inner)))),
        _ => ty.clone(),
    }
}
