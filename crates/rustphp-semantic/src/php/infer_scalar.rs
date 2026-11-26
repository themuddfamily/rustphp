use super::*;
impl Analyzer<'_> {
    pub(super) fn scalar_comparison(
        &mut self,
        a: &PhpSyntaxNode,
        b: &PhpSyntaxNode,
        operator: T,
        env: &Env,
    ) -> Option<(Env, Env)> {
        let (place, other, flipped) = if self.variable_place_key(a, env).is_some() {
            (a, b, false)
        } else {
            (b, a, true)
        };
        let key = self.variable_place_key(place, env)?;
        let literal = ast::Expr::cast(other.clone())
            .map(|expression| super::super::model::literal_type(&expression))?;
        let current = self.place_type(place, &key, env);
        let (yes, no) = match operator {
            T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual
                if matches!(
                    literal,
                    PhpType::IntLiteral(_) | PhpType::FloatLiteral(_) | PhpType::StringLiteral(_)
                ) && (matches!(operator, T::IsIdentical | T::IsNotIdentical)
                    || matches!(literal, PhpType::IntLiteral(_))
                        && current
                            .members()
                            .iter()
                            .all(|t| t.integer_bounds().is_some())) =>
            {
                let yes = current.intersect_literal(&literal);
                let no = current.excluding_literal(&literal);
                if matches!(operator, T::IsNotIdentical | T::IsNotEqual) {
                    (no, yes)
                } else {
                    (yes, no)
                }
            }
            T::Lt | T::Gt | T::IsSmallerOrEqual | T::IsGreaterOrEqual => {
                let PhpType::IntLiteral(value) = literal else {
                    return None;
                };
                if !current
                    .members()
                    .iter()
                    .all(|t| t.integer_bounds().is_some())
                {
                    return None;
                }
                let less = matches!(operator, T::Lt | T::IsSmallerOrEqual) ^ flipped;
                let inclusive = matches!(operator, T::IsSmallerOrEqual | T::IsGreaterOrEqual);
                if less {
                    let yes = if inclusive {
                        current.restrict_integer(None, Some(value))
                    } else {
                        value.checked_sub(1).map_or(PhpType::Never, |max| {
                            current.restrict_integer(None, Some(max))
                        })
                    };
                    let no = if inclusive {
                        value.checked_add(1).map_or(PhpType::Never, |min| {
                            current.restrict_integer(Some(min), None)
                        })
                    } else {
                        current.restrict_integer(Some(value), None)
                    };
                    (yes, no)
                } else {
                    let yes = if inclusive {
                        current.restrict_integer(Some(value), None)
                    } else {
                        value.checked_add(1).map_or(PhpType::Never, |min| {
                            current.restrict_integer(Some(min), None)
                        })
                    };
                    let no = if inclusive {
                        value.checked_sub(1).map_or(PhpType::Never, |max| {
                            current.restrict_integer(None, Some(max))
                        })
                    } else {
                        current.restrict_integer(None, Some(value))
                    };
                    (yes, no)
                }
            }
            _ => return None,
        };
        let mut positive = env.clone();
        let mut negative = env.clone();
        positive.refine(key.clone(), yes);
        negative.refine(key.clone(), no);
        if operator == T::IsIdentical {
            positive.set_definition(key, DefinitionState::Defined);
        } else if operator == T::IsNotIdentical {
            negative.set_definition(key, DefinitionState::Defined);
        }
        Some((positive, negative))
    }
}

pub(in crate::php) fn integer_arithmetic(a: &PhpType, b: &PhpType, operator: T) -> Option<PhpType> {
    let (min_a, max_a) = a.integer_bounds()?;
    let (min_b, max_b) = b.integer_bounds()?;
    // Arithmetic on an unbounded `int` stays `int` (as in the reference IDE and
    // PHPStan): a bound computed from an open bound stays open, and only
    // finite ranges that provably leave the integer range become `float`.
    if min_a.is_none() || max_a.is_none() || min_b.is_none() || max_b.is_none() {
        let finite = |value: Option<i128>| {
            value.and_then(|v| {
                (i128::from(i64::MIN) < v && v < i128::from(i64::MAX)).then_some(v as i64)
            })
        };
        let wide = |v: Option<i64>| v.map(i128::from);
        let (min, max) = match operator {
            T::Plus => (
                wide(min_a).zip(wide(min_b)).map(|(a, b)| a + b),
                wide(max_a).zip(wide(max_b)).map(|(a, b)| a + b),
            ),
            T::Minus => (
                wide(min_a).zip(wide(max_b)).map(|(a, b)| a - b),
                wide(max_a).zip(wide(min_b)).map(|(a, b)| a - b),
            ),
            // Non-negative factors keep their lower bound; otherwise `int`.
            T::Star => match (min_a, min_b) {
                (Some(a), Some(b)) if a >= 0 && b >= 0 => {
                    (Some(i128::from(a) * i128::from(b)), None)
                }
                _ => (None, None),
            },
            _ => return None,
        };
        return Some(PhpType::integer_range(finite(min), finite(max)));
    }
    let (min_a, max_a) = (
        i128::from(min_a.unwrap_or(i64::MIN)),
        i128::from(max_a.unwrap_or(i64::MAX)),
    );
    let (min_b, max_b) = (
        i128::from(min_b.unwrap_or(i64::MIN)),
        i128::from(max_b.unwrap_or(i64::MAX)),
    );
    let (min, max) = match operator {
        T::Plus => (min_a + min_b, max_a + max_b),
        T::Minus => (min_a - max_b, max_a - min_b),
        T::Star => {
            let values = [min_a * min_b, min_a * max_b, max_a * min_b, max_a * max_b];
            (*values.iter().min()?, *values.iter().max()?)
        }
        _ => return None,
    };
    let lower = i128::from(i64::MIN);
    let upper = i128::from(i64::MAX);
    let mut results = Vec::new();
    if min <= upper && max >= lower {
        results.push(PhpType::integer_range(
            Some(min.max(lower) as i64),
            Some(max.min(upper) as i64),
        ));
    }
    if min < lower || max > upper {
        results.push(PhpType::Float);
    }
    Some(PhpType::union(results))
}

pub(super) fn float_arithmetic(a: &PhpType, b: &PhpType, operator: T) -> Option<PhpType> {
    if !matches!(a, PhpType::FloatLiteral(_)) && !matches!(b, PhpType::FloatLiteral(_)) {
        return None;
    }
    let op = match operator {
        T::Plus => "+",
        T::Minus => "-",
        T::Star => "*",
        T::Slash => "/",
        T::Pow => "**",
        T::IsIdentical => "===",
        T::IsNotIdentical => "!==",
        T::IsEqual => "==",
        T::IsNotEqual => "!=",
        T::Lt => "<",
        T::Gt => ">",
        T::IsSmallerOrEqual => "<=",
        T::IsGreaterOrEqual => ">=",
        _ => return None,
    };
    super::super::types::float_operation(a, op, b)
}

pub(super) fn increment_type(value: &PhpType, decrement: bool) -> PhpType {
    let one = PhpType::IntLiteral(1);
    let operator = if decrement { T::Minus } else { T::Plus };
    if let Some(result) = float_arithmetic(value, &one, operator)
        .or_else(|| integer_arithmetic(value, &one, operator))
    {
        return result;
    }
    value.base_type()
}
