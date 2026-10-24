//! Optimize Imports for PHP (a text-level stand-in until native PHP analysis
//! lands): removes unused and duplicate top-level `use` imports and sorts each
//! contiguous block of them. Group uses (`use A\{B, C};`) and trait uses
//! inside classes are left alone.

/// One top-level `use` statement on its own line.
struct Import {
    line: usize,
    /// The statement without `use ` and `;` (`App\Foo as Bar`, `function App\f`).
    body: String,
    /// The name the file refers to (`Bar`, `f`).
    alias: String,
}

fn parse_import(line: &str) -> Option<(String, String)> {
    let body = line.strip_prefix("use ")?.trim().strip_suffix(';')?.trim();
    if body.contains(['{', ',']) || body.is_empty() {
        return None;
    }
    let path = body
        .strip_prefix("function ")
        .or_else(|| body.strip_prefix("const "))
        .unwrap_or(body)
        .trim();
    let alias = match path.split_once(" as ") {
        Some((_, alias)) => alias.trim(),
        None => path.rsplit('\\').next().unwrap_or(path).trim(),
    };
    (!alias.is_empty()).then(|| (body.to_string(), alias.to_string()))
}

/// Is `word` used as an identifier in `text`?
fn mentions(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut from = 0;
    while let Some(found) = text[from..].find(word) {
        let start = from + found;
        let end = start + word.len();
        let before_ok = start == 0 || (!ident(bytes[start - 1]) && bytes[start - 1] != b'$');
        let after_ok = end >= bytes.len() || !ident(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}

/// The text with unused/duplicate imports removed and import blocks sorted.
pub fn optimize_imports(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let imports: Vec<Import> = lines
        .iter()
        .enumerate()
        .filter_map(|(line, row)| {
            let (body, alias) = parse_import(row.trim_end())?;
            Some(Import { line, body, alias })
        })
        .collect();
    if imports.is_empty() {
        return text.to_string();
    }
    // The code outside the import lines decides what is used.
    let rest: String = lines
        .iter()
        .enumerate()
        .filter(|(index, _)| !imports.iter().any(|import| import.line == *index))
        .map(|(_, row)| *row)
        .collect();
    let mut seen = std::collections::HashSet::new();
    let keep: std::collections::HashSet<usize> = imports
        .iter()
        .filter(|import| mentions(&rest, &import.alias) && seen.insert(import.body.to_lowercase()))
        .map(|import| import.line)
        .collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        if imports.iter().any(|import| import.line == index) {
            // A contiguous block of import lines: kept ones, sorted.
            let mut block: Vec<&Import> = Vec::new();
            while index < lines.len() {
                match imports.iter().find(|import| import.line == index) {
                    Some(import) => {
                        if keep.contains(&index) {
                            block.push(import);
                        }
                        index += 1;
                    }
                    None => break,
                }
            }
            block.sort_by_key(|import| {
                let kind = if import.body.starts_with("function ") {
                    1
                } else if import.body.starts_with("const ") {
                    2
                } else {
                    0
                };
                (kind, import.body.to_lowercase())
            });
            for import in block {
                let ending = if lines[import.line].ends_with("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                out.push(format!("use {};{ending}", import.body));
            }
            continue;
        }
        out.push(lines[index].to_string());
        index += 1;
    }
    let mut result: String = out.concat();
    // A removed block must not leave a double blank line behind.
    while result.contains("\n\n\n") {
        result = result.replace("\n\n\n", "\n\n");
    }
    if !text.ends_with('\n') && result.ends_with('\n') {
        result.pop();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_unused_and_duplicates_and_sorts() {
        let source = "<?php\nnamespace App;\n\nuse Zeta\\Logger;\nuse App\\Models\\User;\nuse App\\Unused;\nuse App\\Models\\User;\nuse function App\\helper;\nuse Foo\\Bar as Baz;\nuse App\\{One, Two};\n\nclass X\n{\n    use SomeTrait;\n\n    /** @param Baz $b */\n    public function f(User $u, Logger $l): void { helper(); $Unused = 1; }\n}\n";
        let optimized = optimize_imports(source);
        assert_eq!(
            optimized,
            "<?php\nnamespace App;\n\nuse App\\Models\\User;\nuse Foo\\Bar as Baz;\nuse Zeta\\Logger;\nuse function App\\helper;\nuse App\\{One, Two};\n\nclass X\n{\n    use SomeTrait;\n\n    /** @param Baz $b */\n    public function f(User $u, Logger $l): void { helper(); $Unused = 1; }\n}\n"
        );
        assert_eq!(optimize_imports(&optimized), optimized, "idempotent");
        let none = "<?php\necho 1;\n";
        assert_eq!(optimize_imports(none), none);
        assert_eq!(
            optimize_imports("<?php\nuse A\\B;\n\necho 1;\n"),
            "<?php\n\necho 1;\n"
        );
    }
}
