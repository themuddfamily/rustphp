//! Declaration-aware PHPDoc updates. Authored refinements win over inference;
//! only a proven incompatibility with a native contract replaces a type.
use super::super::types::parse_doc_type;
use super::*;

#[derive(Clone)]
struct Block {
    text: String,
}
#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Param,
    Return,
    Var,
}
struct View {
    kind: Tag,
    ty: PhpType,
    type_range: std::ops::Range<usize>,
    variable: Option<(String, std::ops::Range<usize>)>,
    description: String,
}
struct Param {
    name: String,
    native: Option<String>,
    variadic: bool,
    by_ref: bool,
}

fn parameter_marker(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if matches!(c, '\'' | '"') {
            quote = Some(c);
            continue;
        }
        match c {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            _ => {}
        }
        if c == '$' && at > 0 && depth == 0 {
            let mut start = at;
            while start > 0 && matches!(text.as_bytes()[start - 1], b'&' | b'.') {
                start -= 1;
            }
            if text[..start]
                .chars()
                .last()
                .is_some_and(char::is_whitespace)
            {
                return Some(start);
            }
        }
    }
    None
}
fn view(text: &str, names: &NameContext) -> Option<View> {
    let tag_end = text.find(char::is_whitespace)?;
    let tag = text[..tag_end]
        .trim_start_matches('@')
        .strip_prefix("psalm-")
        .or_else(|| {
            text[..tag_end]
                .trim_start_matches('@')
                .strip_prefix("phpstan-")
        })
        .unwrap_or(text[..tag_end].trim_start_matches('@'));
    let kind = match tag {
        "param" => Tag::Param,
        "return" => Tag::Return,
        "var" => Tag::Var,
        _ => return None,
    };
    let type_start = tag_end + text[tag_end..].len() - text[tag_end..].trim_start().len();
    let input = &text[type_start..];
    let marker = if kind == Tag::Param {
        parameter_marker(input)
    } else {
        None
    };
    let type_input = marker.map_or(input, |at| input[..at].trim_end());
    let (ty, len) = parse_doc_type(type_input, names)?;

    let type_end = type_start + len;
    let mut cursor = type_end + text[type_end..].len() - text[type_end..].trim_start().len();
    let marker_start = cursor;
    while text[cursor..].starts_with('&') || text[cursor..].starts_with('.') {
        cursor += 1;
    }
    let variable = if text[cursor..].starts_with('$') {
        let start = cursor;
        cursor += 1;
        while cursor < text.len() {
            let c = text[cursor..].chars().next()?;
            if !c.is_alphanumeric() && c != '_' {
                break;
            }
            cursor += c.len_utf8();
        }
        Some((text[start + 1..cursor].to_string(), marker_start..cursor))
    } else {
        None
    };
    if kind == Tag::Param && variable.is_none() {
        return None;
    }
    Some(View {
        kind,
        ty,
        type_range: type_start..type_end,
        variable,
        description: text[cursor..].trim().to_string(),
    })
}
fn blocks(doc: &str) -> Vec<Block> {
    let body = doc.trim().trim_start_matches("/**").trim_end_matches("*/");
    let mut lines = body
        .lines()
        .map(|line| {
            let line = line.trim_start();
            let line = line.strip_prefix('*').unwrap_or(line);
            line.strip_prefix(' ')
                .unwrap_or(line)
                .trim_end()
                .to_string()
        })
        .skip_while(|line| line.is_empty())
        .collect::<Vec<_>>();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let mut result: Vec<Block> = Vec::new();
    for line in lines {
        if line.starts_with('@') || result.is_empty() {
            result.push(Block { text: line });
        } else {
            let block = result.last_mut().unwrap();
            block.text.push('\n');
            block.text.push_str(&line);
        }
    }
    result
}
fn render_blocks(blocks: &[Block], indent: &str) -> String {
    let mut result = String::from("/**\n");
    for block in blocks {
        for line in block.text.split('\n') {
            result.push_str(indent);
            result.push_str(" *");
            if !line.is_empty() {
                result.push(' ');
                result.push_str(line);
            }
            result.push('\n');
        }
    }
    result.push_str(indent);
    result.push_str(" */");
    result
}

#[derive(Clone, Copy, PartialEq)]
enum Relation {
    Yes,
    No,
    Unknown,
}
fn all(items: impl Iterator<Item = Relation>) -> Relation {
    let items = items.collect::<Vec<_>>();
    if items.contains(&Relation::No) {
        Relation::No
    } else if items.contains(&Relation::Unknown) {
        Relation::Unknown
    } else {
        Relation::Yes
    }
}
fn any(items: impl Iterator<Item = Relation>) -> Relation {
    let items = items.collect::<Vec<_>>();
    if items.contains(&Relation::Yes) {
        Relation::Yes
    } else if items.contains(&Relation::Unknown) {
        Relation::Unknown
    } else {
        Relation::No
    }
}
fn known_hierarchy(db: &PhpDb, name: &str) -> bool {
    let mut pending = vec![name.to_string()];
    let mut seen = Vec::new();
    while let Some(name) = pending.pop() {
        if seen.contains(&name) {
            continue;
        }
        if seen.len() >= 64 {
            return false;
        }
        seen.push(name.clone());
        let Some(class) = db.class(&name) else {
            return false;
        };
        pending.extend(class.parent.iter().chain(class.interfaces.iter()).cloned());
    }
    true
}
fn compatible(db: &PhpDb, doc: &PhpType, native: &PhpType, depth: usize) -> Relation {
    use PhpType as P;
    if doc.contains_dependent() {
        let resolved =
            db.evaluate_dependent_type(doc, &super::super::types::DependentContext::default());
        if resolved.is_mixed() {
            return Relation::Unknown;
        }
        if &resolved != doc {
            return compatible(db, &resolved, native, depth + 1);
        }
        return Relation::Unknown;
    }
    if let Some(relation) = db.enum_case_compatible(doc, native) {
        return if relation {
            Relation::Yes
        } else {
            Relation::No
        };
    }
    if let Some(relation) = super::super::types::scalar_compatible(doc, native) {
        return if relation {
            Relation::Yes
        } else if super::super::types::scalar_disjoint(doc, native) == Some(true) {
            Relation::No
        } else {
            Relation::Unknown
        };
    }
    if depth > 32 {
        return Relation::Unknown;
    }
    if doc == native || matches!(native, P::Mixed) || matches!(doc, P::Never) {
        return Relation::Yes;
    }
    if matches!(doc, P::Template(_)) {
        return Relation::Unknown;
    }
    if matches!(doc, P::Mixed) {
        return Relation::No;
    }
    if let P::Union(items) = doc {
        return all(items.iter().map(|ty| compatible(db, ty, native, depth + 1)));
    }
    if let P::Union(items) = native {
        return any(items.iter().map(|ty| compatible(db, doc, ty, depth + 1)));
    }
    if let P::Intersection(items) = native {
        return all(items.iter().map(|ty| compatible(db, doc, ty, depth + 1)));
    }
    if let P::Intersection(items) = doc {
        return any(items.iter().map(|ty| compatible(db, ty, native, depth + 1)));
    }
    if doc.collection_view().is_some() && native.collection_view().is_some() {
        return match crate::php::types::collection_compatible(doc, native, |v, t| match compatible(
            db,
            v,
            t,
            depth + 1,
        ) {
            Relation::Yes => Some(true),
            Relation::No => Some(false),
            Relation::Unknown => None,
        }) {
            Some(true) => Relation::Yes,
            Some(false) => Relation::No,
            None => Relation::Unknown,
        };
    }
    if doc.collection_view().is_some() && matches!(native, P::Iterable { .. }) {
        return Relation::Yes;
    }
    match (doc, native) {
        (P::Named { fqn: a, .. }, P::Named { fqn: b, .. }) => {
            if a.eq_ignore_ascii_case(b) || db.is_subclass(a, b) {
                Relation::Yes
            } else if known_hierarchy(db, a) && known_hierarchy(db, b) {
                Relation::No
            } else {
                Relation::Unknown
            }
        }
        (P::Named { .. } | P::SelfType | P::Static | P::Parent, P::Object) => Relation::Yes,
        (P::Named { fqn, .. }, P::Iterable { .. }) => {
            if db.is_subclass(fqn, "Traversable") {
                Relation::Yes
            } else if known_hierarchy(db, fqn) {
                Relation::No
            } else {
                Relation::Unknown
            }
        }
        (P::CallableSignature(_), P::Callable) => Relation::Yes,
        (P::CallableSignature(signature), P::Named { fqn, .. })
            if signature.is_closure && fqn.eq_ignore_ascii_case("Closure") =>
        {
            Relation::Yes
        }
        (P::CallableSignature(signature), P::Object) if signature.is_closure => Relation::Yes,
        (P::Named { fqn, .. }, P::Callable) => {
            if fqn.eq_ignore_ascii_case("Closure")
                || db
                    .member(doc, super::super::MemberKind::Method, "__invoke")
                    .is_some()
            {
                Relation::Yes
            } else if known_hierarchy(db, fqn) {
                Relation::No
            } else {
                Relation::Unknown
            }
        }
        (P::Array { .. } | P::Shape(_), P::Array { .. } | P::Iterable { .. })
        | (P::Iterable { .. }, P::Iterable { .. })
        | (P::ClassString(_), P::String)
        | (P::True | P::False, P::Bool) => Relation::Yes,
        (
            P::SelfType | P::Static | P::Parent,
            P::Named { .. } | P::SelfType | P::Static | P::Parent,
        )
        | (P::Named { .. }, P::SelfType | P::Static | P::Parent) => Relation::Unknown,
        _ if known_kind(doc) && known_kind(native) => Relation::No,
        _ => Relation::Unknown,
    }
}
fn known_kind(ty: &PhpType) -> bool {
    matches!(
        ty,
        PhpType::Mixed
            | PhpType::Never
            | PhpType::Void
            | PhpType::Null
            | PhpType::Bool
            | PhpType::True
            | PhpType::False
            | PhpType::Int
            | PhpType::Float
            | PhpType::String
            | PhpType::Array { .. }
            | PhpType::Shape(_)
            | PhpType::Iterable { .. }
            | PhpType::Callable
            | PhpType::Object
            | PhpType::Resource
            | PhpType::Named { .. }
            | PhpType::Static
            | PhpType::SelfType
            | PhpType::Parent
            | PhpType::ClassString(_)
    )
}
fn equivalent(a: &PhpType, b: &PhpType) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (PhpType::Named { fqn: a, args: aa }, PhpType::Named { fqn: b, args: bb }) => {
            a.eq_ignore_ascii_case(b)
                && aa.len() == bb.len()
                && aa.iter().zip(bb).all(|(a, b)| equivalent(a, b))
        }
        (PhpType::Union(a), PhpType::Union(b)) => {
            a.len() == b.len() && a.iter().all(|a| b.iter().any(|b| equivalent(a, b)))
        }
        _ => false,
    }
}
fn refinement(raw: &str, native: &str) -> bool {
    raw.contains(['<', '{', '[', '(', '\'', '"', '-'])
        || matches!(raw.trim(), "static" | "$this") && raw.trim() != native.trim()
}
fn sync_block(
    db: &PhpDb,
    names: &NameContext,
    block: &Block,
    native: &str,
    include: bool,
    param: Option<&Param>,
) -> Option<Block> {
    let parsed = view(&block.text, names)?;
    let expected = parse_doc_type(native, names)?.0;
    let raw = &block.text[parsed.type_range.clone()];
    let relation = if matches!(parsed.ty, PhpType::Mixed) && raw.trim() != "mixed" {
        Relation::Unknown
    } else {
        compatible(db, &parsed.ty, &expected, 0)
    };
    let replace = relation == Relation::No;
    let resulting = if replace { &expected } else { &parsed.ty };
    if !include
        && equivalent(resulting, &expected)
        && parsed.description.is_empty()
        && (replace || !refinement(raw, native))
    {
        return None;
    }
    let mut updated = block.text.clone();
    if let Some((_, range)) = &parsed.variable {
        let marker = if let Some(param) = param {
            format!(
                "{}{}${}",
                if block.text[range.clone()].contains('&') && param.by_ref {
                    "&"
                } else {
                    ""
                },
                if param.variadic { "..." } else { "" },
                param.name
            )
        } else {
            block.text[range.clone()].to_string()
        };
        updated.replace_range(
            parsed.type_range.start..range.end,
            &format!("{} {marker}", if replace { native } else { raw }),
        );
    } else if replace {
        updated.replace_range(parsed.type_range, native);
    }
    Some(Block { text: updated })
}

pub(super) fn update_signature(
    db: &PhpDb,
    root: &PhpSyntaxNode,
    decl: &PhpSyntaxNode,
    doc: &str,
    generated: &[String],
    indent: &str,
    options: DocOptions,
) -> String {
    let function = matches!(kind(decl), Some(N::FunctionDecl | N::MethodDecl));
    if !function && kind(decl) != Some(N::PropertyDecl) {
        return doc.to_string();
    }
    let mut names = NameContext::at(root, decl.text_range().start());
    for owner in decl.ancestors() {
        if let Some(doc) = doc_comment(&owner) {
            names
                .templates
                .extend(super::super::phpdoc::template_names(doc.text()));
        }
    }

    let params = decl
        .children()
        .find(|n| kind(n) == Some(N::ParamList))
        .into_iter()
        .flat_map(|n| n.children())
        .filter_map(rustphp_syntax::php::ast::Param::cast)
        .filter_map(|p| {
            let mut native = p
                .ty()
                .map(|ty| options.declared_type(&ty.syntax().text().to_string(), &names));
            if p.default().is_some_and(|value| {
                value
                    .syntax()
                    .text()
                    .to_string()
                    .trim()
                    .eq_ignore_ascii_case("null")
            }) {
                if let Some(ty) = &native {
                    if parse_doc_type(ty, &names).is_some_and(|(ty, _)| !ty.is_nullable()) {
                        native = Some(format!("{ty}|null"));
                    }
                }
            }
            Some(Param {
                name: p.name()?,
                native,
                variadic: p.is_variadic(),
                by_ref: p.by_ref(),
            })
        })
        .collect::<Vec<_>>();
    let native_return = decl
        .children()
        .find(|n| kind(n) == Some(N::ReturnType))
        .and_then(|rt| rt.children().next())
        .map(|ty| options.declared_type(&ty.text().to_string(), &names));
    let native_var = (kind(decl) == Some(N::PropertyDecl))
        .then(|| type_node(decl).map(|ty| options.declared_type(&ty.text().to_string(), &names)))
        .flatten();
    let existing = blocks(doc);
    let mut synchronized = Vec::new();
    let mut emitted_params = false;
    let mut param_blocks = Vec::new();
    for param in &params {
        let found = existing
            .iter()
            .filter(|block| {
                view(&block.text, &names).is_some_and(|tag| {
                    tag.kind == Tag::Param
                        && tag
                            .variable
                            .as_ref()
                            .is_some_and(|(name, _)| name == &param.name)
                })
            })
            .collect::<Vec<_>>();
        if found.is_empty() {
            if let Some(tag) = generated.iter().find(|tag| {
                view(tag, &names).is_some_and(|tag| {
                    tag.kind == Tag::Param
                        && tag
                            .variable
                            .as_ref()
                            .is_some_and(|(name, _)| name == &param.name)
                })
            }) {
                param_blocks.push(Block { text: tag.clone() });
            }
        } else {
            for block in found {
                if let Some(native) = &param.native {
                    if let Some(updated) =
                        sync_block(db, &names, block, native, options.native_types, Some(param))
                    {
                        param_blocks.push(updated);
                    }
                } else {
                    let mut kept = block.clone();
                    if let Some(tag) = view(&kept.text, &names) {
                        if let Some((_, range)) = tag.variable {
                            let old = &kept.text[range.clone()];
                            let marker = format!(
                                "{}{}${}",
                                if old.contains('&') && param.by_ref {
                                    "&"
                                } else {
                                    ""
                                },
                                if param.variadic { "..." } else { "" },
                                param.name
                            );
                            kept.text.replace_range(range, &marker);
                        }
                    }
                    param_blocks.push(kept);
                }
            }
        }
    }
    for block in existing {
        if !emitted_params
            && !param_blocks.is_empty()
            && block.text.starts_with('@')
            && !block.text.starts_with("@template")
            && !block.text.starts_with("@phpstan-template")
            && !block.text.starts_with("@psalm-template")
        {
            synchronized.append(&mut param_blocks);
            emitted_params = true;
        }
        match view(&block.text, &names) {
            Some(tag) if function && tag.kind == Tag::Param => {
                if !emitted_params {
                    synchronized.append(&mut param_blocks);
                    emitted_params = true;
                }
            }
            Some(tag) if tag.kind == Tag::Return && native_return.is_some() => {
                if !emitted_params && !param_blocks.is_empty() {
                    synchronized.append(&mut param_blocks);
                    emitted_params = true;
                }
                if let Some(updated) = sync_block(
                    db,
                    &names,
                    &block,
                    native_return.as_ref().unwrap(),
                    options.native_types,
                    None,
                ) {
                    synchronized.push(updated);
                }
            }
            Some(tag) if tag.kind == Tag::Var && native_var.is_some() => {
                if let Some(updated) = sync_block(
                    db,
                    &names,
                    &block,
                    native_var.as_ref().unwrap(),
                    options.native_types,
                    None,
                ) {
                    synchronized.push(updated);
                }
            }
            _ => synchronized.push(block),
        }
    }
    if !emitted_params {
        if !param_blocks.is_empty() {
            if let Some(last) = synchronized
                .last_mut()
                .filter(|block| !block.text.starts_with('@') && !block.text.ends_with('\n'))
            {
                last.text.push('\n');
            }
        }
        synchronized.append(&mut param_blocks);
    }
    for tag in generated {
        let parsed = view(tag, &names);
        if parsed.as_ref().is_some_and(|tag| tag.kind == Tag::Param) {
            continue;
        }
        if let Some(parsed) = parsed {
            if synchronized
                .iter()
                .any(|block| view(&block.text, &names).is_some_and(|old| old.kind == parsed.kind))
            {
                continue;
            }
        } else if let Some(ty) = tag.strip_prefix("@throws ") {
            if synchronized.iter().any(|block| {
                block
                    .text
                    .strip_prefix("@throws ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .is_some_and(|old| {
                        old.trim_start_matches('\\')
                            .eq_ignore_ascii_case(ty.trim_start_matches('\\'))
                    })
            }) {
                continue;
            }
        } else {
            continue;
        }
        synchronized.push(Block { text: tag.clone() });
    }
    render_blocks(&synchronized, indent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::MemorySource;
    use std::sync::Arc;

    fn synchronize(source: &str, include: bool) -> String {
        let files = MemorySource::new();
        let path = Path::new("/project/docs.php");
        files.insert(path, source);
        let db = PhpDb::new(Arc::new(files));
        let at = source
            .find("function target")
            .or_else(|| source.find("$value;"))
            .unwrap();
        let change = generate_or_update(
            &db,
            path,
            TextSize::new(at as u32),
            DocOptions {
                native_types: include,
                throws: false,
                ..DocOptions::default()
            },
        );
        if let Some((range, text)) = change {
            rustphp_syntax::printer::apply_text_edits(source, &[(range, text)]).unwrap()
        } else {
            source.into()
        }
    }
    fn stable(source: &str, include: bool) -> String {
        let updated = synchronize(source, include);
        assert_eq!(
            synchronize(&updated, include),
            updated,
            "second update changes the doc"
        );
        updated
    }

    #[test]
    fn corrects_stale_native_types_reorders_parameters_and_preserves_descriptions() {
        let source="<?php\n/**\n * Summary.\n *\n * @param bool $second second explanation\n *   continuation\n * @param string $first first explanation\n * @param int $removed removed explanation\n * @return string result explanation\n * @deprecated keep this\n */\nfunction target(int $first,string $second):int {return $first;}";
        let updated = stable(source, true);
        assert!(updated.contains("@param int $first first explanation\n * @param string $second second explanation\n *   continuation"),"{updated}");
        assert!(!updated.contains("removed"));
        assert!(updated.contains("@return int result explanation"));
        assert!(updated.contains("Summary.\n *\n"));
        assert!(updated.contains("@deprecated keep this"));
    }
    #[test]
    fn excluding_native_duplicates_keeps_generics_shapes_literals_and_descriptions() {
        let source="<?php\nclass Item {}\n/**\n * @param list<Item> $items collection\n * @param positive-int $count\n * @param string $label informative text\n * @param array{\n *   id: int,\n *   item?: Item\n * } $shape shaped value\n * @param int $duplicate\n * @return 'ready'\n */\nfunction target(array $items,int $count,string $label,array $shape,int $duplicate):string {return 'ready';}";
        let updated = stable(source, false);
        for expected in [
            "@param list<Item> $items collection",
            "@param positive-int $count",
            "@param string $label informative text",
            "item?: Item",
            "} $shape shaped value",
            "@return 'ready'",
        ] {
            assert!(updated.contains(expected), "{updated}");
        }
        assert!(!updated.contains("@param int $duplicate"), "{updated}");
    }
    #[test]
    fn native_duplicates_are_removed_without_erasing_meaningful_return_and_property_docs() {
        let source="<?php\n/**\n * @param int $value\n * @return int meaningful return text\n */\nfunction target(int $value):int {return $value;}";
        let updated = stable(source, false);
        assert!(!updated.contains("@param"));
        assert!(updated.contains("@return int meaningful return text"));
        let source =
            "<?php class C {\n/**\n * @var string property explanation\n */\npublic int $value;\n}";
        let updated = stable(source, false);
        assert!(
            updated.contains("@var int property explanation"),
            "{updated}"
        );
    }
    #[test]
    fn preserves_known_covariant_and_unresolved_authored_types() {
        let source="<?php class Base {} class Child extends Base {}\n/**\n * @param Child $value refined child\n * @return UnindexedChild externally defined refinement\n */\nfunction target(Base $value):Base {return $value;}";
        let updated = stable(source, false);
        assert!(updated.contains("@param Child $value refined child"));
        assert!(updated.contains("@return UnindexedChild externally defined refinement"));
        let source="<?php class A {} class B {}\n/**\n * @param B $value authored description\n */\nfunction target(A $value):void {}";
        assert!(stable(source, true).contains("@param A $value authored description"));
    }
    #[test]
    fn unknown_inference_does_not_replace_authored_types_and_templates_stay_opaque() {
        let source="<?php\n/**\n * @template T\n * @param T $value generic value\n * @return T\n */\nfunction target(int $value) {return $unknown;}";
        let updated = stable(source, true);
        assert!(updated.contains("@param T $value generic value"));
        assert!(updated.contains("@return T"));
        let source="<?php\n/**\n * @param list<int> $value authored input\n * @return non-empty-string authored result\n */\nfunction target($value) {return 1;}";
        let updated = stable(source, true);
        assert!(updated.contains("@param list<int> $value authored input"));
        assert!(updated.contains("@return non-empty-string authored result"));
    }
    #[test]
    fn synchronizes_variadic_markers_prefixed_tags_and_implicit_nullable_defaults() {
        let source="<?php\n/**\n * @param positive-int $values elements\n * @phpstan-return non-empty-string precise result\n */\nfunction target(int ...$values):string {return 'ready';}";
        let updated = stable(source, false);
        assert!(updated.contains("@param positive-int ...$values elements"));
        assert!(updated.contains("@phpstan-return non-empty-string precise result"));
        let source =
            "<?php\n/**\n * @param int|null $value\n */\nfunction target(int $value=null):void {}";
        assert!(!stable(source, false).contains("@param"));
    }
    #[test]
    fn multiline_incompatible_types_keep_the_bound_variable_and_continuation_description() {
        let source="<?php\n/**\n * @param array{\n *   id: int\n * }\n * $value explanation\n * continued explanation\n */\nfunction target(int $value):void {}";
        let updated = stable(source, true);
        assert!(
            updated.contains("@param int $value explanation\n * continued explanation"),
            "{updated}"
        );
    }
}
