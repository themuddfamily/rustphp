//! Import block rendering, removal and grouping.
//! The caller supplies removable binding ranges after its suppression policy.

use rustpy_core::TextRange;
use rustpy_semantic::{FileInfo, edit_helpers::{Edit, ts}};
use rustpy_syntax::ast::{self, AstNode};

/// Standard library top-level module names (from typeshed) for import grouping.
fn is_stdlib(module: &str) -> bool {
    let top = module.split('.').next().unwrap_or(module);
    rustpy_semantic::typeshed::module_available(top, (3, 12)) && rustpy_semantic::typeshed::stub_for_module(top).is_some()
}

/// Edits that remove unused imports and sort the leading import block
/// (future, stdlib, third-party, project), each group alphabetically.
pub fn optimize_imports(file: &FileInfo, removable_ranges: &[TextRange]) -> Vec<Edit> {
    let root = file.parse.syntax_node();
    let Some(module) = ast::Module::cast(root) else { return Vec::new() };
    let text: &str = &file.text;
    // Leading contiguous import statements (skipping the docstring).
    let mut block: Vec<ast::Stmt> = Vec::new();
    for (i, stmt) in module.statements().enumerate() {
        match &stmt {
            ast::Stmt::Import(_) | ast::Stmt::ImportFrom(_) => block.push(stmt),
            ast::Stmt::Expr(e) if i == 0 && matches!(e.expr(), Some(ast::Expr::String(_))) => {}
            _ => break,
        }
    }
    if block.is_empty() {
        return Vec::new();
    }
    // Unused names.
    let unused: std::collections::HashSet<TextRange> = removable_ranges.iter().copied().collect();
    let mut future = Vec::new();
    let mut stdlib = Vec::new();
    let mut third = Vec::new();
    let mut local = Vec::new();
    let project_roots: Vec<String> = file.module_name.iter().map(|m| m.split('.').next().unwrap_or("").to_string()).collect();
    for stmt in &block {
        let rendered = match stmt {
            ast::Stmt::Import(i) => {
                let names: Vec<String> = i.aliases().filter(|a| !unused.contains(&a.alias().or_else(|| a.name_token()).map(|t| t.text_range()).unwrap_or_default())).map(|a| a.syntax().text().to_string().split_whitespace().collect::<Vec<_>>().join(" ")).collect();
                if names.is_empty() {
                    continue;
                }
                let module = i.aliases().next().map(|a| a.name()).unwrap_or_default();
                (module, names.into_iter().map(|n| format!("import {n}")).collect::<Vec<_>>())
            }
            ast::Stmt::ImportFrom(f) => {
                let module = f.module_path();
                if f.is_star() {
                    (module.clone(), vec![format!("from {module} import *")])
                } else {
                    let mut names: Vec<String> = f.aliases().filter(|a| !unused.contains(&a.alias().or_else(|| a.name_token()).map(|t| t.text_range()).unwrap_or_default())).map(|a| a.syntax().text().to_string().split_whitespace().collect::<Vec<_>>().join(" ")).collect();
                    if names.is_empty() {
                        continue;
                    }
                    names.sort();
                    names.dedup();
                    let line = format!("from {module} import {}", names.join(", "));
                    let rendered = if line.len() > 100 { format!("from {module} import (\n    {},\n)", names.join(",\n    ")) } else { line };
                    (module, vec![rendered])
                }
            }
            _ => continue,
        };
        let (module, lines) = rendered;
        let top = module.trim_start_matches('.').split('.').next().unwrap_or("").to_string();
        let group = if module == "__future__" {
            &mut future
        } else if module.starts_with('.') || project_roots.iter().any(|r| r == &top) || rustpy_semantic::typeshed::stub_for_module(&top).is_none() && file.path.parent().map(|d| d.join(format!("{top}.py")).exists() || d.join(&top).is_dir()).unwrap_or(false) {
            &mut local
        } else if is_stdlib(&module) {
            &mut stdlib
        } else {
            &mut third
        };
        for l in lines {
            group.push((module.clone(), l));
        }
    }
    let sort = |g: &mut Vec<(String, String)>| {
        g.sort_by(|a, b| a.1.starts_with("import ").cmp(&b.1.starts_with("import ")).reverse().then(a.0.to_lowercase().cmp(&b.0.to_lowercase())).then(a.1.cmp(&b.1)));
        g.dedup_by(|a, b| a.1 == b.1);
    };
    for g in [&mut future, &mut stdlib, &mut third, &mut local] {
        sort(g);
    }
    let mut groups: Vec<String> = Vec::new();
    for g in [&future, &stdlib, &third, &local] {
        if !g.is_empty() {
            groups.push(g.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>().join("\n"));
        }
    }
    let new_block = groups.join("\n\n");
    let start: usize = block.first().unwrap().text_range().start().into();
    let end: usize = block.last().unwrap().text_range().end().into();
    // Keep the original trailing newline handling: replace statement range only.
    let old = &text[start..end];
    let old_trimmed = old.trim_end();
    let end = start + old_trimmed.len();
    if old_trimmed == new_block {
        return Vec::new();
    }
    vec![(TextRange::new(ts(start), ts(end)), new_block)]
}


#[cfg(test)]
mod tests {
    use super::*;
    use rustpy_semantic::{Analysis, imports::unused_import_candidates};
    use rustpy_semantic::edit_helpers::apply_edits;
    use std::path::Path;

    #[test]
    fn optimizer_groups_imports_and_preserves_export_aliases() {
        let src = "from __future__ import annotations\nimport requests as requests\nfrom typing import List as List\nimport os as os\nimport main as main\nx = 1\n";
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/main.py"), src);
        let file = db.file(id).unwrap();
        assert!(unused_import_candidates(&file).is_empty());
        let edits = optimize_imports(&file, &[]);
        assert_eq!(apply_edits(src, &edits), "from __future__ import annotations\n\nimport os as os\nfrom typing import List as List\n\nimport requests as requests\n\nimport main as main\nx = 1\n");
    }

    #[test]
    fn optimizer_removes_only_caller_selected_bindings() {
        let src = "import os  # noqa: F401\nimport json\nx = 1\n";
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let file = db.file(id).unwrap();
        let candidates = unused_import_candidates(&file);
        let json = candidates.iter().find(|b| b.name == "json").unwrap();
        let edits = optimize_imports(&file, &[json.range]);
        assert_eq!(apply_edits(src, &edits), "import os\nx = 1\n");
        assert_eq!(apply_edits(src, &optimize_imports(&file, &[])), "import json\nimport os\nx = 1\n");
    }

    #[test]
    fn optimizer_deduplicates_multiline_imports_and_keeps_stars() {
        let src = "\"\"\"doc\"\"\"\nfrom typing import (\n    List as List, Dict as Dict, List as List,\n)\nfrom os import *\nimport sys as sys\nimport sys as sys\nx = 1\n";
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let file = db.file(id).unwrap();
        assert_eq!(apply_edits(src, &optimize_imports(&file, &[])), "\"\"\"doc\"\"\"\nimport sys as sys\nfrom os import *\nfrom typing import Dict as Dict, List as List\nx = 1\n");
    }

    #[test]
    fn optimizer_ranges_preserve_unicode_docstrings_and_trailing_text() {
        let src = "\"\"\"μ\"\"\"\nimport π\nfrom decimal import Decimal as δ\nδ('1')\n";
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let file = db.file(id).unwrap();
        let removable: Vec<_> = unused_import_candidates(&file).iter().map(|b| b.range).collect();
        let edits = optimize_imports(&file, &removable);
        assert_eq!(apply_edits(src, &edits), "\"\"\"μ\"\"\"\nfrom decimal import Decimal as δ\nδ('1')\n");
    }
}
