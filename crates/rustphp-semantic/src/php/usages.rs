//! Code Vision usage counts for PHP: the classes, functions and methods a
//! file declares and how often other code names them, counted from tokens
//! (class names anywhere; methods after `->`, `?->` or `::`; functions as
//! calls). Fast enough to scan the project's own files in the background.

use std::path::{Path, PathBuf};

use rustphp_core::TextRange;
use rustphp_syntax::php::{parse, tokenize, PhpNodeKind as N, PhpToken, PhpTokenKind as T};

/// What a declaration is.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DeclKind {
    Class,
    Method,
    Function,
}

/// A declaration of the file with its name range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared {
    pub kind: DeclKind,
    pub name: String,
    pub range: TextRange,
    /// The whole declaration.
    pub declaration: TextRange,
}

/// The classes, interfaces, traits, enums, functions and methods of `text`.
pub fn declarations(text: &str) -> Vec<Declared> {
    let root = parse(text).syntax_node();
    let mut out = Vec::new();
    for node in root.descendants() {
        let kind = match node.kind().node() {
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => DeclKind::Class,
            Some(N::MethodDecl) => DeclKind::Method,
            Some(N::FunctionDecl) => DeclKind::Function,
            _ => continue,
        };
        let Some(ident) = node
            .children()
            .find(|c| c.kind().node() == Some(N::Identifier))
        else {
            continue;
        };
        let Some(name) = ident.first_token() else {
            continue;
        };
        out.push(Declared {
            kind,
            name: name.text().to_string(),
            range: name.text_range(),
            declaration: node.text_range(),
        });
    }
    out
}

fn significant(tokens: &[PhpToken]) -> Vec<&PhpToken> {
    tokens.iter().filter(|t| !t.kind.is_trivia()).collect()
}

fn last_segment(text: &str) -> &str {
    text.rsplit('\\').next().unwrap_or(text)
}

/// The references to `decl` (of `own`) in `text` (of `path`).
pub fn find_in(decl: &Declared, own: &Path, path: &Path, text: &str) -> Vec<TextRange> {
    let mut out = Vec::new();
    scan(std::slice::from_ref(decl), own, path, text, |_, range| {
        out.push(range)
    });
    out
}

/// Adds the references in `text` (of `path`) to `counts` (parallel to `decls`
/// of `own`; the declarations themselves are not counted).
pub fn count_in(decls: &[Declared], own: &Path, path: &Path, text: &str, counts: &mut [usize]) {
    scan(decls, own, path, text, |i, _| counts[i] += 1);
}

fn scan(
    decls: &[Declared],
    own: &Path,
    path: &Path,
    text: &str,
    mut hit_at: impl FnMut(usize, TextRange),
) {
    let (tokens, _) = tokenize(text);
    let sig = significant(&tokens);
    let same_file = own == path;
    for (i, t) in sig.iter().enumerate() {
        if !matches!(t.kind, T::String | T::NameQualified | T::NameFullyQualified) {
            continue;
        }
        let word = last_segment(&text[t.range]);
        let prev = i.checked_sub(1).map(|j| sig[j].kind);
        let next = sig.get(i + 1).map(|n| n.kind);
        for (index, d) in decls.iter().enumerate() {
            if same_file && d.range == t.range {
                continue;
            }
            let hit = match d.kind {
                DeclKind::Class => {
                    word.eq_ignore_ascii_case(&d.name)
                        && !matches!(
                            prev,
                            Some(
                                T::ObjectOperator
                                    | T::NullsafeObjectOperator
                                    | T::Function
                                    | T::Const
                            )
                        )
                        && next != Some(T::LParen)
                        || word.eq_ignore_ascii_case(&d.name) && matches!(prev, Some(T::New))
                }
                DeclKind::Method => {
                    word.eq_ignore_ascii_case(&d.name)
                        && matches!(
                            prev,
                            Some(T::ObjectOperator | T::NullsafeObjectOperator | T::DoubleColon)
                        )
                }
                DeclKind::Function => {
                    word.eq_ignore_ascii_case(&d.name)
                        && next == Some(T::LParen)
                        && !matches!(
                            prev,
                            Some(
                                T::ObjectOperator
                                    | T::NullsafeObjectOperator
                                    | T::DoubleColon
                                    | T::Function
                                    | T::New
                            )
                        )
                }
            };
            if hit {
                hit_at(index, t.range);
            }
        }
    }
}

/// Usage counts of the declarations of `own` over `files`.
pub fn count_usages(decls: &[Declared], own: &Path, files: &[(PathBuf, String)]) -> Vec<usize> {
    let mut counts = vec![0; decls.len()];
    for (path, text) in files {
        count_in(decls, own, path, text, &mut counts);
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_classes_methods_and_functions() {
        let own = "<?php\nnamespace App;\nclass User {\n    public function save() {}\n    public static function find($id) {}\n}\nfunction helper() {}\n$u = new User();\n$u->save();\n";
        let other = "<?php\nuse App\\User;\nfunction f(User $u): User { $u->save(); User::find(1); helper(); $u->save; return $u; }\nclass Other { public function save() {} }\n";
        let decls = declarations(own);
        assert_eq!(
            decls
                .iter()
                .map(|d| (d.kind, d.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (DeclKind::Class, "User"),
                (DeclKind::Method, "save"),
                (DeclKind::Method, "find"),
                (DeclKind::Function, "helper"),
            ]
        );
        let files = vec![
            (PathBuf::from("/p/User.php"), own.to_string()),
            (PathBuf::from("/p/f.php"), other.to_string()),
        ];
        let counts = count_usages(&decls, Path::new("/p/User.php"), &files);
        // User: `new User`, the `use`, two type hints, `User::`; save: two
        // calls and a fetch; find and helper: one call each.
        assert_eq!(counts, vec![5, 3, 1, 1]);
    }
}
