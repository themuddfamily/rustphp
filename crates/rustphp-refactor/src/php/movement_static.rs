//! Move one static member with semantic owner rewrites and preserved lexical
//! type/name bindings. Planning is read-only; unsupported dispatch/visibility
//! situations are refused rather than leaving proven references pointing back.
use crate::php::{
    members::{class_node, member_at, member_text},
    occurrences::{symbol_at, Symbol},
    syntax::{self, kind, sig_tokens, tkind, trimmed_range},
    EditSet, PhpRefactoring, PhpWorkspace,
};
use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::{
    db::MemberRef,
    model::{ClassKind, Visibility},
    names::NameContext,
    resolve_at, MemberKind, PhpType, Resolved,
};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Ordered endpoints avoid requiring `TextRange: Ord`. Identical ranges retain
/// the last semantic rewrite; callers explicitly prioritize enclosing edits.
#[derive(Default)]
struct Changes(BTreeMap<(TextSize, TextSize), String>);
impl Changes {
    fn new() -> Self {
        Self::default()
    }
    fn insert(&mut self, range: TextRange, replacement: String) {
        self.0.insert((range.start(), range.end()), replacement);
    }
    fn iter(&self) -> impl Iterator<Item = (TextRange, &String)> {
        self.0
            .iter()
            .map(|(&(start, end), replacement)| (TextRange::new(start, end), replacement))
    }
    fn keys(&self) -> impl Iterator<Item = TextRange> + '_ {
        self.0
            .keys()
            .map(|&(start, end)| TextRange::new(start, end))
    }
    fn into_edits(self) -> impl Iterator<Item = (TextRange, String)> {
        self.0
            .into_iter()
            .map(|((start, end), replacement)| (TextRange::new(start, end), replacement))
    }
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn fq(value: &str) -> String {
    format!("\\{}", value.trim_start_matches('\\'))
}
fn same(member: &MemberRef, owner: &str, kind_: MemberKind, name: &str) -> bool {
    member.class.fqn.eq_ignore_ascii_case(owner)
        && member.kind == kind_
        && if kind_ == MemberKind::Method {
            member.name.eq_ignore_ascii_case(name)
        } else {
            member.name == name
        }
}
fn context_class(root: &PhpSyntaxNode, node: &PhpSyntaxNode) -> Option<String> {
    let class = syntax::enclosing_class(node)?;
    let name = syntax::decl_name(&class)?;
    Some(NameContext::at(root, class.text_range().start()).resolve_class_name(name.text()))
}
fn owner_class(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    owner: &PhpSyntaxNode,
) -> Option<String> {
    let raw: String = sig_tokens(owner)
        .map(|token| token.text().to_string())
        .collect();
    match raw.to_ascii_lowercase().as_str() {
        "self" | "static" => context_class(root, owner),
        "parent" => ws.db.class(&context_class(root, owner)?)?.parent.clone(),
        _ => match resolve_at(ws.db, path, trimmed_range(owner).start()) {
            Some(Resolved::Class { fqn, .. }) => Some(fqn),
            _ => None,
        },
    }
}
fn visible(ws: &PhpWorkspace, visibility: Visibility, owner: &str, from: Option<&str>) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::Private => from.is_some_and(|from| from.eq_ignore_ascii_case(owner)),
        Visibility::Protected => from.is_some_and(|from| ws.db.is_subclass(from, owner)),
    }
}
fn runtime_scope(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    source: &str,
    kind_: MemberKind,
    name: &str,
    target: &str,
) -> Option<String> {
    let selected = ws.db.member(&PhpType::named(source), kind_, name)?;
    if selected.location.path == path
        && node
            .ancestors()
            .find(|ancestor| {
                matches!(
                    kind(ancestor),
                    Some(N::MethodDecl | N::PropertyItem | N::ConstItem)
                )
            })
            .is_some_and(|declaration| {
                declaration
                    .text_range()
                    .contains_range(selected.location.range)
            })
    {
        Some(target.into())
    } else {
        context_class(root, node)
    }
}
fn writable(path: &Path) -> Result<(), String> {
    if path.to_string_lossy().starts_with("phar:")
        || path.components().any(|part| part.as_os_str() == "vendor")
    {
        return Err("Library/archive declarations are not editable move targets".into());
    }
    for ancestor in path.ancestors() {
        if let Ok(metadata) = std::fs::symlink_metadata(ancestor) {
            if metadata.file_type().is_symlink() {
                return Err("Static members cannot be moved through symlinked paths".into());
            }
            if metadata.permissions().readonly() {
                return Err(format!("{} is read-only", ancestor.display()));
            }
        }
    }
    Ok(())
}
fn selector(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    let separator = node
        .children_with_tokens()
        .filter_map(|element| element.into_token())
        .find(|token| tkind(token) == T::DoubleColon)?;
    sig_tokens(node).find(|token| token.text_range().start() >= separator.text_range().end())
}
fn static_kind(node: &PhpSyntaxNode) -> Option<MemberKind> {
    match kind(node) {
        Some(N::StaticCall) => Some(MemberKind::Method),
        Some(N::StaticPropertyFetch) => Some(MemberKind::Property),
        Some(N::ClassConstFetch) => Some(MemberKind::Constant),
        _ => None,
    }
}
fn direct_member(
    class: &rustphp_semantic::php::model::ClassInfo,
    kind_: MemberKind,
    name: &str,
) -> bool {
    match kind_ {
        MemberKind::Method => class
            .methods
            .iter()
            .any(|item| item.name.eq_ignore_ascii_case(name)),
        MemberKind::Property => class.properties.iter().any(|item| item.name == name),
        MemberKind::Constant => class.constants.iter().any(|item| item.name == name),
        _ => false,
    }
}
fn strict(root: &PhpSyntaxNode) -> bool {
    root.children()
        .filter(|node| kind(node) == Some(N::DeclareStmt))
        .any(|node| {
            sig_tokens(&node)
                .collect::<Vec<_>>()
                .windows(3)
                .any(|tokens| {
                    tokens[0].text() == "strict_types"
                        && tokens[1].text() == "="
                        && tokens[2].text() == "1"
                })
        })
}
fn apply(text: &str, range: TextRange, changes: &Changes) -> String {
    let mut candidates: Vec<_> = changes
        .iter()
        .filter(|(edit, _)| range.contains_range(*edit))
        .collect();
    candidates.sort_by_key(|(edit, _)| (edit.start(), std::cmp::Reverse(edit.len())));
    let mut out = String::new();
    let mut at = range.start();
    for (edit, replacement) in candidates {
        if edit.start() < at {
            continue;
        }
        out.push_str(&text[TextRange::new(at, edit.start())]);
        out.push_str(replacement);
        at = edit.end();
    }
    out.push_str(&text[TextRange::new(at, range.end())]);
    out
}
fn contained(parts: &[TextRange], range: TextRange) -> bool {
    parts.iter().any(|part| part.contains_range(range))
}

/// Plans moving the selected static method/property/class constant to a named
/// project class. Static access owners, callable literals/arrays and PHPDoc
/// member owners are rewritten to the target's FQN, independent of imports.
pub fn move_static_member(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    target_class: &str,
) -> Result<PhpRefactoring, String> {
    let Symbol::Member {
        kind: member_kind,
        name,
        declaring: source,
        ..
    } = symbol_at(ws, path, offset, false).ok_or("Place the caret on a static member")?
    else {
        return Err("Place the caret on a static member".into());
    };
    if !matches!(
        member_kind,
        MemberKind::Method | MemberKind::Property | MemberKind::Constant
    ) {
        return Err("Only static methods, static properties and class constants can move".into());
    }
    let target = target_class.trim().trim_start_matches('\\');
    if target.is_empty() || !crate::php::is_namespace_name(target) {
        return Err("Enter a fully qualified target class".into());
    }
    if source.eq_ignore_ascii_case(target) {
        return Err("The target is the original declaring class".into());
    }
    let source_info = ws.db.class(&source).ok_or("Source class not found")?;
    if source_info.anonymous_id().is_some() {
        return Err("Anonymous class members cannot be relocated by class name".into());
    }
    let target_info = ws.db.class(target).ok_or("Target class not found")?;
    let target = target_info.fqn.as_str();
    if source_info.kind != ClassKind::Class || target_info.kind != ClassKind::Class {
        return Err(
            "Static member moves currently require named classes, not traits/interfaces/enums"
                .into(),
        );
    }
    let selected = ws
        .db
        .member(&PhpType::named(&source), member_kind, &name)
        .ok_or("Member declaration not found")?;
    if !selected.is_static || selected.magic {
        return Err("The selected member is not a declared static member".into());
    }
    if selected
        .method
        .as_ref()
        .is_some_and(|method| method.is_abstract)
    {
        return Err("Abstract method contracts cannot be moved".into());
    }
    if member_kind == MemberKind::Method && name.starts_with("__") {
        return Err("Magic methods must remain on their original class".into());
    }
    if member_kind == MemberKind::Property && target_info.is_readonly {
        return Err("A readonly class cannot declare static properties".into());
    }
    if ws
        .db
        .member(&PhpType::named(target), member_kind, &name)
        .is_some()
    {
        return Err(format!(
            "Target class {target} already declares or inherits {name}"
        ));
    }
    let source_path = selected.location.path.clone();
    let target_path = target_info.location.path.clone();
    if !ws.files.contains(&source_path) || !ws.files.contains(&target_path) {
        return Err("Both declarations must belong to the editable project workspace".into());
    }
    writable(&source_path)?;
    writable(&target_path)?;
    for (ancestor, _) in ws
        .db
        .hierarchy(&PhpType::named(&source))
        .into_iter()
        .skip(1)
    {
        if direct_member(&ancestor, member_kind, &name) {
            return Err(
                "The member overrides/inherits a hierarchy contract; use Pull Up/Push Down instead"
                    .into(),
            );
        }
    }
    for file in ws.files {
        if let Some(model) = ws.db.file_model(file) {
            for class in &model.classes {
                if !class.fqn.eq_ignore_ascii_case(&source)
                    && !class.fqn.eq_ignore_ascii_case(target)
                    && ws.db.is_subclass(&class.fqn, target)
                    && direct_member(class, member_kind, &name)
                {
                    return Err(
                        "The target has a descendant with a colliding member contract".into(),
                    );
                }
                if !class.fqn.eq_ignore_ascii_case(&source)
                    && ws.db.is_subclass(&class.fqn, &source)
                    && direct_member(class, member_kind, &name)
                {
                    return Err("A descendant redeclares this member; its hierarchy contract must remain intact".into());
                }
            }
        }
    }
    for class_name in [source.as_str(), target] {
        let count = ws
            .files
            .iter()
            .filter_map(|file| ws.db.file_model(file))
            .map(|model| {
                model
                    .classes
                    .iter()
                    .filter(|class| class.fqn.eq_ignore_ascii_case(class_name))
                    .count()
            })
            .sum::<usize>();
        if count > 1 {
            return Err(format!(
                "Class {class_name} has multiple editable declarations"
            ));
        }
    }
    let text = ws.text(&source_path).ok_or("Cannot read source file")?;
    let target_text = ws.text(&target_path).ok_or("Cannot read target file")?;
    let parsed = ws
        .db
        .parse(&source_path)
        .ok_or("Cannot parse source file")?;
    let target_parsed = ws
        .db
        .parse(&target_path)
        .ok_or("Cannot parse target file")?;
    if !parsed.errors().is_empty() || !target_parsed.errors().is_empty() {
        return Err("Repair parser errors before moving static members".into());
    }
    let root = parsed.syntax_node();
    let target_root = target_parsed.syntax_node();
    if strict(&root) != strict(&target_root) {
        return Err(
            "Different strict_types modes would change the moved member's contracts".into(),
        );
    }
    let member = member_at(&root, selected.location.range.start())
        .ok_or("Static member syntax not found")?;
    let (_, target_node) = class_node(ws, target).ok_or("Target class syntax not found")?;
    if source_path == target_path && member.text_range().contains_range(target_node.text_range()) {
        return Err("A member cannot move into a class declared inside itself".into());
    }
    let (whole, _) = member_text(&text, &member);
    let items: Vec<_> = member
        .children()
        .filter(|node| matches!(kind(node), Some(N::PropertyItem | N::ConstItem)))
        .collect();
    let (parts, deletion, grouped) = if items.len() > 1 {
        if sig_tokens(&member).any(|token| tkind(&token).is_comment())
            || member
                .descendants_with_tokens()
                .filter_map(|element| element.into_token())
                .any(|token| tkind(&token).is_comment())
        {
            return Err("Split commented grouped declarations before moving one member".into());
        }
        let index = items
            .iter()
            .position(|item| {
                sig_tokens(item).any(|token| token.text().trim_start_matches('$') == name)
            })
            .ok_or("Selected grouped item not found")?;
        let header = TextRange::new(whole.start(), trimmed_range(&items[0]).start());
        let item = trimmed_range(&items[index]);
        let deletion = if index == 0 {
            TextRange::new(item.start(), trimmed_range(&items[1]).start())
        } else {
            TextRange::new(trimmed_range(&items[index - 1]).end(), item.end())
        };
        (vec![header, item], deletion, true)
    } else {
        let mut deletion = syntax::statement_deletion(&text, &member);
        let line = syntax::line_start(&text, usize::from(whole.start()));
        let start = if text[line..usize::from(whole.start())].trim().is_empty() {
            TextSize::from(line as u32)
        } else {
            whole.start()
        };
        deletion = TextRange::new(deletion.start().min(start), deletion.end());
        (vec![whole], deletion, false)
    };
    let mut local = Changes::new();
    let mut changes: BTreeMap<PathBuf, Changes> = BTreeMap::new();
    let mut warnings = BTreeSet::new();
    lexical_bindings(
        ws,
        &source_path,
        &root,
        &member,
        &parts,
        &source,
        &source_info,
        &name,
        member_kind,
        target,
        &mut local,
        &mut warnings,
    )?;
    for file in ws.files {
        let Some(file_text) = ws.text(file) else {
            continue;
        };
        let Some(file_parse) = ws.db.parse(file) else {
            continue;
        };
        let file_root = file_parse.syntax_node();
        let mut references = Changes::new();
        code_references(
            ws,
            file,
            &file_root,
            &source,
            &name,
            member_kind,
            target,
            selected.visibility,
            source_info.is_final,
            &mut references,
            &mut warnings,
        )?;
        literal_references(
            ws,
            file,
            &file_root,
            &source,
            &name,
            member_kind,
            target,
            selected.visibility,
            &mut references,
            &mut warnings,
        )?;
        doc_references(
            ws,
            file,
            &file_root,
            &source,
            &name,
            member_kind,
            target,
            &mut references,
        );
        for (range, replacement) in references.into_edits() {
            if file == &source_path && contained(&parts, range) {
                local.insert(range, replacement.clone());
            }
            if file != &source_path || !deletion.contains_range(range) {
                changes
                    .entry(file.clone())
                    .or_default()
                    .insert(range, replacement);
            }
        }
        let _ = file_text;
    }
    let mut moved = parts
        .iter()
        .map(|part| apply(&text, *part, &local))
        .collect::<String>();
    if grouped {
        moved.push(';');
    }
    let source_indent = syntax::indent_at(&text, usize::from(whole.start()));
    moved = moved
        .replace("\r\n", "\n")
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                line.to_string()
            } else {
                line.strip_prefix(&source_indent)
                    .unwrap_or(line)
                    .to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut edits = EditSet::default();
    edits.add(&source_path, deletion, "");
    insert(&mut edits, &target_path, &target_text, &target_node, &moved)?;
    for (file, file_changes) in changes {
        writable(&file)?;
        for (range, replacement) in file_changes.into_edits() {
            edits.add(&file, range, replacement);
        }
    }
    Ok(PhpRefactoring {
        title: format!("Move static {name} to {target}"),
        ops: edits.into_ops()?,
        warnings: warnings.into_iter().collect(),
    })
}

#[allow(clippy::too_many_arguments)]
fn code_references(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    source: &str,
    name: &str,
    kind_: MemberKind,
    target: &str,
    visibility: Visibility,
    source_final: bool,
    out: &mut Changes,
    warnings: &mut BTreeSet<String>,
) -> Result<(), String> {
    for node in root.descendants() {
        if let Some(reference_kind) = static_kind(&node) {
            if reference_kind != kind_ {
                continue;
            }
            let Some(token) = selector(&node) else {
                continue;
            };
            let resolved = resolve_at(ws.db, path, token.text_range().start());
            if let Some(Resolved::Member(member)) = &resolved {
                if !same(member, source, kind_, name) {
                    continue;
                }
                let owner = node.first_child().ok_or("Missing static reference owner")?;
                if kind(&owner) != Some(N::Name) {
                    return Err(format!("A proven reference to {source}::{name} uses an evaluated class expression; make that reference explicit before moving"));
                }
                let raw: String = sig_tokens(&owner)
                    .map(|token| token.text().to_string())
                    .collect();
                if raw.eq_ignore_ascii_case("static") && !source_final {
                    return Err("Late-bound static references require a final source class".into());
                }
                let from = runtime_scope(ws, path, root, &node, source, kind_, name, target);
                if !visible(ws, visibility, target, from.as_deref()) {
                    return Err(format!(
                        "Moving {name} would make a {} reference inaccessible",
                        path.display()
                    ));
                }
                out.insert(trimmed_range(&owner), fq(target));
            } else {
                let token_name = token.text().trim_start_matches('$');
                let owner = node.first_child();
                let known_source = owner
                    .as_ref()
                    .and_then(|owner| owner_class(ws, path, root, owner))
                    .is_some_and(|owner| owner.eq_ignore_ascii_case(source));
                let dynamic_selector = tkind(&token) == T::Variable && kind_ == MemberKind::Method
                    || node
                        .descendants()
                        .any(|child| kind(&child) == Some(N::VariableVariable));
                if dynamic_selector && (known_source || resolved.is_none())
                    || resolved.is_none()
                        && (token_name == name
                            || kind_ == MemberKind::Method && token_name.eq_ignore_ascii_case(name))
                {
                    warnings.insert(format!(
                        "Unresolved/dynamic {} reference at {}:{} may require manual migration",
                        name,
                        path.display(),
                        u32::from(token.text_range().start())
                    ));
                }
            }
        } else if matches!(
            kind(&node),
            Some(
                N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch
            )
        ) {
            let selector = node
                .children()
                .find(|child| kind(child) == Some(N::Identifier));
            if selector.is_none() && kind_ == MemberKind::Method {
                warnings.insert(format!(
                    "Dynamic object method dispatch in {} may reference {name}; review it before applying the move",
                    path.display()
                ));
            }
            if let Some(selector) = selector {
                if let Some(Resolved::Member(member)) =
                    resolve_at(ws.db, path, trimmed_range(&selector).start())
                {
                    if same(&member, source, kind_, name) {
                        return Err("Object-mediated static member references must be converted to explicit class references before moving, so receiver effects/lifetime are not dropped".into());
                    }
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lexical_bindings(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    member: &PhpSyntaxNode,
    parts: &[TextRange],
    source: &str,
    source_info: &rustphp_semantic::php::model::ClassInfo,
    name: &str,
    kind_: MemberKind,
    target: &str,
    out: &mut Changes,
    warnings: &mut BTreeSet<String>,
) -> Result<(), String> {
    let source_names = NameContext::at(root, member.text_range().start());
    let target_info = ws.db.class(target).ok_or("Target class disappeared")?;
    let target_parse = ws
        .db
        .parse(&target_info.location.path)
        .ok_or("Cannot read target namespace context")?;
    let target_names = NameContext::at(
        &target_parse.syntax_node(),
        target_info.location.range.start(),
    );
    for node in member.descendants() {
        if !contained(parts, trimmed_range(&node)) {
            continue;
        }
        if matches!(
            kind(&node),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass)
        ) {
            return Err("Nested class declarations require their original lexical scope".into());
        }
        if kind(&node) == Some(N::FuncCall) {
            if let Some(function) = node.first_child() {
                let raw: String = sig_tokens(&function)
                    .map(|token| token.text().to_string())
                    .collect();
                let builtin = raw.trim_start_matches('\\').to_ascii_lowercase();
                let shadowed = !raw.starts_with('\\')
                    && (source_names
                        .functions
                        .get(&raw.to_ascii_lowercase())
                        .is_some_and(|fqn| {
                            !fqn.trim_start_matches('\\').eq_ignore_ascii_case(&builtin)
                        })
                        || !source_names.namespace.is_empty()
                            && ws
                                .db
                                .function(&format!("{}\\{builtin}", source_names.namespace))
                                .is_some());
                if !shadowed {
                    if matches!(
                        builtin.as_str(),
                        "forward_static_call" | "forward_static_call_array"
                    ) {
                        return Err(
                            "Forwarding callback dispatch requires the original called-class scope"
                                .into(),
                        );
                    }
                    let no_args = node
                        .children()
                        .find(|child| kind(child) == Some(N::ArgList))
                        .is_some_and(|list| {
                            !list.children().any(|child| kind(&child) == Some(N::Arg))
                        });
                    if no_args
                        && matches!(
                            builtin.as_str(),
                            "get_called_class" | "get_class" | "get_parent_class"
                        )
                    {
                        if builtin == "get_called_class" && !source_info.is_final {
                            return Err(
                                "get_called_class() requires a final source class before moving"
                                    .into(),
                            );
                        }
                        let value = if builtin == "get_parent_class" {
                            source_info
                                .parent
                                .as_deref()
                                .map(quote)
                                .unwrap_or_else(|| "false".into())
                        } else {
                            quote(source)
                        };
                        out.insert(trimmed_range(&node), value);
                    }
                }
            }
        }
        if kind(&node) == Some(N::Name) {
            let raw: String = sig_tokens(&node)
                .map(|token| token.text().to_string())
                .collect();
            let lower = raw.to_ascii_lowercase();
            let owner = if matches!(lower.as_str(), "self" | "static") {
                if lower == "static" && !source_info.is_final {
                    return Err(
                        "Late static binding in the moved member requires a final source class"
                            .into(),
                    );
                }
                Some(source.to_string())
            } else if lower == "parent" {
                Some(
                    source_info
                        .parent
                        .clone()
                        .ok_or("parent has no declaring parent")?,
                )
            } else {
                None
            };
            if let Some(owner) = owner {
                if node
                    .parent()
                    .is_some_and(|parent| kind(&parent) == Some(N::StaticCall))
                {
                    let parent = node.parent().unwrap();
                    if lower == "parent" {
                        return Err("Forwarding parent method calls must keep their original called-class scope".into());
                    }

                    let token = selector(&parent)
                        .ok_or("Dynamic lexical static call cannot be rebound safely")?;
                    if tkind(&token) == T::Variable {
                        return Err("Dynamic self/parent/static method calls need their original declaring scope".into());
                    }
                    let resolved = resolve_at(ws.db, path, token.text_range().start());
                    let recursive = matches!(&resolved,Some(Resolved::Member(found))if same(found,source,kind_,name));
                    if !recursive && !source_info.is_final {
                        return Err("Forwarding self/parent method calls require a final source class before moving".into());
                    }
                }
                out.insert(trimmed_range(&node), fq(&owner));
                continue;
            }
            if matches!(
                lower.as_str(),
                "int"
                    | "float"
                    | "string"
                    | "bool"
                    | "true"
                    | "false"
                    | "null"
                    | "mixed"
                    | "never"
                    | "void"
                    | "array"
                    | "object"
                    | "iterable"
                    | "callable"
            ) {
                continue;
            }
            if out.keys().any(|range| {
                range.contains_range(trimmed_range(&node)) && range != trimmed_range(&node)
            }) {
                continue;
            }
            match resolve_at(ws.db, path, trimmed_range(&node).start()) {
                Some(Resolved::Class { fqn, .. }) => {
                    out.insert(trimmed_range(&node), fq(&fqn));
                }
                Some(Resolved::Function { fqn, function }) => {
                    if function.is_none()
                        && !source_names.namespace.is_empty()
                        && !raw.starts_with('\\')
                        && !raw.contains('\\')
                        && !source_names
                            .functions
                            .contains_key(&raw.to_ascii_lowercase())
                    {
                        if source_names.namespace == target_names.namespace
                            && !target_names
                                .functions
                                .contains_key(&raw.to_ascii_lowercase())
                        {
                            continue;
                        }

                        return Err(format!("Unresolved function {raw} has a namespace/global fallback that cannot be relocated safely"));
                    }
                    if function
                        .as_ref()
                        .is_some_and(|function| function.location.path == path)
                    {
                        warnings.insert(format!("Moved member retains function {fqn} from {}; keep that file autoloaded",path.display()));
                    }
                    out.insert(trimmed_range(&node), fq(&fqn));
                }
                Some(Resolved::Constant { fqn, constant }) => {
                    if constant.is_none()
                        && !source_names.namespace.is_empty()
                        && !raw.starts_with('\\')
                        && !raw.contains('\\')
                        && !source_names.constants.contains_key(&raw)
                    {
                        if source_names.namespace == target_names.namespace
                            && !target_names.constants.contains_key(&raw)
                        {
                            continue;
                        }

                        return Err(format!("Unresolved constant {raw} has a namespace/global fallback that cannot be relocated safely"));
                    }
                    out.insert(trimmed_range(&node), fq(&fqn));
                }
                _ => {}
            }
        }
        if matches!(
            kind(&node),
            Some(
                N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch
            )
        ) {
            let identifier = node
                .children()
                .find(|child| kind(child) == Some(N::Identifier));
            let Some(identifier) = identifier else {
                return Err(
                    "Dynamic object member access needs the original class visibility scope".into(),
                );
            };
            if let Some(Resolved::Member(dependency)) =
                resolve_at(ws.db, path, trimmed_range(&identifier).start())
            {
                if !visible(
                    ws,
                    dependency.visibility,
                    &dependency.class.fqn,
                    Some(target),
                ) {
                    return Err(format!(
                        "Moved member depends on inaccessible {}::{}",
                        dependency.class.fqn, dependency.name
                    ));
                }
            }
        }
        if kind(&node) == Some(N::NewExpr) {
            if let Some(class) = node
                .first_child()
                .and_then(|owner| owner_class(ws, path, root, &owner))
            {
                if let Some(constructor) =
                    ws.db
                        .member(&PhpType::named(&class), MemberKind::Method, "__construct")
                {
                    if !visible(
                        ws,
                        constructor.visibility,
                        &constructor.class.fqn,
                        Some(target),
                    ) {
                        return Err(format!(
                            "The moved member would lose constructor visibility for {class}"
                        ));
                    }
                }
            }
        }
        if kind(&node) == Some(N::ArrayExpr) {
            let items: Vec<_> = node
                .children()
                .filter(|child| kind(child) == Some(N::ArrayItem))
                .collect();
            if items.len() == 2 {
                if let (Some(owner), Some(method)) =
                    (items[0].children().next(), items[1].children().next())
                {
                    if let (Some((class, _, _)), Some(method)) = (
                        literal_owner(ws, path, root, &owner),
                        literal_value(&method),
                    ) {
                        if let Some(dependency) =
                            ws.db
                                .member(&PhpType::named(&class), MemberKind::Method, &method)
                        {
                            if !same(&dependency, source, kind_, name)
                                && !visible(
                                    ws,
                                    dependency.visibility,
                                    &dependency.class.fqn,
                                    Some(target),
                                )
                            {
                                return Err(format!(
                                    "A callable array depends on inaccessible {}::{}",
                                    dependency.class.fqn, dependency.name
                                ));
                            }
                        }
                    }
                }
            }
        }
        if let Some(token) = static_kind(&node).and_then(|_| selector(&node)) {
            if let Some(Resolved::Member(dependency)) =
                resolve_at(ws.db, path, token.text_range().start())
            {
                if !same(&dependency, source, kind_, name) {
                    if !visible(
                        ws,
                        dependency.visibility,
                        &dependency.class.fqn,
                        Some(target),
                    ) {
                        return Err(format!("Moved member depends on inaccessible {:?} {}::{}; move that dependency or change its accessibility explicitly",dependency.visibility,dependency.class.fqn,dependency.name));
                    }
                    warnings.insert(format!(
                        "Moved member retains dependency {}::{}",
                        dependency.class.fqn, dependency.name
                    ));
                }
            }
        }
    }
    for token in member
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
    {
        if !contained(parts, token.text_range()) {
            continue;
        }
        if tkind(&token) == T::Variable && token.text() == "$this" {
            return Err("A static member using $this cannot be relocated safely".into());
        }
        if tkind(&token).is_magic_constant() {
            let nested = token
                .parent_ancestors()
                .take_while(|node| node != member)
                .any(|node| {
                    matches!(
                        kind(&node),
                        Some(N::Closure | N::ArrowFunction | N::FunctionDecl)
                    )
                });
            let value = match token.text().to_ascii_lowercase().as_str() {
                "__file__" => quote(&path.to_string_lossy()),
                "__dir__" => quote(&path.parent().unwrap_or(Path::new(".")).to_string_lossy()),
                "__line__" => (ws.text(path).unwrap_or_default()
                    [..usize::from(token.text_range().start())]
                    .matches('\n')
                    .count()
                    + 1)
                .to_string(),
                "__class__" => quote(source),
                "__namespace__" => quote(&source_names.namespace),
                "__trait__" => quote(""),
                "__method__" | "__function__" if nested => {
                    return Err(
                        "Nested callable magic names need their original declaration".into(),
                    )
                }
                "__method__" => quote(&if kind_ == MemberKind::Method {
                    format!("{source}::{name}")
                } else {
                    String::new()
                }),
                "__function__" => quote(if kind_ == MemberKind::Method {
                    name
                } else {
                    ""
                }),
                _ => return Err("Unsupported context-dependent magic constant".into()),
            };
            out.insert(token.text_range(), value);
        }
    }
    // PHPDoc types are lexical too; source alias/namespace names must not bind
    // accidentally to the target class's imports.
    for token in root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| tkind(token) == T::DocComment && contained(parts, token.text_range()))
    {
        let own_templates = rustphp_semantic::php::phpdoc::template_names(token.text());
        for (word_range, word) in words(token.text()) {
            let following = token.text()[word_range.1..].trim_start();
            if following.starts_with("?:")
                || following.starts_with(':') && !following.starts_with("::")
                || token.text()[..word_range.0]
                    .rsplit(char::is_whitespace)
                    .next()
                    .is_some_and(|prefix| prefix.contains("://"))
            {
                continue;
            }

            if own_templates.iter().any(|template| template == word) {
                continue;
            }
            if source_info
                .templates
                .iter()
                .any(|(template, _)| template == word)
            {
                return Err(
                    "A class-scoped PHPDoc template cannot be rebound to another class implicitly"
                        .into(),
                );
            }
            if word.starts_with('$') || word.ends_with(':') && !word.contains("::") {
                continue;
            }
            let (owner, _) = word.split_once("::").unwrap_or((word, ""));
            let lower = owner.to_ascii_lowercase();
            if matches!(lower.as_str(), "self" | "parent" | "static")
                && !word.contains("::")
                && !doc_type_word(token.text(), word_range.0)
            {
                continue;
            }
            if lower == "static"
                && !source_info.is_final
                && doc_type_word(token.text(), word_range.0)
            {
                return Err(
                    "Late-static PHPDoc types require a final source class before moving".into(),
                );
            }

            if rustphp_semantic::php::types::keyword_type(owner).is_some()
                && !matches!(lower.as_str(), "self" | "parent" | "static")
                || owner
                    .chars()
                    .next()
                    .is_some_and(|character| character.is_ascii_digit())
                || matches!(lower.as_str(), "min" | "max")
            {
                continue;
            }
            let position = token.text_range().start() + TextSize::from(word_range.0 as u32);
            let fqn = if matches!(lower.as_str(), "self" | "static") {
                Some(source.to_string())
            } else if lower == "parent" {
                source_info.parent.clone()
            } else {
                match resolve_at(ws.db, path, position) {
                    Some(Resolved::Class { fqn, .. }) => Some(fqn),
                    Some(Resolved::Member(found)) => Some(found.class.fqn.clone()),
                    Some(Resolved::Function { fqn, .. }) | Some(Resolved::Constant { fqn, .. }) => {
                        Some(fqn)
                    }
                    _ => {
                        if word.contains("::")
                            || doc_type_word(token.text(), word_range.0)
                            || source_names.classes.contains_key(&lower)
                        {
                            Some(source_names.resolve_class_name(owner))
                        } else {
                            None
                        }
                    }
                }
            };
            if let Some(fqn) = fqn {
                out.insert(
                    TextRange::new(position, position + TextSize::from(owner.len() as u32)),
                    fq(&fqn),
                );
            }
        }
    }
    Ok(())
}

fn decode(raw: &str) -> Option<String> {
    let quote = raw.chars().next()?;
    let inner = raw.get(1..raw.len().checked_sub(1)?)?;
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let next = chars.next()?;
        if quote == '\'' {
            if matches!(next, '\\' | '\'') {
                out.push(next);
            } else {
                out.push('\\');
                out.push(next);
            }
            continue;
        }
        match next {
            '\\' | '"' | '$' => out.push(next),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            'e' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            '0'..='7' => {
                let mut value = next.to_digit(8)?;
                for _ in 0..2 {
                    if let Some(digit) = chars.peek().and_then(|c| c.to_digit(8)) {
                        chars.next();
                        value = value * 8 + digit;
                    } else {
                        break;
                    }
                }
                out.push(char::from_u32(value & 255)?);
            }
            'x' => {
                let mut value = 0;
                let mut count = 0;
                for _ in 0..2 {
                    if let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) {
                        chars.next();
                        value = value * 16 + digit;
                        count += 1;
                    } else {
                        break;
                    }
                }
                if count == 0 {
                    out.push_str("\\x");
                } else {
                    out.push(char::from_u32(value)?);
                }
            }
            'u' if chars.peek() == Some(&'{') => {
                chars.next();
                let mut value = String::new();
                while let Some(&c) = chars.peek() {
                    chars.next();
                    if c == '}' {
                        break;
                    }
                    value.push(c);
                }
                out.push(char::from_u32(u32::from_str_radix(&value, 16).ok()?)?);
            }
            c => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    Some(out)
}
fn literal_value(node: &PhpSyntaxNode) -> Option<String> {
    let tokens: Vec<_> = sig_tokens(node).collect();
    (tokens.len() == 1 && tkind(&tokens[0]) == T::ConstantEncapsedString)
        .then(|| decode(tokens[0].text()))
        .flatten()
}
fn literal_owner(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Option<(String, TextRange, bool)> {
    if let Some(class) = literal_value(node) {
        return Some((
            class.trim_start_matches('\\').to_string(),
            trimmed_range(node),
            true,
        ));
    }
    if kind(node) == Some(N::ClassConstFetch)
        && selector(node).is_some_and(|token| token.text().eq_ignore_ascii_case("class"))
    {
        let owner = node.first_child()?;
        return Some((
            owner_class(ws, path, root, &owner)?,
            trimmed_range(&owner),
            false,
        ));
    }
    None
}
#[allow(clippy::too_many_arguments)]
fn literal_references(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    source: &str,
    name: &str,
    kind_: MemberKind,
    target: &str,
    visibility: Visibility,
    out: &mut Changes,
    warnings: &mut BTreeSet<String>,
) -> Result<(), String> {
    for token in root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| tkind(token) == T::ConstantEncapsedString)
    {
        let Some(value) = decode(token.text()) else {
            continue;
        };
        let Some((class, member)) = value.rsplit_once("::") else {
            continue;
        };
        let member_name = member.trim_start_matches('$');
        let expected = if kind_ == MemberKind::Method {
            member_name.eq_ignore_ascii_case(name)
        } else {
            member_name == name
        };
        if !expected {
            continue;
        }
        let Some(found) =
            ws.db
                .member(&PhpType::named(class.trim_start_matches('\\')), kind_, name)
        else {
            continue;
        };
        if !same(&found, source, kind_, name) {
            continue;
        }
        if !visible(
            ws,
            visibility,
            target,
            token
                .parent()
                .as_ref()
                .and_then(|node| runtime_scope(ws, path, root, node, source, kind_, name, target))
                .as_deref(),
        ) {
            return Err("A moved callable/string reference would lose member visibility".into());
        }
        out.insert(token.text_range(), quote(&format!("{target}::{member}")));
    }
    for node in root.descendants() {
        let mut owners = Vec::new();
        if kind_ == MemberKind::Method && kind(&node) == Some(N::ArrayExpr) {
            let items: Vec<_> = node
                .children()
                .filter(|child| kind(child) == Some(N::ArrayItem))
                .collect();
            if items.len() == 2 {
                if let (Some(owner), Some(method)) =
                    (items[0].children().next(), items[1].children().next())
                {
                    if literal_value(&method)
                        .is_some_and(|method| method.eq_ignore_ascii_case(name))
                    {
                        owners.push(owner);
                    }
                }
            }
        }
        if matches!(kind(&node), Some(N::FuncCall | N::NewExpr)) {
            let Some(function) = node.first_child() else {
                continue;
            };
            let resolved = resolve_at(ws.db, path, trimmed_range(&function).start());
            let accepted = match resolved {
                Some(Resolved::Function { fqn, .. }) => match kind_ {
                    MemberKind::Method => fqn.eq_ignore_ascii_case("method_exists"),
                    MemberKind::Property => fqn.eq_ignore_ascii_case("property_exists"),
                    _ => false,
                },
                Some(Resolved::Class { fqn, .. }) => match kind_ {
                    MemberKind::Method => fqn.eq_ignore_ascii_case("ReflectionMethod"),
                    MemberKind::Property => fqn.eq_ignore_ascii_case("ReflectionProperty"),
                    MemberKind::Constant => fqn.eq_ignore_ascii_case("ReflectionClassConstant"),
                    _ => false,
                },
                _ => false,
            };
            if accepted {
                if let Some(list) = node
                    .children()
                    .find(|child| kind(child) == Some(N::ArgList))
                {
                    let args: Vec<_> = list
                        .children()
                        .filter(|child| kind(child) == Some(N::Arg))
                        .filter_map(|arg| arg.children().find(syntax::is_expr))
                        .collect();
                    if args.len() >= 2
                        && literal_value(&args[1]).is_some_and(|member| {
                            if kind_ == MemberKind::Method {
                                member.eq_ignore_ascii_case(name)
                            } else {
                                member == name
                            }
                        })
                    {
                        owners.push(args[0].clone());
                    }
                }
            }
        }
        for owner in owners {
            let Some((class, range, is_string)) = literal_owner(ws, path, root, &owner) else {
                if rustphp_semantic::php::type_at(ws.db, path, trimmed_range(&owner).start())
                    .and_then(|ty| ws.db.member(&ty, kind_, name))
                    .is_some_and(|member| same(&member, source, kind_, name))
                {
                    return Err("A proven object/dynamic callable reference must be made an explicit class callable before moving, so its receiver lifetime is preserved".into());
                }
                warnings.insert(format!(
                    "Dynamic/object callable or reflection reference to {name} in {} needs review",
                    path.display()
                ));
                continue;
            };
            let Some(found) = ws.db.member(&PhpType::named(&class), kind_, name) else {
                continue;
            };
            if !same(&found, source, kind_, name) {
                continue;
            }
            if !visible(
                ws,
                visibility,
                target,
                runtime_scope(ws, path, root, &node, source, kind_, name, target).as_deref(),
            ) {
                return Err(
                    "Moving the member would make a callable/reflection reference inaccessible"
                        .into(),
                );
            }
            out.insert(range, if is_string { quote(target) } else { fq(target) });
        }
    }
    Ok(())
}

/// Word ranges for PHPDoc; namespace/member separators are part of one word.
fn words(text: &str) -> Vec<((usize, usize), &str)> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, character)) = chars.next() {
        if matches!(character, '\'' | '"') {
            let mut escaped = false;
            while let Some((_, next)) = chars.next() {
                if next == character && !escaped {
                    break;
                }
                if next == '\\' && !escaped {
                    escaped = true;
                } else {
                    escaped = false;
                }
            }
            continue;
        }
        let is_word = |index: usize, c: char| {
            c.is_alphanumeric()
                || matches!(c, '_' | '\\' | '$' | '-')
                || c == ':'
                    && (text.as_bytes().get(index.wrapping_sub(1)) == Some(&b':')
                        || text.as_bytes().get(index + 1) == Some(&b':'))
        };
        if !is_word(start, character) {
            continue;
        }
        let mut end = start + character.len_utf8();
        while let Some(&(index, next)) = chars.peek() {
            if is_word(index, next) {
                chars.next();
                end = index + next.len_utf8();
            } else {
                break;
            }
        }
        out.push(((start, end), &text[start..end]));
    }
    out
}
fn doc_type_word(text: &str, position: usize) -> bool {
    let line = text[..position].rfind('\n').map_or(0, |index| index + 1);
    let Some(tag_at) = text[line..position].rfind('@').map(|index| line + index) else {
        return false;
    };
    let tag_end = text[tag_at..]
        .find(char::is_whitespace)
        .map_or(text.len(), |index| tag_at + index);
    let tag = text[tag_at + 1..tag_end].rsplit('-').next().unwrap_or("");
    if !matches!(
        tag,
        "param"
            | "return"
            | "var"
            | "throws"
            | "property"
            | "read"
            | "write"
            | "method"
            | "extends"
            | "implements"
            | "use"
            | "mixin"
    ) {
        return false;
    }
    let mut start = tag_end + text[tag_end..].len() - text[tag_end..].trim_start().len();
    if tag == "method" && text[start..].starts_with("static ") {
        start += 6;
        start += text[start..].len() - text[start..].trim_start().len();
    }
    let mut depth = 0usize;
    let mut end = text.len();
    for (index, character) in text[start..].char_indices() {
        let absolute = start + index;
        if matches!(character, '<' | '(' | '{' | '[') {
            depth += 1;
        } else if matches!(character, '>' | ')' | '}' | ']') {
            depth = depth.saturating_sub(1);
        } else if character.is_whitespace() && depth == 0 {
            let next = text[absolute..].trim_start().chars().next();
            let previous = text[start..absolute].trim_end().chars().last();
            if !matches!(next, Some('|' | '&' | ':')) && !matches!(previous, Some('|' | '&' | ':'))
            {
                end = absolute;
                break;
            }
        }
    }
    position >= start && position < end
}
#[allow(clippy::too_many_arguments)]
fn doc_references(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    source: &str,
    name: &str,
    kind_: MemberKind,
    target: &str,
    out: &mut Changes,
) {
    for token in root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| tkind(token) == T::DocComment)
    {
        for ((start, _), word) in words(token.text()) {
            let Some((owner, member)) = word.split_once("::") else {
                continue;
            };
            if member.trim_start_matches('$') != name
                && !(kind_ == MemberKind::Method && member.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let fqn = if owner.eq_ignore_ascii_case("self") || owner.eq_ignore_ascii_case("static")
            {
                token
                    .parent()
                    .as_ref()
                    .and_then(|node| context_class(root, node))
            } else if owner.eq_ignore_ascii_case("parent") {
                token
                    .parent()
                    .as_ref()
                    .and_then(|node| context_class(root, node))
                    .and_then(|class| ws.db.class(&class))
                    .and_then(|class| class.parent.clone())
            } else {
                Some(NameContext::at(root, token.text_range().start()).resolve_class_name(owner))
            };
            let Some(class) = fqn else {
                continue;
            };
            let Some(found) = ws.db.member(&PhpType::named(&class), kind_, name) else {
                continue;
            };
            if !same(&found, source, kind_, name) {
                continue;
            }
            let position = token.text_range().start() + TextSize::from(start as u32);
            out.insert(
                TextRange::new(position, position + TextSize::from(owner.len() as u32)),
                fq(target),
            );
        }
    }
    let _ = path;
}
fn insert(
    edits: &mut EditSet,
    path: &Path,
    text: &str,
    class: &PhpSyntaxNode,
    member: &str,
) -> Result<(), String> {
    let body = class
        .children()
        .find(|node| kind(node) == Some(N::MemberList))
        .ok_or("Target has no class body")?;
    let close = syntax::child_token(&body, T::RBrace).ok_or("Target has no closing brace")?;
    let base = syntax::indent_at(text, usize::from(trimmed_range(class).start()));
    let indent = format!("{base}{}", syntax::indent_unit(text));
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let formatted = member
        .lines()
        .map(|line| format!("{indent}{line}"))
        .collect::<Vec<_>>()
        .join(newline);
    let at = usize::from(close.text_range().start());
    let line = syntax::line_start(text, at);
    if text[line..at].trim().is_empty() {
        edits.add(
            path,
            TextRange::empty(TextSize::from(line as u32)),
            format!("{newline}{formatted}{newline}"),
        );
    } else {
        edits.add(
            path,
            TextRange::empty(close.text_range().start()),
            format!("{newline}{formatted}{newline}{base}"),
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "movement_static_tests.rs"]
mod tests;
