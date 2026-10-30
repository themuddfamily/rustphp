//! PHP float literal facts. Unlike a plain `f64`, this has deterministic type
//! hashing and ordering. Keep the sign of zero for arithmetic; PHP comparison
//! is deliberately separate from structural identity.
//!
//! PHPDoc float values: https://phpstan.org/writing-php-code/phpdoc-types
//! and https://psalm.dev/docs/annotating_code/type_syntax/value_types/ .
use super::PhpType;

/// PHPDoc zero constrains numeric equality, not the sign bit supplied by a
/// caller. Retain both signs in declarations, while actual expression values
/// keep their exact arithmetic facts.
pub fn float_doc_constraint(ty: &PhpType) -> PhpType {
    let positive = PhpType::FloatLiteral(FloatValue::new(0.0).unwrap());
    let negative = PhpType::FloatLiteral(FloatValue::new(-0.0).unwrap());
    let zeros = PhpType::union([positive.clone(), negative.clone()]);
    super::replace_type(
        &super::replace_type(ty, &positive, &zeros),
        &negative,
        &zeros,
    )
}

pub fn float_operation(left: &PhpType, operator: &str, right: &PhpType) -> Option<PhpType> {
    use PhpType as P;
    if !matches!(left, P::FloatLiteral(_)) && !matches!(right, P::FloatLiteral(_)) {
        return None;
    }
    let number = |ty: &P| match ty {
        P::FloatLiteral(value) => Some(*value),
        P::IntLiteral(value) => FloatValue::new(*value as f64),
        _ => None,
    };
    let (a, b) = (number(left)?, number(right)?);
    if matches!(operator, "===" | "!==")
        && (matches!(left, P::IntLiteral(_)) || matches!(right, P::IntLiteral(_)))
    {
        return Some(if operator == "!==" { P::True } else { P::False });
    }
    if let Some(result) = a.compare(operator, b) {
        return Some(if result { P::True } else { P::False });
    }
    if !matches!(operator, "+" | "-" | "*" | "/" | "**") {
        return None;
    }
    Some(a.binary(operator, b).map_or(P::Float, P::FloatLiteral))
}
use std::{cmp::Ordering, fmt};

pub(super) fn same_literal(left: &PhpType, right: &PhpType) -> bool {
    matches!((left, right), (PhpType::FloatLiteral(a), PhpType::FloatLiteral(b)) if a.php_equal(*b))
}
pub(super) fn compatible(value: &PhpType, target: &PhpType) -> Option<bool> {
    use PhpType as P;
    match (value, target) {
        (P::FloatLiteral(a), P::FloatLiteral(b)) => Some(a.php_equal(*b)),
        (P::FloatLiteral(_), P::Float) => Some(true),
        (P::Float, P::FloatLiteral(_)) => Some(false),
        (P::IntLiteral(value), P::FloatLiteral(target)) => Some(*value as f64 == target.value()),
        (P::Int | P::IntRange { .. }, P::FloatLiteral(_)) => Some(false),
        _ => None,
    }
}
pub(super) fn disjoint(value: &PhpType, target: &PhpType) -> Option<bool> {
    use PhpType as P;
    match (value, target) {
        (P::FloatLiteral(a), P::FloatLiteral(b)) => Some(!a.php_equal(*b)),
        (P::FloatLiteral(_), P::Float) | (P::Float, P::FloatLiteral(_)) => Some(false),
        (P::FloatLiteral(_), other) | (other, P::FloatLiteral(_))
            if matches!(
                other.base_type(),
                P::Int | P::String | P::Bool | P::True | P::False | P::Null
            ) =>
        {
            Some(true)
        }
        _ => None,
    }
}
pub(super) fn intersect(value: &PhpType, literal: &PhpType) -> Option<PhpType> {
    use PhpType as P;
    let P::FloatLiteral(wanted) = literal else {
        return None;
    };
    match value {
        P::FloatLiteral(actual) => Some(if actual.php_equal(*wanted) {
            value.clone()
        } else {
            P::Never
        }),
        P::Float | P::Mixed => Some(if wanted.is_zero() {
            P::union([
                P::FloatLiteral(FloatValue::new(0.0).unwrap()),
                P::FloatLiteral(FloatValue::new(-0.0).unwrap()),
            ])
        } else {
            literal.clone()
        }),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FloatValue(u64);

impl FloatValue {
    /// NaN has no self-equal PHP literal value; callers retain broad `float`.
    /// Infinite numeric literals are valid PHP and retain their sign.
    pub fn new(value: f64) -> Option<Self> {
        (!value.is_nan()).then_some(Self(value.to_bits()))
    }
    pub fn value(self) -> f64 {
        f64::from_bits(self.0)
    }
    pub fn is_zero(self) -> bool {
        self.value() == 0.0
    }
    pub fn truthy(self) -> bool {
        !self.is_zero()
    }
    pub fn negated(self) -> Self {
        Self(self.0 ^ (1u64 << 63))
    }
    /// PHP considers the two signs of zero equal even under `===`.
    pub fn php_equal(self, other: Self) -> bool {
        self.value() == other.value()
    }
    /// Only a proven, portable float-to-integer conversion may become an exact
    /// array key within the model's signed 64-bit range. Out-of-range and
    /// infinite conversions remain unknown.
    pub fn integer_key(self) -> Option<i64> {
        let value = self.value().trunc();
        (value.is_finite()
            && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value))
        .then_some(value as i64)
    }
    /// Arithmetic on already-known float operands. Do not fold PHP division
    /// by zero into IEEE infinity: PHP raises an exception for `/`.
    pub fn binary(self, operator: &str, right: Self) -> Option<Self> {
        let (left, right) = (self.value(), right.value());
        let result = match operator {
            "+" => left + right,
            "-" => left - right,
            "*" => left * right,
            "/" if right != 0.0 => left / right,
            "**" => left.powf(right),
            _ => return None,
        };
        Self::new(result)
    }
    pub fn compare(self, operator: &str, right: Self) -> Option<bool> {
        let (left, right) = (self.value(), right.value());
        Some(match operator {
            "==" | "===" => left == right,
            "!=" | "!==" | "<>" => left != right,
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            _ => return None,
        })
    }
}

impl PartialOrd for FloatValue {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for FloatValue {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value().total_cmp(&other.value())
    }
}
impl fmt::Display for FloatValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.value();
        if value.is_infinite() {
            return formatter.write_str(if value.is_sign_negative() {
                "-1.0e999"
            } else {
                "1.0e999"
            });
        }
        if value == 0.0 && value.is_sign_negative() {
            return formatter.write_str("-0.0");
        }
        let mut text = value.to_string();
        if text.len() > 32 {
            text = format!("{value:e}");
        }
        if !text.contains(['.', 'e', 'E']) {
            text.push_str(".0");
        }
        formatter.write_str(&text)
    }
}
impl fmt::Debug for FloatValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// A PHP numeric literal with a decimal point or exponent, including valid
/// PHP 7.4 digit separators. Never reinterpret an integer as a float literal.
pub fn parse_float(text: &str) -> Option<FloatValue> {
    let text = text.trim();
    if !text.contains(['.', 'e', 'E']) || text.len() > 1024 {
        return None;
    }
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'_'
            && !(index > 0
                && bytes[index - 1].is_ascii_digit()
                && bytes.get(index + 1).is_some_and(u8::is_ascii_digit))
        {
            return None;
        }
    }
    let normalized = text.replace('_', "");
    let bytes = normalized.as_bytes();
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let start = at;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    let mut digits = at - start;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        let start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        digits += at - start;
    }
    if digits == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == start {
            return None;
        }
    }
    if at != bytes.len() {
        return None;
    }
    FloatValue::new(normalized.parse().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_php_literals_and_rejects_non_numeric_or_broken_separator_forms() {
        for (source, expected) in [
            ("3.14", 314.0 / 100.0),
            (".5", 0.5),
            ("1.", 1.0),
            ("-2.5e+2", -250.0),
            ("1_000.125e-2", 10.00125),
        ] {
            assert_eq!(parse_float(source).unwrap().value(), expected);
        }
        for source in [
            "1", "NAN", "INF", "0x1.0", "1_.0", "1._0", "1e_2", "1__0.0", "1e+", "1.2tail",
        ] {
            assert!(parse_float(source).is_none(), "{source}");
        }
        assert!(parse_float("1e999").unwrap().value().is_infinite());
    }

    #[test]
    fn display_roundtrips_value_and_float_kind_including_signed_zero_and_overflow() {
        for value in [
            0.0,
            -0.0,
            1.0,
            -1.0,
            3.125,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let literal = FloatValue::new(value).unwrap();
            assert_eq!(parse_float(&literal.to_string()), Some(literal));
        }
    }

    #[test]
    fn numeric_zero_equality_does_not_erase_arithmetic_sign_or_php_exceptions() {
        let positive = parse_float("0.0").unwrap();
        let negative = parse_float("-0.0").unwrap();
        assert!(positive.php_equal(negative));
        assert_eq!(positive.compare("===", negative), Some(true));
        assert!(!positive.truthy());
        assert!(!negative.truthy());
        assert!(negative
            .binary("*", parse_float("2.0").unwrap())
            .unwrap()
            .value()
            .is_sign_negative());
        assert!(parse_float("1.0").unwrap().binary("/", negative).is_none());
        let inf = FloatValue::new(f64::INFINITY).unwrap();
        assert!(inf.binary("+", inf.negated()).is_none());
        assert!(FloatValue::new(f64::NAN).is_none());
    }

    #[test]
    fn exact_array_key_conversion_requires_a_portable_integer_range() {
        assert_eq!(parse_float("2.9").unwrap().integer_key(), Some(2));
        assert_eq!(parse_float("-2.9").unwrap().integer_key(), Some(-2));
        assert_eq!(
            parse_float("-9223372036854775808.0").unwrap().integer_key(),
            Some(i64::MIN)
        );
        assert!(parse_float("9223372036854775808.0")
            .unwrap()
            .integer_key()
            .is_none());
        assert!(parse_float("1e999").unwrap().integer_key().is_none());
    }
}
