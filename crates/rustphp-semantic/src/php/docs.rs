//! Native PHP Quick Documentation (Ctrl+Q): the declaration at the caret
//! with its signature (resolved types), its PHPDoc rendered as Markdown
//! (`@param`/`@return`/`@throws`/`@deprecated`/`@see`/`@link`, inline
//! `{@link}`), inherited documentation (`{@inheritDoc}` and members without
//! a doc comment take the nearest documented declaration up the hierarchy)
//! and where it comes from (class, Composer package, runtime stubs).

use std::path::Path;

use rustphp_core::TextSize;
use rustphp_syntax::php::query::{doc_comment, is_declaration, significant_token_at};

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
    let decl = token.parent_ancestors().find(is_declaration)?;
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
    s.push_str(match c.kind {
        ClassKind::Class => "class",
        ClassKind::Interface => "interface",
        ClassKind::Trait => "trait",
        ClassKind::Enum => "enum",
    });
    s.push(' ');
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

/// `vendor/acme/tool` → `acme/tool`; runtime stubs → their extension.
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
        .rposition(|p| p == "rustphp-stubs" || p == "stubs")
    {
        if let Some(ext) = parts.get(i + 1).filter(|_| parts.len() > i + 2) {
            return Some(format!("PHP runtime ({ext})"));
        }
    }
    None
}

/// Strips the comment markers of a doc comment.
fn doc_lines(doc: &str) -> Vec<String> {
    let body = doc.trim().trim_start_matches("/**").trim_end_matches("*/");
    body.lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix('*').unwrap_or(t);
            t.strip_prefix(' ').unwrap_or(t).trim_end().to_string()
        })
        .collect()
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
    let typed = |body: &str, with_var: bool| -> String {
        let mut words = body.splitn(if with_var { 3 } else { 2 }, char::is_whitespace);
        let ty = words.next().unwrap_or_default();
        if with_var {
            let var = words.next().unwrap_or_default();
            let rest = words.next().unwrap_or_default();
            if ty.starts_with('$') {
                // `@param $name description` without a type.
                return format!("`{ty}` {}", inline_tags(format!("{var} {rest}").trim()));
            }
            format!("`{ty} {var}` {}", inline_tags(rest))
                .trim()
                .to_string()
        } else {
            let rest = words.next().unwrap_or_default();
            format!("`{ty}` {}", inline_tags(rest)).trim().to_string()
        }
    };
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
                format!("`{target}` {}", label.trim()).trim().to_string()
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
                .filter(|x| !x.magic)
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

/// The PHP versions a runtime-stub declaration exists in, from its
/// `#[rustphpStubsElementAvailable(from: '8.0', to: '8.3')]` attribute
/// (bundled rustphp-stubs): "**PHP:** 8.0+", "**PHP:** 7.0 – 8.3".
pub fn availability(db: &PhpDb, location: &Location) -> Option<String> {
    let parse = db.parse(&location.path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, location.range.start())?;
    let decl = token.parent_ancestors().find(is_declaration)?;
    let mut from = None;
    let mut to = None;
    for group in decl
        .children()
        .filter(|c| c.kind().node() == Some(rustphp_syntax::php::PhpNodeKind::AttributeGroup))
    {
        let text = group.text().to_string();
        if !text.contains("rustphpStubsElementAvailable") {
            continue;
        }
        let quoted = |key: &str| -> Option<String> {
            let at = text.find(key)?;
            let rest = &text[at + key.len()..];
            let rest = rest.trim_start().strip_prefix(':')?.trim_start();
            let q = rest.chars().next()?;
            let body = &rest[1..];
            Some(body[..body.find(q)?].to_string())
        };
        from = quoted("from").or(from);
        to = quoted("to").or(to);
        if from.is_none() && to.is_none() {
            // Positional: `#[rustphpStubsElementAvailable('8.0')]`.
            if let Some(open) = text.find("('") {
                let body = &text[open + 2..];
                from = body.find('\'').map(|e| body[..e].to_string());
            }
        }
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
            let doc = doc_comment_at(db, &class.location);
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
            m.class.fqn.clone(),
            Some(m.location.clone()),
        ),
        Resolved::Variable { name, ty } => (
            format!("${name}: {}", short_type(ty, &names)),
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
    Some(PhpDocumentation { contents, origin })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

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
        let stub = "<?php\n#[rustphpStubsElementAvailable(from: '8.0')]\nfunction str_contains(string $haystack, string $needle): bool {}\n";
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
