//! Grammars bundled with RustPHP (roadmap §2.1 "TextMate PHP grammar
//! fallback"): PHP, Blade and Twig, with the HTML, CSS and JavaScript
//! grammars they embed, so templates highlight without any bundle being
//! configured. The files under `grammars/` are unmodified upstream copies;
//! provenance and licences are in `grammars/NOTICE.txt`.
//!
//! The grammars live in their own [`Registry`] (parsed on first use), apart
//! from the user's bundles: callers try the configured grammars first and
//! fall back to these.

use std::sync::{Arc, OnceLock};

use crate::grammar::Grammar;
use crate::raw::RawGrammar;
use crate::registry::Registry;

/// A language the bundled grammars highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledLanguage {
    /// Display name (`PHP`).
    pub name: &'static str,
    /// The root grammar's scope name.
    pub scope_name: &'static str,
    /// File extensions without the leading dot, lower case; multi-part ones
    /// (`blade.php`) beat their tails (`php`).
    pub extensions: &'static [&'static str],
}

/// PHP files are HTML documents with `<?php … ?>` blocks.
pub const PHP: BundledLanguage = BundledLanguage {
    name: "PHP",
    scope_name: "text.html.php",
    extensions: &[
        "php", "phtml", "php3", "php4", "php5", "php7", "php8", "phps", "phpt", "ctp",
    ],
};

/// Laravel Blade templates.
pub const BLADE: BundledLanguage = BundledLanguage {
    name: "Blade",
    scope_name: "text.html.php.blade",
    extensions: &["blade.php"],
};

/// Twig templates.
pub const TWIG: BundledLanguage = BundledLanguage {
    name: "Twig",
    scope_name: "text.html.twig",
    extensions: &["twig", "html.twig"],
};

/// Every bundled language.
pub const LANGUAGES: [BundledLanguage; 3] = [PHP, BLADE, TWIG];

/// The vendored grammar documents (file name, contents).
const SOURCES: [(&str, &str); 8] = [
    (
        "php-html.tmLanguage.json",
        include_str!("../grammars/php-html.tmLanguage.json"),
    ),
    (
        "php.tmLanguage.json",
        include_str!("../grammars/php.tmLanguage.json"),
    ),
    (
        "blade.tmLanguage.json",
        include_str!("../grammars/blade.tmLanguage.json"),
    ),
    (
        "twig.tmLanguage",
        include_str!("../grammars/twig.tmLanguage"),
    ),
    (
        "html.tmLanguage.json",
        include_str!("../grammars/html.tmLanguage.json"),
    ),
    (
        "html-derivative.tmLanguage.json",
        include_str!("../grammars/html-derivative.tmLanguage.json"),
    ),
    (
        "css.tmLanguage.json",
        include_str!("../grammars/css.tmLanguage.json"),
    ),
    (
        "JavaScript.tmLanguage.json",
        include_str!("../grammars/JavaScript.tmLanguage.json"),
    ),
];

/// The registry of bundled grammars, parsed on first use (from any thread;
/// later callers wait for the first). Grammars are chosen by
/// [`language_for_file_name`] / [`language_for_first_line`] only: their own
/// `fileTypes` / `firstLineMatch` are dropped (Twig's would claim every
/// extension-less file starting with `<!DOCTYPE`).
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::new();
        for (file, src) in SOURCES {
            match RawGrammar::parse(src) {
                Ok(mut raw) => {
                    raw.file_types.clear();
                    raw.first_line_match = None;
                    registry.add(raw);
                }
                // Only a broken vendored file could get here (tested).
                Err(e) => log::warn!("bundled TextMate grammar {file}: {e}"),
            }
        }
        registry
    })
}

/// The bundled language for a file name, by its longest matching extension
/// (case-insensitive): `view.blade.php` is Blade, `index.php` PHP.
pub fn language_for_file_name(file_name: &str) -> Option<BundledLanguage> {
    match_file_name(file_name).map(|(language, _)| language)
}

/// Like [`language_for_file_name`], also returning the matched extension
/// (`blade.php`), for weighing against other file associations.
pub fn match_file_name(file_name: &str) -> Option<(BundledLanguage, &'static str)> {
    let file_name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let lower = file_name.to_lowercase();
    LANGUAGES
        .iter()
        .flat_map(|lang| lang.extensions.iter().map(move |ext| (lang, *ext)))
        .filter(|(_, ext)| {
            lower
                .strip_suffix(ext)
                .is_some_and(|stem| stem.len() > 1 && stem.ends_with('.'))
        })
        .max_by_key(|(_, ext)| ext.len())
        .map(|(lang, ext)| (*lang, ext))
}

/// The bundled language for an extension-less file by its first line: a
/// `php` shebang (`#!/usr/bin/env php`, as in Laravel's `artisan`) or an
/// opening `<?php` tag.
pub fn language_for_first_line(line: &str) -> Option<BundledLanguage> {
    let line = line.trim_start_matches('\u{feff}');
    let lower = line.trim_end().to_ascii_lowercase();
    let shebang = lower.strip_prefix("#!").is_some_and(|rest| {
        rest.split(|c: char| c.is_whitespace() || c == '/')
            .any(|word| word.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') == "php")
    });
    (shebang || lower.starts_with("<?php")).then_some(PHP)
}

/// The linked grammar of a bundled language (cached by the registry).
pub fn grammar(language: BundledLanguage) -> Option<Arc<Grammar>> {
    registry().grammar(language.scope_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_vendored_grammar_parses() {
        let registry = registry();
        for scope in [
            "text.html.php",
            "source.php",
            "text.html.php.blade",
            "text.html.twig",
            "text.html.basic",
            "text.html.derivative",
            "source.css",
            "source.js",
        ] {
            assert!(registry.contains(scope), "{scope}");
        }
        assert_eq!(registry.scope_names().len(), SOURCES.len());
    }

    #[test]
    fn file_names_pick_the_longest_extension() {
        assert_eq!(language_for_file_name("index.php"), Some(PHP));
        assert_eq!(language_for_file_name("a/b/View.PHTML"), Some(PHP));
        assert_eq!(language_for_file_name("welcome.blade.php"), Some(BLADE));
        assert_eq!(
            language_for_file_name("resources\\views\\x.BLADE.php"),
            Some(BLADE)
        );
        assert_eq!(language_for_file_name("base.html.twig"), Some(TWIG));
        assert_eq!(language_for_file_name("x.twig"), Some(TWIG));
        assert_eq!(match_file_name("v.blade.php"), Some((BLADE, "blade.php")));
        // `.blade.php` alone is a hidden PHP file, not a Blade template.
        assert_eq!(language_for_file_name(".blade.php"), Some(PHP));
        assert_eq!(language_for_file_name("php"), None);
        assert_eq!(language_for_file_name(".php"), None);
        assert_eq!(language_for_file_name("notes.txt"), None);
        assert_eq!(language_for_file_name("x.phpx"), None);
    }

    #[test]
    fn first_lines() {
        assert_eq!(language_for_first_line("#!/usr/bin/env php"), Some(PHP));
        assert_eq!(language_for_first_line("#!/usr/bin/php8.3 -q"), Some(PHP));
        assert_eq!(language_for_first_line("<?php\n"), Some(PHP));
        assert_eq!(
            language_for_first_line("\u{feff}<?PHP declare(strict_types=1);"),
            Some(PHP)
        );
        assert_eq!(language_for_first_line("#!/usr/bin/env python3"), None);
        assert_eq!(language_for_first_line("#!/bin/sh phpunit"), None);
        assert_eq!(language_for_first_line("<!DOCTYPE html>"), None);
        assert_eq!(language_for_first_line("{{ title }}"), None);
    }
}
