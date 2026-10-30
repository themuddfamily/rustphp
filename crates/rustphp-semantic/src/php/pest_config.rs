use super::*;
use crate::php::model::ClassKind;

#[derive(Default)]
pub(super) struct Binding {
    classes: Vec<String>,
    paths: Vec<String>,
    dynamic: bool,
}
/// Only literal DSL chains rooted in a resolved Pest function are accepted.
pub(super) fn chain(
    db: &PhpDb,
    project: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Option<Binding> {
    if let Some(call) = ast::FuncCall::cast(node.clone()) {
        let name = dsl(db, project, root, &call)?;
        if !matches!(name.as_str(), "uses" | "pest") {
            return None;
        }
        let mut result = Binding::default();
        if name == "uses" {
            classes(root, call.args(), &mut result);
        }
        return Some(result);
    }
    let call = ast::MethodCall::cast(node.clone())?;
    let mut result = chain(db, project, root, call.object()?.syntax())?;
    match call.name()?.text().to_ascii_lowercase().as_str() {
        "extend" | "use" | "uses" => classes(root, call.args(), &mut result),
        "in" => {
            for arg in call.args()?.args() {
                match literal(&arg.value()?.text()) {
                    Some(path) => result.paths.push(path),
                    None => result.dynamic = true,
                }
            }
        }
        "beforeeach" | "aftereach" | "group" => {}
        _ => return None,
    }
    Some(result)
}
fn classes(root: &PhpSyntaxNode, args: Option<ast::ArgList>, binding: &mut Binding) {
    let Some(args) = args else {
        binding.dynamic = true;
        return;
    };
    for arg in args.args() {
        let Some(value) = arg.value() else {
            binding.dynamic = true;
            continue;
        };
        let text = value.text();
        let Some(class) = text.trim().strip_suffix("::class") else {
            binding.dynamic = true;
            continue;
        };
        let names = NameContext::at(root, value.syntax().text_range().start());
        binding.classes.push(names.resolve_class_name(class.trim()));
    }
}
fn literal(text: &str) -> Option<String> {
    let text = text.trim();
    let quote = text.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || text.as_bytes().last().copied()? != quote {
        return None;
    }
    let value = &text[1..text.len() - 1];
    if value.contains(['\\', '$']) {
        return None;
    }
    Some(value.to_string())
}
pub(super) fn normalized(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if !result.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => result.push(other.as_os_str()),
        }
    }
    Some(result)
}
// PHP glob-like matching: * excludes separators, ** includes them. Bounded
// dynamic programming avoids exponential matching of authored patterns.
fn glob(pattern: &str, value: &str) -> bool {
    if pattern.len() > 2048 || value.len() > 4096 {
        return false;
    }
    let (p, v) = (pattern.as_bytes(), value.as_bytes());
    let mut row = vec![false; v.len() + 1];
    row[0] = true;
    let mut i = 0;
    while i < p.len() {
        let mut next = vec![false; v.len() + 1];
        if p[i] == b'*' {
            let recursive = p.get(i + 1) == Some(&b'*');
            next[0] = row[0];
            for j in 1..=v.len() {
                next[j] = row[j] || (next[j - 1] && (recursive || v[j - 1] != b'/'));
            }
            if recursive {
                i += 1;
            }
        } else {
            for j in 1..=v.len() {
                next[j] = row[j - 1] && (p[i] == v[j - 1] || (p[i] == b'?' && v[j - 1] != b'/'));
            }
        }
        row = next;
        i += 1;
    }
    row[v.len()]
}
pub(super) fn applies(base: &Path, pattern: &str, target: &Path) -> bool {
    let Some(pattern) = normalized(&base.join(pattern)) else {
        return false;
    };
    let p = pattern.to_string_lossy().replace('\\', "/");
    let t = target.to_string_lossy().replace('\\', "/");
    if p.contains(['*', '?']) {
        // Pest's in() accepts directories as well as individual files. A
        // matched directory selects its descendants, including globbed roots.
        glob(&p, &t)
            || target
                .ancestors()
                .skip(1)
                .any(|ancestor| glob(&p, &ancestor.to_string_lossy().replace('\\', "/")))
    } else {
        target == pattern || target.starts_with(pattern)
    }
}
pub(super) fn context(db: &PhpDb, project: &Path, path: &Path) -> Option<PhpType> {
    let mut files = vec![project.join("tests/Pest.php")];
    let mut parent = path.parent();
    while let Some(directory) = parent {
        if !directory.starts_with(project) {
            break;
        }
        files.push(directory.join("Pest.php"));
        parent = directory.parent();
    }
    files.reverse();
    files.dedup();
    files.retain(|p| p != path);
    files.push(path.to_path_buf());
    let mut selected = Vec::new();
    let mut alternatives = Vec::new();
    for file in files.into_iter().take(128) {
        let Some(parsed) = db.parse(&file) else {
            continue;
        };
        let root = parsed.syntax_node();
        for node in root.descendants().take(50_000) {
            // Configuration must be an unconditional top-level expression;
            // nested functions, tests and conditionals do not configure files.
            if node
                .parent()
                .is_none_or(|p| p.kind().node() != Some(rustphp_syntax::php::PhpNodeKind::ExprStmt))
            {
                continue;
            }
            let Some(statement) = node.parent() else {
                continue;
            };
            if statement.parent().is_none_or(|p| {
                !matches!(
                    p.kind().node(),
                    Some(
                        rustphp_syntax::php::PhpNodeKind::SourceFile
                            | rustphp_syntax::php::PhpNodeKind::NamespaceDecl
                    )
                )
            }) {
                continue;
            }
            let Some(binding) = chain(db, project, &root, &node) else {
                continue;
            };
            if binding.dynamic {
                return None;
            }
            let Some(base) = file.parent() else {
                continue;
            };
            if binding.paths.is_empty() {
                if file != path {
                    continue;
                }
            } else if !binding.paths.iter().any(|p| applies(base, p, path)) {
                // A global hook in this configuration is later bound to each
                // selected test, rather than the configuration file itself.
                // Keep differing scopes as alternatives, including unmatched
                // tests' ordinary context below.
                if file == path && path.file_name().is_some_and(|n| n == "Pest.php") {
                    alternatives.push(selected_type(db, binding.classes)?);
                }
                continue;
            }
            selected.extend(binding.classes);
        }
    }
    let ordinary = selected_type(db, selected)?;
    if alternatives.is_empty() {
        Some(ordinary)
    } else {
        alternatives.push(ordinary);
        Some(PhpType::union(alternatives))
    }
}
pub(super) fn chain_context(
    db: &PhpDb,
    project: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Option<PhpType> {
    let binding = chain(db, project, root, node)?;
    if binding.dynamic {
        return None;
    }
    selected_type(db, binding.classes)
}
fn selected_type(db: &PhpDb, selected: Vec<String>) -> Option<PhpType> {
    let mut base = None;
    let mut traits = Vec::new();
    for name in selected {
        let class = db.class(&name)?;
        if class.kind == ClassKind::Trait {
            if !traits.contains(&name) {
                traits.push(name);
            }
        } else if db.is_subclass(&name, "PHPUnit\\Framework\\TestCase")
            || name.eq_ignore_ascii_case("PHPUnit\\Framework\\TestCase")
        {
            if base
                .as_ref()
                .is_some_and(|old: &String| !old.eq_ignore_ascii_case(&name))
            {
                return None;
            }
            base = Some(name);
        } else {
            return None;
        }
    }
    let mut types = vec![PhpType::named(
        base.as_deref().unwrap_or("PHPUnit\\Framework\\TestCase"),
    )];
    types.extend(traits.into_iter().map(PhpType::named));
    Some(if types.len() == 1 {
        types.remove(0)
    } else {
        PhpType::Intersection(types)
    })
}

/// Composer JSON is a static source input, including unsaved configuration.
/// Expansion of environment variables, home aliases or malformed settings is
/// deliberately not guessed. The caller additionally proves source admission.
pub(super) fn vendor_directory(db: &PhpDb, project: &Path) -> Option<PathBuf> {
    let Some(text) = db.text(&project.join("composer.json")) else {
        return normalized(&project.join("vendor"));
    };
    if text.len() > 1024 * 1024 {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    if !json.is_object() {
        return None;
    }
    let vendor = match json.get("config") {
        None => "vendor",
        Some(config) => {
            if !config.is_object() {
                return None;
            }
            match config.get("vendor-dir") {
                None => "vendor",
                Some(value) => value.as_str()?,
            }
        }
    };
    if vendor.is_empty() || vendor.contains(['$', '~', '%', '\0']) {
        return None;
    }
    normalized(&project.join(vendor))
}
