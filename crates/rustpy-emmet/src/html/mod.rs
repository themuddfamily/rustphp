//! HTML (markup) abbreviations: parse, unroll, resolve snippets, transform,
//! pretty-print.

mod format;
mod parse;
mod snippets;
mod tree;

use crate::expansion::{has_marker, Expansion};

/// Expands an HTML abbreviation such as `ul>li.item$*3`, `a[href=#]{Home}`,
/// `(header>nav)+main`, `table>.row*2>.cell*3`, `p>lorem10` or `!`.
///
/// Nested lines are indented with `indent` (e.g. `"\t"` or `"    "`). The
/// caret goes to the first empty attribute value, empty element or snippet
/// placeholder, or to the end when there is none. Returns `None` when `abbr`
/// is not a valid abbreviation (unbalanced brackets, stray whitespace,
/// operators without operands, tag names that are not names, more than
/// 10 000 generated elements, ...).
pub fn expand_html(abbr: &str, indent: &str) -> Option<Expansion> {
    expand_html_in(abbr, indent, None)
}

/// Like [`expand_html`], with `parent` naming the element the expansion will
/// be inserted into: it picks the implicit tag of top-level nameless
/// elements, so `.item` becomes `<li class="item"></li>` inside a `<ul>` and
/// `<span class="item"></span>` inside a `<p>`.
pub fn expand_html_in(abbr: &str, indent: &str, parent: Option<&str>) -> Option<Expansion> {
    let abbr = abbr.trim();
    if abbr.is_empty() || has_marker(abbr) {
        return None;
    }
    let items = parse::parse(abbr).ok()?;
    let mut convert = tree::Convert::new(tree::MAX_NODES);
    let nodes = convert.items(&items)?;
    let mut budget = convert.budget;
    let mut nodes = tree::resolve_snippets(nodes, &mut Vec::new(), &mut budget)?;
    tree::Transform::new().run(&mut nodes, parent.filter(|p| !p.is_empty()))?;
    let expansion = Expansion::from_marked(&format::render(&nodes, indent));
    (!expansion.text.trim().is_empty()).then_some(expansion)
}
