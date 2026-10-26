//! Feature-neutral editor results and text helpers. These carry locations and
//! display data only; they do not expose Python inference or analysis queries.

use std::path::PathBuf;

use rustphp_core::TextRange;

/// A navigation target in an indexed source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// Range of the name token to select.
    pub range: TextRange,
    pub is_stub: bool,
}

/// Information shown in a hover / Quick Documentation popup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverInfo {
    pub signature: String,
    pub docstring: Option<String>,
    pub origin: Option<String>,
    pub kind: Option<&'static str>,
}

/// One occurrence displayed by Find Usages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub path: PathBuf,
    pub range: TextRange,
    pub line: usize,
    /// Byte offset of the occurrence in `line_text`.
    pub column: usize,
    pub line_text: String,
    pub is_write: bool,
    pub is_definition: bool,
    /// A name-only match whose receiver cannot be resolved unambiguously.
    pub dynamic: bool,
    /// An occurrence in a comment or string literal, not code.
    pub non_code: bool,
}

/// A display node in a type, method, or call hierarchy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyNode {
    pub name: String,
    pub path: PathBuf,
    /// Range to select when navigating (the name token).
    pub range: TextRange,
    pub detail: String,
    pub children: Vec<HierarchyNode>,
}

/// End of the identifier or structured string/package segment replaced by Tab.
/// All consumers use the same byte range; LSP converts it through its UTF index.
pub fn replacement_end(text: &str, offset: usize, segment: bool) -> usize {
    offset
        + text
            .get(offset..)
            .unwrap_or("")
            .find(|character: char| {
                if segment {
                    character.is_whitespace()
                        || matches!(
                            character,
                            '/' | '\\'
                                | '\''
                                | '"'
                                | ','
                                | ';'
                                | ']'
                                | '}'
                                | '='
                                | '>'
                                | '<'
                                | '!'
                                | '~'
                                | '#'
                                | '('
                                | ')'
                        )
                } else {
                    !rustphp_core::is_ident_continue(character)
                }
            })
            .unwrap_or(text.len().saturating_sub(offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_core::TextSize;

    #[test]
    fn editor_results_are_plain_data_in_both_feature_modes() {
        let path = PathBuf::from("/project/example.php");
        let range = TextRange::new(TextSize::new(6), TextSize::new(9));
        let location = Location {
            path: path.clone(),
            range,
            is_stub: false,
        };
        let hover = HoverInfo {
            signature: "run(): void".into(),
            ..HoverInfo::default()
        };
        let usage = Usage {
            path: path.clone(),
            range,
            line: 1,
            column: 6,
            line_text: "<?php run();".into(),
            is_write: false,
            is_definition: false,
            dynamic: false,
            non_code: false,
        };
        let node = HierarchyNode {
            name: "run".into(),
            path,
            range,
            detail: hover.signature.clone(),
            children: Vec::new(),
        };
        assert_eq!(location.range, usage.range);
        assert_eq!(node.detail, hover.signature);
    }

    #[test]
    fn replacement_end_respects_byte_boundaries_and_segments() {
        let text = "éclair/path.php(";
        assert_eq!(replacement_end(text, 2, false), 7);
        assert_eq!(replacement_end(text, 2, true), 7);
        assert_eq!(replacement_end(text, 8, true), 16);
        // A non-boundary offset has no valid suffix, matching the Python helper.
        assert_eq!(replacement_end(text, 1, false), text.len());
        assert_eq!(replacement_end(text, 999, true), 999);
    }

    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_paths_expose_data_and_text_helpers_without_inference() {
        let _location: crate::features::Location = Location {
            path: PathBuf::from("a.php"),
            range: TextRange::empty(TextSize::new(0)),
            is_stub: false,
        };
        let _hover: crate::features::HoverInfo = HoverInfo::default();
        let _usage: Option<crate::usages::Usage> = None;
        let _hierarchy: Option<crate::hierarchy::HierarchyNode> = None;
        assert_eq!(
            crate::basic_completion::replacement_end("foo()", 0, false),
            3
        );
    }

    #[cfg(feature = "python")]
    #[test]
    fn python_public_paths_retain_their_own_query_types() {
        let _location = crate::features::Location {
            path: PathBuf::from("a.py"),
            range: TextRange::empty(TextSize::new(0)),
            is_stub: false,
        };
        let _hover = crate::features::HoverInfo::default();
        let _usage: Option<crate::usages::Usage> = None;
        let _hierarchy: Option<crate::hierarchy::HierarchyNode> = None;
        assert_eq!(
            crate::basic_completion::replacement_end("foo()", 0, false),
            3
        );
    }
}
