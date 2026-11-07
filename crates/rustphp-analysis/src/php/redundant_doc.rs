//! Redundant declaration tags and inline @var facts. Inline annotations are
//! removed from a same-byte-length private AST before inferring their baseline.
//! Contracts: rustphp Inspectopedia PhpRedundantDocCommentInspection and
//! PhpRedundantVariableDocTypeInspection. Authored descriptions remain intact.
use super::*;
use rustphp_semantic::php::infer::{DefinitionState, VariableAccessKind};
use rustphp_semantic::php::types::parse_doc_type;
use rustphp_syntax::php::query::doc_comment;

const MAX_SOURCE: usize = 2 * 1024 * 1024;
const MAX_UNITS: usize = 32;
const MAX_UNIT_NODES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Param,
    Return,
    Var,
}
struct Tag {
    kind: Kind,
    ty: PhpType,
    name: Option<String>,
    variadic: bool,
    by_ref: bool,
}
struct Line {
    body: String,
    range: TextRange,
    whole_line: bool,
}

fn lines(doc: &PhpSyntaxToken, source: &str) -> Vec<Line> {
    let mut offset = usize::from(doc.text_range().start());
    doc.text()
        .split_inclusive('\n')
        .filter_map(|line| {
            let start = offset;
            offset += line.len();
            let mut body = line
                .trim()
                .strip_prefix("/**")
                .unwrap_or(line.trim())
                .trim();
            body = body.strip_suffix("*/").unwrap_or(body).trim();
            body = body.strip_prefix('*').unwrap_or(body).trim();
            if body.is_empty() {
                return None;
            }
            let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = offset;
            Some(Line {
                body: body.to_string(),
                range: TextRange::new((start as u32).into(), (offset as u32).into()),
                whole_line: !line.contains("/**")
                    && !line.contains("*/")
                    && source[line_start..start].trim().is_empty()
                    && line_end <= source.len(),
            })
        })
        .collect()
}

fn tag(body: &str, names: &NameContext) -> Option<Tag> {
    let end = body.find(char::is_whitespace)?;
    let kind = match &body[..end] {
        "@param" => Kind::Param,
        "@return" => Kind::Return,
        "@var" => Kind::Var,
        _ => return None,
    };
    let rest = body[end..].trim_start();
    let marker = rest.rfind('$').and_then(|at| {
        let mut start = at;
        while start > 0 && matches!(rest.as_bytes()[start - 1], b'&' | b'.') {
            start -= 1;
        }
        (start < at
            && rest[..start]
                .chars()
                .last()
                .is_some_and(char::is_whitespace))
        .then_some(start)
    });
    let (ty, tail) = if let Some(marker) = marker {
        let input = rest[..marker].trim_end();
        let (ty, used) = parse_doc_type(input, names)?;
        if !input[used..].trim().is_empty() {
            return None;
        }
        (ty, rest[marker..].trim())
    } else {
        let (ty, used) = parse_doc_type(rest, names)?;
        (ty, rest[used..].trim())
    };
    let by_ref = tail.starts_with('&') || tail.starts_with("...&");
    let variadic = tail.starts_with("...") || tail.starts_with("&...");
    let tail = tail.strip_prefix('&').unwrap_or(tail);
    let tail = tail.strip_prefix("...").unwrap_or(tail);
    let tail = tail.strip_prefix('&').unwrap_or(tail);
    let name = if let Some(name) = tail.strip_prefix('$') {
        if name.is_empty() || !name.chars().all(|c| c == '_' || c.is_alphanumeric()) {
            return None;
        }
        Some(name.to_string())
    } else if tail.is_empty() && kind != Kind::Param {
        None
    } else {
        return None;
    };
    if kind == Kind::Return && name.is_some() {
        return None;
    }
    Some(Tag {
        kind,
        ty,
        name,
        variadic,
        by_ref,
    })
}

fn same(a: &PhpType, b: &PhpType) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (PhpType::Named { fqn: a, args: aa }, PhpType::Named { fqn: b, args: bb }) => {
            a.eq_ignore_ascii_case(b)
                && aa.len() == bb.len()
                && aa.iter().zip(bb).all(|(a, b)| same(a, b))
        }
        (PhpType::Union(a), PhpType::Union(b))
        | (PhpType::Intersection(a), PhpType::Intersection(b)) => {
            a.len() == b.len() && a.iter().all(|a| b.iter().any(|b| same(a, b)))
        }
        _ => false,
    }
}
fn inferred_same(doc: &PhpType, baseline: &PhpType) -> bool {
    !baseline.is_mixed() && (same(doc, baseline) || same(doc, &baseline.base_type()))
}
fn names(root: &PhpSyntaxNode, node: &PhpSyntaxNode) -> NameContext {
    let mut names = NameContext::at(root, node.text_range().start());
    for owner in node.ancestors() {
        if let Some(doc) = doc_comment(&owner) {
            names
                .templates
                .extend(rustphp_semantic::php::phpdoc::template_names(doc.text()));
        }
    }
    names
}
fn native_duplicate(node: &PhpSyntaxNode, tag: &Tag, names: &NameContext) -> bool {
    if let Some(function) = FunctionLike::cast(node.clone()) {
        match tag.kind {
            Kind::Param => function.params().any(|p| {
                p.name().as_ref() == tag.name.as_ref()
                    && (!tag.by_ref || p.by_ref())
                    && tag.variadic == p.is_variadic()
                    && p.ty().is_some_and(|native| {
                        let mut ty = rustphp_semantic::php::model::declared_type(&native, names);
                        if p.default().is_some_and(|e| {
                            e.syntax()
                                .text()
                                .to_string()
                                .trim()
                                .eq_ignore_ascii_case("null")
                        }) {
                            ty = PhpType::nullable(ty);
                        }
                        same(&ty, &tag.ty)
                    })
            }),
            Kind::Return => function.return_type().is_some_and(|native| {
                same(
                    &rustphp_semantic::php::model::declared_type(&native, names),
                    &tag.ty,
                )
            }),
            Kind::Var => false,
        }
    } else if let Some(property) = ast::PropertyDecl::cast(node.clone()) {
        tag.kind == Kind::Var
            && !tag.by_ref
            && tag
                .name
                .as_ref()
                .is_none_or(|name| property.items().any(|p| p.name().as_ref() == Some(name)))
            && property.ty().is_some_and(|native| {
                same(
                    &rustphp_semantic::php::model::declared_type(&native, names),
                    &tag.ty,
                )
            })
    } else {
        false
    }
}

impl Cx<'_> {
    pub(super) fn redundant_docs(&mut self) {
        if self.text.len() > MAX_SOURCE || self.options.cancelled() {
            return;
        }
        let declarations: Vec<_> = self
            .root
            .descendants()
            .filter(|n| {
                matches!(
                    kind(n),
                    Some(
                        N::FunctionDecl
                            | N::MethodDecl
                            | N::Closure
                            | N::ArrowFunction
                            | N::PropertyHook
                            | N::PropertyDecl
                    )
                )
            })
            .collect();
        let declaration_docs: HashSet<_> = declarations
            .iter()
            .filter_map(doc_comment)
            .map(|d| d.text_range())
            .collect();
        for declaration in declarations {
            if self.options.cancelled() {
                return;
            }
            let Some(doc) = doc_comment(&declaration) else {
                continue;
            };
            let names = names(&self.root, &declaration);
            let lines = lines(&doc, self.text);
            let redundant: Vec<_> = lines
                .iter()
                .filter(|line| {
                    tag(&line.body, &names)
                        .is_some_and(|tag| native_duplicate(&declaration, &tag, &names))
                })
                .collect();
            // rustphp reports a declaration's PHPDoc only when the whole
            // comment adds nothing to the signature: a described block with
            // some type-only tags is left alone.
            if redundant.len() == lines.len() {
                self.redundant_doc_fixes(REDUNDANT_DOC, &doc, &lines, &redundant);
            }
        }
        // Strip every inline @var, rather than only the candidate: neighboring
        // annotations must not manufacture each other's inferred proof.
        let inline: Vec<_> = self
            .root
            .descendants()
            .filter_map(|node| {
                if !matches!(
                    kind(&node),
                    Some(
                        N::ExprStmt
                            | N::EchoStmt
                            | N::ForeachStmt
                            | N::GlobalStmt
                            | N::StaticVarStmt
                            | N::ReturnStmt
                    )
                ) {
                    return None;
                }
                let doc = doc_comment(&node)?;
                (!declaration_docs.contains(&doc.text_range())
                    && (doc.text().contains("@var") || doc.text().contains("-var")))
                .then_some((node, doc))
            })
            .collect();
        if inline.is_empty() {
            return;
        }
        let mut masked = self.text.as_bytes().to_vec();
        for (_, doc) in &inline {
            for byte in &mut masked[std::ops::Range::<usize>::from(doc.text_range())] {
                if !matches!(*byte, b'\n' | b'\r') {
                    *byte = b' ';
                }
            }
        }
        let masked = String::from_utf8(masked).expect("comment masking preserves UTF-8");
        let parse = rustphp_syntax::php::parse(&masked);
        if !parse.errors().is_empty() {
            return;
        }
        let root = parse.syntax_node();
        let mut baselines: HashMap<TextRange, Arc<BodyTypes>> = HashMap::new();
        for (statement, doc) in inline {
            if self.options.cancelled() {
                return;
            }
            let original_unit = statement
                .ancestors()
                .filter_map(FunctionLike::cast)
                .filter(|f| {
                    matches!(
                        f,
                        FunctionLike::FunctionDecl(_)
                            | FunctionLike::MethodDecl(_)
                            | FunctionLike::PropertyHook(_)
                    )
                })
                .last()
                .map_or_else(|| self.root.clone(), |f| f.syntax().clone());
            // This analyzer has one lexical name context. Do not use a
            // file-wide baseline spanning distinct namespace sections: a value
            // produced earlier may have a different meaning for the same alias.
            if FunctionLike::cast(original_unit.clone()).is_none()
                && self
                    .root
                    .descendants()
                    .filter(|node| kind(node) == Some(N::NamespaceDecl))
                    .take(2)
                    .count()
                    > 1
            {
                continue;
            }
            let range = original_unit.text_range();
            // A file can contain successive namespace/import contexts. Infer
            // the candidate with its physical context, not SourceFile offset 0.
            let cache_range = if FunctionLike::cast(original_unit.clone()).is_some() {
                range
            } else {
                statement.text_range()
            };
            let unit = root
                .descendants()
                .find(|node| node.text_range() == range && node.kind() == original_unit.kind());
            let Some(unit) = unit else {
                continue;
            };
            if !baselines.contains_key(&cache_range) {
                if baselines.len() >= MAX_UNITS
                    || unit.descendants().take(MAX_UNIT_NODES + 1).count() > MAX_UNIT_NODES
                {
                    continue;
                }
                let class = rustphp_semantic::php::query::enclosing_class(
                    self.db,
                    self.path,
                    &original_unit,
                );
                let mut analyzer =
                    Analyzer::at_path(self.db, names(&self.root, &statement), class, self.path);
                if let Some(function) = FunctionLike::cast(unit.clone()) {
                    analyzer.function(&function, Env::default());
                } else {
                    analyzer.statements(&unit, Some(Env::default()));
                }
                baselines.insert(cache_range, Arc::new(analyzer.out));
            }
            let baseline = &baselines[&cache_range];
            let lines = lines(&doc, self.text);
            let names = names(&self.root, &statement);
            let redundant: Vec<_> = lines
                .iter()
                .filter(|line| {
                    let Some(tag) = tag(&line.body, &names)
                        .filter(|tag| tag.kind == Kind::Var && !tag.variadic && !tag.by_ref)
                    else {
                        return false;
                    };
                    inline_duplicate(&statement, &tag, baseline)
                })
                .collect();
            self.redundant_doc_fixes(REDUNDANT_VAR_DOC, &doc, &lines, &redundant);
        }
    }
    fn redundant_doc_fixes(
        &mut self,
        code: &str,
        doc: &PhpSyntaxToken,
        lines: &[Line],
        redundant: &[&Line],
    ) {
        if redundant.is_empty() {
            return;
        }
        if redundant.len() == lines.len() {
            self.fix(
                code,
                doc.text_range(),
                "PHPDoc repeats types already known from source".into(),
                "Remove redundant PHPDoc",
                vec![(doc.text_range(), String::new())],
            );
        } else {
            for line in redundant.iter().filter(|line| line.whole_line) {
                self.fix(
                    code,
                    line.range,
                    "PHPDoc tag repeats a type already known from source".into(),
                    "Remove redundant PHPDoc tag",
                    vec![(line.range, String::new())],
                );
            }
        }
    }
}
fn inline_duplicate(statement: &PhpSyntaxNode, tag: &Tag, baseline: &BodyTypes) -> bool {
    // A simple independent RHS establishes this type even without the tag.
    if let Some(assign) = statement.children().find_map(ast::AssignExpr::cast) {
        if assign.op().is_some_and(|op| op.kind() == T::Eq) && !assign.by_ref() {
            if let (Some(target), Some(value)) = (
                assign
                    .target()
                    .and_then(|e| ast::Variable::cast(e.syntax().clone())),
                assign.value(),
            ) {
                let name = target.name();
                if tag.name.as_ref().is_none_or(|tag| tag == &name)
                    && !value.syntax().descendants().any(|n| {
                        kind(&n) == Some(N::VariableVariable)
                            || ast::Variable::cast(n).is_some_and(|v| v.name() == name)
                    })
                {
                    return baseline
                        .type_of(value.syntax())
                        .is_some_and(|ty| inferred_same(&tag.ty, ty));
                }
            }
        }
    }
    let Some(name) = &tag.name else {
        return false;
    };
    if baseline.variable_accesses.iter().any(|(range, accesses)| {
        statement.text_range().contains_range(*range)
            && accesses.iter().any(|a| {
                a.name == *name
                    && matches!(
                        a.kind,
                        VariableAccessKind::Write
                            | VariableAccessKind::Unset
                            | VariableAccessKind::Reference
                    )
            })
    }) {
        return false;
    }
    statement
        .descendants()
        .filter_map(ast::Variable::cast)
        .filter(|v| &v.name() == name)
        .any(|var| {
            baseline
                .variable_accesses
                .get(&var.syntax().text_range())
                .is_some_and(|accesses| {
                    !accesses.is_empty()
                        && accesses.iter().all(|a| {
                            a.name == *name
                                && a.kind == VariableAccessKind::Read
                                && a.definition == DefinitionState::Defined
                        })
                })
                && baseline
                    .type_of(var.syntax())
                    .is_some_and(|ty| inferred_same(&tag.ty, ty))
        })
}

#[cfg(test)]
#[path = "redundant_doc_tests.rs"]
mod tests;
