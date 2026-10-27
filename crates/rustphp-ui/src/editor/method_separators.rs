//! Definition separators for Python and PHP declarations. A separator belongs
//! above the first decorator, attribute, or PHPDoc attached to a declaration,
//! never between them and its header. The renderer may use `depth` for
//! indentation. No separator is useful above physical line zero.

use super::{EditorState, Language};
use rustphp_core::TextSize;
use rustphp_syntax::php;
#[cfg(feature = "python")]
use rustphp_syntax::{ast, ast::AstNode, SyntaxKind};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DefinitionKind {
    Function,
    AsyncFunction,
    Class,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MethodSeparator {
    /// Byte position of the first decorator/header keyword in the document.
    pub offset: TextSize,
    /// Zero-based physical line; map through visible/folded rows when painting.
    pub line: usize,
    /// Number of enclosing class/function definitions (not arbitrary blocks).
    pub depth: usize,
    pub kind: DefinitionKind,
}

/// Get current boundaries without reparsing independently of EditorState.
/// Plain-text and large-file modes deliberately produce no separators.
pub fn boundaries(state: &mut EditorState) -> Vec<MethodSeparator> {
    if state.is_large_file() {
        return Vec::new();
    }
    if state.language == Language::Php {
        return php_boundaries(state);
    }
    #[cfg(feature = "python")]
    if state.language == Language::Python {
        return python_boundaries(state);
    }
    Vec::new()
}

#[cfg(feature = "python")]
fn python_boundaries(state: &mut EditorState) -> Vec<MethodSeparator> {
    // The cheap Parse clone lets Document line mapping borrow independently.
    let parse = state.syntax().clone();
    let mut result = Vec::new();
    for node in parse.syntax_node().descendants() {
        let (kind, keyword) = match node.kind() {
            SyntaxKind::FUNC_DEF => {
                let Some(function) = ast::FuncDef::cast(node.clone()) else {
                    continue;
                };
                // Parser recovery also creates FUNC_DEF for a lone decorator.
                // Require an actual header keyword and name before painting.
                if function.name().is_none() {
                    continue;
                }
                (
                    if function.is_async() {
                        DefinitionKind::AsyncFunction
                    } else {
                        DefinitionKind::Function
                    },
                    SyntaxKind::DEF_KW,
                )
            }
            SyntaxKind::CLASS_DEF => {
                let Some(class) = ast::ClassDef::cast(node.clone()) else {
                    continue;
                };
                if class.name().is_none() {
                    continue;
                }
                (DefinitionKind::Class, SyntaxKind::CLASS_KW)
            }
            _ => continue,
        };
        let direct_tokens: Vec<_> = node
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .collect();
        let Some(header) = direct_tokens.iter().find(|t| t.kind() == keyword) else {
            continue;
        };
        let decorator = node
            .children()
            .find(|n| n.kind() == SyntaxKind::DECORATORS)
            .and_then(|n| {
                n.descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == SyntaxKind::AT)
            });
        let offset = decorator
            .map(|t| t.text_range().start())
            .unwrap_or_else(|| {
                direct_tokens
                    .iter()
                    .find(|t| t.kind() == SyntaxKind::ASYNC_KW)
                    .unwrap_or(header)
                    .text_range()
                    .start()
            });
        let line = state.doc.line_of(offset);
        if line == 0 {
            continue;
        }
        let depth = node
            .ancestors()
            .skip(1)
            .filter(|n| matches!(n.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF))
            .count();
        result.push(MethodSeparator {
            offset,
            line,
            depth,
            kind,
        });
    }
    result.sort_unstable_by_key(|boundary| boundary.offset);
    result.dedup_by_key(|boundary| boundary.line);
    result
}

fn php_boundaries(state: &EditorState) -> Vec<MethodSeparator> {
    use php::ast::{ClassLike, FunctionDecl, MethodDecl, PhpAstNode};
    use php::PhpNodeKind as N;

    let source = state.doc.text();
    let parse = php::parse(&source);
    let mut result = Vec::new();
    for node in parse.syntax_node().descendants() {
        let kind = match node.kind().node() {
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
                if ClassLike::cast(node.clone()).is_some_and(|class| class.name().is_some()) =>
            {
                DefinitionKind::Class
            }
            Some(N::MethodDecl)
                if MethodDecl::cast(node.clone()).is_some_and(|method| method.name().is_some())
                    && node.ancestors().skip(1).any(|ancestor| {
                        ClassLike::cast(ancestor).is_some_and(|class| class.name().is_some())
                    }) =>
            {
                DefinitionKind::Function
            }
            Some(N::FunctionDecl)
                if FunctionDecl::cast(node.clone())
                    .is_some_and(|function| function.name().is_some()) =>
            {
                DefinitionKind::Function
            }
            _ => continue,
        };
        let offset = php::query::doc_comment(&node)
            .map(|doc| doc.text_range().start())
            .unwrap_or_else(|| node.text_range().start());
        let line = state.doc.line_of(offset);
        if line == 0 {
            continue;
        }
        let depth = node
            .ancestors()
            .skip(1)
            .filter(|ancestor| {
                matches!(
                    ancestor.kind().node(),
                    Some(
                        N::ClassDecl
                            | N::InterfaceDecl
                            | N::TraitDecl
                            | N::EnumDecl
                            | N::FunctionDecl
                            | N::MethodDecl
                    )
                )
            })
            .count();
        result.push(MethodSeparator {
            offset,
            line,
            depth,
            kind,
        });
    }
    result.sort_unstable_by_key(|boundary| boundary.offset);
    result.dedup_by_key(|boundary| boundary.line);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "python")]
    use rustphp_text::{Edit, EditGroup, TextRange};

    #[cfg(feature = "python")]
    fn state(source: &str) -> EditorState {
        EditorState::from_text(source, Language::Python)
    }

    #[cfg(feature = "python")]
    #[test]
    fn genuine_sync_async_class_and_nested_definitions_have_ordered_boundaries() {
        let mut editor = state(
            "# module\ndef outer():\n    def inner(): pass\nclass Example:\n    async def method(self): pass\nasync def later(): pass\n",
        );
        let got = boundaries(&mut editor);
        assert_eq!(
            got.iter()
                .map(|b| (b.line, b.depth, b.kind))
                .collect::<Vec<_>>(),
            vec![
                (1, 0, DefinitionKind::Function),
                (2, 1, DefinitionKind::Function),
                (3, 0, DefinitionKind::Class),
                (4, 1, DefinitionKind::AsyncFunction),
                (5, 0, DefinitionKind::AsyncFunction),
            ]
        );
        assert!(editor
            .doc
            .slice(TextRange::new(
                got[4].offset,
                got[4].offset + TextSize::new(5)
            ))
            .starts_with("async"));
    }

    #[cfg(feature = "python")]
    #[test]
    fn multiline_decorators_attach_to_one_boundary_above_the_first_at() {
        let mut editor = state(
            "# module\n@decorate(\n    value=1,\n)\n@other\nasync def method(): pass\n\n@register\nclass Example: pass\n",
        );
        let got = boundaries(&mut editor);
        assert_eq!(
            got.iter().map(|b| (b.line, b.kind)).collect::<Vec<_>>(),
            vec![
                (1, DefinitionKind::AsyncFunction),
                (7, DefinitionKind::Class)
            ]
        );
        for boundary in got {
            assert_eq!(editor.doc.char_at(boundary.offset), Some('@'));
        }
    }

    #[cfg(feature = "python")]
    #[test]
    fn comments_strings_lambdas_and_dangling_decorators_are_not_headers() {
        let mut editor = state(
            "# def false():\ntext = '''\ndef fake(): pass\nclass Fake: pass\n'''\nfn = lambda x: x\n@dangling\n",
        );
        assert!(boundaries(&mut editor).is_empty());
    }

    #[cfg(feature = "python")]
    #[test]
    fn cached_parse_refreshes_after_real_edit_undo_and_redo() {
        let mut editor = state("# π🙂\nvalue = 1\n");
        assert!(boundaries(&mut editor).is_empty());
        let start = editor.doc.line_range(1).start();
        let selections = editor.selections();
        editor
            .doc
            .edit(
                vec![Edit::replace(
                    TextRange::new(start, editor.doc.len()),
                    "def changed(): pass\n",
                )],
                &selections,
                &selections,
                EditGroup::Separate,
                None,
            )
            .unwrap();
        let after = boundaries(&mut editor);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].offset, start);
        assert_eq!(after[0].line, 1);
        assert!(editor.undo());
        assert!(boundaries(&mut editor).is_empty());
        assert!(editor.redo());
        assert_eq!(boundaries(&mut editor), after);
    }

    #[cfg(feature = "python")]
    #[test]
    fn partial_named_definition_is_visible_but_file_start_has_no_separator() {
        let mut editor = state("def first(): pass\n\ndef typed(");
        let got = boundaries(&mut editor);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].line, 2);
        assert_eq!(got[0].kind, DefinitionKind::Function);
    }

    #[test]
    fn php_class_trait_and_enum_methods_attach_to_phpdoc_not_strings() {
        let source = "<p>class Fake { function ignored() {} }</p>\n<?php\n/** class docs */\nclass Example {\n    /** method docs */\n    #[A]\n    public function run(): void {}\n    public function next(): void {}\n}\ntrait UsesThings {\n    public function traitMethod(): void {}\n}\nenum Kind {\n    case One;\n    public function label(): string { return 'function fake() {}'; }\n}\n";
        let mut editor = EditorState::from_text(source, Language::Php);
        let got = boundaries(&mut editor);
        assert_eq!(
            got.iter()
                .map(|separator| (separator.line, separator.depth, separator.kind))
                .collect::<Vec<_>>(),
            vec![
                (2, 0, DefinitionKind::Class),
                (4, 1, DefinitionKind::Function),
                (7, 1, DefinitionKind::Function),
                (9, 0, DefinitionKind::Class),
                (10, 1, DefinitionKind::Function),
                (12, 0, DefinitionKind::Class),
                (14, 1, DefinitionKind::Function),
            ]
        );
        assert_eq!(editor.doc.char_at(got[0].offset), Some('/'));
        assert_eq!(editor.doc.char_at(got[1].offset), Some('/'));
    }

    #[test]
    fn php_boundaries_refresh_on_editor_text_replacement_without_false_headers() {
        let mut editor = EditorState::from_text(
            "<?php\n// class Fake {}\n$text = 'function ghost() {}';\n",
            Language::Php,
        );
        assert!(boundaries(&mut editor).is_empty());
        editor.doc.reset("<?php\n// class Fake {}\nclass Real {}\n");
        let got = boundaries(&mut editor);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].line, got[0].kind), (2, DefinitionKind::Class));
        editor.doc.reset("<?php\n// class Fake {}\n");
        assert!(boundaries(&mut editor).is_empty());
    }

    #[test]
    fn unsupported_languages_and_large_files_exclude_boundaries() {
        let mut editor =
            EditorState::from_text("# header\ndef fake(): pass\n", Language::PlainText);
        assert!(boundaries(&mut editor).is_empty());
        let text = format!(
            "<?php\n// {}\nclass Real {{}}\n",
            "x".repeat(EditorState::LARGE_FILE_BYTES)
        );
        let mut editor = EditorState::from_text(&text, Language::Php);
        assert!(editor.is_large_file());
        assert!(boundaries(&mut editor).is_empty());
    }
}
