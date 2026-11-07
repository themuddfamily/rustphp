//! Rename (Shift+F6) for PHP: variables and parameters (with named
//! arguments at call sites), properties (incl. promoted constructor
//! parameters), methods and class constants (optionally through the
//! hierarchy), functions, global constants, classes / interfaces / traits /
//! enums (renaming the file per PSR-4) and namespaces (moving PSR-4
//! directories). PHPDoc and string occurrences are optional.

use std::path::{Path, PathBuf};

use rustphp_core::TextSize;
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::{PhpNodeKind as N, PhpTokenKind as T};

use super::occurrences::{occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{kind, sig_tokens, tkind};
use super::{
    is_identifier, is_namespace_name, is_reserved_class_name, EditSet, FileOp, PhpRefactoring,
    PhpWorkspace,
};

#[path = "rename_callables.rs"]
pub(crate) mod callables;

/// Rename options (the Rename dialog's check boxes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenameOptions {
    /// Methods / properties / constants: rename overriding and overridden
    /// members too (the hierarchy prompt).
    pub hierarchy: bool,
    /// Classes: PHPDoc references.
    pub in_comments: bool,
    /// Classes / functions: string literals holding the FQN. Also includes
    /// semantically confirmed callable strings/arrays for methods.
    pub in_strings: bool,
    /// Whole-word occurrences in plain comments (`//`, `#`, `/* */`): the
    /// "Search for text occurrences" option.
    pub in_text: bool,
    /// Classes: rename the file when it is named after the class.
    pub rename_file: bool,
    /// Namespaces: move the PSR-4 directory.
    pub move_directory: bool,
    /// Properties: rename the getter / setter (`getX`, `isX`, `setX`) too.
    pub accessors: bool,
}

impl Default for RenameOptions {
    fn default() -> Self {
        RenameOptions {
            hierarchy: true,
            in_comments: true,
            in_strings: false,
            in_text: false,
            rename_file: true,
            move_directory: true,
            accessors: true,
        }
    }
}

/// What the Rename dialog shows before the user types a new name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameTarget {
    pub symbol: Symbol,
    /// "class", "method", …
    pub what: &'static str,
    /// The current name as the user edits it (`$x` for variables, the
    /// full name for namespaces).
    pub old_name: String,
    /// Members: other classes declaring the member (the hierarchy prompt).
    pub related: Vec<String>,
    /// Properties: the getter / setter methods of the declaring class.
    pub accessors: Vec<String>,
}

/// The renameable symbol at `offset`.
pub fn rename_target(ws: &PhpWorkspace, path: &Path, offset: TextSize) -> Option<RenameTarget> {
    let symbol = symbol_at(ws, path, offset, true)?;
    let old_name = match &symbol {
        Symbol::Variable { name, .. } => format!("${name}"),
        Symbol::Member {
            kind: MemberKind::Property,
            name,
            ..
        } => format!("${name}"),
        other => other.name(),
    };
    let related = match &symbol {
        Symbol::Member {
            declaring, family, ..
        } => family
            .iter()
            .filter(|f| {
                !f.eq_ignore_ascii_case(declaring)
                    && !ws
                        .db
                        .class(f)
                        .is_some_and(|class| class.anonymous_id().is_some())
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    // Library code (vendor / stubs) cannot be renamed.
    if let Some(location) = declaration_path(ws, &symbol) {
        if !ws.files.contains(&location) && !matches!(symbol, Symbol::Variable { .. }) {
            return None;
        }
    }
    let accessors = accessor_names(ws, &symbol);
    Some(RenameTarget {
        what: symbol.describe(),
        symbol,
        old_name,
        related,
        accessors,
    })
}

fn declaration_path(ws: &PhpWorkspace, symbol: &Symbol) -> Option<PathBuf> {
    match symbol {
        Symbol::Class { fqn } => ws.db.class(fqn).map(|c| c.location.path.clone()),
        Symbol::Function { fqn } => ws.db.function(fqn).map(|f| f.location.path.clone()),
        Symbol::Constant { fqn } => ws.db.constant(fqn).map(|c| c.location.path.clone()),
        Symbol::Member { declaring, .. } => ws.db.class(declaring).map(|c| c.location.path.clone()),
        _ => None,
    }
}

/// Plans renaming the symbol at `offset` to `new_name` (`$` optional for
/// variables and properties).
pub fn rename(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    new_name: &str,
    options: RenameOptions,
) -> Result<PhpRefactoring, String> {
    let symbol = symbol_at(ws, path, offset, options.hierarchy).ok_or("Nothing to rename here")?;
    rename_symbol(ws, &symbol, new_name, options)
}

/// Plans renaming `symbol`.
pub fn rename_symbol(
    ws: &PhpWorkspace,
    symbol: &Symbol,
    new_name: &str,
    options: RenameOptions,
) -> Result<PhpRefactoring, String> {
    if let Symbol::Class { fqn } = symbol {
        if ws
            .db
            .class(fqn)
            .is_some_and(|class| class.anonymous_id().is_some())
        {
            return Err("Anonymous classes have no class name to rename".into());
        }
    }
    let new_name = new_name.trim();
    let bare = new_name.trim_start_matches('$');
    let valid = match symbol {
        Symbol::Namespace { .. } => is_namespace_name(new_name),
        Symbol::Class { .. } => is_identifier(bare) && !is_reserved_class_name(bare),
        _ => is_identifier(bare),
    };
    if !valid {
        return Err(format!(
            "'{new_name}' is not a valid {} name",
            symbol.describe()
        ));
    }
    if bare == "this" {
        return Err("'$this' cannot be used as a variable name".into());
    }
    let old = symbol.name();
    if matches!(
        symbol,
        Symbol::Member {
            kind: MemberKind::Method,
            ..
        }
    ) && old.starts_with("__")
    {
        return Err(format!("Magic method {old}() cannot be renamed"));
    }
    if bare == old {
        return Err("The new name is the same as the old one".into());
    }
    let mut warnings = Vec::new();
    conflicts(ws, symbol, bare, &mut warnings);
    let search = Search {
        docs: options.in_comments,
        strings: options.in_strings,
        text: options.in_text,
    };
    let mut found = occurrences(ws, symbol, search);
    if options.in_strings {
        let callable = callables::collect(ws, symbol);
        found.retain(|occurrence| {
            if occurrence.kind != OccurrenceKind::String {
                return true;
            }
            if matches!(
                symbol,
                Symbol::Member {
                    kind: MemberKind::Method,
                    ..
                }
            ) {
                return false;
            }
            !callable.covers(&occurrence.path, occurrence.range)
        });
        found.extend(callable.edits);
    }
    if found.is_empty() {
        return Err("No occurrences found".into());
    }
    let mut edits = EditSet::default();
    for occurrence in &found {
        let text = ws.text(&occurrence.path).unwrap_or_default();
        let current = &text[occurrence.range];
        let replacement = match symbol {
            Symbol::Variable { .. } => {
                if occurrence.kind == OccurrenceKind::NamedArgument
                    || occurrence.kind == OccurrenceKind::String
                {
                    bare.to_string()
                } else {
                    format!("${bare}")
                }
            }
            Symbol::Member {
                kind: MemberKind::Property,
                ..
            } => {
                if current.starts_with('$') {
                    format!("${bare}")
                } else {
                    bare.to_string()
                }
            }
            Symbol::Namespace { .. } => new_name.trim_start_matches('\\').to_string(),
            _ => bare.to_string(),
        };
        edits.add(&occurrence.path, occurrence.range, replacement);
    }
    let mut ops_extra = Vec::new();
    match symbol {
        // A promoted constructor parameter is also a variable in the body.
        Symbol::Member {
            kind: MemberKind::Property,
            name,
            ..
        } => {
            for occurrence in found
                .iter()
                .filter(|o| o.kind == OccurrenceKind::Declaration)
            {
                let Some(parse) = ws.db.parse(&occurrence.path) else {
                    continue;
                };
                let root = parse.syntax_node();
                let Some(token) = rustphp_syntax::php::query::significant_token_at(
                    &root,
                    occurrence.range.start(),
                ) else {
                    continue;
                };
                let Some(param) = token.parent().filter(|p| kind(p) == Some(N::Param)) else {
                    continue;
                };
                let Some(method) = param.ancestors().find(|a| kind(a) == Some(N::MethodDecl))
                else {
                    continue;
                };
                // Named arguments of `new Class(name: …)`.
                if let Some(ctor_name) = super::syntax::decl_name(&method) {
                    if let Some(ctor) =
                        symbol_at(ws, &occurrence.path, ctor_name.text_range().start(), true)
                    {
                        let mut named = Vec::new();
                        super::occurrences::named_arguments(ws, &ctor, name, &mut named);
                        for o in named {
                            edits.add(&o.path, o.range, bare.to_string());
                        }
                    }
                }
                let dollar = format!("${name}");
                for t in method
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                {
                    if tkind(&t) == T::Variable
                        && t.text() == dollar
                        && t.parent().is_some_and(|p| kind(&p) == Some(N::Variable))
                        && super::syntax::scope_of(&t.parent().unwrap()) == method
                    {
                        edits.add(&occurrence.path, t.text_range(), format!("${bare}"));
                    }
                }
            }
        }
        Symbol::Class { fqn } if options.rename_file => {
            if let Some(class) = ws.db.class(fqn) {
                let file = &class.location.path;
                let named_after = file
                    .file_stem()
                    .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(&old));
                let single = ws.db.file_model(file).is_some_and(|m| m.classes.len() == 1);
                if named_after && single {
                    let target = file.with_file_name(format!("{bare}.php"));
                    if target.exists() && target != *file {
                        warnings.push(format!(
                            "{} already exists; the file was not renamed",
                            target.display()
                        ));
                    } else {
                        ops_extra.push(FileOp::Move(file.clone(), target));
                    }
                }
            }
        }
        Symbol::Namespace { name } if options.move_directory => {
            let old_dir = ws
                .psr4_path(&format!("{name}\\X"))
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let new_dir = ws
                .psr4_path(&format!("{}\\X", new_name.trim_start_matches('\\')))
                .and_then(|p| p.parent().map(Path::to_path_buf));
            match (old_dir, new_dir) {
                (Some(old_dir), Some(new_dir)) => {
                    for file in ws.files.iter().filter(|f| f.starts_with(&old_dir)) {
                        let rel = file.strip_prefix(&old_dir).expect("prefix");
                        let target = new_dir.join(rel);
                        if target == *file {
                            continue;
                        }
                        if target.exists() || ws.files.contains(&target) {
                            warnings.push(format!(
                                "{} exists; the file was not moved",
                                target.display()
                            ));
                        } else {
                            ops_extra.push(FileOp::Move(file.clone(), target));
                        }
                    }
                }
                (Some(_), None) => warnings.push(format!(
                    "No PSR-4 root covers the target namespace {new_name}; files stay where they are"
                )),
                _ => {}
            }
        }
        _ => {}
    }
    // `@property` / `@method` tags of the family's class docblocks.
    if let Symbol::Member {
        kind: member_kind,
        family,
        ..
    } = symbol
    {
        doc_tag_edits(ws, *member_kind, family, &old, bare, &mut edits);
    }
    // Getter / setter of a renamed property.
    if options.accessors {
        if let Symbol::Member {
            kind: MemberKind::Property,
            declaring,
            ..
        } = symbol
        {
            for accessor in accessor_names(ws, symbol) {
                let prefix = &accessor[..accessor.len() - old.len()];
                let new_accessor = format!("{prefix}{}", ucfirst(bare));
                let Some(class) = ws.db.class(declaring) else {
                    continue;
                };
                let Some(method) = class
                    .methods
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(&accessor))
                else {
                    continue;
                };
                let method_symbol = Symbol::Member {
                    kind: MemberKind::Method,
                    name: method.name.clone(),
                    declaring: declaring.clone(),
                    family: if options.hierarchy {
                        super::occurrences::member_family(
                            ws,
                            declaring,
                            MemberKind::Method,
                            &method.name,
                        )
                    } else {
                        std::collections::BTreeSet::from([declaring.to_ascii_lowercase()])
                    },
                };
                let renamed = rename_symbol(
                    ws,
                    &method_symbol,
                    &new_accessor,
                    RenameOptions {
                        accessors: false,
                        ..options
                    },
                )?;
                warnings.extend(renamed.warnings);
                for op in renamed.ops {
                    if let FileOp::Edit(p, list) = op {
                        for (r, t) in list {
                            edits.add(&p, r, t);
                        }
                    }
                }
            }
        }
    }
    let mut ops = edits.into_ops()?;
    ops.extend(ops_extra);
    Ok(PhpRefactoring {
        title: format!("Rename {} '{}' to '{}'", symbol.describe(), old, bare),
        ops,
        warnings,
    })
}

/// Name clashes the user is warned about.
fn conflicts(ws: &PhpWorkspace, symbol: &Symbol, new: &str, warnings: &mut Vec<String>) {
    match symbol {
        Symbol::Class { fqn } => {
            let target = match fqn.rsplit_once('\\') {
                Some((ns, _)) => format!("{ns}\\{new}"),
                None => new.to_string(),
            };
            if ws.db.class(&target).is_some() {
                warnings.push(format!("Class {target} already exists"));
            }
        }
        Symbol::Function { fqn } => {
            let target = match fqn.rsplit_once('\\') {
                Some((ns, _)) => format!("{ns}\\{new}"),
                None => new.to_string(),
            };
            if ws.db.function(&target).is_some() {
                warnings.push(format!("Function {target}() already exists"));
            }
        }
        Symbol::Member { kind, family, .. } => {
            for class in family {
                if let Some(info) = ws.db.class(class) {
                    let clash = match kind {
                        MemberKind::Method => info
                            .methods
                            .iter()
                            .any(|m| m.name.eq_ignore_ascii_case(new)),
                        MemberKind::Property => info.properties.iter().any(|p| p.name == new),
                        _ => info.constants.iter().any(|c| c.name == new),
                    };
                    if clash {
                        warnings.push(format!(
                            "{} already has a {} named {new}",
                            info.display_name(),
                            symbol.describe()
                        ));
                    }
                }
            }
        }
        Symbol::Variable { path, scopes, .. } => {
            if let Some(parse) = ws.db.parse(path) {
                let dollar = format!("${new}");
                let root = parse.syntax_node();
                let clash = root
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .any(|t| {
                        t.text() == dollar
                            && t.parent().is_some_and(|p| {
                                scopes.contains(&super::syntax::scope_of(&p).text_range())
                            })
                    });
                if clash {
                    warnings.push(format!("Variable {dollar} is already used in this scope"));
                }
            }
        }
        _ => {}
    }
    let _ = sig_tokens;
}

fn ucfirst(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// `getX` / `isX` / `setX` methods of the property's declaring class.
fn accessor_names(ws: &PhpWorkspace, symbol: &Symbol) -> Vec<String> {
    let Symbol::Member {
        kind: MemberKind::Property,
        name,
        declaring,
        ..
    } = symbol
    else {
        return Vec::new();
    };
    let Some(class) = ws.db.class(declaring) else {
        return Vec::new();
    };
    let suffix = ucfirst(name);
    ["get", "is", "has", "set"]
        .iter()
        .filter_map(|p| {
            let wanted = format!("{p}{suffix}");
            class
                .methods
                .iter()
                .find(|m| !m.magic && m.name.eq_ignore_ascii_case(&wanted))
                .map(|m| m.name.clone())
        })
        .collect()
}

/// Edits renaming `@property… $old` / `@method … old(` tags in the class
/// docblocks of `family`.
fn doc_tag_edits(
    ws: &PhpWorkspace,
    kind: MemberKind,
    family: &std::collections::BTreeSet<String>,
    old: &str,
    new: &str,
    edits: &mut EditSet,
) {
    for fqn in family {
        let Some((path, node)) = super::members::class_node(ws, fqn) else {
            continue;
        };
        if !ws.files.contains(&path) {
            continue;
        }
        let Some(doc) = rustphp_syntax::php::query::doc_comment(&node) else {
            continue;
        };
        let base = usize::from(doc.text_range().start());
        let mut offset = 0;
        for line in doc.text().split_inclusive('\n') {
            let trimmed = line.trim_start_matches([' ', '\t', '*', '/']);
            let tag_ok = match kind {
                MemberKind::Property => trimmed.starts_with("@property"),
                MemberKind::Method => trimmed.starts_with("@method"),
                _ => false,
            };
            if tag_ok {
                let needle = match kind {
                    MemberKind::Property => format!("${old}"),
                    _ => format!("{old}("),
                };
                if let Some(at) = find_word(line, &needle, kind == MemberKind::Method) {
                    let len = if kind == MemberKind::Property {
                        old.len() + 1
                    } else {
                        old.len()
                    };
                    let replacement = if kind == MemberKind::Property {
                        format!("${new}")
                    } else {
                        new.to_string()
                    };
                    let start = base + offset + at;
                    edits.add(&path, super::syntax::range(start, start + len), replacement);
                }
            }
            offset += line.len();
        }
    }
}

/// `needle` in `line` at a word boundary (methods: case-insensitive).
fn find_word(line: &str, needle: &str, ignore_case: bool) -> Option<usize> {
    let hay = if ignore_case {
        line.to_ascii_lowercase()
    } else {
        line.to_string()
    };
    let needle = if ignore_case {
        needle.to_ascii_lowercase()
    } else {
        needle.to_string()
    };
    let mut from = 0;
    while let Some(i) = hay[from..].find(&needle) {
        let at = from + i;
        let before = hay[..at].chars().last();
        let after = hay[at + needle.len()..].chars().next();
        let boundary_before = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        let boundary_after =
            needle.ends_with('(') || after.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if boundary_before && boundary_after {
            return Some(at);
        }
        from = at + needle.len();
    }
    None
}

#[cfg(test)]
#[path = "rename_callable_tests.rs"]
mod callable_tests;
