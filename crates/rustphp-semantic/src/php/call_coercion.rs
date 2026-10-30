//! Scalar conversion at a proven native parameter boundary, without mutating
//! the caller's values or treating an effective PHPDoc type as native syntax.
use super::{
    db::PhpDb,
    model::{declared_type, Location, ParamInfo},
    names::NameContext,
    types::{FloatValue, PhpType as P},
};
use rustphp_syntax::php::{
    ast::{self, FunctionLike, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
impl PhpDb {
    /// Value seen inside a native parameter on a successful ordinary PHP call.
    /// Unknown/invalid scalar conversions return mixed; callers retain raw
    /// inputs separately for diagnostics and caller-side comparisons.
    pub fn coerce_native_argument(
        &self,
        value: &P,
        native: &P,
        documented: &P,
        call: &PhpSyntaxNode,
    ) -> P {
        argument(value, Some(native), documented, strict_call(call))
    }

    /// None means unknown implementation (including magic/PHPDoc signatures),
    /// Some(mixed) means source proves the parameter has no native declaration.
    pub fn dependent_native_parameters(
        &self,
        origin: Option<&Location>,
        params: &[ParamInfo],
    ) -> Vec<Option<P>> {
        let Some(origin) = origin else {
            return vec![None; params.len()];
        };
        let Some(parse) = self.parse(&origin.path) else {
            return vec![None; params.len()];
        };
        let Some(function) = parse
            .syntax_node()
            .covering_element(origin.range)
            .ancestors()
            .find_map(FunctionLike::cast)
        else {
            return vec![None; params.len()];
        };
        let names = NameContext::at(&parse.syntax_node(), origin.range.start());
        params
            .iter()
            .take(256)
            .map(|parameter| {
                function
                    .params()
                    .find(|p| p.name().as_deref() == Some(parameter.name.as_str()))
                    .map(|p| native_type(&p, &names))
            })
            .collect()
    }
}
pub(crate) fn strict_call(call: &PhpSyntaxNode) -> bool {
    let Some(root) = call.ancestors().last() else {
        return false;
    };
    root.children()
        .take(8)
        .filter(|n| n.kind().node() == Some(N::DeclareStmt))
        .any(|decl| {
            let tokens = decl
                .descendants_with_tokens()
                .filter_map(|element| element.into_token())
                .filter(|token| !token.kind().is_trivia())
                .take_while(|token| token.text() != ")")
                .take(256)
                .map(|token| token.text().to_string())
                .collect::<Vec<_>>();
            tokens
                .windows(3)
                .any(|tokens| tokens[0] == "strict_types" && tokens[1] == "=" && tokens[2] == "1")
        })
}
pub(crate) fn native_parameters(function: &FunctionLike, names: &NameContext) -> Vec<Option<P>> {
    function
        .params()
        .take(256)
        .map(|p| Some(native_type(&p, names)))
        .collect()
}
fn native_type(parameter: &ast::Param, names: &NameContext) -> P {
    let native = parameter
        .ty()
        .map_or(P::Mixed, |ty| declared_type(&ty, names));
    if parameter
        .default()
        .is_some_and(|value| super::model::literal_type(&value) == P::Null)
    {
        P::nullable(native)
    } else {
        native
    }
}
pub(crate) fn argument(value: &P, native: Option<&P>, documented: &P, strict: bool) -> P {
    if *value == P::Bool {
        return P::union([
            argument(&P::True, native, documented, strict),
            argument(&P::False, native, documented, strict),
        ]);
    }
    if let P::Union(items) = value {
        return P::union(
            items
                .iter()
                .map(|value| argument(value, native, documented, strict)),
        );
    }
    let Some(native) = native else {
        // A PHPDoc-only callable(float) can denote an untyped implementation
        // or a native-float implementation. Keep both valid interpretations.
        let may_float = documented.members().iter().any(|ty| {
            matches!(
                ty.base_type(),
                P::Float | P::Mixed | P::Template(_) | P::Dependent(_)
            )
        });
        if may_float {
            let converted = argument(value, Some(&P::Float), documented, strict);
            if converted != P::Mixed {
                return P::union([value.clone(), converted]);
            }
        }
        return value.clone();
    };
    if native.is_mixed() {
        return value.clone();
    }
    let members = native.members();
    let has = |predicate: fn(&P) -> bool| members.iter().any(|ty| predicate(ty));
    let int = has(|ty| matches!(ty, P::Int));
    let float = has(|ty| matches!(ty, P::Float));
    let string = has(|ty| matches!(ty, P::String));
    let boolean = has(|ty| matches!(ty, P::Bool));
    let exact = match value {
        P::Int | P::IntLiteral(_) | P::IntRange { .. } => int,
        P::Float | P::FloatLiteral(_) => float,
        P::String | P::StringLiteral(_) | P::NonEmptyString | P::NonFalsyString => string,
        P::Bool | P::True | P::False => boolean || members.contains(&value),
        P::Null => members.iter().any(|ty| matches!(ty, P::Null)),
        _ => return value.clone(),
    };
    if exact {
        return value.clone();
    }
    // PHP permits int -> float even under strict_types=1.
    if float && !int && value.integer_bounds().is_some() {
        return match value {
            P::IntLiteral(n) => floating(*n as f64),
            _ => P::Float,
        };
    }
    if strict {
        return P::Mixed;
    }
    match value {
        P::IntLiteral(n) => {
            if int {
                value.clone()
            } else if float {
                floating(*n as f64)
            } else if string {
                P::string_literal(n.to_string())
            } else if boolean {
                if *n == 0 {
                    P::False
                } else {
                    P::True
                }
            } else {
                P::Mixed
            }
        }
        P::Int | P::IntRange { .. } => {
            if int {
                value.clone()
            } else if float {
                P::Float
            } else if string {
                P::String
            } else if boolean {
                P::Bool
            } else {
                P::Mixed
            }
        }
        P::FloatLiteral(n) => {
            if int {
                integer(n.value())
            } else if float {
                value.clone()
            } else if string {
                P::String
            } else if boolean {
                if n.value() == 0.0 {
                    P::False
                } else {
                    P::True
                }
            } else {
                P::Mixed
            }
        }
        P::Float => {
            if int {
                P::Int
            } else if float {
                P::Float
            } else if string {
                P::String
            } else if boolean {
                P::Bool
            } else {
                P::Mixed
            }
        }
        P::True | P::False | P::Bool => {
            let values = match value {
                P::True => vec![1],
                P::False => vec![0],
                _ => vec![0, 1],
            };
            P::union(values.into_iter().map(|n| {
                if int {
                    P::IntLiteral(n)
                } else if float {
                    floating(n as f64)
                } else if string {
                    P::string_literal(if n == 0 { "" } else { "1" }.into())
                } else {
                    P::Mixed
                }
            }))
        }
        P::StringLiteral(text) => {
            if let Some(number) = numeric_string(text) {
                let integer_syntax = !text.contains(['.', 'e', 'E']);
                if int && (!float || integer_syntax) {
                    let exact = if integer_syntax {
                        text.trim_matches(|c: char| {
                            matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
                        })
                        .parse::<i64>()
                        .ok()
                        .map(P::IntLiteral)
                    } else {
                        None
                    };
                    let integer = exact.unwrap_or_else(|| integer(number));
                    if integer != P::Mixed {
                        return integer;
                    }
                }
                if float {
                    return floating(number);
                }
            }
            if boolean {
                if text.is_empty() || text == "0" {
                    P::False
                } else {
                    P::True
                }
            } else {
                P::Mixed
            }
        }
        P::String | P::NonEmptyString | P::NonFalsyString => {
            if int && float {
                P::union([P::Int, P::Float])
            } else if int {
                P::Int
            } else if float {
                P::Float
            } else if boolean {
                P::Bool
            } else {
                P::Mixed
            }
        }
        _ => P::Mixed,
    }
}
fn floating(value: f64) -> P {
    FloatValue::new(value).map_or(P::Float, P::FloatLiteral)
}
fn integer(value: f64) -> P {
    if value.is_finite() && value >= i64::MIN as f64 && value < 9223372036854775808.0 {
        P::IntLiteral(value.trunc() as i64)
    } else {
        P::Mixed
    }
}
fn numeric_string(text: &str) -> Option<f64> {
    if text.len() > 1024 || text.contains('_') {
        return None;
    }
    let text = text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    // Reuse the literal grammar without allowing INF/NAN/hex or PHP separators.
    let spelling = if text.contains(['.', 'e', 'E']) {
        text.to_string()
    } else {
        format!("{text}.0")
    };
    super::types::parse_float(&spelling).map(|value| value.value())
}
