//! PHPDoc blocks: the tags that carry types (`@var`, `@param`, `@return`,
//! `@property(-read|-write)`, `@method`, `@mixin`, `@template`, `@extends`,
//! `@implements`, `@use`, `@throws`, `@deprecated`), including their
//! `@psalm-` / `@phpstan-` variants, which win over the plain ones.

use super::types::{parse_doc_type, PhpType, TypeNames};

/// A PHPDoc template declaration; a default is distinct from its upper bound.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TemplateDeclaration {
    pub name: String,
    pub variance: super::types::TemplateVariance,
    pub bound: Option<PhpType>,
    pub default: Option<PhpType>,
}

/// When a successfully completed call guarantees an asserted type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssertionWhen {
    Always,
    IfTrue,
    IfFalse,
}

/// Inert assertion metadata; targets contain no initial `$`.
#[derive(Clone, Debug, PartialEq)]
pub struct DocAssertion {
    pub when: AssertionWhen,
    pub target: String,
    pub ty: PhpType,
    pub negated: bool,
    /// `=Type` / `!=Type`: an equality (value) assertion. Failing it proves
    /// nothing about the type, so only the holding direction narrows.
    pub equality: bool,
}

/// One step of an assertion target after its root variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssertionSegment {
    Property(String),
    /// A zero-argument method call; only the last segment.
    Method(String),
    /// A literal array offset (`['key']`, `[0]`), directly after the root.
    Offset(String),
}

/// `this->getFoo()` / `options['key']` / `x->a->b` (no initial `$`).
pub fn assertion_target(target: &str) -> Option<(String, Vec<AssertionSegment>)> {
    fn identifier(text: &str) -> bool {
        let mut chars = text.chars();
        chars
            .next()
            .is_some_and(|first| first == '_' || first.is_alphabetic())
            && chars.all(|c| c == '_' || c.is_alphanumeric())
    }
    let end = target
        .find(|c: char| c == '[' || c == '-')
        .unwrap_or(target.len());
    let root = &target[..end];
    if !identifier(root) {
        return None;
    }
    let mut rest = &target[end..];
    let mut segments = Vec::new();
    while let Some(after) = rest.strip_prefix('[') {
        if segments
            .iter()
            .any(|s| !matches!(s, AssertionSegment::Offset(_)))
        {
            return None;
        }
        let close = after.find(']')?;
        let raw = &after[..close];
        let key = if let Some(quoted) = raw
            .strip_prefix('\'')
            .and_then(|r| r.strip_suffix('\''))
            .or_else(|| raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
        {
            if quoted.contains(['\'', '"', '\\', '$']) {
                return None;
            }
            quoted.to_owned()
        } else {
            let number = raw.strip_prefix('-').unwrap_or(raw);
            if number.is_empty()
                || !number.chars().all(|c| c.is_ascii_digit())
                || number.len() > 1 && number.starts_with('0')
            {
                return None;
            }
            raw.to_owned()
        };
        segments.push(AssertionSegment::Offset(key));
        rest = &after[close + 1..];
    }
    while let Some(after) = rest.strip_prefix("->") {
        if segments
            .last()
            .is_some_and(|s| matches!(s, AssertionSegment::Method(_)))
        {
            return None;
        }
        let end = after.find("->").unwrap_or(after.len());
        let segment = &after[..end];
        if let Some(name) = segment.strip_suffix("()") {
            if !identifier(name) {
                return None;
            }
            segments.push(AssertionSegment::Method(name.to_owned()));
        } else if identifier(segment) {
            segments.push(AssertionSegment::Property(segment.to_owned()));
        } else {
            return None;
        }
        rest = &after[end..];
    }
    (rest.is_empty() && segments.len() <= 8).then(|| (root.to_owned(), segments))
}

/// A parsed PHPDoc block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocBlock {
    /// `@var T [$name]` (the variable name, when given, without `$`).
    pub vars: Vec<(Option<String>, PhpType)>,
    /// `@param T $name`.
    pub params: Vec<(String, PhpType)>,
    pub return_type: Option<PhpType>,
    pub assertions: Vec<DocAssertion>,
    /// `@property T $name` (`read`, `write` flags for `-read`/`-write`).
    pub properties: Vec<DocProperty>,
    pub methods: Vec<DocMethod>,
    pub mixins: Vec<PhpType>,
    /// `@template T [of Bound] [= Default]` (also `-covariant`/`-contravariant`).
    /// The optional type is the effective fallback: the default, or the bound
    /// when no default was declared.
    pub templates: Vec<(String, Option<PhpType>)>,
    /// Lossless constraints for call-site fallback. Legacy `templates` retains
    /// its default-or-bound effective representation for existing consumers.
    pub template_declarations: Vec<TemplateDeclaration>,
    /// `@extends Parent<A, B>` / `@implements I<A>` / `@use Trait<A>`.
    pub extends: Vec<PhpType>,
    pub implements: Vec<PhpType>,
    pub uses: Vec<PhpType>,
    pub throws: Vec<PhpType>,
    pub deprecated: bool,
    /// The summary and description (tags removed).
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocProperty {
    pub name: String,
    pub ty: PhpType,
    pub read_only: bool,
    pub write_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocMethod {
    pub name: String,
    pub is_static: bool,
    pub return_type: PhpType,
    pub params: Vec<(String, PhpType)>,
}

/// The text of a doc comment without `/**`, `*/` and leading `*`s, one line
/// per line.
fn lines(doc: &str) -> Vec<String> {
    let body = doc
        .strip_prefix("/**")
        .unwrap_or(doc)
        .strip_suffix("*/")
        .unwrap_or_else(|| doc.strip_prefix("/**").unwrap_or(doc));
    body.lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix('*').unwrap_or(t);
            t.strip_prefix(' ').unwrap_or(t).trim_end().to_string()
        })
        .collect()
}

/// Template names declared in a doc comment (needed before its types are
/// parsed, so `T` is not taken for a class).
pub fn template_names(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in lines(doc) {
        let Some(rest) = line.trim_start().strip_prefix('@') else {
            continue;
        };
        let (tag, body) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let tag = strip_prefixes(tag);
        // `@template-extends Base<T>` names a supertype, not a template.
        if matches!(
            tag,
            "template" | "template-covariant" | "template-contravariant"
        ) {
            if let Some(name) = body.split_whitespace().next() {
                out.push(name.to_string());
            }
        }
    }
    out
}

fn strip_prefixes(tag: &str) -> &str {
    tag.strip_prefix("psalm-")
        .or_else(|| tag.strip_prefix("phpstan-"))
        .unwrap_or(tag)
}

/// Bind explicit generic arguments, then fill omitted ones with defaults (or
/// bounds). A later default can reference an earlier, already-bound template.
pub fn bind_template_arguments(
    templates: &[(String, Option<PhpType>)],
    args: &[PhpType],
) -> Vec<(String, PhpType)> {
    let mut bindings = Vec::with_capacity(templates.len());
    for (i, (name, fallback)) in templates.iter().enumerate() {
        let ty = args
            .get(i)
            .cloned()
            .or_else(|| fallback.as_ref().map(|ty| ty.substitute(None, &bindings)))
            .unwrap_or(PhpType::Mixed);
        bindings.push((name.clone(), ty));
    }
    bindings
}

/// Complete inferred call bindings in declaration order. Actual argument
/// bindings always win. Forward/cyclic references and invalid defaults do not
/// manufacture a concrete result. `accepts` checks a default against its bound.
pub fn complete_template_bindings(
    declarations: &[TemplateDeclaration],
    inferred: &[(String, PhpType)],
    accepts: impl Fn(&PhpType, &PhpType) -> bool,
) -> Vec<(String, PhpType)> {
    let mut bindings = inferred.to_vec();
    for declaration in declarations.iter().take(64) {
        if bindings.iter().any(|(name, _)| name == &declaration.name) {
            continue;
        }
        let replace = |ty: &PhpType| ty.substitute(Some(&PhpType::SelfType), &bindings);
        let bound = declaration.bound.as_ref().map(replace);
        let default = declaration.default.as_ref().map(replace);
        let mut fallback = default
            .clone()
            .or_else(|| bound.clone())
            .unwrap_or(PhpType::Mixed);
        if fallback.erase_templates() != fallback
            || default
                .as_ref()
                .is_some_and(|default| bound.as_ref().is_some_and(|bound| !accepts(default, bound)))
        {
            fallback = PhpType::Mixed;
        }
        bindings.push((declaration.name.clone(), fallback));
    }
    bindings
}

/// Parses a doc comment's tags; types are resolved with `names`.
pub fn parse(doc: &str, names: &dyn TypeNames) -> DocBlock {
    let mut block = DocBlock::default();
    // Prefixed tags (`@psalm-return`) win: remember which plain ones to skip.
    let mut prefixed_return = false;
    let mut prefixed_params: Vec<String> = Vec::new();
    let mut prefixed_templates: Vec<String> = Vec::new();
    let mut prefixed_var = false;
    let mut prefixed_assertions = Vec::new();
    let mut description = Vec::new();
    // Join continuation lines of multi-line types (`@return array{\n a: int\n}`).
    let mut tags: Vec<String> = Vec::new();
    for line in lines(doc) {
        let trimmed = line.trim_start();
        if trimmed.starts_with('@') {
            tags.push(trimmed.to_string());
        } else if let Some(last) = tags.last_mut().filter(|t| unbalanced(t)) {
            last.push(' ');
            last.push_str(trimmed);
        } else if tags.is_empty() {
            description.push(line);
        }
    }
    block.description = description.join("\n").trim().to_string();
    for tag_line in &tags {
        let rest = &tag_line[1..];
        let (full_tag, body) = match rest.find(char::is_whitespace) {
            Some(i) => (&rest[..i], rest[i..].trim_start()),
            None => (rest, ""),
        };
        let prefixed = full_tag.starts_with("psalm-") || full_tag.starts_with("phpstan-");
        let tag = strip_prefixes(full_tag);
        match tag {
            "assert" | "assert-if-true" | "assert-if-false" => {
                let when = match tag {
                    "assert-if-true" => AssertionWhen::IfTrue,
                    "assert-if-false" => AssertionWhen::IfFalse,
                    _ => AssertionWhen::Always,
                };
                if let Some(assertion) = parse_assertion(body, names, when) {
                    let key = (when, assertion.target.clone());
                    if !prefixed && prefixed_assertions.contains(&key) {
                        continue;
                    }
                    let existing = block
                        .assertions
                        .iter()
                        .position(|a| a.when == when && a.target == assertion.target);
                    if let Some(index) = existing {
                        block.assertions[index] = assertion;
                    } else if block.assertions.len() < 64 {
                        block.assertions.push(assertion);
                    } else {
                        continue;
                    }
                    if prefixed && !prefixed_assertions.contains(&key) {
                        prefixed_assertions.push(key);
                    }
                }
            }
            "var" => {
                if let Some((ty, used)) = parse_doc_type(body, names) {
                    let name = variable_name(&body[used..]);
                    if prefixed {
                        if !prefixed_var {
                            block.vars.retain(|(n, _)| n != &name);
                        }
                        prefixed_var = true;
                    } else if prefixed_var {
                        continue;
                    }
                    block.vars.push((name, ty));
                }
            }
            "param" => {
                if let Some((ty, used)) = parse_doc_type(body, names) {
                    if let Some(name) = variable_name(&body[used..]) {
                        if prefixed {
                            block.params.retain(|(n, _)| n != &name);
                            prefixed_params.push(name.clone());
                        } else if prefixed_params.contains(&name) {
                            continue;
                        }
                        block.params.push((name, ty));
                    }
                }
            }
            "return" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    if prefixed || !prefixed_return {
                        block.return_type = Some(ty);
                    }
                    prefixed_return |= prefixed;
                }
            }
            "property" | "property-read" | "property-write" => {
                if let Some((ty, used)) = parse_doc_type(body, names) {
                    if let Some(name) = variable_name(&body[used..]) {
                        block.properties.retain(|p| p.name != name);
                        block.properties.push(DocProperty {
                            name,
                            ty,
                            read_only: tag == "property-read",
                            write_only: tag == "property-write",
                        });
                    }
                }
            }
            "method" => {
                if let Some(m) = parse_method(body, names) {
                    block
                        .methods
                        .retain(|x| !x.name.eq_ignore_ascii_case(&m.name));
                    block.methods.push(m);
                }
            }
            "mixin" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    block.mixins.push(ty);
                }
            }
            "template" | "template-covariant" | "template-contravariant" => {
                if let Some(name) = body.split_whitespace().next() {
                    if prefixed {
                        if !prefixed_templates.iter().any(|n| n.as_str() == name) {
                            prefixed_templates.push(name.to_string());
                        }
                    } else if prefixed_templates.iter().any(|n| n.as_str() == name) {
                        continue;
                    }
                    let mut rest = body[name.len()..].trim_start();
                    let mut bound_type = None;
                    let mut default_type = None;
                    let mut has_default = false;
                    if let Some(("of" | "as", after)) = rest.split_once(char::is_whitespace) {
                        let after = after.trim_start();
                        if let Some((bound, used)) = parse_doc_type(after, names) {
                            bound_type = Some(bound);
                            rest = &after[used..];
                        }
                    }
                    if let Some(default) = rest.trim_start().strip_prefix('=') {
                        has_default = true;
                        default_type =
                            parse_doc_type(default.trim_start(), names).map(|(ty, _)| ty);
                    }
                    let fallback = default_type.clone().or_else(|| bound_type.clone());
                    let declaration = TemplateDeclaration {
                        name: name.to_string(),
                        variance: match tag {
                            "template-covariant" => super::types::TemplateVariance::Covariant,
                            "template-contravariant" => {
                                super::types::TemplateVariance::Contravariant
                            }
                            _ => super::types::TemplateVariance::Invariant,
                        },
                        bound: bound_type,
                        default: if has_default {
                            Some(default_type.unwrap_or(PhpType::Mixed))
                        } else {
                            None
                        },
                    };
                    // A prefixed replacement keeps the original declaration slot;
                    // dependent defaults must not be reordered behind their users.
                    if let Some(existing) = block
                        .template_declarations
                        .iter_mut()
                        .find(|d| d.name == name)
                    {
                        *existing = declaration;
                    } else {
                        block.template_declarations.push(declaration);
                    }
                    if let Some(existing) = block.templates.iter_mut().find(|(n, _)| n == name) {
                        existing.1 = fallback;
                    } else {
                        block.templates.push((name.to_string(), fallback));
                    }
                }
            }
            "extends" | "template-extends" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    block.extends.push(ty);
                }
            }
            "implements" | "template-implements" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    block.implements.push(ty);
                }
            }
            "use" | "template-use" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    block.uses.push(ty);
                }
            }
            "throws" => {
                if let Some((ty, _)) = parse_doc_type(body, names) {
                    block.throws.push(ty);
                }
            }
            "deprecated" => block.deprecated = true,
            _ => {}
        }
    }
    block
}

// Contracts: https://phpstan.org/writing-php-code/narrowing-types and
// https://psalm.dev/docs/annotating_code/adding_assertions/ . Targets are
// parameter/`$this` roots with literal offsets, property paths and a final
// zero-argument method call; `=`/`!=` mark equality assertions.
fn parse_assertion(body: &str, names: &dyn TypeNames, when: AssertionWhen) -> Option<DocAssertion> {
    let body = body.trim_start();
    let (negated, body) = body.strip_prefix('!').map_or((false, body), |s| (true, s));
    let (equality, body) = body.strip_prefix('=').map_or((false, body), |s| (true, s));
    if body.starts_with(['=', '!']) {
        return None;
    }
    let (ty, used) = parse_doc_type(body, names)?;
    super::types::parse_doc_type_str(&body[..used], names)?;
    let rest = &body[used..];
    // The type and target must be separated, never repaired by truncation.
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let token = rest.split_whitespace().next()?.strip_prefix('$')?;
    assertion_target(token)?;
    Some(DocAssertion {
        when,
        target: token.to_owned(),
        ty,
        negated,
        equality,
    })
}

/// Whether brackets are still open (a type continues on the next line).
fn unbalanced(text: &str) -> bool {
    let mut depth = 0i32;
    for c in text.chars() {
        match c {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth > 0
}

/// `$name` at the start of `rest` (after the type).
fn variable_name(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("...").unwrap_or(rest);
    let rest = rest.strip_prefix('&').unwrap_or(rest);
    let name = rest.strip_prefix('$')?;
    let end = name
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(name.len());
    (end > 0).then(|| name[..end].to_string())
}

/// `@method [static] [ReturnType] name(params) [description]`.
fn parse_method(body: &str, names: &dyn TypeNames) -> Option<DocMethod> {
    let mut rest = body.trim_start();
    let mut is_static = false;
    if let Some(r) = rest.strip_prefix("static ") {
        // `@method static T name()`; `@method static name()` is read as a
        // static method too (and returns `static`, see below).
        is_static = true;
        rest = r.trim_start();
    }
    let paren = rest.find('(')?;
    let head = rest[..paren].trim_end();
    let (return_type, name) = match head.rfind(char::is_whitespace) {
        Some(i) => {
            let ty = parse_doc_type(head[..i].trim(), names)
                .map(|(t, _)| t)
                .unwrap_or(PhpType::Mixed);
            (ty, head[i..].trim().to_string())
        }
        None => (
            if is_static && head.is_empty() {
                PhpType::Static
            } else {
                PhpType::Mixed
            },
            head.to_string(),
        ),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let close = rest[paren..].find(')').map(|i| paren + i)?;
    let params = rest[paren + 1..close]
        .split(',')
        .filter_map(|p| {
            let p = p.trim();
            let dollar = p.find('$')?;
            let ty = parse_doc_type(p[..dollar].trim(), names)
                .map(|(t, _)| t)
                .unwrap_or(PhpType::Mixed);
            Some((variable_name(&p[dollar..])?, ty))
        })
        .collect();
    Some(DocMethod {
        name,
        is_static,
        return_type,
        params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assertions_preserve_timings_negation_and_per_target_prefix_precedence() {
        let block = parse(
            r#"/**
 * @assert object $value
 * @phpstan-assert string $value
 * @assert bool $value
 * @psalm-assert int $value
 * @assert string $other
 * @psalm-assert-if-true !null $value
 * @phpstan-assert-if-false int $this->state Description
 * @assert-if-true bool $other
 */"#,
            &Ns,
        );
        assert_eq!(block.assertions.len(), 5);
        let value = &block.assertions[0];
        assert_eq!(
            (value.when, value.target.as_str(), &value.ty, value.negated),
            (AssertionWhen::Always, "value", &PhpType::Int, false)
        );
        assert_eq!(block.assertions[1].target, "other");
        assert_eq!(
            (
                block.assertions[2].when,
                &block.assertions[2].ty,
                block.assertions[2].negated
            ),
            (AssertionWhen::IfTrue, &PhpType::Null, true)
        );
        assert_eq!(
            (
                block.assertions[3].when,
                block.assertions[3].target.as_str()
            ),
            (AssertionWhen::IfFalse, "this->state")
        );
        assert_eq!(block.assertions[4].when, AssertionWhen::IfTrue);
    }

    #[test]
    fn assertions_reject_unsupported_targets_instead_of_truncating_them() {
        for target in [
            "$x->method($a)",
            "$x->method()->other",
            "$x->a['k']",
            "$x[$k]",
            "$x['a'b']",
            "$x[01]",
            "$x->$dynamic",
            "$x?->field",
            "$x->",
            "$1x",
            "$x,y",
            "x",
            "$x->a->b->c->d->e->f->g->h->i",
        ] {
            assert!(
                parse(&format!("/** @phpstan-assert int {target} */"), &Ns)
                    .assertions
                    .is_empty(),
                "{target}"
            );
        }
        for ty in ["==int", "!==int", "!!int"] {
            assert!(
                parse(&format!("/** @psalm-assert {ty} $x */"), &Ns)
                    .assertions
                    .is_empty(),
                "{ty}"
            );
        }
        let block = parse(
            "/**\n * @assert int $x->getFoo()\n * @assert int $y['k'][0]\n * @psalm-assert =int $z\n * @psalm-assert !=string $w\n */",
            &Ns,
        );
        assert_eq!(block.assertions.len(), 4);
        assert_eq!(
            assertion_target(&block.assertions[0].target),
            Some(("x".into(), vec![AssertionSegment::Method("getFoo".into())]))
        );
        assert_eq!(
            assertion_target(&block.assertions[1].target),
            Some((
                "y".into(),
                vec![
                    AssertionSegment::Offset("k".into()),
                    AssertionSegment::Offset("0".into())
                ]
            ))
        );
        assert!(block.assertions[2].equality && !block.assertions[2].negated);
        assert!(block.assertions[3].equality && block.assertions[3].negated);
        let block = parse("/** @assert int $x->a->b->c->d->e->f->g->h */", &Ns);
        assert_eq!(block.assertions.len(), 1);
        let tags = (0..70)
            .map(|i| format!(" * @assert int $x{i}\n"))
            .collect::<String>();
        assert_eq!(parse(&format!("/**\n{tags} */"), &Ns).assertions.len(), 64);
    }

    struct Ns;
    impl TypeNames for Ns {
        fn resolve_class(&self, name: &str) -> String {
            name.trim_start_matches('\\').to_string()
        }
        fn is_template(&self, name: &str) -> bool {
            name == "TModel"
        }
    }

    #[test]
    fn tags() {
        let doc = "/**\n * Summary line.\n *\n * @template TModel of Model\n * @extends Builder<TModel>\n * @mixin Query\n * @property int $id\n * @property-read string $name The name\n * @method static User|null find(int $id, array $columns = [])\n * @method void touch()\n * @param array<int, string> $map\n * @param int $plain\n * @psalm-param positive-int $plain\n * @return array{\n *   a: int,\n *   b: string\n * }\n * @throws RuntimeException\n * @deprecated\n */";
        let b = parse(doc, &Ns);
        assert_eq!(b.description, "Summary line.");
        assert_eq!(b.templates.len(), 1);
        assert_eq!(b.templates[0].0, "TModel");
        assert_eq!(b.extends[0].to_string(), "\\Builder<TModel>");
        assert_eq!(b.mixins[0].to_string(), "\\Query");
        assert_eq!(b.properties[0].name, "id");
        assert!(b.properties[1].read_only);
        let find = &b.methods[0];
        assert!(find.is_static);
        assert_eq!(find.name, "find");
        assert_eq!(find.return_type.to_string(), "\\User|null");
        assert_eq!(find.params[0], ("id".into(), PhpType::Int));
        assert_eq!(b.methods[1].return_type, PhpType::Void);
        assert_eq!(
            b.params,
            [
                ("map".into(), PhpType::array(PhpType::Int, PhpType::String)),
                (
                    "plain".into(),
                    PhpType::IntRange {
                        min: Some(1),
                        max: None
                    }
                )
            ]
        );
        assert_eq!(
            b.return_type.unwrap().to_string(),
            "array{a: int, b: string}"
        );
        assert_eq!(b.throws.len(), 1);
        assert!(b.deprecated);
        assert_eq!(template_names(doc), ["TModel"]);
    }

    #[test]
    fn template_defaults_fill_only_missing_generic_arguments() {
        // /** @template TModel = \App\User */ class Box { /** @return TModel */ function get() {} }
        let doc = "/**\n * @template TModel = \\App\\User\n * @return TModel\n */";
        let block = parse(doc, &Ns);
        assert_eq!(template_names(doc), ["TModel"]);
        assert_eq!(
            block.templates,
            [("TModel".into(), Some(PhpType::named("App\\User")))]
        );
        let return_type = block.return_type.unwrap();
        let implicit = bind_template_arguments(&block.templates, &[]);
        assert_eq!(
            return_type.substitute(None, &implicit),
            PhpType::named("App\\User")
        );
        let explicit = bind_template_arguments(&block.templates, &[PhpType::String]);
        assert_eq!(return_type.substitute(None, &explicit), PhpType::String);
    }

    #[test]
    fn template_default_takes_priority_over_bound_and_prefixed_tag_wins() {
        let doc = "/**\n * @template TModel of object = string\n * @phpstan-template TModel as object = int\n * @template TModel = bool\n */";
        let block = parse(doc, &Ns);
        assert_eq!(block.templates, [("TModel".into(), Some(PhpType::Int))]);
        assert_eq!(
            bind_template_arguments(&block.templates, &[])[0].1,
            PhpType::Int
        );
        let bounded = parse("/** @psalm-template TModel of object */", &Ns);
        assert_eq!(
            bounded.templates,
            [("TModel".into(), Some(PhpType::Object))]
        );
    }

    #[test]
    fn later_template_default_substitutes_earlier_argument() {
        let doc =
            "/**\n * @template TModel = string\n * @template TValue = array<int, TModel>\n */";
        let block = parse(doc, &Ns);
        assert_eq!(block.templates.len(), 2);
        let implicit = bind_template_arguments(&block.templates, &[]);
        assert_eq!(implicit[1].1, PhpType::array(PhpType::Int, PhpType::String));
        let explicit = bind_template_arguments(&block.templates, &[PhpType::Bool]);
        assert_eq!(explicit[1].1, PhpType::array(PhpType::Int, PhpType::Bool));
    }

    #[test]
    fn var_tags() {
        let b = parse("/** @var \\App\\User $user */", &Ns);
        assert_eq!(b.vars, [(Some("user".into()), PhpType::named("App\\User"))]);
        let b = parse("/** @var int */", &Ns);
        assert_eq!(b.vars, [(None, PhpType::Int)]);
        let b = parse("/** @var int $a @phpstan-var positive-int $a */", &Ns);
        assert_eq!(b.vars.len(), 1);
    }
}

#[cfg(test)]
mod variance_metadata_tests {
    use super::*;
    #[test]
    fn prefixed_variance_replacement_preserves_slots_bounds_and_defaults() {
        let names = crate::php::names::NameContext::default();
        let doc=parse("/**\n * @template T of object = stdClass\n * @template U = int\n * @phpstan-template-covariant T of object = stdClass\n * @template-contravariant T\n * @psalm-template-contravariant U = int\n */",&names);
        assert_eq!(
            doc.template_declarations
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["T", "U"]
        );
        assert_eq!(
            doc.template_declarations[0].variance,
            super::super::types::TemplateVariance::Covariant
        );
        assert_eq!(
            doc.template_declarations[1].variance,
            super::super::types::TemplateVariance::Contravariant
        );
        assert!(doc.template_declarations[0].bound.is_some());
        assert!(doc.template_declarations[0].default.is_some());
    }
}
