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

/// An import and the comments attached to its aliases/statement.
struct RenderedImport {
    module: String,
    lines: Vec<String>,
    orphans: Vec<String>,
}

fn binding_range(alias: &ast::ImportAlias) -> TextRange {
    alias.alias().or_else(|| alias.name_token()).map(|t| t.text_range()).unwrap_or_default()
}

fn alias_text(alias: &ast::ImportAlias) -> String {
    let name = alias.name();
    match alias.alias() {
        Some(as_name) => format!("{name} as {}", as_name.text()),
        None => name,
    }
}

/// Include an inline comment even if the parser leaves it outside the statement.
fn statement_end(text: &str, stmt: &ast::Stmt) -> usize {
    let start = usize::from(stmt.text_range().start());
    let end = usize::from(stmt.text_range().end());
    let end = start + text[start..end].trim_end().len();
    let line_end = text[end..].find('\n').map(|n| end + n).unwrap_or(text.len());
    let suffix = text[end..line_end].trim();
    if suffix.is_empty() || suffix.starts_with('#') {
        text[..line_end].trim_end_matches('\r').len()
    } else {
        end
    }
}

/// Comment tokens are safe to recognize by `#` here: import statements contain
/// identifiers and punctuation, never string literals.
fn comments(text: &str, start: usize, end: usize) -> Vec<(usize, String)> {
    let mut offset = start;
    let mut out = Vec::new();
    for line in text[start..end].split_inclusive('\n') {
        if let Some(at) = line.find('#') {
            out.push((offset + at, line[at..].trim_end_matches(['\r', '\n']).to_string()));
        }
        offset += line.len();
    }
    out
}

fn line_directive(comment: &str) -> bool {
    comment.contains("noqa") || comment.contains("type: ignore") || comment.contains("pylint:") || comment.contains("pyright:") || comment.contains("noinspection")
}

fn render_import(text: &str, stmt: &ast::Stmt, end: usize, unused: &std::collections::HashSet<TextRange>) -> RenderedImport {
    let start = usize::from(stmt.text_range().start());
    let notes = comments(text, start, end);
    let (module, aliases, star) = match stmt {
        ast::Stmt::Import(i) => (i.aliases().next().map(|a| a.name()).unwrap_or_default(), i.aliases().collect::<Vec<_>>(), false),
        ast::Stmt::ImportFrom(f) => (f.module_path(), f.aliases().collect::<Vec<_>>(), f.is_star()),
        _ => unreachable!(),
    };
    if star {
        let suffix = notes.iter().map(|(_, c)| format!("  {c}")).collect::<String>();
        return RenderedImport { lines: vec![format!("from {module} import *{suffix}")], module, orphans: Vec::new() };
    }
    let kept: Vec<_> = aliases.iter().filter(|a| !unused.contains(&binding_range(a))).collect();
    if kept.is_empty() {
        return RenderedImport { module, lines: Vec::new(), orphans: notes.into_iter().map(|(_, c)| c).collect() };
    }
    if matches!(stmt, ast::Stmt::Import(_)) {
        // A line directive covers every binding in a plain multi-import; keep
        // it on each resulting statement when that import is split.
        let suffix = notes.iter().map(|(_, c)| format!("  {c}")).collect::<String>();
        return RenderedImport { module, lines: kept.iter().map(|a| format!("import {}{suffix}", alias_text(a))).collect(), orphans: Vec::new() };
    }
    if notes.is_empty() {
        let mut names: Vec<_> = kept.iter().map(|a| alias_text(a)).collect();
        names.sort();
        names.dedup();
        let line = format!("from {module} import {}", names.join(", "));
        let line = if line.len() > 100 { format!("from {module} import (\n    {},\n)", names.join(",\n    ")) } else { line };
        return RenderedImport { module, lines: vec![line], orphans: Vec::new() };
    }
    let raw = &text[start..end];
    if !raw.contains('\n') {
        let mut names: Vec<_> = kept.iter().map(|a| alias_text(a)).collect();
        names.sort();
        names.dedup();
        let suffix = notes.iter().map(|(_, c)| format!("  {c}")).collect::<String>();
        return RenderedImport { lines: vec![format!("from {module} import {}{suffix}", names.join(", "))], module, orphans: Vec::new() };
    }
    // Preserve multiline alias comments while sorting alias records. Inline
    // notes follow the last alias on that physical line; standalone notes
    // precede the next alias. Notes from deleted bindings become standalone.
    let mut records: Vec<(String, Vec<String>, Vec<String>)> = aliases.iter().map(|a| (alias_text(a), Vec::new(), Vec::new())).collect();
    let mut header = Vec::new();
    let mut closing_before = Vec::new();
    let mut closing_after = Vec::new();
    for (offset, note) in notes {
        let line_start = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let same_line = aliases.iter().enumerate().rev().find(|(_, a)| {
            let alias_end = usize::from(a.text_range().end());
            alias_end <= offset && alias_end > line_start
        });
        if let Some((i, _)) = same_line {
            if line_directive(&note) {
                for (j, alias) in aliases.iter().enumerate() {
                    let alias_end = usize::from(alias.text_range().end());
                    if alias_end <= offset && alias_end > line_start {
                        records[j].2.push(note.clone());
                    }
                }
            } else {
                records[i].2.push(note);
            }
        } else if text[line_start..offset].trim().starts_with(')') {
            closing_after.push(note);
        } else if text[line_start..offset].contains("import") {
            header.push(note);
        } else if let Some((i, _)) = aliases.iter().enumerate().find(|(_, a)| usize::from(a.text_range().start()) > offset) {
            records[i].1.push(note);
        } else {
            closing_before.push(note);
        }
    }
    let mut orphan = Vec::new();
    let mut orphan_directives = Vec::new();
    let mut names = Vec::new();
    for (alias, record) in aliases.iter().zip(records) {
        if unused.contains(&binding_range(alias)) {
            for note in record.1.into_iter().chain(record.2) {
                if line_directive(&note) { orphan_directives.push(note); } else { orphan.push(note); }
            }
        } else {
            names.push(record);
        }
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    names.dedup();
    let mut line = format!("from {module} import (");
    for c in header { line.push_str(&format!("  {c}")); }
    line.push('\n');
    for c in orphan { line.push_str(&format!("    {c}\n")); }
    for (name, before, after) in names {
        for c in before { line.push_str(&format!("    {c}\n")); }
        line.push_str(&format!("    {name},"));
        for c in after { line.push_str(&format!("  {c}")); }
        line.push('\n');
    }
    for c in closing_before { line.push_str(&format!("    {c}\n")); }
    line.push(')');
    for c in closing_after { line.push_str(&format!("  {c}")); }
    RenderedImport { module, lines: vec![line], orphans: orphan_directives }
}

fn import_line(text: &str) -> &str {
    text.lines().find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')).unwrap_or("")
}

fn scope_directive(comment: &str) -> bool {
    let compact = comment.replace(' ', "");
    ["isort:off", "isort:on", "fmt:off", "fmt:on", "pylint:disable=", "pylint:enable="].iter().any(|directive| compact.contains(directive))
}

fn apply_sort_directive(comment: &str, disabled: &mut [bool; 2]) {
    let compact = comment.replace(' ', "");
    if compact.contains("isort:off") { disabled[0] = true; }
    if compact.contains("isort:on") { disabled[0] = false; }
    if compact.contains("fmt:off") { disabled[1] = true; }
    if compact.contains("fmt:on") { disabled[1] = false; }
}

fn render_groups(groups: &mut [Vec<(String, String)>; 4], unsorted: &mut Vec<String>, sort_enabled: bool) -> String {
    if !sort_enabled {
        return std::mem::take(unsorted).join("\n");
    }
    let mut rendered = Vec::new();
    for group in groups {
        group.sort_by(|a, b| import_line(&a.1).starts_with("import ").cmp(&import_line(&b.1).starts_with("import ")).reverse().then(a.0.to_lowercase().cmp(&b.0.to_lowercase())).then(a.1.cmp(&b.1)));
        group.dedup_by(|a, b| a.1 == b.1);
        if !group.is_empty() {
            rendered.push(std::mem::take(group).into_iter().map(|(_, line)| line).collect::<Vec<_>>().join("\n"));
        }
    }
    rendered.join("\n\n")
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
    let mut groups: [Vec<(String, String)>; 4] = Default::default();
    let mut unsorted = Vec::new();
    let mut segments = Vec::new();
    let mut disabled = [false; 2];
    let first_start = block.first().unwrap().text_range().start();
    // Header directives stay outside the replacement; inspect real comment
    // tokens so a docstring mentioning `isort: off` does not disable sorting.
    for token in module.syntax().descendants_with_tokens().filter_map(|element| element.into_token()) {
        if token.text_range().end() > first_start { break; }
        if token.kind() == rustpy_syntax::SyntaxKind::COMMENT {
            apply_sort_directive(token.text(), &mut disabled);
        }
    }
    let mut sort_enabled = !disabled.iter().any(|off| *off);
    let project_roots: Vec<String> = file.module_name.iter().map(|m| m.split('.').next().unwrap_or("").to_string()).collect();
    let mut previous_end = usize::from(block.first().unwrap().text_range().start());
    let mut orphan_comments = Vec::new();
    for stmt in &block {
        let stmt_start = usize::from(stmt.text_range().start());
        let mut prefix: Vec<_> = comments(text, previous_end, stmt_start).into_iter().map(|(_, c)| c).collect();
        if prefix.iter().any(|comment| scope_directive(comment)) {
            let segment = render_groups(&mut groups, &mut unsorted, sort_enabled);
            if !segment.is_empty() { segments.push(segment); }
            for comment in &prefix {
                apply_sort_directive(comment, &mut disabled);
            }
            sort_enabled = !disabled.iter().any(|off| *off);
            segments.push(prefix.join("\n"));
            prefix.clear();
        }
        let end = statement_end(text, stmt);
        previous_end = end;
        let rendered = render_import(text, stmt, end, &unused);
        let RenderedImport { module, mut lines, orphans } = rendered;
        if lines.is_empty() {
            orphan_comments.extend(prefix);
            orphan_comments.extend(orphans);
            continue;
        }
        orphan_comments.extend(orphans);
        if !prefix.is_empty() {
            let prefix = prefix.join("\n");
            if prefix.contains("disable-next") || prefix.contains("noinspection") {
                for line in &mut lines { *line = format!("{prefix}\n{line}"); }
            } else {
                lines[0] = format!("{prefix}\n{}", lines[0]);
            }
        }
        let top = module.trim_start_matches('.').split('.').next().unwrap_or("").to_string();
        if !sort_enabled {
            unsorted.extend(lines);
            continue;
        }
        let group = if module == "__future__" {
            &mut groups[0]
        } else if module.starts_with('.') || project_roots.iter().any(|r| r == &top) || rustpy_semantic::typeshed::stub_for_module(&top).is_none() && file.path.parent().map(|d| d.join(format!("{top}.py")).exists() || d.join(&top).is_dir()).unwrap_or(false) {
            &mut groups[3]
        } else if is_stdlib(&module) {
            &mut groups[1]
        } else {
            &mut groups[2]
        };
        for l in lines {
            group.push((module.clone(), l));
        }
    }
    let segment = render_groups(&mut groups, &mut unsorted, sort_enabled);
    if !segment.is_empty() { segments.push(segment); }
    let mut new_block = segments.join("\n");
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if newline != "\n" { new_block = new_block.replace('\n', newline); }
    let start: usize = block.first().unwrap().text_range().start().into();
    let end = statement_end(text, block.last().unwrap());
    // Keep the original trailing newline handling: replace statement range only.
    let old = &text[start..end];
    let old_trimmed = old.trim_end();
    let end = start + old_trimmed.len();
    let mut edits = Vec::new();
    if old_trimmed != new_block {
        edits.push((TextRange::new(ts(start), ts(end)), new_block));
    }
    if !orphan_comments.is_empty() {
        // A comment whose binding was removed has no surviving attachment.
        // Keep it after the code: standalone next-statement/block directives
        // must not start suppressing a different import or the first body line.
        let separator = if text.ends_with('\n') { "\n" } else { "\n\n" };
        let footer = format!("{separator}{}\n", orphan_comments.join("\n")).replace('\n', newline);
        edits.push((TextRange::empty(ts(text.len())), footer));
    }
    edits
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
        assert_eq!(apply_edits(src, &edits), "import os  # noqa: F401\nx = 1\n");
        assert_eq!(apply_edits(src, &optimize_imports(&file, &[])), "import json\nimport os  # noqa: F401\nx = 1\n");
    }

    fn optimize(src: &str, removed: &[&str]) -> String {
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let file = db.file(id).unwrap();
        let ranges: Vec<_> = unused_import_candidates(&file).into_iter().filter(|b| removed.contains(&b.name.as_str())).map(|b| b.range).collect();
        apply_edits(src, &optimize_imports(&file, &ranges))
    }

    #[test]
    fn optimizer_preserves_split_binding_directives_and_annotated_stars() {
        let src = "import sys, os  # noqa: F401  μ\nfrom math import *  # type: ignore[import-not-found]\nprint(os)\n";
        let expected = "import os  # noqa: F401  μ\nimport sys  # noqa: F401  μ\nfrom math import *  # type: ignore[import-not-found]\nprint(os)\n";
        assert_eq!(optimize(src, &[]), expected);
        assert_eq!(optimize(expected, &[]), expected);
        assert_eq!(optimize(src, &["sys"]), expected.replace("import sys  # noqa: F401  μ\n", ""));
    }

    #[test]
    fn optimizer_preserves_multiline_alias_header_and_closing_comments() {
        let src = "from pkg import (  # noqa: F401\n    Zebra,  # zebra μ\n    # apple explanation\n    Apple,  # type: ignore[attr-defined]\n    Gone,  # removed explanation\n    # end explanation\n)  # statement explanation\nprint(Apple, Zebra)\n";
        let expected = "from pkg import (  # noqa: F401\n    # removed explanation\n    # apple explanation\n    Apple,  # type: ignore[attr-defined]\n    Zebra,  # zebra μ\n    # end explanation\n)  # statement explanation\nprint(Apple, Zebra)\n";
        assert_eq!(optimize(src, &["Gone"]), expected);
        assert_eq!(optimize(expected, &[]), expected);
    }

    #[test]
    fn optimizer_keeps_line_suppressions_on_each_multiline_binding() {
        let src = "from pkg import (\n    Zebra, Apple, Gone,  # noqa: F401\n)\nprint(Zebra, Apple)\n";
        let expected = "from pkg import (\n    Apple,  # noqa: F401\n    Zebra,  # noqa: F401\n)\nprint(Zebra, Apple)\n\n# noqa: F401\n";
        assert_eq!(optimize(src, &["Gone"]), expected);
        assert_eq!(optimize(expected, &[]), expected);
        let src = "import json\n# pylint: disable-next=unused-import\nimport sys, os\nx = 1\n";
        let expected = "import json\n# pylint: disable-next=unused-import\nimport os\n# pylint: disable-next=unused-import\nimport sys\nx = 1\n";
        assert_eq!(optimize(src, &[]), expected);
        assert_eq!(optimize(expected, &[]), expected);
    }

    #[test]
    fn optimizer_preserves_scope_directive_boundaries_without_disabling_other_runs() {
        let src = "import sys\nimport os\n# isort: off\nimport zeta\nimport alpha\nimport unused\n# isort: on\nimport urllib\nimport json\n# pylint: disable=unused-import\nimport math\n# pylint: enable=unused-import\nimport decimal\nx = 1\n";
        let expected = "import os\nimport sys\n# isort: off\nimport zeta\nimport alpha\n# isort: on\nimport json\nimport urllib\n# pylint: disable=unused-import\nimport math\n# pylint: enable=unused-import\nimport decimal\nx = 1\n";
        assert_eq!(optimize(src, &["unused"]), expected);
        assert_eq!(optimize(expected, &[]), expected);
        let src = "# isort: off\nimport sys\nimport os\n# fmt: off\nimport urllib\n# isort: on\nimport json\n# fmt: on\nimport math\nimport decimal\nx = 1\n";
        let expected = "# isort: off\nimport sys\nimport os\n# fmt: off\nimport urllib\n# isort: on\nimport json\n# fmt: on\nimport decimal\nimport math\nx = 1\n";
        assert_eq!(optimize(src, &[]), expected);
        assert_eq!(optimize(expected, &[]), expected);
        let src = "\"\"\"# isort: off\"\"\"\nimport sys\nimport os\nx = 1\n";
        assert_eq!(optimize(src, &[]), src.replace("import sys\nimport os", "import os\nimport sys"));
    }

    #[test]
    fn optimizer_retains_standalone_and_deleted_line_comments_with_crlf() {
        let src = "#!/usr/bin/python\r\n# coding: utf-8\r\n\"\"\"μ doc\"\"\"\r\nimport requests  # deleted μ\r\n# os explanation\r\nimport os  # noqa: F401\r\nimport json\r\nprint(os, json)\r\n";
        let expected = "#!/usr/bin/python\r\n# coding: utf-8\r\n\"\"\"μ doc\"\"\"\r\nimport json\r\n# os explanation\r\nimport os  # noqa: F401\r\nprint(os, json)\r\n\r\n# deleted μ\r\n";
        assert_eq!(optimize(src, &["requests"]), expected);
        assert_eq!(optimize(expected, &[]), expected);
    }

    #[test]
    fn deleted_statement_directives_do_not_target_the_next_statement() {
        let src = "import os\n# noinspection PyUnusedImports\nimport json  # pylint: disable=unused-import\nprint(os)\n";
        let expected = "import os\nprint(os)\n\n# noinspection PyUnusedImports\n# pylint: disable=unused-import\n";
        assert_eq!(optimize(src, &["json"]), expected);
        assert_eq!(optimize(expected, &[]), expected);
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
