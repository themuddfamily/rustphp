//! Whitespace-only attribute and match-arm wrapping. Never split condition
//! commas, attribute arguments or strings, and never synthesize new PHP syntax.
use super::*;

impl Layout<'_> {
    fn special_span(&self, node: &PhpSyntaxNode) -> Option<(usize, usize)> {
        if self
            .range
            .is_some_and(|r| !r.contains_range(node.text_range()))
        {
            return None;
        }
        let first = self.first_item(node)?;
        let last = self
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, item)| item.token.text_range().start() < node.text_range().end())
            .map(|(i, _)| i)
            .last()?;
        if last - first > 512
            || self.disabled[first..=last].contains(&true)
            || (first..=last).any(|i| {
                self.is_comment(i)
                    || self.items[i].in_string
                    || self.items[i].token.text().contains('\n')
            })
        {
            return None;
        }
        Some((first, last))
    }

    /// Wrap only at complete sibling-node boundaries. Existing nested argument
    /// wrapping contributes to chop decisions but cannot be flattened or split.
    fn special_nodes(
        &self,
        node: &PhpSyntaxNode,
        nodes: Vec<PhpSyntaxNode>,
        option: &str,
        columns: (usize, usize),
        out: &mut HashMap<usize, usize>,
    ) {
        let (base, indent) = columns;
        let Some((open, close)) = self.special_span(node) else {
            return;
        };
        if nodes.is_empty() || nodes.len() > 128 {
            return;
        }
        let mode = self.style.choice(option);
        if mode == "off" {
            return;
        }
        let margin = self.style.number("RIGHT_MARGIN").max(20);
        // Only breaks between the sibling nodes (and before the closer) make
        // the list multiline: `#[Attr(` … `)]` with wrapped arguments keeps
        // `)]` together.
        let multiline = self.gaps[close].contains('\n')
            || nodes.iter().any(|child| {
                self.first_item(child)
                    .is_some_and(|first| self.gaps[first].contains('\n'))
            });
        let long = (open..=close).any(|i| self.end_column(i) > margin);
        let chop = mode == "split_into_lines" || mode == "on_every_item" && (multiline || long);
        let mut column = self.end_column(open);
        let mut any_wrapped = false;
        for child in &nodes {
            let Some(first) = self.first_item(child) else {
                continue;
            };
            let last = self
                .items
                .iter()
                .enumerate()
                .skip(first)
                .take_while(|(_, i)| i.token.text_range().start() < child.text_range().end())
                .map(|(i, _)| i)
                .last()
                .unwrap_or(first);
            let single = !(first + 1..=last).any(|i| self.gaps[i].contains('\n'));
            let width = self.end_column(last).saturating_sub(self.column[first]) + 2;
            let wrap = chop
                || self.gaps[first].contains('\n')
                || self.special_wrap.contains_key(&first)
                || mode == "normal" && single && column + width > margin;
            if wrap {
                out.insert(first, indent);
                any_wrapped = true;
                column = indent + width;
            } else {
                column += width;
            }
        }
        if (any_wrapped || multiline) && close > open {
            out.insert(close, base);
        }
    }

    pub(crate) fn attribute_match_layout(&self) -> HashMap<usize, usize> {
        let mut out = HashMap::new();
        if self.conservative {
            return out;
        }
        let mut seen_groups = HashSet::new();
        for item in &self.items {
            if item.in_string {
                continue;
            }
            if let Some(list) = item
                .token
                .parent()
                .filter(|n| node_kind(n) == Some(N::MatchArmList))
            {
                if item.kind != T::LBrace {
                    continue;
                }
                let Some(first) = self.first_item(&list) else {
                    continue;
                };
                let base = self.line_indent[first];
                let arms = list
                    .children()
                    .filter(|n| node_kind(n) == Some(N::MatchArm))
                    .collect();
                self.special_nodes(
                    &list,
                    arms,
                    "MATCH_ARMS_WRAP",
                    (base, base + self.indent_unit),
                    &mut out,
                );
            }
            if item.kind != T::Attribute {
                continue;
            }
            let Some(group) = item
                .token
                .parent()
                .filter(|n| node_kind(n) == Some(N::AttributeGroup))
            else {
                continue;
            };
            let Some(first) = self.first_item(&group) else {
                continue;
            };
            let base = self.line_indent[first];
            let attributes = group
                .children()
                .filter(|n| node_kind(n) == Some(N::Attribute))
                .collect();
            self.special_nodes(
                &group,
                attributes,
                "ATTRIBUTES_WRAP",
                (base, base + self.continuation),
                &mut out,
            );
            let Some(owner) = group.parent() else {
                continue;
            };
            if !seen_groups.insert(owner.text_range()) {
                continue;
            }
            let groups: Vec<_> = owner
                .children()
                .filter(|n| node_kind(n) == Some(N::AttributeGroup))
                .collect();
            if groups.len() < 2 || groups.len() > 128 {
                continue;
            }
            let Some(last_group) = groups.last() else {
                continue;
            };
            let span = TextRange::new(
                groups[0].text_range().start(),
                last_group.text_range().end(),
            );
            if self.range.is_some_and(|r| !r.contains_range(span)) {
                continue;
            }
            let Some(start) = self.first_item(&groups[0]) else {
                continue;
            };
            let Some(end) = self
                .items
                .iter()
                .enumerate()
                .skip(start)
                .take_while(|(_, i)| i.token.text_range().start() < span.end())
                .map(|(i, _)| i)
                .last()
            else {
                continue;
            };
            if end - start > 512
                || self.disabled[start..=end].contains(&true)
                || (start..=end).any(|i| self.is_comment(i))
            {
                continue;
            }
            let mode = self.style.choice("ATTRIBUTES_WRAP");
            let margin = self.style.number("RIGHT_MARGIN").max(20);
            let multiline = (start + 1..=end).any(|i| self.gaps[i].contains('\n'));
            let chop = mode == "split_into_lines"
                || mode == "on_every_item" && (multiline || self.end_column(end) > margin);
            for group in groups.iter().skip(1) {
                if let Some(first) = self.first_item(group) {
                    if chop
                        || mode == "normal"
                            && self
                                .special_span(group)
                                .is_some_and(|(_, last)| self.end_column(last) > margin)
                        || self.special_wrap.contains_key(&first)
                    {
                        out.insert(first, base);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "attribute_match_tests.rs"]
mod tests;
