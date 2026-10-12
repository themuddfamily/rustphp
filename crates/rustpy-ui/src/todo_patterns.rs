//! Bounded shared matcher for editor lexical comments and TODO tool rows.
use regex::{Regex, RegexBuilder};
use rustpy_core::{TextRange, TextSize};
use rustpy_settings::todo::TodoSettings;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub range: TextRange,
    pub line: usize,
    pub text: String,
    pub color: [u8; 3],
}
pub(crate) struct Patterns {
    regex: Vec<(Regex, [u8; 3])>,
    multiline: bool,
}
impl Patterns {
    pub fn compile(settings: &TodoSettings) -> Result<Self, String> {
        if settings.patterns.len() > 64 {
            return Err("At most 64 TODO patterns are supported".into());
        }
        let mut regex = Vec::new();
        for (index, pattern) in settings.patterns.iter().enumerate() {
            if pattern.regex.is_empty() || pattern.regex.len() > 4096 {
                return Err(format!("Pattern {} must contain 1–4096 bytes", index + 1));
            }
            let compiled = RegexBuilder::new(&pattern.regex)
                .case_insensitive(!pattern.case_sensitive)
                .size_limit(1024 * 1024)
                .build()
                .map_err(|error| format!("Pattern {}: {error}", index + 1))?;
            if compiled.is_match("") {
                return Err(format!("Pattern {} matches empty text", index + 1));
            }
            regex.push((compiled, pattern.color));
        }
        Ok(Self {
            regex,
            multiline: settings.multiline,
        })
    }
    /// Caller supplies actual lexical comment ranges, sorted in source order.
    /// No matches in strings/code; continuation requires consecutive comment
    /// lines and greater indentation AFTER the comment delimiter than marker.
    pub fn scan(&self, source: &str, comments: &[TextRange]) -> Vec<Item> {
        if source.len() > 1024 * 1024 {
            return Vec::new();
        }
        let mut out: Vec<Item> = Vec::new();
        let mut previous: Option<(usize, usize, usize)> = None;
        let mut source_cursor = 0;
        let mut source_line = 0;
        for range in comments {
            let start = usize::from(range.start());
            if start < source_cursor {
                continue;
            }
            let Some(comment) = source.get(start..usize::from(range.end())) else {
                continue;
            };
            let Some(gap) = source.get(source_cursor..start) else {
                continue;
            };
            source_line += gap.bytes().filter(|byte| *byte == b'\n').count();
            let mut offset = usize::from(range.start());
            for raw in comment.split_inclusive('\n') {
                let line = source_line;
                let content = raw.trim_end_matches(['\r', '\n']);
                let content = content
                    .strip_prefix("<!--")
                    .or_else(|| content.strip_prefix("//"))
                    .or_else(|| content.strip_prefix("/*"))
                    .or_else(|| content.strip_prefix('#'))
                    .or_else(|| content.strip_prefix('*'))
                    .unwrap_or(content);
                let base = offset + (raw.trim_end_matches(['\r', '\n']).len() - content.len());
                let indent = content.len() - content.trim_start().len();
                let mut matches = Vec::new();
                for (priority, (regex, color)) in self.regex.iter().enumerate() {
                    for found in regex.find_iter(content) {
                        if !found.is_empty() {
                            matches.push((found.start(), found.end(), priority, *color));
                        }
                    }
                }
                matches.sort_by_key(|entry| (entry.0, entry.2));
                matches.dedup_by_key(|entry| entry.0);
                if matches.is_empty() {
                    if self.multiline && !content.trim().is_empty() {
                        if let Some((index, last_line, marker_indent)) = previous {
                            if line == last_line + 1 && indent > marker_indent {
                                out[index].text.push('\n');
                                out[index].text.push_str(content.trim());
                                out[index].range = TextRange::new(
                                    out[index].range.start(),
                                    TextSize::new((base + content.len()) as u32),
                                );
                                previous = Some((index, line, marker_indent));
                            } else {
                                previous = None;
                            }
                        }
                    } else {
                        previous = None;
                    }
                } else {
                    for (start, _end, _priority, color) in matches {
                        if out.len() >= 5000 {
                            return out;
                        }
                        out.push(Item {
                            range: TextRange::new(
                                TextSize::new((base + start) as u32),
                                TextSize::new((base + content.len()) as u32),
                            ),
                            line,
                            text: content[start..].trim().to_owned(),
                            color,
                        });
                        previous = Some((out.len() - 1, line, start));
                    }
                }
                offset += raw.len();
                source_line += raw.bytes().filter(|byte| *byte == b'\n').count();
            }
            source_cursor = offset;
        }
        out
    }
}
/// Python tokenization distinguishes literal '# TODO' strings from comments.
pub(crate) fn python_comments(source: &str) -> Vec<TextRange> {
    rustpy_syntax::lexer::tokenize(source)
        .0
        .into_iter()
        .filter(|token| token.kind == rustpy_syntax::SyntaxKind::COMMENT)
        .map(|token| token.range)
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use rustpy_settings::todo::TodoPattern;
    #[test]
    fn custom_case_color_unicode_and_lexical_comment_authority() {
        let settings = TodoSettings {
            patterns: vec![TodoPattern {
                regex: r"\bREVIEW\b".into(),
                case_sensitive: true,
                color: [2, 4, 8],
            }],
            multiline: true,
        };
        let source="x = '# REVIEW false'\n# review ignored\n# REVIEW π😀\n#  continue Ω\n# no continuation\n";
        let items = Patterns::compile(&settings)
            .unwrap()
            .scan(source, &python_comments(source));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].line, 2);
        assert_eq!(items[0].color, [2, 4, 8]);
        assert_eq!(items[0].text, "REVIEW π😀\ncontinue Ω");
        assert_eq!(
            &source[usize::from(items[0].range.start())..usize::from(items[0].range.end())],
            "REVIEW π😀\n#  continue Ω"
        );
    }
    #[test]
    fn continuation_stops_on_code_blank_or_new_marker_and_option_off() {
        let source="# TODO first\n#  detail\nx=1\n#  unrelated\n# FIXME second\n#  more\n\n#   unrelated\n";
        let patterns = Patterns::compile(&TodoSettings::default()).unwrap();
        let items = patterns.scan(source, &python_comments(source));
        assert_eq!(
            items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["TODO first\ndetail", "FIXME second\nmore"]
        );
        let settings = TodoSettings {
            multiline: false,
            ..Default::default()
        };
        assert_eq!(
            Patterns::compile(&settings)
                .unwrap()
                .scan(source, &python_comments(source))[0]
                .text,
            "TODO first"
        );
    }
    #[test]
    fn malformed_comment_ranges_are_ignored_without_losing_valid_comments() {
        let source = "π\n# TODO valid";
        let mut comments = vec![TextRange::new(TextSize::new(1), TextSize::new(2))];
        comments.extend(python_comments(source));
        comments.push(TextRange::new(TextSize::new(100), TextSize::new(101)));
        let items = Patterns::compile(&TodoSettings::default())
            .unwrap()
            .scan(source, &comments);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].line, 1);
        assert_eq!(items[0].text, "TODO valid");
    }
    #[test]
    fn invalid_patterns_fail_and_empty_configuration_disables_matches() {
        let mut settings = TodoSettings::default();
        settings.patterns[0].regex = "[".into();
        assert!(Patterns::compile(&settings).is_err());
        settings.patterns[0].regex = ".*".into();
        assert!(Patterns::compile(&settings).is_err());
        settings.patterns.clear();
        assert!(Patterns::compile(&settings)
            .unwrap()
            .scan("# TODO", &python_comments("# TODO"))
            .is_empty());
    }
}
