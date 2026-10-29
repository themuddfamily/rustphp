//! Visual tab stops, structural tabs and optional indentation on empty lines.
use super::*;

impl Layout<'_> {
    pub(super) fn column_after(&self, mut column: usize, text: &str) -> usize {
        for character in text.chars() {
            match character {
                '\t' => column += self.tab_size - column % self.tab_size,
                '\n' => column = 0,
                '\r' => {}
                _ => column += 1,
            }
        }
        column
    }

    pub(super) fn width(&self, text: &str) -> usize {
        self.column_after(0, text)
    }

    /// Only syntax nesting is structural indentation. Continuation/alignment
    /// columns beyond that nesting use spaces in Smart Tabs mode, including
    /// aligned argument lists, chains and arrays. This also works when the
    /// indent size is not a multiple of the tab size.
    pub(super) fn structural_columns(&self, item: usize) -> usize {
        let token = &self.items[item].token;
        let mut levels = 0;
        for node in token.parent_ancestors() {
            match node_kind(&node) {
                Some(N::Block | N::MemberList | N::CaseList) => {
                    let boundary = first_sig(&node).as_ref() == Some(token)
                        || last_sig(&node).as_ref() == Some(token);
                    if boundary {
                        continue;
                    }
                    let namespace = node
                        .parent()
                        .is_some_and(|p| node_kind(&p) == Some(N::NamespaceDecl));
                    if !namespace || self.style.flag("NAMESPACE_INDENT") {
                        levels += 1;
                    }
                }
                Some(N::CaseClause) => {
                    let colon = node
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .find(|t| matches!(t.kind().token(), Some(T::Colon | T::Semicolon)));
                    if colon
                        .is_some_and(|colon| colon.text_range().end() <= token.text_range().start())
                    {
                        levels += 1;
                    }
                }
                Some(N::AltBlock) => levels += 1,
                _ => {}
            }
        }
        levels * self.indent_unit
    }

    pub(super) fn indentation(&self, columns: usize, structural: usize) -> String {
        if !self.tabs {
            return " ".repeat(columns);
        }
        let tab_columns = if self.style.flag("SMART_TABS") {
            structural.min(columns)
        } else {
            columns
        };
        let count = tab_columns / self.tab_size;
        let mut out = "\t".repeat(count);
        out.push_str(&" ".repeat(columns - count * self.tab_size));
        out
    }

    pub(super) fn line_gap(
        &self,
        previous: usize,
        next: usize,
        lines: usize,
        indent: usize,
    ) -> String {
        let prefix = self.indentation(
            indent,
            if self.conservative {
                indent
            } else {
                self.structural_columns(next)
            },
        );
        if self.conservative || !self.style.flag("KEEP_INDENTS_ON_EMPTY_LINES") || lines < 2 {
            return format!("{}{prefix}", "\n".repeat(lines));
        }
        // Empty lines before a closer remain at the surrounding body level;
        // between declarations they retain the declaration's own indentation.
        let blank_columns = indent.max(self.line_indent[previous]);
        let blank = self.indentation(
            blank_columns,
            self.structural_columns(previous)
                .max(self.structural_columns(next)),
        );
        let mut out = String::from("\n");
        for _ in 1..lines {
            out.push_str(&blank);
            out.push('\n');
        }
        out.push_str(&prefix);
        out
    }
}

#[cfg(test)]
#[path = "whitespace_tests.rs"]
mod tests;
