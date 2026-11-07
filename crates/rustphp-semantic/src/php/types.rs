//! PHP types (roadmap "Type system"): declared types, PHPDoc types and the
//! inferred types of expressions share one representation.
//!
//! PHPDoc integer/string literals, integer intervals, non-empty/non-falsy
//! strings, generic containers, shapes and callable signatures retain their
//! constraints. Other qualifier families (`numeric-string`,
//! `literal-string`, case refinements, integer masks) currently retain base types.

pub use super::anonymous::AnonymousClassId;
use std::fmt;
#[path = "types_array.rs"]
mod arrays;
pub use arrays::{
    array_key, array_union, collection_compatible, ArrayFacts, ArrayListness, ArrayNextIndex,
};

#[path = "types_float.rs"]
mod floating;
#[path = "types_scalar.rs"]
mod scalar;
pub use floating::{float_doc_constraint, float_operation, parse_float, FloatValue};
pub use scalar::{decode_string, parse_integer, scalar_compatible, scalar_disjoint};

#[path = "types_dependent.rs"]
mod dependent;
pub use dependent::{replace_type, shape_key, DependentContext, DependentType};

/// One parameter of a PHPDoc or inferred callable signature.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallableParameter {
    pub name: Option<String>,
    pub ty: PhpType,
    pub optional: bool,
    pub variadic: bool,
    pub by_ref: bool,
}
/// Structured callable contracts preserve parameter variance and invocation results.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallableSignature {
    pub params: Vec<CallableParameter>,
    pub return_type: Box<PhpType>,
    pub is_closure: bool,
    pub by_ref: bool,
    pub templates: Vec<super::phpdoc::TemplateDeclaration>,
    pub defaults: Vec<Option<PhpType>>,
    /// Native declarations, aligned with params. None is unknown/PHPDoc-only;
    /// Some(mixed) proves an untyped parameter. Effective docs never replace these.
    pub native_params: Vec<Option<PhpType>>,
}
impl CallableSignature {
    pub fn map_types(&self, map: impl Fn(&PhpType) -> PhpType) -> Self {
        let mut signature = self.clone();
        for parameter in &mut signature.params {
            parameter.ty = map(&parameter.ty);
        }
        signature.return_type = Box::new(map(&self.return_type));
        for value in signature.defaults.iter_mut().flatten() {
            *value = map(value);
        }
        for template in &mut signature.templates {
            template.bound = template.bound.as_ref().map(&map);
            template.default = template.default.as_ref().map(&map);
        }
        signature
    }
}

/// A PHP type.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhpType {
    /// Unknown or `mixed`.
    Mixed,
    /// A captured physical declaration; never a runtime FQN.
    AnonymousClass(AnonymousClassId),
    Never,
    Void,
    Null,
    Bool,
    True,
    False,
    Int,
    IntLiteral(i64),
    IntRange {
        min: Option<i64>,
        max: Option<i64>,
    },
    Float,
    FloatLiteral(FloatValue),
    String,
    StringLiteral(String),
    NonEmptyString,
    NonFalsyString,
    /// `array<K, V>` (`list<T>` has an `int` key); `array` is
    /// `array<mixed, mixed>`.
    Array {
        key: Box<PhpType>,
        value: Box<PhpType>,
    },
    /// `array{a: int, b?: string}`: keys, types and whether a key is optional.
    Shape(Vec<(String, PhpType, bool)>),
    /// Array cardinality, ordered-list constraints and append-index history.
    Collection(Box<ArrayFacts>),
    /// Structural object properties; distinct from array offsets.
    ObjectShape(Vec<(String, PhpType, bool)>),
    /// `iterable<K, V>`.
    Iterable {
        key: Box<PhpType>,
        value: Box<PhpType>,
    },
    Callable,
    CallableSignature(Box<CallableSignature>),
    Object,
    Resource,
    /// A class, interface, trait or enum type with generic arguments
    /// (`Collection<int, User>`); the name is fully qualified, without `\`.
    Named {
        fqn: String,
        args: Vec<PhpType>,
    },
    /// A proven singleton enum object. Backing scalar identity is separate.
    EnumCase {
        fqn: String,
        case: String,
    },
    /// `static` / `$this` (late static binding, resolved against the receiver).
    Static,
    /// `self` before resolution.
    SelfType,
    /// `parent` before resolution.
    Parent,
    /// `class-string` / `class-string<T>`.
    ClassString(Option<Box<PhpType>>),
    /// A template parameter (`@template T`).
    Template(String),
    Dependent(Box<DependentType>),
    Union(Vec<PhpType>),
    Intersection(Vec<PhpType>),
}

/// Array-like members a union keeps apart before they collapse into one
/// widened collection (see [`PhpType::union`]).
const MAX_ARRAY_MEMBERS: usize = 8;

impl PhpType {
    pub fn shape_fields(&self) -> Option<&[(String, PhpType, bool)]> {
        match self {
            Self::Shape(fields) => Some(fields),
            Self::Collection(facts) => facts.array.shape_fields(),
            _ => None,
        }
    }
    pub fn callable_signature(&self) -> Option<&CallableSignature> {
        if let Self::CallableSignature(signature) = self {
            Some(signature)
        } else {
            None
        }
    }

    pub fn named(fqn: impl Into<String>) -> PhpType {
        let fqn = fqn.into();
        if let Some(identity) = AnonymousClassId::from_key(&fqn) {
            return PhpType::AnonymousClass(identity);
        }
        PhpType::Named {
            fqn: fqn.trim_start_matches('\\').to_string(),
            args: Vec::new(),
        }
    }

    pub fn array(key: PhpType, value: PhpType) -> PhpType {
        PhpType::Array {
            key: Box::new(key),
            value: Box::new(value),
        }
    }

    pub fn mixed_array() -> PhpType {
        PhpType::array(PhpType::Mixed, PhpType::Mixed)
    }

    pub fn nullable(inner: PhpType) -> PhpType {
        PhpType::union([inner, PhpType::Null])
    }

    /// The union of `types`, flattened, deduplicated and simplified
    /// (`mixed` absorbs everything, `true|false` is `bool`, a lone member is
    /// itself, no members is `never`).
    pub fn union(types: impl IntoIterator<Item = PhpType>) -> PhpType {
        let mut out: Vec<PhpType> = Vec::new();
        for t in types {
            match t {
                PhpType::Union(inner) => {
                    for i in inner {
                        push_unique(&mut out, i);
                    }
                }
                PhpType::Never => {}
                t => push_unique(&mut out, t),
            }
        }
        let broad_enums = out
            .iter()
            .filter_map(|ty| {
                if let PhpType::Named { fqn, args } = ty {
                    args.is_empty().then(|| fqn.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        out.retain(|ty|!matches!(ty,PhpType::EnumCase{fqn,..} if broad_enums.iter().any(|name|name.eq_ignore_ascii_case(fqn))));
        if out.contains(&PhpType::Mixed) {
            return PhpType::Mixed;
        }
        scalar::merge_ranges(&mut out);
        if out.contains(&PhpType::Int) {
            out.retain(|t| !matches!(t, PhpType::IntLiteral(_) | PhpType::IntRange { .. }));
        }
        if out.contains(&PhpType::Float) {
            out.retain(|t| !matches!(t, PhpType::FloatLiteral(_)));
        }
        if out.contains(&PhpType::String) {
            out.retain(|t| {
                !matches!(
                    t,
                    PhpType::StringLiteral(_) | PhpType::NonEmptyString | PhpType::NonFalsyString
                )
            });
        } else if out.contains(&PhpType::NonEmptyString) {
            out.retain(|t| {
                !matches!(t, PhpType::NonFalsyString)
                    && !matches!(t,PhpType::StringLiteral(v) if !v.is_empty())
            });
        } else if out.contains(&PhpType::NonFalsyString) {
            out.retain(|t| !matches!(t,PhpType::StringLiteral(v) if !v.is_empty()&&v!="0"));
        }
        let intervals: Vec<_> = out
            .iter()
            .filter_map(|t| {
                if matches!(t, PhpType::IntRange { .. }) {
                    t.integer_bounds()
                } else {
                    None
                }
            })
            .collect();
        out.retain(|t|!matches!(t,PhpType::IntLiteral(v) if intervals.iter().any(|(min,max)|min.is_none_or(|min|*v>=min)&&max.is_none_or(|max|*v<=max))));
        if out.len() > 64
            && out.iter().any(|t| {
                matches!(
                    t,
                    PhpType::IntLiteral(_)
                        | PhpType::IntRange { .. }
                        | PhpType::FloatLiteral(_)
                        | PhpType::StringLiteral(_)
                )
            })
        {
            // Re-enter through a fixed iterator input type. Passing this map
            // directly recursively specializes union for ever-nested closures.
            let widened = out
                .into_iter()
                .map(|ty| match ty {
                    PhpType::IntLiteral(_) | PhpType::IntRange { .. } => PhpType::Int,
                    PhpType::StringLiteral(_) => PhpType::String,
                    PhpType::FloatLiteral(_) => PhpType::Float,
                    t => t,
                })
                .collect::<Vec<_>>();
            return Self::union(widened);
        }
        if out.contains(&PhpType::Bool) {
            out.retain(|t| !matches!(t, PhpType::True | PhpType::False));
        } else if out.contains(&PhpType::True) && out.contains(&PhpType::False) {
            out.retain(|t| !matches!(t, PhpType::True | PhpType::False));
            out.push(PhpType::Bool);
        }
        if out.iter().filter(|t| t.is_array_like()).count() > MAX_ARRAY_MEMBERS {
            // Loop fixed points write distinct cardinality / append facts on
            // every pass; nested arrays multiply them. Past the bound the
            // array members collapse into one widened collection so a union
            // stays finite instead of growing exponentially.
            let (arrays, mut rest): (Vec<_>, Vec<_>) =
                out.into_iter().partition(PhpType::is_array_like);
            if let Some(merged) = PhpType::Union(arrays).collection_view() {
                rest.push(merged.into_type());
            }
            out = rest;
        }
        match out.len() {
            0 => PhpType::Never,
            1 => out.pop().unwrap(),
            _ => PhpType::Union(out),
        }
    }

    /// An array type: a structural array, a shape or a collection with facts.
    fn is_array_like(&self) -> bool {
        matches!(
            self,
            PhpType::Collection(_) | PhpType::Shape(_) | PhpType::Array { .. }
        )
    }

    /// The members of a union (the type itself otherwise).
    pub fn members(&self) -> Vec<&PhpType> {
        match self {
            PhpType::Union(items) => items.iter().collect(),
            t => vec![t],
        }
    }

    pub fn is_mixed(&self) -> bool {
        matches!(self, PhpType::Mixed)
    }

    /// Known: anything but `mixed`.
    pub fn is_known(&self) -> bool {
        !self.is_mixed()
    }

    pub fn is_nullable(&self) -> bool {
        self.members()
            .iter()
            .any(|t| matches!(t, PhpType::Null | PhpType::Mixed))
    }

    /// This type without `null`.
    pub fn without_null(&self) -> PhpType {
        PhpType::union(
            self.members()
                .into_iter()
                .filter(|t| **t != PhpType::Null)
                .cloned(),
        )
    }

    /// This type without the members `drop` matches.
    pub fn without(&self, drop: impl Fn(&PhpType) -> bool) -> PhpType {
        if self.is_mixed() {
            return PhpType::Mixed;
        }
        PhpType::union(self.members().into_iter().filter(|t| !drop(t)).cloned())
    }

    /// Without `null` and `false` (a truthy check).
    pub fn truthy(&self) -> PhpType {
        self.refined_truthy()
    }

    /// The class names this type can stand for (for member lookup).
    pub fn class_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.collect_classes(&mut out);
        out
    }

    fn collect_classes<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            PhpType::Named { fqn, .. } | PhpType::EnumCase { fqn, .. } => {
                if !out.iter().any(|name| name.eq_ignore_ascii_case(fqn)) {
                    out.push(fqn);
                }
            }
            PhpType::CallableSignature(signature) if signature.is_closure => out.push("Closure"),
            PhpType::Union(items) | PhpType::Intersection(items) => {
                for t in items {
                    t.collect_classes(out);
                }
            }
            _ => {}
        }
    }

    /// Guaranteed structural property names. Union alternatives contribute only
    /// common fields; unknown alternatives suppress speculative completion.
    pub fn object_fields(&self) -> Vec<(String, PhpType, bool)> {
        match self {
            Self::ObjectShape(fields) => fields.clone(),
            Self::Union(items) => {
                let mut alternatives = items.iter().filter(|t| !matches!(t, Self::Null));
                let Some(first) = alternatives.next() else {
                    return Vec::new();
                };
                let mut fields = first.object_fields();
                for item in alternatives {
                    let other = item.object_fields();
                    fields.retain_mut(|(name, ty, optional)| {
                        if let Some((_, value, absent)) =
                            other.iter().find(|(key, _, _)| key == name)
                        {
                            *ty = Self::union([ty.clone(), value.clone()]);
                            *optional |= *absent;
                            true
                        } else {
                            false
                        }
                    });
                }
                fields
            }
            Self::Intersection(items) => {
                let mut fields: Vec<(String, PhpType, bool)> = Vec::new();
                for item in items {
                    for (name, ty, optional) in item.object_fields() {
                        if let Some((_, previous, absent)) =
                            fields.iter_mut().find(|(key, _, _)| key == &name)
                        {
                            if *previous != ty {
                                *previous = Self::Intersection(vec![previous.clone(), ty]);
                            }
                            *absent &= optional;
                        } else {
                            fields.push((name, ty, optional));
                        }
                    }
                }
                fields
            }
            _ => Vec::new(),
        }
    }

    /// The element type when iterating (`foreach`): `(key, value)`.
    pub fn iteration(&self) -> (PhpType, PhpType) {
        match self {
            PhpType::Collection(facts) => facts.iteration(),
            PhpType::Array { key, value } | PhpType::Iterable { key, value } => {
                ((**key).clone(), (**value).clone())
            }
            PhpType::Shape(fields) => (
                PhpType::union(fields.iter().map(|(key, _, _)| shape_key(key))),
                PhpType::union(fields.iter().map(|(_, t, _)| t.clone())),
            ),
            PhpType::Union(items) => {
                let (keys, values): (Vec<_>, Vec<_>) = items.iter().map(PhpType::iteration).unzip();
                (PhpType::union(keys), PhpType::union(values))
            }
            _ => (PhpType::Mixed, PhpType::Mixed),
        }
    }

    /// The type of `$value[...]`.
    pub fn element(&self, key: Option<&str>) -> PhpType {
        match self {
            PhpType::Collection(facts) => {
                if let (Some(key), PhpType::Shape(fields)) = (key, facts.array.as_ref()) {
                    if let Some((_, value, optional)) =
                        fields.iter().find(|(name, _, _)| name == key)
                    {
                        return if *optional {
                            PhpType::nullable(value.clone())
                        } else {
                            value.clone()
                        };
                    }
                }
                if facts.list == ArrayListness::List {
                    if let Some(index) = key.and_then(|key| key.parse::<u64>().ok()) {
                        if facts.max_len.is_some_and(|max| index >= max) {
                            return PhpType::Mixed;
                        }
                        let value = facts.iteration().1;
                        return if index < facts.min_len {
                            value
                        } else {
                            PhpType::nullable(value)
                        };
                    }
                }
                if let Some((_, value)) = &facts.tail {
                    return value.clone();
                }
                facts.array.element(key)
            }
            PhpType::Array { value, .. } => (**value).clone(),
            PhpType::Shape(fields) => match key {
                Some(k) => fields
                    .iter()
                    .find(|(name, _, _)| name == k)
                    .map_or(PhpType::Mixed, |(_, t, _)| t.clone()),
                None => PhpType::union(fields.iter().map(|(_, t, _)| t.clone())),
            },
            PhpType::String => PhpType::String,
            PhpType::Union(items) => PhpType::union(
                items
                    .iter()
                    .filter(|t| !matches!(t, PhpType::Null))
                    .map(|t| t.element(key)),
            ),
            _ => PhpType::Mixed,
        }
    }

    /// Replaces `static`/`self`/`$this` by `class` and template names by
    /// their bindings.
    pub fn substitute(&self, class: Option<&PhpType>, bindings: &[(String, PhpType)]) -> PhpType {
        self.substitute_inner(class, bindings, false)
    }

    /// Rename or bind templates without resolving the lexical/late-bound receiver.
    pub(super) fn substitute_templates(&self, bindings: &[(String, PhpType)]) -> PhpType {
        self.substitute_inner(None, bindings, true)
    }

    fn substitute_inner(
        &self,
        class: Option<&PhpType>,
        bindings: &[(String, PhpType)],
        preserve_receiver: bool,
    ) -> PhpType {
        let sub = |t: &PhpType| t.substitute_inner(class, bindings, preserve_receiver);
        match self {
            PhpType::Static | PhpType::SelfType if preserve_receiver => self.clone(),
            PhpType::Static | PhpType::SelfType => class.cloned().unwrap_or(PhpType::Object),
            PhpType::CallableSignature(signature) => {
                let outer: Vec<_> = bindings
                    .iter()
                    .filter(|(name, _)| !signature.templates.iter().any(|t| t.name == *name))
                    .cloned()
                    .collect();
                PhpType::CallableSignature(Box::new(
                    signature.map_types(|t| t.substitute_inner(class, &outer, preserve_receiver)),
                ))
            }
            PhpType::Dependent(operator) => {
                let operator = operator.map_types(sub);
                if let DependentType::Parameter(name) = &operator {
                    if let Some((_, value)) =
                        bindings.iter().find(|(key, _)| key == &format!("${name}"))
                    {
                        return value.clone();
                    }
                }
                operator
                    .reduce()
                    .unwrap_or_else(|| PhpType::dependent(operator))
            }
            PhpType::Template(name) => bindings
                .iter()
                .find(|(n, _)| n == name)
                .map_or_else(|| self.clone(), |(_, t)| t.clone()),
            PhpType::Collection(facts) => facts.map_types(sub).into_type(),
            PhpType::Array { key, value } => PhpType::array(sub(key), sub(value)),
            PhpType::Iterable { key, value } => PhpType::Iterable {
                key: Box::new(sub(key)),
                value: Box::new(sub(value)),
            },
            PhpType::ObjectShape(fields) => PhpType::ObjectShape(
                fields
                    .iter()
                    .map(|(k, t, o)| (k.clone(), sub(t), *o))
                    .collect(),
            ),
            PhpType::Shape(fields) => PhpType::Shape(
                fields
                    .iter()
                    .map(|(k, t, o)| (k.clone(), sub(t), *o))
                    .collect(),
            ),
            PhpType::Named { fqn, args } => PhpType::Named {
                fqn: fqn.clone(),
                args: args.iter().map(sub).collect(),
            },
            PhpType::ClassString(Some(t)) => PhpType::ClassString(Some(Box::new(sub(t)))),
            PhpType::Union(items) => PhpType::union(items.iter().map(sub)),
            PhpType::Intersection(items) => PhpType::Intersection(items.iter().map(sub).collect()),
            t => t.clone(),
        }
    }

    /// Template names that remain unbound become `mixed` (for display and
    /// member lookup of results).
    pub fn erase_templates(&self) -> PhpType {
        self.erase_templates_except(&[])
    }
    fn erase_templates_except(&self, bound: &[String]) -> PhpType {
        match self {
            PhpType::Collection(facts) => facts
                .map_types(|t| t.erase_templates_except(bound))
                .into_type(),
            PhpType::Template(name) if bound.contains(name) => self.clone(),
            PhpType::Dependent(operator) => {
                let mapped = operator.map_types(|t| t.erase_templates_except(bound));
                mapped.reduce().unwrap_or_else(|| {
                    if self.has_unbound_dependent() {
                        mapped.unresolved_base()
                    } else {
                        PhpType::dependent(mapped)
                    }
                })
            }
            PhpType::Template(_) => PhpType::Mixed,
            PhpType::CallableSignature(signature) => {
                let mut local = bound.to_vec();
                local.extend(signature.templates.iter().map(|t| t.name.clone()));
                PhpType::CallableSignature(Box::new(
                    signature.map_types(|t| t.erase_templates_except(&local)),
                ))
            }
            PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
                let fields = fields
                    .iter()
                    .map(|(k, t, o)| (k.clone(), t.erase_templates_except(bound), *o))
                    .collect();
                if matches!(self, PhpType::ObjectShape(_)) {
                    PhpType::ObjectShape(fields)
                } else {
                    PhpType::Shape(fields)
                }
            }
            PhpType::Array { key, value } => PhpType::array(
                key.erase_templates_except(bound),
                value.erase_templates_except(bound),
            ),
            PhpType::Iterable { key, value } => PhpType::Iterable {
                key: Box::new(key.erase_templates_except(bound)),
                value: Box::new(value.erase_templates_except(bound)),
            },
            PhpType::Named { fqn, args } => PhpType::Named {
                fqn: fqn.clone(),
                args: args
                    .iter()
                    .map(|t| t.erase_templates_except(bound))
                    .collect(),
            },
            PhpType::Union(items) => {
                PhpType::union(items.iter().map(|t| t.erase_templates_except(bound)))
            }
            PhpType::Intersection(items) => PhpType::Intersection(
                items
                    .iter()
                    .map(|t| t.erase_templates_except(bound))
                    .collect(),
            ),
            PhpType::ClassString(Some(inner)) => {
                PhpType::ClassString(Some(Box::new(inner.erase_templates_except(bound))))
            }
            t => t.clone(),
        }
    }
}

/// Variance of a declared template or a generic type argument. An invariant
/// argument cannot contain a covariant or contravariant template.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TemplateVariance {
    Invariant,
    Covariant,
    Contravariant,
}

impl TemplateVariance {
    fn compose(self, nested: Self) -> Self {
        match (self, nested) {
            (Self::Invariant, _) | (_, Self::Invariant) => Self::Invariant,
            (Self::Covariant, other) => other,
            (Self::Contravariant, Self::Contravariant) => Self::Covariant,
            (Self::Contravariant, Self::Covariant) => Self::Contravariant,
        }
    }
}

/// The containing declaration determines how a type may use its templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateTypePosition {
    Parameter,
    Return,
    ReadOnlyProperty,
    WriteOnlyProperty,
    Property,
    Extends,
    Implements,
    Uses,
    Bound,
}

impl TemplateTypePosition {
    fn variance(self) -> TemplateVariance {
        match self {
            Self::Parameter | Self::WriteOnlyProperty => TemplateVariance::Contravariant,
            Self::Return | Self::ReadOnlyProperty | Self::Extends | Self::Implements => {
                TemplateVariance::Covariant
            }
            Self::Property | Self::Uses | Self::Bound => TemplateVariance::Invariant,
        }
    }
}

/// A route through a `PhpType` to a template occurrence, usable by a
/// diagnostic emitter to identify which nested argument caused the conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateTypePath {
    NamedArgument { fqn: String, index: usize },
    ArrayKey,
    ArrayValue,
    IterableKey,
    IterableValue,
    ShapeField(String),
    ClassString,
    CallableParameter(usize),
    CallableReturn,
    UnionMember(usize),
    IntersectionMember(usize),
}

/// A variance error with enough context to attach a diagnostic to the
/// containing PHPDoc/native type and explain the offending occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateVarianceViolation {
    pub template: String,
    pub declared: TemplateVariance,
    pub actual: TemplateVariance,
    pub position: TemplateTypePosition,
    pub path: Vec<TemplateTypePath>,
}

/// Find invalid uses of templates within a class, interface, or method type.
/// `templates` contains the declarations in scope (method templates can
/// shadow class templates). `argument_variance` supplies the declared variance
/// of each nested generic argument, or `None` for unknown/invariant classes.
/// Variance is composed through nested types, so a contravariant template in
/// the parameter of a contravariant generic is correctly covariant overall.
/// The caller attaches the returned results to its own source ranges.
pub fn check_template_variance(
    ty: &PhpType,
    position: TemplateTypePosition,
    templates: &[(String, TemplateVariance)],
    argument_variance: &impl Fn(&str, usize) -> Option<TemplateVariance>,
) -> Vec<TemplateVarianceViolation> {
    fn visit(
        ty: &PhpType,
        position: TemplateTypePosition,
        polarity: TemplateVariance,
        templates: &[(String, TemplateVariance)],
        argument_variance: &impl Fn(&str, usize) -> Option<TemplateVariance>,
        path: &mut Vec<TemplateTypePath>,
        out: &mut Vec<TemplateVarianceViolation>,
    ) {
        if let PhpType::Template(name) = ty {
            // A method declaration shadows a class declaration of the same name.
            if let Some((_, declared)) = templates.iter().rev().find(|(n, _)| n == name) {
                if *declared != TemplateVariance::Invariant && *declared != polarity {
                    out.push(TemplateVarianceViolation {
                        template: name.clone(),
                        declared: *declared,
                        actual: polarity,
                        position,
                        path: path.clone(),
                    });
                }
            }
            return;
        }
        // Cardinality/list facts wrap the same structural array; the wrapper
        // contributes neither a type-path segment nor a variance change.
        if let PhpType::Collection(facts) = ty {
            visit(
                &facts.array,
                position,
                polarity,
                templates,
                argument_variance,
                path,
                out,
            );
        }
        let mut descend = |child: &PhpType, variance, segment| {
            path.push(segment);
            visit(
                child,
                position,
                polarity.compose(variance),
                templates,
                argument_variance,
                path,
                out,
            );
            path.pop();
        };
        match ty {
            PhpType::CallableSignature(signature) => {
                for (index, parameter) in signature.params.iter().enumerate() {
                    descend(
                        &parameter.ty,
                        if parameter.by_ref {
                            TemplateVariance::Invariant
                        } else {
                            TemplateVariance::Contravariant
                        },
                        TemplateTypePath::CallableParameter(index),
                    );
                }
                descend(
                    &signature.return_type,
                    TemplateVariance::Covariant,
                    TemplateTypePath::CallableReturn,
                );
            }
            PhpType::Named { fqn, args } => {
                for (index, arg) in args.iter().enumerate() {
                    descend(
                        arg,
                        argument_variance(fqn, index).unwrap_or(TemplateVariance::Invariant),
                        TemplateTypePath::NamedArgument {
                            fqn: fqn.clone(),
                            index,
                        },
                    );
                }
            }
            PhpType::Array { key, value } => {
                descend(key, TemplateVariance::Covariant, TemplateTypePath::ArrayKey);
                descend(
                    value,
                    TemplateVariance::Covariant,
                    TemplateTypePath::ArrayValue,
                );
            }
            PhpType::Iterable { key, value } => {
                descend(
                    key,
                    TemplateVariance::Covariant,
                    TemplateTypePath::IterableKey,
                );
                descend(
                    value,
                    TemplateVariance::Covariant,
                    TemplateTypePath::IterableValue,
                );
            }
            PhpType::Collection(facts) => {
                if let Some((k, v)) = &facts.tail {
                    descend(k, TemplateVariance::Covariant, TemplateTypePath::ArrayKey);
                    descend(v, TemplateVariance::Covariant, TemplateTypePath::ArrayValue);
                }
            }
            PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
                for (name, ty, _) in fields {
                    descend(
                        ty,
                        TemplateVariance::Covariant,
                        TemplateTypePath::ShapeField(name.clone()),
                    );
                }
            }
            PhpType::ClassString(Some(inner)) => {
                descend(
                    inner,
                    TemplateVariance::Covariant,
                    TemplateTypePath::ClassString,
                );
            }
            PhpType::Union(items) => {
                for (index, inner) in items.iter().enumerate() {
                    descend(
                        inner,
                        TemplateVariance::Covariant,
                        TemplateTypePath::UnionMember(index),
                    );
                }
            }
            PhpType::Intersection(items) => {
                for (index, inner) in items.iter().enumerate() {
                    descend(
                        inner,
                        TemplateVariance::Covariant,
                        TemplateTypePath::IntersectionMember(index),
                    );
                }
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    visit(
        ty,
        position,
        position.variance(),
        templates,
        argument_variance,
        &mut Vec::new(),
        &mut out,
    );
    out
}

fn push_unique(out: &mut Vec<PhpType>, t: PhpType) {
    if !out.contains(&t) {
        out.push(t);
    }
}

impl fmt::Display for PhpType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, items: &[PhpType], sep: &str| -> fmt::Result {
            for (i, t) in items.iter().enumerate() {
                if i > 0 {
                    f.write_str(sep)?;
                }
                if matches!(t, PhpType::CallableSignature(_)) && matches!(sep, "|" | "&") {
                    write!(f, "({t})")?;
                } else {
                    write!(f, "{t}")?;
                }
            }
            Ok(())
        };
        match self {
            PhpType::AnonymousClass(_) => f.write_str("object"),
            PhpType::Collection(facts) => {
                if let PhpType::Shape(fields) = facts.array.as_ref() {
                    let required =
                        fields.iter().filter(|(_, _, optional)| !*optional).count() as u64;
                    let prefix = if facts.min_len > required {
                        "non-empty-"
                    } else {
                        ""
                    };
                    let shape = facts.array.to_string();
                    let mut body = shape
                        .strip_prefix("array{")
                        .and_then(|body| body.strip_suffix('}'))
                        .unwrap_or(&shape)
                        .to_string();
                    if let Some((key, value)) = &facts.tail {
                        if !body.is_empty() {
                            body.push_str(", ");
                        }
                        body.push_str(&format!("...<{key}, {value}>"));
                    }
                    write!(
                        f,
                        "{prefix}{}{{{body}}}",
                        if facts.list == ArrayListness::List {
                            "list"
                        } else {
                            "array"
                        }
                    )
                } else if facts.list == ArrayListness::List {
                    write!(
                        f,
                        "{}list<{}>",
                        if facts.min_len > 0 { "non-empty-" } else { "" },
                        facts.iteration().1
                    )
                } else if facts.min_len > 0 {
                    let (key, value) = facts.iteration();
                    write!(f, "non-empty-array<{key}, {value}>")
                } else {
                    facts.array.fmt(f)
                }
            }
            PhpType::EnumCase { fqn, case } => write!(f, "\\{fqn}::{case}"),
            PhpType::Mixed => f.write_str("mixed"),
            PhpType::Never => f.write_str("never"),
            PhpType::Void => f.write_str("void"),
            PhpType::Null => f.write_str("null"),
            PhpType::Bool => f.write_str("bool"),
            PhpType::True => f.write_str("true"),
            PhpType::False => f.write_str("false"),
            PhpType::Int => f.write_str("int"),
            PhpType::IntLiteral(value) => write!(f, "{value}"),
            PhpType::IntRange { min, max } => write!(
                f,
                "int<{}, {}>",
                min.map_or_else(|| "min".into(), |v| v.to_string()),
                max.map_or_else(|| "max".into(), |v| v.to_string())
            ),
            PhpType::Float => f.write_str("float"),
            PhpType::FloatLiteral(value) => write!(f, "{value}"),
            PhpType::String => f.write_str("string"),
            PhpType::StringLiteral(value) => f.write_str(&scalar::display_string(value)),
            PhpType::NonEmptyString => f.write_str("non-empty-string"),
            PhpType::NonFalsyString => f.write_str("non-falsy-string"),
            PhpType::Array { key, value } => {
                if key.is_mixed() && value.is_mixed() {
                    f.write_str("array")
                } else if key.is_mixed() {
                    write!(f, "array<{value}>")
                } else {
                    write!(f, "array<{key}, {value}>")
                }
            }
            PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
                f.write_str(if matches!(self, PhpType::ObjectShape(_)) {
                    "object{"
                } else {
                    "array{"
                })?;
                for (i, (k, t, optional)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    let numeric = k
                        .parse::<i64>()
                        .is_ok_and(|number| number.to_string() == *k);
                    let identifier = k
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphabetic() || c == '_' || !c.is_ascii())
                        && k.chars()
                            .all(|c| c.is_alphanumeric() || c == '_' || !c.is_ascii());
                    let key = if numeric || identifier {
                        k.clone()
                    } else {
                        scalar::display_string(k)
                    };
                    write!(f, "{key}{}: {t}", if *optional { "?" } else { "" })?;
                }
                f.write_str("}")
            }
            PhpType::Iterable { key, value } => {
                if key.is_mixed() && value.is_mixed() {
                    f.write_str("iterable")
                } else {
                    write!(f, "iterable<{key}, {value}>")
                }
            }
            PhpType::Callable => f.write_str("callable"),
            PhpType::CallableSignature(signature) => {
                f.write_str(if signature.is_closure {
                    "\\Closure("
                } else {
                    "callable("
                })?;
                for (index, parameter) in signature.params.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(
                        f,
                        "{}{}{}",
                        parameter.ty,
                        if parameter.by_ref { " &" } else { "" },
                        if parameter.variadic { " ..." } else { "" }
                    )?;
                    if let Some(name) = &parameter.name {
                        write!(f, " ${name}")?;
                    }
                    if parameter.optional && !parameter.variadic {
                        f.write_str("=")?;
                    }
                }
                write!(f, "): {}", signature.return_type)
            }
            PhpType::Object => f.write_str("object"),
            PhpType::Resource => f.write_str("resource"),
            PhpType::Named { fqn, args } => {
                write!(f, "\\{fqn}")?;
                if !args.is_empty() {
                    f.write_str("<")?;
                    list(f, args, ", ")?;
                    f.write_str(">")?;
                }
                Ok(())
            }
            PhpType::Static => f.write_str("static"),
            PhpType::SelfType => f.write_str("self"),
            PhpType::Parent => f.write_str("parent"),
            PhpType::ClassString(None) => f.write_str("class-string"),
            PhpType::ClassString(Some(t)) => write!(f, "class-string<{t}>"),
            PhpType::Template(name) => f.write_str(name),
            PhpType::Dependent(operator) => match operator.as_ref() {
                DependentType::Opaque { spelling, .. } => f.write_str(spelling),
                DependentType::KeyOf(operand) => write!(f, "key-of<{operand}>"),
                DependentType::ValueOf(operand) => write!(f, "value-of<{operand}>"),
                DependentType::Offset { container, key } => write!(f, "({container})[{key}]"),
                DependentType::Conditional {
                    subject,
                    target,
                    then_type,
                    else_type,
                    negated,
                } => write!(
                    f,
                    "({subject} is {}{target} ? {then_type} : {else_type})",
                    if *negated { "not " } else { "" }
                ),
                DependentType::Parameter(name) => write!(f, "${name}"),
                DependentType::ClassConstant { class, member } => write!(f, "{class}::{member}"),
                DependentType::Instance { receiver, args } => {
                    write!(f, "{receiver}<")?;
                    list(f, args, ", ")?;
                    f.write_str(">")
                }
            },
            PhpType::Union(items) => list(f, items, "|"),
            PhpType::Intersection(items) => list(f, items, "&"),
        }
    }
}

/// Resolves class names written in types (declared or PHPDoc) and knows
/// which names are templates.
pub trait TypeNames {
    /// The fully qualified class name for `name` as written.
    fn resolve_class(&self, name: &str) -> String;
    /// Whether `name` is a template parameter in scope.
    fn is_template(&self, _name: &str) -> bool {
        false
    }
}

/// The type for a type keyword or class name as written (`int`, `?` not
/// included), case-insensitive for keywords.
pub fn keyword_type(name: &str) -> Option<PhpType> {
    Some(match name.to_ascii_lowercase().as_str() {
        "mixed" => PhpType::Mixed,
        "never" | "never-return" | "never-returns" | "no-return" | "noreturn" => PhpType::Never,
        "void" => PhpType::Void,
        "null" => PhpType::Null,
        "bool" | "boolean" => PhpType::Bool,
        "true" => PhpType::True,
        "false" => PhpType::False,
        "int" | "integer" | "int-mask" | "int-mask-of" => PhpType::Int,
        "positive-int" => PhpType::integer_range(Some(1), None),
        "negative-int" => PhpType::integer_range(None, Some(-1)),
        "non-positive-int" => PhpType::integer_range(None, Some(0)),
        "non-negative-int" => PhpType::integer_range(Some(0), None),
        "non-zero-int" => PhpType::union([
            PhpType::integer_range(None, Some(-1)),
            PhpType::integer_range(Some(1), None),
        ]),
        "non-empty-string" | "non-empty-lowercase-string" | "non-empty-literal-string" => {
            PhpType::NonEmptyString
        }
        "non-falsy-string" | "truthy-string" => PhpType::NonFalsyString,
        "float" | "double" => PhpType::Float,
        "string" | "numeric-string" | "literal-string" | "lowercase-string"
        | "uppercase-string" | "callable-string" | "trait-string" | "interface-string"
        | "enum-string" => PhpType::String,
        "scalar" => PhpType::union([PhpType::Int, PhpType::Float, PhpType::String, PhpType::Bool]),
        "numeric" | "number" => PhpType::union([PhpType::Int, PhpType::Float]),
        "array-key" => PhpType::union([PhpType::Int, PhpType::String]),
        "array" | "associative-array" => PhpType::mixed_array(),
        "non-empty-array" => PhpType::nonempty_array(PhpType::Mixed, PhpType::Mixed),
        "list" => PhpType::list(PhpType::Mixed, false),
        "non-empty-list" => PhpType::list(PhpType::Mixed, true),
        "iterable" => PhpType::Iterable {
            key: Box::new(PhpType::Mixed),
            value: Box::new(PhpType::Mixed),
        },
        "callable" | "pure-callable" | "callable-array" | "callable-object" => PhpType::Callable,
        "object" => PhpType::Object,
        "resource" | "closed-resource" | "open-resource" => PhpType::Resource,
        "static" | "$this" => PhpType::Static,
        "self" => PhpType::SelfType,
        "parent" => PhpType::Parent,
        "class-string" => PhpType::ClassString(None),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// PHPDoc type parser

#[derive(Clone, Debug, PartialEq)]
enum Tok<'a> {
    Name(&'a str),
    Punct(char),
    Arrow,
    Ellipsis,
    Str(&'a str),
    Num(&'a str),
    Var(&'a str),
}

fn lex(text: &str) -> Vec<Tok<'_>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'.' && b[i..].starts_with(b"...") {
            out.push(Tok::Ellipsis);
            i += 3;
        } else if c == b'-' && b.get(i + 1) == Some(&b'>') {
            out.push(Tok::Arrow);
            i += 2;
        } else if c == b'\'' || c == b'"' {
            let start = i;
            let q = c;
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.push(Tok::Str(&text[start..i]));
        } else if c.is_ascii_digit()
            || c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            || matches!(c, b'+' | b'-')
                && (b.get(i + 1).is_some_and(u8::is_ascii_digit)
                    || b.get(i + 1) == Some(&b'.') && b.get(i + 2).is_some_and(u8::is_ascii_digit))
        {
            i += 1;
            let start = i - 1;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'.'
                    || b[i] == b'_'
                    || matches!(b[i], b'+' | b'-')
                        && matches!(b.get(i.wrapping_sub(1)), Some(b'e' | b'E')))
            {
                i += 1;
            }
            out.push(Tok::Num(&text[start..i]));
        } else if c == b'$' {
            let start = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) {
                i += 1;
            }
            out.push(Tok::Var(&text[start..i]));
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' || c >= 0x80 {
            let start = i;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'_'
                    || b[i] == b'\\'
                    || b[i] >= 0x80
                    || (b[i] == b'-' && b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic())))
            {
                i += 1;
            }
            out.push(Tok::Name(&text[start..i]));
        } else {
            // Advance by one character (UTF-8 safe).
            let ch = text[i..].chars().next().unwrap();
            out.push(Tok::Punct(ch));
            i += ch.len_utf8();
        }
    }
    out
}

/// Parses the type at the start of a PHPDoc tag body. Returns the type and
/// how many bytes of `text` it used (the rest is the variable name and the
/// description).
pub fn parse_doc_type(text: &str, names: &dyn TypeNames) -> Option<(PhpType, usize)> {
    let end = doc_type_end(text)?;
    let tokens = lex(&text[..end]);
    let mut p = DocParser {
        tokens: &tokens,
        pos: 0,
        names,
        depth: 0,
    };
    let t = p.union()?;
    Some((t, end))
}

/// Parses a whole PHPDoc type string.
pub fn parse_doc_type_str(text: &str, names: &dyn TypeNames) -> Option<PhpType> {
    let tokens = lex(text);
    let mut p = DocParser {
        tokens: &tokens,
        pos: 0,
        names,
        depth: 0,
    };
    p.union()
}

/// The length of the type expression at the start of a tag body: up to the
/// first whitespace outside brackets (types such as `array<int, string>` or
/// `array{a: int}` contain spaces).
fn doc_type_end(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    let mut quote = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' | b'"' => quote = Some(c),
            b'<' | b'(' | b'{' | b'[' => depth += 1,
            b'>' if i > 0 && b[i - 1] == b'-' => {}
            b'>' | b')' | b'}' | b']' => depth -= 1,
            c if c.is_ascii_whitespace() && depth <= 0 => {
                // `int | string`, `callable(int): string`: keep going over
                // operators and a return type.
                let rest = text[i..].trim_start();
                if rest.starts_with('|') || rest.starts_with('&') {
                    i += text[i..].len() - rest.len() + 1;
                    let after = text[i..].trim_start();
                    i += text[i..].len() - after.len();
                    continue;
                }
                if i > 0
                    && (b[i - 1] == b'|'
                        || b[i - 1] == b'&'
                        || b[i - 1] == b':'
                        || b[i - 1] == b',')
                {
                    i += 1;
                    continue;
                }
                break;
            }
            _ => {}
        }
        i += 1;
    }
    (i > 0).then_some(i)
}

struct DocParser<'t, 'a> {
    tokens: &'t [Tok<'a>],
    pos: usize,
    names: &'t dyn TypeNames,
    depth: u32,
}

impl<'a> DocParser<'_, 'a> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.tokens.get(self.pos).cloned()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(Tok::Punct(c)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn union(&mut self) -> Option<PhpType> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let mut items = vec![self.intersection()?];
        while self.eat('|') {
            items.push(self.intersection()?);
        }
        let subject = PhpType::union(items);
        let result = if self.peek() == Some(Tok::Name("is")) {
            self.pos += 1;
            let negated = if self.peek() == Some(Tok::Name("not")) {
                self.pos += 1;
                true
            } else {
                false
            };
            let target_start = self.pos;
            let mut target = self.union()?;
            let opaque = self.tokens[target_start..self.pos]
                .iter()
                .any(|token| match token {
                    Tok::Name(name) => matches!(
                        name.to_ascii_lowercase().as_str(),
                        "numeric-string"
                            | "literal-string"
                            | "lowercase-string"
                            | "uppercase-string"
                            | "non-empty-lowercase-string"
                            | "non-empty-literal-string"
                            | "int-mask"
                            | "int-mask-of"
                            | "properties-of"
                            | "pure-callable"
                            | "pure-closure"
                            | "callable-string"
                            | "trait-string"
                            | "interface-string"
                            | "enum-string"
                    ),
                    Tok::Num(value) => {
                        parse_integer(value).is_none() && parse_float(value).is_none()
                    }
                    _ => false,
                });
            if opaque {
                let spelling = self.tokens[target_start..self.pos]
                    .iter()
                    .map(|token| match token {
                        Tok::Name(value) | Tok::Var(value) | Tok::Num(value) | Tok::Str(value) => {
                            value.to_string()
                        }
                        Tok::Punct(c) => c.to_string(),
                        Tok::Arrow => "->".into(),
                        Tok::Ellipsis => "...".into(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                target = PhpType::dependent(DependentType::Opaque {
                    spelling,
                    base: target,
                });
            }
            if !self.eat('?') {
                return None;
            }
            let then_type = self.union()?;
            if !self.eat(':') {
                return None;
            }
            let else_type = self.union()?;
            PhpType::dependent(DependentType::Conditional {
                subject,
                target,
                then_type,
                else_type,
                negated,
            })
        } else {
            subject
        };
        self.depth -= 1;
        Some(result)
    }

    fn intersection(&mut self) -> Option<PhpType> {
        let first = self.postfix()?;
        if self.peek() != Some(Tok::Punct('&'))
            || matches!(
                self.tokens.get(self.pos + 1),
                Some(Tok::Var(_) | Tok::Ellipsis | Tok::Punct(',' | ')' | '='))
            )
        {
            return Some(first);
        }
        let mut items = vec![first];
        while self.peek() == Some(Tok::Punct('&'))
            && !matches!(
                self.tokens.get(self.pos + 1),
                Some(Tok::Var(_) | Tok::Ellipsis | Tok::Punct(',' | ')' | '='))
            )
        {
            self.pos += 1;
            items.push(self.postfix()?);
        }
        Some(PhpType::Intersection(items))
    }

    fn postfix(&mut self) -> Option<PhpType> {
        let mut ty = self.atom()?;
        let mut offsets = 0;
        while self.eat('[') {
            offsets += 1;
            if offsets > 64 {
                return None;
            }
            if self.eat(']') {
                ty = PhpType::array(PhpType::Mixed, ty)
            } else {
                let key = self.union()?;
                if !self.eat(']') {
                    return None;
                }
                ty = PhpType::dependent(DependentType::Offset { container: ty, key });
            }
        }
        Some(ty)
    }

    fn args(&mut self) -> Option<Vec<PhpType>> {
        let mut args = Vec::new();
        if !self.eat('<') {
            return Some(args);
        }
        loop {
            // `covariant T` / `contravariant T` in generic arguments.
            if let Some(Tok::Name(n)) = self.peek() {
                if (n == "covariant" || n == "contravariant")
                    && matches!(self.tokens.get(self.pos + 1), Some(Tok::Name(_)))
                {
                    self.pos += 1;
                }
            }
            if self.eat('*') {
                args.push(PhpType::Mixed);
            } else {
                args.push(self.union()?);
            }
            if self.eat('>') {
                return Some(args);
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    fn atom(&mut self) -> Option<PhpType> {
        let tok = self.peek()?;
        self.pos += 1;
        match tok {
            Tok::Punct('?') => Some(PhpType::nullable(self.atom()?)),
            Tok::Punct('(') => {
                let t = self.union()?;
                if !self.eat(')') {
                    return None;
                }
                Some(t)
            }
            Tok::Str(value) => {
                Some(decode_string(value).map_or(PhpType::String, PhpType::string_literal))
            }
            Tok::Num(value) => Some(parse_integer(value).map_or_else(
                || {
                    if value.contains('.') || value.contains('e') || value.contains('E') {
                        parse_float(value).map_or(PhpType::Float, |value| {
                            float_doc_constraint(&PhpType::FloatLiteral(value))
                        })
                    } else {
                        PhpType::Int
                    }
                },
                PhpType::IntLiteral,
            )),
            Tok::Var("$this") => Some(PhpType::Static),
            Tok::Var(name) => Some(PhpType::dependent(DependentType::Parameter(
                name.trim_start_matches('$').into(),
            ))),
            Tok::Name(name) => self.named(name),
            _ => None,
        }
    }

    fn named(&mut self, name: &'a str) -> Option<PhpType> {
        let lower = name.to_ascii_lowercase();
        if self.peek() == Some(Tok::Punct(':'))
            && self.tokens.get(self.pos + 1) == Some(&Tok::Punct(':'))
        {
            self.pos += 2;
            let mut member = String::new();
            if let Some(Tok::Name(part)) = self.peek() {
                member.push_str(part);
                self.pos += 1;
            }
            if self.eat('*') {
                member.push('*');
            }
            if member.is_empty() {
                return None;
            }
            let class = if self.names.is_template(name) {
                PhpType::Template(name.into())
            } else {
                match lower.as_str() {
                    "self" => PhpType::SelfType,
                    "parent" => PhpType::Parent,
                    "static" => PhpType::Static,
                    _ => PhpType::named(self.names.resolve_class(name)),
                }
            };
            return Some(PhpType::dependent(DependentType::ClassConstant {
                class,
                member,
            }));
        }
        match lower.as_str() {
            "array" | "non-empty-array" | "list" | "non-empty-list" | "iterable" => {
                let is_list = lower.ends_with("list");
                if self.peek() == Some(Tok::Punct('{')) {
                    let mut shape = self.shape()?;
                    if is_list {
                        let mut facts = shape.collection_view()?;
                        facts.list = ArrayListness::List;
                        shape = facts.into_type();
                    }
                    return Some(if lower.starts_with("non-empty") {
                        shape.restrict_count(1, None)
                    } else {
                        shape
                    });
                }
                let args = self.args()?;
                let (key, value) = match (is_list, args.len()) {
                    (_, 0) => (
                        if is_list {
                            PhpType::Int
                        } else {
                            PhpType::Mixed
                        },
                        PhpType::Mixed,
                    ),
                    (true, _) | (false, 1) => (
                        if is_list {
                            PhpType::Int
                        } else {
                            PhpType::Mixed
                        },
                        args[0].clone(),
                    ),
                    (false, _) => (args[0].clone(), args[1].clone()),
                };
                return Some(if is_list {
                    PhpType::list(value, lower.starts_with("non-empty"))
                } else if lower == "non-empty-array" {
                    PhpType::nonempty_array(key, value)
                } else if lower == "iterable" {
                    PhpType::Iterable {
                        key: Box::new(key),
                        value: Box::new(value),
                    }
                } else {
                    PhpType::array(key, value)
                });
            }
            "object" if self.peek() == Some(Tok::Punct('{')) => {
                let PhpType::Shape(fields) = self.shape()? else {
                    return None;
                };
                return Some(PhpType::ObjectShape(fields));
            }
            "class-string" | "interface-string" | "enum-string" | "trait-string" => {
                let args = self.args()?;
                return Some(PhpType::ClassString(args.into_iter().next().map(Box::new)));
            }
            "callable" | "closure" | "\\closure" | "pure-callable" | "pure-closure"
                if self.peek() == Some(Tok::Punct('(')) =>
            {
                return self.callable(lower.contains("closure"));
            }
            "int" if self.peek() == Some(Tok::Punct('<')) => {
                self.eat('<');
                let min = match self.peek()? {
                    Tok::Name("min") => None,
                    Tok::Num(value) => Some(parse_integer(value)?),
                    _ => return None,
                };
                self.pos += 1;
                if !self.eat(',') {
                    return None;
                }
                let max = match self.peek()? {
                    Tok::Name("max") => None,
                    Tok::Num(value) => Some(parse_integer(value)?),
                    _ => return None,
                };
                self.pos += 1;
                if !self.eat('>') || min.zip(max).is_some_and(|(a, b)| a > b) {
                    return None;
                }
                return Some(PhpType::integer_range(min, max));
            }
            "key-of" | "value-of" => {
                let mut arguments = self.args()?;
                if arguments.len() != 1 {
                    return None;
                }
                let operand = arguments.remove(0);
                return Some(PhpType::dependent(if lower == "key-of" {
                    DependentType::KeyOf(operand)
                } else {
                    DependentType::ValueOf(operand)
                }));
            }
            "int-mask-of" | "int-mask" | "properties-of" => {
                self.args_lenient();
                return Some(if lower == "key-of" {
                    PhpType::union([PhpType::Int, PhpType::String])
                } else if lower.starts_with("int-mask") {
                    PhpType::Int
                } else {
                    PhpType::Mixed
                });
            }
            _ => {}
        }
        if let Some(t) = keyword_type(name) {
            if self.peek() == Some(Tok::Punct('<')) {
                // `static<K, V>` / `self<K, V>` bind the receiver's own
                // generic arguments; other keywords ignore their arguments.
                if matches!(t, PhpType::Static | PhpType::SelfType) {
                    let args = self.args()?;
                    return Some(PhpType::dependent(DependentType::Instance {
                        receiver: t,
                        args,
                    }));
                }
                self.args_lenient();
            }
            return Some(t);
        }
        if self.names.is_template(name) {
            return Some(PhpType::Template(name.to_string()));
        }
        let fqn = self.names.resolve_class(name);
        let args = self.args()?;
        let args = if fqn.eq_ignore_ascii_case("Closure") && self.peek() == Some(Tok::Punct('(')) {
            return self.callable(true);
        } else {
            args
        };
        Some(PhpType::Named { fqn, args })
    }

    /// `<…>` whose content is not a type list (`int<0, max>`).
    fn args_lenient(&mut self) {
        if !self.eat('<') {
            return;
        }
        let mut depth = 1;
        while let Some(t) = self.peek() {
            self.pos += 1;
            match t {
                Tok::Punct('<') => depth += 1,
                Tok::Punct('>') => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn callable(&mut self, is_closure: bool) -> Option<PhpType> {
        if !self.eat('(') {
            return None;
        }
        let mut params = Vec::new();
        if !self.eat(')') {
            loop {
                if params.len() >= 256 {
                    return None;
                }
                let leading_variadic = if self.peek() == Some(Tok::Ellipsis) {
                    self.pos += 1;
                    true
                } else {
                    false
                };
                let leading_ref = self.eat('&');
                let ty = if matches!(self.peek(), Some(Tok::Var(_))) {
                    PhpType::Mixed
                } else {
                    self.union()?
                };
                let by_ref = leading_ref || self.eat('&');
                let variadic = leading_variadic
                    || if self.peek() == Some(Tok::Ellipsis) {
                        self.pos += 1;
                        true
                    } else {
                        false
                    };
                let name = if let Some(Tok::Var(name)) = self.peek() {
                    self.pos += 1;
                    Some(name.trim_start_matches('$').to_string())
                } else {
                    None
                };
                let optional = self.eat('=') || variadic;
                params.push(CallableParameter {
                    name,
                    ty,
                    optional,
                    variadic,
                    by_ref,
                });
                if self.eat(')') {
                    break;
                }
                if !self.eat(',') {
                    return None;
                }
                if params.last().is_some_and(|p| p.variadic) {
                    return None;
                }
            }
        }
        let return_type = if self.eat(':') {
            self.union()?
        } else {
            PhpType::Mixed
        };
        Some(PhpType::CallableSignature(Box::new(CallableSignature {
            params,
            return_type: Box::new(return_type),
            is_closure,
            by_ref: false,
            templates: Vec::new(),
            defaults: Vec::new(),
            native_params: Vec::new(),
        })))
    }

    /// `{key: T, key?: U, 0: V, ...}`.
    fn shape(&mut self) -> Option<PhpType> {
        self.eat('{');
        let mut fields = Vec::new();
        let mut index = Some(0i64);
        let mut tail = None;
        loop {
            if self.eat('}') {
                break;
            }
            if self.peek() == Some(Tok::Ellipsis) {
                self.pos += 1;
                let args = self.args()?;
                tail = Some(match args.as_slice() {
                    [] => (PhpType::Mixed, PhpType::Mixed),
                    [value] => (PhpType::Mixed, value.clone()),
                    [key, value] => (key.clone(), value.clone()),
                    _ => return None,
                });
                self.eat(',');
                continue;
            }
            // `key:` / `key?:` or a positional value.
            let save = self.pos;
            let key = match self.peek() {
                Some(Tok::Name(n)) => Some(n.to_string()),
                Some(Tok::Num(n)) => Some(n.to_string()),
                Some(Tok::Str(value)) => decode_string(value),
                _ => None,
            };
            let mut keyed = false;
            let mut optional = false;
            if key.is_some() {
                self.pos += 1;
                optional = self.eat('?');
                if self.eat(':') {
                    keyed = true;
                } else {
                    self.pos = save;
                }
            }
            let t = self.union()?;
            let name = if keyed { key? } else { index?.to_string() };
            // Only canonical integer keys advance the next positional key.
            // Named fields and lower explicit indices do not consume slots.
            if let Some(numeric) = name
                .parse::<i64>()
                .ok()
                .filter(|value| value.to_string() == name)
            {
                if index.is_some_and(|next| numeric >= next) {
                    index = numeric.checked_add(1);
                }
            }
            fields.push((name, t, optional));
            if self.eat('}') {
                break;
            }
            if !self.eat(',') {
                return None;
            }
        }
        if let Some((key, value)) = tail {
            let shape = PhpType::Shape(fields);
            let mut facts = shape.collection_view()?;
            facts.tail = Some((key, value));
            facts.max_len = None;
            facts.list = ArrayListness::Unknown;
            Some(facts.into_type())
        } else {
            Some(PhpType::Shape(fields))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop fixed point writes a distinct cardinality fact per pass; a
    /// union of many such collections collapses into one widened member
    /// instead of growing without bound (nested arrays multiplied it).
    #[test]
    fn unions_bound_distinct_array_facts() {
        let lists = (0..40u64).map(|n| {
            PhpType::list(PhpType::Int, false)
                .collection_view()
                .map(|mut facts| {
                    facts.min_len = n;
                    facts.into_type()
                })
                .unwrap()
        });
        let union = PhpType::union(lists.chain([PhpType::Null]));
        assert_eq!(union.members().len(), 2, "{union}");
        let facts = union.without_null().collection_view().unwrap();
        assert_eq!(facts.min_len, 0);
        assert_eq!(facts.iteration().1, PhpType::Int);
        let nested =
            PhpType::union((0..40u64).map(|n| {
                PhpType::list(PhpType::list(PhpType::IntLiteral(n as i64), false), false)
            }));
        assert!(nested.members().len() <= MAX_ARRAY_MEMBERS + 1, "{nested}");
    }

    struct Ns;
    impl TypeNames for Ns {
        fn resolve_class(&self, name: &str) -> String {
            match name.strip_prefix('\\') {
                Some(fq) => fq.to_string(),
                None if name == "Model" => "Illuminate\\Database\\Eloquent\\Model".into(),
                None => format!("App\\{name}"),
            }
        }
        fn is_template(&self, name: &str) -> bool {
            name == "T" || name == "TKey"
        }
    }

    fn t(s: &str) -> String {
        parse_doc_type_str(s, &Ns).unwrap().to_string()
    }

    #[test]
    fn doc_types() {
        assert_eq!(t("int|string|null"), "int|string|null");
        assert_eq!(t("?Model"), "\\Illuminate\\Database\\Eloquent\\Model|null");
        assert_eq!(t("User[]"), "array<\\App\\User>");
        assert_eq!(t("array<int, \\Foo\\Bar>"), "array<int, \\Foo\\Bar>");
        assert_eq!(t("list<string>"), "list<string>");
        assert_eq!(t("Collection<TKey, T>"), "\\App\\Collection<TKey, T>");
        assert_eq!(
            t("array{id: int, name?: string, 0: bool}"),
            "array{id: int, name?: string, 0: bool}"
        );
        assert_eq!(t("class-string<T>"), "class-string<T>");
        assert_eq!(t("int<0, max>|positive-int"), "int<0, max>");
        assert_eq!(t("non-empty-string"), "non-empty-string");
        assert_eq!(t("callable(int): string"), "callable(int): string");
        assert_eq!(t("Closure(T): void"), "\\Closure(T): void");
        assert_eq!(t("static|$this"), "static");
        assert_eq!(t("true|false"), "bool");
        assert_eq!(t("'a'|'b'"), "'a'|'b'");
        assert_eq!(
            t("($x is int ? A : B)"),
            "($x is int ? \\App\\A : \\App\\B)"
        );
        assert_eq!(
            t("Countable&Traversable"),
            "\\App\\Countable&\\App\\Traversable"
        );
        let wildcard = parse_doc_type_str("Foo::BAR_*", &Ns).unwrap();
        assert_eq!(wildcard.to_string(), "\\App\\Foo::BAR_*");
        assert_eq!(
            wildcard,
            PhpType::dependent(DependentType::ClassConstant {
                class: PhpType::named("App\\Foo"),
                member: "BAR_*".into(),
            })
        );
    }

    #[test]
    fn shape_positional_indices_follow_numeric_keys_only() {
        for (source, keys) in [
            ("array{string,Foo,foo:Bar,Baz}", vec!["0", "1", "foo", "2"]),
            ("array{4:string,label:int,bool}", vec!["4", "label", "5"]),
            ("array{4:string,1:int,bool}", vec!["4", "1", "5"]),
            ("array{'04':string,bool}", vec!["04", "0"]),
        ] {
            let PhpType::Shape(fields) = parse_doc_type_str(source, &Ns).unwrap() else {
                panic!("expected shape for {source}");
            };
            assert_eq!(
                fields
                    .iter()
                    .map(|(key, _, _)| key.as_str())
                    .collect::<Vec<_>>(),
                keys,
                "{source}"
            );
        }
        assert!(parse_doc_type_str("array{9223372036854775807:int,string}", &Ns).is_none());
    }

    #[test]
    fn doc_type_prefix_of_tag_bodies() {
        let (ty, used) = parse_doc_type("array<int, string> $map The map", &Ns).unwrap();
        assert_eq!(ty.to_string(), "array<int, string>");
        assert_eq!(&"array<int, string> $map The map"[used..], " $map The map");
        let (ty, used) = parse_doc_type("int | null $x", &Ns).unwrap();
        assert_eq!(ty.to_string(), "int|null");
        assert_eq!(&"int | null $x"[used..], " $x");
    }

    #[test]
    fn covariant_template_is_valid_in_returns_but_not_parameters() {
        let templates = [("T".into(), TemplateVariance::Covariant)];
        let ty = parse_doc_type_str("T|list<T>", &Ns).unwrap();
        let lookup = |_: &str, _: usize| None;
        assert!(
            check_template_variance(&ty, TemplateTypePosition::Return, &templates, &lookup)
                .is_empty()
        );
        let errors =
            check_template_variance(&ty, TemplateTypePosition::Parameter, &templates, &lookup);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].template, "T");
        assert_eq!(errors[0].declared, TemplateVariance::Covariant);
        assert_eq!(errors[0].actual, TemplateVariance::Contravariant);
        assert_eq!(errors[0].position, TemplateTypePosition::Parameter);
        assert_eq!(errors[0].path, vec![TemplateTypePath::UnionMember(0)]);
        assert_eq!(
            errors[1].path,
            vec![
                TemplateTypePath::UnionMember(1),
                TemplateTypePath::ArrayValue,
            ]
        );
    }

    #[test]
    fn collection_facts_preserve_structural_variance_paths() {
        let templates = [("T".into(), TemplateVariance::Covariant)];
        let lookup = |_: &str, _: usize| None;
        for (text, expected) in [
            ("non-empty-list<T>", vec![TemplateTypePath::ArrayValue]),
            (
                "array{value:T}",
                vec![TemplateTypePath::ShapeField("value".into())],
            ),
            (
                "list<list<T>>",
                vec![TemplateTypePath::ArrayValue, TemplateTypePath::ArrayValue],
            ),
        ] {
            let ty = parse_doc_type_str(text, &Ns).unwrap();
            let errors =
                check_template_variance(&ty, TemplateTypePosition::Parameter, &templates, &lookup);
            assert_eq!(errors.len(), 1, "{text}");
            assert_eq!(errors[0].path, expected, "{text}");
        }
    }

    #[test]
    fn contravariant_template_is_valid_in_parameters_but_not_returns() {
        let templates = [("T".into(), TemplateVariance::Contravariant)];
        let ty = parse_doc_type_str("array{value: T}", &Ns).unwrap();
        let lookup = |_: &str, _: usize| None;
        assert!(
            check_template_variance(&ty, TemplateTypePosition::Parameter, &templates, &lookup)
                .is_empty()
        );
        let errors =
            check_template_variance(&ty, TemplateTypePosition::Return, &templates, &lookup);
        assert_eq!(
            errors,
            vec![TemplateVarianceViolation {
                template: "T".into(),
                declared: TemplateVariance::Contravariant,
                actual: TemplateVariance::Covariant,
                position: TemplateTypePosition::Return,
                path: vec![TemplateTypePath::ShapeField("value".into())],
            }]
        );
    }

    #[test]
    fn nested_generic_variance_composes_for_class_and_interface_types() {
        let templates = [("T".into(), TemplateVariance::Covariant)];
        let lookup = |fqn: &str, index: usize| {
            (fqn == "App\\Consumer" && index == 0).then_some(TemplateVariance::Contravariant)
        };
        let ty = parse_doc_type_str("Consumer<T>", &Ns).unwrap();
        assert!(
            check_template_variance(&ty, TemplateTypePosition::Parameter, &templates, &lookup)
                .is_empty()
        );
        let errors =
            check_template_variance(&ty, TemplateTypePosition::Return, &templates, &lookup);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].actual, TemplateVariance::Contravariant);
        assert_eq!(
            errors[0].path,
            vec![TemplateTypePath::NamedArgument {
                fqn: "App\\Consumer".into(),
                index: 0,
            }]
        );
        // Unannotated and unknown generic arguments are invariant, including
        // those inside an inherited class/interface or a method signature.
        assert_eq!(
            check_template_variance(
                &ty,
                TemplateTypePosition::Implements,
                &templates,
                &|_, _| None
            )[0]
            .actual,
            TemplateVariance::Invariant
        );
        assert_eq!(
            check_template_variance(&ty, TemplateTypePosition::Extends, &templates, &|_, _| None)
                [0]
            .actual,
            TemplateVariance::Invariant
        );
    }

    #[test]
    fn invariant_property_and_method_template_shadowing() {
        let ty = PhpType::Template("T".into());
        let templates = [("T".into(), TemplateVariance::Covariant)];
        let lookup = |_: &str, _: usize| None;
        assert_eq!(
            check_template_variance(&ty, TemplateTypePosition::Property, &templates, &lookup)[0]
                .actual,
            TemplateVariance::Invariant
        );
        assert!(check_template_variance(
            &ty,
            TemplateTypePosition::ReadOnlyProperty,
            &templates,
            &lookup
        )
        .is_empty());
        assert!(check_template_variance(
            &ty,
            TemplateTypePosition::Parameter,
            &[
                ("T".into(), TemplateVariance::Covariant),
                ("T".into(), TemplateVariance::Invariant)
            ],
            &lookup
        )
        .is_empty());
    }

    #[test]
    fn unions_and_narrowing_helpers() {
        let u = PhpType::union([PhpType::named("A"), PhpType::Null, PhpType::named("A")]);
        assert_eq!(u.to_string(), "\\A|null");
        assert!(u.is_nullable());
        assert_eq!(u.without_null().to_string(), "\\A");
        assert_eq!(
            PhpType::union([PhpType::Int, PhpType::Mixed]),
            PhpType::Mixed
        );
        assert_eq!(PhpType::union(Vec::new()), PhpType::Never);
        let arr = PhpType::array(PhpType::Int, PhpType::named("U"));
        assert_eq!(arr.iteration().1, PhpType::named("U"));
        assert_eq!(arr.element(None), PhpType::named("U"));
        let st = PhpType::Static.substitute(Some(&PhpType::named("C")), &[]);
        assert_eq!(st, PhpType::named("C"));
        let g = PhpType::Template("T".into()).substitute(None, &[("T".into(), PhpType::Int)]);
        assert_eq!(g, PhpType::Int);
    }
}

/// Whether every invocation allowed by `expected` is accepted by `value`.
/// Parameter types are contravariant, results covariant, and reference
/// parameters invariant. Unknown nested types retain an unknown result.
pub fn callable_compatible(
    value: &CallableSignature,
    expected: &CallableSignature,
    mut assignable: impl FnMut(&PhpType, &PhpType) -> Option<bool>,
) -> Option<bool> {
    if expected.is_closure && !value.is_closure || expected.by_ref && !value.by_ref {
        return Some(false);
    }
    let required = |signature: &CallableSignature| {
        signature
            .params
            .iter()
            .filter(|p| !p.optional && !p.variadic)
            .count()
    };
    let value_variadic = value.params.last().is_some_and(|p| p.variadic);
    let expected_variadic = expected.params.last().is_some_and(|p| p.variadic);
    // A callable that declares fewer parameters than it will be given is
    // fine in PHP (extra arguments are ignored), so only too many required
    // parameters or a missing variadic make the value incompatible.
    if required(value) > required(expected) || expected_variadic && !value_variadic {
        return Some(false);
    }
    let mut known = true;
    for (index, wanted) in expected.params.iter().enumerate().take(256) {
        let Some(actual) = value
            .params
            .get(index)
            .or_else(|| value.params.last().filter(|p| p.variadic))
        else {
            // The value ignores this argument.
            continue;
        };
        if actual.by_ref != wanted.by_ref || wanted.optional && !actual.optional && !actual.variadic
        {
            return Some(false);
        }
        if let Some(name) = &wanted.name {
            match &actual.name {
                Some(actual_name) if actual_name != name && !actual.variadic => return Some(false),
                None if !actual.variadic => known = false,
                _ => {}
            }
        }
        let mut check = |input: &PhpType, target: &PhpType| {
            if target.is_mixed() || input == target {
                Some(true)
            } else if input.is_mixed() {
                Some(false)
            } else {
                assignable(input, target)
            }
        };
        for relation in [
            check(&wanted.ty, &actual.ty),
            if actual.by_ref {
                check(&actual.ty, &wanted.ty)
            } else {
                Some(true)
            },
        ] {
            match relation {
                Some(false) => return Some(false),
                None => known = false,
                _ => {}
            }
        }
    }
    if !matches!(*expected.return_type, PhpType::Void | PhpType::Mixed)
        && !matches!(*value.return_type, PhpType::Never)
    {
        let result = if value.return_type == expected.return_type {
            Some(true)
        } else if value.return_type.is_mixed() {
            None
        } else {
            assignable(&value.return_type, &expected.return_type)
        };
        match result {
            Some(false) => return Some(false),
            None => known = false,
            _ => {}
        }
    }
    if expected.params.len() > 256 {
        None
    } else if known {
        Some(true)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "scalar_tests.rs"]
mod scalar_tests;

#[cfg(test)]
#[path = "dependent_tests.rs"]
mod dependent_tests;

#[cfg(test)]
#[path = "collection_tests.rs"]
mod collection_tests;

#[cfg(test)]
#[path = "float_tests.rs"]
mod float_tests;
