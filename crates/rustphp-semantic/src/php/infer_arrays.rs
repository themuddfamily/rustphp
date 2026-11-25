//! Native collection operations; only resolved global builtins contribute facts.
use super::super::types::{ArrayFacts, ArrayListness as L, ArrayNextIndex as I};
use super::*;
impl Analyzer<'_> {
    fn array_builtin(&self, candidates: &[String]) -> Option<String> {
        let selected = self.db.first_function(candidates);
        if selected.as_ref().is_some_and(|f| {
            !f.location.path.components().any(|part| {
                part.as_os_str().to_str().is_some_and(|name| {
                    name == "stubs"
                        || name == "reference-ide-stubs"
                        || name.starts_with("reference-ide-stubs-")
                })
            })
        }) {
            return None;
        }
        let name = selected
            .as_ref()
            .map(|f| f.fqn.as_str())
            .or_else(|| candidates.last().map(String::as_str))?;
        if name.trim_start_matches('\\').contains('\\') {
            None
        } else {
            Some(name.trim_start_matches('\\').to_ascii_lowercase())
        }
    }
    pub(super) fn unset_array(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> bool {
        if kind(node) != Some(N::ArrayDimFetch) {
            return false;
        }
        let parts = exprs(node);
        let Some(base) = parts.first() else {
            return false;
        };
        let Some(places) = self.variable_places(base, env) else {
            return false;
        };
        let key = parts.get(1).map(|part| self.expr(part, env));
        let before = env.clone();
        let mut branches = Vec::new();
        for place in places {
            let mut branch = before.clone();
            let mut removed = place.clone();
            removed.keys.push(
                key.as_ref()
                    .and_then(super::super::types::array_key)
                    .map(references::ReferenceKey::Literal)
                    .unwrap_or(references::ReferenceKey::Any),
            );
            branch.unset_place(&removed);
            if branch.definition(&place.root) != DefinitionState::Undefined {
                let current = branch.reference_value(&place);
                let updated = PhpType::union(current.members().into_iter().map(|ty| {
                    ty.collection_view()
                        .map_or_else(|| ty.clone(), |facts| facts.unset(key.as_ref()).into_type())
                }));
                if key
                    .as_ref()
                    .and_then(super::super::types::array_key)
                    .is_none()
                    && place.keys.is_empty()
                {
                    let definition = branch.definition(&place.root);
                    branch.collection_mutation(place.root.clone(), updated);
                    branch.set_definition(place.root, definition);
                } else {
                    branch.refine_place(&place, updated);
                }
            }
            branches.push(Some(branch));
        }
        if let Some(joined) = merge(branches) {
            *env = joined;
        }
        true
    }
    pub(super) fn array_call(
        &mut self,
        node: &PhpSyntaxNode,
        candidates: &[String],
        types: &[PhpType],
        env: &mut Env,
    ) -> Option<PhpType> {
        let name = self.array_builtin(candidates)?;
        let list = node.children().find_map(ast::ArgList::cast)?;
        if list.is_first_class_callable() || list.is_partial_application() {
            return None;
        }
        // Named arguments are normalized using builtin names. Unknown spreads
        // cannot establish a count or mutate a known receiver precisely.
        let names: &[&str] = match name.as_str() {
            "array_push" | "array_unshift" => &["array", "values"],
            "array_splice" => &["array", "offset", "length", "replacement"],
            "count" | "sizeof" => &["value", "mode"],
            "array_merge" => &["arrays"],
            "array_map" => &["callback", "array", "arrays"],
            "array_reverse" => &["array", "preserve_keys"],
            "array_slice" => &["array", "offset", "length", "preserve_keys"],
            "array_filter" => &["array", "callback", "mode"],
            "array_keys" => &["array", "filter_value", "strict"],
            "sort" | "rsort" | "asort" | "arsort" | "ksort" | "krsort" | "array_unique" => {
                &["array", "flags"]
            }
            "usort" | "uasort" | "uksort" => &["array", "callback"],
            _ => &["array", "callback", "mode"],
        };
        let mut values = Vec::new();
        let mut nodes = Vec::new();
        for (index, arg) in list.args().enumerate() {
            if arg.is_spread() {
                return None;
            }
            let slot = arg
                .name()
                .map(|n| n.name())
                .map_or(Some(index), |n| names.iter().position(|name| *name == n))?;
            if values.len() <= slot {
                values.resize(slot + 1, PhpType::Mixed);
                nodes.resize(slot + 1, None);
            }
            values[slot] = types.get(index).cloned().unwrap_or(PhpType::Mixed);
            nodes[slot] = arg.value().map(|v| v.syntax().clone());
        }
        if name == "array_map" {
            let callback = values.first()?;
            let inputs = values
                .iter()
                .skip(1)
                .map(PhpType::collection_view)
                .collect::<Option<Vec<_>>>()?;
            let first = inputs.first()?;
            let element_types = inputs.iter().map(|f| f.iteration().1).collect::<Vec<_>>();
            let result = if let Some(signature) = callback.callable_signature() {
                let bindings = bind_templates(
                    &signature
                        .templates
                        .iter()
                        .map(|t| t.name.clone())
                        .collect::<Vec<_>>(),
                    signature.params.iter().map(|p| &p.ty),
                    &element_types,
                );
                signature
                    .return_type
                    .substitute(None, &bindings)
                    .erase_templates()
            } else if *callback == PhpType::Null {
                if inputs.len() == 1 {
                    element_types[0].clone()
                } else {
                    PhpType::list(PhpType::union(element_types), false)
                }
            } else {
                PhpType::Mixed
            };
            let mut output = first.clone();
            let keys = output.iteration().0;
            output.array = Box::new(PhpType::array(keys, result));
            output.tail = None;
            if inputs.len() > 1 {
                output.min_len = inputs.iter().map(|f| f.min_len).max().unwrap_or(0);
                output.max_len = inputs
                    .iter()
                    .map(|f| f.max_len)
                    .collect::<Option<Vec<_>>>()
                    .and_then(|v| v.into_iter().max());
                output.list = L::List;
                output.next_index = I::Length;
            }
            return Some(output.into_type());
        }
        let first = values.first()?;
        let facts = first.collection_view()?;
        let mut update = |new: PhpType| {
            if let Some(place) = nodes.first().and_then(|n| n.as_ref()).and_then(place_key) {
                env.collection_mutation(place, new);
            }
        };
        Some(match name.as_str() {
            "count" | "sizeof"
                if values
                    .get(1)
                    .is_none_or(|t| matches!(t, PhpType::IntLiteral(0))) =>
            {
                facts.count_type()
            }
            "array_is_list" => match facts.list {
                L::List => PhpType::True,
                L::NotList => PhpType::False,
                L::Unknown => PhpType::Bool,
            },
            "array_values" => facts.reindexed().into_type(),
            "array_keys" => {
                let mut output = facts.clone().reindexed();
                output.array = Box::new(PhpType::array(PhpType::Int, facts.iteration().0));
                if values.len() > 1 {
                    output.min_len = 0;
                }
                output.into_type()
            }
            "array_push" => {
                let mut facts = facts;
                for value in values.iter().skip(1) {
                    facts = facts.write(None, value.clone());
                }
                let result = facts.count_type();
                update(facts.into_type());
                result
            }
            "array_unshift" => {
                let mut output = ArrayFacts::empty();
                for value in values.iter().skip(1) {
                    output = output.write(None, value.clone());
                }
                output = output.spread(&facts);
                let count = output.count_type();
                update(output.into_type());
                count
            }
            "array_pop" | "array_shift" => {
                let precise = if let PhpType::Shape(fields) = facts.array.as_ref() {
                    if facts.tail.is_none() && fields.iter().all(|(_, _, o)| !*o) {
                        if name == "array_pop" {
                            fields.last()
                        } else {
                            fields.first()
                        }
                        .map(|(_, v, _)| v.clone())
                    } else {
                        None
                    }
                } else {
                    None
                };
                let result = if let Some(precise) = precise {
                    precise
                } else if facts.min_len == 0 {
                    PhpType::nullable(facts.iteration().1)
                } else {
                    facts.iteration().1
                };
                let mut output = facts.clone();
                if output.tail.is_some()
                    || output
                        .array
                        .shape_fields()
                        .is_some_and(|f| f.iter().any(|(_, _, o)| *o))
                {
                    let (k, v) = output.iteration();
                    output.array = Box::new(PhpType::array(k, v));
                    output.tail = None;
                }
                if let PhpType::Shape(fields) = output.array.as_mut() {
                    if !fields.is_empty() {
                        if name == "array_pop" {
                            fields.pop();
                        } else {
                            fields.remove(0);
                        }
                    }
                }
                output.min_len = output.min_len.saturating_sub(1);
                output.max_len = output.max_len.map(|n| n.saturating_sub(1));
                if let Some(list) = output.array.collection_view().map(|f| f.list) {
                    if output.tail.is_none() && matches!(output.array.as_ref(), PhpType::Shape(_)) {
                        output.list = list;
                    }
                }
                if name == "array_shift" {
                    output = reindex_integer_keys(output);
                } else if output.list == L::List {
                    output.next_index = I::Length;
                } else {
                    output.next_index = I::Unknown;
                }
                update(output.into_type());
                result
            }
            "sort" | "rsort" | "usort" => {
                let mut output = facts.reindexed();
                output.array = Box::new(PhpType::array(PhpType::Int, output.iteration().1));
                update(output.into_type());
                PhpType::True
            }
            "asort" | "arsort" | "ksort" | "krsort" | "uasort" | "uksort" | "shuffle" => {
                let mut output = facts;
                if name == "shuffle" {
                    output = output.reindexed();
                } else {
                    output.list = if output.max_len.is_some_and(|n| n <= 1) {
                        output.list
                    } else {
                        L::Unknown
                    };
                }
                let (k, v) = output.iteration();
                output.array = Box::new(PhpType::array(k, v));
                output.tail = None;
                update(output.into_type());
                PhpType::True
            }
            "array_filter" | "array_unique" => {
                let mut output = facts;
                output.min_len = if name == "array_unique" {
                    u64::from(output.min_len > 0)
                } else {
                    0
                };
                output.list = if output.list == L::List && output.max_len.is_some_and(|n| n <= 1) {
                    L::List
                } else {
                    L::Unknown
                };
                if let PhpType::Shape(fields) = output.array.as_mut() {
                    for (_, _, optional) in fields {
                        *optional = true;
                    }
                }
                output.into_type()
            }
            "array_reverse" => {
                let known_mode = values
                    .get(1)
                    .is_none_or(|v| matches!(v, PhpType::True | PhpType::False));
                let preserve = values.get(1).is_some_and(|v| matches!(v, PhpType::True));
                if let PhpType::Shape(fields) = facts.array.as_ref() {
                    if known_mode && facts.tail.is_none() && fields.iter().all(|(_, _, o)| !*o) {
                        let mut output = ArrayFacts::empty();
                        for (k, v, _) in fields.iter().rev() {
                            let key = super::super::types::shape_key(k);
                            output = output.write(
                                if !preserve && key.integer_bounds().is_some() {
                                    None
                                } else {
                                    Some(&key)
                                },
                                v.clone(),
                            );
                        }
                        return Some(output.into_type());
                    }
                }
                let mut output = facts;
                output.array = Box::new(PhpType::array(output.iteration().0, output.iteration().1));
                output.tail = None;
                output.list = L::Unknown;
                if known_mode && !preserve {
                    output = reindex_integer_keys(output);
                }
                output.into_type()
            }
            "array_slice" | "array_splice" => {
                let (min, max) = slice_counts(&facts, values.get(1), values.get(2));
                let mut output = facts.clone();
                let (k, v) = facts.iteration();
                output.array = Box::new(PhpType::array(k, v));
                output.tail = None;
                output.min_len = min;
                output.max_len = max;
                output.list = L::Unknown;
                output.next_index = I::Unknown;
                let preserve = values.get(3).is_some_and(|v| *v != PhpType::False);
                if name == "array_splice" || !preserve {
                    output = reindex_integer_keys(output);
                }
                if name == "array_splice" {
                    let replacement = values
                        .get(3)
                        .map_or_else(|| Some(ArrayFacts::empty()), PhpType::collection_view);
                    let mut changed = facts.clone();
                    let (k, v) = facts.iteration();
                    let replacement_values = replacement
                        .as_ref()
                        .map_or(PhpType::Mixed, |f| f.iteration().1);
                    changed.array =
                        Box::new(PhpType::array(k, PhpType::union([v, replacement_values])));
                    changed.tail = None;
                    changed.min_len = facts
                        .min_len
                        .saturating_sub(max.unwrap_or(facts.min_len))
                        .saturating_add(replacement.as_ref().map_or(0, |f| f.min_len));
                    changed.max_len = facts
                        .max_len
                        .zip(replacement.as_ref().and_then(|f| f.max_len))
                        .and_then(|(n, r)| n.saturating_sub(min).checked_add(r));
                    if facts.list == L::List {
                        changed.list = L::List;
                        changed.next_index = I::Length;
                    } else {
                        changed.list = L::Unknown;
                        changed.next_index = I::Unknown;
                    }
                    update(changed.into_type());
                }
                output.into_type()
            }
            "array_merge" => {
                let mut output = ArrayFacts::empty();
                for value in &values {
                    output = output.spread(&value.collection_view()?);
                }
                output.into_type()
            }
            _ => return None,
        })
    }
    pub(super) fn array_narrow(&mut self, cond: &PhpSyntaxNode, env: &Env) -> Option<(Env, Env)> {
        if kind(cond) == Some(N::FuncCall) {
            let name = call_name(cond)?;
            let candidates = self
                .names
                .resolve_function_or_constant(&name, NameRole::Function);
            if self.array_builtin(&candidates)?.as_str() != "array_is_list" {
                return None;
            }
            let args = call_args(cond);
            let subject = args.first()?;
            let key = place_key(subject)?;
            let current = self.place_type(subject, &key, env);
            let mut yes = Vec::new();
            let mut no = Vec::new();
            for member in current.members() {
                if member.is_mixed() {
                    yes.push(PhpType::list(PhpType::Mixed, false));
                    no.push(PhpType::Mixed);
                    continue;
                }
                if let Some(mut facts) = member.collection_view() {
                    if facts.list != L::NotList {
                        facts.list = L::List;
                        yes.push(facts.clone().into_type());
                    }
                    if member.collection_view()?.list != L::List {
                        facts.list = L::NotList;
                        facts.min_len = facts.min_len.max(1);
                        no.push(facts.into_type());
                    }
                }
            }
            let (mut t, mut f) = (env.clone(), env.clone());
            t.refine(key.clone(), PhpType::union(yes));
            f.refine(key, PhpType::union(no));
            return Some((t, f));
        }
        if kind(cond) != Some(N::BinaryExpr) {
            return None;
        }
        let parts = exprs(cond);
        let (a, b) = (parts.first()?, parts.get(1)?);
        let op = first_token(cond)?.kind().token()?;
        if matches!(op, T::IsIdentical | T::IsNotIdentical) {
            let (place, empty) = if kind(a) == Some(N::ArrayExpr) {
                (b, a)
            } else {
                (a, b)
            };
            if kind(empty) == Some(N::ArrayExpr)
                && empty.children().all(|c| kind(&c) != Some(N::ArrayItem))
            {
                let key = place_key(place)?;
                let current = self.place_type(place, &key, env);
                current.collection_view()?;
                let (mut yes, mut no) = (env.clone(), env.clone());
                yes.refine(key.clone(), current.restrict_count(0, Some(0)));
                no.refine(key, current.restrict_count(1, None));
                return Some(if op == T::IsNotIdentical {
                    (no, yes)
                } else {
                    (yes, no)
                });
            }
        }
        let (count, other, flip) = if kind(a) == Some(N::FuncCall) {
            (a, b, false)
        } else {
            (b, a, true)
        };
        if kind(count) != Some(N::FuncCall) {
            return None;
        }
        let name = call_name(count)?;
        let candidates = self
            .names
            .resolve_function_or_constant(&name, NameRole::Function);
        if !matches!(
            self.array_builtin(&candidates)?.as_str(),
            "count" | "sizeof"
        ) {
            return None;
        }
        let args = call_args(count);
        if args.len() > 1 {
            return None;
        }
        let subject = args.first()?;
        let key = place_key(subject)?;
        let PhpType::IntLiteral(number) = self.expr(other, &mut env.clone()) else {
            return None;
        };
        let current = self.place_type(subject, &key, env);
        if current.collection_view().is_none() && !matches!(current, PhpType::Union(_)) {
            return None;
        }
        let restrict = |min: i128, max: Option<i128>| {
            if max.is_some_and(|n| n < 0) {
                PhpType::Never
            } else {
                current.restrict_count(
                    min.max(0).min(i128::from(u64::MAX)) as u64,
                    max.map(|n| n.max(0).min(i128::from(u64::MAX)) as u64),
                )
            }
        };
        let n = i128::from(number);
        let (yes, no) = match op {
            T::IsEqual | T::IsIdentical | T::IsNotEqual | T::IsNotIdentical => {
                let eq = restrict(n, Some(n));
                let ne = PhpType::union([restrict(0, Some(n - 1)), restrict(n + 1, None)]);
                if matches!(op, T::IsNotEqual | T::IsNotIdentical) {
                    (ne, eq)
                } else {
                    (eq, ne)
                }
            }
            T::Lt | T::Gt | T::IsSmallerOrEqual | T::IsGreaterOrEqual => {
                let less = matches!(op, T::Lt | T::IsSmallerOrEqual) ^ flip;
                let inclusive = matches!(op, T::IsSmallerOrEqual | T::IsGreaterOrEqual);
                if less {
                    (
                        restrict(0, Some(n - i128::from(!inclusive))),
                        restrict(n + i128::from(inclusive), None),
                    )
                } else {
                    (
                        restrict(n + i128::from(!inclusive), None),
                        restrict(0, Some(n - i128::from(inclusive))),
                    )
                }
            }
            _ => return None,
        };
        let (mut t, mut f) = (env.clone(), env.clone());
        t.refine(key.clone(), yes);
        f.refine(key, no);
        Some((t, f))
    }
}

fn reindex_integer_keys(mut facts: ArrayFacts) -> ArrayFacts {
    if let PhpType::Shape(fields) = facts.array.as_ref() {
        if facts.tail.is_none() && fields.iter().all(|(_, _, o)| !*o) {
            let mut output = ArrayFacts::empty();
            for (k, v, _) in fields {
                let key = super::super::types::shape_key(k);
                output = output.write(
                    if key.integer_bounds().is_some() {
                        None
                    } else {
                        Some(&key)
                    },
                    v.clone(),
                );
            }
            return output;
        }
    }
    let (key, value) = facts.iteration();
    facts.array = Box::new(PhpType::array(key.clone(), value));
    facts.tail = None;
    if key
        .members()
        .iter()
        .all(|t| t.integer_bounds().is_some() || **t == PhpType::Never)
    {
        facts.list = L::List;
        facts.next_index = I::Length;
    } else {
        facts.list = L::Unknown;
        facts.next_index = I::Unknown;
    }
    facts
}

impl Analyzer<'_> {
    pub(super) fn invalidate_argument_references(
        &self,
        call: &PhpSyntaxNode,
        params: &[super::super::model::ParamInfo],
        env: &mut Env,
    ) {
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            return;
        };
        for (index, arg) in list.args().enumerate() {
            let parameter = arg
                .name()
                .map(|n| n.name())
                .and_then(|name| params.iter().find(|p| p.name == name))
                .or_else(|| params.get(index))
                .or_else(|| params.last().filter(|p| p.variadic));
            if parameter.is_some_and(|p| p.by_ref) {
                if let Some(value) = arg.value() {
                    let mut element_reference = false;
                    if let Some(places) = self.variable_places(value.syntax(), env) {
                        element_reference =
                            !places.is_empty() && places.iter().all(|place| !place.keys.is_empty());
                        for place in places {
                            env.invalidate_place(&place);
                        }
                    }
                    // Passing one array cell by reference does not pass the
                    // containing array. Preserve its other keys and closure.
                    if element_reference {
                        continue;
                    }
                    let mut target = value.syntax().clone();
                    while kind(&target) == Some(N::ArrayDimFetch) {
                        let Some(base) = target.first_child() else {
                            break;
                        };
                        target = base;
                    }
                    if let Some(key) = place_key(&target) {
                        // Input declarations describe entry, not a proven
                        // postcondition. A ref callee can coerce or rebind.
                        let prefix = format!("{key}->");
                        env.invalidate_where(|name| name.starts_with(&prefix));
                        env.refine(key, PhpType::Mixed);
                    }
                }
            }
        }
    }
}

fn slice_counts(
    facts: &ArrayFacts,
    offset: Option<&PhpType>,
    length: Option<&PhpType>,
) -> (u64, Option<u64>) {
    let offset = offset.and_then(|v| {
        if let PhpType::IntLiteral(n) = v {
            Some(i128::from(*n))
        } else {
            None
        }
    });
    let length = match length {
        None | Some(PhpType::Null) => Some(None),
        Some(PhpType::IntLiteral(n)) => Some(Some(i128::from(*n))),
        _ => None,
    };
    let evaluate = |n: u64| {
        let n = i128::from(n);
        let offset = offset?;
        let length = length?;
        let remaining = if offset < 0 {
            n.min(-offset)
        } else {
            (n - offset).max(0)
        };
        Some(match length {
            None => remaining,
            Some(length) if length >= 0 => remaining.min(length),
            Some(length) => (remaining + length).max(0),
        } as u64)
    };
    let min = evaluate(facts.min_len).unwrap_or(0);
    let max = facts.max_len.and_then(evaluate).or_else(|| {
        let offset = offset?;
        if offset < 0 {
            evaluate(u64::MAX)
        } else {
            match length? {
                Some(length) if length >= 0 => Some(length as u64),
                _ => None,
            }
        }
    });
    (min, max)
}
