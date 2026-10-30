//! Native PHP highlighting encoded with the server's shared semantic legend.

use lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use rustphp_core::TextRange;
use rustphp_highlight::HighlightTag as T;
use serde_json::{json, Value};

use crate::line_index::{Encoding, LineIndex};

// Keep indices aligned with the existing Python server legend, so mixed
// workspaces use one legend for both native engines.
const TYPES: &[&str] = &[
    "namespace",
    "class",
    "function",
    "method",
    "parameter",
    "variable",
    "property",
    "decorator",
    "keyword",
    "comment",
    "string",
    "number",
    "operator",
    "selfParameter",
    "typeParameter",
];
const MODIFIERS: &[&str] = &[
    "declaration",
    "definition",
    "readonly",
    "documentation",
    "defaultLibrary",
    "async",
    "static",
];

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TYPES.iter().map(|t| SemanticTokenType::new(t)).collect(),
        token_modifiers: MODIFIERS
            .iter()
            .map(|m| SemanticTokenModifier::new(m))
            .collect(),
    }
}

#[derive(Clone, Default)]
pub struct Options {
    pub token_types: Option<Vec<String>>,
    pub token_modifiers: Option<Vec<String>>,
    pub hints: bool,
    pub parameters: bool,
    pub types: bool,
}

impl Options {
    pub fn new(
        client: &lsp_types::ClientCapabilities,
        settings: &rustphp_settings::Settings,
    ) -> Self {
        let semantic = client
            .text_document
            .as_ref()
            .and_then(|td| td.semantic_tokens.as_ref());
        Self {
            token_types: semantic.map(|s| {
                s.token_types
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect()
            }),
            token_modifiers: semantic.map(|s| {
                s.token_modifiers
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect()
            }),
            hints: settings.editor.show_inlay_hints,
            parameters: settings.editor.inlay_parameter_hints,
            types: settings.editor.inlay_type_hints,
        }
    }
}

pub fn tokens(
    index: &LineIndex,
    enc: Encoding,
    requested: Option<TextRange>,
    options: &Options,
) -> Value {
    let mut tokens = Vec::new();
    for span in rustphp_highlight::highlight_php(index.text()) {
        let (ty, modifiers) = match span.tag {
            T::PhpKeyword | T::PhpTag => (8, 0),
            T::PhpClass | T::PhpInterface => (1, 0),
            T::PhpFunction => (2, 3),
            T::PhpFunctionCall => (2, 0),
            T::PhpMethodCall
            | T::PhpProtectedMethodCall
            | T::PhpPrivateMethodCall
            | T::PhpMagicMemberAccess => (3, 0),
            T::PhpStaticMethodCall => (3, 1 << 6),
            T::PhpParameter | T::PhpNamedArgument => (4, 0),
            T::PhpVar | T::PhpVarVar => (5, 0),
            T::PhpThis => (5, 1 << 4),
            T::PhpPredefined => (5, 1 << 4),
            T::PhpConstant => (5, 1 << 2),
            T::PhpField | T::PhpProtectedField | T::PhpPrivateField => (6, 0),
            T::PhpStaticField => (6, 1 << 6),
            T::PhpAttribute => (7, 0),
            T::PhpPrimitiveType | T::PhpAliasReference => (1, 0),
            T::PhpDocIdentifier | T::PhpDocTemplateParameter => (1, 1 << 3),
            T::PhpDocParameter | T::PhpDocVar => (4, 1 << 3),
            T::PhpDocProperty => (6, 1 << 3),
            T::PhpDocMethod => (3, 1 << 3),
            T::PhpGotoLabel => (5, 0),
            T::PhpDqlPlaceholder => (4, 0),
            T::PhpComment => (9, 0),
            T::PhpDocComment | T::PhpDocTag | T::PhpDocMarkup => (9, 1 << 3),
            T::PhpString
            | T::PhpHeredocContent
            | T::PhpHeredocId
            | T::PhpExecCommand
            | T::PhpEscape => (10, 0),
            T::PhpNumber => (11, 0),
            T::PhpOperator | T::PhpConcatenation => (12, 0),
            _ => continue,
        };
        if options
            .token_types
            .as_ref()
            .is_some_and(|supported| !supported.iter().any(|t| t.as_str() == TYPES[ty]))
        {
            continue;
        }
        let modifiers = MODIFIERS
            .iter()
            .enumerate()
            .fold(modifiers, |bits, (i, name)| {
                if options
                    .token_modifiers
                    .as_ref()
                    .is_some_and(|supported| !supported.iter().any(|m| m.as_str() == *name))
                {
                    bits & !(1 << i)
                } else {
                    bits
                }
            });
        let range = match requested {
            Some(requested) => match span.range.intersect(requested) {
                Some(r) if !r.is_empty() => r,
                _ => continue,
            },
            None => span.range,
        };
        let start_line = index.position(range.start(), enc).line;
        let end_line = index.position(range.end(), enc).line;
        // The safe wire representation works for clients without multiline or
        // overlapping token support, including CRLF and astral characters.
        for line in start_line..=end_line {
            let Some(line_range) = index.line_range(line as usize) else {
                continue;
            };
            let start = range.start().max(line_range.start());
            let end = range.end().min(line_range.end());
            if end <= start {
                continue;
            }
            let position = index.position(start, enc);
            let length = index.position(end, enc).character - position.character;
            tokens.push((
                position.line,
                position.character,
                length,
                ty as u32,
                modifiers,
            ));
        }
    }
    tokens.sort_unstable();
    let (mut previous_line, mut previous_start) = (0, 0);
    let mut data = Vec::with_capacity(tokens.len() * 5);
    for (line, start, length, ty, modifiers) in tokens {
        let delta_line = line - previous_line;
        data.extend([
            delta_line,
            if delta_line == 0 {
                start - previous_start
            } else {
                start
            },
            length,
            ty,
            modifiers,
        ]);
        (previous_line, previous_start) = (line, start);
    }
    json!({"data": data})
}
