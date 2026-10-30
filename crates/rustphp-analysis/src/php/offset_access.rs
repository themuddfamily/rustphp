//! Offset proofs use the live collection facts, not a parallel array model.
//! PHP contracts: language.types.array.php and language.types.string.php,
//! especially byte indexing, integer-like string offsets and PHP 7.1 negatives.
use super::*;
use rustphp_semantic::php::types::{array_key, scalar_compatible, ArrayListness};
use rustphp_syntax::php::PhpTokenKind as T;
#[cfg(test)]
#[path = "offset_access_tests.rs"]
mod tests;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Read,
    Write,
    ReadWrite,
    Probe,
    Reference,
    UnknownArgument,
    Unset,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presence {
    Present,
    Maybe,
    Absent,
    Unknown,
}

fn strip(mut n: PhpSyntaxNode) -> PhpSyntaxNode {
    while kind(&n) == Some(N::ParenExpr) {
        let Some(next) = n.first_child() else { break };
        n = next;
    }
    n
}
fn op(n: &PhpSyntaxNode) -> String {
    ast::significant_tokens(n)
        .next()
        .map(|t| t.text().to_string())
        .unwrap_or_default()
}
/// Offset expressions used as another offset's *key* remain reads. Only the
/// receiver path of a write/probe gets PHP's autovivifying/quiet behavior.
fn usage(cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> Use {
    let mut child = node.clone();
    let mut construction = false;
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::ParenExpr) => {}
            Some(N::ArrayDimFetch) if parent.first_child().as_ref() == Some(&child) => {}
            Some(N::ArrayItem)
                if ast::ArrayItem::cast(parent.clone())
                    .and_then(|a| a.value())
                    .is_some_and(|v| v.syntax() == &child) => {}
            Some(N::ArrayExpr | N::ListExpr) => construction = true,
            Some(N::IssetExpr | N::EmptyExpr) => return Use::Probe,
            Some(N::UnsetStmt) => return Use::Unset,
            Some(N::AssignExpr) => {
                let Some(a) = ast::AssignExpr::cast(parent) else {
                    return Use::Read;
                };
                if a.target().is_some_and(|e| e.syntax() == &child) {
                    return if matches!(
                        a.op().map(|o| o.text().to_string()).as_deref(),
                        Some("=" | "??=")
                    ) {
                        Use::Write
                    } else {
                        Use::ReadWrite
                    };
                }
                return if a.by_ref() && !construction {
                    Use::Reference
                } else {
                    Use::Read
                };
            }
            Some(N::BinaryExpr)
                if op(&parent) == "??" && parent.first_child().as_ref() == Some(&child) =>
            {
                return Use::Probe
            }
            Some(N::PrefixExpr | N::PostfixExpr)
                if ast::significant_tokens(&parent)
                    .any(|t| matches!(t.kind().token(), Some(T::Inc | T::Dec))) =>
            {
                return Use::ReadWrite
            }
            Some(N::Arg) => {
                if construction {
                    return Use::Read;
                }
                let Some(list) = parent.parent() else {
                    return Use::Read;
                };
                let Some(call) = list.parent() else {
                    return Use::Read;
                };
                if matches!(kind(&call), Some(N::IssetExpr | N::EmptyExpr)) {
                    return Use::Probe;
                }
                // unset uses the same ArgList/Arg wrappers as calls, but is
                // a language operation with a known offset contract.
                if kind(&call) == Some(N::UnsetStmt) {
                    return Use::Unset;
                }
                // Binding an unknown callable argument might create a missing
                // element by reference; do not invent a by-value contract.
                let Some(callee) = cx.callee(&call) else {
                    return Use::UnknownArgument;
                };
                let Some(sig) = cx.signature(&callee.location) else {
                    return Use::UnknownArgument;
                };
                let Some(arg) = ast::Arg::cast(parent.clone()) else {
                    return Use::Read;
                };
                if arg.name().is_none()
                    && list
                        .children()
                        .filter_map(ast::Arg::cast)
                        .any(|a| a.is_spread())
                {
                    return Use::UnknownArgument;
                }
                let index = if let Some(name) = arg.name() {
                    sig.params.iter().position(|p| p.name == name.name())
                } else {
                    list.children().position(|n| n == parent)
                };
                return if index
                    .and_then(|i| {
                        sig.params
                            .get(i)
                            .or_else(|| sig.params.last().filter(|p| p.variadic))
                    })
                    .is_some_and(|p| p.by_ref)
                {
                    Use::Reference
                } else {
                    Use::Read
                };
            }
            Some(N::ForeachStmt) => {
                return if parent
                    .children()
                    .find(|n| ast::Expr::can_cast(n.kind()))
                    .as_ref()
                    == Some(&child)
                {
                    Use::Read
                } else {
                    Use::Write
                }
            }
            _ => return Use::Read,
        }
        child = parent;
    }
    Use::Read
}
fn presence(base: &PhpType, key: &str) -> Presence {
    let Some(facts) = base.collection_view() else {
        return Presence::Unknown;
    };
    if let Some(fields) = facts.array.shape_fields() {
        if let Some((_, _, optional)) = fields.iter().find(|(k, _, _)| k == key) {
            return if *optional && !(facts.tail.is_none() && facts.min_len >= fields.len() as u64) {
                Presence::Maybe
            } else {
                Presence::Present
            };
        }
        if let Some((tail, _)) = &facts.tail {
            let keyty = rustphp_semantic::php::types::shape_key(key);
            return if scalar_compatible(&keyty, tail) == Some(false) {
                Presence::Absent
            } else {
                Presence::Unknown
            };
        }
        return Presence::Absent;
    }
    if facts.max_len == Some(0) {
        return Presence::Absent;
    }
    if facts.list == ArrayListness::List {
        let Ok(n) = key.parse::<i64>() else {
            return Presence::Absent;
        };
        if n < 0 || n.to_string() != key {
            return Presence::Absent;
        }
        let n = n as u64;
        if n < facts.min_len {
            return Presence::Present;
        }
        if facts.max_len.is_some_and(|m| n >= m) {
            return Presence::Absent;
        }
    }
    Presence::Unknown
}
fn merge_presence(items: impl IntoIterator<Item = Presence>) -> Presence {
    let mut seen = false;
    let (mut present, mut missing) = (false, false);
    for p in items {
        seen = true;
        match p {
            Presence::Unknown => return Presence::Unknown,
            Presence::Present => present = true,
            Presence::Maybe => {
                present = true;
                missing = true
            }
            Presence::Absent => missing = true,
        }
    }
    if !seen {
        Presence::Unknown
    } else if missing {
        if present {
            Presence::Maybe
        } else {
            Presence::Absent
        }
    } else {
        Presence::Present
    }
}
/// Syntactic identities only for stable, local paths. Calls/dynamic properties
/// cannot establish that a later expression reads the same receiver/key.
fn place(n: &PhpSyntaxNode) -> Option<String> {
    let n = strip(n.clone());
    match kind(&n) {
        Some(N::Variable) => Some(n.text().to_string().trim().to_string()),
        Some(N::PropertyFetch) => {
            let fetch = ast::PropertyFetch::cast(n)?;
            Some(format!(
                "{}->{}",
                place(fetch.object()?.syntax())?,
                fetch.name()?.name()
            ))
        }
        Some(N::ArrayDimFetch) => {
            let mut children = n.children();
            let base = place(&children.next()?)?;
            let key = children.next()?;
            if kind(&key) == Some(N::PrefixExpr) {
                let raw = key.text().to_string().replace(' ', "");
                if let Some(n) = rustphp_semantic::php::types::parse_integer(&raw) {
                    return Some(format!("{base}[{:?}]", n.to_string()));
                }
            }
            if kind(&key) == Some(N::Variable) {
                return Some(format!("{base}[dynamic:{}]", key.text()));
            }
            let value =
                ast::Expr::cast(key).map(|e| rustphp_semantic::php::model::literal_type(&e))?;
            Some(format!("{base}[{:?}]", array_key(&value)?))
        }
        _ => None,
    }
}
fn same_place(a: &PhpSyntaxNode, b: &PhpSyntaxNode) -> bool {
    place(a).is_some_and(|a| place(b).as_ref() == Some(&a))
}
fn same_access(cx: &mut Cx<'_>, a: &PhpSyntaxNode, b: &PhpSyntaxNode) -> bool {
    if same_place(a, b) {
        return true;
    }
    let (a, b) = (strip(a.clone()), strip(b.clone()));
    if kind(&a) != Some(N::ArrayDimFetch) || kind(&b) != Some(N::ArrayDimFetch) {
        return false;
    }
    let mut ac = a.children();
    let mut bc = b.children();
    let (Some(ab), Some(ak), Some(bb), Some(bk)) = (ac.next(), ac.next(), bc.next(), bc.next())
    else {
        return false;
    };
    if !same_place(&ab, &bb) {
        return false;
    }
    let a = cx.type_of(&ak).and_then(|t| array_key(&t));
    let b = cx.type_of(&bk).and_then(|t| array_key(&t));
    a.is_some() && a == b
}
fn guard(cx: &mut Cx<'_>, condition: &PhpSyntaxNode, truth: bool, access: &PhpSyntaxNode) -> bool {
    let c = strip(condition.clone());
    match kind(&c) {
        Some(N::PrefixExpr) if op(&c) == "!" => {
            return c
                .first_child()
                .is_some_and(|n| guard(cx, &n, !truth, access))
        }
        Some(N::IssetExpr) if truth => {
            return c.children().find_map(ast::ArgList::cast).is_some_and(|l| {
                l.args().any(|a| {
                    a.value()
                        .is_some_and(|e| same_access(cx, e.syntax(), access))
                })
            })
        }
        Some(N::EmptyExpr) if !truth => {
            return c.children().find_map(ast::ArgList::cast).is_some_and(|l| {
                l.args().any(|a| {
                    a.value()
                        .is_some_and(|e| same_access(cx, e.syntax(), access))
                })
            })
        }
        Some(N::FuncCall) if truth => {
            let Some(call) = ast::FuncCall::cast(c.clone()) else {
                return false;
            };
            let Some(name) = call.name() else {
                return false;
            };
            let candidates = cx
                .names(&c)
                .resolve_function_or_constant(&name.text_name(), NameRole::Function);
            let fqn = candidates
                .iter()
                .find(|n| cx.db.function(n).is_some())
                .or_else(|| candidates.last());
            if !fqn.is_some_and(|n| {
                matches!(
                    n.to_ascii_lowercase().as_str(),
                    "array_key_exists" | "key_exists"
                )
            }) {
                return false;
            }
            let mut args: Vec<Option<ast::Expr>> = vec![None, None];
            let mut next = 0;
            let Some(list) = call.args() else {
                return false;
            };
            for arg in list.args() {
                if arg.is_spread() {
                    return false;
                }
                let index = if let Some(name) = arg.name() {
                    match name.name().as_str() {
                        "key" => 0,
                        "array" => 1,
                        _ => return false,
                    }
                } else {
                    let n = next;
                    next += 1;
                    n
                };
                if index >= 2 || args[index].is_some() {
                    return false;
                }
                args[index] = arg.value();
            }
            let (Some(k), Some(base)) = (args[0].as_ref(), args[1].as_ref()) else {
                return false;
            };
            let mut parts = access.children();
            let (Some(want_base), Some(want_key)) = (parts.next(), parts.next()) else {
                return false;
            };
            if !same_place(base.syntax(), &want_base) {
                return false;
            }
            let a = cx.type_of(k.syntax()).and_then(|t| array_key(&t));
            let b = cx.type_of(&want_key).and_then(|t| array_key(&t));
            return a.is_some() && a == b || same_place(k.syntax(), &want_key);
        }
        Some(N::BinaryExpr) => {
            let parts: Vec<_> = c.children().collect();
            if parts.len() != 2 {
                return false;
            }
            let operation = op(&c);
            if matches!(operation.as_str(), "===" | "==" | "!==" | "!=") {
                for (value, other) in [(&parts[0], &parts[1]), (&parts[1], &parts[0])] {
                    let text = value.text().to_string();
                    if matches!(text.trim().to_ascii_lowercase().as_str(), "true" | "false") {
                        let expected = text.trim().eq_ignore_ascii_case("true");
                        let equal = matches!(operation.as_str(), "===" | "==");
                        return guard(cx, other, (truth == equal) == expected, access);
                    }
                }
            }
            return match (operation.as_str(), truth) {
                ("&&" | "and", true) | ("||" | "or", false) => {
                    guard(cx, &parts[0], truth, access) || guard(cx, &parts[1], truth, access)
                }
                ("||" | "or", true) | ("&&" | "and", false) => {
                    guard(cx, &parts[0], truth, access) && guard(cx, &parts[1], truth, access)
                }
                _ => false,
            };
        }
        _ => {}
    }
    false
}
fn presence_guarded(cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> bool {
    let mut child = node.clone();
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction) => break,
            Some(N::BinaryExpr) => {
                let parts: Vec<_> = parent.children().collect();
                if parts.get(1) == Some(&child) {
                    let truth = match op(&parent).as_str() {
                        "&&" | "and" => Some(true),
                        "||" | "or" => Some(false),
                        _ => None,
                    };
                    if truth.is_some_and(|truth| guard(cx, &parts[0], truth, node)) {
                        return true;
                    }
                }
            }
            Some(N::IfStmt | N::ElseIfClause) => {
                let parts: Vec<_> = parent.children().collect();
                let Some(condition) = parts.iter().find(|n| ast::Expr::can_cast(n.kind())) else {
                    continue;
                };
                let branch = parts.iter().position(|n| n == &child);
                let cond = parts.iter().position(|n| n == condition).unwrap();
                if branch == Some(cond + 1) && guard(cx, condition, true, node) {
                    return true;
                }
                if kind(&child) == Some(N::ElseClause) && guard(cx, condition, false, node) {
                    return true;
                }
            }
            Some(N::TernaryExpr) => {
                let parts: Vec<_> = parent.children().collect();
                if parts.len() == 3
                    && (parts.get(1) == Some(&child) && guard(cx, &parts[0], true, node)
                        || parts.get(2) == Some(&child) && guard(cx, &parts[0], false, node))
                {
                    return true;
                }
            }
            _ => {}
        }
        child = parent;
    }
    preceding_guard(cx, node)
}
fn always_exits(node: &PhpSyntaxNode) -> bool {
    let n = if matches!(kind(node), Some(N::Block | N::ElseClause)) {
        node.children().last().unwrap_or_else(|| node.clone())
    } else {
        node.clone()
    };
    if matches!(kind(&n), Some(N::ReturnStmt | N::ThrowExpr)) {
        return true;
    }
    if kind(&n) == Some(N::ExprStmt)
        && n.first_child()
            .is_some_and(|c| kind(&c) == Some(N::ThrowExpr))
    {
        return true;
    }
    kind(&n) == Some(N::Block) && n.children().last().is_some_and(|c| always_exits(&c))
}
fn preceding_guard(cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> bool {
    let Some(container) = node
        .ancestors()
        .find(|n| matches!(kind(n), Some(N::Block | N::SourceFile)))
    else {
        return false;
    };
    let statements: Vec<_> = container
        .children()
        .take_while(|n| !n.text_range().contains_range(node.text_range()))
        .collect();
    let base = node.first_child().and_then(|n| place(&n));
    let Some(base) = base else { return false };
    let root = base.split('[').next().unwrap_or(&base);
    for previous in statements.iter().rev() {
        if kind(previous) == Some(N::IfStmt) {
            let parts: Vec<_> = previous.children().collect();
            let Some(condition) = parts.iter().find(|n| ast::Expr::can_cast(n.kind())) else {
                continue;
            };
            let at = parts.iter().position(|n| n == condition).unwrap();
            if parts.len() == at + 2
                && always_exits(&parts[at + 1])
                && guard(cx, condition, false, node)
            {
                return true;
            }
            if let Some(other) = parts.iter().find(|n| kind(n) == Some(N::ElseClause)) {
                if always_exits(other) && guard(cx, condition, true, node) {
                    return true;
                }
            }
        }
        // A later write or alias-capable call invalidates a previous membership
        // check. Read-only intervening statements do not invalidate it.
        if previous.descendants().any(|n| match kind(&n) {
            Some(N::AssignExpr) => n
                .first_child()
                .and_then(|n| place(&n))
                .is_some_and(|p| p == root || p.starts_with(&format!("{root}["))),
            Some(N::UnsetStmt) => n.text().to_string().contains(root),
            Some(N::FuncCall | N::MethodCall | N::StaticCall | N::NewExpr) => n
                .descendants()
                .any(|n| kind(&n) == Some(N::Variable) && n.text().to_string().trim() == root),
            _ => false,
        }) {
            return false;
        }
    }
    false
}
/// The inference type of a string receiver may retain a literal after an
/// in-place byte write. Such a write can extend its length: do not use that
/// stale literal length as a bounds proof. A later whole-value assignment
/// establishes a fresh value again. No independent string/array flow model.
fn string_bounds_valid(cx: &mut Cx<'_>, base: &PhpSyntaxNode, access: &PhpSyntaxNode) -> bool {
    let Some(identity) = place(base) else {
        return true;
    };
    let root_name = identity.split('[').next().unwrap_or(&identity);
    let Some(scope) = access.ancestors().find(|n| {
        matches!(
            kind(n),
            Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction | N::SourceFile)
        )
    }) else {
        return false;
    };
    let mut nodes: Vec<_> = own_descendants(&scope)
        .filter(|n| n.text_range().end() <= access.text_range().start())
        .collect();
    nodes.sort_by_key(|n| n.text_range().end());
    let mut valid = true;
    for n in nodes {
        if kind(&n) == Some(N::AssignExpr) {
            if let Some(a) = ast::AssignExpr::cast(n.clone()) {
                if let Some(target) = a.target().and_then(|e| place(e.syntax())) {
                    if target == identity && a.op().is_some_and(|o| o.text() == "=") {
                        valid = !a.by_ref();
                    } else if target == root_name || target.starts_with(&format!("{root_name}[")) {
                        valid = false
                    }
                }
                if a.by_ref()
                    && a.value()
                        .and_then(|e| place(e.syntax()))
                        .is_some_and(|p| p == identity || p == root_name)
                {
                    valid = false
                }
            }
        }
        if kind(&n) == Some(N::Variable)
            && n.text().to_string().trim() == root_name
            && matches!(usage(cx, &n), Use::Reference | Use::UnknownArgument)
        {
            valid = false
        }
    }
    valid
}
fn string_index(key: &PhpType, level: Option<(u8, u8)>) -> Result<Option<i64>, ()> {
    match key {
        PhpType::IntLiteral(n) => Ok(i32::try_from(*n).ok().map(i64::from)),
        PhpType::Int | PhpType::IntRange { .. } => Ok(None),
        PhpType::StringLiteral(value) => {
            let leading = value.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
            let number = leading.trim_end_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
            if number.len() != leading.len() && level.is_some_and(|v| v < (8, 0)) {
                return Err(());
            }
            let digits = number.strip_prefix(['+', '-']).unwrap_or(number);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(());
            }
            // Integer overflow depends on PHP's native word size. Leave that
            // case unknown rather than silently assuming a 64-bit interpreter.
            Ok(number.parse::<i32>().ok().map(i64::from))
        }
        PhpType::Array { .. }
        | PhpType::Shape(_)
        | PhpType::Collection(_)
        | PhpType::Object
        | PhpType::ObjectShape(_)
        | PhpType::Named { .. }
        | PhpType::EnumCase { .. }
        | PhpType::Resource
        | PhpType::Float
        | PhpType::FloatLiteral(_)
        | PhpType::Bool
        | PhpType::True
        | PhpType::False
        | PhpType::Null => Err(()),
        _ => Ok(None),
    }
}
impl Cx<'_> {
    pub(super) fn offset_access(&mut self, node: &PhpSyntaxNode) {
        let mut children = node.children();
        let Some(base) = children.next() else { return };
        let key = children.next();
        let use_ = usage(self, node);
        if use_ == Use::Probe {
            return;
        }
        let receiver = self
            .types(node)
            .offset_receivers
            .get(&node.text_range())
            .cloned();
        let Some(base_ty) = receiver.or_else(|| self.type_of(&base)) else {
            return;
        };
        let base_members = base_ty.members();
        if base_members.is_empty() {
            return;
        }
        let strings = base_members.iter().all(|m| {
            matches!(
                m,
                PhpType::String
                    | PhpType::StringLiteral(_)
                    | PhpType::NonEmptyString
                    | PhpType::NonFalsyString
            )
        });
        if strings {
            if use_ == Use::UnknownArgument {
                return;
            }
            let at = key
                .as_ref()
                .map_or(node.text_range(), PhpSyntaxNode::text_range);
            if matches!(use_, Use::Unset | Use::Reference | Use::ReadWrite) {
                let operation = match use_ {
                    Use::Unset => "unset",
                    Use::Reference => "create a reference to",
                    _ => "use a compound assignment or increment on",
                };
                self.problem(
                    STRING_OFFSET,
                    at,
                    format!("Cannot {operation} a string offset"),
                );
                return;
            }
            if use_ == Use::Write
                && node.parent().is_some_and(|p| {
                    kind(&p) == Some(N::ArrayDimFetch) && p.first_child().as_ref() == Some(node)
                })
            {
                self.problem(
                    STRING_OFFSET,
                    at,
                    "Cannot modify a string offset through a nested array offset".into(),
                );
                return;
            }
            let Some(key) = key else {
                if self.options.level.is_none_or(|v| v >= (7, 1))
                    || base_members.iter().all(|m| {
                        matches!(m,PhpType::StringLiteral(s)if !s.is_empty())
                            || matches!(m, PhpType::NonEmptyString | PhpType::NonFalsyString)
                    })
                {
                    self.problem(
                        STRING_OFFSET,
                        at,
                        "Cannot append to a string using []".into(),
                    )
                }
                return;
            };
            let Some(key_ty) = self.type_of(&key) else {
                return;
            };
            let keys = key_ty.members();
            if keys.is_empty() {
                return;
            }
            if keys
                .iter()
                .all(|k| string_index(k, self.options.level).is_err())
            {
                self.problem(
                    STRING_OFFSET,
                    key.text_range(),
                    format!("Illegal string offset type '{}'", show(&key_ty)),
                );
                return;
            }
            let indices = keys
                .iter()
                .map(|k| string_index(k, self.options.level).ok().flatten())
                .collect::<Option<Vec<_>>>();
            let Some(indices) = indices else { return };
            if self.options.level.is_some_and(|v| v < (7, 1)) && indices.iter().all(|i| *i < 0) {
                self.problem(
                    STRING_OFFSET,
                    key.text_range(),
                    "Negative string offsets require PHP 7.1".into(),
                );
                return;
            }
            if !string_bounds_valid(self, &base, node) {
                return;
            }
            let all_out = base_members.iter().all(|base| {
                if let PhpType::StringLiteral(s) = base {
                    indices.iter().all(|i| {
                        if *i < 0 {
                            (*i as i128) < -(s.len() as i128)
                        } else {
                            use_ == Use::Read && (*i as u128) >= s.len() as u128
                        }
                    })
                } else {
                    false
                }
            });
            if all_out {
                self.problem(
                    STRING_OFFSET,
                    key.text_range(),
                    format!(
                        "String offset '{}' is outside the known byte length",
                        key.text()
                    ),
                )
            }
            return;
        }
        if !matches!(use_, Use::Read | Use::ReadWrite) {
            return;
        }
        let Some(key) = key else { return };
        let Some(key_ty) = self.type_of(&key) else {
            return;
        };
        let keys = key_ty.members();
        if keys.is_empty() || keys.len() > 16 {
            return;
        }
        let Some(keys) = keys
            .iter()
            .map(|key| array_key(key))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let result = merge_presence(
            base_members
                .iter()
                .flat_map(|base| keys.iter().map(move |key| presence(base, key))),
        );
        if matches!(result, Presence::Absent | Presence::Maybe) && !presence_guarded(self, node) {
            let (code, qualifier) = if result == Presence::Absent {
                (UNDEFINED_OFFSET, "is not defined")
            } else {
                (POSSIBLY_UNDEFINED_OFFSET, "may not be defined")
            };
            self.problem(
                code,
                key.text_range(),
                format!("Array offset '{}' {qualifier}", key.text()),
            );
        }
    }
}
