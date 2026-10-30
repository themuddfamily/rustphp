//! Ordered PHP array facts. Cardinality and append history are independent:
//! deleting a tail preserves the next integer index, even when the result is a list.
use super::{shape_key, PhpType};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ArrayListness {
    List,
    NotList,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ArrayNextIndex {
    Length,
    Exact(i64),
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArrayFacts {
    pub array: Box<PhpType>,
    /// Open shape tail; known fields remain available for offsets and completion.
    pub tail: Option<(PhpType, PhpType)>,
    pub min_len: u64,
    pub max_len: Option<u64>,
    pub list: ArrayListness,
    pub next_index: ArrayNextIndex,
}
impl ArrayFacts {
    pub fn map_types(&self, map: impl Fn(&PhpType) -> PhpType) -> Self {
        let mut facts = self.clone();
        facts.array = Box::new(map(&self.array));
        facts.tail = self.tail.as_ref().map(|(k, v)| (map(k), map(v)));
        facts
    }
    pub fn into_type(mut self) -> PhpType {
        if self.max_len.is_some_and(|max| max < self.min_len) {
            return PhpType::Never;
        }
        if self.max_len == Some(0) {
            self.list = ArrayListness::List;
        }
        PhpType::Collection(Box::new(self))
    }
    pub fn iteration(&self) -> (PhpType, PhpType) {
        let (mut base_key, mut value) = self.array.iteration();
        if let Some((key, tail)) = &self.tail {
            base_key = PhpType::union([base_key, key.clone()]);
            value = PhpType::union([value, tail.clone()]);
        }
        if self.max_len == Some(0) {
            return (PhpType::Never, PhpType::Never);
        }
        let key = if self.list == ArrayListness::List {
            PhpType::integer_range(
                Some(0),
                self.max_len
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|n| i64::try_from(n).ok()),
            )
        } else {
            base_key
        };
        (key, value)
    }
    pub fn count_type(&self) -> PhpType {
        PhpType::integer_range(
            i64::try_from(self.min_len).ok(),
            self.max_len.and_then(|n| i64::try_from(n).ok()),
        )
    }
    pub fn restrict_count(mut self, min: u64, max: Option<u64>) -> PhpType {
        self.min_len = self.min_len.max(min);
        self.max_len = match (self.max_len, max) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if self.max_len == Some(0) {
            self.tail = None;
            self.array = Box::new(PhpType::Shape(vec![]));
            self.list = ArrayListness::List;
        }
        self.into_type()
    }
}
impl PhpType {
    pub fn collection_view(&self) -> Option<ArrayFacts> {
        match self {
            Self::Union(items) => {
                let facts = items
                    .iter()
                    .map(Self::collection_view)
                    .collect::<Option<Vec<_>>>()?;
                let first = facts.first()?;
                let min_len = facts.iter().map(|f| f.min_len).min()?;
                let max_len = facts
                    .iter()
                    .map(|f| f.max_len)
                    .collect::<Option<Vec<_>>>()
                    .and_then(|v| v.into_iter().max());
                let list = if facts.iter().all(|f| f.list == first.list) {
                    first.list
                } else {
                    ArrayListness::Unknown
                };
                let next_index = if facts.iter().all(|f| f.next_index == first.next_index) {
                    first.next_index
                } else {
                    ArrayNextIndex::Unknown
                };
                let keys = Self::union(facts.iter().map(|f| f.iteration().0));
                let values = Self::union(facts.iter().map(|f| f.iteration().1));
                Some(ArrayFacts {
                    array: Box::new(Self::array(keys, values)),
                    tail: None,
                    min_len,
                    max_len,
                    list,
                    next_index,
                })
            }
            Self::Collection(facts) => Some((**facts).clone()),
            Self::Array { .. } => Some(ArrayFacts {
                tail: None,
                array: Box::new(self.clone()),
                min_len: 0,
                max_len: None,
                list: ArrayListness::Unknown,
                next_index: ArrayNextIndex::Unknown,
            }),
            Self::Shape(fields) => {
                let min_len = fields.iter().filter(|(_, _, optional)| !*optional).count() as u64;
                Some(ArrayFacts {
                    tail: None,
                    array: Box::new(self.clone()),
                    min_len,
                    max_len: Some(fields.len() as u64),
                    list: ordered_shape(fields),
                    next_index: ArrayNextIndex::Unknown,
                })
            }
            _ => None,
        }
    }
    pub fn list(value: Self, nonempty: bool) -> Self {
        ArrayFacts {
            tail: None,
            array: Box::new(Self::array(Self::Int, value)),
            min_len: u64::from(nonempty),
            max_len: None,
            list: ArrayListness::List,
            next_index: ArrayNextIndex::Unknown,
        }
        .into_type()
    }
    pub fn nonempty_array(key: Self, value: Self) -> Self {
        ArrayFacts {
            tail: None,
            array: Box::new(Self::array(key, value)),
            min_len: 1,
            max_len: None,
            list: ArrayListness::Unknown,
            next_index: ArrayNextIndex::Unknown,
        }
        .into_type()
    }
    pub fn restrict_count(&self, min: u64, max: Option<u64>) -> Self {
        if let Self::Union(items) = self {
            return Self::union(items.iter().map(|t| t.restrict_count(min, max)));
        }
        self.collection_view()
            .map_or_else(|| self.clone(), |facts| facts.restrict_count(min, max))
    }
}
/// None denotes an unknown subset relationship; definite violations are false.
/// Empty arrays satisfy all element contracts, but cannot satisfy nonempty ones.
pub fn collection_compatible(
    value: &PhpType,
    target: &PhpType,
    mut compatible: impl FnMut(&PhpType, &PhpType) -> Option<bool>,
) -> Option<bool> {
    let v = value.collection_view()?;
    let t = target.collection_view()?;
    if v.max_len.is_some_and(|max| max < t.min_len) || t.max_len.is_some_and(|max| v.min_len > max)
    {
        return Some(false);
    }
    if t.list == ArrayListness::List && v.list == ArrayListness::NotList {
        return Some(false);
    }
    let mut unknown = v.min_len < t.min_len
        || t.max_len
            .is_some_and(|max| v.max_len.is_none_or(|n| n > max))
        || t.list == ArrayListness::List && v.list != ArrayListness::List;
    if v.max_len == Some(0) {
        return if unknown { None } else { Some(true) };
    }
    if let PhpType::Shape(required) = t.array.as_ref() {
        if let PhpType::Shape(fields) = v.array.as_ref() {
            for (key, wanted, optional) in required {
                match fields.iter().find(|(name, _, _)| name == key) {
                    None if !optional && v.tail.is_none() => return Some(false),
                    None if !optional => unknown = true,
                    None => {}
                    Some((_, actual, absent)) => {
                        unknown |= *absent && !*optional;
                        match compatible(actual, wanted) {
                            Some(false) if !*absent => return Some(false),
                            Some(false) | None => unknown = true,
                            _ => {}
                        }
                    }
                }
            }
        } else {
            unknown = true;
        }
    } else {
        let (vk, vv) = v.iteration();
        let (tk, tv) = t.iteration();
        for (actual, expected) in [(&vk, &tk), (&vv, &tv)] {
            if expected.is_mixed() {
                continue;
            }
            match compatible(actual, expected) {
                Some(false) if v.min_len > 0 => return Some(false),
                Some(false) | None => unknown = true,
                _ => {}
            }
        }
    }
    if unknown {
        None
    } else {
        Some(true)
    }
}
impl ArrayFacts {
    pub fn empty() -> Self {
        Self {
            tail: None,
            array: Box::new(PhpType::Shape(vec![])),
            min_len: 0,
            max_len: Some(0),
            list: ArrayListness::List,
            next_index: ArrayNextIndex::Exact(0),
        }
    }
    /// None is append; nonliteral keys widen values without inventing a key.
    pub fn write(mut self, key: Option<&PhpType>, value: PhpType) -> Self {
        use ArrayListness::*;
        use ArrayNextIndex::{Exact, Length};
        let explicit = key.and_then(array_key);
        let append = key.is_none();
        let actual = if append {
            match self.next_index {
                Exact(n) => Some(n.to_string()),
                Length if self.max_len == Some(self.min_len) => Some(self.min_len.to_string()),
                _ => None,
            }
        } else {
            explicit
        };
        let old_fields = if let PhpType::Shape(fields) = self.array.as_ref() {
            Some(fields.len())
        } else {
            None
        };
        let mut added = None;
        if let (PhpType::Shape(fields), Some(name)) = (self.array.as_mut(), actual.as_ref()) {
            if let Some((_, old, optional)) = fields.iter_mut().find(|(k, _, _)| k == name) {
                added = Some(*optional);
                *old = value.clone();
                *optional = false;
            } else if fields.len() < 64 {
                fields.push((name.clone(), value.clone(), false));
                added = Some(true);
            }
        }
        if added.is_none() {
            let (k, v) = self.array.iteration();
            let k = PhpType::union([
                k,
                actual.as_ref().map_or_else(
                    || {
                        key.map_or(PhpType::Int, |key| match key.base_type() {
                            PhpType::Int => PhpType::Int,
                            PhpType::String => PhpType::String,
                            _ => PhpType::union([PhpType::Int, PhpType::String]),
                        })
                    },
                    |k| shape_key(k),
                ),
            ]);
            self.array = Box::new(PhpType::array(k, PhpType::union([v, value])));
            self.tail = None;
        }
        let definitely_new = append || added == Some(true) && self.tail.is_none();
        if definitely_new {
            self.min_len = self.min_len.saturating_add(1);
        } else {
            self.min_len = self.min_len.max(1);
        }
        let grew = if let (Some(old), PhpType::Shape(fields)) = (old_fields, self.array.as_ref()) {
            fields.len() > old
        } else {
            added != Some(false)
        };
        if grew {
            self.max_len = self.max_len.and_then(|n| n.checked_add(1));
        }
        self.list = if self.tail.is_some() {
            ArrayListness::Unknown
        } else if let PhpType::Shape(fields) = self.array.as_ref() {
            ordered_shape(fields)
        } else if self.list == List {
            if append && matches!(self.next_index, Length) {
                List
            } else if let Some(name) = actual.as_ref() {
                match name.parse::<u64>() {
                    Ok(n) if n < self.min_len.saturating_sub(u64::from(definitely_new)) => List,
                    _ => Unknown,
                }
            } else {
                Unknown
            }
        } else if actual
            .as_ref()
            .is_some_and(|k| matches!(shape_key(k), PhpType::StringLiteral(_)))
        {
            NotList
        } else {
            Unknown
        };
        self.next_index = match (
            self.next_index,
            actual.as_ref().and_then(|k| k.parse::<i64>().ok()),
        ) {
            (Exact(old), Some(n)) if n >= 0 => n
                .checked_add(1)
                .map_or(ArrayNextIndex::Unknown, |next| Exact(old.max(next))),
            (Length, _) if append && self.list == List => Length,
            (old, Some(n)) if n >= 0 && matches!(old, Length) && self.list == List => Length,
            (old, _)
                if actual
                    .as_ref()
                    .is_some_and(|k| matches!(shape_key(k), PhpType::StringLiteral(_))) =>
            {
                old
            }
            _ => ArrayNextIndex::Unknown,
        };
        self
    }
    pub fn unset(mut self, key: Option<&PhpType>) -> Self {
        let name = key.and_then(array_key);
        let mut removed = None;
        if let PhpType::Shape(fields) = self.array.as_mut() {
            if let Some(name) = name.as_ref() {
                removed = Some(fields.iter().any(|(k, _, o)| k == name && !*o));
                fields.retain(|(k, _, _)| k != name);
            } else {
                for (_, _, optional) in fields.iter_mut() {
                    *optional = true;
                }
            }
        }
        let old_min = self.min_len;
        self.min_len = self.min_len.saturating_sub(1);
        if removed == Some(false) {
            self.min_len = old_min;
        }
        if removed == Some(true) {
            self.max_len = self.max_len.map(|n| n.saturating_sub(1));
        }
        if self.next_index == ArrayNextIndex::Length {
            self.next_index =
                if self.max_len == Some(old_min.saturating_sub(u64::from(removed == Some(true)))) {
                    i64::try_from(old_min).map_or(ArrayNextIndex::Unknown, ArrayNextIndex::Exact)
                } else {
                    ArrayNextIndex::Unknown
                };
        }
        self.list = if self.tail.is_some() {
            ArrayListness::Unknown
        } else if let PhpType::Shape(fields) = self.array.as_ref() {
            ordered_shape(fields)
        } else {
            ArrayListness::Unknown
        };
        self
    }
    pub fn reindexed(mut self) -> Self {
        let had_tail = self.tail.is_some();
        let value = self.iteration().1;
        self.array = Box::new(if let PhpType::Shape(fields) = self.array.as_ref() {
            if had_tail || fields.iter().any(|(_, _, optional)| *optional) {
                PhpType::array(PhpType::Int, value)
            } else {
                PhpType::Shape(
                    fields
                        .iter()
                        .enumerate()
                        .map(|(i, (_, v, o))| (i.to_string(), v.clone(), *o))
                        .collect(),
                )
            }
        } else {
            PhpType::array(PhpType::Int, value)
        });
        self.tail = None;
        self.list = ArrayListness::List;
        self.next_index = ArrayNextIndex::Length;
        self
    }
    pub fn spread(mut self, other: &Self) -> Self {
        if let PhpType::Shape(fields) = other.array.as_ref() {
            if other.tail.is_none() {
                if fields.iter().all(|(_, _, o)| !*o) {
                    for (key, value, _) in fields {
                        let key = shape_key(key);
                        self = self.write(
                            if matches!(key, PhpType::IntLiteral(_)) {
                                None
                            } else {
                                Some(&key)
                            },
                            value.clone(),
                        );
                    }
                    return self;
                }
            }
        }
        let append_safe = self.next_index == ArrayNextIndex::Length
            || matches!(self.next_index,ArrayNextIndex::Exact(n) if n>=0&&self.max_len==Some(self.min_len)&&n as u64==self.min_len);
        let (keys, values) = other.iteration();
        let (old_keys, old_values) = self.iteration();
        self.tail = None;
        self.array = Box::new(PhpType::array(
            PhpType::union([old_keys, keys.clone()]),
            PhpType::union([old_values, values]),
        ));
        // Integer keys reindex, string keys overwrite and can reduce the sum.
        let integers = keys
            .members()
            .iter()
            .all(|k| k.integer_bounds().is_some() || matches!(k, PhpType::Never));
        if integers {
            self.min_len = self.min_len.saturating_add(other.min_len);
        } else {
            self.min_len = self.min_len.max(other.min_len);
        }
        self.max_len = self
            .max_len
            .zip(other.max_len)
            .and_then(|(a, b)| a.checked_add(b));
        self.list = if integers && append_safe && self.list == ArrayListness::List {
            ArrayListness::List
        } else {
            ArrayListness::Unknown
        };
        self.next_index = if self.list == ArrayListness::List {
            ArrayNextIndex::Length
        } else {
            ArrayNextIndex::Unknown
        };
        self
    }
}
pub fn array_key(key: &PhpType) -> Option<String> {
    match key {
        PhpType::StringLiteral(s) => Some(match shape_key(s) {
            PhpType::IntLiteral(n) => n.to_string(),
            _ => s.clone(),
        }),
        PhpType::IntLiteral(n) => Some(n.to_string()),
        PhpType::FloatLiteral(n) => n.integer_key().map(|n| n.to_string()),
        PhpType::True => Some("1".into()),
        PhpType::False => Some("0".into()),
        PhpType::Null => Some(String::new()),
        _ => None,
    }
}
fn ordered_shape(fields: &[(String, PhpType, bool)]) -> ArrayListness {
    if fields
        .iter()
        .enumerate()
        .all(|(i, (k, _, o))| !*o && k == &i.to_string())
    {
        ArrayListness::List
    } else if fields
        .iter()
        .any(|(k, _, o)| !*o && matches!(shape_key(k), PhpType::StringLiteral(_)))
    {
        ArrayListness::NotList
    } else if fields.iter().all(|(_, _, o)| !*o) {
        ArrayListness::NotList
    } else {
        ArrayListness::Unknown
    }
}

/// PHP array union (`+`) retains left-hand keys and insertion order.
pub fn array_union(left: &PhpType, right: &PhpType) -> Option<PhpType> {
    let a = left.collection_view()?;
    let b = right.collection_view()?;
    if let (PhpType::Shape(af), PhpType::Shape(bf)) = (a.array.as_ref(), b.array.as_ref()) {
        if a.tail.is_none() && b.tail.is_none() && af.iter().chain(bf).all(|(_, _, o)| !*o) {
            let mut output = ArrayFacts::empty();
            for (k, v, _) in af {
                output = output.write(Some(&shape_key(k)), v.clone());
            }
            for (k, v, _) in bf {
                if !af.iter().any(|(key, _, _)| key == k) {
                    output = output.write(Some(&shape_key(k)), v.clone());
                }
            }
            return Some(output.into_type());
        }
    }
    let (ak, av) = a.iteration();
    let (bk, bv) = b.iteration();
    let list = if a.list == ArrayListness::List && b.list == ArrayListness::List {
        ArrayListness::List
    } else {
        ArrayListness::Unknown
    };
    Some(
        ArrayFacts {
            array: Box::new(PhpType::array(
                PhpType::union([ak, bk]),
                PhpType::union([av, bv]),
            )),
            tail: None,
            min_len: a.min_len.max(b.min_len),
            max_len: a.max_len.zip(b.max_len).and_then(|(a, b)| a.checked_add(b)),
            list,
            next_index: if list == ArrayListness::List {
                ArrayNextIndex::Length
            } else {
                ArrayNextIndex::Unknown
            },
        }
        .into_type(),
    )
}
