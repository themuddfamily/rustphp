//! Native PHP Quick Documentation (Ctrl+Q): the declaration at the caret
//! with its signature (resolved types), its PHPDoc rendered as Markdown
//! (`@param`/`@return`/`@throws`/`@deprecated`/`@see`/`@link`, inline
//! `{@link}`), inherited documentation (`{@inheritDoc}` and members without
//! a doc comment take the nearest documented declaration up the hierarchy)
//! and where it comes from (class, Composer package, runtime stubs).

use std::collections::HashSet;
use std::path::Path;

use rustphp_core::TextSize;
use rustphp_syntax::php::ast::{ClassLike, MethodDecl, PhpAstNode, PropertyDecl};
use rustphp_syntax::php::query::{doc_comment, is_declaration, significant_token_at};
use rustphp_syntax::php::PhpSyntaxNode;

use super::db::{MemberKind, MemberRef, PhpDb};
use super::model::{ClassInfo, ClassKind, Location, Visibility};
use super::names::NameContext;
use super::query::{resolve_at, Resolved};
use super::signature::{param_text, short_type};
use super::types::PhpType;

/// Quick Documentation for one declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpDocumentation {
    /// Markdown: a fenced `php` signature block, then the documentation.
    pub contents: String,
    /// Where the declaration comes from (`App\Models\User`, a package).
    pub origin: String,
}

/// The doc comment text of the declaration at `location`.
pub fn doc_comment_at(db: &PhpDb, location: &Location) -> Option<String> {
    let parse = db.parse(&location.path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, location.range.start())?;
    let decl = token.parent_ancestors().find(|node| {
        is_declaration(node)
            || node.kind().node() == Some(rustphp_syntax::php::PhpNodeKind::AnonymousClass)
    })?;
    doc_comment(&decl).map(|d| d.text().to_string())
}

fn visibility(v: Visibility) -> &'static str {
    match v {
        Visibility::Public => "public",
        Visibility::Protected => "protected",
        Visibility::Private => "private",
    }
}

fn class_signature(c: &ClassInfo, names: &NameContext) -> String {
    let mut s = String::new();
    if c.is_final {
        s.push_str("final ");
    }
    if c.is_abstract && c.kind == ClassKind::Class {
        s.push_str("abstract ");
    }
    if c.is_readonly {
        s.push_str("readonly ");
    }
    if c.anonymous_id().is_none() {
        s.push_str(match c.kind {
            ClassKind::Class => "class",
            ClassKind::Interface => "interface",
            ClassKind::Trait => "trait",
            ClassKind::Enum => "enum",
        });
        s.push(' ');
    }
    s.push_str(&c.name);
    if let Some(b) = &c.backing {
        s.push_str(": ");
        s.push_str(&b.to_string());
    }
    let short = |f: &String| short_type(&PhpType::named(f.clone()), names);
    if let Some(p) = &c.parent {
        s.push_str(" extends ");
        s.push_str(&short(p));
    }
    let interfaces: Vec<String> = c
        .interfaces
        .iter()
        .filter(|i| !(c.kind == ClassKind::Enum && matches!(i.as_str(), "UnitEnum" | "BackedEnum")))
        .map(short)
        .collect();
    if !interfaces.is_empty() {
        s.push_str(if c.kind == ClassKind::Interface {
            if c.parent.is_some() {
                ", "
            } else {
                " extends "
            }
        } else {
            " implements "
        });
        s.push_str(&interfaces.join(", "));
    }
    s
}

fn member_signature(m: &MemberRef, names: &NameContext) -> String {
    match m.kind {
        MemberKind::Method => {
            let method = m.method.as_ref();
            let mut s = String::new();
            if !m.magic {
                s.push_str(visibility(m.visibility));
                s.push(' ');
            }
            if method.is_some_and(|x| x.is_abstract) {
                s.push_str("abstract ");
            }
            if m.is_static {
                s.push_str("static ");
            }
            s.push_str("function ");
            s.push_str(&m.name);
            let params: Vec<String> = method
                .map(|x| x.params.iter().map(|p| param_text(p, names)).collect())
                .unwrap_or_default();
            s.push('(');
            s.push_str(&params.join(", "));
            s.push(')');
            if m.ty.is_known() && m.name != "__construct" {
                s.push_str(": ");
                s.push_str(&short_type(&m.ty, names));
            }
            s
        }
        MemberKind::Property => {
            let mut s = String::from(visibility(m.visibility));
            if m.is_static {
                s.push_str(" static");
            }
            if m.ty.is_known() {
                s.push(' ');
                s.push_str(&short_type(&m.ty, names));
            }
            s.push_str(" $");
            s.push_str(&m.name);
            s
        }
        MemberKind::Constant => {
            let mut s = format!("{} const ", visibility(m.visibility));
            if m.ty.is_known() {
                s.push_str(&short_type(&m.ty, names));
                s.push(' ');
            }
            s.push_str(&m.name);
            s
        }
        MemberKind::EnumCase => format!("case {}", m.name),
    }
}

/// The version and description of an installed Composer package, from
/// `vendor/composer/installed.json` (Composer 1 and 2 layouts).
fn installed_package(db: &PhpDb, path: &Path) -> Option<(String, String)> {
    let parts: Vec<_> = path.components().collect();
    let i = parts.iter().rposition(|c| c.as_os_str() == "vendor")?;
    let vendor: std::path::PathBuf = parts[..=i].iter().collect();
    let name = format!(
        "{}/{}",
        parts.get(i + 1)?.as_os_str().to_string_lossy(),
        parts.get(i + 2)?.as_os_str().to_string_lossy()
    );
    let text = db.source().read(&vendor.join("composer/installed.json"))?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let packages = json
        .get("packages")
        .and_then(|p| p.as_array())
        .or_else(|| json.as_array())?;
    let package = packages.iter().find(|p| {
        p.get("name")
            .and_then(|n| n.as_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(&name))
    })?;
    let version = package
        .get("pretty_version")
        .or_else(|| package.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let description = package
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Some((version, description))
}

/// `vendor/acme/tool` → `Composer package acme/tool`; runtime stubs → their extension.
fn package_of(path: &Path) -> Option<String> {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(i) = parts.iter().rposition(|p| p == "vendor") {
        if let (Some(a), Some(b)) = (parts.get(i + 1), parts.get(i + 2)) {
            if parts.len() > i + 3 {
                return Some(format!("Composer package {a}/{b}"));
            }
        }
    }
    if let Some(i) = parts
        .iter()
        .rposition(|p| rustphp_core::php_names::is_stubs_dir(p))
    {
        if let Some(ext) = parts.get(i + 1).filter(|_| parts.len() > i + 2) {
            return Some(format!("PHP runtime ({ext})"));
        }
    }
    None
}

/// Splits a PHPDoc tag body into its type (balanced over `<>`, `()`, `{}`,
/// `[]`, including `callable(int): void` return types) and the rest.
fn split_type(body: &str) -> (&str, &str) {
    let mut depth = 0i32;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'<' | b'(' | b'{' | b'[' => depth += 1,
            b'>' | b')' | b'}' | b']' => depth -= 1,
            b':' if depth == 0 && i > 0 && bytes[i - 1] == b')' => {
                // `callable(int): void` — the return type belongs to the type.
                let rest = &body[i + 1..];
                let skip = rest.len() - rest.trim_start().len();
                let (ret, after) = split_type(rest.trim_start());
                let end = i + 1 + skip + ret.len();
                let _ = after;
                return (&body[..end], &body[end..]);
            }
            c if c.is_ascii_whitespace() && depth <= 0 => {
                // `int | string` keeps going only through `|`/`&` joins.
                let rest = body[i..].trim_start();
                if rest.starts_with('|') || rest.starts_with('&') {
                    i += 1;
                    continue;
                }
                if body[..i].ends_with('|') || body[..i].ends_with('&') {
                    i += 1;
                    continue;
                }
                return (&body[..i], &body[i..]);
            }
            _ => {}
        }
        i += 1;
    }
    (body, "")
}

/// Strips the comment markers of a doc comment.
fn doc_lines(doc: &str) -> Vec<String> {
    let body = doc.trim().trim_start_matches("/**").trim_end_matches("*/");
    body.lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix('*').unwrap_or(t);
            html_to_markdown(t.strip_prefix(' ').unwrap_or(t).trim_end())
        })
        .collect()
}

/// The HTML that PHP runtime stubs and legacy PHPDoc use inside descriptions
/// (`<p>`, `<b>`, `<i>`, `<code>`, `<a href>`, `<br>`, entities) as Markdown;
/// unknown tags are dropped. Tag names are matched case-insensitively.
fn html_to_markdown(line: &str) -> String {
    if !line.contains('<') && !line.contains('&') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        // A bare `<` (e.g. `a < b`) is not markup.
        if !rest[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            out.push('<');
            rest = &rest[i + 1..];
            continue;
        }
        let Some(end) = rest[i..].find('>') else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let tag = &rest[i + 1..i + end];
        let lower = tag.trim().trim_end_matches('/').trim().to_ascii_lowercase();
        let name = lower.split_whitespace().next().unwrap_or("");
        // Only known HTML elements are markup; `array<int, string>` is a type.
        const KNOWN: &[&str] = &[
            "p",
            "div",
            "ul",
            "ol",
            "li",
            "blockquote",
            "pre",
            "br",
            "b",
            "strong",
            "i",
            "em",
            "code",
            "a",
        ];
        if !KNOWN.contains(&name.trim_start_matches('/')) {
            out.push('<');
            rest = &rest[i + 1..];
            continue;
        }
        rest = &rest[i + end + 1..];
        match name {
            "p" | "/p" | "div" | "/div" | "ul" | "/ul" | "ol" | "/ol" | "blockquote"
            | "/blockquote" | "pre" | "/pre" => {}
            "br" => out.push_str("  \n"),
            "li" => out.push_str("- "),
            "/li" => {}
            "b" | "/b" | "strong" | "/strong" => out.push_str("**"),
            "i" | "/i" | "em" | "/em" => out.push('*'),
            "code" | "/code" => out.push('`'),
            "a" => {
                let href = lower
                    .split_once("href=")
                    .map(|(_, v)| v.trim_matches(['"', '\'']).split_whitespace().next())
                    .and_then(|v| v)
                    .unwrap_or("")
                    .to_string();
                let label_end = rest.to_ascii_lowercase().find("</a>").unwrap_or(rest.len());
                let label = rest[..label_end].to_string();
                rest = &rest[label_end..];
                if href.is_empty() {
                    out.push_str(&label);
                } else {
                    out.push_str(&format!("[{label}]({href})"));
                }
            }
            _ => {}
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// `{@link url text}` → `[text](url)`, `{@see X}` → `` `X` ``.
fn inline_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{@") {
        out.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let inner = &rest[i + 2..i + end];
        let (tag, arg) = inner.split_once(char::is_whitespace).unwrap_or((inner, ""));
        let arg = arg.trim();
        match tag.to_ascii_lowercase().as_str() {
            "link" | "see" if arg.starts_with("http") => {
                let (url, label) = arg.split_once(char::is_whitespace).unwrap_or((arg, arg));
                out.push_str(&format!("[{}]({url})", label.trim()));
            }
            "link" | "see" => out.push_str(&format!("`{arg}`")),
            "inheritdoc" => {}
            _ => out.push_str(arg),
        }
        rest = &rest[i + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Whether a doc comment asks for the inherited documentation.
fn inherits(doc: &str) -> bool {
    let lower = doc.to_ascii_lowercase();
    lower.contains("@inheritdoc")
}

/// Renders a PHPDoc comment as Markdown.
pub fn render_doc(doc: &str) -> String {
    let lines = doc_lines(doc);
    let mut description: Vec<String> = Vec::new();
    let mut tags: Vec<(String, String)> = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix('@') {
            let (tag, body) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            tags.push((tag.to_ascii_lowercase(), body.trim().to_string()));
        } else if let Some((_, body)) = tags.last_mut() {
            if !line.trim().is_empty() {
                body.push(' ');
                body.push_str(line.trim());
            }
        } else {
            description.push(line);
        }
    }
    let mut out = inline_tags(description.join("\n").trim());
    let strip = |tag: &str| {
        tag.trim_start_matches("psalm-")
            .trim_start_matches("phpstan-")
            .to_string()
    };
    let section = |title: &str, items: Vec<String>, out: &mut String| {
        if items.is_empty() {
            return;
        }
        out.push_str(&format!("\n\n**{title}:**"));
        for i in items {
            out.push_str("\n- ");
            out.push_str(&i);
        }
    };
    let pick = |name: &str| -> Vec<String> {
        tags.iter()
            .filter(|(t, _)| {
                strip(t) == name && !t.starts_with("psalm-") && !t.starts_with("phpstan-")
            })
            .map(|(_, b)| b.clone())
            .collect()
    };
    let code = |text: &str| {
        // In the reader's reST-compatible renderer, a single-backtick span
        // interprets `T<A>` as a titled reference and discards `<A>`.
        if text.contains('<') && text.contains('>') {
            format!("``{text}``")
        } else {
            format!("`{text}`")
        }
    };
    let typed = |body: &str, with_var: bool| -> String {
        // The type runs to the first space outside `<…>`, `(…)`, `{…}`
        // (`array<int, string>`, `callable(int): void`, `array{a: int}`).
        let (ty, after) = split_type(body.trim_start());
        let mut words = after
            .trim_start()
            .splitn(if with_var { 2 } else { 1 }, char::is_whitespace);
        if with_var {
            let var = words.next().unwrap_or_default();
            let rest = words.next().unwrap_or_default();
            if ty.starts_with('$') {
                // `@param $name description` without a type.
                return format!(
                    "{} {}",
                    code(ty),
                    inline_tags(format!("{var} {rest}").trim())
                );
            }
            format!("{} {}", code(&format!("{ty} {var}")), inline_tags(rest))
                .trim()
                .to_string()
        } else {
            let rest = words.next().unwrap_or_default();
            format!("{} {}", code(ty), inline_tags(rest))
                .trim()
                .to_string()
        }
    };
    section(
        "Type",
        pick("var")
            .iter()
            .map(|body| {
                let (_, after) = split_type(body);
                typed(body, after.trim_start().starts_with('$'))
            })
            .collect(),
        &mut out,
    );
    let overloads: Vec<String> = pick("overload")
        .into_iter()
        .filter(|signature| !signature.trim().is_empty())
        .collect();
    if !overloads.is_empty() {
        out.push_str("\n\n**Overloads:**");
        for signature in overloads {
            // Keep complete signatures together: parameter defaults, callable
            // types and generic return types all contain meaningful whitespace.
            let fence = "`".repeat(
                signature
                    .split(|ch| ch != '`')
                    .map(str::len)
                    .max()
                    .unwrap_or(0)
                    .max(2)
                    + 1,
            );
            out.push_str(&format!("\n\n{fence}php\n{signature}\n{fence}"));
        }
    }
    section(
        "Parameters",
        pick("param").iter().map(|b| typed(b, true)).collect(),
        &mut out,
    );
    section(
        "Returns",
        pick("return").iter().map(|b| typed(b, false)).collect(),
        &mut out,
    );
    section(
        "Throws",
        pick("throws").iter().map(|b| typed(b, false)).collect(),
        &mut out,
    );
    // PHPStan/Psalm type assertions: the contract inference applies after the
    // call (`@phpstan-assert`) or on its true/false outcome.
    let mut assertions: Vec<String> = Vec::new();
    for (tag, body) in &tags {
        let when = match strip(tag).as_str() {
            "assert" => "",
            "assert-if-true" => " when it returns true",
            "assert-if-false" => " when it returns false",
            _ => continue,
        };
        let (ty, after) = split_type(body.trim_start());
        let Some(target) = after
            .split_whitespace()
            .next()
            .filter(|t| t.starts_with('$'))
        else {
            continue;
        };
        let line = format!("{} is {}{when}", code(target), code(ty));
        if !assertions.contains(&line) {
            assertions.push(line);
        }
    }
    section("Asserts", assertions, &mut out);
    let deprecated = pick("deprecated");
    if !deprecated.is_empty() {
        out.push_str("\n\n**Deprecated**");
        let text = deprecated.join(" ");
        if !text.trim().is_empty() {
            out.push_str(": ");
            out.push_str(&inline_tags(&text));
        }
    }
    let mut see: Vec<String> = pick("see")
        .into_iter()
        .chain(pick("link"))
        .map(|b| {
            let (target, label) = b.split_once(char::is_whitespace).unwrap_or((&b, ""));
            if target.starts_with("http") {
                let label = if label.trim().is_empty() {
                    target
                } else {
                    label.trim()
                };
                format!("[{label}]({target})")
            } else {
                let (target, label) = split_type(&b);
                format!("{} {}", code(target), label.trim())
                    .trim()
                    .to_string()
            }
        })
        .collect();
    see.dedup();
    section("See also", see, &mut out);
    for (title, tag) in [
        ("Since", "since"),
        ("Removed", "removed"),
        ("Author", "author"),
    ] {
        let v = pick(tag);
        if !v.is_empty() {
            out.push_str(&format!("\n\n**{title}:** {}", v.join(", ")));
        }
    }
    out.trim().to_string()
}

/// The class's own documentation or the nearest documented parent class.
fn class_doc(db: &PhpDb, class: &ClassInfo) -> Option<String> {
    let own = doc_comment_at(db, &class.location);
    if own.as_deref().is_some_and(|doc| !inherits(doc)) {
        return own;
    }
    let mut parent = class.parent.clone();
    let mut seen = HashSet::new();
    while let Some(fqn) = parent {
        if !seen.insert(fqn.to_ascii_lowercase()) || seen.len() > 24 {
            break;
        }
        let Some(ancestor) = db.class(&fqn) else {
            break;
        };
        if let Some(doc) = doc_comment_at(db, &ancestor.location) {
            if !inherits(&doc) {
                return Some(doc);
            }
        }
        parent = ancestor.parent.clone();
    }
    own
}

/// The doc comment of `m`, or of the nearest documented declaration of
/// the same member up the hierarchy (`{@inheritDoc}`, no doc comment).
fn member_doc(db: &PhpDb, m: &MemberRef) -> Option<String> {
    let own = if m.magic {
        m.method
            .as_ref()
            .map(|x| x.description.clone())
            .filter(|d| !d.trim().is_empty())
    } else {
        doc_comment_at(db, &m.location)
    };
    if own
        .as_deref()
        .is_some_and(|d| !inherits(d) && !d.trim().is_empty())
    {
        return own;
    }
    for (class, _) in db.hierarchy(&m.class.self_type()).iter().skip(1) {
        let location = match m.kind {
            MemberKind::Method => class
                .method(&m.name)
                .filter(|x| !x.magic)
                .map(|x| x.location.clone()),
            MemberKind::Property => class
                .property(&m.name)
                .filter(|x| {
                    !x.magic
                        && (class.kind == ClassKind::Trait || x.visibility != Visibility::Private)
                })
                .map(|x| x.location.clone()),
            _ => class.constant(&m.name).map(|x| x.location.clone()),
        };
        if let Some(doc) = location.and_then(|l| doc_comment_at(db, &l)) {
            if !inherits(&doc) {
                return Some(doc);
            }
        }
    }
    own
}

/// Class docs prefer the explicit parent chain. If it has no documented
/// declaration, one known trait/interface may supply the docs; two possible
/// sources, an absent dependency or a pathological hierarchy cannot.
fn inherited_class_doc(db: &PhpDb, class: &ClassInfo) -> Option<String> {
    let mut owners = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(class.fqn.to_ascii_lowercase());
    let mut parent = class.parent.clone();
    while let Some(fqn) = parent {
        if !seen.insert(fqn.to_ascii_lowercase()) || owners.len() >= 24 {
            return None;
        }
        let ancestor = db.class(&fqn)?;
        if let Some(doc) = doc_comment_at(db, &ancestor.location) {
            if !inherits(&doc) {
                let rendered = render_doc(&doc);
                if !rendered.is_empty() {
                    return Some(rendered);
                }
            }
        }
        parent = ancestor.parent.clone();
        owners.push(ancestor);
    }
    let mut pending = Vec::new();
    for owner in std::iter::once(class).chain(owners.iter().map(AsRef::as_ref)) {
        pending.extend(owner.interfaces.iter().cloned());
        pending.extend(owner.traits.iter().cloned());
    }
    let mut documented = None;
    while let Some(fqn) = pending.pop() {
        if pending.len() + seen.len() > 64 {
            return None;
        }
        if !seen.insert(fqn.to_ascii_lowercase()) {
            continue;
        }
        if seen.len() > 64 {
            return None;
        }
        let ancestor = db.class(&fqn)?;
        if !matches!(ancestor.kind, ClassKind::Interface | ClassKind::Trait) {
            return None;
        }
        if let Some(doc) = doc_comment_at(db, &ancestor.location) {
            if !inherits(&doc) {
                let rendered = render_doc(&doc);
                if !rendered.is_empty() {
                    if documented.is_some() {
                        return None;
                    }
                    documented = Some(rendered);
                }
            }
        }
        pending.extend(ancestor.interfaces.iter().cloned());
        pending.extend(ancestor.traits.iter().cloned());
    }
    documented
}

/// Reader-mode PHPDoc for a comment at `start`. An override with
/// `{@inheritDoc}` takes the nearest documented declaration in the known
/// hierarchy; an absent parent never silently produces an empty card.
pub fn reader_doc(db: &PhpDb, path: &Path, start: TextSize, literal: &str) -> String {
    let own = render_doc(literal);
    if !inherits(literal) {
        return own;
    }
    let inherited = || -> Option<String> {
        let root = db.parse(path)?.syntax_node();
        let model = db.file_model(path)?;
        let owner = |node: &PhpSyntaxNode| {
            let class = node.ancestors().find_map(ClassLike::cast)?;
            let name_range = class.name()?.syntax().text_range();
            model
                .classes
                .iter()
                .find(|class| class.location.range == name_range)
                .cloned()
        };
        for class in root.descendants().filter_map(ClassLike::cast) {
            if !doc_comment(class.syntax()).is_some_and(|doc| doc.text_range().start() == start) {
                continue;
            }
            let info = owner(class.syntax())?;
            return inherited_class_doc(db, &info);
        }
        for property in root.descendants().filter_map(PropertyDecl::cast) {
            if !doc_comment(property.syntax()).is_some_and(|doc| doc.text_range().start() == start)
            {
                continue;
            }
            let class = owner(property.syntax())?;
            let mut items = property.items();
            let name = items.next()?.name()?;
            if items.next().is_some() || class.property(&name).is_none() {
                return None;
            }
            let member = db.member(&class.self_type(), MemberKind::Property, &name)?;
            let doc = member_doc(db, &member)?;
            return (!inherits(&doc)).then(|| render_doc(&doc));
        }
        for method in root.descendants().filter_map(MethodDecl::cast) {
            if !doc_comment(method.syntax()).is_some_and(|doc| doc.text_range().start() == start) {
                continue;
            }
            let class = owner(method.syntax())?;
            let member = db.member(
                &class.self_type(),
                MemberKind::Method,
                &method.name()?.name(),
            )?;
            let doc = member_doc(db, &member)?;
            return (!inherits(&doc)).then(|| render_doc(&doc));
        }
        None
    }();
    inherited
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| {
            if own.is_empty() {
                "Inherited documentation unavailable.".into()
            } else {
                own
            }
        })
}

/// The PHP versions a runtime-stub declaration exists in, from its
/// PHPDoc, legacy availability attributes, or native `Since` / `Until`
/// attributes. Native upper bounds are rendered as exclusive.
pub fn availability(db: &PhpDb, location: &Location) -> Option<String> {
    let parse = db.parse(&location.path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, location.range.start())?;
    let decl = token.parent_ancestors().find(is_declaration)?;
    let mut bounds = availability_bounds(&decl);
    // A member cannot exist outside the lifetime of its declaring class,
    // even when the member's own stub has no PHPDoc or version attributes.
    if let Some(class) = decl.ancestors().skip(1).find_map(ClassLike::cast) {
        let (from, to, until) = availability_bounds(class.syntax());
        merge_version(&mut bounds.0, from, true);
        merge_version(&mut bounds.1, to, false);
        merge_version(&mut bounds.2, until, false);
    }
    render_availability(bounds)
}

fn merge_version(current: &mut Option<String>, incoming: Option<String>, latest: bool) {
    let Some(incoming) = incoming else { return };
    let parts = |version: &str| {
        version
            .split('.')
            .map(|part| part.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    let replace = current.as_ref().is_none_or(|value| {
        let mut left = parts(&incoming);
        let mut right = parts(value);
        let len = left.len().max(right.len());
        left.resize(len, 0);
        right.resize(len, 0);
        if latest {
            left > right
        } else {
            left < right
        }
    });
    if replace {
        *current = Some(incoming);
    }
}

#[cfg(test)]
fn declaration_availability(decl: &PhpSyntaxNode) -> Option<String> {
    render_availability(availability_bounds(decl))
}

fn availability_bounds(decl: &PhpSyntaxNode) -> (Option<String>, Option<String>, Option<String>) {
    let mut from = None;
    let mut to = None;
    let mut until = None;
    if let Some(doc) = doc_comment(decl) {
        for line in doc.text().lines() {
            let line = line
                .trim_start()
                .trim_start_matches(['/', '*'])
                .trim_start();
            let version = |text: &str| {
                text.split_whitespace()
                    .next()
                    .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
                    .map(str::to_owned)
            };
            if let Some(rest) = line.strip_prefix("@since ") {
                from = version(rest);
            }
            if let Some(rest) = line.strip_prefix("@removed ") {
                until = version(rest);
            }
        }
    }
    for group in decl
        .children()
        .filter_map(rustphp_syntax::php::ast::AttributeGroup::cast)
    {
        for attr in group.attributes() {
            let Some(name) = attr.name() else { continue };
            let name = name.text_name();
            let short = name.rsplit('\\').next().unwrap_or("");
            let native = matches!(name.trim_start_matches('\\'), "Since" | "Until");
            if !native && !rustphp_core::php_names::is_availability_attribute(short) {
                continue;
            }
            let Some(args) = attr.args() else { continue };
            for (index, arg) in args.args().enumerate() {
                let Some(rustphp_syntax::php::ast::Expr::Literal(value)) = arg.value() else {
                    continue;
                };
                let Some(token) = value.token() else { continue };
                let value = token.text().trim_matches(['\'', '"']).to_owned();
                if native {
                    if index == 0 {
                        if short == "Since" {
                            from = Some(value);
                        } else {
                            until = Some(value);
                        }
                    }
                    continue;
                }
                match (arg.name().map(|n| n.name()).as_deref(), index) {
                    (Some("from"), _) | (None, 0) => from = Some(value),
                    (Some("to"), _) | (None, 1) => to = Some(value),
                    _ => {}
                }
            }
        }
    }
    (from, to, until)
}

fn render_availability(
    (from, to, until): (Option<String>, Option<String>, Option<String>),
) -> Option<String> {
    // Prefer an inclusive upper bound only when it precedes the exclusive one.
    let mut earliest = until.clone();
    merge_version(&mut earliest, to.clone(), false);
    if let Some(until) = until.filter(|value| earliest.as_ref() == Some(value)) {
        return Some(match from {
            Some(from) => format!("**PHP:** {from} – before {until}"),
            None => format!("**PHP:** before {until}"),
        });
    }
    match (from, to) {
        (None, None) => None,
        (Some(f), None) => Some(format!("**PHP:** {f}+")),
        (None, Some(t)) => Some(format!("**PHP:** up to {t} (removed later)")),
        (Some(f), Some(t)) => Some(format!("**PHP:** {f} – {t}")),
    }
}

/// Quick Documentation for the symbol at `offset` of `path`.
pub fn documentation(db: &PhpDb, path: &Path, offset: TextSize) -> Option<PhpDocumentation> {
    let resolved = resolve_at(db, path, offset)?;
    let parse = db.parse(path)?;
    let names = NameContext::at(&parse.syntax_node(), offset);
    let (signature, doc, origin, location) = match &resolved {
        Resolved::Class { fqn, class } => {
            let class = class.as_ref()?;
            let doc = class_doc(db, class);
            let ns = fqn.rsplit_once('\\').map_or("", |(n, _)| n).to_string();
            (
                class_signature(class, &names),
                doc,
                ns,
                Some(class.location.clone()),
            )
        }
        Resolved::Function { function, .. } => {
            let f = function.as_ref()?;
            let params: Vec<String> = f.params.iter().map(|p| param_text(p, &names)).collect();
            let mut s = format!("function {}({})", f.name, params.join(", "));
            if f.return_type.is_known() {
                s.push_str(": ");
                s.push_str(&short_type(&f.return_type, &names));
            }
            let ns = f.fqn.rsplit_once('\\').map_or("", |(n, _)| n).to_string();
            (
                s,
                doc_comment_at(db, &f.location),
                ns,
                Some(f.location.clone()),
            )
        }
        Resolved::Constant { fqn, constant } => {
            let c = constant.as_ref()?;
            let s = format!(
                "const {}: {}",
                fqn.rsplit('\\').next().unwrap_or(fqn),
                short_type(&c.ty, &names)
            );
            (
                s,
                doc_comment_at(db, &c.location),
                String::new(),
                Some(c.location.clone()),
            )
        }
        Resolved::Member(m) => (
            member_signature(m, &names),
            member_doc(db, m),
            m.class.display_name().to_string(),
            Some(m.location.clone()),
        ),
        Resolved::Variable { name, ty } => (
            format!(
                "${name}: {}",
                if matches!(ty, PhpType::AnonymousClass(_)) {
                    "anonymous class".into()
                } else {
                    short_type(ty, &names)
                }
            ),
            None,
            String::new(),
            None,
        ),
    };
    let mut contents = format!("```php\n{signature}\n```\n");
    if let Some(doc) = doc {
        let rendered = if doc.trim_start().starts_with("/**") {
            render_doc(&doc)
        } else {
            doc.trim().to_string()
        };
        if !rendered.is_empty() {
            contents.push('\n');
            contents.push_str(&rendered);
            contents.push('\n');
        }
    }
    if let Some(note) = location.as_ref().and_then(|l| availability(db, l)) {
        contents.push('\n');
        contents.push_str(&note);
        contents.push('\n');
    }
    let mut origin_parts = vec![origin];
    if let Some(package) = location.as_ref().and_then(|l| package_of(&l.path)) {
        match location
            .as_ref()
            .and_then(|l| installed_package(db, &l.path))
        {
            Some((version, description)) => {
                origin_parts.push(if version.is_empty() {
                    package
                } else {
                    format!("{package} {version}")
                });
                if !description.is_empty() {
                    contents.push_str(&format!("\n*{}*\n", description.trim()));
                }
            }
            None => origin_parts.push(package),
        }
    }
    let origin = origin_parts
        .into_iter()
        .filter(|o| !o.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if let Some(metadata) = location
        .as_ref()
        .and_then(|location| super::deprecation::declaration(db, location))
    {
        contents.push_str(&metadata.documentation());
    }
    Some(PhpDocumentation { contents, origin })
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_version_boundaries_render_the_exclusive_end() {
        let parsed = rustphp_syntax::php::parse(
            r"<?php
#[\Since('8.1')]
#[\Until('8.4')]
function variant() {}
/** @since 7.4 */
function doc_version() {}
",
        );
        let declarations: Vec<_> = parsed
            .syntax_node()
            .descendants()
            .filter(|node| {
                node.kind().node() == Some(rustphp_syntax::php::PhpNodeKind::FunctionDecl)
            })
            .collect();
        assert_eq!(
            declaration_availability(&declarations[0]).as_deref(),
            Some("**PHP:** 8.1 – before 8.4")
        );
        assert_eq!(
            declaration_availability(&declarations[1]).as_deref(),
            Some("**PHP:** 7.4+")
        );
    }

    #[test]
    fn members_intersect_their_declaring_class_availability() {
        let db = PhpDb::new(Arc::new(MemorySource::new()));
        let text = r"<?php
#[\Since('8.1')]
#[\Until('8.4')]
class RuntimeFeature {
    public function undocumented(): void {}
    #[\Since('8.2')]
    public function newer(): void {}
    #[\Since('8.0')]
    public int $older;
    #[\Until('8.3')]
    public const EARLIER = 1;
    /** @since 8.0 */
    public function legacy(): void {}
}
#[\Since('8.1')]
class InclusiveFeature {
    #[\Until('8.4')]
    #[\RustPHP\Stub\PhpVersion(to: '8.2')]
    public function inclusive(): void {}
}
function unrelated(): void {}
";
        let path = Path::new("/p/stubs/runtime.php");
        db.set_overlay(path, text);
        for (name, expected) in [
            ("undocumented", Some("**PHP:** 8.1 – before 8.4")),
            ("newer", Some("**PHP:** 8.2 – before 8.4")),
            ("older", Some("**PHP:** 8.1 – before 8.4")),
            ("EARLIER", Some("**PHP:** 8.1 – before 8.3")),
            ("legacy", Some("**PHP:** 8.1 – before 8.4")),
            ("inclusive", Some("**PHP:** 8.1 – 8.2")),
            ("unrelated", None),
        ] {
            let location = Location {
                path: path.into(),
                range: rustphp_core::TextRange::at(
                    TextSize::new(text.find(name).unwrap() as u32),
                    TextSize::new(name.len() as u32),
                ),
            };
            assert_eq!(availability(&db, &location).as_deref(), expected, "{name}");
        }
    }

    #[test]
    fn stub_html_descriptions_render_as_markdown() {
        let md = super::render_doc(
            "/**\n * Applies the <b>callback</b> to the elements.\n * <p>\n * Returns <code>a &lt; b</code> when 1 < 2.<br>\n * Also 1 <2 and <3.\n * Returns array<int, User> items.\n * See <a href=\"https://php.net/x\">the manual</a>.\n * </p>\n * @param callable|null $callback <p>Callback to run.</p>\n * @param array<int, string> $map\n */",
        );
        assert!(
            md.contains("Applies the **callback** to the elements."),
            "{md}"
        );
        assert!(md.contains("Returns `a < b` when 1 < 2.  \n"), "{md}");
        assert!(md.contains("1 <2 and <3"), "{md}");
        assert!(md.contains("``array<int, string> $map``"), "{md}");
        assert!(md.contains("Returns array<int, User> items"), "{md}");
        assert!(md.contains("[the manual](https://php.net/x)"), "{md}");
        assert!(md.contains("$callback` Callback to run."), "{md}");
        assert!(!md.contains("<p>") && !md.contains("</p>"), "{md}");
    }

    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    #[test]
    fn overload_tags_render_complete_signatures() {
        let rendered = render_doc(
            r"/**
 * Finds extension data.
 * @overload function extension_fetch(string $name): array<int, string>
 * @overload public static function fetch(
 *     string $name, array $options = []): string|false
 * @overload
 * @param string $name Requested name.
 * @return string Primary result.
 */",
        );
        assert!(rendered.starts_with("Finds extension data."), "{rendered}");
        assert!(rendered.contains("**Overloads:**"), "{rendered}");
        assert!(
            rendered.contains(
                "```php\nfunction extension_fetch(string $name): array<int, string>\n```"
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains("```php\npublic static function fetch( string $name, array $options = []): string|false\n```"),
            "{rendered}"
        );
        assert_eq!(rendered.matches("```php").count(), 2, "{rendered}");
        assert!(rendered.contains("`string $name` Requested name."));
        assert!(rendered.contains("**Returns:**\n- `string` Primary result."));
        assert!(!rendered.contains("@overload"));
    }

    #[test]
    fn quick_documentation_shows_extension_function_and_method_overloads() {
        let text = r"<?php
/**
 * Retrieves a value.
 * @overload function extension_get(string $key, int $mode): string|false
 */
function extension_get(string $key): string {}
class ExtensionStore {
    /**
     * Stores values.
     * @overload public static function put(array $values): bool
     */
    public static function put(string $key, mixed $value): bool {}
}
extension_get('name');
ExtensionStore::put([]);
";
        let path = Path::new("/p/stubs/extension.php");
        let db = PhpDb::new(Arc::new(MemorySource::new()));
        db.set_overlay(path, text);
        for (needle, signature, overload) in [
            (
                "extension_get('name')",
                "function extension_get(string $key): string",
                "function extension_get(string $key, int $mode): string|false",
            ),
            (
                "put([])",
                // param_text omits mixed in the resolved primary signature.
                "public static function put(string $key, $value): bool",
                "public static function put(array $values): bool",
            ),
        ] {
            let docs = documentation(
                &db,
                path,
                TextSize::new((text.find(needle).unwrap() + 1) as u32),
            )
            .unwrap();
            assert!(
                docs.contents
                    .starts_with(&format!("```php\n{signature}\n```")),
                "{}",
                docs.contents
            );
            assert!(
                docs.contents
                    .contains(&format!("**Overloads:**\n\n```php\n{overload}\n```")),
                "{}",
                docs.contents
            );
        }
    }

    #[test]
    fn tag_types_keep_their_generic_arguments() {
        assert_eq!(
            split_type("array<int, string> $map The map"),
            ("array<int, string>", " $map The map")
        );
        assert_eq!(
            split_type("callable(int): void $cb"),
            ("callable(int): void", " $cb")
        );
        assert_eq!(split_type("int | null $x"), ("int | null", " $x"));
        let md = render_doc(
            "/**\n * @param array<int, User> $users The users\n * @return Collection<int, User>\n * @see Collection<int, User> Reference\n */",
        );
        assert!(md.contains("``array<int, User> $users`` The users"), "{md}");
        assert!(md.contains("``Collection<int, User>``"), "{md}");
        assert!(md.contains("``Collection<int, User>`` Reference"), "{md}");
        #[cfg(feature = "python")]
        {
            let blocks = crate::doc_blocks::render_text(&md);
            let code: Vec<&str> = blocks
                .iter()
                .filter_map(|b| match &b.kind {
                    crate::doc_blocks::BlockKind::Item { spans, .. } => Some(spans.as_slice()),
                    _ => None,
                })
                .flatten()
                .filter(|span| span.style == crate::doc_blocks::SpanStyle::Code)
                .map(|span| span.text.as_str())
                .collect();
            assert_eq!(
                code,
                [
                    "array<int, User> $users",
                    "Collection<int, User>",
                    "Collection<int, User>"
                ]
            );
        }
    }

    #[test]
    fn library_declarations_name_their_composer_package_version_and_description() {
        let dir = tempfile::tempdir().unwrap();
        let vendor = dir.path().join("vendor");
        let source = MemorySource::new();
        source.insert(
            vendor.join("composer/installed.json"),
            r#"{"packages": [{"name": "acme/tool", "version": "v2.1.0.0", "pretty_version": "v2.1.0", "description": "Tools for acme"}]}"#,
        );
        let db = PhpDb::new(Arc::new(source));
        let path = vendor.join("acme/tool/src/A.php");
        assert_eq!(
            package_of(&path).as_deref(),
            Some("Composer package acme/tool")
        );
        assert_eq!(
            installed_package(&db, &path),
            Some(("v2.1.0".into(), "Tools for acme".into()))
        );
        assert_eq!(
            package_of(&vendor.join("other/pkg/src/B.php")).as_deref(),
            Some("Composer package other/pkg")
        );
    }

    #[test]
    fn quick_documentation_inherits_class_docs_and_shows_installed_vendor_metadata() {
        let source = MemorySource::new();
        source.insert(
            "/p/vendor/acme/tool/src/Base.php",
            "<?php namespace Acme;\n/** Base summary. See {@link https://example.test/api the API}.\n * @see https://example.test/guide Guide\n */\nclass Base {}\n",
        );
        source.insert(
            "/p/vendor/composer/installed.json",
            r#"{"packages":[{"name":"acme/tool","pretty_version":"v2.1.0","description":"Tools for models."}]}"#,
        );
        source.insert(
            "/p/src/Child.php",
            "<?php namespace App;\n/** {@inheritDoc} */\nclass Child extends \\Acme\\Base {}\n",
        );
        let db = PhpDb::new(Arc::new(source));
        let main = "<?php namespace App;\nnew Child();\nnew \\Acme\\Base();\n";
        let path = Path::new("/p/src/main.php");
        db.set_overlay(path, main);
        let child = documentation(
            &db,
            path,
            TextSize::new((main.find("Child").unwrap() + 1) as u32),
        )
        .unwrap();
        assert!(
            child
                .contents
                .starts_with("```php\nclass Child extends \\Acme\\Base\n```"),
            "{}",
            child.contents
        );
        assert!(
            child.contents.contains("Base summary."),
            "{}",
            child.contents
        );
        assert!(child
            .contents
            .contains("[the API](https://example.test/api)"));
        assert!(!child.contents.contains("inheritDoc"));
        let base = documentation(
            &db,
            path,
            TextSize::new((main.rfind("Base").unwrap() + 1) as u32),
        )
        .unwrap();
        assert!(
            base.origin.contains("Composer package acme/tool v2.1.0"),
            "{}",
            base.origin
        );
        assert_eq!(base.contents.matches("*Tools for models.*").count(), 1);
        assert!(base
            .contents
            .contains("[Guide](https://example.test/guide)"));
    }

    #[test]
    fn reader_inherits_same_file_parent_docs_and_falls_back_safely() {
        let path = Path::new("/p/src/Models.php");
        let text = "<?php\nnamespace App;\nclass Base {\n    /**\n     * Finds a model.\n     * @return Collection<int, Model>\n     */\n    public function find(): object {}\n}\nclass Child extends Base {\n    /** {@inheritDoc} */\n    public function find(): object {}\n}\nclass Unknown extends \\External\\Base {\n    /** {@inheritDoc} */\n    public function find(): object {}\n}\n";
        let source = MemorySource::new();
        source.insert(path, text);
        let db = PhpDb::new(Arc::new(source));
        let doc = "/** {@inheritDoc} */";
        let first = text.find(doc).unwrap() as u32;
        let inherited = reader_doc(&db, path, TextSize::new(first), doc);
        assert!(inherited.contains("Finds a model."), "{inherited}");
        assert!(
            inherited.contains("``Collection<int, Model>``"),
            "{inherited}"
        );
        let second = text.rfind(doc).unwrap() as u32;
        assert_eq!(
            reader_doc(&db, path, TextSize::new(second), doc),
            "Inherited documentation unavailable."
        );
    }

    #[test]
    fn reader_inherits_class_and_property_docs_only_from_known_parents() {
        let path = Path::new("/p/src/Models.php");
        let text = "<?php\nnamespace App;\n/** Parent class. */\nclass Base {\n    /**\n     * Stores models.\n     * @var Collection<int, Model> $items\n     */\n    protected $items;\n}\n/** {@inheritDoc} */\nclass Child extends Base {\n    /** {@inheritDoc} */\n    protected $items;\n}\n/** {@inheritDoc} */\nclass Unknown extends \\Absent\\Base {\n    /** {@inheritDoc} */\n    protected $items;\n}\n";
        let source = MemorySource::new();
        source.insert(path, text);
        let db = PhpDb::new(Arc::new(source));
        let marker = "/** {@inheritDoc} */";
        let starts: Vec<_> = text
            .match_indices(marker)
            .map(|(at, _)| TextSize::new(at as u32))
            .collect();
        assert_eq!(starts.len(), 4);
        assert_eq!(reader_doc(&db, path, starts[0], marker), "Parent class.");
        let property = reader_doc(&db, path, starts[1], marker);
        assert!(property.contains("Stores models."), "{property}");
        assert!(
            property.contains("**Type:**\n- ``Collection<int, Model> $items``"),
            "{property}"
        );
        for &start in &starts[2..] {
            assert_eq!(
                reader_doc(&db, path, start, marker),
                "Inherited documentation unavailable."
            );
        }
    }

    #[test]
    fn reader_does_not_guess_ambiguous_or_private_property_inheritance() {
        let path = Path::new("/p/src/Fields.php");
        let text = "<?php\nclass Base {\n    /** Parent field. */\n    protected $items;\n    /** Private parent field. */\n    private $secret;\n}\nclass Child extends Base {\n    /** {@inheritDoc} */\n    protected $items, $other;\n    /** {@inheritDoc} */\n    protected $missing;\n    /** {@inheritDoc} */\n    private $secret;\n}\n";
        let source = MemorySource::new();
        source.insert(path, text);
        let db = PhpDb::new(Arc::new(source));
        for (at, _) in text.match_indices("/** {@inheritDoc} */") {
            assert_eq!(
                reader_doc(&db, path, TextSize::new(at as u32), "/** {@inheritDoc} */"),
                "Inherited documentation unavailable."
            );
        }
    }

    #[test]
    fn reader_inherits_cross_file_class_and_property_after_parent_edit() {
        let parent_path = Path::new("/p/vendor/acme/Base.php");
        let child_path = Path::new("/p/src/Child.php");
        let parent = "<?php\nnamespace Acme;\n/** Parent class. */\nclass Base {\n    /**\n     * Parent field.\n     * @var array<int, Model>\n     */\n    protected $items;\n}\n";
        let child = "<?php\nnamespace App;\n/** {@inheritDoc} */\nclass Child extends \\Acme\\Base {\n    /** {@inheritDoc} */\n    protected $items;\n}\n";
        let source = MemorySource::new();
        source.insert(parent_path, parent);
        source.insert(child_path, child);
        let db = PhpDb::new(Arc::new(source));
        let marker = "/** {@inheritDoc} */";
        let starts: Vec<_> = child
            .match_indices(marker)
            .map(|(at, _)| TextSize::new(at as u32))
            .collect();
        assert_eq!(
            reader_doc(&db, child_path, starts[0], marker),
            "Parent class."
        );
        let property = reader_doc(&db, child_path, starts[1], marker);
        assert!(property.contains("Parent field."), "{property}");
        assert!(property.contains("``array<int, Model>``"), "{property}");
        db.set_overlay(
            parent_path,
            &parent
                .replace("Parent class.", "Updated class.")
                .replace("Parent field.", "Updated field."),
        );
        assert_eq!(
            reader_doc(&db, child_path, starts[0], marker),
            "Updated class."
        );
        assert!(reader_doc(&db, child_path, starts[1], marker).contains("Updated field."));
    }

    #[test]
    fn reader_class_docs_use_one_known_trait_or_interface_after_parent() {
        let path = Path::new("/p/src/Reader.php");
        let text = "<?php\nnamespace App;\n/**\n * Trait docs.\n * @see Collection<int, Model>\n */\ntrait HasDocs {}\n/** Interface docs. */\ninterface Contract {}\n/** Parent docs. */\nclass Base {}\n/** {@inheritDoc} */\nclass ViaTrait { use HasDocs; }\n/** {@inheritDoc} */\nclass ViaInterface implements Contract {}\n/** {@inheritDoc} */\nclass ParentWins extends Base implements Contract { use HasDocs; }\n/** {@inheritDoc} */\nclass Ambiguous implements Contract { use HasDocs; }\n/** {@inheritDoc} */\nclass Missing implements \\Optional\\Contract { use HasDocs; }\n";
        let source = MemorySource::new();
        source.insert(path, text);
        let db = PhpDb::new(Arc::new(source));
        let marker = "/** {@inheritDoc} */";
        let starts: Vec<_> = text
            .match_indices(marker)
            .map(|(at, _)| TextSize::new(at as u32))
            .collect();
        assert_eq!(starts.len(), 5);
        let via_trait = reader_doc(&db, path, starts[0], marker);
        assert!(via_trait.contains("Trait docs."), "{via_trait}");
        assert!(
            via_trait.contains("``Collection<int, Model>``"),
            "{via_trait}"
        );
        assert_eq!(reader_doc(&db, path, starts[1], marker), "Interface docs.");
        assert_eq!(reader_doc(&db, path, starts[2], marker), "Parent docs.");
        for &start in &starts[3..] {
            assert_eq!(
                reader_doc(&db, path, start, marker),
                "Inherited documentation unavailable."
            );
        }
    }

    #[test]
    fn reader_class_docs_cross_files_refresh_and_handle_cycles() {
        let trait_path = Path::new("/p/vendor/acme/HasDocs.php");
        let interface_path = Path::new("/p/vendor/acme/Contract.php");
        let child_path = Path::new("/p/src/Child.php");
        let trait_text = "<?php\nnamespace Acme;\n/** Trait summary. */\ntrait HasDocs {}\n";
        let child = "<?php\nnamespace App;\n/** {@inheritDoc} */\nclass Child implements \\Acme\\Contract { use \\Acme\\HasDocs; }\n";
        let source = MemorySource::new();
        source.insert(trait_path, trait_text);
        source.insert(
            interface_path,
            "<?php namespace Acme; interface Contract {}\n",
        );
        source.insert(child_path, child);
        let db = PhpDb::new(Arc::new(source));
        let marker = "/** {@inheritDoc} */";
        let start = TextSize::new(child.find(marker).unwrap() as u32);
        assert_eq!(reader_doc(&db, child_path, start, marker), "Trait summary.");
        db.set_overlay(
            trait_path,
            &trait_text.replace("Trait summary.", "Updated summary."),
        );
        assert_eq!(
            reader_doc(&db, child_path, start, marker),
            "Updated summary."
        );
        db.set_overlay(
            interface_path,
            "<?php namespace Acme; /** Another summary. */ interface Contract {}\n",
        );
        assert_eq!(
            reader_doc(&db, child_path, start, marker),
            "Inherited documentation unavailable."
        );

        let cycle_path = Path::new("/p/src/Cycle.php");
        let cycle = "<?php\ntrait A { use B; }\ntrait B { use A; }\n/** {@inheritDoc} */\nclass Cycle { use A; }\n";
        let source = MemorySource::new();
        source.insert(cycle_path, cycle);
        let cycle_db = PhpDb::new(Arc::new(source));
        let start = TextSize::new(cycle.find(marker).unwrap() as u32);
        assert_eq!(
            reader_doc(&cycle_db, cycle_path, start, marker),
            "Inherited documentation unavailable."
        );
    }

    #[test]
    fn renders_phpdoc_with_tags_links_and_inherited_docs() {
        let doc = "/**\n * Finds a user by id.\n * See {@link https://example.org the guide}.\n *\n * @param int $id The id\n *   (positive).\n * @return User|null\n * @throws NotFound when missing\n * @deprecated use lookup()\n * @see lookup()\n */";
        let md = render_doc(doc);
        assert!(
            md.starts_with("Finds a user by id.\nSee [the guide](https://example.org)."),
            "{md}"
        );
        assert!(
            md.contains("**Parameters:**\n- `int $id` The id (positive)."),
            "{md}"
        );
        assert!(md.contains("**Returns:**\n- `User|null`"), "{md}");
        let asserts = render_doc(
            "/**\n * @phpstan-assert !null $this->getFoo()\n * @psalm-assert-if-true =int $value\n * @phpstan-assert-if-false array<int, string> $rows['ids'] reason\n * @assert !null $this->getFoo()\n */",
        );
        assert!(
            asserts.contains("**Asserts:**\n- `$this->getFoo()` is `!null`\n"),
            "{asserts}"
        );
        assert!(
            asserts.contains("- `$value` is `=int` when it returns true"),
            "{asserts}"
        );
        assert!(
            asserts.contains("- `$rows['ids']` is ``array<int, string>`` when it returns false"),
            "{asserts}"
        );
        assert_eq!(asserts.matches("getFoo()").count(), 1, "{asserts}");
        assert!(
            md.contains("**Throws:**\n- `NotFound` when missing"),
            "{md}"
        );
        assert!(md.contains("**Deprecated**: use lookup()"), "{md}");
        assert!(md.contains("**See also:**\n- `lookup()`"), "{md}");

        let source = MemorySource::new();
        source.insert(
            "/p/vendor/acme/repo/src/Base.php",
            "<?php namespace Acme;\nabstract class Base {\n /**\n  * Saves the model.\n  * @return bool\n  */\n public function save(array $options = []): bool {}\n}\n",
        );
        source.insert(
            "/p/src/User.php",
            "<?php namespace App;\nuse Acme\\Base;\n/** A user. */\nfinal class User extends Base implements \\JsonSerializable {\n /** {@inheritDoc} */\n public function save(array $options = []): bool {}\n}\n",
        );
        source.insert(
            "/p/vendor/composer/installed.json",
            r#"{"packages": [{"name": "acme/repo", "pretty_version": "v2.1.0", "description": "Repositories for Acme."}]}"#,
        );
        let db = PhpDb::new(Arc::new(source));
        let text = "<?php namespace App;\n$u = new User();\n$u->save();\n";
        db.set_overlay("/p/src/main.php", text);
        let at = |needle: &str| TextSize::new(text.find(needle).unwrap() as u32 + 1);
        let d = documentation(&db, Path::new("/p/src/main.php"), at("save")).unwrap();
        assert!(
            d.contents
                .starts_with("```php\npublic function save(array $options = []): bool\n```"),
            "{}",
            d.contents
        );
        assert!(
            d.contents.contains("Saves the model."),
            "inherited: {}",
            d.contents
        );
        assert_eq!(d.origin, "App\\User");
        let d = documentation(&db, Path::new("/p/src/main.php"), at("User()")).unwrap();
        assert!(
            d.contents.starts_with("```php\nfinal class User extends \\Acme\\Base implements \\JsonSerializable\n```\n\nA user."),
            "{}",
            d.contents
        );
        // Bundled-stub availability.
        let stub = &rustphp_index::php::stubs::expand_stub_names(
            "<?php\n#[@AVAILABLE@(from: '8.0')]\nfunction str_contains(string $haystack, string $needle): bool {}\n",
        );
        db.set_overlay("/p/stubs/standard.php", stub);
        let loc = Location {
            path: "/p/stubs/standard.php".into(),
            range: rustphp_core::TextRange::at(
                TextSize::new(stub.find("str_contains").unwrap() as u32),
                TextSize::new(12),
            ),
        };
        assert_eq!(availability(&db, &loc).as_deref(), Some("**PHP:** 8.0+"));
        let base = "<?php namespace App;\nuse Acme\\Base;\nBase::class;\n";
        db.set_overlay("/p/src/b.php", base);
        let d = documentation(
            &db,
            Path::new("/p/src/b.php"),
            TextSize::new(base.find("Base::").unwrap() as u32 + 1),
        )
        .unwrap();
        assert_eq!(d.origin, "Acme · Composer package acme/repo v2.1.0");
        assert!(
            d.contents.contains("*Repositories for Acme.*"),
            "{}",
            d.contents
        );
        assert!(
            d.contents.starts_with("```php\nabstract class Base\n```"),
            "{}",
            d.contents
        );
    }
}
