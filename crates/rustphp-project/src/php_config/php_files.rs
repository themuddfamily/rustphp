//! Bounded support for PHP-based IDE/tool configuration files. These files
//! remain ordinary PHP: the native PHP parser, navigation and semantic model
//! handle declarations, references and syntax rather than executing configs.
use std::path::Path;

use rustphp_core::Diagnostic;
use rustphp_syntax::php::{self, PhpTokenKind as K};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    RustphpMeta,
    CsFixer,
}

/// Only exact special filenames (or PHP files *inside* the metadata directory)
/// get configuration-specific suggestions. Other PHP files stay ordinary PHP.
pub fn kind(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case(".reference-ide.meta.php")
        || (name.to_ascii_lowercase().ends_with(".php")
            && path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|parent| parent.to_str())
                .is_some_and(|parent| parent.eq_ignore_ascii_case(".reference-ide.meta.php")))
    {
        Some(Kind::RustphpMeta)
    } else if name.eq_ignore_ascii_case(".php-cs-fixer.php")
        || name.eq_ignore_ascii_case(".php-cs-fixer.dist.php")
    {
        Some(Kind::CsFixer)
    } else {
        None
    }
}

/// Syntax diagnostics come from the same lossless PHP parser as regular editor
/// diagnostics; no PHP interpreter or project-local code is run.
pub fn syntax_diagnostics(source: &str, path: &Path) -> Option<Vec<Diagnostic>> {
    kind(path)?;
    Some(php::parse(source).errors().to_vec())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: &'static str,
    pub insert: &'static str,
    pub detail: &'static str,
    pub start: usize,
}

const META_FUNCTIONS: &[(&str, &str)] = &[
    (
        "override",
        "Override the return type of a function or method",
    ),
    ("map", "Map literal arguments to class types in override()"),
    ("type", "Specify the return type in override()"),
    ("elementType", "Specify the element type in override()"),
    ("expectedArguments", "Offer values for a function argument"),
    ("expectedReturnValues", "Declare expected return values"),
    ("registerArgumentsSet", "Name a reusable argument set"),
    ("argumentsSet", "Refer to a registered argument set"),
    ("exitPoint", "Mark a function as terminating control flow"),
];
const FIXER_METHODS: &[(&str, &str)] = &[
    ("setRules", "Configure fixer rules and presets"),
    (
        "setRiskyAllowed",
        "Allow rules that can change code behavior",
    ),
    ("setFinder", "Select files to fix"),
    ("setUsingCache", "Enable or disable the fixer cache"),
    ("setCacheFile", "Set the fixer cache file path"),
    ("setIndent", "Choose the indent string"),
    ("setLineEnding", "Choose the line ending"),
];
const FIXER_RULES: &[(&str, &str)] = &[
    ("@PSR12", "PSR-12 coding standard"),
    ("@PER-CS", "PHP Evolving Recommendation coding style"),
    ("@Symfony", "Symfony rule set"),
    ("@PhpCsFixer", "PHP CS Fixer rule set"),
    (
        "@PHPUnit100Migration:risky",
        "Risky PHPUnit 10 migration rules",
    ),
];

/// The known config receiver, including parenthesized construction and fluent
/// chains. This uses only text before the caret; incomplete PHP still completes.
fn fixer_receiver(before: &str) -> bool {
    let receiver = before
        .trim_end()
        .strip_suffix("?->")
        .or_else(|| before.trim_end().strip_suffix("->"));
    let Some(receiver) = receiver else {
        return false;
    };
    let statement = receiver
        .rsplit([';', '{', '}'])
        .next()
        .unwrap_or(receiver)
        .trim();
    if statement.ends_with("$config") || statement.contains("$config->") {
        return true;
    }
    let statement = statement.to_ascii_lowercase().replace("new \\", "new ");
    let Some(constructor) = statement.rfind("new phpcsfixer\\config") else {
        return false;
    };
    !statement[constructor + "new phpcsfixer\\config".len()..].contains("new ")
        && statement.ends_with(')')
}

/// Configuration-specific proposals only, leaving ordinary PHP completion in
/// charge everywhere else. `offset` and `start` are UTF-8 byte offsets.
pub fn complete(source: &str, path: &Path, offset: usize) -> Vec<Suggestion> {
    let Some(config) = kind(path) else {
        return Vec::new();
    };
    let Some(prefix) = source.get(..offset) else {
        return Vec::new();
    };
    let parsed = php::parse(source);
    let tokens = parsed.tokens();
    let current = tokens.iter().find(|t| {
        usize::from(t.range.start()) <= offset
            && (offset < usize::from(t.range.end())
                || offset == source.len()
                    && offset == usize::from(t.range.end())
                    && matches!(t.kind, K::Comment | K::DocComment | K::InlineHtml))
    });
    // Never offer API names inside a comment, PHPDoc or arbitrary string.
    if current.is_some_and(|t| matches!(t.kind, K::Comment | K::DocComment | K::InlineHtml)) {
        return Vec::new();
    }
    let mut start = prefix
        .char_indices()
        .filter(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
        .map(|(i, c)| i + c.len_utf8())
        .next_back()
        .unwrap_or(0);
    if config == Kind::CsFixer && prefix[..start].ends_with('@') {
        start -= 1;
    }
    let fragment = &prefix[start..];
    let before = prefix[..start].trim_end();
    let previous = tokens.iter().rev().find(|t| {
        usize::from(t.range.end()) <= start
            && !matches!(
                t.kind,
                K::Whitespace | K::Comment | K::DocComment | K::OpenTag
            )
    });
    let member = previous
        .is_some_and(|t| matches!(t.kind, K::ObjectOperator | K::NullsafeObjectOperator))
        || before.ends_with("->");
    let fixer_member = member && fixer_receiver(before);
    let candidates = match config {
        Kind::RustphpMeta
            if !member && current.is_none_or(|t| t.kind != K::ConstantEncapsedString) =>
        {
            META_FUNCTIONS
        }
        Kind::CsFixer
            if fixer_member && current.is_none_or(|t| t.kind != K::ConstantEncapsedString) =>
        {
            FIXER_METHODS
        }
        // Rule presets only inside a quoted array key following setRules(.
        Kind::CsFixer
            if !member
                && (before.ends_with('\'') || before.ends_with('"'))
                && prefix.contains("setRules(") =>
        {
            FIXER_RULES
        }
        _ => return Vec::new(),
    };
    candidates
        .iter()
        .filter(|(name, _)| {
            name.to_ascii_lowercase()
                .starts_with(&fragment.to_ascii_lowercase())
        })
        .map(|&(label, detail)| Suggestion {
            label,
            insert: label,
            detail,
            start,
        })
        .collect()
}

/// Documentation for a configuration API name under the caret. The PHP
/// editor handles other symbols through its normal semantic documentation.
pub fn documentation_at(source: &str, path: &Path, offset: usize) -> Option<String> {
    let candidates = match kind(path)? {
        Kind::RustphpMeta => META_FUNCTIONS,
        Kind::CsFixer => FIXER_METHODS,
    };
    let parsed = php::parse(source);
    let token = parsed
        .tokens()
        .iter()
        .find(|t| usize::from(t.range.start()) <= offset && offset < usize::from(t.range.end()))?;
    if token.kind != K::String {
        return None;
    }
    let (_, detail) = candidates
        .iter()
        .find(|(name, _)| *name == token.text(source))?;
    Some(format!("`{}` — {detail}.", token.text(source)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_exact_config_names_and_meta_directory() {
        for (name, expected) in [
            ("/p/.reference-ide.meta.php", Some(Kind::RustphpMeta)),
            (
                "/p/.reference-ide.meta.php/services.php",
                Some(Kind::RustphpMeta),
            ),
            ("/p/.php-cs-fixer.php", Some(Kind::CsFixer)),
            ("/p/.php-cs-fixer.dist.php", Some(Kind::CsFixer)),
            (".php-cs-fixer.php", Some(Kind::CsFixer)),
            (".php-cs-fixer.dist.php", Some(Kind::CsFixer)),
            (".reference-ide.meta.php/services.php", Some(Kind::RustphpMeta)),
            ("/p/php-cs-fixer.php", None),
            ("/p/index.php", None),
            ("/p/.reference-ide.meta.php/readme.txt", None),
        ] {
            assert_eq!(kind(Path::new(name)), expected, "{name}");
        }
    }

    #[test]
    fn validates_php_without_running_configuration() {
        let valid = "<?php\nnamespace reference-ide_META;\noverride(\\App\\Container::get(0), map(['service' => \\App\\Service::class]));\n";
        assert!(syntax_diagnostics(valid, Path::new(".reference-ide.meta.php"))
            .unwrap()
            .is_empty());
        let fixer = "<?php\n$finder = PhpCsFixer\\Finder::create()->in(__DIR__ . '/src');\nreturn (new PhpCsFixer\\Config())->setRules(['@PSR12' => true])->setFinder($finder);\n";
        assert!(syntax_diagnostics(fixer, Path::new(".php-cs-fixer.php"))
            .unwrap()
            .is_empty());
        let broken = "<?php return (new PhpCsFixer\\Config())->setRules([;";
        assert!(
            !syntax_diagnostics(broken, Path::new(".php-cs-fixer.dist.php"))
                .unwrap()
                .is_empty()
        );
        assert!(syntax_diagnostics(broken, Path::new("index.php")).is_none());
    }

    #[test]
    fn completes_incomplete_config_construction_and_fluent_chains() {
        for source in [
            "<?php\nreturn (new PhpCsFixer\\Config())->set",
            "<?php\nreturn (new \\PhpCsFixer\\Config())->setRules([])->setRisk",
            "<?php $config->setRules([])->setRisk",
        ] {
            let proposals = complete(source, Path::new(".php-cs-fixer.php"), source.len());
            assert!(
                proposals
                    .iter()
                    .any(|item| item.label == "setRules" || item.label == "setRiskyAllowed"),
                "missing config methods for {source:?}: {proposals:?}"
            );
            assert_eq!(
                &source[proposals[0].start..],
                if source.ends_with("setRisk") {
                    "setRisk"
                } else {
                    "set"
                }
            );
        }
        for source in [
            "<?php return (new Other\\Config())->set",
            "<?php $widget->setRisk",
            "<?php // return (new PhpCsFixer\\Config())->set",
            "<?php $message = 'return (new PhpCsFixer\\Config())->set'",
        ] {
            assert!(
                complete(source, Path::new(".php-cs-fixer.php"), source.len()).is_empty(),
                "unexpected config methods for {source:?}"
            );
        }
        let source = "<?php return (new PhpCsFixer\\Config())->set";
        assert!(complete(source, Path::new("index.php"), source.len()).is_empty());
    }

    #[test]
    fn offers_only_contextual_config_proposals() {
        let meta = "<?php namespace reference-ide_META;\nexpectedArg";
        assert!(complete(meta, Path::new(".reference-ide.meta.php"), meta.len())
            .iter()
            .any(|s| s.label == "expectedArguments"));
        let fixer = "<?php $config->setRisk";
        assert_eq!(
            complete(fixer, Path::new(".php-cs-fixer.php"), fixer.len())[0].label,
            "setRiskyAllowed"
        );
        assert!(complete(fixer, Path::new("index.php"), fixer.len()).is_empty());
        assert!(complete("<?php // setRisk", Path::new(".php-cs-fixer.php"), 16).is_empty());
        let documented = "<?php $config->setRiskyAllowed(true);";
        assert!(
            documentation_at(documented, Path::new(".php-cs-fixer.php"), 18)
                .unwrap()
                .contains("Allow rules")
        );
        let rules = "<?php $config->setRules(['@PS";
        let proposals = complete(rules, Path::new(".php-cs-fixer.dist.php"), rules.len());
        assert_eq!(proposals[0].label, "@PSR12");
        assert_eq!(&rules[proposals[0].start..], "@PS");
        assert!(complete("<?php $config->setRules(['@PS", Path::new("index.php"), 29).is_empty());
    }
}
