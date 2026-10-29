//! Greedy normal-mode fill at complete top-level list boundaries. Comments
//! are anchors: trailing comments stay beside their preceding comma and all
//! comment-adjacent line breaks retain their original attachment.
use super::*;

impl Layout<'_> {
    /// Width before the first internal break, and the rendered final column
    /// when an atomic item already contains nested layout or multiline bytes.
    fn fill_metrics(&self, start: usize, end: usize) -> (usize, Option<usize>) {
        let mut width = 0;
        let mut multiline = false;
        for i in start..=end {
            if i > start {
                if self.gaps[i].contains('\n') {
                    multiline = true;
                }
                if !multiline {
                    width += self.width(&self.gaps[i]);
                }
            }
            let text = self.replace[i]
                .as_deref()
                .unwrap_or(self.items[i].token.text());
            if !multiline {
                width += self.width(text.split('\n').next().unwrap_or(""));
                width += usize::from(self.append_comma[i]);
            }
            if text.contains('\n') {
                multiline = true;
            }
        }
        (width, multiline.then(|| self.end_column(end)))
    }

    pub(crate) fn lists_to_fill(&self) -> (HashSet<usize>, HashSet<usize>) {
        let mut breaks = HashSet::new();
        let mut joins = HashSet::new();
        if self.conservative {
            return (breaks, joins);
        }
        let margin = self.style.number("RIGHT_MARGIN").max(20);
        let keep = self.style.flag("KEEP_LINE_BREAKS");
        for opener in 0..self.items.len() {
            let Some((list, prefix)) = self.list_of(opener) else {
                continue;
            };
            if list != opener
                || self.items[opener].in_string
                || self.style.choice(&format!("{prefix}_WRAP")) != "normal"
            {
                continue;
            }
            let Some(close) = self.partner[opener] else {
                continue;
            };
            if close <= opener + 1
                || close - opener > 4096
                || self.disabled[opener..=close].contains(&true)
            {
                continue;
            }
            let span = TextRange::new(
                self.items[opener].token.text_range().start(),
                self.items[close].token.text_range().end(),
            );
            if self.range.is_some_and(|r| !r.contains_range(span)) {
                continue;
            }
            let commas: Vec<_> = (opener + 1..close)
                .filter(|&i| {
                    self.kind(i) == T::Comma && self.list_of(i).is_some_and(|l| l.0 == opener)
                })
                .collect();
            if commas.len() > 256 {
                continue;
            }
            let mut starts = vec![opener + 1];
            for comma in commas {
                let mut next = comma + 1;
                // Inline comments after a comma belong to its preceding item.
                // Move the *following argument*, never the trailing comment.
                while next < close
                    && self.is_comment(next)
                    && !self.items[next].gap_text.contains('\n')
                {
                    let barrier =
                        self.is_line_comment(next) || self.items[next].token.text().contains('\n');
                    next += 1;
                    if barrier {
                        break;
                    }
                }
                if next < close && starts.last().copied() != Some(next) {
                    starts.push(next);
                }
            }
            let left_key = if prefix == "ARRAY_INITIALIZER" {
                "ARRAY_INITIALIZER_LBRACE_ON_NEXT_LINE".to_string()
            } else {
                format!("{prefix}_LPAREN_ON_NEXT_LINE")
            };
            let right_key = if prefix == "ARRAY_INITIALIZER" {
                "ARRAY_INITIALIZER_RBRACE_ON_NEXT_LINE".to_string()
            } else {
                format!("{prefix}_RPAREN_ON_NEXT_LINE")
            };
            let base = self.line_indent[opener];
            let first = opener + 1;
            let align_key = match prefix {
                "CALL_PARAMETERS" => "ALIGN_MULTILINE_PARAMETERS_IN_CALLS",
                "METHOD_PARAMETERS" => "ALIGN_MULTILINE_PARAMETERS",
                _ => "ALIGN_MULTILINE_ARRAY_INITIALIZER_EXPRESSION",
            };
            let hanging = self.gaps[first].contains('\n') || self.fill.contains(&first);
            let mut continuation = if hanging {
                base + self.indent_unit
            } else if self.style.flag(align_key) && !self.is_comment(first) {
                self.column[first]
            } else {
                base + self.continuation
            };
            let force_left = self.style.flag(&left_key)
                && ((opener + 1..=close).any(|i| self.gaps[i].contains('\n'))
                    || (opener..=close).any(|i| self.end_column(i) > margin));
            let mut column = self.end_column(opener);
            let mut multiline = false;
            for (n, &start) in starts.iter().enumerate() {
                let end = starts.get(n + 1).copied().unwrap_or(close) - 1;
                if start > end {
                    continue;
                }
                let original = &self.items[start].gap_text;
                let anchored = original.contains('\n')
                    && (keep
                        || original.matches('\n').count() > 1
                        || self.is_comment(start)
                        || self.is_comment(start - 1)
                        || n == 0 && self.style.flag(&left_key));
                let (width, final_column) = self.fill_metrics(start, end);
                let space = if self.is_comment(start - 1) {
                    self.space(start - 1, start, original)
                } else {
                    self.space(start - 1, start, " ")
                };
                let separator = self.width(&space);
                let reserve_close = usize::from(n + 1 == starts.len());
                let overflow = column + separator + width + reserve_close > margin;
                // A first unbreakable item may exceed the margin; move it only
                // when doing so gains room, preserving every literal byte.
                let gain = n > 0 || base + self.indent_unit < column;
                let wrap = anchored
                    || n == 0 && force_left
                    || self.fill.contains(&start)
                    || overflow && gain && !self.is_comment(start);
                if wrap {
                    if n == 0 {
                        continuation = base + self.indent_unit;
                    }
                    if !anchored {
                        breaks.insert(start);
                    }
                    column = if anchored {
                        self.column[start] + width
                    } else {
                        continuation + width
                    };
                    multiline = true;
                } else {
                    column += separator + width;
                    if original.contains('\n')
                        && !keep
                        && !self.is_comment(start)
                        && !self.is_comment(start - 1)
                    {
                        joins.insert(start);
                    }
                }
                if let Some(final_column) = final_column {
                    column = final_column;
                    multiline = true;
                }
            }
            if multiline && self.style.flag(&right_key) && !self.is_comment(close - 1) {
                breaks.insert(close);
            }
            // Repack the closer only when the entire list became single-line.
            // Existing trailing comments and multiline literals stay anchored.
            if !keep
                && !multiline
                && !self.style.flag(&right_key)
                && !self.is_comment(close - 1)
                && self.items[close].gap_text.contains('\n')
                && column < margin
            {
                joins.insert(close);
            }
        }
        (breaks, joins)
    }
}

#[cfg(test)]
#[path = "list_fill_tests.rs"]
mod tests;
