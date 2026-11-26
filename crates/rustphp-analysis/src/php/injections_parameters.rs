//! Source-bound parameter contracts. Native callee locations, never short-name
//! matching, select the declaration whose own imports resolve Language.
use super::*;
use rustphp_core::CancellationToken;
use rustphp_semantic::php::{query, signature, PhpDb, PhpType};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParameterLanguages {
    pub host_source: Arc<str>,
    /// Complete physical literal ranges, tied to the exact host_source bytes.
    pub languages: HashMap<TextRange, String>,
}
impl ParameterLanguages {
    /// These facts carried over to `source`, an edit of `host_source`: the
    /// literals before and after the one changed region keep their languages
    /// (shifted by the edit); literals overlapping it are dropped. Lets the
    /// editor keep contract-driven injections while typing until the
    /// background resolution for the new text arrives, instead of resolving
    /// the whole file on the UI thread per keystroke. None without facts.
    pub fn carried_over(&self, source: &str) -> Option<ParameterLanguages> {
        let old = self.host_source.as_ref();
        if old.is_empty() {
            return None;
        }
        let (old_bytes, new_bytes) = (old.as_bytes(), source.as_bytes());
        let mut prefix = old_bytes
            .iter()
            .zip(new_bytes)
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(prefix) || !source.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let limit = old.len().min(source.len()) - prefix;
        let mut suffix = old_bytes
            .iter()
            .rev()
            .zip(new_bytes.iter().rev())
            .take(limit)
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(old.len() - suffix)
            || !source.is_char_boundary(source.len() - suffix)
        {
            suffix -= 1;
        }
        let old_end = (old.len() - suffix) as u32;
        let shift = source.len() as i64 - old.len() as i64;
        let languages = self
            .languages
            .iter()
            .filter_map(|(range, language)| {
                if usize::from(range.end()) <= prefix {
                    Some((*range, language.clone()))
                } else if u32::from(range.start()) >= old_end {
                    let start = (i64::from(u32::from(range.start())) + shift) as u32;
                    let end = (i64::from(u32::from(range.end())) + shift) as u32;
                    Some((TextRange::new(start.into(), end.into()), language.clone()))
                } else {
                    None
                }
            })
            .collect();
        Some(ParameterLanguages {
            host_source: Arc::from(source),
            languages,
        })
    }
}

fn unwrap(mut node: PhpSyntaxNode) -> PhpSyntaxNode {
    while kind(&node) == Some(N::ParenExpr) {
        let Some(child) = node.first_child() else {
            break;
        };
        node = child;
    }
    node
}
fn annotation(root: &PhpSyntaxNode, param: &ast::Param) -> Option<&'static str> {
    let names = NameContext::at(root, param.syntax().text_range().start());
    let mut found = None;
    let mut count = 0;
    for group in param.attributes() {
        for attr in group.attributes() {
            if !attr.name().is_some_and(|n| {
                rustphp_core::php_names::is_stub_attribute(
                    &names.resolve_class_name(&compact_text(n.syntax())),
                    "Language",
                )
            }) {
                continue;
            }
            count += 1;
            // reference-vendor/reference-ide-attributes Language::__construct($languageName).
            // Unknown arguments are not a licence to invent a virtual prefix.
            let args = attr.args()?.args().collect::<Vec<_>>();
            if args.len() != 1
                || args[0].is_spread()
                || args[0].name().is_some_and(|n| n.name() != "languageName")
            {
                return None;
            }
            let value = args[0].value()?;
            if kind(value.syntax()) != Some(N::Literal) {
                return None;
            }
            let text = value.syntax().text().to_string();
            if !text.starts_with(['\'', '"']) {
                return None;
            }
            let source = root.text().to_string();
            let literal = literal_of(value.syntax(), &source)?;
            if !literal.interpolations.is_empty() {
                return None;
            }
            let injection = PhpInjection {
                literal: literal.literal,
                content: literal.content,
                language: String::new(),
                verbose: false,
                interpolations: Vec::new(),
                kind: literal.kind,
                heredoc_indent: literal.heredoc_indent,
            };
            found = language_name(&decode_runtime(&source, &injection).ok()?.text);
        }
    }
    (count == 1).then_some(found).flatten()
}
fn closure_target(call: &PhpSyntaxNode) -> Option<ast::FunctionLike> {
    if kind(call) != Some(N::FuncCall) {
        return None;
    }
    let receiver = unwrap(call.first_child()?);
    if matches!(kind(&receiver), Some(N::Closure | N::ArrowFunction)) {
        return ast::FunctionLike::cast(receiver);
    }
    if kind(&receiver) != Some(N::Variable) {
        return None;
    }
    let name = compact_text(&receiver);
    let block = call
        .ancestors()
        .find(|n| matches!(kind(n), Some(N::Block | N::SourceFile)))?;
    let assignments = block
        .children()
        .filter(|n| kind(n) == Some(N::ExprStmt))
        .filter_map(|s| s.children().find(|n| kind(n) == Some(N::AssignExpr)))
        .filter(|a| a.text_range().end() <= call.text_range().start())
        .filter(|a| {
            a.first_child()
                .is_some_and(|lhs| kind(&lhs) == Some(N::Variable) && compact_text(&lhs) == name)
        })
        .collect::<Vec<_>>();
    if assignments.len() != 1 {
        return None;
    }
    let assign = &assignments[0];
    // Exact plain assignment, no reference binding or compound assignment.
    if !ast::significant_tokens(assign).any(|t| t.kind().token() == Some(T::Eq))
        || ast::significant_tokens(assign).any(|t| {
            matches!(
                t.kind().token(),
                Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
            )
        })
    {
        return None;
    }
    // No intervening use can pass/capture/alias the closure by reference. No
    // conditional writes are admitted; call must be a direct statement here.
    let statement = call
        .ancestors()
        .find(|n| n.parent().as_ref() == Some(&block))?;
    if kind(&statement) != Some(N::ExprStmt) {
        return None;
    }
    let uses = block
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|t| {
            t.kind().token() == Some(T::Variable)
                && t.text() == name
                && t.text_range().start() >= assign.text_range().end()
                && t.text_range().start() <= receiver.text_range().start()
        })
        .count();
    if uses != 1 {
        return None;
    }
    let value = unwrap(assign.children().nth(1)?);
    matches!(kind(&value), Some(N::Closure | N::ArrowFunction))
        .then(|| ast::FunctionLike::cast(value))
        .flatten()
}
fn declaration(
    db: &PhpDb,
    call: &PhpSyntaxNode,
    unit: &query::Unit,
) -> Option<(PhpSyntaxNode, ast::FunctionLike)> {
    if let Some(closure) = closure_target(call) {
        let root = closure.syntax().ancestors().last()?;
        return Some((root, closure));
    }
    let receiver = call.first_child()?;
    if matches!(kind(call), Some(N::MethodCall | N::NullsafeMethodCall))
        || (matches!(kind(call), Some(N::StaticCall | N::FuncCall))
            && kind(&receiver) != Some(N::Name))
    {
        let ty = unit.types.type_of(&receiver)?;
        let members = ty
            .members()
            .into_iter()
            .filter(|t| !matches!(t, PhpType::Null))
            .collect::<Vec<_>>();
        if members.len() != 1
            || members[0].class_names().len() != 1
            || !matches!(
                members[0],
                PhpType::Named { .. } | PhpType::AnonymousClass(_)
            )
        {
            return None;
        }
    }
    let callee = signature::callee_of(db, unit, call)?;
    let location = callee.location?;
    let parse = db.parse(&location.path)?;
    if !parse.errors().is_empty() {
        return None;
    }
    let root = parse.syntax_node();
    let mut functions = root
        .descendants()
        .filter_map(ast::FunctionLike::cast)
        .filter(|f| {
            f.name()
                .is_some_and(|name| name.syntax().text_range() == location.range)
        });
    let function = functions.next()?;
    if functions.next().is_some() {
        return None;
    }
    let model = db.file_model(&location.path)?;
    if let Some(decl) = model
        .functions
        .iter()
        .find(|f| f.location.range == location.range)
    {
        if db
            .source()
            .function_files(&decl.fqn)
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1
        {
            return None;
        }
    }
    if let Some(owner) = model
        .classes
        .iter()
        .find(|c| c.methods.iter().any(|m| m.location.range == location.range))
    {
        if db
            .class_declaration_files(&owner.fqn)
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1
        {
            return None;
        }
    }
    Some((root, function))
}
/// Resolve actual direct literals only. Spreads, ambiguous virtual/union targets,
/// partial calls and unknown higher-order callback provenance yield no fact.
pub fn resolve_parameter_languages(
    db: &PhpDb,
    path: &Path,
    source: &str,
    cancel: &CancellationToken,
) -> ParameterLanguages {
    let mut out = ParameterLanguages {
        host_source: Arc::from(source),
        languages: HashMap::new(),
    };
    if source.len() > MAX_SOURCE
        || cancel.is_cancelled()
        || db.text(path).as_deref() != Some(source)
    {
        return out;
    }
    let parse = rustphp_syntax::php::parse(source);
    if !parse.errors().is_empty() {
        return out;
    }
    let root = parse.syntax_node();
    let mut calls = 0;
    let mut units = HashMap::new();
    for call in root.descendants().filter(|n| {
        matches!(
            kind(n),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr)
        )
    }) {
        if cancel.is_cancelled() {
            out.languages.clear();
            return out;
        }
        calls += 1;
        if calls > 256 {
            break;
        }
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            continue;
        };
        if list.is_first_class_callable() || list.is_partial_application() {
            continue;
        }
        let args = list.args().collect::<Vec<_>>();
        if args.len() > 256 || args.iter().any(|a| a.is_spread()) {
            continue;
        }
        let named_unit = call
            .ancestors()
            .take_while(|node| {
                kind(node) != Some(N::AnonymousClass)
                    || !node
                        .children()
                        .find(|child| kind(child) == Some(N::MemberList))
                        .is_some_and(|body| body.text_range().contains_range(call.text_range()))
            })
            .filter(|n| {
                matches!(
                    kind(n),
                    Some(N::FunctionDecl | N::MethodDecl | N::PropertyHook)
                )
            })
            .last();
        let range = named_unit
            .as_ref()
            .map_or(root.text_range(), |node| node.text_range());
        let namespace_start = if named_unit.is_some() {
            0
        } else {
            root.descendants()
                .filter(|node| {
                    kind(node) == Some(N::NamespaceDecl)
                        && node.text_range().start() <= call.text_range().start()
                })
                .map(|node| u32::from(node.text_range().start()))
                .max()
                .unwrap_or(0)
        };
        let key = (
            u32::from(range.start()),
            u32::from(range.end()),
            namespace_start,
            NameContext::at(&root, call.text_range().start()).namespace,
        );
        let unit = units
            .entry(key)
            .or_insert_with(|| query::unit_at(db, path, &root, call.text_range().start()));
        let Some((decl_root, function)) = declaration(db, &call, unit) else {
            continue;
        };
        let params = function.params().collect::<Vec<_>>();
        if params.len() > 256 {
            continue;
        }
        let mut bound = std::collections::HashSet::new();
        let mut positional = 0;
        let mut named = false;
        let mut named_keys = std::collections::HashSet::new();
        let mut facts = Vec::new();
        let mut valid = true;
        for arg in args {
            let index = if let Some(name) = arg.name() {
                named = true;
                if !named_keys.insert(name.name()) {
                    valid = false;
                    break;
                }
                params
                    .iter()
                    .position(|p| p.name().as_deref() == Some(name.name().as_str()))
                    .or_else(|| {
                        params
                            .last()
                            .is_some_and(|p| p.is_variadic())
                            .then_some(params.len().saturating_sub(1))
                    })
            } else if named {
                None
            } else {
                let index = positional;
                positional += 1;
                if index < params.len() {
                    Some(index)
                } else {
                    params
                        .last()
                        .is_some_and(|p| p.is_variadic())
                        .then_some(params.len().saturating_sub(1))
                }
            };
            let Some(index) = index else {
                valid = false;
                break;
            };
            if !params[index].is_variadic() && !bound.insert(index) {
                valid = false;
                break;
            }
            let Some(value) = arg.value() else {
                valid = false;
                break;
            };
            let value = unwrap(value.syntax().clone());
            if let Some(language) = annotation(&decl_root, &params[index]) {
                if let Some(literal) = literal_of(&value, source) {
                    facts.push((literal.literal, language.to_owned()));
                }
            }
        }
        if valid {
            out.languages.extend(facts);
        }
        if out.languages.len() >= MAX_INJECTIONS {
            break;
        }
    }
    out
}

#[cfg(test)]
mod carried_over_tests {
    use super::*;

    #[test]
    fn facts_survive_an_edit_outside_their_literals_and_drop_inside() {
        let old = "<?php q('SELECT 1'); $x = 1; q('SELECT 2');";
        let at = |needle: &str| {
            let start = old.find(needle).unwrap() as u32;
            TextRange::new(start.into(), (start + needle.len() as u32).into())
        };
        let (first, second) = (at("'SELECT 1'"), at("'SELECT 2'"));
        assert_eq!(&old[first], "'SELECT 1'");
        assert_eq!(&old[second], "'SELECT 2'");
        let facts = ParameterLanguages {
            host_source: Arc::from(old),
            languages: [(first, "SQL".to_string()), (second, "SQL".to_string())].into(),
        };
        // Typing between the literals shifts the later one.
        let typed = old.replacen("$x = 1;", "$x = 12;", 1);
        let carried = facts.carried_over(&typed).unwrap();
        assert_eq!(carried.host_source.as_ref(), typed);
        let mut ranges: Vec<_> = carried.languages.keys().copied().collect();
        ranges.sort_by_key(|range| range.start());
        assert_eq!(&typed[ranges[0]], "'SELECT 1'");
        assert_eq!(&typed[ranges[1]], "'SELECT 2'");
        // Editing inside a literal drops only that literal's fact.
        let inside = old.replacen("SELECT 2", "SELECT 22", 1);
        let carried = facts.carried_over(&inside).unwrap();
        assert_eq!(carried.languages.len(), 1);
        assert!(carried.languages.contains_key(&first));
        // No facts yet: nothing to carry.
        assert!(ParameterLanguages::default().carried_over(old).is_none());
    }
}
