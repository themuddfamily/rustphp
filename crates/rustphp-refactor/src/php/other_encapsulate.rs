//! Encapsulation plans for real PHP properties. Project files are never written.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::model::{ClassKind, Visibility};
use rustphp_semantic::php::{MemberKind, PhpType, Resolved, resolve_at, type_at};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::super::members::{class_node, insert_member, member_text};
use super::super::occurrences::{Symbol, symbol_at};
use super::super::syntax::{
    decl_name, enclosing_class, indent_at, kind, scope_of, sig_tokens, tkind, trimmed_range,
};
use super::super::{
    EditSet, PhpRefactoring, PhpWorkspace, apply_edits, is_identifier, is_reserved_class_name,
};

#[derive(Clone, Debug)]
pub struct EncapsulateFieldOptions {
    /// Empty selects get + the capitalized property name.
    pub getter_name: String,
    /// Empty selects set + the capitalized property name. Ignored for readonly.
    pub setter_name: String,
    /// Backing property visibility. Accessors remain public for migrated callers.
    pub visibility: Visibility,
}
impl Default for EncapsulateFieldOptions {
    fn default() -> Self {
        Self {
            getter_name: String::new(),
            setter_name: String::new(),
            visibility: Visibility::Private,
        }
    }
}

#[derive(Clone)]
struct Access {
    node: PhpSyntaxNode,
    receiver: PhpSyntaxNode,
    connector: &'static str,
}
#[derive(Clone)]
enum Operation {
    Read,
    Set { value: PhpSyntaxNode, bind: bool },
    Mutate { array: bool },
    CoalesceSet { value: PhpSyntaxNode },
    Reference,
    Has,
    Empty,
    Clear,
    Peek,
}
#[derive(Clone)]
struct Action {
    node: PhpSyntaxNode,
    access: Access,
    operation: Operation,
}

/// Hide a declared or promoted property and migrate proven project usages.
/// Internal declaring-class accesses retain their direct backing-field semantics.
pub fn encapsulate_field(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    offset: TextSize,
    options: &EncapsulateFieldOptions,
) -> Result<PhpRefactoring, String> {
    let Symbol::Member {
        kind: MemberKind::Property,
        name,
        declaring,
        ..
    } = symbol_at(ws, path, offset, false).ok_or("Select a declared property")?
    else {
        return Err("Select a declared property".into());
    };
    let class = ws
        .db
        .class(&declaring)
        .ok_or("Cannot resolve the declaring class")?;
    if class.kind != ClassKind::Class {
        return Err(
            "Encapsulation requires a concrete class property, not a trait/interface/enum property"
                .into(),
        );
    }
    let property = class
        .property(&name)
        .ok_or("Cannot resolve the declared property")?;
    if property.magic {
        return Err(
            "PHPDoc and virtual properties have no backing declaration to encapsulate".into(),
        );
    }
    let (file, class_syntax) =
        class_node(ws, &declaring).ok_or("Cannot locate the declaring class")?;
    if !ws.files.contains(&file) {
        return Err("Library properties cannot be encapsulated".into());
    }
    let text = ws.text(&file).ok_or("Cannot read the property file")?;
    let parsed = ws.db.parse(&file).ok_or("Cannot parse the property file")?;
    if !parsed.ok() {
        return Err("Fix declaration syntax errors before encapsulating".into());
    }
    if parsed.syntax_node().text().to_string() != text.as_ref()
        || class_syntax
            .ancestors()
            .last()
            .is_none_or(|root| root.text().to_string() != text.as_ref())
    {
        return Err("The declaring PHP buffer changed while planning".into());
    }
    let token = significant_token_at(&parsed.syntax_node(), property.location.range.start())
        .ok_or("Cannot locate the property")?;
    let declaration = token
        .parent_ancestors()
        .find(|n| matches!(kind(n), Some(N::PropertyDecl | N::Param)))
        .ok_or("Cannot locate a declared/promoted property")?;
    if declaration
        .descendants()
        .any(|n| kind(&n) == Some(N::PropertyHookList))
        || sig_tokens(&declaration)
            .any(|t| matches!(tkind(&t), T::PublicSet | T::ProtectedSet | T::PrivateSet))
    {
        return Err("Hooked and asymmetric-set properties need an explicit accessor policy before encapsulation".into());
    }
    let readonly = property.readonly || class.is_readonly;
    let mut chars = name.chars();
    let suffix = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default()
        + chars.as_str();
    let getter = if options.getter_name.trim().is_empty() {
        format!("get{suffix}")
    } else {
        options.getter_name.trim().into()
    };
    let setter = if options.setter_name.trim().is_empty() {
        format!("set{suffix}")
    } else {
        options.setter_name.trim().into()
    };
    for method in [&getter, &setter]
        .into_iter()
        .take(if readonly { 1 } else { 2 })
    {
        if !is_identifier(method) || is_reserved_class_name(method) || method.starts_with("__") {
            return Err("Choose ordinary PHP accessor method names".into());
        }
    }
    for prefix in [
        "update",
        "updateArray",
        "coalesceSet",
        "reference",
        "bind",
        "has",
        "isEmpty",
        "unset",
        "peek",
    ] {
        let reserved = format!("{prefix}{suffix}");
        if getter.eq_ignore_ascii_case(&reserved)
            || (!readonly && setter.eq_ignore_ascii_case(&reserved))
        {
            return Err("Choose accessor names that do not collide with generated field-operation helper names".into());
        }
    }
    if !readonly && getter.eq_ignore_ascii_case(&setter) {
        return Err("Getter and setter names must differ".into());
    }
    // A redeclaration would split previously shared storage after privatization.
    // Also inspect every related class for inherited/overridden accessor names.
    let related = ws
        .files
        .iter()
        .filter_map(|p| ws.db.file_model(p))
        .flat_map(|m| m.classes.clone())
        .filter(|c| {
            c.fqn.eq_ignore_ascii_case(&declaring)
                || ws.db.is_subclass(&c.fqn, &declaring)
                || ws.db.is_subclass(&declaring, &c.fqn)
        })
        .collect::<Vec<_>>();
    if related
        .iter()
        .filter(|c| c.fqn.eq_ignore_ascii_case(&declaring))
        .count()
        != 1
    {
        return Err("The declaring class has ambiguous project declarations".into());
    }
    for other in &related {
        if !other.fqn.eq_ignore_ascii_case(&declaring) && other.property(&name).is_some() {
            return Err("A related class redeclares this property; encapsulate its storage hierarchy together".into());
        }
        if ws.db.is_subclass(&other.fqn, &declaring)
            && ws
                .db
                .member(&other.self_type(), MemberKind::Property, &name)
                .is_some_and(|m| m.location != property.location)
        {
            return Err("A descendant/trait redeclares this property's storage; encapsulate its storage hierarchy together".into());
        }
    }
    let native = declaration
        .children()
        .find_map(ast::Type::cast)
        .map(|t| t.syntax().text().to_string())
        .unwrap_or_default();
    let native = native.trim();
    let mut edits = EditSet::default();
    change_visibility(
        &mut edits,
        &file,
        &text,
        &declaration,
        &name,
        options.visibility,
    )?;
    let mut actions: BTreeMap<PathBuf, Vec<Action>> = BTreeMap::new();
    let mut snapshots = BTreeMap::from([(file.clone(), text.clone())]);
    let mut warnings = vec!["Review reflective/serialization access and usages outside the indexed project before applying".into()];
    for project_file in ws.files {
        let Some(code) = ws.text(project_file) else {
            continue;
        };
        let Some(parse) = ws.db.parse(project_file) else {
            continue;
        };
        let root = parse.syntax_node();
        if root.text().to_string() != code.as_ref() {
            return Err("A PHP buffer changed while planning".into());
        }
        if snapshots
            .get(project_file)
            .is_some_and(|previous| previous.as_ref() != code.as_ref())
        {
            return Err("The declaring PHP buffer changed while planning".into());
        }
        snapshots
            .entry(project_file.clone())
            .or_insert_with(|| code.clone());
        for node in root.descendants().filter(|n| {
            matches!(
                kind(n),
                Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch)
            )
        }) {
            let Some(receiver) = node.first_child() else {
                continue;
            };
            let static_access = kind(&node) == Some(N::StaticPropertyFetch);
            let member = node.children().skip(1).find(|n| {
                kind(n)
                    == Some(if static_access {
                        N::Variable
                    } else {
                        N::Identifier
                    })
            });
            let written = member.as_ref().map(|n| n.text().to_string());
            let named = written.as_deref().map(|s| s.trim().trim_start_matches('$'));
            if named.is_some_and(|n| n != name) {
                continue;
            }
            // Direct access remains valid in the original declaration scope;
            // retaining it also preserves readonly initialization and references.
            if enclosing_class(&node)
                .and_then(|c| decl_name(&c))
                .is_some_and(|t| {
                    let ctx = rustphp_semantic::php::names::NameContext::at(
                        &root,
                        t.text_range().start(),
                    );
                    let fqn = if ctx.namespace.is_empty() {
                        t.text().into()
                    } else {
                        format!("{}\\{}", ctx.namespace, t.text())
                    };
                    fqn.eq_ignore_ascii_case(&declaring)
                })
            {
                continue;
            }
            if options.visibility == Visibility::Private && named.is_some() {
                if let Some(lexical) =
                    enclosing_class(&node).filter(|n| kind(n) == Some(N::TraitDecl))
                {
                    if let Some(trait_name) = decl_name(&lexical) {
                        let ctx = rustphp_semantic::php::names::NameContext::at(
                            &root,
                            trait_name.text_range().start(),
                        );
                        let trait_fqn = if ctx.namespace.is_empty() {
                            trait_name.text().to_string()
                        } else {
                            format!("{}\\{}", ctx.namespace, trait_name.text())
                        };
                        if related.iter().any(|c| {
                            !c.fqn.eq_ignore_ascii_case(&declaring)
                                && ws.db.is_subclass(&c.fqn, &declaring)
                                && uses_trait(ws, &c.traits, &trait_fqn, &mut BTreeSet::new())
                        }) {
                            return Err("A descendant trait accesses this inherited field; specialize its host usages before choosing private backing visibility".into());
                        }
                    }
                }
            }
            let selected = if static_access {
                if let Some(member) = &member {
                    resolve_at(ws.db, project_file, trimmed_range(member).start()).map(|r| matches!(r, Resolved::Member(m) if m.kind == MemberKind::Property && m.location == property.location))
                } else {
                    match resolve_at(ws.db, project_file, trimmed_range(&receiver).start()) {
                        Some(Resolved::Class { fqn, .. }) => Some(proves_receiver(
                            ws,
                            &PhpType::named(fqn),
                            &name,
                            &property.location,
                        )?),
                        _ => None,
                    }
                }
            } else {
                match type_at(ws.db, project_file, trimmed_range(&receiver).start()) {
                    Some(PhpType::Mixed | PhpType::Object | PhpType::Template(_))
                        if named.is_none() =>
                    {
                        None
                    }
                    Some(ty) => Some(proves_receiver(ws, &ty, &name, &property.location)?),
                    None => None,
                }
            };
            if static_access && selected == Some(true) && kind(&receiver) != Some(N::Name) {
                let ty = type_at(ws.db, project_file, trimmed_range(&receiver).start())
                    .ok_or("Cannot prove the dynamic static-property receiver")?;
                let proven = match &ty {
                    PhpType::ClassString(Some(inner)) => {
                        proves_receiver(ws, inner, &name, &property.location)?
                    }
                    _ => proves_receiver(ws, &ty, &name, &property.location)?,
                };
                if !proven {
                    return Err("Cannot prove the dynamic static-property receiver".into());
                }
            }
            if selected != Some(true) {
                if named.is_some() && selected.is_none() {
                    return Err(format!(
                        "Cannot prove the receiver of ${name} in {}",
                        project_file.display()
                    ));
                }
                if named.is_none() && selected.is_none() {
                    warnings.push(format!(
                        "Unresolved dynamic property access remains in {}",
                        project_file.display()
                    ));
                }
                continue;
            }
            if named.is_none() {
                return Err(format!(
                    "A dynamic property name on {declaring} requires manual resolution"
                ));
            }
            if static_access != property.is_static {
                return Err("A property access has inconsistent static/instance semantics".into());
            }
            if !parse.ok() {
                return Err("Fix syntax errors in field usage files before encapsulating".into());
            }
            let access = Access {
                node: node.clone(),
                receiver,
                connector: if static_access {
                    "::"
                } else if kind(&node) == Some(N::NullsafePropertyFetch) {
                    "?->"
                } else {
                    "->"
                },
            };
            let action = classify(ws, project_file, access)?;
            if readonly
                && !matches!(
                    action.operation,
                    Operation::Read | Operation::Has | Operation::Empty | Operation::Peek
                )
            {
                return Err("A readonly field has an external initialization/mutation/reference; keep that operation in its legal initialization scope".into());
            }
            if action.access.connector == "?->"
                && matches!(
                    action.operation,
                    Operation::Set { .. }
                        | Operation::Mutate { .. }
                        | Operation::CoalesceSet { .. }
                        | Operation::Reference
                        | Operation::Clear
                )
            {
                return Err("Nullsafe property writes/references are not supported by PHP".into());
            }
            actions
                .entry(project_file.clone())
                .or_default()
                .push(action);
        }
    }
    let mut helpers = BTreeSet::from([getter.clone()]);
    if !readonly {
        helpers.insert(setter.clone());
    }
    let mut reference_exposed = false;
    for (usage_file, mut file_actions) in actions {
        let code = ws.text(&usage_file).ok_or("A usage buffer disappeared")?;
        file_actions.sort_by_key(|a| u32::from(trimmed_range(&a.node).len()));
        let mut replacements: Vec<(TextRange, String)> = Vec::new();
        for action in file_actions {
            let span = trimmed_range(&action.node);
            if replacements
                .iter()
                .any(|(r, _)| r.intersect(span).is_some() && !span.contains_range(*r))
            {
                return Err(
                    "Overlapping field operations require an explicit temporary first".into(),
                );
            }
            let receiver = segment(
                &code,
                trimmed_range(&action.access.receiver),
                &replacements,
                None,
            )?;
            let call = |method: &str, args: &str| {
                format!("{receiver}{}{method}({args})", action.access.connector)
            };
            let helper = |prefix: &str| format!("{prefix}{suffix}");
            let query_call = |method: &str| {
                if property.is_static {
                    call(method, "")
                } else {
                    format!("\\{declaring}::{method}({receiver})")
                }
            };

            let replacement = match action.operation {
                Operation::Read => {
                    let value = call(&getter, "");
                    if let Some(interpolation) = action
                        .access
                        .node
                        .parent()
                        .filter(|n| kind(n) == Some(N::StringInterpolation))
                    {
                        if ast::significant_tokens(&interpolation)
                            .any(|t| tkind(&t) == T::DollarOpenCurlyBraces)
                        {
                            return Err("Normalize deprecated dollar-curly interpolation before encapsulating its field".into());
                        }
                        if !ast::significant_tokens(&interpolation)
                            .any(|t| tkind(&t) == T::CurlyOpen)
                        {
                            format!("{{{value}}}")
                        } else {
                            value
                        }
                    } else {
                        value
                    }
                }
                Operation::Peek => {
                    let method = helper("peek");
                    helpers.insert(method.clone());
                    query_call(&method)
                }
                Operation::Has => {
                    let method = helper("has");
                    helpers.insert(method.clone());
                    query_call(&method)
                }
                Operation::Empty => {
                    let method = helper("isEmpty");
                    helpers.insert(method.clone());
                    query_call(&method)
                }
                Operation::Clear => {
                    let method = helper("unset");
                    helpers.insert(method.clone());
                    format!("{};", query_call(&method))
                }
                Operation::Reference => {
                    let method = helper("reference");
                    helpers.insert(method.clone());
                    reference_exposed = true;
                    call(&method, "")
                }
                Operation::Set { value, bind } => {
                    let value = segment(&code, trimmed_range(&value), &replacements, None)?;
                    if bind {
                        let method = helper("bind");
                        helpers.insert(method.clone());
                        reference_exposed = true;
                        call(&method, &value)
                    } else {
                        call(&setter, &value)
                    }
                }
                Operation::CoalesceSet { ref value } => {
                    let body = segment(&code, trimmed_range(value), &replacements, None)?;
                    let captures = mutation_captures(&action, "")?;
                    let capture = if captures.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " use ({})",
                            captures
                                .into_iter()
                                .map(|n| format!("&{n}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let method = helper("coalesceSet");
                    helpers.insert(method.clone());
                    call(
                        &method,
                        &format!("function (){capture} {{ return {body}; }}"),
                    )
                }
                Operation::Mutate { array } => {
                    reference_exposed = true;
                    let mut temporary = "$__encapsulated_value".to_string();
                    while code.contains(&temporary) {
                        temporary.push('_');
                    }
                    let body = segment(
                        &code,
                        span,
                        &replacements,
                        Some((trimmed_range(&action.access.node), temporary.clone())),
                    )?;
                    let captures = mutation_captures(&action, &temporary)?;
                    let use_clause = if captures.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " use ({})",
                            captures
                                .into_iter()
                                .map(|n| format!("&{n}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let method = helper(if array { "updateArray" } else { "update" });
                    helpers.insert(method.clone());
                    call(
                        &method,
                        &format!("function (&{temporary}){use_clause} {{ return {body}; }}"),
                    )
                }
            };
            replacements.retain(|(r, _)| !span.contains_range(*r));
            replacements.push((span, replacement));
        }
        for (span, replacement) in replacements {
            edits.add(&usage_file, span, replacement);
        }
    }
    // Never accidentally override existing (including inherited/trait) accessors.
    let mut folded = BTreeSet::new();
    for method in &helpers {
        if !folded.insert(method.to_ascii_lowercase()) {
            return Err(
                "Generated accessor/helper names collide; choose different accessor names".into(),
            );
        }
        for related_class in &related {
            if ws
                .db
                .member(&related_class.self_type(), MemberKind::Method, method)
                .is_some()
            {
                return Err(format!(
                    "Accessor/helper {method} conflicts with an existing method on {}",
                    related_class.fqn
                ));
            }
        }
    }
    let backing = if property.is_static {
        format!("self::${name}")
    } else {
        format!("$this->{name}")
    };
    let stat = if property.is_static { "static " } else { "" };
    let result = if native.is_empty() {
        String::new()
    } else {
        format!(": {native}")
    };
    let parameter = if native.is_empty() {
        "$value".into()
    } else {
        format!("{native} $value")
    };
    let mut methods = Vec::new();
    for method in helpers {
        let query = [
            format!("has{suffix}"),
            format!("isEmpty{suffix}"),
            format!("unset{suffix}"),
            format!("peek{suffix}"),
        ]
        .contains(&method);
        let query_backing = if !property.is_static && query {
            format!("$object->{name}")
        } else {
            backing.clone()
        };
        let query_params = if !property.is_static && query {
            "$object".to_string()
        } else {
            String::new()
        };
        let method_stat = if query { "static " } else { stat };
        let (reference, params, ret, body) = if method == getter {
            (
                "",
                String::new(),
                result.clone(),
                format!("return {backing};"),
            )
        } else if method == setter {
            (
                "",
                parameter.clone(),
                result.clone(),
                format!("return {backing} = $value;"),
            )
        } else if method == format!("update{suffix}") {
            (
                "",
                "callable $operation".into(),
                String::new(),
                format!("return $operation({backing});"),
            )
        } else if method == format!("updateArray{suffix}") {
            (
                "",
                "callable $operation".into(),
                String::new(),
                format!(
                    "if (!isset({backing})) {{ {backing} = []; }} return $operation({backing});"
                ),
            )
        } else if method == format!("coalesceSet{suffix}") {
            (
                "",
                "callable $value".into(),
                String::new(),
                format!("return {backing} ??= $value();"),
            )
        } else if method == format!("reference{suffix}") {
            (
                "&",
                String::new(),
                result.clone(),
                format!("return {backing};"),
            )
        } else if method == format!("bind{suffix}") {
            (
                "&",
                if native.is_empty() {
                    "&$value".into()
                } else {
                    format!("{native} &$value")
                },
                result.clone(),
                format!("{backing} =& $value; return {backing};"),
            )
        } else if method == format!("has{suffix}") {
            (
                "",
                query_params.clone(),
                String::new(),
                format!("return isset({query_backing});"),
            )
        } else if method == format!("isEmpty{suffix}") {
            (
                "",
                query_params.clone(),
                String::new(),
                format!("return empty({query_backing});"),
            )
        } else if method == format!("unset{suffix}") {
            (
                "",
                query_params.clone(),
                String::new(),
                format!("unset({query_backing});"),
            )
        } else {
            (
                "",
                query_params.clone(),
                String::new(),
                format!("return isset({query_backing}) ? {query_backing} : null;"),
            )
        };
        methods.push(format!(
            "public {method_stat}function {reference}{method}({params}){ret}\n{{\n    {body}\n}}"
        ));
    }
    insert_member(
        &mut edits,
        &file,
        &text,
        &class_syntax,
        &methods.join("\n\n"),
    )?;
    if reference_exposed {
        warnings.push("Generated mutation/reference/binding helpers expose the backing value by reference to preserve existing operations; callers can retain and mutate those references".into());
    }
    for (p, baseline) in snapshots {
        if ws.text(&p).as_deref() != Some(baseline.as_ref()) {
            return Err("Project PHP inputs changed while planning; retry encapsulation".into());
        }
    }
    Ok(PhpRefactoring {
        title: format!("Encapsulate {declaring}::${name}"),
        ops: edits.into_ops()?,
        warnings,
    })
}

fn uses_trait(
    ws: &PhpWorkspace<'_>,
    traits: &[String],
    target: &str,
    visited: &mut BTreeSet<String>,
) -> bool {
    traits.iter().any(|name| {
        name.eq_ignore_ascii_case(target)
            || (visited.insert(name.to_ascii_lowercase())
                && ws
                    .db
                    .class(name)
                    .is_some_and(|info| uses_trait(ws, &info.traits, target, visited)))
    })
}

fn proves_receiver(
    ws: &PhpWorkspace<'_>,
    ty: &PhpType,
    name: &str,
    location: &rustphp_semantic::php::model::Location,
) -> Result<bool, String> {
    match ty {
        PhpType::Named { .. } => Ok(ws
            .db
            .member(ty, MemberKind::Property, name)
            .is_some_and(|m| m.location == *location)),
        PhpType::Union(types) | PhpType::Intersection(types) => {
            let mut results = BTreeSet::new();
            for item in types.iter().filter(|t| **t != PhpType::Null) {
                results.insert(proves_receiver(ws, item, name, location)?);
            }
            if results.len() > 1 {
                return Err("A union/intersection receiver has ambiguous property storage".into());
            }
            Ok(results.contains(&true))
        }
        PhpType::Mixed | PhpType::Object | PhpType::Template(_) => Err(
            "An unproven property receiver requires an explicit type before encapsulation".into(),
        ),
        _ => Ok(false),
    }
}

fn change_visibility(
    edits: &mut EditSet,
    path: &Path,
    text: &str,
    declaration: &PhpSyntaxNode,
    name: &str,
    visibility: Visibility,
) -> Result<(), String> {
    let visibility = match visibility {
        Visibility::Public => "public",
        Visibility::Protected => "protected",
        Visibility::Private => "private",
    };
    let items = declaration
        .children()
        .filter(|n| kind(n) == Some(N::PropertyItem))
        .collect::<Vec<_>>();
    let first_variable = sig_tokens(declaration)
        .find(|t| tkind(t) == T::Variable)
        .ok_or("Cannot locate the property variable")?;
    let visibility_token = sig_tokens(declaration)
        .take_while(|t| t.text_range().start() < first_variable.text_range().start())
        .find(|t| matches!(tkind(t), T::Public | T::Protected | T::Private | T::Var));
    if items.len() <= 1 {
        if let Some(token) = visibility_token {
            edits.add(path, token.text_range(), visibility);
        } else {
            let at = declaration
                .children()
                .find(|n| kind(n) == Some(N::ModifierList))
                .map(|n| trimmed_range(&n).start())
                .or_else(|| {
                    declaration
                        .children()
                        .find_map(ast::Type::cast)
                        .map(|n| trimmed_range(n.syntax()).start())
                })
                .unwrap_or(first_variable.text_range().start());
            edits.add(path, TextRange::empty(at), format!("{visibility} "));
        }
        return Ok(());
    }
    if declaration
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| matches!(tkind(&t), T::Comment | T::DocComment))
    {
        return Err("Split the commented multi-property declaration first to preserve its comment ownership".into());
    }
    let start = trimmed_range(declaration).start();
    let first = trimmed_range(&items[0]).start();
    let header = &text[TextRange::new(start, first)];
    let header = if let Some(token) = visibility_token {
        apply_edits(
            header,
            &[(
                TextRange::new(
                    token.text_range().start() - start,
                    token.text_range().end() - start,
                ),
                visibility.into(),
            )],
        )
    } else {
        format!("{visibility} {header}")
    };
    let selected = items
        .iter()
        .find(|n| {
            sig_tokens(n)
                .any(|t| tkind(&t) == T::Variable && t.text().trim_start_matches('$') == name)
        })
        .ok_or("Cannot locate the selected property item")?;
    let remaining = items
        .iter()
        .filter(|n| *n != selected)
        .map(|n| text[trimmed_range(n)].to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let original_header = &text[TextRange::new(start, first)];
    let (doc_range, _) = member_text(text, declaration);
    let doc = text[TextRange::new(doc_range.start(), start)].trim();
    let indent = indent_at(text, usize::from(start));
    let doc = if doc.is_empty() {
        String::new()
    } else {
        format!("{doc}\n{indent}")
    };
    edits.add(
        path,
        trimmed_range(declaration),
        format!(
            "{original_header}{remaining};\n{indent}{doc}{header}{};",
            &text[trimmed_range(selected)]
        ),
    );
    Ok(())
}

fn assignment_is_reference(assignment: &ast::AssignExpr) -> bool {
    let Some(target) = assignment.target() else {
        return false;
    };
    let Some(value) = assignment.value() else {
        return false;
    };
    sig_tokens(assignment.syntax())
        .filter(|t| {
            t.text_range().start() >= target.syntax().text_range().end()
                && t.text_range().end() <= value.syntax().text_range().start()
        })
        .any(|t| {
            matches!(
                tkind(&t),
                T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
            )
        })
}

fn classify(ws: &PhpWorkspace<'_>, path: &Path, access: Access) -> Result<Action, String> {
    let mut target = access.node.clone();
    while let Some(parent) = target.parent() {
        if matches!(kind(&parent), Some(N::ParenExpr | N::ArrayDimFetch))
            && parent.first_child().as_ref() == Some(&target)
        {
            target = parent;
        } else {
            break;
        }
    }
    let parent = target.parent();
    let mut node = access.node.clone();
    let mut operation = Operation::Read;
    if let Some(parent) = parent {
        match kind(&parent) {
            Some(N::AssignExpr) => {
                let assignment = ast::AssignExpr::cast(parent.clone())
                    .ok_or("Cannot inspect field assignment")?;
                if assignment.target().is_some_and(|t| t.syntax() == &target) {
                    let value = assignment
                        .value()
                        .ok_or("Incomplete field assignment")?
                        .syntax()
                        .clone();
                    let op = assignment
                        .op()
                        .ok_or("Incomplete field assignment operator")?;
                    node = parent;
                    if tkind(&op) == T::Eq && target == access.node {
                        operation = Operation::Set {
                            value,
                            bind: assignment_is_reference(&assignment),
                        };
                    } else if tkind(&op) == T::CoalesceEqual && target == access.node {
                        operation = Operation::CoalesceSet { value };
                    } else {
                        operation = Operation::Mutate {
                            array: target != access.node,
                        };
                    }
                } else if assignment_is_reference(&assignment) {
                    operation = Operation::Reference;
                }
            }
            Some(N::PostfixExpr | N::PrefixExpr)
                if ast::significant_tokens(&parent)
                    .any(|t| matches!(tkind(&t), T::Inc | T::Dec)) =>
            {
                node = parent;
                operation = Operation::Mutate {
                    array: target != access.node,
                };
            }
            Some(N::IssetExpr | N::EmptyExpr) => {
                if target != access.node || parent.children().count() != 1 {
                    return Err(
                        "Expand multi-argument/offset isset/empty checks before encapsulation"
                            .into(),
                    );
                }
                operation = if kind(&parent) == Some(N::IssetExpr) {
                    Operation::Has
                } else {
                    Operation::Empty
                };
                node = parent;
            }
            Some(N::UnsetStmt) => {
                if target != access.node || parent.children().count() != 1 {
                    return Err(
                        "Expand multi-argument/offset unset operations before encapsulation".into(),
                    );
                }
                node = parent;
                operation = Operation::Clear;
            }
            Some(N::BinaryExpr)
                if ast::BinaryExpr::cast(parent.clone()).is_some_and(|b| {
                    b.op().is_some_and(|t| tkind(&t) == T::Coalesce)
                        && b.lhs().is_some_and(|n| n.syntax() == &target)
                }) =>
            {
                if target != access.node {
                    return Err("Expand offset null-coalescing checks before encapsulation".into());
                }
                operation = Operation::Peek;
            }
            Some(N::Arg) => {
                let list = parent.parent().ok_or("Missing argument list")?;
                let call = list.parent().ok_or("Missing argument expression")?;
                match kind(&call) {
                    Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt) => {
                        if target != access.node || list.children().count() != 1 {
                            return Err("Expand multi-argument/offset isset/empty/unset checks before encapsulation".into());
                        }
                        operation = match kind(&call) {
                            Some(N::IssetExpr) => Operation::Has,
                            Some(N::EmptyExpr) => Operation::Empty,
                            _ => Operation::Clear,
                        };
                        node = call;
                    }
                    _ => {
                        if argument_by_ref(ws, path, &parent)? {
                            operation = Operation::Reference;
                        }
                    }
                }
            }
            Some(N::ForeachStmt) => {
                if parent.first_child().as_ref() != Some(&target) {
                    return Err("Introduce a local foreach target before assigning to the encapsulated field".into());
                }
                if ast::significant_tokens(&parent).any(|t| {
                    matches!(
                        tkind(&t),
                        T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                    )
                }) {
                    operation = Operation::Reference;
                }
            }
            Some(N::ReturnStmt) => {
                let scope = scope_of(&parent);
                let name = decl_name(&scope);
                if name.is_some_and(|n| {
                    sig_tokens(&scope)
                        .take_while(|t| t.text_range().start() < n.text_range().start())
                        .any(|t| {
                            matches!(
                                tkind(&t),
                                T::AmpersandFollowedByVarOrVararg
                                    | T::AmpersandNotFollowedByVarOrVararg
                            )
                        })
                }) {
                    operation = Operation::Reference;
                }
            }
            Some(N::ListExpr) => {
                return Err(
                    "Destructuring field targets require an explicit local before encapsulation"
                        .into(),
                );
            }
            Some(N::ArrayItem) => {
                let array = parent.parent().ok_or("Missing array expression")?;
                if array
                    .parent()
                    .and_then(ast::AssignExpr::cast)
                    .is_some_and(|a| a.target().is_some_and(|n| n.syntax() == &array))
                {
                    return Err("Destructuring field targets require an explicit local before encapsulation".into());
                }
                if ast::ArrayItem::cast(parent.clone()).is_some_and(|item| {
                    item.by_ref() && item.value().is_some_and(|v| v.syntax() == &target)
                }) {
                    operation = Operation::Reference;
                }
            }
            _ => {}
        }
    }
    Ok(Action {
        node,
        access,
        operation,
    })
}

fn argument_by_ref(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    argument: &PhpSyntaxNode,
) -> Result<bool, String> {
    let list = argument.parent().ok_or("Missing call arguments")?;
    let call = list.parent().ok_or("Missing call expression")?;
    let callee = call
        .children()
        .filter(|n| kind(n) != Some(N::ArgList))
        .last()
        .ok_or("Cannot resolve the call receiving the field")?;
    if matches!(
        kind(&call),
        Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
    ) {
        if let Some(receiver) = call.first_child() {
            if matches!(
                type_at(ws.db, path, trimmed_range(&receiver).start()),
                Some(PhpType::Union(_) | PhpType::Intersection(_))
            ) {
                return Err("A union/intersection call receiver has an unproven parameter reference contract".into());
            }
        }
    }
    let params =
        match resolve_at(ws.db, path, trimmed_range(&callee).start()) {
            Some(Resolved::Function {
                function: Some(f), ..
            }) => f.params.clone(),
            Some(Resolved::Class { fqn, .. }) if kind(&call) == Some(N::NewExpr) => {
                ws.db
                    .member(&PhpType::named(fqn), MemberKind::Method, "__construct")
                    .and_then(|m| m.method)
                    .ok_or("Cannot prove the constructor parameter contract")?
                    .params
            }
            Some(Resolved::Member(m)) => {
                m.method
                    .ok_or("Cannot prove the call's parameter reference contract")?
                    .params
            }
            _ => return Err(
                "Cannot prove the call's parameter reference contract; index its signature first"
                    .into(),
            ),
        };
    let args = list.children().collect::<Vec<_>>();
    let index = args
        .iter()
        .position(|a| a == argument)
        .ok_or("Cannot locate the call argument")?;
    if args
        .iter()
        .take(index + 1)
        .any(|a| ast::Arg::cast(a.clone()).is_some_and(|a| a.is_spread()))
    {
        return Err("Spread arguments prevent proving the field's parameter binding".into());
    }
    let named = ast::Arg::cast(argument.clone())
        .and_then(|a| a.name())
        .map(|n| n.syntax().text().to_string());
    let parameter = if let Some(name) = named {
        params.iter().find(|p| p.name == name)
    } else {
        params
            .get(index)
            .or_else(|| params.last().filter(|p| p.variadic))
    };
    parameter
        .map(|p| p.by_ref)
        .ok_or_else(|| "Cannot prove the call argument binding".into())
}

fn segment(
    text: &str,
    span: TextRange,
    replacements: &[(TextRange, String)],
    override_edit: Option<(TextRange, String)>,
) -> Result<String, String> {
    let mut selected = replacements
        .iter()
        .filter(|(r, _)| span.contains_range(*r))
        .cloned()
        .collect::<Vec<_>>();
    if let Some((r, value)) = override_edit {
        selected.retain(|(inner, _)| !r.contains_range(*inner));
        selected.push((r, value));
    }
    selected.sort_by_key(|(r, _)| r.start());
    let mut end = span.start();
    let mut local = Vec::new();
    for (r, value) in selected {
        if r.start() < end || !span.contains_range(r) {
            return Err("Overlapping encapsulation replacements".into());
        }
        end = r.end();
        local.push((
            TextRange::new(r.start() - span.start(), r.end() - span.start()),
            value,
        ));
    }
    Ok(apply_edits(&text[span], &local))
}

fn mutation_captures(action: &Action, temporary: &str) -> Result<BTreeSet<String>, String> {
    if action.node.descendants().any(|n| {
        matches!(
            kind(&n),
            Some(
                N::Closure
                    | N::ArrowFunction
                    | N::YieldExpr
                    | N::YieldFromExpr
                    | N::VariableVariable
            )
        )
    }) {
        return Err(
            "Extract nested closures/yields from a field mutation before encapsulating".into(),
        );
    }
    if sig_tokens(&action.node)
        .filter(|t| !trimmed_range(&action.access.node).contains_range(t.text_range()))
        .any(|t| {
            matches!(
                tkind(&t),
                T::FuncC
                    | T::MethodC
                    | T::Line
                    | T::Eval
                    | T::Include
                    | T::IncludeOnce
                    | T::Require
                    | T::RequireOnce
            ) || matches!(
                t.text().to_ascii_lowercase().as_str(),
                "func_get_args"
                    | "func_get_arg"
                    | "func_num_args"
                    | "get_defined_vars"
                    | "debug_backtrace"
            )
        })
    {
        return Err(
            "Extract scope-sensitive code from the mutation before introducing its callback".into(),
        );
    }
    let mut captures = BTreeSet::new();
    let access = trimmed_range(&action.access.node);
    let scope = scope_of(&action.node);
    let parameters = scope
        .children()
        .filter(|n| kind(n) == Some(N::ParamList))
        .flat_map(|n| n.children().collect::<Vec<_>>())
        .flat_map(|n| {
            sig_tokens(&n)
                .filter(|t| tkind(t) == T::Variable)
                .map(|t| t.text().to_string())
                .collect::<Vec<_>>()
        })
        .collect::<BTreeSet<_>>();
    for token in sig_tokens(&action.node) {
        if access.contains_range(token.text_range())
            || tkind(&token) != T::Variable
            || !super::super::syntax::is_variable_use(&token)
        {
            continue;
        }
        let name = token.text();
        if name == "$this"
            || name == temporary
            || matches!(
                name,
                "$_GET"
                    | "$_POST"
                    | "$_SERVER"
                    | "$_COOKIE"
                    | "$_FILES"
                    | "$_ENV"
                    | "$_REQUEST"
                    | "$_SESSION"
                    | "$GLOBALS"
            )
        {
            continue;
        }
        let assigned = scope
            .descendants()
            .filter(|n| {
                kind(n) == Some(N::AssignExpr)
                    && n.text_range().end() < action.node.text_range().start()
                    && n.parent().is_some_and(|p| {
                        kind(&p) == Some(N::ExprStmt)
                            && p.parent().is_some_and(|block| {
                                kind(&block) == Some(N::SourceFile)
                                    || (kind(&block) == Some(N::Block)
                                        && block.parent().as_ref() == Some(&scope))
                            })
                    })
            })
            .any(|n| {
                ast::AssignExpr::cast(n)
                    .and_then(|a| a.target())
                    .is_some_and(|n| {
                        kind(n.syntax()) == Some(N::Variable)
                            && n.syntax().text().to_string() == name
                    })
            });
        if !parameters.contains(name) && !assigned {
            return Err(format!(
                "Define {name} explicitly before the mutation so its closure capture cannot initialize an undefined variable"
            ));
        }
        captures.insert(name.into());
    }
    Ok(captures)
}

#[cfg(test)]
#[path = "other_encapsulate_tests.rs"]
mod tests;
