//! Bounded static DQL name resolution. No SQL/table guessing or query execution.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Entity,
    Field(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub target: Target,
    pub start: usize,
    pub prefix: String,
}
#[derive(Clone)]
struct Token {
    text: String,
    start: usize,
    end: usize,
    scope: usize,
}
struct Scope {
    parent: Option<usize>,
    aliases: BTreeMap<String, Option<String>>,
}
/// Decode one static PHP literal, retaining a source boundary for every byte.
/// Unsupported escapes/interpolation fail closed rather than shifting edits.
pub fn literal(text: &str) -> Option<(String, Vec<usize>)> {
    let quote = *text.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') || text.as_bytes().last() != Some(&quote) {
        return None;
    }
    let mut out = String::new();
    let mut map = vec![1];
    let mut i = 1;
    while i + 1 < text.len() {
        let b = text.as_bytes()[i];
        if quote == b'"' && b == b'$' {
            return None;
        }
        if b == b'\\' {
            if i + 1 >= text.len() - 1 {
                return None;
            }
            let next = *text.as_bytes().get(i + 1)?;
            if next == b'\\' || next == quote {
                out.push(next as char);
                i += 2;
                map.push(i);
                continue;
            }
            if quote == b'"' {
                return None;
            }
        }
        let ch = text[i..].chars().next()?;
        out.push(ch);
        for n in 1..=ch.len_utf8() {
            map.push(i + n);
        }
        i += ch.len_utf8();
    }
    Some((out, map))
}
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'\\') || b >= 128
}
fn tokens(src: &str) -> Option<(Vec<Token>, Vec<Scope>)> {
    if src.len() > 64 * 1024 {
        return None;
    }
    let mut out = Vec::new();
    let mut scopes = vec![Scope {
        parent: None,
        aliases: BTreeMap::new(),
    }];
    let mut stack = Vec::new();
    let mut scope = 0;
    let mut i = 0;
    while i < src.len() {
        let b = src.as_bytes()[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if b == b'\'' {
            i += 1;
            loop {
                let n = *src.as_bytes().get(i)?;
                i += 1;
                if n == b'\'' {
                    if src.as_bytes().get(i) == Some(&b'\'') {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
        } else if b == b'(' {
            i += 1;
            let rest = src[i..].trim_start();
            let sub = rest
                .get(..6)
                .is_some_and(|s| s.eq_ignore_ascii_case("select"))
                && rest.as_bytes().get(6).is_none_or(|b| !word(*b));
            stack.push(scope);
            if sub {
                let parent = scope;
                scope = scopes.len();
                scopes.push(Scope {
                    parent: Some(parent),
                    aliases: BTreeMap::new(),
                });
            }
        } else if b == b')' {
            scope = stack.pop()?;
            i += 1;
        } else if word(b) {
            i += 1;
            while i < src.len() && word(src.as_bytes()[i]) {
                i += 1;
            }
        } else if b == b'-' && src.as_bytes().get(i + 1) == Some(&b'-') {
            i = src[i..].find('\n').map_or(src.len(), |n| i + n);
        } else if b == b'/' && src.as_bytes().get(i + 1) == Some(&b'*') {
            i += 2;
            i += src[i..].find("*/")? + 2;
        } else if matches!(b, b'"' | b'`' | b';') {
            return None;
        } else {
            i += 1;
        }
        out.push(Token {
            text: src[start..i].into(),
            start,
            end: i,
            scope,
        });
        if out.len() > 8192 || stack.len() > 32 {
            return None;
        }
    }
    if !stack.is_empty() {
        return None;
    }
    Some((out, scopes))
}
fn keyword(s: &str) -> bool {
    [
        "where", "join", "left", "inner", "outer", "with", "on", "order", "group", "having", "set",
        "index", "by", "as", "select", "from", "update", "delete", "and", "or",
    ]
    .iter()
    .any(|k| s.eq_ignore_ascii_case(k))
}
fn lookup(scopes: &[Scope], mut s: usize, name: &str) -> Option<String> {
    loop {
        if let Some(v) = scopes[s].aliases.get(name) {
            return v.clone();
        }
        s = scopes[s].parent?;
    }
}
fn bind(scopes: &mut [Scope], s: usize, name: &str, entity: Option<String>) {
    let aliases = &mut scopes[s].aliases;
    if aliases.contains_key(name) {
        aliases.insert(name.into(), None);
    } else {
        aliases.insert(name.into(), entity);
    }
}
fn association(db: &PhpDb, doctrine: &Doctrine, entity: &str, field: &str) -> Option<String> {
    let e = doctrine.entity(db, entity)?;
    let a = e.associations.iter().find(|a| a.name == field)?;
    let target = a.target.clone()?;
    doctrine.entity(db, &target).map(|e| e.class)
}
/// Resolve a caret in decoded DQL. FROM declarations are collected before
/// expressions so SELECT fields work even though FROM follows the caret.
pub fn context(db: &PhpDb, doctrine: &Doctrine, src: &str, caret: usize) -> Option<Context> {
    if caret > src.len() || !src.is_char_boundary(caret) {
        return None;
    }
    let (ts, mut scopes) = tokens(src)?;
    if !ts.first().is_some_and(|t| {
        ["select", "update", "delete"]
            .iter()
            .any(|k| t.text.eq_ignore_ascii_case(k))
    }) {
        return None;
    }
    if ts.iter().any(|t| {
        t.start < caret
            && caret < t.end
            && (t.text.starts_with('\'') || t.text.starts_with("--") || t.text.starts_with("/*"))
    }) {
        return None;
    }
    let mut selects = BTreeMap::<usize, usize>::new();
    for t in &ts {
        if t.text.eq_ignore_ascii_case("select") {
            let count = selects.entry(t.scope).or_default();
            *count += 1;
            if *count > 1 {
                return None;
            }
        }
    }
    let mut entities = Vec::new();
    let mut joins = Vec::new();
    for (i, t) in ts.iter().enumerate() {
        if i > 0 && matches!(ts[i - 1].text.as_str(), "." | ":") {
            continue;
        }
        let root = t.text.eq_ignore_ascii_case("from") || t.text.eq_ignore_ascii_case("update");
        let join = t.text.eq_ignore_ascii_case("join");
        if !root && !join {
            continue;
        }
        let mut j = i + 1;
        loop {
            let Some(first) = ts.get(j) else {
                break;
            };
            if first.scope != t.scope || !first.text.as_bytes().first().is_some_and(|b| word(*b)) {
                break;
            }
            let mut path = vec![first.text.clone()];
            let begin = first.start;
            let mut end = first.end;
            j += 1;
            while ts.get(j).is_some_and(|t| t.text == ".") {
                let Some(field) = ts.get(j + 1) else {
                    break;
                };
                if path.len() >= 32 {
                    return None;
                }
                path.push(field.text.clone());
                end = field.end;
                j += 2;
            }
            if root && path.len() != 1 {
                return None;
            }
            if root || join && path.len() == 1 {
                entities.push((begin, end, path[0].clone()));
            }
            if ts.get(j).is_some_and(|t| t.text.eq_ignore_ascii_case("as")) {
                j += 1;
            }
            let alias = ts.get(j).filter(|a| {
                a.scope == t.scope
                    && !keyword(&a.text)
                    && a.text.as_bytes().first().is_some_and(|b| word(*b))
            });
            if let Some(alias) = alias {
                if join {
                    joins.push((t.scope, alias.text.clone(), path));
                } else {
                    let e = doctrine.entity(db, &path[0]).map(|e| e.class);
                    bind(&mut scopes, t.scope, &alias.text, e);
                }
                j += 1;
            }
            if root && ts.get(j).is_some_and(|t| t.text == ",") {
                j += 1;
                continue;
            }
            break;
        }
    }
    // JOIN paths may depend on previous joins. Reject unresolved aliases rather
    // than borrowing an identically named alias from an unrelated query.
    // Outer query joins must exist before correlated joins in a SELECT
    // subquery, which can occur earlier in source than the outer FROM.
    joins.sort_by_key(|(scope, _, _)| *scope);
    for (s, alias, path) in joins {
        let mut entity = if path.len() == 1 {
            doctrine.entity(db, &path[0]).map(|e| e.class)
        } else {
            lookup(&scopes, s, &path[0])
        };
        for field in &path[1..] {
            entity = entity.and_then(|e| association(db, doctrine, &e, field));
        }
        bind(&mut scopes, s, &alias, entity);
    }
    let start = src[..caret]
        .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '\\' | '.')))
        .map_or(0, |i| i + 1);
    let tail = &src[start..caret];
    if let Some((a, rest)) = tail.split_once('.') {
        let scope = ts
            .iter()
            .find(|t| t.start <= start && start < t.end)
            .map_or(0, |t| t.scope);
        let mut entity = lookup(&scopes, scope, a)?;
        let mut parts = rest.split('.').collect::<Vec<_>>();
        let prefix = parts.pop()?;
        for part in parts {
            entity = association(db, doctrine, &entity, part)?;
        }
        return Some(Context {
            target: Target::Field(entity),
            start: caret - prefix.len(),
            prefix: prefix.into(),
        });
    }
    if entities.iter().any(|(s, e, _)| *s <= caret && caret <= *e)
        || ts.iter().rev().find(|t| t.end <= start).is_some_and(|t| {
            t.text.eq_ignore_ascii_case("from")
                || t.text.eq_ignore_ascii_case("update")
                || t.text.eq_ignore_ascii_case("join")
        })
    {
        return Some(Context {
            target: Target::Entity,
            start,
            prefix: tail.into(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    fn fixture() -> (PhpDb, Doctrine) {
        let source = MemorySource::new();
        source.insert(
            "/src/User.php",
            r#"<?php namespace App\Entity; use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity] class User {
#[ORM\Column] private string $name;
#[ORM\ManyToOne(targetEntity: Team::class)] private Team $team;
}"#,
        );
        source.insert(
            "/src/Team.php",
            r#"<?php namespace App\Entity; use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity] class Team { #[ORM\Column] private string $title; }"#,
        );
        (
            PhpDb::new(Arc::new(source)),
            Doctrine::new(Path::new("/nonexistent-dql-fixture")),
        )
    }
    fn at(db: &PhpDb, d: &Doctrine, query: &str, needle: &str) -> Context {
        let caret = query.find(needle).unwrap() + needle.len();
        context(db, d, query, caret).unwrap()
    }
    #[test]
    fn select_forward_roots_join_aliases_and_association_paths() {
        let (db, d) = fixture();
        let q =
            r"SELECT u.na, t.ti FROM App\Entity\User u LEFT JOIN u.team t WHERE u.team.ti = :title";
        assert_eq!(
            at(&db, &d, q, "u.na").target,
            Target::Field(r"App\Entity\User".into())
        );
        assert_eq!(
            at(&db, &d, q, "t.ti").target,
            Target::Field(r"App\Entity\Team".into())
        );
        let ctx = at(&db, &d, q, "u.team.ti");
        assert_eq!(ctx.target, Target::Field(r"App\Entity\Team".into()));
        assert_eq!(&q[ctx.start..ctx.start + ctx.prefix.len()], "ti");
        let q = r"SELECT u FROM App\Entity\User u JOIN u.";
        assert_eq!(
            at(&db, &d, q, "u.").target,
            Target::Field(r"App\Entity\User".into())
        );
    }
    #[test]
    fn scoped_shadowing_correlation_and_ambiguous_aliases() {
        let (db, d) = fixture();
        let q = r"SELECT u.na FROM App\Entity\User u WHERE EXISTS (SELECT u.ti FROM App\Entity\Team u WHERE u.ti = 'u.na') AND u.na = :name";
        assert_eq!(
            at(&db, &d, q, "SELECT u.ti").target,
            Target::Field(r"App\Entity\Team".into())
        );
        let pos = q.rfind("u.na").unwrap() + 4;
        assert_eq!(
            context(&db, &d, q, pos).unwrap().target,
            Target::Field(r"App\Entity\User".into())
        );
        assert!(context(&db, &d, q, q.find("'u.na'").unwrap() + 5).is_none());
        let q = r"SELECT u FROM App\Entity\User u WHERE EXISTS (SELECT t FROM App\Entity\Team t WHERE t.title = u.na)";
        assert_eq!(
            at(&db, &d, q, "u.na").target,
            Target::Field(r"App\Entity\User".into())
        );
        let q = r"SELECT u.na FROM App\Entity\User u, App\Entity\Team u";
        assert!(context(&db, &d, q, 11).is_none());
    }
    #[test]
    fn declarations_update_delete_comments_and_unknowns() {
        let (db, d) = fixture();
        for q in [
            r"UPDATE App\Entity\User u SET u.na = :name",
            r"DELETE FROM App\Entity\User u WHERE u.na = :name",
        ] {
            assert_eq!(
                at(&db, &d, q, "u.na").target,
                Target::Field(r"App\Entity\User".into())
            );
            assert_eq!(at(&db, &d, q, r"App\Entity\Us").target, Target::Entity);
        }
        assert_eq!(
            context(&db, &d, "SELECT u FROM ", 14).unwrap().target,
            Target::Entity
        );
        let q = r"SELECT u FROM App\Entity\User u WHERE u.unknown.field = 1";
        assert!(context(&db, &d, q, q.find("field").unwrap() + 5).is_none());
        let q = r"SELECT u FROM App\Entity\User u /* JOIN u.team t WHERE t.ti */";
        assert!(context(&db, &d, q, q.find("t.ti").unwrap() + 4).is_none());
        assert!(context(&db, &d, &"a".repeat(65537), 1).is_none());
    }
    #[test]
    fn literal_boundaries_are_original_php_bytes() {
        let raw = r#"'SELECT u.na FROM App\\Entity\\User u'"#;
        let (decoded, map) = literal(raw).unwrap();
        assert!(decoded.contains(r"App\Entity\User"));
        let at = decoded.find(r"App\Entity\User").unwrap();
        assert_eq!(&raw[map[at]..map[at + 15]], r"App\\Entity\\User");
        assert!(literal(r#""SELECT $dynamic""#).is_none());
        assert!(literal(r#""SELECT \x41""#).is_none());
    }
}
