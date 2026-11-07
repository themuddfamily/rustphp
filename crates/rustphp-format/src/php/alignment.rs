//! Bounded alignment of complete, adjacent assignments/members whose target
//! and operator are on one line.
use super::*;

struct Assignment {
    first: usize,
    last: usize,
    operator: usize,
    line_end: usize,
    container: TextRange,
    kind: N,
    indent: usize,
}

impl Layout<'_> {
    pub(crate) fn alignment_columns(&self, range: Option<TextRange>) -> HashMap<usize, usize> {
        let mut columns = self.key_value_columns(range);
        if self.conservative {
            return columns;
        }
        let mut group = Vec::<Assignment>::new();
        for operator in 0..self.items.len() {
            if !assignment_operator(self.items[operator].token.text()) {
                continue;
            }
            let candidate = self.assignment(operator, range);
            if let Some(candidate) = candidate {
                let adjacent = group.last().is_none_or(|previous| {
                    previous.last + 1 == candidate.first
                        && previous.container == candidate.container
                        && previous.kind == candidate.kind
                        && previous.indent == candidate.indent
                        && self.gaps[candidate.first].matches('\n').count() == 1
                });
                if !adjacent || group.len() >= 128 {
                    self.align_assignments(&group, &mut columns);
                    group.clear();
                }
                group.push(candidate);
            } else {
                self.align_assignments(&group, &mut columns);
                group.clear();
            }
        }
        self.align_assignments(&group, &mut columns);
        columns
    }

    fn assignment(&self, operator: usize, range: Option<TextRange>) -> Option<Assignment> {
        let node = self.items[operator].token.parent_ancestors().find(|node| {
            matches!(
                node_kind(node),
                Some(N::ExprStmt | N::PropertyDecl | N::ClassConstDecl)
            )
        })?;
        let kind = node_kind(&node)?;
        let enabled = match kind {
            N::ExprStmt => {
                let expression = node.children().next()?;
                self.items[operator].token.parent().as_ref() == Some(&expression)
                    && node_kind(&expression) == Some(N::AssignExpr)
                    && self.style.flag("ALIGN_CONSECUTIVE_ASSIGNMENTS")
            }
            N::PropertyDecl => self.style.flag("ALIGN_GROUP_FIELD_DECLARATIONS"),
            N::ClassConstDecl => self.style.flag("ALIGN_CLASS_CONSTANTS"),
            _ => false,
        };
        if matches!(kind, N::PropertyDecl | N::ClassConstDecl)
            && node
                .children()
                .filter(|child| matches!(node_kind(child), Some(N::PropertyItem | N::ConstItem)))
                .take(2)
                .count()
                != 1
        {
            return None;
        }
        if !enabled || range.is_some_and(|range| !range.contains_range(node.text_range())) {
            return None;
        }
        let first = self.first_item(&node)?;
        let last = *self.index.get(&last_sig(&node)?.text_range().start())?;
        // The target and operator are on one line; the value may continue
        // over several lines (a multiline array, call or closure), as in
        // rustphp, which aligns the `=` of such assignments too.
        if first >= operator
            || last <= operator
            || self.disabled[first..=last].contains(&true)
            || (first..=last).any(|item| self.is_comment(item))
            || (first..=operator).any(|item| {
                self.items[item].token.text().contains(['\n', '\r', '\t'])
                    || (item > first && self.gaps[item].contains('\n'))
            })
            || (first..=last)
                .filter(|item| assignment_operator(self.items[*item].token.text()))
                .count()
                != 1
        {
            return None;
        }
        // The last item on the operator's line bounds the right margin.
        let line_end = (operator + 1..=last)
            .take_while(|&item| {
                !self.gaps[item].contains('\n')
                    && !self.items[item].token.text().contains(['\n', '\r'])
            })
            .last()
            .unwrap_or(operator);
        Some(Assignment {
            first,
            last,
            line_end,
            operator,
            container: node.parent()?.text_range(),
            kind,
            indent: self.line_indent[first],
        })
    }

    fn align_assignments(&self, group: &[Assignment], columns: &mut HashMap<usize, usize>) {
        if group.len() < 2 {
            return;
        }
        let target = group
            .iter()
            .map(|item| self.end_column(item.operator - 1).saturating_add(1))
            .max()
            .unwrap_or(0);
        let margin = self.style.number("RIGHT_MARGIN");
        if target >= margin
            || group.iter().any(|item| {
                let padding = target.saturating_sub(self.column[item.operator]);
                padding > 128 || self.end_column(item.line_end).saturating_add(padding) > margin
            })
        {
            return;
        }
        for item in group {
            columns.insert(item.operator, target);
        }
    }
}

fn assignment_operator(text: &str) -> bool {
    matches!(
        text,
        "=" | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | ".="
            | "&="
            | "|="
            | "^="
            | "<<="
            | ">>="
            | "**="
            | "??="
    )
}
