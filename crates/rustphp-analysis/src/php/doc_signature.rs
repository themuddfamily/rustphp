//! Signature diagnostics use the same conservative native-contract decisions
//! as the existing declaration-aware PHPDoc synchronizer.
use super::*;
use rustphp_semantic::php::{
    phpdoc_gen::{self, DocOptions},
    PhpType,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
struct Tag {
    dialect: String,
    returns: bool,
    name: Option<String>,
    ty: Option<PhpType>,
    text: String,
    range: TextRange,
}
fn tags(doc: &str, start: TextSize, names: &NameContext) -> Vec<Tag> {
    let mut result: Vec<Tag> = Vec::new();
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let body = line
            .trim_start()
            .trim_start_matches("/**")
            .trim_start_matches('*')
            .trim_start()
            .trim_end();
        let body = body.strip_suffix("*/").unwrap_or(body).trim_end();
        if let Some(rest) = body.strip_prefix('@') {
            let label = rest.split_whitespace().next().unwrap_or("");
            let (dialect, label) = if let Some(label) = label.strip_prefix("phpstan-") {
                ("phpstan", label)
            } else if let Some(label) = label.strip_prefix("psalm-") {
                ("psalm", label)
            } else {
                ("", label)
            };
            if matches!(label, "param" | "return") {
                let at = offset + line.find('@').unwrap_or(0);
                result.push(Tag {
                    dialect: dialect.into(),
                    returns: label == "return",
                    name: None,
                    ty: None,
                    text: body.into(),
                    range: TextRange::at(
                        start + TextSize::new(at as u32),
                        TextSize::new(body.len() as u32),
                    ),
                });
            } else {
                // A different tag terminates a continuation block.
                result.push(Tag {
                    dialect: String::new(),
                    returns: false,
                    name: None,
                    ty: None,
                    text: String::new(),
                    range: TextRange::empty(start),
                });
            }
        } else if let Some(tag) = result.last_mut().filter(|tag| !tag.text.is_empty()) {
            tag.text.push(' ');
            tag.text.push_str(body);
        }
        offset += line.len();
    }
    result.retain(|tag| !tag.text.is_empty());
    for tag in &mut result {
        let parsed = phpdoc::parse(&format!("/**\n * {}\n */", tag.text), names);
        if tag.returns {
            tag.ty = parsed.return_type;
        } else if let Some(at) = param_variable(&tag.text) {
            // Bound the type at its declaration variable. Parameter prose and
            // callable-internal variables are not part of that type contract.
            let end = tag.text[at + 1..]
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .map_or(tag.text.len(), |len| at + 1 + len);
            tag.name = Some(tag.text[at + 1..end].to_owned());
            if let Some(label_end) = tag.text.find(char::is_whitespace) {
                let input = tag.text[label_end..at]
                    .trim()
                    .trim_end_matches(['&', '.'])
                    .trim_end();
                tag.ty = rustphp_semantic::php::types::parse_doc_type_str(input, names);
            }
            // The shared parser handles signatures whose variable boundary is
            // ambiguous to the lightweight declaration scanner.
            if tag.ty.is_none() {
                tag.ty = parsed.params.into_iter().next().map(|(_, ty)| ty);
            }
        } else if let Some((name, ty)) = parsed.params.into_iter().next() {
            tag.name = Some(name);
            tag.ty = Some(ty);
        }
    }
    result
}
// Order and type errors can coexist on one tag. The inspection dispatcher
// deduplicates code+range, so give a type error its own precise contract span.
fn type_range(tag: &Tag, names: &NameContext) -> TextRange {
    let Some(label_end) = tag.text.find(char::is_whitespace) else {
        return tag.range;
    };
    let input = tag.text[label_end..].trim_start();
    let start = tag.text.len() - input.len();
    let Some((_, length)) = rustphp_semantic::php::types::parse_doc_type(input, names) else {
        return tag.range;
    };
    // Continuations are normalized for parsing; only the first physical line
    // has offsets directly represented by this tag's source range.
    let available = usize::from(tag.range.len());
    if start >= available {
        return tag.range;
    }
    TextRange::new(
        tag.range.start() + TextSize::new(start as u32),
        tag.range.start() + TextSize::new((start + length).min(available) as u32),
    )
}
fn effective(tags: &[Tag], index: usize) -> bool {
    let tag = &tags[index];
    // Match the parser's last-prefixed-wins policy; a plain portability tag
    // remains legitimate beside a more precise analyzer-specific annotation.
    let same = |other: &Tag| other.returns == tag.returns && other.name == tag.name;
    if tag.dialect.is_empty() {
        !tags.iter().any(|t| same(t) && !t.dialect.is_empty())
            && !tags[index + 1..].iter().any(same)
    } else {
        !tags[index + 1..]
            .iter()
            .any(|t| same(t) && !t.dialect.is_empty())
    }
}
impl Cx<'_> {
    pub(super) fn doc_signature(&mut self, node: &PhpSyntaxNode) {
        if self.options.cancelled() {
            return;
        }
        let Some(doc) = doc_comment(node) else {
            return;
        };
        if doc.text().len() > 512 * 1024 {
            return;
        }
        let Some(function) = FunctionLike::cast(node.clone()) else {
            return;
        };
        let mut names = self.names(node).as_ref().clone();
        names.templates.extend(self.templates_at(node, &doc));
        let original = tags(doc.text(), doc.text_range().start(), &names);
        if original.is_empty() {
            return;
        }
        let params = function
            .params()
            .filter_map(|param| param.name())
            .collect::<Vec<_>>();
        let positions = params
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), i))
            .collect::<HashMap<_, _>>();
        // Preserve the existing exceptions for ahead-of-signature helper docs
        // and runtime variadic parameter lists.
        let header = node
            .children()
            .find(|n| kind(n) == Some(N::ParamList))
            .map(|n| n.text().to_string())
            .unwrap_or_default();
        let dynamic = node.text().to_string().contains("func_get_arg")
            || function.params().any(|p| p.is_variadic());
        let unknown = original.iter().any(|tag| {
            tag.name
                .as_ref()
                .is_some_and(|name| !positions.contains_key(name))
        });
        let mut issues: Vec<(TextRange, String, bool)> = Vec::new();
        let mut seen = HashSet::new();
        let mut order: HashMap<String, usize> = HashMap::new();
        let mut documented = HashSet::new();
        for tag in &original {
            let identity = (tag.dialect.clone(), tag.returns, tag.name.clone());
            if !seen.insert(identity) {
                issues.push((
                    tag.range,
                    if tag.returns {
                        "Duplicate PHPDoc @return tag".into()
                    } else {
                        format!(
                            "Duplicate PHPDoc @param '${}'",
                            tag.name.as_deref().unwrap_or("")
                        )
                    },
                    false,
                ));
                continue;
            }
            if tag.returns {
                continue;
            }
            let Some(name) = &tag.name else {
                continue;
            };
            let Some(&position) = positions.get(name) else {
                continue;
            };
            documented.insert(name.clone());
            if !dynamic
                && order
                    .get(&tag.dialect)
                    .is_some_and(|previous| *previous > position)
            {
                issues.push((
                    tag.range,
                    "PHPDoc @param tags do not follow declaration order".into(),
                    true,
                ));
            }
            order.insert(tag.dialect.clone(), position);
        }
        if !dynamic && !unknown && original.iter().any(|tag| !tag.returns) {
            for name in &params {
                if !documented.contains(name) {
                    issues.push((
                        function
                            .params()
                            .find(|p| p.name().as_ref() == Some(name))
                            .map_or(node.text_range(), |p| p.syntax().text_range()),
                        format!("PHPDoc is missing @param '${name}'"),
                        true,
                    ));
                }
            }
        }
        if self.options.cancelled() {
            return;
        }
        let planned = phpdoc_gen::generate_or_update(
            self.db,
            self.path,
            node.children()
                .find(|n| kind(n) == Some(N::Identifier))
                .map_or(node.text_range().start(), |n| n.text_range().start()),
            DocOptions {
                native_types: true,
                throws: false,
                ..DocOptions::default()
            },
        );
        let synchronized = planned
            .as_ref()
            .filter(|(range, _)| *range == doc.text_range());
        if let Some((_, text)) = synchronized {
            let updated = tags(text, doc.text_range().start(), &names);
            for (index, tag) in original.iter().enumerate() {
                if !effective(&original, index) {
                    continue;
                }
                if !tag.returns
                    && (tag.name.as_ref().is_some_and(|name| {
                        !positions.contains_key(name) && header.contains(&format!("${name}"))
                    }))
                {
                    continue;
                }
                let native_type = if tag.returns {
                    function.return_type()
                } else {
                    function
                        .params()
                        .find(|param| param.name() == tag.name)
                        .and_then(|param| param.ty())
                };
                let Some(native_type) = native_type else {
                    continue;
                };
                let native = rustphp_semantic::php::model::declared_type(&native_type, &names);
                let replacement = updated.iter().find(|other| {
                    other.returns == tag.returns
                        && other.name == tag.name
                        && other.dialect == tag.dialect
                });
                if let Some(before) = &tag.ty {
                    // Proven scalar incompatibility is independent of tag
                    // ordering/rendering in the synchronization proposal.
                    let incompatible_scalar =
                        rustphp_semantic::php::types::scalar_disjoint(before, &native)
                            == Some(true);
                    if replacement
                        .and_then(|tag| tag.ty.as_ref())
                        .is_some_and(|after| before != after)
                        || incompatible_scalar
                    {
                        let label = if tag.returns {
                            "@return".to_string()
                        } else {
                            format!("@param '${}'", tag.name.as_deref().unwrap_or(""))
                        };
                        issues.push((type_range(tag, &names),format!("PHPDoc {label} type '{before}' is incompatible with the native declaration"),true));
                    }
                }
            }
        }
        // Unknown names already have the precise rename diagnostic. Do not
        // offer a whole-comment fix that would silently discard their prose.
        for (range, message, fixable) in issues {
            if fixable && !unknown && !dynamic {
                if let Some((edit, text)) = synchronized {
                    self.fix(
                        DOC_SIGNATURE_MISMATCH,
                        range,
                        message,
                        "Synchronize PHPDoc with signature",
                        vec![(*edit, text.clone())],
                    );
                    continue;
                }
            }
            self.problem(DOC_SIGNATURE_MISMATCH, range, message);
        }
    }
}

#[cfg(test)]
#[test]
fn parameter_contract_reader_keeps_names_types_and_descriptions_separate() {
    let names = rustphp_semantic::php::names::NameContext::default();
    let tags = tags(
        "/**\n * @param int $second second description\n * @param string $first first description\n * @return string return explanation\n */",
        rustphp_core::TextSize::new(0),
        &names,
    );
    assert_eq!(tags.len(), 3);
    assert_eq!(tags[0].name.as_deref(), Some("second"));
    assert_eq!(tags[0].ty, Some(rustphp_semantic::php::PhpType::Int));
    assert_eq!(tags[1].name.as_deref(), Some("first"));
    assert_eq!(tags[1].ty, Some(rustphp_semantic::php::PhpType::String));
}
