//! Bounded native symbol-table helpers. Dynamic names never become invented
//! locals, and reference imports deliberately discard alias-sensitive types.
use super::*;

#[derive(Clone, Debug, Default)]
pub struct SymbolEffects {
    pub reads: Vec<(String, TextRange)>,
    pub writes: Vec<String>,
    pub dynamic_reads: bool,
    pub dynamic_writes: bool,
}

const LIMIT: usize = 256;

pub(super) fn runtime(path: &std::path::Path) -> bool {
    path.components().any(|p| {
        p.as_os_str().to_str().is_some_and(|name| {
            name == "stubs" || name == "reference-ide-stubs" || name.starts_with("reference-ide-stubs-")
        })
    })
}

fn valid_variable(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic() || b >= 0x80)
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric() || b >= 0x80)
}

/// Exact direct literals only: never guess a string from its broad string type.
fn compact_names(
    node: &PhpSyntaxNode,
    out: &mut Vec<(String, TextRange)>,
    budget: &mut usize,
    depth: usize,
    types: &BodyTypes,
) -> bool {
    if *budget == 0 || depth > 32 {
        return false;
    }
    *budget -= 1;
    if let Some(value) = string_literal_value(node) {
        out.push((value, node.text_range()));
        return true;
    }
    if types.type_of(node).is_some_and(|ty| {
        matches!(
            ty.base_type(),
            PhpType::Int
                | PhpType::Float
                | PhpType::Bool
                | PhpType::True
                | PhpType::False
                | PhpType::Null
        )
    }) {
        return true;
    }
    match kind(node) {
        Some(N::ArrayExpr) => {
            let mut complete = true;
            for item in node.children().filter(|n| kind(n) == Some(N::ArrayItem)) {
                if tok(&item, T::Ellipsis) {
                    complete = false;
                    continue;
                }
                if let Some(value) = exprs(&item).last() {
                    complete &= compact_names(value, out, budget, depth + 1, types);
                }
            }
            complete
        }
        Some(N::ParenExpr) => exprs(node)
            .first()
            .is_some_and(|n| compact_names(n, out, budget, depth + 1, types)),
        // compact ignores scalar values other than strings (including inside arrays).
        Some(N::Literal) => matches!(
            ast::Literal::cast(node.clone()).and_then(|l| l.kind()),
            Some(ast::LiteralKind::Int | ast::LiteralKind::Float)
        ),
        Some(N::ConstFetch) => const_literal(node).is_some(),
        _ => false,
    }
}

fn flag(node: &PhpSyntaxNode, names: &NameContext, db: &PhpDb, depth: usize) -> Option<u32> {
    if depth > 16 {
        return None;
    }
    if kind(node) == Some(N::ParenExpr) {
        return flag(exprs(node).first()?, names, db, depth + 1);
    }
    if ast::BinaryExpr::cast(node.clone())
        .and_then(|e| e.op())
        .is_some_and(|op| op.kind() == T::Bar)
    {
        let parts = exprs(node);
        return Some(
            flag(parts.first()?, names, db, depth + 1)?
                | flag(parts.get(1)?, names, db, depth + 1)?,
        );
    }
    if kind(node) == Some(N::Literal) {
        let text = node.text().to_string().replace('_', "");
        return text.parse().ok();
    }
    if kind(node) != Some(N::ConstFetch) {
        return None;
    }
    let name = node.children().find(|n| kind(n) == Some(N::Name))?;
    let candidates = names.resolve_function_or_constant(&name_text(&name), NameRole::Constant);
    if let Some(constant) = db.first_constant(&candidates) {
        if !runtime(&constant.location.path) {
            return None;
        }
    }
    let name = candidates.last()?.trim_start_matches('\\');
    Some(match name {
        "EXTR_OVERWRITE" => 0,
        "EXTR_SKIP" => 1,
        "EXTR_PREFIX_SAME" => 2,
        "EXTR_PREFIX_ALL" => 3,
        "EXTR_PREFIX_INVALID" => 4,
        "EXTR_PREFIX_IF_EXISTS" => 5,
        "EXTR_IF_EXISTS" => 6,
        "EXTR_REFS" => 256,
        _ => return None,
    })
}

impl Analyzer<'_> {
    fn record_symbol_effects(&mut self, range: TextRange, effects: SymbolEffects) {
        let saved = self.out.symbol_calls.entry(range).or_default();
        saved.dynamic_reads |= effects.dynamic_reads;
        saved.dynamic_writes |= effects.dynamic_writes;
        for read in effects.reads {
            if !saved.reads.contains(&read) {
                saved.reads.push(read);
            }
        }
        for write in effects.writes {
            if !saved.writes.contains(&write) {
                saved.writes.push(write);
            }
        }
    }
    pub(super) fn symbol_call(
        &mut self,
        node: &PhpSyntaxNode,
        candidates: &[String],
        types: &[PhpType],
        env: &mut Env,
    ) -> Option<PhpType> {
        if !candidates.iter().any(|name| {
            matches!(
                name.trim_start_matches('\\').to_ascii_lowercase().as_str(),
                "compact"
                    | "extract"
                    | "parse_str"
                    | "mb_parse_str"
                    | "get_defined_vars"
                    | "func_get_args"
                    | "func_get_arg"
            )
        }) {
            return None;
        }
        let selected = self.db.first_function(candidates);
        let resolved = selected
            .as_ref()
            .map(|f| f.fqn.as_str())
            .or_else(|| candidates.last().map(String::as_str))?;
        let name = resolved.trim_start_matches('\\').to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "compact"
                | "extract"
                | "parse_str"
                | "mb_parse_str"
                | "get_defined_vars"
                | "func_get_args"
                | "func_get_arg"
        ) || selected
            .as_ref()
            .is_some_and(|f| !runtime(&f.location.path))
        {
            return None;
        }
        let list = node.children().find_map(ast::ArgList::cast)?;
        if list.is_first_class_callable() || list.is_partial_application() {
            return Some(PhpType::Callable);
        }
        let args = list.args().collect::<Vec<_>>();
        let mut effects = SymbolEffects::default();
        if matches!(name.as_str(), "parse_str" | "mb_parse_str") {
            if args.len() < 2 {
                env.unknown_symbols(false);
                effects.dynamic_writes = true;
                self.record_symbol_effects(node.text_range(), effects);
            }
            return Some(PhpType::Void);
        }
        if matches!(
            name.as_str(),
            "get_defined_vars" | "func_get_args" | "func_get_arg"
        ) {
            effects.reads = env
                .keys()
                .filter(|name| !name.contains("->"))
                .map(|name| (name.clone(), node.text_range()))
                .collect();
            effects.dynamic_reads = true;
            self.record_symbol_effects(node.text_range(), effects);
            return Some(match name.as_str() {
                "func_get_arg" => PhpType::Mixed,
                "func_get_args" => PhpType::array(PhpType::Int, PhpType::Mixed),
                _ => PhpType::array(PhpType::String, PhpType::Mixed),
            });
        }

        if name == "compact" {
            let mut budget = LIMIT;
            for arg in &args {
                effects.dynamic_reads |= arg.is_spread()
                    || arg.value().is_none_or(|value| {
                        !compact_names(
                            value.syntax(),
                            &mut effects.reads,
                            &mut budget,
                            0,
                            &self.out,
                        )
                    });
            }
            for (name, range) in &effects.reads {
                let accesses = self.out.variable_accesses.entry(*range).or_default();
                let state = env.definition(name);
                if let Some(old) = accesses
                    .iter_mut()
                    .find(|access| access.name == *name && access.kind == VariableAccessKind::Read)
                {
                    old.definition = old.definition.join(state);
                } else {
                    accesses.push(VariableAccess {
                        name: name.clone(),
                        kind: VariableAccessKind::Read,
                        definition: state,
                    });
                }
            }
            let mut fields: Vec<(String, PhpType, bool)> = Vec::new();
            for (name, _) in &effects.reads {
                if let Some(ty) = env.get(name) {
                    let ty = if self.symbol_aliases {
                        PhpType::Mixed
                    } else {
                        ty.clone()
                    };
                    if let Some((_, value, _)) = fields.iter_mut().find(|(key, _, _)| key == name) {
                        *value = ty.clone();
                    } else {
                        fields.push((name.clone(), ty.clone(), false));
                    }
                }
            }
            let ty = if effects.dynamic_reads {
                PhpType::array(PhpType::String, PhpType::Mixed)
            } else {
                PhpType::Shape(fields)
            };
            self.record_symbol_effects(node.text_range(), effects);
            return Some(ty);
        }
        // Normalize extract's named arguments; spreads/unknown names cannot
        // safely determine the flags or source shape.
        let mut ordered: Vec<Option<(PhpSyntaxNode, PhpType)>> = vec![None, None, None];
        let mut unknown = false;
        for (i, arg) in args.iter().enumerate() {
            let slot = match arg.name().map(|n| n.name()).as_deref() {
                Some("array") => 0,
                Some("flags") => 1,
                Some("prefix") => 2,
                None => i,
                _ => {
                    unknown = true;
                    continue;
                }
            };
            if slot >= 3 || arg.is_spread() || ordered[slot].is_some() {
                unknown = true;
                continue;
            }
            if let Some(value) = arg.value() {
                ordered[slot] = Some((
                    value.syntax().clone(),
                    types.get(i).cloned().unwrap_or(PhpType::Mixed),
                ));
            }
        }
        let flags = ordered[1]
            .as_ref()
            .map_or(Some(0), |(node, _)| flag(node, &self.names, self.db, 0));
        let prefix = ordered[2]
            .as_ref()
            .and_then(|(node, _)| string_literal_value(node));
        let flags = flags.filter(|f| f & !256 <= 6 && f & !(256 | 7) == 0);
        let mode = flags.map(|f| f & !256);
        let requires_prefix = matches!(mode, Some(2..=5));
        unknown |=
            flags.is_none() || requires_prefix && prefix.as_ref().is_none_or(|p| p.is_empty());
        let fields = ordered[0].as_ref().and_then(|(node, ty)| match ty {
            PhpType::Collection(facts) if facts.tail.is_none() => facts
                .array
                .shape_fields()
                .filter(|fields| fields.len() <= LIMIT)
                .map(|f| f.to_vec()),
            PhpType::Shape(fields) if fields.len() <= LIMIT => Some(fields.clone()),
            _ if kind(node) == Some(N::ArrayExpr)
                && node.children().all(|n| kind(&n) != Some(N::ArrayItem)) =>
            {
                Some(Vec::new())
            }
            _ => None,
        });
        match (unknown, fields) {
            (true, _) | (false, None) => {
                effects.dynamic_writes = unknown || mode != Some(6);
                if effects.dynamic_writes {
                    if !unknown && mode == Some(1) {
                        // EXTR_SKIP can introduce names, but cannot overwrite
                        // any already-existing cell or its reference aliases.
                        env.unknown_symbol_definitions(false);
                    } else {
                        env.unknown_symbols(false);
                    }
                }
                if unknown || mode != Some(1) {
                    env.invalidate_where(|name| {
                        let targeted = if !unknown && matches!(mode, Some(3 | 5)) {
                            prefix
                                .as_ref()
                                .is_none_or(|p| name.starts_with(&format!("{p}_")))
                        } else {
                            true
                        };
                        targeted
                    });
                }
            }
            (false, Some(fields)) => {
                let mode = mode.unwrap();
                let mut unique: Vec<(String, PhpType, bool)> = Vec::new();
                for (key, ty, optional) in fields {
                    if let Some(entry) = unique.iter_mut().find(|(name, _, _)| name == &key) {
                        *entry = (key, ty, optional);
                    } else {
                        unique.push((key, ty, optional));
                    }
                }
                for (key, ty, optional) in unique {
                    let exists = env.contains_key(&key);
                    if mode == 1 && exists || matches!(mode, 5 | 6) && !exists {
                        continue;
                    }
                    let prefixed = mode == 3
                        || mode == 2 && exists
                        || mode == 4 && !valid_variable(&key)
                        || mode == 5;
                    let name = if prefixed {
                        format!("{}_{}", prefix.as_deref().unwrap_or(""), key)
                    } else {
                        key
                    };
                    if !valid_variable(&name) || name == "this" || name == "GLOBALS" {
                        continue;
                    }
                    let ty = if optional {
                        env.get(&name).map_or(PhpType::Mixed, |old| {
                            PhpType::union([old.clone(), ty.clone()])
                        })
                    } else {
                        ty
                    };
                    effects.writes.push(name.clone());
                    let before = env.definition(&name);
                    env.insert(name.clone(), ty);
                    if optional {
                        env.set_definition(name, before.join(DefinitionState::Defined));
                    }
                }
            }
        }
        if flags.is_none_or(|f| f & 256 != 0) {
            self.symbol_aliases = true;
            env.unknown_binding();
        }
        self.record_symbol_effects(node.text_range(), effects);
        Some(PhpType::Int)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::{query::type_at, MemorySource};
    use std::path::Path;

    fn inferred(source: &str, needle: &str) -> PhpType {
        let files = MemorySource::new();
        let path = Path::new("/project/symbols.php");
        files.insert(path, source);
        let db = PhpDb::new(Arc::new(files));
        type_at(
            &db,
            path,
            TextSize::new(source.find(needle).unwrap() as u32),
        )
        .unwrap()
        .base_type()
    }

    #[test]
    fn compact_tracks_nested_literal_reads_and_exact_shapes() {
        let text="<?php function f() { $x=1; $y='s'; $result=compact('x', ['y', ['x'], 42, true], 'missing'); return $result; }";
        assert_eq!(
            inferred(text, "$result;"),
            PhpType::Shape(vec![
                ("x".into(), PhpType::Int, false),
                ("y".into(), PhpType::String, false)
            ])
        );
        assert_eq!(
            inferred(
                "<?php function f($name) { $x=1; $result=compact('x',$name); return $result; }",
                "$result;"
            ),
            PhpType::array(PhpType::String, PhpType::Mixed)
        );
        assert_eq!(
            inferred(
                "<?php function f() { $result=compact(1, false, []); return $result; }",
                "$result;"
            ),
            PhpType::Shape(Vec::new())
        );
    }

    #[test]
    fn extract_applies_all_collision_and_prefix_modes() {
        for (flags, prefix, needle, expected) in [
            ("EXTR_OVERWRITE", "", "$x;", PhpType::String),
            ("EXTR_SKIP", "", "$x;", PhpType::Int),
            ("EXTR_PREFIX_SAME", ", 'p'", "$p_x;", PhpType::String),
            ("EXTR_PREFIX_ALL", ", 'p'", "$p_y;", PhpType::Bool),
            ("EXTR_PREFIX_INVALID", ", 'p'", "$p_1;", PhpType::String),
            ("EXTR_PREFIX_IF_EXISTS", ", 'p'", "$p_x;", PhpType::String),
            ("EXTR_IF_EXISTS", "", "$x;", PhpType::String),
        ] {
            let text=format!("<?php function f() {{ $x=1; $data=['x'=>'s','y'=>true,'1'=>'digit']; extract($data, {flags}{prefix}); return {needle} }}");
            // bool literals retain their literal type in the native inference.
            let expected = if expected == PhpType::Bool {
                PhpType::True
            } else {
                expected
            };
            assert_eq!(inferred(&text, needle), expected, "{flags}");
        }
        for flags in ["EXTR_IF_EXISTS", "EXTR_PREFIX_IF_EXISTS"] {
            let text =
                format!("<?php function f() {{ extract(['new'=>1],{flags},'p'); return $new; }}");
            assert_eq!(inferred(&text, "$new;"), PhpType::Mixed);
        }
    }

    #[test]
    fn extract_named_arguments_empty_shapes_and_duplicate_keys() {
        let text="<?php function f() { $x=1; extract(prefix:'p', flags:EXTR_PREFIX_ALL, array:['name'=>'s']); return $p_name; }";
        assert_eq!(inferred(text, "$p_name;"), PhpType::String);
        assert_eq!(
            inferred(
                "<?php function f() { $x=1; extract([]); return $x; }",
                "$x;"
            ),
            PhpType::Int
        );
        assert_eq!(
            inferred(
                "<?php function f() { extract(['x'=>1,'x'=>'s'],EXTR_SKIP); return $x; }",
                "$x;"
            ),
            PhpType::String
        );
        assert_eq!(inferred("<?php function f() { $data=['x'=>1]; $data['x']='new'; extract($data); return $x; }","$x;"),PhpType::String);
    }

    #[test]
    fn unknown_extract_and_references_never_leave_false_precise_locals() {
        for text in [
            "<?php function f($data) { $x=1; extract($data); return $x; }",
            "<?php function f($flags) { $x=1; extract(['x'=>'s'],$flags); return $x; }",
            "<?php function f($prefix) { $x=1; extract(['x'=>'s'],EXTR_PREFIX_ALL,$prefix); return $x; }",
            "<?php function f() { $data=['x'=>1]; extract($data,EXTR_REFS); $data['x']='s'; return $x; }",
            "<?php function f() { $data=['x'=>1]; extract($data,EXTR_REFS|EXTR_PREFIX_ALL,'p'); $p_x=2; $data['x']='s'; return $p_x; }",
        ] {assert_eq!(inferred(text,if text.contains("return $p_x") {"$p_x;"} else {"$x;"}),PhpType::Mixed,"{text}");}
        assert_eq!(
            inferred(
                "<?php function f($data) { $x=1; extract($data,EXTR_SKIP); return $x; }",
                "$x;"
            ),
            PhpType::Int
        );
    }

    #[test]
    fn native_helpers_respect_namespaces_aliases_and_user_functions() {
        let text="<?php namespace App; function compact($name): int {return 5;} function f() {$result=compact('x'); return $result;}";
        assert_eq!(inferred(text, "$result;}"), PhpType::Int);
        let text="<?php namespace App; function extract($data): void {} function f() {$x=1; extract(['x'=>'s']); return $x;}";
        assert_eq!(inferred(text, "$x;}"), PhpType::Int);
        let text="<?php namespace App; use function compact as pack; function f() {$x=1; $result=pack('x'); return $result;}";
        assert_eq!(
            inferred(text, "$result;}"),
            PhpType::Shape(vec![("x".into(), PhpType::Int, false)])
        );
        let text="<?php function compact($name): int {return 5;} function f() {$result=compact('x'); return $result;}";
        assert_eq!(inferred(text, "$result;}"), PhpType::Int);
        let text = "<?php namespace App; function f() {\\extract(['x'=>1]); return $x;}";
        assert_eq!(inferred(text, "$x;}"), PhpType::Int);
    }

    #[test]
    fn runtime_stubs_do_not_disable_builtin_symbol_effects() {
        let files = MemorySource::new();
        files.insert("/cache/reference-ide-stubs-12345/standard.php","<?php function extract(array &$array, int $flags=0, string $prefix=''): int {} function compact(...$var_names): array {}");
        let path = Path::new("/project/symbols.php");
        let text = "<?php function f() {extract(['x'=>1]); $result=compact('x'); return $result;}";
        files.insert(path, text);
        let db = PhpDb::new(Arc::new(files));
        assert_eq!(
            type_at(
                &db,
                path,
                TextSize::new(text.find("$result;}").unwrap() as u32)
            )
            .unwrap(),
            PhpType::Shape(vec![("x".into(), PhpType::IntLiteral(1), false)])
        );
    }

    #[test]
    fn compact_name_budget_discards_incomplete_shape_certainty() {
        let args = std::iter::repeat_n("'x'", LIMIT + 1)
            .collect::<Vec<_>>()
            .join(",");
        let text = format!("<?php function f() {{$x=1; $result=compact({args}); return $result;}}");
        assert_eq!(
            inferred(&text, "$result;}"),
            PhpType::array(PhpType::String, PhpType::Mixed)
        );
    }
    #[test]
    fn scalar_names_and_callable_creation_have_no_dynamic_local_effects() {
        assert_eq!(inferred("<?php function f(int $number) { $x=1; $result=compact(['x', $number]); return $result; }", "$result;"),PhpType::Shape(vec![("x".into(),PhpType::Int,false)]));
        assert_eq!(
            inferred(
                "<?php function f() { $x=1; $callback=extract(...); return $x; }",
                "$x;"
            ),
            PhpType::Int
        );
        assert_eq!(
            inferred(
                "<?php function f() { $callback=compact(...); return $callback; }",
                "$callback;"
            ),
            PhpType::named("Closure")
        );
    }
}
