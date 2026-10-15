//! Source-preserving reStructuredText editor support, independent of Python ASTs.
use std::ops::Range;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub range: Range<usize>,
    pub names: Vec<String>,
    pub suffix: &'static str,
}
pub const DIRECTIVES: &[&str] = &[
    "admonition",
    "attention",
    "caution",
    "code",
    "code-block",
    "compound",
    "container",
    "contents",
    "csv-table",
    "danger",
    "date",
    "default-role",
    "deprecated",
    "epigraph",
    "error",
    "figure",
    "footer",
    "header",
    "highlights",
    "hint",
    "image",
    "important",
    "include",
    "index",
    "line-block",
    "list-table",
    "literalinclude",
    "math",
    "meta",
    "note",
    "only",
    "parsed-literal",
    "pull-quote",
    "raw",
    "replace",
    "role",
    "rubric",
    "sectionauthor",
    "seealso",
    "sidebar",
    "table",
    "target-notes",
    "tip",
    "title",
    "toctree",
    "topic",
    "unicode",
    "versionadded",
    "versionchanged",
    "warning",
];
pub const ROLES: &[&str] = &[
    "abbreviation",
    "acronym",
    "any",
    "attr",
    "class",
    "code",
    "command",
    "const",
    "data",
    "dfn",
    "doc",
    "download",
    "emphasis",
    "envvar",
    "exc",
    "file",
    "func",
    "guilabel",
    "kbd",
    "literal",
    "math",
    "menuselection",
    "meth",
    "mod",
    "numref",
    "obj",
    "option",
    "pep",
    "program",
    "ref",
    "rfc",
    "samp",
    "strong",
    "subscript",
    "superscript",
    "term",
    "title-reference",
];
pub fn complete(
    source: &str,
    caret: usize,
    directives: &[String],
    roles: &[String],
    references: &[String],
) -> Option<Completion> {
    if source.len() > 2 * 1024 * 1024 || caret > source.len() || !source.is_char_boundary(caret) {
        return None;
    }
    let start = source[..caret].rfind('\n').map_or(0, |i| i + 1);
    let before = &source[start..caret];
    if before.len() > 16384 {
        return None;
    }
    let trimmed = before.trim_start();
    let indent = before.len() - trimmed.len();
    let (range, prefix, values, suffix) = if let Some(prefix) = trimmed.strip_prefix(".. ") {
        if !prefix
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':'))
            || prefix.contains("::")
        {
            return None;
        }
        let suffix = if source[caret..].starts_with("::") {
            ""
        } else {
            ":: "
        };
        (
            start + indent + 3..caret,
            prefix,
            DIRECTIVES
                .iter()
                .map(|s| s.to_string())
                .chain(directives.iter().cloned())
                .collect::<Vec<_>>(),
            suffix,
        )
    } else if let Some(open) = before
        .rfind(":ref:`")
        .or_else(|| before.rfind(":doc:`"))
        .or_else(|| before.rfind(":any:`"))
    {
        let offset = open + before[open..].find('`')? + 1;
        let prefix = &before[offset..];
        if prefix.contains('`') {
            return None;
        }
        (
            start + offset..caret,
            prefix,
            references.to_vec(),
            if source[caret..].starts_with('`') {
                ""
            } else {
                "`"
            },
        )
    } else {
        let token_start = before
            .rfind(|c: char| c.is_whitespace() || matches!(c, '`' | '(' | ')'))
            .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
        let token = &before[token_start..];
        let prefix = token.strip_prefix(':')?;
        if !prefix
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ':' | '_' | '-'))
        {
            return None;
        }
        (
            start + token_start + 1..caret,
            prefix,
            ROLES
                .iter()
                .map(|s| s.to_string())
                .chain(roles.iter().cloned())
                .collect::<Vec<_>>(),
            if source[caret..].starts_with(':') {
                ""
            } else {
                ":`"
            },
        )
    };
    let mut names: Vec<_> = values
        .into_iter()
        .filter(|s| s.starts_with(prefix) && s.len() <= 256)
        .collect();
    names.sort();
    names.dedup();
    names.truncate(256);
    Some(Completion {
        range,
        names,
        suffix,
    })
}
fn inline(source: &str) -> String {
    let mut result = String::new();
    let mut rest = source;
    let mut steps = 0;
    while let Some(start) = rest.find('`') {
        steps += 1;
        if steps > 4096 {
            break;
        }
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            result.push_str(&rest[start..]);
            return result;
        };
        let value = &after[..end];
        if let Some((label, url)) = value
            .rsplit_once(" <")
            .filter(|(_, url)| url.ends_with('>'))
        {
            result.push_str(&format!("[{label}]({})", &url[..url.len() - 1]));
        } else {
            result.push('`');
            result.push_str(value);
            result.push('`');
        }
        rest = after[end + 1..]
            .strip_prefix('_')
            .unwrap_or(&after[end + 1..]);
    }
    result.push_str(rest);
    result
}
/// Local, non-executing split preview. Full Docutils/Sphinx rendering is exposed
/// separately as a real cancellable Run task, including extension transforms.
pub fn preview_markdown(source: &str) -> String {
    if source.len() > 2 * 1024 * 1024 {
        return "Preview is limited to 2 MiB documents.".into();
    }
    let document = crate::rst::parse(source);
    let mut output = String::new();
    let mut seen = 0;
    for block in document.blocks.into_iter().take(10000) {
        if block.range.start < seen {
            continue;
        }
        seen = block.range.end;
        match block.kind {
            crate::rst::Kind::Heading {
                title, adornment, ..
            } => {
                let level = match adornment {
                    '=' => 1,
                    '-' => 2,
                    '~' => 3,
                    _ => 4,
                };
                output.push_str(&"#".repeat(level));
                output.push(' ');
                output.push_str(source[title].trim());
                output.push_str("\n\n");
            }
            crate::rst::Kind::Literal => {
                output.push_str("```\n");
                for line in source[block.range].lines() {
                    output.push_str(line.strip_prefix("    ").unwrap_or(line));
                    output.push('\n');
                }
                output.push_str("```\n\n");
            }
            crate::rst::Kind::Directive { name, arguments } => {
                let directive = &source[name];
                let arguments = source[arguments].trim();
                let text = &source[block.range];
                let body = text
                    .lines()
                    .skip(1)
                    .map(|line| line.strip_prefix("   ").unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join("\n");
                match directive {
                    "code" | "code-block" | "sourcecode" => {
                        output.push_str(&format!("```{arguments}\n{body}\n```\n\n"))
                    }
                    "image" | "figure" => output.push_str(&format!(
                        "![{}]({arguments})\n\n{}\n",
                        if directive == "figure" {
                            body.as_str()
                        } else {
                            "image"
                        },
                        body
                    )),
                    _ => {
                        output.push_str(&format!("> **{directive}** {}\n", inline(arguments)));
                        for line in body.lines() {
                            output.push_str("> ");
                            output.push_str(&inline(line));
                            output.push('\n');
                        }
                        output.push('\n');
                    }
                }
            }
            crate::rst::Kind::ExplicitMarkup => {}
            _ => {
                output.push_str(&inline(&source[block.range]));
                output.push_str("\n\n");
            }
        }
    }
    output
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directive_role_and_reference_replacements_are_precise() {
        let input = "  .. custom:";
        let c = complete(input, input.len(), &["custom:panel".into()], &[], &[]).unwrap();
        assert_eq!(&input[c.range], "custom:");
        assert_eq!(c.names, ["custom:panel"]);
        let input = ":py:fu";
        let c = complete(input, input.len(), &[], &["py:func".into()], &[]).unwrap();
        assert_eq!(c.names, ["py:func"]);
        assert_eq!(&input[c.range], "py:fu");
        let input = ":ref:`some";
        assert_eq!(
            complete(input, input.len(), &[], &[], &["some-target".into()])
                .unwrap()
                .names,
            ["some-target"]
        );
        assert!(complete("prose", 5, &[], &[], &[]).is_none());
    }
    #[test]
    fn existing_delimiters_are_not_duplicated() {
        let c = complete(".. note::", 7, &[], &[], &[]).unwrap();
        assert_eq!(c.suffix, "");
        assert_eq!(&".. note::"[c.range], "note");
    }
    #[test]
    fn preview_is_rst_aware() {
        let preview = preview_markdown(
            "Title\n=====\n\n.. note:: Read this\n\n   Body.\n\n.. code-block:: python\n\n   print(1)\n",
        );
        assert!(preview.contains("# Title"));
        assert!(preview.contains("> **note**"));
        assert!(preview.contains("```python"));
        assert!(preview.contains("print(1)"));
    }
}
