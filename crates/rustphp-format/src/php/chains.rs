//! Bounded receiver-chain wrapping; argument expressions form separate chains.
use super::*;

fn link(node: &PhpSyntaxNode) -> bool {
    matches!(
        node_kind(node),
        Some(N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch | N::NullsafePropertyFetch)
    )
}

impl Layout<'_> {
    pub(crate) fn chain_layout(&self) -> HashMap<usize, usize> {
        let mut out = HashMap::new();
        if self.conservative {
            return out;
        }
        let mode = self.style.choice("METHOD_CALL_CHAIN_WRAP");
        let alignment = self.style.flag("ALIGN_MULTILINE_CHAINED_METHODS");
        let semicolon = self.style.flag("PLACE_SEMICOLON_ON_NEW_LINE_FOR_CHAIN");
        let margin = self.style.number("RIGHT_MARGIN").max(20);
        let mut seen = HashSet::new();
        for item in &self.items {
            if !matches!(item.kind, T::ObjectOperator | T::NullsafeObjectOperator) || item.in_string
            {
                continue;
            }
            let Some(mut outer) = item.token.parent().filter(link) else {
                continue;
            };
            let mut depth = 0;
            while let Some(parent) = outer
                .parent()
                .filter(link)
                .filter(|p| p.first_child().as_ref() == Some(&outer))
            {
                outer = parent;
                depth += 1;
                if depth > 128 {
                    break;
                }
            }
            if depth > 128 {
                continue;
            }
            if !seen.insert(outer.text_range()) {
                continue;
            }
            if self
                .range
                .is_some_and(|r| !r.contains_range(outer.text_range()))
            {
                continue;
            }
            let Some(first) = self.first_item(&outer) else {
                continue;
            };
            let Some(last) = self
                .items
                .iter()
                .enumerate()
                .skip(first)
                .take_while(|(_, i)| i.token.text_range().start() < outer.text_range().end())
                .map(|(i, _)| i)
                .last()
            else {
                continue;
            };
            if last - first > 256
                || self.disabled[first..=last].contains(&true)
                || (first..=last)
                    .any(|i| self.is_comment(i) || self.items[i].token.text().contains('\n'))
            {
                continue;
            }
            let mut nodes = Vec::new();
            let mut receiver = outer.clone();
            loop {
                if matches!(
                    node_kind(&receiver),
                    Some(N::MethodCall | N::NullsafeMethodCall)
                ) {
                    nodes.push(receiver.clone());
                }
                let Some(next) = receiver.first_child().filter(link) else {
                    break;
                };
                receiver = next;
                if nodes.len() > 128 {
                    break;
                }
            }
            if nodes.len() < 2 || nodes.len() > 128 {
                continue;
            }
            let mut operators: Vec<_> = (first..=last)
                .filter(|&i| {
                    matches!(self.kind(i), T::ObjectOperator | T::NullsafeObjectOperator)
                        && self.items[i]
                            .token
                            .parent()
                            .is_some_and(|p| nodes.contains(&p))
                })
                .collect();
            operators.sort_unstable();
            if operators.len() < 2 {
                continue;
            }
            let base = self.line_indent[first];
            let continuation = base + self.continuation;
            let first_operator = operators[0];
            let multiline = (first + 1..=last).any(|i| self.gaps[i].contains('\n'));
            let too_long = (first..=last).any(|i| self.end_column(i) > margin);
            let chop =
                mode == "split_into_lines" || mode == "on_every_item" && (multiline || too_long);
            let first_end = operators[1] - 1;
            let first_single =
                !(first_operator + 1..=first_end).any(|i| self.gaps[i].contains('\n'));
            let first_width = self
                .end_column(first_end)
                .saturating_sub(self.column[first_operator]);
            let first_wrap = chop
                || self.gaps[first_operator].contains('\n')
                || self.chains.contains_key(&first_operator)
                || mode == "normal"
                    && first_single
                    && self.end_column(first_operator - 1) + first_width > margin;
            let aligned = if alignment && !first_wrap && self.column[first_operator] < margin {
                self.column[first_operator]
            } else {
                continuation
            };
            let mut column = self.end_column(first_operator.saturating_sub(1));
            for (n, &operator) in operators.iter().enumerate() {
                let end = operators.get(n + 1).copied().unwrap_or(last + 1) - 1;
                // Width is valid only for a single-line segment. Nested multiline
                // arguments retain their own layout and are never flattened.
                let single = !(operator + 1..=end).any(|i| self.gaps[i].contains('\n'));
                let width = if single {
                    self.end_column(end).saturating_sub(self.column[operator])
                } else {
                    0
                };
                let existing = self.gaps[operator].contains('\n');
                let wrap = chop
                    || existing
                    || self.chains.contains_key(&operator)
                    || mode == "normal" && single && column + width > margin;
                if wrap {
                    out.insert(operator, aligned);
                    column = aligned + width;
                } else {
                    column += width;
                }
            }
            if semicolon && (multiline || operators.iter().any(|i| out.contains_key(i))) {
                let next = last + 1;
                if next < self.items.len()
                    && self.kind(next) == T::Semicolon
                    && matches!(
                        parent_kind(&self.items[next].token),
                        Some(N::ExprStmt | N::ReturnStmt)
                    )
                    && !self.disabled[next]
                    && self
                        .range
                        .is_none_or(|r| r.contains_range(self.items[next].token.text_range()))
                {
                    out.insert(next, base);
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "chains_tests.rs"]
mod tests;
