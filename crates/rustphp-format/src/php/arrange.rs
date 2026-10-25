//! Rearrange Code for PHP: reorders the members of every class, interface,
//! trait and enum body by the arrangement rules of the code style
//! ([`Arrangement::rank`]), keeping each member's comments and PHPDoc with
//! it. Optionally keeps getters next to their setters. The whitespace
//! between members stays positional (the n-th gap of the body stays the
//! n-th gap), so blank-line structure is preserved.

use rustphp_core::TextRange;
use rustphp_settings::php_style::{Arrangement, MemberKind, PhpStyle};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::{apply, check_syntax, PhpEdit, PhpFormatError};

struct Member {
    kind: MemberKind,
    visibility: &'static str,
    is_static: bool,
    name: String,
    /// The member text with its leading comments (no leading whitespace).
    text: TextRange,
}

fn modifiers(node: &PhpSyntaxNode) -> (&'static str, bool) {
    let mut visibility = "public";
    let mut is_static = false;
    if let Some(list) = node.children().find(|c| c.kind() == N::ModifierList) {
        for token in list.children_with_tokens().filter_map(|e| e.into_token()) {
            match token.kind().token() {
                Some(T::Private) => visibility = "private",
                Some(T::Protected) => visibility = "protected",
                Some(T::Public) => visibility = "public",
                Some(T::Static) => is_static = true,
                _ => {}
            }
        }
    }
    (visibility, is_static)
}

fn first_text(node: &PhpSyntaxNode, kind: N) -> String {
    node.descendants()
        .find(|c| c.kind() == kind)
        .map(|c| c.text().to_string().trim().to_string())
        .unwrap_or_default()
}

fn describe(node: &PhpSyntaxNode) -> Option<(MemberKind, &'static str, bool, String)> {
    let (visibility, is_static) = modifiers(node);
    Some(match node.kind().node()? {
        N::MethodDecl => {
            let name = node
                .children()
                .find(|c| c.kind() == N::Identifier)
                .map(|c| c.text().to_string().trim().to_string())
                .unwrap_or_default();
            let kind = if name.eq_ignore_ascii_case("__construct") {
                MemberKind::Constructor
            } else {
                MemberKind::Method
            };
            (kind, visibility, is_static, name)
        }
        N::PropertyDecl => {
            let name = first_text(node, N::PropertyItem);
            let name = name
                .split(|c: char| c.is_whitespace() || c == '=' || c == ';')
                .next()
                .unwrap_or("")
                .trim_start_matches('$')
                .to_string();
            (MemberKind::Property, visibility, is_static, name)
        }
        N::ClassConstDecl => (
            MemberKind::Constant,
            visibility,
            false,
            first_text(node, N::ConstItem)
                .split(|c: char| c.is_whitespace() || c == '=')
                .next()
                .unwrap_or("")
                .to_string(),
        ),
        N::EnumCase => (
            MemberKind::EnumCase,
            "public",
            false,
            first_text(node, N::Identifier),
        ),
        N::TraitUse => (MemberKind::TraitUse, "public", false, String::new()),
        _ => return None,
    })
}

fn sort_members(members: &mut [usize], all: &[Member], arrangement: &Arrangement) {
    let key = |m: &Member| {
        let rank = arrangement.rank(m.kind, m.visibility, m.is_static, &m.name);
        let first = usize::from(!(arrangement.trait_uses_first && m.kind == MemberKind::TraitUse));
        (first, rank)
    };
    members.sort_by(|&a, &b| {
        let (ma, mb) = (&all[a], &all[b]);
        let (ka, kb) = (key(ma), key(mb));
        ka.cmp(&kb).then_with(|| {
            let by_name = arrangement
                .rules
                .get(ka.1)
                .is_some_and(|rule| rule.sort_by_name);
            if by_name {
                ma.name
                    .to_ascii_lowercase()
                    .cmp(&mb.name.to_ascii_lowercase())
            } else {
                a.cmp(&b)
            }
        })
    });
    if arrangement.group_getters_setters {
        let mut i = 0;
        while i < members.len() {
            let m = &all[members[i]];
            let property = if m.kind == MemberKind::Method {
                let lower = m.name.to_ascii_lowercase();
                lower
                    .strip_prefix("get")
                    .or_else(|| lower.strip_prefix("is"))
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
            } else {
                None
            };
            if let Some(property) = property {
                let setter = format!("set{property}");
                if let Some(j) = (0..members.len()).find(|&j| {
                    j != i
                        && all[members[j]].kind == MemberKind::Method
                        && all[members[j]].name.eq_ignore_ascii_case(&setter)
                }) {
                    let setter = members[j];
                    let mut order: Vec<usize> = members.to_vec();
                    order.remove(j);
                    let at = order.iter().position(|&x| x == members[i]).expect("getter") + 1;
                    order.insert(at, setter);
                    members.copy_from_slice(&order);
                }
            }
            i += 1;
        }
    }
}

/// Edits rearranging the members of every class-like body.
pub fn php_rearrange_edits(text: &str, style: &PhpStyle) -> Result<Vec<PhpEdit>, PhpFormatError> {
    let root = check_syntax(text)?;
    let mut edits = Vec::new();
    for list in root.descendants().filter(|n| n.kind() == N::MemberList) {
        // Nested classes (anonymous classes in a method) are rearranged on
        // their own; their text moves with the enclosing member.
        let children: Vec<PhpSyntaxNode> = list.children().collect();
        if children.iter().any(|c| c.kind() == N::Error) {
            continue;
        }
        let mut members = Vec::new();
        let mut gaps: Vec<TextRange> = Vec::new();
        let Some(open) = list
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == T::LBrace)
        else {
            continue;
        };
        let mut previous_end = open.text_range().end();
        let mut ok = true;
        for child in &children {
            let Some((kind, visibility, is_static, name)) = describe(child) else {
                ok = false;
                break;
            };
            // Comments on the line of the previous member stay with it.
            let mut start = child.text_range().start();
            let mut cursor = child.prev_sibling_or_token();
            while let Some(element) = cursor {
                if element.text_range().end() <= previous_end {
                    break;
                }
                match element.kind().token() {
                    Some(T::Whitespace) => {}
                    Some(T::Comment | T::DocComment) => {
                        let between = &text
                            [usize::from(previous_end)..usize::from(element.text_range().start())];
                        if !between.contains('\n') && previous_end != open.text_range().end() {
                            break;
                        }
                        start = element.text_range().start();
                    }
                    _ => break,
                }
                cursor = element.prev_sibling_or_token();
            }
            // Same-line trailing comment of this member.
            let mut end = child.text_range().end();
            let mut next = child.next_sibling_or_token();
            while let Some(element) = next {
                match element.kind().token() {
                    Some(T::Whitespace) if !element.to_string().contains('\n') => {}
                    Some(T::Comment) if !element.to_string().starts_with("/*") => {
                        end = element.text_range().end();
                        break;
                    }
                    _ => break,
                }
                next = element.next_sibling_or_token();
            }
            gaps.push(TextRange::new(previous_end, start));
            members.push(Member {
                kind,
                visibility,
                is_static,
                name,
                text: TextRange::new(start, end),
            });
            previous_end = end;
        }
        if !ok || members.len() < 2 {
            continue;
        }
        let mut order: Vec<usize> = (0..members.len()).collect();
        sort_members(&mut order, &members, &style.arrangement);
        if order.iter().enumerate().all(|(i, &j)| i == j) {
            continue;
        }
        let range = TextRange::new(gaps[0].start(), previous_end);
        let mut out = String::new();
        for (position, &index) in order.iter().enumerate() {
            out.push_str(&text[gaps[position]]);
            out.push_str(&text[members[index].text]);
        }
        edits.push(PhpEdit { range, text: out });
    }
    // Drop edits nested in a rearranged range (inner classes move as text).
    edits.sort_by_key(|e| (e.range.start(), std::cmp::Reverse(e.range.end())));
    let mut result: Vec<PhpEdit> = Vec::new();
    for edit in edits {
        if result
            .last()
            .is_some_and(|last: &PhpEdit| last.range.contains_range(edit.range))
        {
            continue;
        }
        result.push(edit);
    }
    Ok(result)
}

/// Rearrange Code on a whole file.
pub fn rearrange_php(text: &str, style: &PhpStyle) -> Result<String, PhpFormatError> {
    let edits = php_rearrange_edits(text, style)?;
    Ok(apply(text, &edits))
}
