//! Transactional global function/constant moves. No filesystem writes occur here.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{Resolved, resolve_at};
use rustphp_syntax::php::ast::{ConstDecl, PhpAstNode, UseDecl, UseKind};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::super::occurrences::{
    Occurrence, OccurrenceKind, Search, Symbol, occurrences, symbol_at,
};
use super::super::syntax::{kind, range, sig_tokens, tkind, trimmed_range};
use super::super::{EditSet, FileOp, PhpRefactoring, PhpWorkspace, apply_edits, is_namespace_name};

/// Input snapshots must be checked immediately before applying the entire plan.
/// `None` means the path must still be absent, including unsaved editor buffers.
#[derive(Debug)]
pub struct MoveGlobalPlan {
    pub plan: PhpRefactoring,
    pub inputs: BTreeMap<PathBuf, Option<String>>,
}

pub fn move_global_symbol(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    offset: TextSize,
    target_namespace: &str,
    target_file: &Path,
) -> Result<PhpRefactoring, String> {
    Ok(move_global_symbol_checked(ws, path, offset, target_namespace, target_file)?.plan)
}

/// Checked-preview variant; includes Composer and destination snapshots as well
/// as source/reference buffers. Callers must apply all operations atomically.
pub fn move_global_symbol_checked(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    offset: TextSize,
    target_namespace: &str,
    target_file: &Path,
) -> Result<MoveGlobalPlan, String> {
    let analysis_inputs = ws
        .files
        .iter()
        .filter_map(|path| ws.text(path).map(|text| (path.clone(), text)))
        .collect::<BTreeMap<_, _>>();
    let namespace = target_namespace.trim().trim_matches('\\');
    if !namespace.is_empty() && !is_namespace_name(namespace) {
        return Err("The target namespace is not valid".into());
    }
    if path == target_file {
        return Err("Choose a different destination file".into());
    }
    let symbol =
        symbol_at(ws, path, offset, false).ok_or("Select a global function or constant")?;
    let (old, function, location) = match &symbol {
        Symbol::Function { fqn } => (fqn, true, ws.db.function(fqn).map(|v| v.location.clone())),
        Symbol::Constant { fqn } => (fqn, false, ws.db.constant(fqn).map(|v| v.location)),
        _ => return Err("Only global functions and constants can be moved".into()),
    };
    let location = location.ok_or("The declaration could not be resolved")?;
    let source = location.path;
    if source == target_file {
        return Err("Choose a different destination file".into());
    }
    if !ws.files.contains(&source) {
        return Err("Library declarations cannot be moved".into());
    }
    // Multiple declarations make resolution order-dependent, even when the
    // database happens to return one of them first.
    let count = ws
        .files
        .iter()
        .filter_map(|p| ws.db.file_model(p))
        .map(|model| {
            if function {
                model
                    .functions
                    .iter()
                    .filter(|v| v.fqn.eq_ignore_ascii_case(old))
                    .count()
            } else {
                model
                    .constants
                    .iter()
                    .filter(|v| same_constant(&v.fqn, old))
                    .count()
            }
        })
        .sum::<usize>();
    if count != 1 {
        return Err("The symbol has ambiguous declarations".into());
    }
    let short = old.rsplit('\\').next().unwrap();
    let new = if namespace.is_empty() {
        short.into()
    } else {
        format!("{namespace}\\{short}")
    };
    if (function && ws.db.function(&new).is_some() && !new.eq_ignore_ascii_case(old))
        || (!function
            && !same_constant(&new, old)
            && (ws.db.constant(&new).is_some()
                || ws
                    .files
                    .iter()
                    .filter_map(|p| ws.db.file_model(p))
                    .any(|m| m.constants.iter().any(|c| same_constant(&c.fqn, &new)))))
    {
        return Err(format!("The destination already declares {new}"));
    }
    let text = ws.text(&source).ok_or("Cannot read the source buffer")?;
    let parse = ws.db.parse(&source).ok_or("Cannot parse the source")?;
    if !parse.ok() {
        return Err("Fix source syntax errors before moving a declaration".into());
    }
    let root = parse.syntax_node();
    if root.text().to_string() != text.as_ref() {
        return Err("The source changed while planning the move".into());
    }
    let mut baselines = BTreeMap::new();
    baselines.insert(source.clone(), Some(text.to_string()));
    let declaration = significant_token_at(&root, location.range.start())
        .and_then(|t| t.parent())
        .and_then(|n| {
            n.ancestors().find(|n| {
                kind(n)
                    == Some(if function {
                        N::FunctionDecl
                    } else {
                        N::ConstDecl
                    })
            })
        })
        .ok_or("Cannot locate the global declaration")?;
    if declaration.ancestors().skip(1).any(|n| {
        matches!(
            kind(&n),
            Some(
                N::FunctionDecl
                    | N::MethodDecl
                    | N::Closure
                    | N::IfStmt
                    | N::ClassDecl
                    | N::WhileStmt
                    | N::ForStmt
                    | N::ForeachStmt
                    | N::SwitchStmt
                    | N::TryStmt
            )
        )
    }) {
        return Err("Conditional or nested declarations cannot be moved safely".into());
    }
    let parent = declaration.parent().ok_or("Missing declaration scope")?;
    if kind(&parent) != Some(N::SourceFile)
        && !(kind(&parent) == Some(N::Block)
            && parent
                .parent()
                .is_some_and(|n| kind(&n) == Some(N::NamespaceDecl)))
    {
        return Err("Only unconditional namespace-level declarations can be moved".into());
    }
    if !function && ConstDecl::cast(declaration.clone()).is_none_or(|d| d.items().count() != 1) {
        return Err("Split the multi-constant declaration before moving one constant".into());
    }
    let project = source
        .ancestors()
        .skip(1)
        .find(|p| p.join("composer.json").is_file());
    guard_path(ws, &source, project)?;
    guard_path(ws, target_file, project)?;
    if project.is_none() && ws.roots.is_empty() {
        let mut owner = source
            .parent()
            .ok_or("The source has no owning directory")?;
        for file in ws.files {
            while !file.starts_with(owner) {
                owner = owner
                    .parent()
                    .ok_or("Cannot establish the project directory")?;
            }
        }
        if owner.parent().is_none() || !target_file.starts_with(owner) {
            return Err("The destination is outside the known project directory".into());
        }
    }
    if target_file.extension().and_then(|v| v.to_str()) != Some("php") {
        return Err("The destination must be a PHP file".into());
    }
    let span = attached_range(&text, &declaration);
    if declaration.descendants().skip(1).any(|n| {
        matches!(
            kind(&n),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::FunctionDecl)
        )
    }) {
        return Err("Move nested named declarations separately first".into());
    }
    let mut moved_edits = Vec::new();
    // File/namespace/function magic constants are deliberately rejected rather
    // than changing their runtime meaning or replacing constant expressions.
    for token in declaration
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if matches!(
            tkind(&token),
            T::File
                | T::Dir
                | T::Line
                | T::NsC
                | T::FuncC
                | T::MethodC
                | T::Include
                | T::IncludeOnce
                | T::Require
                | T::RequireOnce
                | T::Eval
        ) {
            return Err("The declaration uses location-dependent magic constants or include/eval code; extract them before moving".into());
        }
    }
    for name in declaration
        .descendants()
        .filter(|n| kind(n) == Some(N::Name))
    {
        let written = name.text().to_string();
        let written = written.trim();
        if builtin_type(written) {
            continue;
        }
        if matches!(
            written.to_ascii_lowercase().as_str(),
            "self" | "parent" | "static"
        ) {
            // These are valid only inside a nested class; retain lexical scope.
            continue;
        }
        let resolved = resolve_at(ws.db, &source, trimmed_range(&name).start());
        let fqn = match resolved {
            Some(Resolved::Class { fqn, .. }) => fqn,
            Some(Resolved::Function {
                fqn,
                function: found,
            }) => {
                if found.is_none()
                    && !written.contains('\\')
                    && !NameContext::at(&root, name.text_range().start())
                        .functions
                        .contains_key(&written.to_ascii_lowercase())
                {
                    return Err(format!("Cannot prove the binding of function {written}"));
                }
                if fqn.eq_ignore_ascii_case(old) && function {
                    new.clone()
                } else {
                    fqn
                }
            }
            Some(Resolved::Constant {
                fqn,
                constant: found,
            }) => {
                if found.is_none()
                    && !written.contains('\\')
                    && !NameContext::at(&root, name.text_range().start())
                        .constants
                        .contains_key(written)
                {
                    return Err(format!("Cannot prove the binding of constant {written}"));
                }
                if same_constant(&fqn, old) && !function {
                    new.clone()
                } else {
                    fqn
                }
            }
            _ => continue,
        };
        moved_edits.push((trimmed_range(&name), format!("\\{fqn}")));
    }
    rebind_docs(
        ws,
        &source,
        &root,
        span,
        old,
        &new,
        function,
        &mut moved_edits,
    )?;
    let mut edits = EditSet::default();
    let mut rewritten_imports = BTreeSet::new();
    let mut references = occurrences(
        ws,
        &symbol,
        Search {
            docs: false,
            strings: false,
        },
    );
    // The shared occurrence query deliberately prefilters by the written short
    // name. Walk semantic names too: aliases and namespace-relative tokens need
    // to follow the binding even when their spelling differs from the symbol.
    for file in ws.files {
        let Some(parsed) = ws.db.parse(file) else {
            continue;
        };
        for name in parsed
            .syntax_node()
            .descendants()
            .filter(|n| kind(n) == Some(N::Name))
        {
            let r = trimmed_range(&name);
            let matches = match resolve_at(ws.db, file, r.start()) {
                Some(Resolved::Function { fqn, .. }) if function => fqn.eq_ignore_ascii_case(old),
                Some(Resolved::Constant { fqn, .. }) if !function => same_constant(&fqn, old),
                _ => false,
            };
            if matches {
                references.push(Occurrence {
                    path: file.clone(),
                    range: r,
                    kind: OccurrenceKind::Reference,
                });
            }
        }
    }
    if function {
        for file in ws.files {
            let Some(parsed) = ws.db.parse(file) else {
                continue;
            };
            for token in parsed
                .syntax_node()
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| tkind(t) == T::DocComment)
            {
                let doc = token.text();
                for (at, _) in doc.match_indices("@see ") {
                    let start = at + 5 + doc[at + 5..].len() - doc[at + 5..].trim_start().len();
                    let end = doc[start..]
                        .find(|c: char| c.is_whitespace() || c == '(' || c == '*')
                        .map_or(doc.len(), |n| start + n);
                    let base = usize::from(token.text_range().start());
                    if matches!(resolve_at(ws.db, file, TextSize::from((base + start) as u32)), Some(Resolved::Function { fqn, .. }) if fqn.eq_ignore_ascii_case(old))
                    {
                        references.push(Occurrence {
                            path: file.clone(),
                            range: range(base + start, base + end),
                            kind: OccurrenceKind::Doc,
                        });
                    }
                }
            }
        }
    }
    for occurrence in references {
        if !function && occurrence.path == source && !span.contains_range(occurrence.range) {
            let parsed = ws
                .db
                .parse(&source)
                .ok_or("Cannot inspect constant dependencies")?;
            if significant_token_at(&parsed.syntax_node(), occurrence.range.start())
                .and_then(|t| t.parent())
                .is_some_and(|n| {
                    n.ancestors().any(|a| {
                        matches!(
                            kind(&a),
                            Some(N::ConstDecl | N::ClassConstDecl | N::PropertyDecl)
                        )
                    })
                })
            {
                return Err("A retained constant initializer depends on the moved constant; move its dependency group together manually".into());
            }
        }
        if occurrence.kind == OccurrenceKind::Declaration
            || (occurrence.path == source && span.contains_range(occurrence.range))
        {
            continue;
        }
        let parsed = ws
            .db
            .parse(&occurrence.path)
            .ok_or("Cannot parse a reference file")?;
        if !parsed.ok() {
            return Err("Fix syntax errors in reference files before moving".into());
        }
        let other_root = parsed.syntax_node();
        baselines
            .entry(occurrence.path.clone())
            .or_insert_with(|| Some(other_root.text().to_string()));
        if occurrence.kind == OccurrenceKind::Doc {
            edits.add(&occurrence.path, occurrence.range, format!("\\{new}"));
            continue;
        }
        let token = significant_token_at(&other_root, occurrence.range.start())
            .ok_or("Cannot locate a reference")?;
        if occurrence.kind == OccurrenceKind::Import {
            let decl = token
                .parent()
                .and_then(|n| n.ancestors().find(|n| kind(n) == Some(N::UseDecl)))
                .ok_or("Cannot inspect a use declaration")?;
            let key = (occurrence.path.clone(), decl.text_range().start());
            if rewritten_imports.insert(key) {
                edits.add(
                    &occurrence.path,
                    trimmed_range(&decl),
                    rewrite_use(&decl, old, &new, function)?,
                );
            }
        } else {
            // Fully qualifying also handles aliases, namespace-relative names,
            // and first-class callable syntax without adding colliding imports.
            edits.add(&occurrence.path, token.text_range(), format!("\\{new}"));
        }
    }
    let callables = super::super::rename::callables::collect(ws, &symbol);
    for occurrence in callables.edits {
        let parsed = ws
            .db
            .parse(&occurrence.path)
            .ok_or("Cannot parse a callable reference")?;
        baselines
            .entry(occurrence.path.clone())
            .or_insert_with(|| Some(parsed.syntax_node().text().to_string()));
        let token = significant_token_at(&parsed.syntax_node(), occurrence.range.start())
            .ok_or("Cannot inspect a callable literal")?;
        let raw = token.text();
        if raw.len() < 2 {
            return Err("Cannot inspect a callable literal".into());
        }
        let quote = &raw[..1];
        let replacement = if raw.contains("\\\\") || quote == "\"" {
            new.replace('\\', "\\\\")
        } else {
            new.clone()
        };
        let replacement = format!("{quote}{replacement}{quote}");
        if occurrence.path == source && span.contains_range(token.text_range()) {
            moved_edits.push((token.text_range(), replacement));
        } else {
            edits.add(&occurrence.path, token.text_range(), replacement);
        }
    }
    let fragment = fragment_with_edits(&text, span, moved_edits)?;
    edits.add(&source, span, String::new());
    let target_text = ws.text(target_file).map(|s| s.to_string());
    if target_text.is_none() && target_file.exists() {
        return Err("Open/index the existing destination before moving into it".into());
    }
    let strict = strict_types(&text)?;
    let mut create = None;
    match &target_text {
        Some(target) => {
            if !ws.files.iter().any(|p| p == target_file) {
                return Err("The destination is not a project PHP file".into());
            }
            if strict_types(target)? != strict {
                return Err("Source and destination strict_types modes differ".into());
            }
            let target_parse = ws
                .db
                .parse(target_file)
                .ok_or("Cannot parse the destination")?;
            if !target_parse.ok() {
                return Err("Fix destination syntax errors before moving".into());
            }
            let target_root = target_parse.syntax_node();
            if target_root.text().to_string() != *target {
                return Err("The destination changed while planning".into());
            }
            baselines.insert(target_file.into(), Some(target.clone()));
            let at = destination(&target_root, target, namespace)?;
            let target_names = NameContext::at(&target_root, TextSize::from(at as u32));
            if (function
                && target_names
                    .functions
                    .contains_key(&short.to_ascii_lowercase()))
                || (!function && target_names.constants.contains_key(short))
            {
                return Err("A destination import already binds the declaration name".into());
            }
            edits.add(
                target_file,
                range(at, at),
                format!("\n\n{}\n", fragment.trim()),
            );
        }
        None => {
            let header = if strict {
                "<?php\ndeclare(strict_types=1);\n"
            } else {
                "<?php\n"
            };
            let ns = if namespace.is_empty() {
                String::new()
            } else {
                format!("\nnamespace {namespace};\n")
            };
            create = Some(format!("{header}{ns}\n{}\n", fragment.trim()));
        }
    }
    let mut warnings = vec!["Dynamic names and manual include/bootstrap paths require review; ordinary string text is unchanged".into()];
    register_composer(
        project,
        &source,
        target_file,
        &mut edits,
        &mut baselines,
        &mut warnings,
        function,
        inert_file(&root)
            && target_text.as_ref().is_none_or(|_| {
                ws.db
                    .parse(target_file)
                    .is_some_and(|p| inert_file(&p.syntax_node()))
            }),
    )?;
    let mut ops = edits.into_ops()?;
    for op in &ops {
        if let FileOp::Edit(p, _) = op {
            let expected = baselines
                .get(p)
                .and_then(|v| v.as_ref())
                .ok_or("Missing move input snapshot")?;
            let current = if p.file_name().is_some_and(|name| name == "composer.json") {
                std::fs::read_to_string(p).map_err(|e| e.to_string())?
            } else {
                ws.text(p)
                    .ok_or("An edited PHP buffer disappeared")?
                    .to_string()
            };
            if &current != expected {
                return Err("A move input changed while planning; preview again".into());
            }
        }
    }
    for (file, expected) in &analysis_inputs {
        if ws.text(file).as_deref() != Some(expected.as_ref()) {
            return Err("Project PHP inputs changed while planning; preview again".into());
        }
    }
    if let Some(content) = create {
        baselines.insert(target_file.into(), None);
        ops.push(FileOp::Create(target_file.into(), content));
    }
    Ok(MoveGlobalPlan {
        plan: PhpRefactoring {
            title: format!("Move {old} to {new}"),
            ops,
            warnings,
        },
        inputs: baselines,
    })
}

fn same_constant(left: &str, right: &str) -> bool {
    fn split(name: &str) -> (&str, &str) {
        name.rsplit_once('\\').unwrap_or(("", name))
    }
    let (lns, lname) = split(left);
    let (rns, rname) = split(right);
    lname == rname && lns.eq_ignore_ascii_case(rns)
}

fn guard_path(ws: &PhpWorkspace<'_>, path: &Path, project: Option<&Path>) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || path
            .ancestors()
            .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
    {
        return Err(
            "Move paths must be absolute project paths without symlinks or traversal".into(),
        );
    }
    let roots = ws
        .roots
        .iter()
        .map(|r| (r.prefix.clone(), r.dir.clone()))
        .collect::<Vec<_>>();
    if !rustphp_semantic::php::create_guard::writable_target(path, project, &roots, None) {
        return Err("The move would write outside the owned project".into());
    }
    Ok(())
}

fn attached_range(text: &str, declaration: &PhpSyntaxNode) -> TextRange {
    let mut start = usize::from(trimmed_range(declaration).start());
    // Include an immediately preceding PHPDoc, including attributes if they are
    // already part of the declaration node. Never steal an unrelated comment.
    let before = text[..start].trim_end();
    if before.ends_with("*/") {
        if let Some(doc) = before.rfind("/**") {
            if before[doc..].find("*/") == Some(before.len() - doc - 2) {
                start = doc;
            }
        }
    }
    let line = text[..start].rfind('\n').map_or(0, |i| i + 1);
    if text[line..start].trim().is_empty() {
        start = line;
    }
    let mut end = usize::from(trimmed_range(declaration).end());
    if text[end..].starts_with("\r\n") {
        end += 2;
    } else if text[end..].starts_with('\n') {
        end += 1;
    }
    range(start, end)
}

fn builtin_type(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "self"
            | "static"
            | "parent"
            | "int"
            | "float"
            | "bool"
            | "string"
            | "array"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "callable"
            | "iterable"
            | "null"
            | "true"
            | "false"
    )
}

fn fragment_with_edits(
    text: &str,
    span: TextRange,
    edits: Vec<(TextRange, String)>,
) -> Result<String, String> {
    let mut unique = BTreeMap::new();
    for (r, replacement) in edits {
        if !span.contains_range(r) {
            return Err("A moved reference escaped its declaration".into());
        }
        unique.insert((r.start(), r.end()), replacement);
    }
    let mut previous = span.start();
    let mut relative = Vec::new();
    for ((start, end), replacement) in unique {
        if start < previous {
            return Err("Overlapping references in the moved declaration".into());
        }
        previous = end;
        relative.push((
            TextRange::new(start - span.start(), end - span.start()),
            replacement,
        ));
    }
    Ok(apply_edits(
        &text[usize::from(span.start())..usize::from(span.end())],
        &relative,
    ))
}

fn rewrite_use(
    node: &PhpSyntaxNode,
    old: &str,
    new: &str,
    function: bool,
) -> Result<String, String> {
    let decl = UseDecl::cast(node.clone()).ok_or("Cannot read the import")?;
    let mut lines = Vec::new();
    let mut add =
        |clause: rustphp_syntax::php::ast::UseClause, prefix: &str| -> Result<(), String> {
            let name = clause
                .name()
                .ok_or("Malformed import")?
                .syntax()
                .text()
                .to_string();
            let full = format!("{prefix}{}", name.trim().trim_start_matches('\\'));
            let use_kind = clause.own_kind().unwrap_or(decl.kind());
            let same = if function {
                use_kind == UseKind::Function && full.eq_ignore_ascii_case(old)
            } else {
                use_kind == UseKind::Const && same_constant(&full, old)
            };
            let alias = clause
                .alias()
                .map(|a| a.syntax().text().to_string())
                .unwrap_or_else(|| full.rsplit('\\').next().unwrap().into());
            let target = if same { new } else { &full };
            let keyword = match use_kind {
                UseKind::Class => "",
                UseKind::Function => "function ",
                UseKind::Const => "const ",
            };
            lines.push(format!("use {keyword}{target} as {};", alias.trim()));
            Ok(())
        };
    for clause in decl.clauses() {
        add(clause, "")?;
    }
    for group in decl.groups() {
        let prefix = group
            .prefix()
            .ok_or("Malformed group import")?
            .syntax()
            .text()
            .to_string();
        let prefix = format!("{}\\", prefix.trim().trim_matches('\\'));
        for clause in group.clauses() {
            add(clause, &prefix)?;
        }
    }
    if node
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| matches!(tkind(&t), T::Comment | T::DocComment))
    {
        return Err("An annotated group import needs manual splitting before moving".into());
    }
    if lines.is_empty() {
        return Err("Cannot rewrite the import".into());
    }
    Ok(lines.join("\n"))
}

fn strict_types(text: &str) -> Result<bool, String> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    // Other declare directives have lexical/runtime effects not transferable by
    // moving only a declaration. The planner conservatively refuses them.
    for tail in compact.split("declare(").skip(1) {
        let directive = tail.split(')').next().unwrap_or("");
        if !matches!(directive, "strict_types=0" | "strict_types=1") {
            return Err("Unsupported declare directive in a move file".into());
        }
    }
    Ok(compact.contains("declare(strict_types=1)"))
}

fn destination(root: &PhpSyntaxNode, text: &str, namespace: &str) -> Result<usize, String> {
    if text.contains("?>") || !text.trim_start().starts_with("<?php") {
        return Err("The destination must contain only PHP code".into());
    }
    let namespaces = root
        .children()
        .filter(|n| kind(n) == Some(N::NamespaceDecl))
        .collect::<Vec<_>>();
    if namespaces.is_empty() {
        return if namespace.is_empty() {
            Ok(text.len())
        } else {
            Err("The destination namespace differs".into())
        };
    }
    // Multiple namespaces are supported only when the selected one is braced;
    // appending to a semicolon namespace must select the final scope.
    for (index, ns) in namespaces.iter().enumerate() {
        let name = ns
            .children()
            .find(|n| kind(n) == Some(N::Name))
            .map(|n| n.text().to_string())
            .unwrap_or_default();
        if !name.trim().eq_ignore_ascii_case(namespace) {
            continue;
        }
        if let Some(block) = ns.children().find(|n| kind(n) == Some(N::Block)) {
            let close = sig_tokens(&block)
                .last()
                .filter(|t| tkind(t) == T::RBrace)
                .ok_or("Malformed destination namespace")?;
            return Ok(usize::from(close.text_range().start()));
        }
        if index + 1 == namespaces.len() {
            return Ok(text.len());
        }
    }
    Err("The destination has no compatible namespace scope".into())
}

fn rebind_docs(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    span: TextRange,
    old: &str,
    new: &str,
    function: bool,
    edits: &mut Vec<(TextRange, String)>,
) -> Result<(), String> {
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| tkind(t) == T::DocComment && span.contains_range(t.text_range()))
    {
        let doc = token.text();
        let base = usize::from(token.text_range().start());
        let ctx = NameContext::at(root, token.text_range().start());
        let templates = rustphp_semantic::php::phpdoc::template_names(doc);
        let bytes = doc.as_bytes();
        let mut at = 0;
        while let Some(found) = doc[at..].find('@') {
            let tag_start = at + found + 1;
            let tag_end = doc[tag_start..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .map_or(doc.len(), |n| tag_start + n);
            let tag = &doc[tag_start..tag_end];
            at = tag_end;
            if doc[tag_end..].starts_with('\\')
                || ctx.classes.contains_key(&tag.to_ascii_lowercase())
            {
                return Err("Namespace-sensitive PHPDoc annotation classes need explicit qualification before moving".into());
            }
            if matches!(
                tag,
                "method"
                    | "property"
                    | "property-read"
                    | "property-write"
                    | "phpstan-type"
                    | "psalm-type"
                    | "phpstan-import-type"
                    | "psalm-import-type"
                    | "template"
                    | "template-covariant"
                    | "template-contravariant"
            ) {
                return Err(format!(
                    "Expand or move the @{tag} annotation separately before moving this declaration"
                ));
            }
            if !matches!(
                tag,
                "param"
                    | "return"
                    | "throws"
                    | "var"
                    | "extends"
                    | "implements"
                    | "mixin"
                    | "use"
                    | "see"
                    | "phpstan-param"
                    | "phpstan-return"
                    | "psalm-param"
                    | "psalm-return"
                    | "param-out"
                    | "phpstan-param-out"
                    | "psalm-param-out"
                    | "phpstan-assert"
                    | "phpstan-assert-if-true"
                    | "phpstan-assert-if-false"
                    | "psalm-assert"
                    | "psalm-assert-if-true"
                    | "psalm-assert-if-false"
            ) {
                continue;
            }
            let mut start = tag_end;
            while start < bytes.len() && bytes[start].is_ascii_whitespace() {
                start += 1;
            }
            let mut end = start;
            let mut depth = 0i32;
            let mut quote = None;
            while end < bytes.len() {
                let c = bytes[end];
                if let Some(q) = quote {
                    if c == b'\\' {
                        end = (end + 2).min(bytes.len());
                        continue;
                    }
                    if c == q {
                        quote = None;
                    }
                } else {
                    match c {
                        b'\'' | b'"' => quote = Some(c),
                        b'<' | b'(' | b'[' | b'{' => depth += 1,
                        b'>' | b')' | b']' | b'}' => {
                            if depth == 0 {
                                break;
                            }
                            depth -= 1;
                        }
                        b'@' => break,
                        _ if c.is_ascii_whitespace() && depth == 0 => break,
                        _ => {}
                    }
                }
                end += 1;
            }
            if tag == "see" && (doc[start..end].contains("://") || doc[start..end].contains('.')) {
                continue;
            }
            if doc[end..]
                .trim_start()
                .starts_with(|c| matches!(c, ':' | '|' | '&'))
            {
                return Err(
                    "Normalize spaced PHPDoc type operators before moving this declaration".into(),
                );
            }
            let mut i = start;
            while i < end {
                if matches!(bytes[i], b'\'' | b'"') {
                    let q = bytes[i];
                    i += 1;
                    while i < end && bytes[i] != q {
                        if bytes[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                    i = (i + 1).min(end);
                    continue;
                }
                if bytes[i].is_ascii_alphabetic()
                    || bytes[i] >= 128
                    || matches!(bytes[i], b'_' | b'\\')
                {
                    let word_start = i;
                    while i < end
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] >= 128
                            || matches!(bytes[i], b'_' | b'\\' | b'-'))
                    {
                        i += 1;
                    }
                    let word = &doc[word_start..i];
                    let previous = word_start.checked_sub(1).map(|n| bytes[n]);
                    let tail = doc[i..end].trim_start();
                    if previous == Some(b'$')
                        || (word_start >= 2 && &bytes[word_start - 2..word_start] == b"::")
                        || (tail.starts_with(':') && !tail.starts_with("::"))
                        || tail
                            .strip_prefix('?')
                            .is_some_and(|t| t.trim_start().starts_with(':'))
                        || word.contains('-')
                        || matches!(word, "min" | "max")
                        || templates.iter().any(|t| t == word)
                        || builtin_type(word)
                        || matches!(
                            word,
                            "list"
                                | "non-empty-list"
                                | "non-empty-array"
                                | "array-key"
                                | "class-string"
                                | "interface-string"
                                | "trait-string"
                                | "enum-string"
                                | "numeric-string"
                                | "literal-string"
                                | "non-empty-string"
                                | "positive-int"
                                | "negative-int"
                                | "non-negative-int"
                                | "non-positive-int"
                                | "key-of"
                                | "value-of"
                                | "int-mask"
                                | "int-mask-of"
                                | "resource"
                                | "scalar"
                                | "number"
                                | "numeric"
                                | "of"
                                | "is"
                                | "not"
                        )
                    {
                        continue;
                    }
                    let mut fqn = ctx.resolve_class_name(word);
                    if let Some(Resolved::Function { fqn: resolved, .. }) =
                        resolve_at(ws.db, path, TextSize::from((base + word_start) as u32))
                    {
                        fqn = if function && resolved.eq_ignore_ascii_case(old) {
                            new.into()
                        } else {
                            resolved
                        };
                    }
                    edits.push((range(base + word_start, base + i), format!("\\{fqn}")));
                } else {
                    i += 1;
                }
            }
        }
    }
    Ok(())
}

fn inert_file(root: &PhpSyntaxNode) -> bool {
    root.children().all(|node| match kind(&node) {
        Some(N::NamespaceDecl) => node
            .children()
            .filter(|n| kind(n) == Some(N::Block))
            .all(|n| inert_file(&n)),
        Some(
            N::UseDecl
            | N::DeclareStmt
            | N::FunctionDecl
            | N::ConstDecl
            | N::ClassDecl
            | N::InterfaceDecl
            | N::TraitDecl
            | N::EnumDecl
            | N::EmptyStmt,
        ) => true,
        _ => false,
    })
}

fn register_composer(
    project: Option<&Path>,
    source: &Path,
    target: &Path,
    edits: &mut EditSet,
    baselines: &mut BTreeMap<PathBuf, Option<String>>,
    warnings: &mut Vec<String>,
    function: bool,
    inert: bool,
) -> Result<(), String> {
    let Some(project) = project else {
        warnings.push("No owning Composer project was found; register the destination in the project bootstrap".into());
        return Ok(());
    };
    let composer = project.join("composer.json");
    if std::fs::symlink_metadata(&composer).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("The Composer manifest is symlinked".into());
    }
    let original = std::fs::read_to_string(&composer)
        .map_err(|e| format!("Cannot snapshot composer.json: {e}"))?;
    baselines.insert(composer.clone(), Some(original.clone()));
    let mut value: serde_json::Value = serde_json::from_str(&original)
        .map_err(|e| format!("Cannot inspect composer.json: {e}"))?;
    let relative = |path: &Path| -> Result<String, String> {
        Ok(path
            .strip_prefix(project)
            .map_err(|_| "The destination is outside the Composer project")?
            .components()
            .map(|p| p.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"))
    };
    let old = relative(source)?;
    let new = relative(target)?;
    let mut owned = false;
    let mut changed = false;
    for group in ["autoload", "autoload-dev"] {
        let Some(files) = value
            .get_mut(group)
            .and_then(|v| v.get_mut("files"))
            .and_then(|v| v.as_array_mut())
        else {
            continue;
        };
        if !files.iter().any(|v| {
            v.as_str()
                .is_some_and(|v| v.strip_prefix("./").unwrap_or(v) == old)
        }) {
            continue;
        }
        owned = true;
        let source_index = files
            .iter()
            .position(|v| {
                v.as_str()
                    .is_some_and(|v| v.strip_prefix("./").unwrap_or(v) == old)
            })
            .ok_or("Composer ownership changed")?;
        if !function
            && files
                .iter()
                .position(|v| {
                    v.as_str()
                        .is_some_and(|v| v.strip_prefix("./").unwrap_or(v) == new)
                })
                .is_some_and(|index| index < source_index)
        {
            return Err("The constant destination is autoloaded before the source; review its initializer dependencies and load order manually".into());
        }
        if !inert {
            return Err("Automatic Composer registration requires declaration-only source and destination files; separate bootstrap side effects first".into());
        }
        if !files.iter().any(|v| {
            v.as_str()
                .is_some_and(|v| v.strip_prefix("./").unwrap_or(v) == new)
        }) {
            let index = files
                .iter()
                .position(|v| {
                    v.as_str()
                        .is_some_and(|v| v.strip_prefix("./").unwrap_or(v) == old)
                })
                .ok_or("Composer ownership changed")?;
            files.insert(index + 1, serde_json::Value::String(new.clone()));
            changed = true;
        }
    }
    if changed {
        let mut updated = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        updated.push('\n');
        edits.add(&composer, range(0, original.len()), updated);
        baselines.insert(composer, Some(original));
        warnings.push("Composer files registration updated; regenerate the Composer autoloader after applying".into());
    }
    if !owned {
        warnings.push("The source is not registered in Composer autoload.files; update manual bootstrap/include paths for the destination".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "movement_globals_tests.rs"]
mod tests;
