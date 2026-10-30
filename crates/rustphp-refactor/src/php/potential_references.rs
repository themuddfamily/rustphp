//! Read-only, explicitly uncertain usages. Never used by a refactoring planner.
use super::*;
use rustphp_core::CancellationToken;
use rustphp_semantic::php::{query, PhpDb};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PotentialReason {
    UnresolvedReceiver,
    AmbiguousReceiver,
    UnresolvedCallable,
    DynamicMethodName,
}
impl PotentialReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::UnresolvedReceiver => "Unresolved receiver",
            Self::AmbiguousReceiver => "Ambiguous receiver",
            Self::UnresolvedCallable => "Unresolved callable",
            Self::DynamicMethodName => "Dynamic method name",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PotentialOccurrence {
    pub path: PathBuf,
    pub range: TextRange,
    pub kind: OccurrenceKind,
    pub reason: PotentialReason,
}
#[derive(Clone, Debug, Default)]
pub struct PotentialReferences {
    pub occurrences: Vec<PotentialOccurrence>,
    pub partial: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Certainty {
    Confirmed,
    Unrelated,
    Potential(PotentialReason),
}

/// Native member lookup alone chooses one union branch. Confirmed refactor
/// references require every possible non-null branch to identify this family.
pub(super) fn member_certainty(
    db: &PhpDb,
    ty: Option<&PhpType>,
    kind: MemberKind,
    name: &str,
    family: &BTreeSet<String>,
) -> Certainty {
    fn visit(
        db: &PhpDb,
        ty: &PhpType,
        kind: MemberKind,
        name: &str,
        family: &BTreeSet<String>,
        depth: usize,
        states: &mut (bool, bool, bool),
    ) {
        if depth > 16 {
            states.2 = true;
            return;
        }
        match ty {
            PhpType::Union(items) | PhpType::Intersection(items) if items.len() <= 64 => {
                for item in items {
                    visit(db, item, kind, name, family, depth + 1, states);
                }
            }
            PhpType::Null | PhpType::Never => {}
            PhpType::Int
            | PhpType::IntLiteral(_)
            | PhpType::IntRange { .. }
            | PhpType::Float
            | PhpType::FloatLiteral(_)
            | PhpType::Bool
            | PhpType::True
            | PhpType::False
            | PhpType::Array { .. }
            | PhpType::Shape(_)
            | PhpType::Collection(_)
            | PhpType::Resource => states.1 = true,
            PhpType::CallableSignature(signature) if signature.is_closure => visit(
                db,
                &PhpType::named("Closure"),
                kind,
                name,
                family,
                depth + 1,
                states,
            ),
            PhpType::ClassString(Some(inner)) => {
                visit(db, inner, kind, name, family, depth + 1, states)
            }
            PhpType::Named { .. } | PhpType::AnonymousClass(_) | PhpType::EnumCase { .. } => {
                let member = db.member(ty, kind, name).or_else(|| match kind {
                    MemberKind::EnumCase => db.member(ty, MemberKind::Constant, name),
                    MemberKind::Constant => db.member(ty, MemberKind::EnumCase, name),
                    _ => None,
                });
                if let Some(member) = member {
                    if family.contains(&member.class.fqn.to_ascii_lowercase()) {
                        states.0 = true;
                    } else {
                        states.1 = true;
                    }
                } else {
                    let known = match ty {
                        PhpType::AnonymousClass(id) => db.anonymous_class(id).is_some(),
                        _ => ty.class_names().iter().all(|name| db.class(name).is_some()),
                    };
                    let magic = kind == MemberKind::Method
                        && ["__call", "__callStatic"]
                            .iter()
                            .any(|magic| db.member(ty, MemberKind::Method, magic).is_some());
                    if known && !magic {
                        states.1 = true;
                    } else {
                        states.2 = true;
                    }
                }
            }
            _ => states.2 = true,
        }
    }
    let Some(ty) = ty else {
        return Certainty::Potential(PotentialReason::UnresolvedReceiver);
    };
    let mut states = (false, false, false);
    visit(db, ty, kind, name, family, 0, &mut states);
    match states {
        (true, false, false) => Certainty::Confirmed,
        (false, _, false) => Certainty::Unrelated,
        (true, _, _) => Certainty::Potential(PotentialReason::AmbiguousReceiver),
        (_, _, true) => Certainty::Potential(PotentialReason::UnresolvedReceiver),
    }
}
/// One inference per lexical body rather than one full inference per hit.
pub(super) struct Queries<'a> {
    db: &'a PhpDb,
    path: &'a Path,
    root: &'a PhpSyntaxNode,
    units: HashMap<(u32, u32, u32), query::Unit>,
}
impl<'a> Queries<'a> {
    pub(super) fn new(db: &'a PhpDb, path: &'a Path, root: &'a PhpSyntaxNode) -> Self {
        Self {
            db,
            path,
            root,
            units: HashMap::new(),
        }
    }
    fn unit(&mut self, node: &PhpSyntaxNode) -> &query::Unit {
        let function = node
            .ancestors()
            .take_while(|ancestor| {
                kind(ancestor) != Some(N::AnonymousClass)
                    || !ancestor
                        .children()
                        .find(|child| kind(child) == Some(N::MemberList))
                        .is_some_and(|body| body.text_range().contains_range(node.text_range()))
            })
            .filter(|ancestor| {
                matches!(
                    kind(ancestor),
                    Some(N::FunctionDecl | N::MethodDecl | N::PropertyHook)
                )
            })
            .last();
        let range = function
            .as_ref()
            .map_or(self.root.text_range(), |function| function.text_range());
        let namespace = if function.is_some() {
            0
        } else {
            self.root
                .descendants()
                .filter(|n| {
                    kind(n) == Some(N::NamespaceDecl)
                        && n.text_range().start() <= node.text_range().start()
                })
                .map(|n| u32::from(n.text_range().start()))
                .max()
                .unwrap_or(0)
        };
        self.units
            .entry((u32::from(range.start()), u32::from(range.end()), namespace))
            .or_insert_with(|| {
                query::unit_at(self.db, self.path, self.root, node.text_range().start())
            })
    }
    pub(super) fn expression_type(&mut self, node: &PhpSyntaxNode) -> Option<PhpType> {
        self.unit(node).types.type_of(node).cloned()
    }
    pub(super) fn receiver(&mut self, node: &PhpSyntaxNode) -> Option<PhpType> {
        let receiver = node.first_child()?;
        if matches!(
            kind(node),
            Some(N::StaticCall | N::StaticPropertyFetch | N::ClassConstFetch)
        ) && kind(&receiver) == Some(N::Name)
        {
            let unit = self.unit(node);
            let text = receiver.text().to_string();
            let fqn = match text.trim().to_ascii_lowercase().as_str() {
                "self" | "static" => unit.class.as_ref()?.fqn.clone(),
                "parent" => unit.class.as_ref()?.parent.clone()?,
                _ => unit.names.resolve_class_name(text.trim()),
            };
            return Some(PhpType::named(fqn));
        }
        let ty = self.expression_type(&receiver);
        if matches!(
            kind(node),
            Some(
                N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch
            )
        ) && matches!(
            ty,
            Some(
                PhpType::String
                    | PhpType::StringLiteral(_)
                    | PhpType::NonEmptyString
                    | PhpType::NonFalsyString
            )
        ) {
            Some(PhpType::Never)
        } else {
            ty
        }
    }
    pub(super) fn node_certainty(
        &mut self,
        node: &PhpSyntaxNode,
        kind_: MemberKind,
        name: &str,
        family: &BTreeSet<String>,
    ) -> Certainty {
        if !matches!(
            kind(node),
            Some(
                N::MethodCall
                    | N::NullsafeMethodCall
                    | N::StaticCall
                    | N::PropertyFetch
                    | N::NullsafePropertyFetch
                    | N::StaticPropertyFetch
                    | N::ClassConstFetch
            )
        ) {
            return Certainty::Confirmed;
        }
        let ty = self.receiver(node);
        member_certainty(self.db, ty.as_ref(), kind_, name, family)
    }
}
fn bare_literal(node: &PhpSyntaxNode) -> Option<(String, TextRange)> {
    let token = sig_tokens(node).next()?;
    if tkind(&token) != T::ConstantEncapsedString {
        return None;
    }
    let raw = token.text();
    let decoded = rustphp_semantic::php::types::decode_string(raw)?;
    Some((
        decoded,
        TextRange::new(
            token.text_range().start() + TextSize::from(1),
            token.text_range().end() - TextSize::from(1),
        ),
    ))
}
const MAX_FILES: usize = 2048;
const MAX_SOURCE: usize = 2 * 1024 * 1024;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_HITS: usize = 4096;
const MAX_CANDIDATES: usize = 8192;
/// Source-evidenced unresolved references only, distinct from confirmed edits.
/// Limits/cancellation return an explicitly partial read-only result.
pub fn potential_references(
    ws: &PhpWorkspace,
    symbol: &Symbol,
    token: &CancellationToken,
) -> PotentialReferences {
    let mut out = PotentialReferences::default();
    if token.is_cancelled() {
        out.partial = true;
        return out;
    }
    let mut bytes = 0usize;
    let mut candidates = 0usize;
    if !matches!(
        symbol,
        Symbol::Member { .. } | Symbol::Function { .. } | Symbol::Class { .. }
    ) {
        return out;
    }
    for (index, path) in ws.files.iter().enumerate() {
        if index >= MAX_FILES || token.is_cancelled() {
            out.partial = true;
            break;
        }
        let Some(text) = ws.text(path) else {
            out.partial = true;
            continue;
        };
        bytes = bytes.saturating_add(text.len());
        if bytes > MAX_BYTES {
            out.partial = true;
            break;
        }
        if text.len() > MAX_SOURCE {
            out.partial = true;
            continue;
        }
        let Some(parse) = ws.db.parse(path) else {
            out.partial = true;
            continue;
        };
        if !parse.errors().is_empty() {
            out.partial = true;
            continue;
        }
        let root = parse.syntax_node();
        let mut queries = Queries::new(ws.db, path, &root);
        for node in root.descendants() {
            if token.is_cancelled()
                || out.occurrences.len() >= MAX_HITS
                || candidates >= MAX_CANDIDATES
            {
                out.partial = true;
                break;
            }
            if let Symbol::Member {
                kind: member_kind,
                name,
                family,
                ..
            } = symbol
            {
                if matches!(
                    kind(&node),
                    Some(
                        N::MethodCall
                            | N::NullsafeMethodCall
                            | N::StaticCall
                            | N::PropertyFetch
                            | N::NullsafePropertyFetch
                            | N::StaticPropertyFetch
                            | N::ClassConstFetch
                    )
                ) {
                    let expected = match member_kind {
                        MemberKind::Method => matches!(
                            kind(&node),
                            Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
                        ),
                        MemberKind::Property => matches!(
                            kind(&node),
                            Some(
                                N::PropertyFetch
                                    | N::NullsafePropertyFetch
                                    | N::StaticPropertyFetch
                            )
                        ),
                        _ => kind(&node) == Some(N::ClassConstFetch),
                    };
                    if !expected {
                        continue;
                    }
                    let identifier = node
                        .children()
                        .find(|child| kind(child) == Some(N::Identifier));
                    let (range, dynamic) = if let Some(identifier) = identifier {
                        let written = identifier.text().to_string();
                        if if *member_kind == MemberKind::Method {
                            !written.trim().eq_ignore_ascii_case(name)
                        } else {
                            written.trim() != name
                        } {
                            continue;
                        }
                        (identifier.text_range(), false)
                    } else if *member_kind == MemberKind::Property
                        && kind(&node) == Some(N::StaticPropertyFetch)
                        && node.children().nth(1).is_some_and(|field| {
                            kind(&field) == Some(N::Variable)
                                && field.text().to_string().trim_start_matches('$') == name
                        })
                    {
                        (node.children().nth(1).unwrap().text_range(), false)
                    } else {
                        let Some(expression) = node.children().nth(1) else {
                            continue;
                        };
                        candidates += 1;
                        let literal = bare_literal(&expression);
                        let ty = queries.expression_type(&expression);
                        let matching =
                            literal
                                .as_ref()
                                .map(|(s, _)| s.as_str())
                                .or_else(|| match &ty {
                                    Some(PhpType::StringLiteral(s)) => Some(s.as_str()),
                                    _ => None,
                                });
                        if !matching.is_some_and(|s| {
                            if *member_kind == MemberKind::Method {
                                s.eq_ignore_ascii_case(name)
                            } else {
                                s == name
                            }
                        }) {
                            continue;
                        }
                        (
                            literal.map_or(expression.text_range(), |(_, range)| range),
                            true,
                        )
                    };
                    candidates += 1;
                    let certainty = queries.node_certainty(&node, *member_kind, name, family);
                    let reason = match certainty {
                        Certainty::Unrelated => continue,
                        Certainty::Confirmed if !dynamic => continue,
                        Certainty::Confirmed => PotentialReason::DynamicMethodName,
                        Certainty::Potential(reason) => {
                            if dynamic {
                                PotentialReason::DynamicMethodName
                            } else {
                                reason
                            }
                        }
                    };
                    out.occurrences.push(PotentialOccurrence {
                        path: path.clone(),
                        range,
                        kind: if dynamic
                            && node
                                .children()
                                .nth(1)
                                .is_some_and(|n| kind(&n) == Some(N::Literal))
                        {
                            OccurrenceKind::String
                        } else {
                            OccurrenceKind::Reference
                        },
                        reason,
                    });
                }
                if *member_kind == MemberKind::Method && kind(&node) == Some(N::Literal) {
                    if let Some(hit) =
                        callable_string(ws, path, &root, &node, name, family, &mut queries)
                    {
                        candidates += 1;
                        out.occurrences.push(hit);
                    }
                }
            } else if matches!(symbol, Symbol::Function { .. } | Symbol::Class { .. })
                && matches!(kind(&node), Some(N::FuncCall | N::NewExpr))
            {
                let Some(receiver) = node
                    .first_child()
                    .filter(|child| kind(child) != Some(N::Name))
                else {
                    continue;
                };
                if matches!(symbol, Symbol::Class { .. }) != (kind(&node) == Some(N::NewExpr)) {
                    continue;
                }
                candidates += 1;
                let ty = queries.expression_type(&receiver);
                let target = match &ty {
                    Some(PhpType::StringLiteral(value)) => Some(value.as_str()),
                    Some(PhpType::ClassString(Some(inner))) => inner.class_names().first().copied(),
                    _ => None,
                };
                let fqn = match symbol {
                    Symbol::Class { fqn } | Symbol::Function { fqn } => fqn,
                    _ => unreachable!(),
                };
                if !target
                    .is_some_and(|target| target.trim_start_matches('\\').eq_ignore_ascii_case(fqn))
                {
                    continue;
                }
                candidates += 1;
                out.occurrences.push(PotentialOccurrence {
                    path: path.clone(),
                    range: receiver.text_range(),
                    kind: OccurrenceKind::Reference,
                    reason: PotentialReason::UnresolvedCallable,
                });
            }
        }
        if out.partial
            && (token.is_cancelled()
                || out.occurrences.len() >= MAX_HITS
                || candidates >= MAX_CANDIDATES)
        {
            break;
        }
    }
    out.occurrences.sort_by(|a, b| {
        (&a.path, a.range.start(), a.range.end()).cmp(&(&b.path, b.range.start(), b.range.end()))
    });
    out.occurrences
        .dedup_by(|a, b| a.path == b.path && a.range == b.range);
    out
}
fn callable_string(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    name: &str,
    family: &BTreeSet<String>,
    queries: &mut Queries<'_>,
) -> Option<PotentialOccurrence> {
    let token = sig_tokens(node).next()?;
    if tkind(&token) != T::ConstantEncapsedString {
        return None;
    }
    let raw = token.text();
    let decoded = rustphp_semantic::php::types::decode_string(raw)?;
    let escaped;
    let (ty, range) = if let Some((class, method)) = decoded.rsplit_once("::") {
        if !method.eq_ignore_ascii_case(name) || !valid_class(class) {
            return None;
        }
        let at = raw.rfind("::")? + 2;
        let raw_method = raw.get(at..raw.len().checked_sub(1)?)?;
        escaped = !raw_method.eq_ignore_ascii_case(method);
        let start = token.text_range().start() + TextSize::from(at as u32);
        (
            Some(PhpType::named(class.trim_start_matches('\\'))),
            TextRange::new(start, token.text_range().end() - TextSize::from(1)),
        )
    } else {
        let (value, range) = bare_literal(node)?;
        if !value.eq_ignore_ascii_case(name) {
            return None;
        }
        escaped = raw
            .get(1..raw.len().saturating_sub(1))
            .is_some_and(|raw| !raw.eq_ignore_ascii_case(&value));
        let item = node
            .parent()
            .filter(|item| kind(item) == Some(N::ArrayItem))?;
        let array = item.parent()?;
        if kind(&array) != Some(N::ArrayExpr) {
            return None;
        }
        let items = array
            .children()
            .filter(|n| kind(n) == Some(N::ArrayItem))
            .collect::<Vec<_>>();
        if items.len() != 2 || items[1] != item {
            return None;
        }
        let receiver = items[0].first_child()?;
        let ty = if let Some((class, _)) = bare_literal(&receiver) {
            if !valid_class(&class) {
                return None;
            }
            Some(PhpType::named(class.trim_start_matches('\\')))
        } else {
            queries.expression_type(&receiver).map(|ty| match ty {
                PhpType::StringLiteral(class) if valid_class(&class) => {
                    PhpType::named(class.trim_start_matches('\\'))
                }
                other => other,
            })
        };
        (ty, range)
    };
    match member_certainty(ws.db, ty.as_ref(), MemberKind::Method, name, family) {
        Certainty::Potential(_) | Certainty::Confirmed
            if escaped
                || matches!(
                    member_certainty(ws.db, ty.as_ref(), MemberKind::Method, name, family),
                    Certainty::Potential(_)
                ) =>
        {
            Some(PotentialOccurrence {
                path: path.into(),
                range,
                kind: OccurrenceKind::String,
                reason: PotentialReason::UnresolvedCallable,
            })
        }
        _ => None,
    }
}

fn valid_class(name: &str) -> bool {
    let name = name.trim_start_matches('\\');
    !name.is_empty() && name.split('\\').all(super::super::is_identifier)
}
