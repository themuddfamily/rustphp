//! PHPDoc type-slot references. Keep byte positions while excluding prose,
//! method/parameter names and default expressions from the mention index.
use super::Scope;
use crate::php::extract::PhpDocTypeRef;
use rustphp_syntax::php::PhpSyntaxToken;

fn plain_tag(tag: &str) -> &str {
    let tag = tag.strip_prefix('@').unwrap_or(tag);
    tag.strip_prefix("phpstan-")
        .or_else(|| tag.strip_prefix("psalm-"))
        .unwrap_or(tag)
}

fn is_template(tag: &str) -> bool {
    matches!(
        plain_tag(tag),
        "template" | "template-covariant" | "template-contravariant"
    )
}

/// Strip comment decoration with spaces of the same byte width. Continuation
/// lines can then be parsed without losing offsets in the original document.
fn normalized(doc: &str) -> String {
    let mut bytes = doc.as_bytes().to_vec();
    if bytes.starts_with(b"/**") {
        bytes[..3].fill(b' ');
    }
    if bytes.ends_with(b"*/") {
        let n = bytes.len();
        bytes[n - 2..].fill(b' ');
    }
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let body = line.trim_start_matches([' ', '\t']);
        if body.starts_with('*') {
            bytes[offset + line.len() - body.len()] = b' ';
        }
        offset += line.len();
    }
    String::from_utf8(bytes).expect("only ASCII comment decoration was replaced")
}

pub(super) fn template_names(doc: &str) -> Vec<String> {
    normalized(doc)
        .lines()
        .filter_map(|line| {
            let (tag, body) = line.trim_start().split_once(char::is_whitespace)?;
            if is_template(tag) {
                body.split_whitespace().next().map(str::to_owned)
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn doc_type_refs(token: &PhpSyntaxToken, scope: &Scope) -> Vec<PhpDocTypeRef> {
    let doc = normalized(token.text());
    let mut tags = Vec::new();
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let line_body = line.trim_start();
        if line_body.starts_with('@') {
            tags.push(offset + line.len() - line_body.len());
        }
        offset += line.len();
    }
    let mut templates: Vec<_> = tags
        .iter()
        .filter_map(|&at| {
            let (tag, body) = doc[at..].split_once(char::is_whitespace)?;
            is_template(tag)
                .then(|| body.split_whitespace().next())
                .flatten()
        })
        .collect();
    templates.extend(scope.templates.iter().map(String::as_str));
    let mut refs = Vec::new();
    for (i, &at) in tags.iter().enumerate() {
        let chunk = &doc[at..tags.get(i + 1).copied().unwrap_or(doc.len())];
        let Some((tag, body)) = chunk.split_once(char::is_whitespace) else {
            continue;
        };
        let body = body.trim_start();
        let base = u32::from(token.text_range().start()) + (at + chunk.len() - body.len()) as u32;
        if is_template(tag) {
            let Some((_, rest)) = body.split_once(char::is_whitespace) else {
                continue;
            };
            let rest = rest.trim_start();
            let Some((keyword, bound)) = rest.split_once(char::is_whitespace) else {
                continue;
            };
            if matches!(keyword, "of" | "as") {
                let bound = bound.trim_start();
                let ty = type_prefix(bound);
                collect(
                    ty,
                    base + (body.len() - bound.len()) as u32,
                    scope,
                    &templates,
                    &mut refs,
                );
            }
            if let Some(equal) = separators(rest, '=').first() {
                let default = rest[equal + 1..].trim_start();
                collect(
                    type_prefix(default),
                    base + (body.len() - default.len()) as u32,
                    scope,
                    &templates,
                    &mut refs,
                );
            }
        } else if plain_tag(tag) == "method" {
            method_refs(body, base, scope, &templates, &mut refs);
        } else if matches!(
            plain_tag(tag),
            "param"
                | "return"
                | "var"
                | "throws"
                | "mixin"
                | "extends"
                | "implements"
                | "use"
                | "property"
                | "property-read"
                | "property-write"
        ) {
            collect(type_prefix(body), base, scope, &templates, &mut refs);
        }
    }
    refs
}

/// The first type, allowing nested shapes/callables and whitespace around unions.
fn type_prefix(text: &str) -> &str {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth = depth.saturating_sub(1),
            '$' | '=' if depth == 0 => return &text[..i],
            c if c.is_whitespace() && depth == 0 => {
                let next = text[i..].trim_start();
                let previous = text[..i].trim_end();
                // Callable return types live after their parameter parentheses,
                // at depth zero: whitespace on either side of `:` is still
                // inside the type, not the start of a parameter name/prose.
                let after_callable_colon = previous
                    .strip_suffix(':')
                    .is_some_and(|head| head.trim_end().ends_with(')'));
                let before_callable_colon =
                    previous.ends_with(')') && next.starts_with(':') && !next.starts_with("::");
                if !next.starts_with(['|', '&'])
                    && !previous.ends_with(['|', '&'])
                    && !after_callable_colon
                    && !before_callable_colon
                {
                    return &text[..i];
                }
            }
            _ => {}
        }
    }
    text
}

/// Top-level separators with nested generic/shape/callable and quoted defaults.
fn separators(text: &str, separator: char) -> Vec<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut found = Vec::new();
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c == separator && depth == 0 {
            found.push(i);
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    found
}

fn method_refs(
    body: &str,
    base: u32,
    scope: &Scope,
    templates: &[&str],
    out: &mut Vec<PhpDocTypeRef>,
) {
    let rest = body
        .strip_prefix("static")
        .filter(|r| r.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or(body);
    // A callable return type may itself have parentheses. Find the method's
    // opening parenthesis, rather than taking the first parenthesis blindly.
    for open in separators(rest, '(') {
        let head = rest[..open].trim_end();
        let name_start = head
            .char_indices()
            .rfind(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let name = &head[name_start..];
        if name.is_empty() || matches!(name.to_ascii_lowercase().as_str(), "callable" | "closure") {
            continue;
        }
        let mut depth = 1usize;
        let mut close = None;
        let mut quote = None;
        let mut escaped = false;
        for (i, c) in rest[open + 1..].char_indices() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + 1 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else { return };
        let rest_base = base + (body.len() - rest.len()) as u32;
        collect(
            head[..name_start].trim_end(),
            rest_base,
            scope,
            templates,
            out,
        );
        let params = &rest[open + 1..close];
        let mut start = 0;
        for end in separators(params, ',')
            .into_iter()
            .chain(std::iter::once(params.len()))
        {
            let param = &params[start..end];
            let ty = param.trim_start();
            collect(
                type_prefix(ty),
                rest_base + (open + 1 + start + param.len() - ty.len()) as u32,
                scope,
                templates,
                out,
            );
            start = end + 1;
        }
        return;
    }
}

fn collect(ty: &str, base: u32, scope: &Scope, templates: &[&str], refs: &mut Vec<PhpDocTypeRef>) {
    let bytes = ty.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if !(bytes[i].is_ascii_alphabetic() || matches!(bytes[i], b'_' | b'\\') || bytes[i] >= 128)
        {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric()
                || matches!(bytes[i], b'_' | b'\\' | b'-')
                || bytes[i] >= 128)
        {
            i += 1;
        }
        let name = &ty[start..i];
        let short = name.rsplit('\\').next().unwrap_or(name);
        let suffix = ty[i..].trim_start();
        let prefix = ty[..start].trim_end();
        if name.contains('-')
            || short.is_empty()
            || templates.contains(&name)
            || prefix.ends_with('$')
            || prefix.ends_with("::")
            || (suffix.starts_with(':') && !suffix.starts_with("::"))
            || suffix.starts_with("?:")
            || matches!(
                short.to_ascii_lowercase().as_str(),
                "array"
                    | "closure"
                    | "list"
                    | "iterable"
                    | "callable"
                    | "int"
                    | "integer"
                    | "float"
                    | "double"
                    | "string"
                    | "bool"
                    | "boolean"
                    | "true"
                    | "false"
                    | "null"
                    | "mixed"
                    | "void"
                    | "never"
                    | "object"
                    | "resource"
                    | "self"
                    | "static"
                    | "parent"
                    | "scalar"
                    | "numeric"
            )
        {
            continue;
        }
        refs.push(PhpDocTypeRef {
            fqn: scope.resolve_class(name),
            start: base + (i - short.len()) as u32,
            end: base + i as u32,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::php::parse_scan::parse_scan;

    #[test]
    fn magic_method_types_include_nested_parameters_and_exclude_defaults_and_names() {
        let source = r#"<?php
namespace App;
use Vendor\Model as Alias;
/**
 * @method static Alias|null find(
 *     array<string, Alias> $items,
 *     callable(Alias $input): \Other\Result $callback,
 *     ?\Other\Result &$result = Ignored::VALUE,
 *     string $label = 'Fake,Type)'
 * ) description Imaginary
 * @psalm-method \Other\Result load(Alias ...$models)
 * @method noReturnType(Alias $model)
 */
class Holder {}
"#;
        let refs = parse_scan(source).doc_types;
        let actual: Vec<_> = refs
            .iter()
            .map(|r| (r.fqn.as_str(), &source[r.start as usize..r.end as usize]))
            .collect();
        assert_eq!(
            actual,
            [
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
                ("Other\\Result", "Result"),
                ("Other\\Result", "Result"),
                ("Other\\Result", "Result"),
                ("Vendor\\Model", "Alias"),
                ("Vendor\\Model", "Alias"),
            ]
        );
    }

    #[test]
    fn callable_parameter_return_types_span_colon_whitespace_without_default_references() {
        let source = r#"<?php
namespace App;
use Vendor\Model as Alias;
/**
 * @method void accept(callable(Alias): Result $first = DefaultOnly::factory(), \Closure(Alias) : Result $second = 'NotAType')
 */
class Holder {}
"#;
        let refs = parse_scan(source).doc_types;
        let actual: Vec<_> = refs
            .iter()
            .map(|r| (r.fqn.as_str(), &source[r.start as usize..r.end as usize]))
            .collect();
        assert_eq!(
            actual,
            [
                ("Vendor\\Model", "Alias"),
                ("App\\Result", "Result"),
                ("Vendor\\Model", "Alias"),
                ("App\\Result", "Result"),
            ]
        );
    }

    #[test]
    fn callable_return_shapes_and_class_constants_do_not_index_non_types() {
        let source = r#"<?php
namespace App;
/**
 * @method callable(Input $input): Output factory(array{optional?: Model, key: Model::VALUE} $options)
 * @return array{
 *   key: Model,
 *   'another': callable(Input $input): Output,
 *   optional?: Model::VALUE
 * } prose Imaginary
 */
class Holder {}
"#;
        let refs = parse_scan(source).doc_types;
        let actual: Vec<_> = refs.iter().map(|r| r.fqn.as_str()).collect();
        assert_eq!(
            actual,
            [
                "App\\Input",
                "App\\Output",
                "App\\Model",
                "App\\Model",
                "App\\Model",
                "App\\Input",
                "App\\Output",
                "App\\Model"
            ]
        );
        assert!(refs.iter().all(
            |r| &source[r.start as usize..r.end as usize] == r.fqn.rsplit('\\').next().unwrap()
        ));
    }

    #[test]
    fn generic_bounds_and_defaults_are_type_references() {
        let source = "<?php namespace App; /**\n * @template T of Bound = DefaultType\n * @template U = OtherType\n * @method T build(U $input)\n */ class Holder {}";
        let refs = parse_scan(source).doc_types;
        assert_eq!(
            refs.iter().map(|r| r.fqn.as_str()).collect::<Vec<_>>(),
            ["App\\Bound", "App\\DefaultType", "App\\OtherType"]
        );
    }

    #[test]
    fn unicode_method_and_class_names_keep_byte_ranges() {
        let source = "<?php namespace App; /** @method Éntity\u{2003}méthode(\\外部\\型 $value) */ class Holder {}";
        let refs = parse_scan(source).doc_types;
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].fqn, "App\\Éntity");
        assert_eq!(
            &source[refs[0].start as usize..refs[0].end as usize],
            "Éntity"
        );
        assert_eq!(refs[1].fqn, "外部\\型");
        assert_eq!(&source[refs[1].start as usize..refs[1].end as usize], "型");
    }
}

#[cfg(test)]
mod scoped_template_tests {
    use crate::php::parse_scan::parse_scan;

    #[test]
    fn inherited_template_names_stay_out_of_class_method_and_function_type_references() {
        let source = r#"<?php
namespace App;
/** @template T of Model */
class Box {
    /** @var T */ public $item;
    /**
     * @template U of OtherModel
     * @param U $input
     * @return T
     */
    function map($input) {
        /** @var T $local */ $local = null;
        /** @var U $other */ $other = null;
    }
    /** @return U */ function outsideMethodScope() {}
}
/**
 * @template V of FinalModel
 * @param V $value
 */
function localTemplate($value) { /** @var V $local */ $local = null; }
/** @return T */ function outsideClassScope() {}
/** @return V */ function outsideFunctionScope() {}
"#;
        let refs = parse_scan(source).doc_types;
        let names: Vec<_> = refs.iter().map(|r| r.fqn.as_str()).collect();
        assert!(names.contains(&"App\\Model"));
        assert!(names.contains(&"App\\OtherModel"));
        assert!(names.contains(&"App\\FinalModel"));
        for (name, location) in [
            ("App\\T", "@return T */ function outsideClassScope"),
            ("App\\U", "@return U */ function outsideMethodScope"),
            ("App\\V", "@return V */ function outsideFunctionScope"),
        ] {
            let matches: Vec<_> = refs
                .iter()
                .filter(|reference| reference.fqn == name)
                .collect();
            assert_eq!(matches.len(), 1, "{name}: {refs:?}");
            assert!(matches[0].start as usize > source.find(location).unwrap());
        }
    }
}
