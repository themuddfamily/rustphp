//! RustPHP IDE — syntax highlighting and color schemes (roadmap §1.1, §2.3).
//!
//! With the opt-in `python` feature, Python keeps lexical coloring on broken
//! code and refines declarations, annotations, decorators and docstrings with
//! the lossless syntax tree.
//! Besides Python, the
//! bundled languages (JSON, YAML, TOML, INI, Markdown, HTML/XML, CSS,
//! JavaScript/TypeScript, shell, reStructuredText, requirements.txt,
//! Dockerfile, SQL) get token-based highlighters; `highlight_for` dispatches
//! by language name.

mod bundled_extra;
mod default_keys;
mod general_keys;
mod php_keys;
mod python_defaults;
mod python_keys;
pub use default_keys::{default_attribute_key, default_attribute_tag, DEFAULT_ATTRIBUTE_KEYS};
pub use general_keys::{general_attribute_key, general_attribute_tag, GENERAL_ATTRIBUTE_KEYS};
pub use php_keys::{
    php_attribute_page, php_attribute_tag, php_background_only, PhpSchemePage,
    PHP_ATTRIBUTE_ALIASES, PHP_ATTRIBUTE_KEYS, PHP_REFERENCE_ATTRIBUTE_KEYS,
};
pub use python_keys::PYTHON_ATTRIBUTE_KEYS;
mod common;
pub use bundled_extra::{
    highlight_csv, highlight_diff, highlight_dockerignore, highlight_ignore, highlight_makefile,
    highlight_properties, highlight_regex,
};
pub mod css;
pub mod dockerfile;
pub mod html;
pub mod ini;
pub mod javascript;
#[cfg(feature = "python")]
pub mod jinja;
pub mod json;
pub mod jsx;
pub mod markdown;
pub mod neon;
pub mod php;
mod php_categories;
mod php_doc;
#[cfg(feature = "python")]
pub mod python;
pub mod requirements;
pub mod rst;
pub mod scheme;
pub mod shell;
pub mod sql;
pub mod template_php;
pub mod toml;
pub mod yaml;

pub use css::highlight_css;
pub use dockerfile::highlight_dockerfile;
pub use html::highlight_html;
pub use ini::highlight_ini;
pub use javascript::highlight_javascript;
#[cfg(feature = "python")]
pub use jinja::highlight_jinja;
/// Python-template compatibility entry point: preserve host HTML coloring
/// without compiling or interpreting the disabled template grammar.
#[cfg(not(feature = "python"))]
pub fn highlight_jinja(source: &str) -> Vec<Span> {
    highlight_html(source)
}
pub use json::highlight_json;
pub use jsx::highlight_jsx;
pub use markdown::highlight_markdown;
pub use neon::highlight_neon;
pub use php::{highlight_php, highlight_php_with_outer};
#[cfg(feature = "python")]
pub use python::{highlight_python, highlight_python_with_parse};
pub use requirements::highlight_requirements;
pub use rst::highlight_rst;
pub use rustphp_core::TextRange;
pub use scheme::{ColorScheme, Rgb, TextStyle};
pub use shell::highlight_shell;
pub use sql::highlight_sql;
pub use template_php::{
    highlight_blade, highlight_blade_with, highlight_latte, highlight_smarty, highlight_twig,
};
pub use toml::highlight_toml;
pub use yaml::highlight_yaml;

/// Semantic category of a highlighted span, mirroring PyCharm's color scheme
/// attribute keys for Python (plus a few shared by the bundled languages).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum HighlightTag {
    Default,
    NestedFunctionDefinition,
    MethodCall,
    PredefinedDefinition,
    PredefinedUsage,
    DocCommentTag,
    InvalidEscapeSequence,
    TypeParameter,
    FStringColon,
    FStringConversion,
    FStringFormatCharacter,
    FStringFormatNumber,
    Keyword,
    SoftKeyword,
    Builtin,
    SelfParameter,
    Decorator,
    FunctionDefinition,
    ClassDefinition,
    FunctionCall,
    Number,
    String,
    Bytes,
    FString,
    /// `{` / `}` delimiting an f-string replacement field.
    FStringBrace,
    EscapeSequence,
    Docstring,
    Comment,
    TodoComment,
    Operator,
    Punctuation,
    Brace,
    Bracket,
    Parenthesis,
    Comma,
    Dot,
    Dunder,
    KeywordArgument,
    Parameter,
    TypeAnnotation,
    LocalVariable,
    Error,
    /// Keys in JSON/YAML/TOML/INI, CSS properties, requirement names, field lists.
    Key,
    /// HTML/XML tag names (with their angle brackets), CSS element selectors.
    Tag,
    /// Markdown / reStructuredText headings, TOML tables, INI sections.
    Heading,
    /// Hyperlinks and link references.
    Link,
    /// Emphasized (italic) markup.
    Emphasis,
    /// Strong (bold) markup.
    Strong,
    /// Shell / Dockerfile / YAML / SQL variables, anchors and parameters.
    Variable,
    /// Semantic highlighting of local variables / parameters (rainbow).
    Rainbow1,
    Rainbow2,
    Rainbow3,
    Rainbow4,
    Rainbow5,
    Rainbow6,
    /// Unused imports and local variables (grayed out instead of underlined).
    Unused,
    /// Uses of deprecated symbols (struck through), `DEPRECATED_ATTRIBUTES`.
    Deprecated,
    /// Unresolved references, `WRONG_REFERENCES_ATTRIBUTES`.
    UnknownSymbol,
    /// Warning-level background overlay (`@internal` usages), `WARNING_ATTRIBUTES`.
    Warning,
    // PHP attributes (rustphp `PHP_*` keys, see [`PHP_ATTRIBUTE_KEYS`]).
    // Each falls back to the generic tag rustphp inherits from.
    PhpKeyword,
    PhpTag,
    PhpVar,
    PhpThis,
    PhpVarVar,
    PhpParameter,
    PhpPredefined,
    PhpIdentifier,
    PhpConstant,
    PhpClass,
    PhpInterface,
    PhpFunction,
    PhpFunctionCall,
    PhpMethodCall,
    PhpStaticMethodCall,
    PhpField,
    PhpStaticField,
    PhpNamedArgument,
    PhpAttribute,
    PhpPrimitiveType,
    PhpString,
    PhpHeredocContent,
    PhpHeredocId,
    PhpExecCommand,
    PhpEscape,
    PhpNumber,
    PhpOperator,
    PhpConcatenation,
    PhpBraces,
    PhpBrackets,
    PhpParentheses,
    PhpComma,
    PhpSemicolon,
    PhpComment,
    PhpDocComment,
    PhpDocTag,
    PhpDocIdentifier,
    PhpBadCharacter,
    PhpScriptingBackground,
    PhpProtectedMethodCall,
    PhpPrivateMethodCall,
    PhpMagicMemberAccess,
    PhpProtectedField,
    PhpPrivateField,
    PhpDocMarkup,
    PhpDocParameter,
    PhpDocVar,
    PhpDocProperty,
    PhpDocTemplateParameter,
    PhpDocMethod,
    PhpAliasReference,
    PhpGotoLabel,
    PhpDqlExpression,
    PhpDqlPlaceholder,
    // Blade and Twig attributes (also in [`PHP_ATTRIBUTE_KEYS`]).
    BladeBadCharacter,
    BladeBackground,
    BladeNoHighlighting,
    BladeDirective,
    BladeEchoBraces,
    BladeComment,
    TwigBadCharacter,
    TwigBrackets,
    TwigIdentifier,
    TwigBackground,
    TwigTagBraces,
    TwigVarBraces,
    TwigTagName,
    TwigKeyword,
    TwigVariable,
    TwigProperty,
    TwigFilter,
    TwigFunction,
    TwigTest,
    TwigString,
    TwigNumber,
    TwigOperator,
    TwigComment,
}

/// A highlighted byte range.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: TextRange,
    pub tag: HighlightTag,
}

/// Dispatches to the highlighter for `language` (case-insensitive name such as
/// `"python"`, `"json"`, `"yaml"`, `"toml"`, `"ini"`, `"markdown"`, `"html"`,
/// `"xml"`, `"css"`, `"javascript"`, `"typescript"`, `"shell"`, `"rst"`,
/// `"requirements"`, `"dockerfile"`, `"sql"`, `"php"` and the other PHP
/// extensions such as `"phtml"`). Unknown names yield no spans.
pub fn highlight_for(language: &str, src: &str) -> Vec<Span> {
    match language.trim().to_ascii_lowercase().as_str() {
        #[cfg(feature = "python")]
        "python" | "py" | "pyi" => highlight_python(src),
        "php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "php8" | "phps" | "inc"
        | "module" | "install" | "theme" | "profile" | "engine" => highlight_php(src),
        "json" | "jsonc" | "json5" | "ipynb" => highlight_json(src),
        "yaml" | "yml" => highlight_yaml(src),
        "toml" => highlight_toml(src),
        "blade" | "blade.php" => highlight_blade(src),
        "twig" | "html.twig" => highlight_twig(src),
        "smarty" | "tpl" => highlight_smarty(src, &rustphp_syntax::smarty::Options::default()),
        "latte" => highlight_latte(src),
        "neon" => highlight_neon(src),
        "ini" | "cfg" | "editorconfig" => highlight_ini(src),
        "properties" => highlight_properties(src),
        "dotenv" | "env" | ".env" => highlight_shell(src),
        "gitignore" | ".gitignore" | "ignore" => highlight_ignore(src),
        "dockerignore" | ".dockerignore" => highlight_dockerignore(src),
        "makefile" | "make" | "gnumakefile" => highlight_makefile(src),
        "regex" | "regexp" => highlight_regex(src),
        "diff" | "patch" => highlight_diff(src),
        "csv" | "tsv" => highlight_csv(src),
        "text" | "plain text" | "plaintext" => Vec::new(),
        "markdown" | "md" => highlight_markdown(src),
        "html" | "htm" | "xml" | "svg" | "xhtml" | "vue" | "svelte" => highlight_html(src),
        "jinja" | "jinja2" | "j2" | "django" | "django-html" | "html+jinja" | "template" => {
            highlight_jinja(src)
        }
        "css" | "scss" | "less" => highlight_css(src),
        "jsx" | "tsx" | "javascriptreact" | "typescriptreact" => highlight_jsx(src),
        "javascript" | "js" | "mjs" | "cjs" | "mts" | "cts" | "typescript" | "ts" => {
            highlight_javascript(src)
        }
        "shell" | "sh" | "bash" | "zsh" | "shell script" => highlight_shell(src),
        "rst" | "restructuredtext" => highlight_rst(src),
        "requirements" | "requirements.txt" | "pip" => highlight_requirements(src),
        "dockerfile" | "docker" => highlight_dockerfile(src),
        "sql" | "sqlite" | "postgresql" | "mysql" => highlight_sql(src),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_by_name() {
        #[cfg(feature = "python")]
        assert!(!highlight_for("Python", "import os\n").is_empty());
        #[cfg(not(feature = "python"))]
        assert!(highlight_for("Python", "import os\n").is_empty());
        assert!(!highlight_for("JSON", "{\"a\": 1}").is_empty());
        assert!(!highlight_for("yaml", "a: 1\n").is_empty());
        assert!(!highlight_for("TypeScript", "const x: number = 1;").is_empty());
        assert!(!highlight_for("Dockerfile", "FROM scratch\n").is_empty());
        assert!(!highlight_for("sql", "SELECT 1;").is_empty());
        for ext in rustphp_syntax::php::PHP_FILE_EXTENSIONS {
            assert!(!highlight_for(ext, "<?php echo 1;").is_empty(), "{ext}");
        }
        assert!(highlight_for("brainfuck", "+++").is_empty());
        assert!(highlight_for("", "x").is_empty());
    }

    #[test]
    fn every_language_handles_empty_and_garbage() {
        let names = [
            "python",
            "php",
            "json",
            "yaml",
            "toml",
            "ini",
            "markdown",
            "html",
            "css",
            "javascript",
            "shell",
            "rst",
            "requirements",
            "dockerfile",
            "dockerignore",
            "sql",
        ];
        let garbage = "\u{0}\u{1}\"'`\\<>{}[]()$#;:=*_~|&@!-\n\t\u{fffd}ü\n";
        for n in names {
            assert!(highlight_for(n, "").is_empty(), "{n} on empty input");
            let spans = highlight_for(n, garbage);
            let mut last = 0u32;
            for s in spans {
                assert!(u32::from(s.range.start()) >= last, "{n}: overlapping spans");
                assert!(usize::from(s.range.end()) <= garbage.len());
                last = u32::from(s.range.end());
            }
        }
    }
}

#[cfg(feature = "python")]
pub mod template_engines;
#[cfg(not(feature = "python"))]
#[path = "template_engines_disabled.rs"]
pub mod template_engines;

#[cfg(test)]
mod php_catalog_tests;
