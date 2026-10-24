//! The model behind New › PHP Class / Interface / Trait / Enum: name and
//! namespace validation, the PSR-4 directory of a namespace, namespace
//! suggestions from the project's roots and the template variables.

use crate::project::ProjectModel;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClassKind {
    #[default]
    Class,
    Interface,
    Trait,
    Enum,
}

impl ClassKind {
    pub const ALL: [ClassKind; 4] = [
        ClassKind::Class,
        ClassKind::Interface,
        ClassKind::Trait,
        ClassKind::Enum,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ClassKind::Class => "Class",
            ClassKind::Interface => "Interface",
            ClassKind::Trait => "Trait",
            ClassKind::Enum => "Enum",
        }
    }
    /// The bundled file template that creates this kind.
    pub fn template(self) -> &'static str {
        match self {
            ClassKind::Class => "PHP Class",
            ClassKind::Interface => "PHP Interface",
            ClassKind::Trait => "PHP Trait",
            ClassKind::Enum => "PHP Enum",
        }
    }
    /// The kind a template name creates (`PHP Interface` → Interface).
    pub fn from_template(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.template() == name)
    }
}

const RESERVED: &[&str] = &[
    "abstract",
    "and",
    "array",
    "as",
    "bool",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "enum",
    "eval",
    "exit",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "instanceof",
    "insteadof",
    "int",
    "interface",
    "isset",
    "iterable",
    "list",
    "match",
    "mixed",
    "namespace",
    "never",
    "new",
    "null",
    "object",
    "or",
    "parent",
    "print",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "return",
    "self",
    "static",
    "string",
    "switch",
    "throw",
    "trait",
    "true",
    "try",
    "unset",
    "use",
    "var",
    "void",
    "while",
    "xor",
    "yield",
];

/// A PHP label (`[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*`).
pub fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic() || !c.is_ascii())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii())
}

/// Why `name` cannot name a class (None when it can).
pub fn class_name_problem(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Enter a name".into());
    }
    if !is_identifier(name) {
        return Some(format!("{name} is not a valid PHP class name"));
    }
    if RESERVED.contains(&name.to_ascii_lowercase().as_str()) {
        return Some(format!("{name} is a reserved word"));
    }
    None
}

/// Why `namespace` is not a valid namespace (`App\Http`; empty is the global one).
pub fn namespace_problem(namespace: &str) -> Option<String> {
    let namespace = namespace.trim().trim_matches('\\');
    if namespace.is_empty() {
        return None;
    }
    namespace
        .split('\\')
        .find(|part| !is_identifier(part))
        .map(|part| format!("\"{part}\" is not a valid namespace part"))
}

/// Normalised namespace: no surrounding `\` or spaces.
pub fn normalize_namespace(namespace: &str) -> String {
    namespace.trim().trim_matches('\\').to_string()
}

/// The directory PSR-4 expects for classes of `namespace`: the
/// Sources/Test Sources root with the longest matching prefix plus the
/// remaining namespace parts. `None` when no root's prefix matches.
pub fn directory_for_namespace(model: &ProjectModel, namespace: &str) -> Option<PathBuf> {
    let namespace = normalize_namespace(namespace);
    let parts: Vec<&str> = namespace.split('\\').filter(|p| !p.is_empty()).collect();
    model
        .source_roots
        .iter()
        .chain(&model.test_roots)
        .filter_map(|root| {
            let prefix = model.package_prefix(root).unwrap_or("");
            let prefix_parts: Vec<&str> = prefix.split('\\').filter(|p| !p.is_empty()).collect();
            (parts.len() >= prefix_parts.len() && parts[..prefix_parts.len()] == prefix_parts[..])
                .then(|| {
                    let mut dir = root.clone();
                    for part in &parts[prefix_parts.len()..] {
                        dir.push(part);
                    }
                    (prefix_parts.len(), dir)
                })
        })
        // The most specific prefix; among equals, Sources before Test Sources.
        .max_by(|a, b| a.0.cmp(&b.0).then(std::cmp::Ordering::Greater))
        .map(|(_, dir)| dir)
}

/// Namespaces of the project's PSR-4 roots and their sub-directories, for
/// completion in the namespace field (bounded walk, hidden and vendor
/// directories skipped).
pub fn namespace_suggestions(model: &ProjectModel) -> Vec<String> {
    let mut out = BTreeSet::new();
    let mut budget = 4000usize;
    fn walk(
        dir: &Path,
        namespace: String,
        depth: usize,
        budget: &mut usize,
        out: &mut BTreeSet<String>,
        model: &ProjectModel,
    ) {
        if *budget == 0 || depth > 8 || !model.is_project_code(dir) {
            return;
        }
        *budget -= 1;
        if !namespace.is_empty() {
            out.insert(namespace.clone());
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (is_identifier(&name) && name != "vendor").then(|| (name, e.path()))
            })
            .collect();
        children.sort();
        for (name, path) in children {
            let child = if namespace.is_empty() {
                name
            } else {
                format!("{namespace}\\{name}")
            };
            walk(&path, child, depth + 1, budget, out, model);
        }
    }
    for root in model.source_roots.iter().chain(&model.test_roots) {
        let prefix = model.package_prefix(root).unwrap_or("").to_string();
        walk(root, prefix, 0, &mut budget, &mut out, model);
    }
    out.into_iter().collect()
}

/// A class-like declared in the project, for parent/interface completion.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeclaredType {
    /// Fully qualified name without the leading `\`.
    pub name: String,
    pub kind: ClassKind,
}

/// The namespace and class-like declarations of PHP source text, from line
/// starts (`final class A`, `interface B`, `namespace App;`). Anything
/// clever (several namespaces per file, conditional declarations) is a
/// best effort.
pub fn declared_types(text: &str) -> Vec<DeclaredType> {
    let mut namespace = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let mut words = line
            .split(|c: char| c.is_whitespace() || c == '{' || c == ';' || c == ':')
            .filter(|w| !w.is_empty());
        let Some(mut first) = words.next() else {
            continue;
        };
        if first == "namespace" {
            if let Some(name) = words.next().filter(|n| n.split('\\').all(is_identifier)) {
                namespace = normalize_namespace(name);
            }
            continue;
        }
        while matches!(first, "final" | "abstract" | "readonly") {
            match words.next() {
                Some(next) => first = next,
                None => break,
            }
        }
        let kind = match first {
            "class" => ClassKind::Class,
            "interface" => ClassKind::Interface,
            "trait" => ClassKind::Trait,
            "enum" => ClassKind::Enum,
            _ => continue,
        };
        if let Some(name) = words.next().filter(|n| is_identifier(n)) {
            out.push(DeclaredType {
                name: if namespace.is_empty() {
                    name.to_string()
                } else {
                    format!("{namespace}\\{name}")
                },
                kind,
            });
        }
    }
    out
}

/// Classes and interfaces declared under the project's Sources/Test Sources
/// roots and its library roots (`vendor`), bounded to `max_files` PHP files.
pub fn type_suggestions(model: &ProjectModel, max_files: usize) -> Vec<DeclaredType> {
    let mut out = BTreeSet::new();
    let mut files = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = model
        .source_roots
        .iter()
        .chain(&model.test_roots)
        .chain(&model.library_roots)
        .map(|r| (r.clone(), 0))
        .collect();
    while let Some((dir, depth)) = stack.pop() {
        if files >= max_files || depth > 12 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !model.excluded.iter().any(|e| path.starts_with(e)) {
                    stack.push((path, depth + 1));
                }
            } else if name.ends_with(".php") && files < max_files {
                files += 1;
                if entry.metadata().is_ok_and(|m| m.len() <= 512 * 1024) {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        out.extend(declared_types(&text));
                    }
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Completion for the parent / interfaces fields: types of `kinds` whose
/// short or qualified name starts with the last comma-separated item of
/// `typed` (case-insensitive).
pub fn complete_type<'a>(
    types: &'a [DeclaredType],
    typed: &str,
    kinds: &[ClassKind],
    limit: usize,
) -> Vec<&'a DeclaredType> {
    let last = typed
        .rsplit(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches('\\')
        .to_ascii_lowercase();
    if last.is_empty() {
        return Vec::new();
    }
    types
        .iter()
        .filter(|t| kinds.contains(&t.kind))
        .filter(|t| {
            let full = t.name.to_ascii_lowercase();
            let short = full.rsplit('\\').next().unwrap_or(&full).to_string();
            (full.starts_with(&last) || short.starts_with(&last)) && full != last
        })
        .take(limit)
        .collect()
}

/// `typed` with its last comma-separated item replaced by `\name`.
pub fn accept_type(typed: &str, name: &str) -> String {
    match typed.rfind(',') {
        Some(at) => format!("{}, \\{name}", typed[..at].trim_end()),
        None => format!("\\{name}"),
    }
}

/// Everything the New PHP Class dialog collected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewClassRequest {
    pub kind: ClassKind,
    pub name: String,
    pub namespace: String,
    /// `extends` (classes and interfaces).
    pub parent: String,
    /// `implements` (classes and enums), comma separated in the dialog.
    pub interfaces: Vec<String>,
    /// `string` / `int` for a backed enum, empty for a pure one.
    pub backed_type: String,
    pub is_abstract: bool,
    pub is_final: bool,
}

impl NewClassRequest {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(problem) = class_name_problem(&self.name) {
            return Err(problem);
        }
        if let Some(problem) = namespace_problem(&self.namespace) {
            return Err(problem);
        }
        if self.is_abstract && self.is_final {
            return Err("A class cannot be both abstract and final".into());
        }
        for name in std::iter::once(&self.parent)
            .chain(&self.interfaces)
            .map(|n| n.trim().trim_start_matches('\\'))
            .filter(|n| !n.is_empty())
        {
            if name.split('\\').any(|part| !is_identifier(part)) {
                return Err(format!("{name} is not a valid class name"));
            }
        }
        if !matches!(self.backed_type.as_str(), "" | "string" | "int") {
            return Err("An enum is backed by string or int".into());
        }
        Ok(())
    }

    /// The file name (`OrderService.php`).
    pub fn file_name(&self) -> String {
        format!("{}.php", self.name.trim())
    }

    /// Variables for the class templates.
    pub fn template_vars(&self) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        let mut set = |k: &str, v: String| {
            vars.insert(k.to_string(), v);
        };
        set("NAME", self.name.trim().to_string());
        set("CLASS_NAME", self.name.trim().to_string());
        set("NAMESPACE", normalize_namespace(&self.namespace));
        let kind = self.kind;
        let parent = self.parent.trim().to_string();
        set(
            "PARENT",
            if matches!(kind, ClassKind::Class | ClassKind::Interface) {
                parent
            } else {
                String::new()
            },
        );
        let interfaces: Vec<&str> = self
            .interfaces
            .iter()
            .map(|i| i.trim())
            .filter(|i| !i.is_empty())
            .collect();
        set(
            "INTERFACES",
            if matches!(kind, ClassKind::Class | ClassKind::Enum) {
                interfaces.join(", ")
            } else {
                String::new()
            },
        );
        set(
            "BACKED_TYPE",
            if kind == ClassKind::Enum {
                self.backed_type.clone()
            } else {
                String::new()
            },
        );
        let flag = |on: bool| {
            if on && kind == ClassKind::Class {
                "true"
            } else {
                ""
            }
        };
        set("ABSTRACT", flag(self.is_abstract).into());
        set("FINAL", flag(self.is_final).into());
        vars
    }
}

/// `Countable, \JsonSerializable` → two names.
pub fn split_names(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::RootKind;

    fn model(root: &Path) -> ProjectModel {
        let mut model = ProjectModel::default();
        model.mark(&root.join("src"), Some(RootKind::Sources));
        model.set_package_prefix(&root.join("src"), "App");
        model.mark(&root.join("tests"), Some(RootKind::Tests));
        model.set_package_prefix(&root.join("tests"), "App\\Tests");
        model.mark(&root.join("lib"), Some(RootKind::Sources));
        model
    }

    #[test]
    fn names_and_namespaces_are_validated() {
        assert_eq!(class_name_problem("OrderService"), None);
        assert!(class_name_problem("").is_some());
        assert!(class_name_problem("9Lives").is_some());
        assert!(class_name_problem("Class").unwrap().contains("reserved"));
        assert_eq!(namespace_problem("\\App\\Http\\"), None);
        assert!(namespace_problem("App\\1x").is_some());
        assert_eq!(normalize_namespace(" \\App\\Http\\ "), "App\\Http");
    }

    #[test]
    fn psr4_directory_of_a_namespace() {
        let root = Path::new("/p");
        let m = model(root);
        assert_eq!(
            directory_for_namespace(&m, "App\\Http\\Controllers"),
            Some(root.join("src/Http/Controllers"))
        );
        assert_eq!(
            directory_for_namespace(&m, "App\\Tests\\Unit"),
            Some(root.join("tests/Unit"))
        );
        assert_eq!(directory_for_namespace(&m, "App"), Some(root.join("src")));
        // `lib` has no prefix: it holds the global namespace.
        assert_eq!(
            directory_for_namespace(&m, "Acme\\X"),
            Some(root.join("lib/Acme/X"))
        );
        assert_eq!(
            directory_for_namespace(&ProjectModel::default(), "App"),
            None
        );
    }

    #[test]
    fn suggestions_walk_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for d in [
            "src/Http/Controllers",
            "src/Models",
            "src/.hidden",
            "tests/Unit",
            "lib",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let m = model(root);
        assert_eq!(
            namespace_suggestions(&m),
            [
                "App",
                "App\\Http",
                "App\\Http\\Controllers",
                "App\\Models",
                "App\\Tests",
                "App\\Tests\\Unit"
            ]
        );
    }

    #[test]
    fn declared_types_complete_parent_and_interfaces() {
        let text = "<?php\nnamespace App\\Http;\n\nfinal readonly class Controller extends Base\n{\n}\ninterface Handler {}\nenum Suit: string {}\n$x = new class {};\n";
        let types = declared_types(text);
        assert_eq!(
            types,
            [
                DeclaredType {
                    name: "App\\Http\\Controller".into(),
                    kind: ClassKind::Class
                },
                DeclaredType {
                    name: "App\\Http\\Handler".into(),
                    kind: ClassKind::Interface
                },
                DeclaredType {
                    name: "App\\Http\\Suit".into(),
                    kind: ClassKind::Enum
                },
            ]
        );
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/Http")).unwrap();
        std::fs::create_dir_all(root.join("vendor/psr/log/src")).unwrap();
        std::fs::write(root.join("src/Http/Controller.php"), text).unwrap();
        std::fs::write(
            root.join("vendor/psr/log/src/LoggerInterface.php"),
            "<?php\n\nnamespace Psr\\Log;\n\ninterface LoggerInterface\n{\n}\n",
        )
        .unwrap();
        let mut m = model(root);
        m.library_roots.push(root.join("vendor"));
        let all = type_suggestions(&m, 100);
        assert_eq!(all.len(), 4);
        let parents: Vec<_> = complete_type(&all, "contr", &[ClassKind::Class], 10)
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(parents, ["App\\Http\\Controller"]);
        let interfaces: Vec<_> = complete_type(&all, "Countable, Log", &[ClassKind::Interface], 10)
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(interfaces, ["Psr\\Log\\LoggerInterface"]);
        assert_eq!(
            accept_type("Countable, Log", "Psr\\Log\\LoggerInterface"),
            "Countable, \\Psr\\Log\\LoggerInterface"
        );
        assert_eq!(accept_type("Contr", "App\\Base"), "\\App\\Base");
        assert!(complete_type(&all, "", &[ClassKind::Class], 10).is_empty());
    }

    #[test]
    fn request_variables_follow_the_kind() {
        let mut request = NewClassRequest {
            kind: ClassKind::Class,
            name: "Cart".into(),
            namespace: "\\App\\Shop".into(),
            parent: "Model".into(),
            interfaces: split_names("Countable, \\JsonSerializable"),
            is_final: true,
            ..Default::default()
        };
        assert_eq!(request.validate(), Ok(()));
        let vars = request.template_vars();
        assert_eq!(vars["NAMESPACE"], "App\\Shop");
        assert_eq!(vars["INTERFACES"], "Countable, \\JsonSerializable");
        assert_eq!(vars["FINAL"], "true");
        assert_eq!(request.file_name(), "Cart.php");
        request.kind = ClassKind::Trait;
        let vars = request.template_vars();
        assert_eq!(
            (
                vars["PARENT"].as_str(),
                vars["INTERFACES"].as_str(),
                vars["FINAL"].as_str()
            ),
            ("", "", "")
        );
        request.kind = ClassKind::Enum;
        request.backed_type = "float".into();
        assert!(request.validate().is_err());
        request.is_abstract = true;
        request.backed_type = "int".into();
        assert!(request.validate().is_err(), "abstract and final");
        assert_eq!(ClassKind::from_template("PHP Enum"), Some(ClassKind::Enum));
    }
}
