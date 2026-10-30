//! Scalar refinements shared by inference, PHPDoc, compatibility and native emission.
use super::PhpType;
impl PhpType {
    /// Widen scalar refinements recursively while preserving other type structure.
    /// Native declaration emitters must lower through this projection first.
    pub fn base_type(&self) -> Self {
        let sub = |ty: &Self| ty.base_type();
        match self {
            Self::AnonymousClass(_) => Self::Object,
            Self::Collection(facts) => {
                let (key, value) = facts.iteration();
                Self::array(sub(&key), sub(&value))
            }
            Self::IntLiteral(_) | Self::IntRange { .. } => Self::Int,
            Self::EnumCase { fqn, .. } => Self::named(fqn),
            Self::FloatLiteral(_) => Self::Float,
            Self::Dependent(operator) => operator
                .reduce()
                .map_or_else(|| operator.unresolved_base(), |t| t.base_type()),
            Self::StringLiteral(_) | Self::NonEmptyString | Self::NonFalsyString => Self::String,
            Self::Array { key, value } => Self::array(sub(key), sub(value)),
            Self::Iterable { key, value } => Self::Iterable {
                key: Box::new(sub(key)),
                value: Box::new(sub(value)),
            },
            Self::Named { fqn, args } => Self::Named {
                fqn: fqn.clone(),
                args: args.iter().map(sub).collect(),
            },
            Self::Shape(fields) | Self::ObjectShape(fields) => {
                let fields = fields
                    .iter()
                    .map(|(key, ty, optional)| (key.clone(), sub(ty), *optional))
                    .collect();
                if matches!(self, Self::Shape(_)) {
                    Self::Shape(fields)
                } else {
                    Self::ObjectShape(fields)
                }
            }
            Self::CallableSignature(signature) => {
                Self::CallableSignature(Box::new(signature.map_types(sub)))
            }
            Self::ClassString(Some(inner)) => Self::ClassString(Some(Box::new(sub(inner)))),
            Self::Union(items) => Self::union(items.iter().map(sub)),
            Self::Intersection(items) => Self::Intersection(items.iter().map(sub).collect()),
            _ => self.clone(),
        }
    }
    pub fn integer_bounds(&self) -> Option<(Option<i64>, Option<i64>)> {
        match self {
            Self::Int => Some((None, None)),
            Self::IntLiteral(value) => Some((Some(*value), Some(*value))),
            Self::IntRange { min, max } => Some((*min, *max)),
            _ => None,
        }
    }
    pub fn literal_string(&self) -> Option<&str> {
        if let Self::StringLiteral(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn integer_range(min: Option<i64>, max: Option<i64>) -> Self {
        if min.zip(max).is_some_and(|(min, max)| min > max) {
            return Self::Never;
        }
        if let (Some(min), Some(max)) = (min, max) {
            if min == max {
                return Self::IntLiteral(min);
            }
        }
        if min.is_none() && max.is_none() {
            Self::Int
        } else {
            Self::IntRange { min, max }
        }
    }
    pub fn restrict_integer(&self, min: Option<i64>, max: Option<i64>) -> Self {
        match self {
            Self::Union(items) => Self::union(items.iter().map(|t| t.restrict_integer(min, max))),
            _ => match self.integer_bounds() {
                Some((a, b)) => Self::integer_range(max_lower(a, min), min_upper(b, max)),
                None => self.clone(),
            },
        }
    }
    pub fn refined_truthy(&self) -> Self {
        match self {
            Self::Union(items) => Self::union(items.iter().map(Self::refined_truthy)),
            Self::Collection(_) | Self::Array { .. } | Self::Shape(_) => {
                self.restrict_count(1, None)
            }
            Self::Null | Self::False | Self::Void => Self::Never,
            Self::FloatLiteral(value) if !value.truthy() => Self::Never,
            Self::Bool => Self::True,
            Self::StringLiteral(value) if value.is_empty() || value == "0" => Self::Never,
            Self::String | Self::NonEmptyString => Self::NonFalsyString,
            _ if self.integer_bounds().is_some() => Self::union([
                self.restrict_integer(None, Some(-1)),
                self.restrict_integer(Some(1), None),
            ]),
            _ => self.clone(),
        }
    }
    pub fn falsey(&self) -> Self {
        match self {
            Self::Union(items) => Self::union(items.iter().map(Self::falsey)),
            Self::Collection(_) | Self::Array { .. } | Self::Shape(_) => {
                self.restrict_count(0, Some(0))
            }
            Self::Mixed => Self::Mixed,
            Self::Null | Self::False | Self::Void => self.clone(),
            Self::Bool => Self::False,
            Self::String => Self::union([
                Self::StringLiteral(String::new()),
                Self::StringLiteral("0".into()),
            ]),
            Self::NonEmptyString => Self::StringLiteral("0".into()),
            Self::NonFalsyString => Self::Never,
            Self::StringLiteral(value) if value.is_empty() || value == "0" => self.clone(),
            Self::StringLiteral(_) => Self::Never,
            _ if self.integer_bounds().is_some() => self.restrict_integer(Some(0), Some(0)),
            Self::Float => Self::union([
                Self::FloatLiteral(super::FloatValue::new(0.0).unwrap()),
                Self::FloatLiteral(super::FloatValue::new(-0.0).unwrap()),
            ]),
            Self::FloatLiteral(value) => {
                if value.truthy() {
                    Self::Never
                } else {
                    self.clone()
                }
            }
            _ => Self::Never,
        }
    }
    pub fn negate_integer(&self) -> Self {
        match self {
            Self::FloatLiteral(value) => Self::FloatLiteral(value.negated()),
            Self::IntLiteral(value) => value.checked_neg().map_or(Self::Float, Self::IntLiteral),
            Self::IntRange { min, .. } if min.is_none() || *min == Some(i64::MIN) => {
                Self::union([Self::Int, Self::Float])
            }
            Self::IntRange { min, max } => {
                match (max.map(i64::checked_neg), min.map(i64::checked_neg)) {
                    (Some(None), _) | (_, Some(None)) => Self::union([Self::Int, Self::Float]),
                    (a, b) => Self::integer_range(a.flatten(), b.flatten()),
                }
            }
            Self::Union(items) => Self::union(items.iter().map(Self::negate_integer)),
            _ => self.base_type(),
        }
    }
}
fn max_lower(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}
fn min_upper(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}
/// Proven scalar subset relation. Non-scalar relations remain with the caller.
pub fn scalar_compatible(value: &PhpType, target: &PhpType) -> Option<bool> {
    use PhpType as P;
    if let P::Union(items) = value {
        let mut known = true;
        for item in items {
            match scalar_compatible(item, target) {
                Some(false) => return Some(false),
                None => known = false,
                _ => {}
            }
        }
        return known.then_some(true);
    }
    if let P::Union(items) = target {
        let mut known = true;
        for item in items {
            match scalar_compatible(value, item) {
                Some(true) => return Some(true),
                None => known = false,
                _ => {}
            }
        }
        return known.then_some(false);
    }
    if let Some(relation) = super::floating::compatible(value, target) {
        return Some(relation);
    }
    if let (Some((a, b)), Some((min, max))) = (value.integer_bounds(), target.integer_bounds()) {
        return Some(
            min.is_none_or(|min| a.unwrap_or(i64::MIN) >= min)
                && max.is_none_or(|max| b.unwrap_or(i64::MAX) <= max),
        );
    }
    let string = |ty: &P| {
        matches!(
            ty,
            P::String | P::StringLiteral(_) | P::NonEmptyString | P::NonFalsyString
        )
    };
    if string(value) && string(target) {
        return Some(match target {
            P::String => true,
            P::StringLiteral(wanted) => matches!(value,P::StringLiteral(actual) if actual==wanted),
            P::NonEmptyString => {
                matches!(value, P::NonEmptyString | P::NonFalsyString)
                    || matches!(value,P::StringLiteral(v) if !v.is_empty())
            }
            P::NonFalsyString => {
                matches!(value, P::NonFalsyString)
                    || matches!(value,P::StringLiteral(v) if !v.is_empty()&&v!="0")
            }
            _ => false,
        });
    }
    if value.integer_bounds().is_some() && matches!(target, P::Float) {
        return Some(true);
    }
    let scalar = |ty: &P| {
        ty.integer_bounds().is_some()
            || string(ty)
            || matches!(
                ty,
                P::Bool | P::True | P::False | P::Float | P::FloatLiteral(_)
            )
    };
    if scalar(value)
        && matches!(
            target,
            P::Null
                | P::Void
                | P::Never
                | P::Array { .. }
                | P::Shape(_)
                | P::Collection(_)
                | P::Object
                | P::ObjectShape(_)
                | P::AnonymousClass(_)
                | P::Named { .. }
        )
    {
        return Some(false);
    }
    if scalar(value) && scalar(target) {
        if value == target {
            return Some(true);
        }
        return Some(matches!((value, target), (P::True | P::False, P::Bool)));
    }
    None
}
/// Decode integer spellings without running PHP. Overflow is deliberately unknown.
pub fn parse_integer(text: &str) -> Option<i64> {
    let text = text.replace('_', "");
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.trim_start_matches('+'))
    };
    let (radix, digits) = if let Some(rest) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0b")
        .or_else(|| digits.strip_prefix("0B"))
    {
        (2, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0o")
        .or_else(|| digits.strip_prefix("0O"))
    {
        (8, rest)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (8, &digits[1..])
    } else {
        (10, digits)
    };
    let value = i128::from_str_radix(digits, radix).ok()?;
    i64::try_from(if negative { -value } else { value }).ok()
}
/// PHP single/double quoted constant strings. Unsupported escapes widen instead
/// of manufacturing an incorrect value (heredoc/interpolation is handled elsewhere).
pub fn decode_string(text: &str) -> Option<String> {
    let text = text
        .strip_prefix('b')
        .or_else(|| text.strip_prefix('B'))
        .unwrap_or(text);
    let quote = text.chars().next()?;
    if !matches!(quote, '\'' | '"') || !text.ends_with(quote) || text.len() < 2 {
        return None;
    }
    let mut chars = text[1..text.len() - 1].chars().peekable();
    let mut out = Vec::new();
    let push = |out: &mut Vec<u8>, c: char| {
        let mut bytes = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut bytes).as_bytes());
    };
    while let Some(c) = chars.next() {
        if c != '\\' {
            push(&mut out, c);
            continue;
        }
        let escaped = chars.next()?;
        if quote == '\'' {
            if matches!(escaped, '\\' | '\'') {
                push(&mut out, escaped)
            } else {
                out.push(b'\\');
                push(&mut out, escaped)
            }
            continue;
        }
        match escaped {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(11),
            'e' => out.push(27),
            'f' => out.push(12),
            '\\' | '"' | '$' => push(&mut out, escaped),
            '0'..='7' => {
                let mut number = escaped.to_digit(8)?;
                for _ in 0..2 {
                    if let Some(c) = chars.peek().copied().filter(|c| matches!(c, '0'..='7')) {
                        chars.next();
                        number = number * 8 + c.to_digit(8)?;
                    } else {
                        break;
                    }
                }
                out.push(number as u8);
            }
            'x' => {
                let mut number = 0;
                let mut count = 0;
                for _ in 0..2 {
                    if let Some(c) = chars.peek().copied().filter(char::is_ascii_hexdigit) {
                        chars.next();
                        number = number * 16 + c.to_digit(16)?;
                        count += 1
                    } else {
                        break;
                    }
                }
                if count == 0 {
                    out.extend_from_slice(b"\\x")
                } else {
                    out.push(number as u8)
                }
            }
            'u' if chars.peek() == Some(&'{') => {
                chars.next();
                let mut digits = String::new();
                loop {
                    let c = chars.next()?;
                    if c == '}' {
                        break;
                    }
                    if !c.is_ascii_hexdigit() || digits.len() >= 6 {
                        return None;
                    }
                    digits.push(c)
                }
                let scalar = char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?;
                push(&mut out, scalar);
            }
            _ => {
                out.push(b'\\');
                push(&mut out, escaped)
            }
        }
    }
    String::from_utf8(out).ok()
}

pub(super) fn display_string(value: &str) -> String {
    if !value.contains("*/") && !value.chars().any(char::is_control) {
        return format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
    }
    let mut out = String::from("\"");
    let mut previous = '\0';
    for c in value.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '/' if previous == '*' => out.push_str("\\x2f"),
            c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", c as u8)),
            c => out.push(c),
        }
        previous = c;
    }
    out.push('"');
    out
}

/// Definite disjointness, distinct from failure to prove a scalar subset.
pub fn scalar_disjoint(value: &PhpType, target: &PhpType) -> Option<bool> {
    use PhpType as P;
    if let P::Union(items) = value {
        let relations: Vec<_> = items.iter().map(|v| scalar_disjoint(v, target)).collect();
        return if relations.iter().all(|r| *r == Some(true)) {
            Some(true)
        } else if relations.contains(&Some(false)) {
            Some(false)
        } else {
            None
        };
    }
    if let P::Union(items) = target {
        let relations: Vec<_> = items.iter().map(|t| scalar_disjoint(value, t)).collect();
        return if relations.iter().all(|r| *r == Some(true)) {
            Some(true)
        } else if relations.contains(&Some(false)) {
            Some(false)
        } else {
            None
        };
    }
    if let Some(relation) = super::floating::disjoint(value, target) {
        return Some(relation);
    }
    if let (Some((a, b)), Some((min, max))) = (value.integer_bounds(), target.integer_bounds()) {
        return Some(
            b.zip(min).is_some_and(|(b, min)| b < min)
                || a.zip(max).is_some_and(|(a, max)| a > max),
        );
    }
    if value.base_type() == P::String && target.base_type() == P::String {
        return Some(match (value, target) {
            (P::StringLiteral(a), P::StringLiteral(b)) => a != b,
            (P::StringLiteral(v), P::NonEmptyString) | (P::NonEmptyString, P::StringLiteral(v)) => {
                v.is_empty()
            }
            (P::StringLiteral(v), P::NonFalsyString) | (P::NonFalsyString, P::StringLiteral(v)) => {
                v.is_empty() || v == "0"
            }
            _ => false,
        });
    }
    if matches!(
        (value, target),
        (P::Bool, P::True | P::False) | (P::True | P::False, P::Bool)
    ) {
        return Some(false);
    }
    scalar_compatible(value, target).map(|relation| !relation)
}
impl PhpType {
    pub fn excluding_literal(&self, literal: &Self) -> Self {
        match self {
            Self::Union(items) => Self::union(items.iter().map(|t| t.excluding_literal(literal))),
            _ if super::floating::same_literal(self, literal) => Self::Never,
            _ if self == literal => Self::Never,
            _ => {
                if let Self::IntLiteral(value) = literal {
                    if self.integer_bounds().is_some() {
                        let mut ranges = Vec::new();
                        if let Some(max) = value.checked_sub(1) {
                            ranges.push(self.restrict_integer(None, Some(max)))
                        }
                        if let Some(min) = value.checked_add(1) {
                            ranges.push(self.restrict_integer(Some(min), None))
                        }
                        return Self::union(ranges);
                    }
                }
                if let Self::StringLiteral(value) = literal {
                    match (self, value.as_str()) {
                        (Self::String, "") => return Self::NonEmptyString,
                        (Self::NonEmptyString, "0") => return Self::NonFalsyString,
                        _ => {}
                    }
                }
                self.clone()
            }
        }
    }
    pub fn intersect_literal(&self, literal: &Self) -> Self {
        if self.is_mixed() {
            return literal.clone();
        }
        if let Some(result) = super::floating::intersect(self, literal) {
            return result;
        }
        match self {
            Self::Union(items) => Self::union(items.iter().map(|t| t.intersect_literal(literal))),
            _ => {
                if scalar_compatible(literal, self) == Some(true) {
                    literal.clone()
                } else {
                    Self::Never
                }
            }
        }
    }
}

impl PhpType {
    /// Avoid retaining arbitrarily large source buffers in every flow snapshot.
    pub fn string_literal(value: String) -> Self {
        if value.len() > 4096 {
            Self::NonFalsyString
        } else {
            Self::StringLiteral(value)
        }
    }
}
pub(super) fn merge_ranges(out: &mut Vec<PhpType>) {
    let mut ranges: Vec<_> = out
        .iter()
        .filter_map(|t| {
            if let PhpType::IntRange { min, max } = t {
                Some((*min, *max))
            } else {
                None
            }
        })
        .collect();
    if ranges.len() < 2 {
        return;
    }
    ranges.sort_by_key(|(min, _)| min.map(i128::from).unwrap_or(i128::MIN));
    let mut merged: Vec<(Option<i64>, Option<i64>)> = Vec::new();
    for (min, max) in ranges {
        if let Some((_, previous_max)) = merged.last_mut() {
            if previous_max.is_none()
                || min.is_none()
                || min
                    .zip(*previous_max)
                    .is_some_and(|(min, previous)| i128::from(min) <= i128::from(previous) + 1)
            {
                *previous_max = match (*previous_max, max) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
                continue;
            }
        }
        merged.push((min, max));
    }
    out.retain(|t| !matches!(t, PhpType::IntRange { .. }));
    out.extend(
        merged
            .into_iter()
            .map(|(min, max)| PhpType::integer_range(min, max)),
    );
}
impl PhpType {
    pub fn has_scalar_refinements(&self) -> bool {
        self.base_type() != *self
    }
}
