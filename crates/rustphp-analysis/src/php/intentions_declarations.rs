//! Declaration intentions beyond the basic set: property nullability and
//! visibility, constant visibility, `Make … non-static`, missing enum
//! `match` arms and PHPDoc tag removal when a native type replaces it.
use super::*;

/// The whole-line removal of the `@tag` line (`@tag Type [$var]`, no
/// description) from a doc comment, or of the doc comment when nothing
/// else remains.
pub(super) fn remove_doc_tag(
    text: &str,
    doc: &PhpSyntaxToken,
    tag: &str,
    var: Option<&str>,
) -> Option<(TextRange, String)> {
    let body = doc.text();
    let start = usize::from(doc.text_range().start());
    let mut at = 0;
    let mut found = None;
    for line in body.split_inclusive('\n') {
        let content = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches('*');
        let content = content.trim().trim_end_matches("*/").trim();
        if let Some(rest) = content.strip_prefix(tag) {
            if rest.starts_with(char::is_whitespace) {
                let words: Vec<&str> = rest.split_whitespace().collect();
                let matches_var = match var {
                    Some(v) => words.get(1) == Some(&format!("${v}").as_str()),
                    None => true,
                };
                let bare = words.len() == 1 || (words.len() == 2 && words[1].starts_with('$'));
                if matches_var && bare && found.is_none() {
                    found = Some((at, at + line.len()));
                }
            }
        }
        at += line.len();
    }
    let (from, to) = found?;
    let rest: String = body[..from]
        .chars()
        .chain(body[to..].chars())
        .filter(|c| !matches!(c, '/' | '*' | ' ' | '\t' | '\r' | '\n'))
        .collect();
    if rest.is_empty() {
        // Remove the doc comment and the indentation that follows it.
        let end = usize::from(doc.text_range().end());
        let after = text[end..]
            .find(|c: char| !c.is_whitespace())
            .map_or(text.len(), |i| end + i);
        return Some((
            TextRange::new(doc.text_range().start(), TextSize::from(after as u32)),
            String::new(),
        ));
    }
    if body[from..to].contains("/**") || body[from..to].contains("*/") {
        // Single-line doc comment with the tag only: handled above.
        return None;
    }
    Some((
        TextRange::new(
            TextSize::from((start + from) as u32),
            TextSize::from((start + to) as u32),
        ),
        String::new(),
    ))
}

impl Cx<'_> {
    /// Nullability and visibility of a declared property.
    pub(super) fn property_declaration_intentions(
        &mut self,
        prop: &ast::PropertyDecl,
        out: &mut Vec<PhpIntention>,
    ) {
        let Some(modifiers) = prop.modifiers() else {
            return;
        };
        let names: Vec<String> = prop.items().filter_map(|i| i.name()).collect();
        let label = names
            .iter()
            .map(|n| format!("${n}"))
            .collect::<Vec<_>>()
            .join(", ");
        if let Some(ty) = prop.ty() {
            let (range, written) = trimmed(ty.syntax());
            let lower = written.to_ascii_lowercase();
            let nullable = lower.starts_with('?')
                || lower
                    .split('|')
                    .any(|t| matches!(t.trim(), "null" | "mixed"));
            if !nullable && self.options.level() >= (7, 4) {
                let new = if matches!(ty, ast::Type::NamedType(_)) {
                    format!("?{written}")
                } else if self.options.level() >= (8, 0) {
                    format!("{written}|null")
                } else {
                    String::new()
                };
                if !new.is_empty() {
                    out.push(edit(format!("Make '{label}' nullable"), vec![(range, new)]));
                }
            }
        }
        let current = ast::significant_tokens(modifiers.syntax()).find(|t| {
            matches!(
                t.kind().token(),
                Some(T::Public | T::Protected | T::Private | T::Var)
            )
        });
        for target in ["public", "protected", "private"] {
            if current
                .as_ref()
                .is_some_and(|c| c.text().eq_ignore_ascii_case(target))
            {
                continue;
            }
            let e = match &current {
                Some(c) => (c.text_range(), target.to_string()),
                None => (
                    TextRange::empty(modifiers.syntax().text_range().start()),
                    format!("{target} "),
                ),
            };
            out.push(edit(format!("Make '{label}' {target}"), vec![e]));
        }
    }

    /// Visibility of a class constant (PHP 7.1).
    pub(super) fn constant_intentions(
        &mut self,
        decl: &ast::ClassConstDecl,
        out: &mut Vec<PhpIntention>,
    ) {
        if self.options.level() < (7, 1) {
            return;
        }
        let Some(class) = decl.syntax().ancestors().find_map(ClassLike::cast) else {
            return;
        };
        if matches!(class, ClassLike::InterfaceDecl(_)) {
            return;
        }
        let names: Vec<String> = decl
            .items()
            .filter_map(|i| i.name().map(|n| n.name()))
            .collect();
        let label = names.join(", ");
        let current = decl.modifiers().and_then(|m| {
            ast::significant_tokens(m.syntax()).find(|t| {
                matches!(
                    t.kind().token(),
                    Some(T::Public | T::Protected | T::Private)
                )
            })
        });
        let Some(const_kw) = ast::token(decl.syntax(), T::Const) else {
            return;
        };
        for target in ["public", "protected", "private"] {
            if current
                .as_ref()
                .is_some_and(|c| c.text().eq_ignore_ascii_case(target))
                || (current.is_none() && target == "public")
            {
                continue;
            }
            let e = match &current {
                Some(c) => (c.text_range(), target.to_string()),
                None => (
                    TextRange::empty(const_kw.text_range().start()),
                    format!("{target} "),
                ),
            };
            out.push(edit(format!("Make '{label}' {target}"), vec![e]));
        }
    }

    /// `static` → instance method when nothing in this file calls it statically.
    pub(super) fn make_non_static(
        &mut self,
        method: &ast::MethodDecl,
        out: &mut Vec<PhpIntention>,
    ) {
        let Some(modifiers) = method.modifiers() else {
            return;
        };
        let Some(name) = method.name() else { return };
        let Some(static_kw) = ast::significant_tokens(modifiers.syntax())
            .find(|t| t.kind().token() == Some(T::Static))
        else {
            return;
        };
        let name = name.name();
        let lower = self.text.to_ascii_lowercase();
        let called = format!("::{}(", name.to_ascii_lowercase());
        if lower.contains(&called) || name.starts_with("__") {
            return;
        }
        let uses_static_scope = method.body().is_some_and(|body| {
            body.syntax().descendants().any(|d| {
                kind(&d) == Some(N::StaticCall)
                    || ast::significant_tokens(&d).next().is_some_and(|t| {
                        t.kind().token() == Some(T::Static) && kind(&d) == Some(N::Name)
                    })
            })
        });
        if uses_static_scope {
            return;
        }
        let end = usize::from(static_kw.text_range().end());
        let spaces = self.text[end..].chars().take_while(|c| *c == ' ').count();
        let start = static_kw.text_range().start();
        // Only modifier? `static function` → `function`; else drop ` static`.
        let before = usize::from(start);
        let leading_space = self.text[..before].ends_with(' ') && spaces == 0;
        let range = if leading_space {
            TextRange::new(start - TextSize::from(1), static_kw.text_range().end())
        } else {
            TextRange::new(
                start,
                static_kw.text_range().end() + TextSize::from(spaces as u32),
            )
        };
        out.push(edit(
            format!("Make '{name}' non-static"),
            vec![(range, String::new())],
        ));
    }

    /// `match ($enum) { Suit::Hearts => … }` without `default`: add the cases
    /// the arms do not name yet (`Case => null,` stubs).
    pub(super) fn enum_match_arms(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(matched) = ast::MatchExpr::cast(node.clone()) else {
            { eprintln!("DBG return 1"); return; }
        };
        let Some(subject) = matched.subject() else {
            { eprintln!("DBG return 2"); return; }
        };
        let arms: Vec<ast::MatchArm> = matched.arms().collect();
        if arms.iter().any(|a| a.is_default()) {
            { eprintln!("DBG return 3"); return; }
        }
        // The enum is the one every arm names; the subject's type, when
        // known, must agree.
        let mut fqn: Option<String> = None;
        let mut covered: Vec<String> = Vec::new();
        let mut written_class: Option<String> = None;
        for arm in &arms {
            let exprs = arm.exprs();
            for condition in exprs.iter().take(exprs.len().saturating_sub(1)) {
                let Expr::ClassConstFetch(fetch) = condition else {
                    { eprintln!("DBG return 4"); return; }
                };
                let (Some(class_node), Some(case)) = (fetch.class(), fetch.name()) else {
                    { eprintln!("DBG return 5"); return; }
                };
                let Some(resolved) = self.class_name_at(&class_node) else {
                    { eprintln!("DBG return 6"); return; }
                };
                if case.name().eq_ignore_ascii_case("class") {
                    { eprintln!("DBG return 7"); return; }
                }
                match &fqn {
                    Some(known) if !known.eq_ignore_ascii_case(&resolved) => { eprintln!("DBG return match"); return }
                    Some(_) => {}
                    None => fqn = Some(resolved),
                }
                written_class.get_or_insert_with(|| name_text(&class_node));
                covered.push(case.name());
            }
        }
        let Some(fqn) = fqn else { return };
        let Some(class) = self.db.class(&fqn) else {
            { eprintln!("DBG return 8"); return; }
        };
        if class.kind != ClassKind::Enum {
            { eprintln!("DBG return 9"); return; }
        }
        if let Some(PhpType::Named {
            fqn: subject_fqn, ..
        }) = self.type_of(subject.syntax()).map(|t| t.without_null())
        {
            if !subject_fqn.eq_ignore_ascii_case(&fqn) {
                { eprintln!("DBG return 10"); return; }
            }
        }
        let missing: Vec<&str> = class
            .constants
            .iter()
            .filter(|c| c.is_case && !covered.iter().any(|name| name == &c.name))
            .map(|c| c.name.as_str())
            .collect();
        if missing.is_empty() {
            { eprintln!("DBG return 11"); return; }
        }
        let written_class = written_class.unwrap_or_else(|| {
            let names = self.names(node);
            rustphp_semantic::php::signature::short_type(&PhpType::named(&fqn), &names)
        });
        let Some(close) = ast::significant_tokens(node)
            .filter(|t| t.kind().token() == Some(T::RBrace))
            .last()
        else {
            { eprintln!("DBG return 12"); return; }
        };
        let last_arm = arms.last().map(|a| trimmed(a.syntax()).0.end());
        let multiline = node.text().to_string().contains('\n');
        let indent = line_indent(self.text, node.text_range().start());
        let inner = format!("{indent}    ");
        let stubs: Vec<String> = missing
            .iter()
            .map(|case| format!("{written_class}::{case} => null"))
            .collect();
        let (at, text) = match last_arm {
            Some(end) => {
                let between = &self.text[usize::from(end)..usize::from(close.text_range().start())];
                // Insert after an existing trailing comma.
                let (at, comma) = match between.find(',') {
                    Some(i) => (end + TextSize::from(i as u32 + 1), ""),
                    None => (end, ","),
                };
                if multiline {
                    let lines: Vec<String> = stubs.iter().map(|s| format!("{inner}{s},")).collect();
                    (at, format!("{comma}\n{}", lines.join("\n")))
                } else {
                    (at, format!("{comma} {}", stubs.join(", ")))
                }
            }
            None => (
                close.text_range().start(),
                if multiline {
                    format!(
                        "{}\n{indent}",
                        stubs
                            .iter()
                            .map(|s| format!("{inner}{s},"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                } else {
                    format!(" {} ", stubs.join(", "))
                },
            ),
        };
        out.push(edit(
            "Add missing enum match arms",
            vec![(TextRange::empty(at), text)],
        ));
    }
}
