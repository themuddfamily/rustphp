//! rustphp advanced metadata (`.reference-ide.meta.php`, roadmap "rustphp
//! metadata & attributes" and the `.reference-ide.meta.php` route of "Other
//! frameworks"): `override()` with `map()` / `type()` / `elementType()`
//! for return types of factory-style calls (`$container->get('id')`,
//! `app(Foo::class)`), `expectedArguments()` / `expectedReturnValues()` /
//! `registerArgumentsSet()` for completion, and `exitPoint()`.
//!
//! The files are found by [`super::PhpSource::meta_files`] (a
//! `.reference-ide.meta.php` file, or any file inside a `.reference-ide.meta.php`
//! directory, in the project index) and read once per database.
use std::path::Path;

use rustc_hash::FxHashMap;

use super::cms::scan::{self, unquote};
use super::db::PhpDb;
use super::names::{NameContext, NameRole};
use super::types::PhpType;
use rustphp_syntax::php::ast::{self, PhpAstNode};

/// A function, method or constructor named in a metadata call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetaTarget {
    /// Lower-case FQN without the leading `\`.
    Function(String),
    /// Class FQN (lower-case, no `\`) and lower-case method name.
    Method(String, String),
}

/// How `override()` computes the return type from argument `arg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Override {
    /// `map([key => class])`: `''` is the default, `@` stands for the argument.
    Map(Vec<(String, String)>),
    /// `type(n)`: the type of argument `n`.
    Type(usize),
    /// `elementType(n)`: the element type of array argument `n`.
    ElementType(usize),
}

/// A value offered by `expectedArguments()` / `expectedReturnValues()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetaValue {
    /// A string literal (inserted quoted).
    String(String),
    /// Any other expression as written (`\Foo::BAR`, `true`, `E_ALL`).
    Expr(String),
}

impl MetaValue {
    /// The text to insert.
    pub fn insert(&self) -> String {
        match self {
            MetaValue::String(s) => format!("'{}'", s.replace('\'', "\\'")),
            MetaValue::Expr(e) => e.clone(),
        }
    }
}

/// The metadata of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpMeta {
    pub overrides: Vec<(MetaTarget, usize, Override)>,
    pub expected_arguments: Vec<(MetaTarget, usize, Vec<MetaValue>)>,
    pub expected_returns: Vec<(MetaTarget, Vec<MetaValue>)>,
    pub exit_points: Vec<MetaTarget>,
    sets: FxHashMap<String, Vec<MetaValue>>,
    /// `argumentsSet('name')` references to resolve: (expected args index or
    /// usize::MAX for returns, position, set name).
    set_refs: Vec<(bool, usize, String)>,
}

/// `\Foo::bar(0)` / `\foo()` / `new \Foo` → target and argument index.
fn parse_target(text: &str) -> Option<(MetaTarget, usize)> {
    let text = text.trim();
    let (callee, arg) = match text.strip_prefix("new") {
        Some(rest) if rest.starts_with(char::is_whitespace) => {
            let class = rest.trim().trim_start_matches('\\');
            let (class, arg) = match class.split_once('(') {
                Some((c, a)) => (c, a),
                None => (class, ")"),
            };
            return Some((
                MetaTarget::Method(class.trim().to_ascii_lowercase(), "__construct".into()),
                arg.trim_end_matches(')').trim().parse().unwrap_or(0),
            ));
        }
        _ => text.split_once('(')?,
    };
    let index = arg
        .trim_end()
        .trim_end_matches(')')
        .trim()
        .parse()
        .unwrap_or(0);
    let callee = callee.trim().trim_start_matches('\\');
    let target = match callee.split_once("::") {
        Some((class, method)) => MetaTarget::Method(
            class.trim_start_matches('\\').to_ascii_lowercase(),
            method.to_ascii_lowercase(),
        ),
        None => MetaTarget::Function(callee.to_ascii_lowercase()),
    };
    Some((target, index))
}

/// Splits `text` at top-level commas (outside brackets and quotes).
fn split_top(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut level = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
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
        match c {
            '\'' | '"' => quote = Some(c),
            '(' | '[' | '{' => level += 1,
            ')' | ']' | '}' => level -= 1,
            ',' if level == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = text[start..].trim();
    if !last.is_empty() {
        out.push(last);
    }
    out
}

/// A class name or string value: `'Foo'`, `\Foo::class`, `"@"`.
fn scalar(text: &str) -> String {
    let text = text.trim();
    if text.starts_with(['\'', '"']) {
        return unquote(text);
    }
    if let Some(class) = text.strip_suffix("::class") {
        return class.trim().trim_start_matches('\\').to_string();
    }
    text.to_string()
}

fn value(text: &str) -> MetaValue {
    let text = text.trim();
    if text.starts_with(['\'', '"']) {
        MetaValue::String(unquote(text))
    } else {
        MetaValue::Expr(text.to_string())
    }
}

/// `argumentsSet('name')` → `name`.
fn set_ref(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("argumentsSet")?.trim_start();
    let inner = inner.strip_prefix('(')?.strip_suffix(')')?;
    Some(scalar(inner))
}

fn call_parts(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.trim().split_once('(')?;
    Some((
        name.trim().trim_start_matches('\\'),
        rest.trim_end().strip_suffix(')')?,
    ))
}

impl PhpMeta {
    /// Parses one metadata file.
    pub fn parse(src: &str) -> PhpMeta {
        let mut meta = PhpMeta::default();
        meta.add(src);
        meta.resolve_sets();
        meta
    }

    /// Parses and merges metadata files.
    pub fn from_files<'a>(texts: impl IntoIterator<Item = &'a str>) -> PhpMeta {
        let mut meta = PhpMeta::default();
        for text in texts {
            meta.add(text);
        }
        meta.resolve_sets();
        meta
    }

    fn add(&mut self, src: &str) {
        for call in scan::scan(src).calls {
            if call.receiver.is_some() {
                continue;
            }
            let args: Vec<&str> = call.args.iter().map(|a| a.text.as_str()).collect();
            match call.name.as_str() {
                "override" if args.len() >= 2 => {
                    let Some((target, index)) = parse_target(args[0]) else {
                        continue;
                    };
                    let Some((how, inner)) = call_parts(args[1]) else {
                        continue;
                    };
                    let kind = match how {
                        "map" => {
                            let body = inner.trim();
                            let body = body
                                .strip_prefix('[')
                                .and_then(|b| b.strip_suffix(']'))
                                .or_else(|| {
                                    body.strip_prefix("array")
                                        .map(str::trim_start)
                                        .and_then(|b| b.strip_prefix('('))
                                        .and_then(|b| b.strip_suffix(')'))
                                })
                                .unwrap_or(body);
                            Override::Map(
                                split_top(body)
                                    .into_iter()
                                    .filter_map(|entry| {
                                        let (k, v) = entry.split_once("=>")?;
                                        Some((scalar(k), scalar(v)))
                                    })
                                    .collect(),
                            )
                        }
                        "type" => Override::Type(inner.trim().parse().unwrap_or(0)),
                        "elementType" => Override::ElementType(inner.trim().parse().unwrap_or(0)),
                        _ => continue,
                    };
                    self.overrides.push((target, index, kind));
                }
                "expectedArguments" if args.len() >= 2 => {
                    let Some((target, _)) = parse_target(args[0]) else {
                        continue;
                    };
                    let index = args[1].trim().parse().unwrap_or(0);
                    let mut values = Vec::new();
                    for a in &args[2..] {
                        match set_ref(a) {
                            Some(set) => {
                                self.set_refs
                                    .push((false, self.expected_arguments.len(), set))
                            }
                            None => values.extend(split_or(a).into_iter().map(value)),
                        }
                    }
                    self.expected_arguments.push((target, index, values));
                }
                "expectedReturnValues" if !args.is_empty() => {
                    let Some((target, _)) = parse_target(args[0]) else {
                        continue;
                    };
                    let mut values = Vec::new();
                    for a in &args[1..] {
                        match set_ref(a) {
                            Some(set) => {
                                self.set_refs.push((true, self.expected_returns.len(), set))
                            }
                            None => values.extend(split_or(a).into_iter().map(value)),
                        }
                    }
                    self.expected_returns.push((target, values));
                }
                "registerArgumentsSet" if !args.is_empty() => {
                    let name = scalar(args[0]);
                    let values = args[1..]
                        .iter()
                        .flat_map(|a| split_or(a))
                        .map(value)
                        .collect();
                    self.sets.entry(name).or_default().extend::<Vec<_>>(values);
                }
                "exitPoint" if !args.is_empty() => {
                    if let Some((target, _)) = parse_target(args[0]) {
                        self.exit_points.push(target);
                    }
                }
                _ => {}
            }
        }
    }

    fn resolve_sets(&mut self) {
        for (returns, index, set) in std::mem::take(&mut self.set_refs) {
            let values = self.sets.get(&set).cloned().unwrap_or_default();
            if returns {
                if let Some(e) = self.expected_returns.get_mut(index) {
                    e.1.extend(values);
                }
            } else if let Some(e) = self.expected_arguments.get_mut(index) {
                e.2.extend(values);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
            && self.expected_arguments.is_empty()
            && self.expected_returns.is_empty()
            && self.exit_points.is_empty()
    }

    /// Whether `target` names function `fqn` or method `name` of a class in
    /// the hierarchy of `receiver`.
    fn names(db: &PhpDb, target: &MetaTarget, call: &Called) -> bool {
        match (target, call) {
            (MetaTarget::Function(f), Called::Function(fqn)) => {
                f.eq_ignore_ascii_case(fqn.trim_start_matches('\\'))
            }
            (MetaTarget::Method(class, method), Called::Method(receiver, name)) => {
                method.eq_ignore_ascii_case(name)
                    && receiver.members().iter().any(|t| match t {
                        PhpType::Named { fqn, .. } => {
                            fqn.eq_ignore_ascii_case(class) || db.is_subclass(fqn, class)
                        }
                        _ => false,
                    })
            }
            _ => false,
        }
    }

    /// The return type `override()` gives a call: `values[i]` is argument
    /// `i` as a string (a literal or a `::class`), `types[i]` its type.
    pub fn override_type(
        &self,
        db: &PhpDb,
        call: &Called,
        values: &[Option<String>],
        types: &[PhpType],
    ) -> Option<PhpType> {
        let (_, index, how) = self
            .overrides
            .iter()
            .find(|(target, _, _)| Self::names(db, target, call))?;
        match how {
            Override::Map(entries) => {
                let arg = values.get(*index)?.as_deref()?;
                let mapped = entries
                    .iter()
                    .find(|(k, _)| k == arg)
                    .or_else(|| entries.iter().find(|(k, _)| k.is_empty()))?;
                let class = mapped.1.replace('@', arg);
                let class = class.trim_start_matches('\\');
                (!class.is_empty() && !class.contains(char::is_whitespace))
                    .then(|| PhpType::named(class))
            }
            Override::Type(n) => match types.get(*n)? {
                PhpType::ClassString(Some(t)) => Some((**t).clone()),
                PhpType::Mixed => None,
                t => Some(t.clone()),
            },
            Override::ElementType(n) => match types.get(*n)? {
                PhpType::Collection(facts) => Some(facts.iteration().1).filter(PhpType::is_known),
                PhpType::Array { value, .. } | PhpType::Iterable { value, .. } => {
                    Some((**value).clone()).filter(PhpType::is_known)
                }
                PhpType::Shape(items) => {
                    Some(PhpType::union(items.iter().map(|(_, t, _)| t.clone())))
                }
                _ => None,
            },
        }
    }

    /// rustphp `#[ExpectedValues(values: [...], flags: [...])]` declared on
    /// parameter `index`. The bool is true for a bitmask/flags group. Values
    /// are normalized to declaration-independent FQNs for safe completion.
    pub fn expected_parameter_groups(
        &self,
        db: &PhpDb,
        call: &Called,
        index: usize,
    ) -> Vec<(bool, Vec<MetaValue>)> {
        use rustphp_syntax::php::PhpNodeKind as N;
        let location = match call {
            Called::Function(fqn) => db.function(fqn).map(|f| f.location.clone()),
            Called::Method(receiver, name) => db
                .member(receiver, super::db::MemberKind::Method, name)
                .filter(|m| !m.magic)
                .map(|m| m.location.clone()),
        };
        let Some(location) = location else {
            return Vec::new();
        };
        let Some(parse) = db.parse(&location.path) else {
            return Vec::new();
        };
        let root = parse.syntax_node();
        let Some(decl) = root
            .covering_element(location.range)
            .ancestors()
            .find(|n| matches!(n.kind().node(), Some(N::MethodDecl | N::FunctionDecl)))
        else {
            return Vec::new();
        };
        let Some(param) = ast::FunctionLike::cast(decl.clone()).and_then(|f| f.params().nth(index))
        else {
            return Vec::new();
        };
        let names = NameContext::at(&root, decl.text_range().start());
        let class = decl
            .ancestors()
            .find_map(ast::ClassLike::cast)
            .and_then(|c| c.name())
            .map(|n| names.resolve_class_name(&n.name()));
        let mut groups = Vec::new();
        for attr in param
            .attributes()
            .flat_map(|g| g.attributes().collect::<Vec<_>>())
        {
            let Some(name) = attr.name() else { continue };
            if !names
                .resolve_class_name(&super::names::compact_text(name.syntax()))
                .eq_ignore_ascii_case("reference-vendor\\reference-ide\\ExpectedValues")
            {
                continue;
            }
            let Some(args) = attr.args() else { continue };
            for (position, arg) in args.args().enumerate() {
                let flags = match arg.name() {
                    Some(n) if n.name().eq_ignore_ascii_case("flags") => true,
                    Some(n) if n.name().eq_ignore_ascii_case("values") => false,
                    None if position == 0 => false,
                    _ => continue,
                };
                let Some(value) = arg.value() else { continue };
                let Some(array) = ast::ArrayExpr::cast(value.syntax().clone()) else {
                    continue;
                };
                let mut items = Vec::new();
                for item in array.items() {
                    if item.key().is_some() {
                        items.clear();
                        break;
                    }
                    let Some(value) = item.value() else {
                        items.clear();
                        break;
                    };
                    let raw = super::names::compact_text(value.syntax());
                    let meta_value = if let Some(string) = raw
                        .strip_prefix('\'')
                        .and_then(|s| s.strip_suffix('\''))
                        .or_else(|| raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                    {
                        if string.contains('\\') {
                            None
                        } else {
                            Some(MetaValue::String(string.into()))
                        }
                    } else if matches!(raw.to_ascii_lowercase().as_str(), "true" | "false" | "null")
                        || raw.parse::<i64>().is_ok()
                    {
                        Some(MetaValue::Expr(raw))
                    } else if let Some((class_name, constant)) = raw.split_once("::") {
                        let class_name = match class_name.to_ascii_lowercase().as_str() {
                            "self" | "static" => class.clone(),
                            _ => Some(names.resolve_class_name(class_name)),
                        };
                        class_name.and_then(|fqn| {
                            db.member(
                                &PhpType::named(fqn.clone()),
                                super::db::MemberKind::Constant,
                                constant,
                            )
                            .map(|_| MetaValue::Expr(format!("\\{fqn}::{constant}")))
                        })
                    } else {
                        let resolved = names.resolve_function_or_constant(&raw, NameRole::Constant);
                        db.first_constant(&resolved).map(|c| {
                            MetaValue::Expr(format!("\\{}", c.fqn.trim_start_matches('\\')))
                        })
                    };
                    let Some(meta_value) = meta_value else {
                        items.clear();
                        break;
                    };
                    items.push(meta_value);
                }
                if !items.is_empty() {
                    groups.push((flags, items));
                }
            }
        }
        groups
    }

    /// Metadata and attribute argument contracts, preserving flags mode for
    /// callers that validate bitmasks rather than exact values.
    pub fn expected_argument_groups(
        &self,
        db: &PhpDb,
        call: &Called,
        index: usize,
    ) -> Vec<(bool, Vec<MetaValue>)> {
        let mut groups: Vec<_> = self
            .expected_arguments
            .iter()
            .filter(|(target, i, _)| *i == index && Self::names(db, target, call))
            .map(|(_, _, values)| (false, values.clone()))
            .collect();
        groups.extend(self.expected_parameter_groups(db, call, index));
        groups
    }

    /// Values offered by metadata and parameter attributes for completion.
    pub fn expected_arguments(&self, db: &PhpDb, call: &Called, index: usize) -> Vec<MetaValue> {
        let mut out: Vec<MetaValue> = Vec::new();
        for (target, i, values) in &self.expected_arguments {
            if *i == index && Self::names(db, target, call) {
                for v in values {
                    if !out.contains(v) {
                        out.push(v.clone());
                    }
                }
            }
        }
        for (_, values) in self.expected_parameter_groups(db, call, index) {
            for v in values {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
        }
        out
    }

    /// The values `expectedReturnValues()` declares for `call`.
    pub fn expected_returns(&self, db: &PhpDb, call: &Called) -> Vec<MetaValue> {
        let mut out = Vec::new();
        for (target, values) in &self.expected_returns {
            if Self::names(db, target, call) {
                for value in values {
                    if !out.contains(value) {
                        out.push(value.clone());
                    }
                }
            }
        }
        out
    }

    /// Whether `call` never returns (`exitPoint()`).
    pub fn is_exit_point(&self, db: &PhpDb, call: &Called) -> bool {
        self.exit_points.iter().any(|t| Self::names(db, t, call))
    }
}

/// `A | B` bit-flag sets are offered as their parts.
fn split_or(text: &str) -> Vec<&str> {
    let text = text.trim();
    if text.starts_with(['\'', '"']) || !text.contains('|') {
        return vec![text];
    }
    text.split('|').map(str::trim).collect()
}

/// A resolved call for metadata lookups.
#[derive(Clone, Debug, PartialEq)]
pub enum Called {
    /// A function FQN.
    Function(String),
    /// The receiver type and the method name.
    Method(PhpType, String),
}

/// The function or method `call` (a call node) invokes, for metadata lookups.
pub(crate) fn called(
    db: &PhpDb,
    unit: &super::query::Unit,
    call: &rustphp_syntax::php::PhpSyntaxNode,
) -> Option<Called> {
    use rustphp_syntax::php::PhpNodeKind as N;
    match call.kind().node()? {
        N::FuncCall => {
            let text = super::signature::first_name_text(call)?;
            let candidates = unit
                .names
                .resolve_function_or_constant(&text, super::names::NameRole::Function);
            let f = db.first_function(&candidates)?;
            Some(Called::Function(f.fqn.clone()))
        }
        N::MethodCall | N::NullsafeMethodCall | N::StaticCall => {
            let receiver = call.first_child()?;
            let name = super::signature::identifier_text(call)?;
            let ty = if call.kind().node() == Some(N::StaticCall) {
                super::signature::static_receiver(unit, &receiver)?
            } else {
                unit.types.type_of(&receiver)?.without_null()
            };
            Some(Called::Method(ty, name))
        }
        _ => None,
    }
}

/// Parse a rustphp `#[ArrayShape(['key' => 'type'])]` annotation on a
/// declaration or its parameter. No PHP expressions are evaluated: all keys
/// and type specifications must be static syntax.
pub fn array_shape_at(
    db: &PhpDb,
    location: &super::model::Location,
    parameter: Option<usize>,
) -> Option<PhpType> {
    shape_attribute_at(db, location, parameter, false)
}

pub fn object_shape_at(
    db: &PhpDb,
    location: &super::model::Location,
    parameter: Option<usize>,
) -> Option<PhpType> {
    shape_attribute_at(db, location, parameter, true)
}

fn shape_attribute_at(
    db: &PhpDb,
    location: &super::model::Location,
    parameter: Option<usize>,
    object: bool,
) -> Option<PhpType> {
    use rustphp_syntax::php::PhpNodeKind as N;
    let parse = db.parse(&location.path)?;
    let root = parse.syntax_node();
    let declaration = root
        .covering_element(location.range)
        .ancestors()
        .find(|node| {
            matches!(
                node.kind().node(),
                Some(N::FunctionDecl | N::MethodDecl | N::PropertyDecl)
            )
        })?;
    let names = NameContext::at(&root, declaration.text_range().start());
    let target = match parameter {
        Some(index) => ast::FunctionLike::cast(declaration.clone())?
            .params()
            .nth(index)?
            .syntax()
            .clone(),
        None => declaration,
    };
    shape_attribute_on_node(&target, &names, object)
}

/// Read an attribute on a declaration/parameter already in the current unit.
/// Keeping this node-level entry point avoids reparsing the file for params.
pub fn array_shape_on_node(
    target: &rustphp_syntax::php::PhpSyntaxNode,
    names: &NameContext,
) -> Option<PhpType> {
    shape_attribute_on_node(target, names, false)
}

pub fn object_shape_on_node(
    target: &rustphp_syntax::php::PhpSyntaxNode,
    names: &NameContext,
) -> Option<PhpType> {
    shape_attribute_on_node(target, names, true)
}

fn shape_attribute_on_node(
    target: &rustphp_syntax::php::PhpSyntaxNode,
    names: &NameContext,
    object: bool,
) -> Option<PhpType> {
    for attribute in ast::children::<ast::AttributeGroup>(target)
        .flat_map(|group| group.attributes().collect::<Vec<_>>())
    {
        let Some(name) = attribute.name() else {
            continue;
        };
        if !names
            .resolve_class_name(&super::names::compact_text(name.syntax()))
            .eq_ignore_ascii_case(if object {
                "reference-vendor\\reference-ide\\ObjectShape"
            } else {
                "reference-vendor\\reference-ide\\ArrayShape"
            })
        {
            continue;
        }
        let Some(args) = attribute.args() else {
            continue;
        };
        let Some(argument) = args.args().find(|arg| {
            arg.name()
                .is_none_or(|n| n.name().eq_ignore_ascii_case("shape"))
        }) else {
            continue;
        };
        let Some(array) = argument
            .value()
            .and_then(|value| ast::ArrayExpr::cast(value.syntax().clone()))
        else {
            continue;
        };
        let mut fields = Vec::new();
        let mut valid = true;
        for item in array.items().take(65) {
            if fields.len() >= 64 {
                valid = false;
                break;
            }
            let Some(key) = item
                .key()
                .and_then(|k| shape_string(&k.syntax().text().to_string()))
            else {
                valid = false;
                break;
            };
            let Some(spec) = item.value() else {
                valid = false;
                break;
            };
            let raw = spec.syntax().text().to_string();
            let ty = if let Some(type_name) = shape_string(&raw) {
                if type_name.len() > 256
                    || type_name.contains("*/")
                    || type_name.contains(['\r', '\n'])
                {
                    None
                } else {
                    super::phpdoc::parse(&format!("/** @return {type_name} */"), names).return_type
                }
            } else {
                raw.trim()
                    .strip_suffix("::class")
                    .map(|class| PhpType::named(names.resolve_class_name(class.trim())))
            };
            let Some(ty) = ty else {
                valid = false;
                break;
            };
            let optional = key.ends_with('?');
            let key = key.trim_end_matches('?').to_string();
            if key.is_empty() || fields.iter().any(|(previous, _, _)| previous == &key) {
                valid = false;
                break;
            }
            fields.push((key, ty, optional));
        }
        if valid && !fields.is_empty() {
            return Some(if object {
                PhpType::ObjectShape(fields)
            } else {
                PhpType::Shape(fields)
            });
        }
    }
    None
}

fn shape_string(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let quote = raw.chars().next()?;
    if !matches!(quote, '\'' | '"') || !raw.ends_with(quote) || raw.len() < 2 {
        return None;
    }
    let mut chars = raw[1..raw.len() - 1].chars();
    let mut out = String::new();
    while let Some(character) = chars.next() {
        if character == quote || quote == '"' && character == '$' {
            return None; // interpolation or a nonliteral concatenated expression
        }
        if character != '\\' {
            out.push(character);
            continue;
        }
        let next = chars.next()?;
        match next {
            '\\' => out.push('\\'),
            '\'' if quote == '\'' => out.push('\''),
            '"' | '$' if quote == '"' => out.push(next),
            'n' | 'r' | 't' | 'v' | 'e' | 'f' | 'x' | 'u' | '0'..='7' if quote == '"' => {
                return None
            }
            _ => {
                out.push('\\');
                out.push(next);
            }
        }
    }
    Some(out)
}

/// An existing PHPDoc shape wins. Native `array`/`mixed` and untyped
/// declarations may be refined, but unrelated or typed generic values win.
pub fn refine_array_shape(existing: PhpType, attribute: Option<PhpType>) -> PhpType {
    let Some(shape) = attribute else {
        return existing;
    };
    match &existing {
        PhpType::Mixed => shape,
        PhpType::Array { value, .. } if **value == PhpType::Mixed => shape,
        _ => existing,
    }
}

/// Refine only compatible native contracts; explicit structural PHPDoc wins.
pub fn refine_shapes(existing: PhpType, attribute: Option<PhpType>) -> PhpType {
    let Some(shape @ PhpType::ObjectShape(_)) = attribute else {
        return refine_array_shape(existing, attribute);
    };
    match existing {
        PhpType::Mixed | PhpType::Object => shape,
        PhpType::ObjectShape(_) => existing,
        PhpType::Named { .. } => PhpType::Intersection(vec![existing, shape]),
        PhpType::Union(items) => PhpType::union(
            items
                .into_iter()
                .map(|ty| refine_shapes(ty, Some(shape.clone()))),
        ),
        _ => existing,
    }
}

pub fn shape_metadata_at(
    db: &PhpDb,
    location: &super::model::Location,
    parameter: Option<usize>,
) -> Option<PhpType> {
    object_shape_at(db, location, parameter).or_else(|| array_shape_at(db, location, parameter))
}

pub fn shape_metadata_on_node(
    target: &rustphp_syntax::php::PhpSyntaxNode,
    names: &NameContext,
) -> Option<PhpType> {
    object_shape_on_node(target, names).or_else(|| array_shape_on_node(target, names))
}

/// Whether `path` is a metadata file (`.reference-ide.meta.php`, or inside a
/// `.reference-ide.meta.php` directory).
pub fn is_meta_file(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == ".reference-ide.meta.php")
        || path
            .ancestors()
            .skip(1)
            .any(|a| a.file_name().is_some_and(|n| n == ".reference-ide.meta.php"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::{MemorySource, PhpSource, WithoutMeta};
    use std::sync::Arc;

    const META: &str = r#"<?php
namespace reference-ide_META {
    override(\Psr\Container\ContainerInterface::get(0), map([
        '' => '@',
        'logger' => \Psr\Log\LoggerInterface::class,
        'repo' => '@Repository',
    ]));
    override(\app(0), map(['' => '@']));
    override(\Demo\Factory::make(0), type(0));
    override(\array_first(0), elementType(0));
    registerArgumentsSet('modes', \Demo\Mode::FAST, \Demo\Mode::SLOW, 'auto');
    expectedArguments(\Demo\Runner::run(), 0, argumentsSet('modes'));
    expectedArguments(\setcookie(), 5, true, false);
    expectedArguments(\json_encode(), 1, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR);
    expectedReturnValues(\Demo\Runner::status(), 'ok', 'error');
    exitPoint(\Demo\Runner::abort());
}
"#;

    fn db() -> PhpDb {
        let source = MemorySource::new();
        source.insert(
            "/p/Container.php",
            "<?php namespace Psr\\Container; interface ContainerInterface { public function get(string $id); }",
        );
        source.insert(
            "/p/App.php",
            "<?php namespace App; class Container implements \\Psr\\Container\\ContainerInterface { public function get(string $id) {} }",
        );
        PhpDb::new(Arc::new(source))
    }

    #[test]
    fn parses_and_applies_overrides() {
        let meta = PhpMeta::parse(META);
        assert_eq!(meta.overrides.len(), 4);
        let db = db();
        let get = Called::Method(PhpType::named("App\\Container"), "get".into());
        let ty = |name: &str| {
            meta.override_type(&db, &get, &[Some(name.to_string())], &[PhpType::String])
                .map(|t| t.to_string())
        };
        assert_eq!(ty("App\\Mailer").as_deref(), Some("\\App\\Mailer"));
        assert_eq!(ty("logger").as_deref(), Some("\\Psr\\Log\\LoggerInterface"));
        assert_eq!(ty("repo").as_deref(), Some("\\repoRepository"));
        let app = Called::Function("app".into());
        assert_eq!(
            meta.override_type(&db, &app, &[Some("App\\User".into())], &[])
                .map(|t| t.to_string())
                .as_deref(),
            Some("\\App\\User")
        );
        let make = Called::Method(PhpType::named("Demo\\Factory"), "MAKE".into());
        let class = PhpType::ClassString(Some(Box::new(PhpType::named("App\\Post"))));
        assert_eq!(
            meta.override_type(&db, &make, &[None], &[class])
                .map(|t| t.to_string())
                .as_deref(),
            Some("\\App\\Post")
        );
        let first = Called::Function("array_first".into());
        let list = PhpType::Array {
            key: Box::new(PhpType::Int),
            value: Box::new(PhpType::named("App\\User")),
        };
        assert_eq!(
            meta.override_type(&db, &first, &[None], &[list])
                .map(|t| t.to_string())
                .as_deref(),
            Some("\\App\\User")
        );
        // Another class's get() is not overridden.
        let other = Called::Method(PhpType::named("App\\Other"), "get".into());
        assert!(meta
            .override_type(&db, &other, &[Some("x".into())], &[])
            .is_none());
    }

    #[test]
    fn expected_values_sets_and_exit_points() {
        let meta = PhpMeta::parse(META);
        let db = db();
        let run = Called::Method(PhpType::named("Demo\\Runner"), "run".into());
        let values: Vec<String> = meta
            .expected_arguments(&db, &run, 0)
            .iter()
            .map(MetaValue::insert)
            .collect();
        assert_eq!(
            values,
            ["\\Demo\\Mode::FAST", "\\Demo\\Mode::SLOW", "'auto'"]
        );
        assert!(meta.expected_arguments(&db, &run, 1).is_empty());
        let json = Called::Function("json_encode".into());
        assert_eq!(meta.expected_arguments(&db, &json, 1).len(), 2);
        let status = Called::Method(PhpType::named("Demo\\Runner"), "status".into());
        assert_eq!(
            meta.expected_returns(&db, &status),
            [
                MetaValue::String("ok".into()),
                MetaValue::String("error".into())
            ]
        );
        let abort = Called::Method(PhpType::named("Demo\\Runner"), "abort".into());
        assert!(meta.is_exit_point(&db, &abort));
        assert!(is_meta_file(Path::new("/p/.reference-ide.meta.php")));
        assert!(is_meta_file(Path::new(
            "/p/.reference-ide.meta.php/laravel.meta.php"
        )));
        assert!(!is_meta_file(Path::new("/p/meta.php")));
    }

    #[test]
    fn array_shape_attributes_refine_calls_properties_and_parameters() {
        const DECLARATIONS: &str =
            include_str!("../../tests/fixtures/php-array-shape/attributes.php");
        let source = MemorySource::new();
        source.insert("/p/attributes.php", DECLARATIONS);
        let code = "<?php\n$s = new \\Fixture\\Store();\n$v = \\Fixture\\fetch();\n$row = $s->row;\n$static = \\Fixture\\Store::$staticRow;\n$method = $s->get();\n$documented = \\Fixture\\documented();\n$unknown = \\Fixture\\unknownShape();\n$unrelated = \\Fixture\\unrelatedAttribute();\n$v; $row; $static; $method; $documented; $unknown; $unrelated;\n$v[''];\n$row[''];\n";
        source.insert("/p/use.php", code);
        let db = PhpDb::new(Arc::new(source));
        let ty = |needle: &str| {
            let at = code.find(needle).unwrap() + 1;
            crate::php::type_at(
                &db,
                Path::new("/p/use.php"),
                rustphp_core::TextSize::new(at as u32),
            )
            .map(|t| t.to_string())
        };
        assert_eq!(ty("$v;"), Some("array{id: int, label?: string}".into()));
        assert_eq!(ty("$row;"), Some("array{title: string, age?: int}".into()));
        assert_eq!(ty("$static;"), Some("array{staticKey: bool}".into()));
        assert_eq!(ty("$method;"), Some("array{methodKey: string}".into()));
        assert_eq!(ty("$documented;"), Some("array{documented: int}".into()));
        assert_eq!(ty("$unknown;"), Some("array".into()));
        assert_eq!(ty("$unrelated;"), Some("array".into()));
        let index = DECLARATIONS.find("$arg['input']").unwrap() + 2;
        assert_eq!(
            crate::php::type_at(
                &db,
                Path::new("/p/attributes.php"),
                rustphp_core::TextSize::new(index as u32)
            )
            .map(|t| t.to_string()),
            Some("array{input: string}".into()),
        );
        let caret = code.find("$v[''").unwrap() + "$v['".len();
        let result = crate::php::completion::complete(
            &db,
            Path::new("/p/use.php"),
            code,
            caret,
            &crate::php::completion::CompletionOptions::default(),
        );
        assert!(
            result.items.iter().any(|item| item.label == "id"),
            "{:?}",
            result.items
        );
        assert!(
            result.items.iter().any(|item| item.label == "label"),
            "{:?}",
            result.items
        );
        let caret = code.find("$row[''").unwrap() + "$row['".len();
        let result = crate::php::completion::complete(
            &db,
            Path::new("/p/use.php"),
            code,
            caret,
            &crate::php::completion::CompletionOptions::default(),
        );
        assert!(
            result.items.iter().any(|item| item.label == "title"),
            "{:?}",
            result.items
        );
    }

    #[test]
    fn container_get_is_typed_through_the_metadata() {
        let source = MemorySource::new();
        source.insert("/p/.reference-ide.meta.php", META);
        source.insert(
            "/p/Container.php",
            "<?php namespace Psr\\Container; interface ContainerInterface { public function get(string $id); }",
        );
        source.insert(
            "/p/Mailer.php",
            "<?php namespace App; class Mailer { public function send(): bool {} }",
        );
        let code = "<?php\nfunction f(\\Psr\\Container\\ContainerInterface $c) {\n  $m = $c->get(\\App\\Mailer::class);\n  $n = $c->get('App\\Mailer');\n  $m; $n;\n}\n";
        source.insert("/p/use.php", code);
        let source: Arc<dyn PhpSource> = Arc::new(source);
        let db = PhpDb::new(source.clone());
        let untrusted = PhpDb::new(Arc::new(WithoutMeta(source)));
        let ty = |db: &PhpDb, needle: &str| {
            let at = code.rfind(needle).unwrap() + 1;
            crate::php::type_at(
                db,
                Path::new("/p/use.php"),
                rustphp_core::TextSize::new(at as u32),
            )
            .map(|t| t.to_string())
        };
        assert_eq!(ty(&db, "$m;").as_deref(), Some("\\App\\Mailer"));
        assert_eq!(ty(&db, "$n;").as_deref(), Some("\\App\\Mailer"));
        assert_ne!(ty(&untrusted, "$m;").as_deref(), Some("\\App\\Mailer"));
        assert_ne!(ty(&untrusted, "$n;").as_deref(), Some("\\App\\Mailer"));
    }

    #[test]
    fn parameter_attributes_offer_resolved_constants_and_flag_choices() {
        let source = MemorySource::new();
        source.insert("/p/declarations.php", "<?php namespace Demo; use reference-vendor\\reference-ide\\ExpectedValues as Choices; const RED = 'red'; class Flags { const A = 1; const B = 2; public static function set(#[Choices(flags: [self::A, self::B])] $flags) {} } function choose(#[Choices(values: [RED, 'blue'])] $color) {} ");
        let db = PhpDb::new(Arc::new(source));
        let meta = db.meta();
        let choose = Called::Function("Demo\\choose".into());
        assert_eq!(
            meta.expected_arguments(&db, &choose, 0),
            [
                MetaValue::Expr("\\Demo\\RED".into()),
                MetaValue::String("blue".into()),
            ]
        );
        let flags = Called::Method(PhpType::named("Demo\\Flags"), "set".into());
        assert_eq!(
            meta.expected_parameter_groups(&db, &flags, 0),
            [(
                true,
                vec![
                    MetaValue::Expr("\\Demo\\Flags::A".into()),
                    MetaValue::Expr("\\Demo\\Flags::B".into())
                ]
            ),]
        );
        assert!(meta.expected_arguments(&db, &choose, 1).is_empty());

        // No .reference-ide.meta.php file: attribute-only projects still offer
        // declaration-independent constant insertions at the call site.
        let code = "<?php \\Demo\\choose();";
        let at = code.find("choose(").unwrap() + "choose(".len();
        let result = crate::php::completion::complete(
            &db,
            Path::new("/p/use.php"),
            code,
            at,
            &crate::php::completion::CompletionOptions::default(),
        );
        let options: Vec<_> = result
            .items
            .iter()
            .map(|item| (item.label.as_str(), item.insert.as_str()))
            .collect();
        assert!(
            options.contains(&("Demo\\RED", "\\Demo\\RED")),
            "{options:?}"
        );
        assert!(options.contains(&("'blue'", "'blue'")), "{options:?}");
    }

    #[test]
    fn expected_arguments_are_completed_first() {
        let source = MemorySource::new();
        source.insert("/p/.reference-ide.meta.php", META);
        source.insert(
            "/p/Runner.php",
            "<?php namespace Demo; class Runner { public function run($mode) {} } class Mode { const FAST = 1; const SLOW = 2; }",
        );
        let code = "<?php\n$r = new \\Demo\\Runner();\n$r->run();\n";
        let db = PhpDb::new(Arc::new(source));
        let at = code.find("run(").unwrap() + 4;
        let options = crate::php::completion::CompletionOptions::default();
        let result =
            crate::php::completion::complete(&db, Path::new("/p/use.php"), code, at, &options);
        let labels: Vec<&str> = result.items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Demo\\Mode::FAST"), "{labels:?}");
        assert!(labels.contains(&"'auto'"), "{labels:?}");
        let fast = result
            .items
            .iter()
            .find(|i| i.label == "Demo\\Mode::FAST")
            .unwrap();
        assert_eq!(fast.insert, "\\Demo\\Mode::FAST");
        assert_eq!(fast.priority, 5);
    }
}

#[cfg(test)]
#[path = "object_shape_tests.rs"]
mod object_shape_tests;
