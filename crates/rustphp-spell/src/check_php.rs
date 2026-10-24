//! [`check_php`]: typos in PHP source, found with the native PHP lexer
//! (`rustphp_syntax::php`). A child of `check`, so it shares the word rules
//! and the [`Checker`].

use rustphp_syntax::php::{tokenize, PhpToken, PhpTokenKind as K};

use super::{blank, mask_escapes, CheckOptions, Checker, Prose, Typo, TypoKind};
use crate::dictionary::Dictionary;

/// PHPDoc tags whose first argument is a type (not prose).
const TYPED_TAGS: &[&str] = &[
    "param",
    "return",
    "var",
    "throws",
    "property",
    "property-read",
    "property-write",
    "method",
    "type",
    "template",
    "template-covariant",
    "extends",
    "implements",
    "use",
    "mixin",
    "see",
    "uses",
    "covers",
    "coversDefaultClass",
    "dataProvider",
    "depends",
    "group",
    "link",
    "since",
    "version",
    "package",
    "subpackage",
    "author",
    "license",
    "copyright",
];

/// Finds the typos in PHP source `text`: in comments and PHPDoc, the literal
/// text of strings (single- and double-quoted, heredoc and nowdoc), and
/// declared names, as selected by `opts`. Declared names are function,
/// method, class, interface, trait, enum and constant names where they are
/// declared, and each variable once (its first occurrence; the `$` is not part
/// of the word). Identifiers are split into words like [`crate::split_identifier`]
/// does (`snake_case`, `camelCase`, `PascalCase`). Inline HTML is not checked.
///
/// Never reported, besides the rules of [`crate::check_text`]: `$variables`
/// mentioned in comments and strings, PHPDoc tags and the types that follow
/// them (`@param array<string, int> $map`), namespaced names (`App\Models`),
/// and `$this` / superglobals.
pub fn check_php(text: &str, dict: &Dictionary, opts: CheckOptions) -> Vec<Typo> {
    let (tokens, _) = tokenize(text);
    let mut checker = Checker::new(dict, opts.min_word_len);
    let significant: Vec<&PhpToken> = tokens.iter().filter(|t| !t.kind.is_trivia()).collect();
    let mut seen_variables = std::collections::HashSet::new();
    for token in &tokens {
        let start = usize::from(token.range.start());
        let token_text = token.text(text);
        match token.kind {
            K::Comment if opts.check_comments => {
                if let Some((content, offset)) = comment_content(token_text) {
                    let masked = mask_php_prose(content, false);
                    checker.check_prose(&masked, start + offset, Prose::Comment, TypoKind::Comment);
                }
            }
            K::DocComment if opts.check_comments => {
                let masked = mask_doc_comment(token_text);
                checker.check_prose(&masked, start, Prose::Comment, TypoKind::Comment);
            }
            K::ConstantEncapsedString if opts.check_strings => {
                let (content, offset, escapes) = quoted_content(token_text);
                let masked = mask_php_prose(content, escapes);
                checker.check_prose(&masked, start + offset, Prose::RawString, TypoKind::String);
            }
            K::EncapsedAndWhitespace if opts.check_strings => {
                let masked = mask_php_prose(token_text, true);
                checker.check_prose(&masked, start, Prose::RawString, TypoKind::String);
            }
            K::Variable if opts.check_identifiers => {
                let name = token_text.trim_start_matches('$');
                if name != "this" && !name.starts_with('_') && seen_variables.insert(name) {
                    checker.check_identifier(
                        name,
                        start + (token_text.len() - name.len()),
                        TypoKind::Identifier,
                        false,
                    );
                }
            }
            _ => {}
        }
    }
    if opts.check_identifiers {
        for index in 0..significant.len() {
            if let Some(name) = declared_name(&significant, index) {
                let start = usize::from(name.range.start());
                checker.check_identifier(name.text(text), start, TypoKind::Identifier, false);
            }
        }
    }
    checker.finish()
}

/// The name token a declaration keyword at `index` introduces.
fn declared_name<'t>(tokens: &[&'t PhpToken], index: usize) -> Option<&'t PhpToken> {
    let next = |at: usize| tokens.get(at).copied();
    match tokens[index].kind {
        K::Function | K::Fn => {
            let mut at = index + 1;
            if next(at).is_some_and(|t| {
                matches!(
                    t.kind,
                    K::AmpersandNotFollowedByVarOrVararg | K::AmpersandFollowedByVarOrVararg
                )
            }) {
                at += 1;
            }
            next(at).filter(|t| t.kind == K::String)
        }
        K::Class | K::Interface | K::Trait | K::Enum => {
            // Not `Foo::class`.
            let after_scope = index > 0 && tokens[index - 1].kind == K::DoubleColon;
            next(index + 1).filter(|t| t.kind == K::String && !after_scope)
        }
        K::Const => {
            // `const NAME = …` or a typed constant `const int NAME = …`: the
            // last name before `=`.
            tokens[index + 1..]
                .iter()
                .take_while(|t| t.kind != K::Eq && t.kind != K::Semicolon)
                .filter(|t| t.kind == K::String)
                .last()
                .copied()
        }
        _ => None,
    }
}

/// The text of a `//`, `#` or `/* */` comment and its offset in the token.
fn comment_content(comment: &str) -> Option<(&str, usize)> {
    if let Some(rest) = comment.strip_prefix("//") {
        return Some((rest, 2));
    }
    if let Some(rest) = comment.strip_prefix("/*") {
        return Some((rest.strip_suffix("*/").unwrap_or(rest), 2));
    }
    let rest = comment.strip_prefix('#')?;
    // `#!/usr/bin/env php`.
    (!rest.starts_with('!')).then_some((rest, 1))
}

/// Contents of a quoted string literal, its offset, and whether escape
/// sequences apply (double quotes) — single quotes only escape `\'` and `\\`.
fn quoted_content(token: &str) -> (&str, usize, bool) {
    let prefix = usize::from(token.starts_with(['b', 'B']));
    let body = &token[prefix..];
    let double = body.starts_with('"');
    let inner = body
        .get(1..body.len().saturating_sub(1).max(1))
        .unwrap_or("");
    (inner, prefix + 1, double)
}

/// `text` with `$variables`, `{$…}` interpolations and (for double-quoted
/// text) escape sequences blanked; byte offsets are kept.
fn mask_php_prose(text: &str, escapes: bool) -> String {
    let mut bytes = text.as_bytes().to_vec();
    if escapes {
        mask_escapes(&mut bytes);
    }
    mask_variables(&mut bytes);
    String::from_utf8(bytes).expect("masking keeps UTF-8 valid")
}

fn mask_variables(b: &mut [u8]) {
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$'
            && b.get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            let end = i
                + 1
                + b[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                    .count();
            blank(b, i..end);
            i = end;
        } else {
            i += 1;
        }
    }
}

/// A PHPDoc comment with its delimiters, leading `*`s, tags, tag types and
/// `$variables` blanked; byte offsets are kept.
fn mask_doc_comment(doc: &str) -> String {
    let mut b = doc.as_bytes().to_vec();
    let n = b.len();
    blank(&mut b, 0..3.min(n));
    if doc.ends_with("*/") && n >= 5 {
        blank(&mut b, n - 2..n);
    }
    let mut start = 0;
    while start < n {
        let end = b[start..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(n, |p| start + p);
        let mut i = start;
        while i < end && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        while i < end && b[i] == b'*' {
            b[i] = b' ';
            i += 1;
        }
        while i < end && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        if i < end && b[i] == b'@' {
            let word_end = i + b[i..end]
                .iter()
                .take_while(|c| !c.is_ascii_whitespace() && **c != b'(')
                .count();
            let tag = String::from_utf8_lossy(&b[i + 1..word_end]).into_owned();
            blank(&mut b, i..word_end);
            let tag = tag
                .trim_start_matches("phpstan-")
                .trim_start_matches("psalm-");
            if TYPED_TAGS.contains(&tag) {
                // The type (or reference) that follows: up to the next
                // whitespace outside `<…>`, `{…}` and `(…)`.
                let mut j = word_end;
                while j < end && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                let mut depth = 0i32;
                let type_start = j;
                while j < end {
                    match b[j] {
                        b'<' | b'{' | b'(' | b'[' => depth += 1,
                        b'>' | b'}' | b')' | b']' => depth -= 1,
                        c if c.is_ascii_whitespace() && depth <= 0 => break,
                        _ => {}
                    }
                    j += 1;
                }
                blank(&mut b, type_start..j);
            }
        }
        start = end + 1;
    }
    mask_variables(&mut b);
    String::from_utf8(b).expect("masking keeps UTF-8 valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typos(text: &str) -> Vec<(String, TypoKind)> {
        check_php(text, &Dictionary::bundled(), CheckOptions::default())
            .into_iter()
            .map(|t| {
                assert_eq!(&text[t.range], t.word, "range of {}", t.word);
                (t.word, t.kind)
            })
            .collect()
    }

    #[test]
    fn comments_phpdoc_and_strings() {
        let src = "<?php\n// Recieve the payload\n# Calcualte totals\n/* Seperate block */\n\
                   /**\n * Fetchs the user.\n *\n * @param array<string, Recieve> $optiosn The optoins\n \
                   * @return \\App\\Modles\\Usr|null\n * @throws Exeption\n */\n\
                   $a = 'Hello wrold';\n$b = \"Goodbye {$name} wrold\\n\";\n\
                   $c = <<<TXT\n  Heredoc speling\n  TXT;\n";
        let found = typos(src);
        let words: Vec<&str> = found.iter().map(|(w, _)| w.as_str()).collect();
        for word in [
            "Recieve",
            "Calcualte",
            "Seperate",
            "Fetchs",
            "optoins",
            "wrold",
            "speling",
        ] {
            assert!(words.contains(&word), "{word} missing in {words:?}");
        }
        // Tags, types, `$variables` and namespaced names are not prose.
        for word in ["optiosn", "Modles", "Usr", "Exeption"] {
            assert!(!words.contains(&word), "{word} reported: {words:?}");
        }
        assert_eq!(words.iter().filter(|w| **w == "Recieve").count(), 1);
        assert!(found
            .iter()
            .any(|(w, k)| w == "wrold" && *k == TypoKind::String));
        assert!(found
            .iter()
            .any(|(w, k)| w == "Calcualte" && *k == TypoKind::Comment));
    }

    #[test]
    fn declared_names_split_and_variables_without_dollar() {
        let src = "<?php\nnamespace App;\n\
                   final class UserRepositry extends BaseRepository {\n\
                   const MAX_RETRIS = 3;\n\
                   public function fetchUsres(int $limitt): array { return array_map('strlen', $this->items); }\n\
                   }\n\
                   function &calcualte_total(): int { $resutl = 1; $resutl++; return $resutl; }\n\
                   enum Statsu: string {}\n\
                   $x = UserRepositry::class;\n\
                   echo str_pad(strtolower(htmlspecialchars($_SERVER['QUERY'])), 10);\n";
        let found = typos(src);
        let words: Vec<&str> = found.iter().map(|(w, _)| w.as_str()).collect();
        for word in [
            "Repositry",
            "RETRIS",
            "Usres",
            "limitt",
            "calcualte",
            "resutl",
            "Statsu",
        ] {
            assert!(words.contains(&word), "{word} missing in {words:?}");
        }
        // Each declaration once: the variable's later uses and `::class` are not.
        assert_eq!(words.iter().filter(|w| **w == "resutl").count(), 1);
        assert_eq!(words.iter().filter(|w| **w == "Repositry").count(), 1);
        // Used PHP API names (`strtolower`, `htmlspecialchars`, `str_pad`) are
        // never reported, and `$` is not part of a reported word.
        assert!(found.iter().all(|(w, _)| !w.starts_with('$')));
        for word in ["strtolower", "htmlspecialchars", "pad", "Base", "SERVER"] {
            assert!(!words.contains(&word), "{word} reported: {words:?}");
        }
        assert!(found.iter().all(|(_, k)| *k == TypoKind::Identifier));
    }

    #[test]
    fn php_api_words_are_known_and_inline_html_is_skipped() {
        let dict = Dictionary::bundled();
        for word in [
            "strlen",
            "preg",
            "mysqli",
            "htmlspecialchars",
            "ucfirst",
            "stdClass",
        ] {
            assert!(dict.contains(word), "{word}");
        }
        let src = "<p>Thsi is markup</p>\n<?php // Uses preg_match, mb_strlen and json_encode.\n";
        assert!(typos(src).is_empty(), "{:?}", typos(src));
        let opts = CheckOptions {
            check_comments: false,
            ..CheckOptions::default()
        };
        assert!(check_php("<?php // Thsi\n", &dict, opts).is_empty());
    }
}
