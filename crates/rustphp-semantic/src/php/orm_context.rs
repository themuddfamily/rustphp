//! Column / field name strings of ORM calls: `User::where('|')`,
//! `$query->orderBy('|')` (Eloquent), `$repo->findBy(['|' => …])` and
//! `->where('u.|')` after `createQueryBuilder('u')` (Doctrine).

use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::db::PhpDb;
use super::doctrine::{Doctrine, CRITERIA_METHODS};
use super::laravel::eloquent::{Eloquent, BUILDER, COLUMN_METHODS, MODEL};
use super::names::NameContext;
use super::query::type_at;
use super::types::PhpType;

/// What a string names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrmTarget {
    /// A column of the Eloquent model (FQN).
    EloquentColumn(String),
    /// A field of the Doctrine entity (FQN).
    DoctrineField(String),
    /// A fully qualified entity class in a static DQL declaration.
    DoctrineEntity,
}

/// A field-name string at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrmContext {
    pub target: OrmTarget,
    /// The range to replace (the name being typed, without `alias.`).
    pub range: TextRange,
    /// The text typed so far.
    pub prefix: String,
}

fn kind(n: &PhpSyntaxNode) -> Option<N> {
    n.kind().node()
}

/// The method name and receiver of a call node.
fn call_parts(call: &PhpSyntaxNode) -> Option<(String, PhpSyntaxNode)> {
    let mut children = call.children();
    let receiver = children.next()?;
    let name = children.find(|c| kind(c) == Some(N::Identifier))?;
    Some((name.text().to_string().trim().to_string(), receiver))
}

/// The type of a call's receiver (`User::` → `User`).
fn receiver_type(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    call: &PhpSyntaxNode,
    receiver: &PhpSyntaxNode,
) -> Option<PhpType> {
    if kind(call) == Some(N::StaticCall) && kind(receiver) == Some(N::Name) {
        let names = NameContext::at(root, receiver.text_range().start());
        let text = receiver.text().to_string();
        return Some(PhpType::named(names.resolve_class_name(text.trim())));
    }
    let end = receiver.text_range().end();
    type_at(db, path, end - TextSize::new(1))
}

/// The Eloquent model a value of type `ty` queries.
pub fn eloquent_model(db: &PhpDb, ty: &PhpType) -> Option<String> {
    for member in ty.without_null().members() {
        if let PhpType::Named { fqn, args } = member {
            if db.is_subclass(fqn, MODEL) && !fqn.eq_ignore_ascii_case(MODEL) {
                return Some(fqn.clone());
            }
            let is_builder = fqn.eq_ignore_ascii_case(BUILDER)
                || db.is_subclass(fqn, BUILDER)
                || db.is_subclass(fqn, "Illuminate\\Database\\Eloquent\\Relations\\Relation");
            if is_builder {
                if let Some(model) = args
                    .first()
                    .and_then(|a| a.class_names().first().map(|s| s.to_string()))
                {
                    if db.is_subclass(&model, MODEL) {
                        return Some(model);
                    }
                }
            }
        }
    }
    None
}

/// The ORM field-name context at `offset` of `path`.
pub fn orm_context(
    db: &PhpDb,
    path: &Path,
    offset: usize,
    eloquent: Option<&Eloquent>,
    doctrine: Option<&Doctrine>,
) -> Option<OrmContext> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, TextSize::new(offset as u32))?;
    if token.kind() != T::ConstantEncapsedString {
        return None;
    }
    let range = token.text_range();
    let text = token.text().to_string();
    let inner_start = usize::from(range.start()) + 1;
    if offset < inner_start || offset > usize::from(range.end()).saturating_sub(1).max(inner_start)
    {
        return None;
    }
    let typed = text
        .get(1..offset - usize::from(range.start()))?
        .to_string();
    let literal = token.parent()?;
    let mut node = literal.parent()?;
    // `['email' => …]`: the key of an array item, then the array argument.
    let mut in_array = false;
    if kind(&node) == Some(N::ArrayItem) {
        // Only the key (or a value-only item being typed as a key).
        let is_key = node.children().next().is_some_and(|c| c == literal);
        if !is_key {
            return None;
        }
        node = node.parent()?;
        if kind(&node) != Some(N::ArrayExpr) {
            return None;
        }
        node = node.parent()?;
        in_array = true;
    }
    if kind(&node) != Some(N::Arg) {
        return None;
    }
    let list = node.parent()?;
    let first = list.children().find(|c| kind(c) == Some(N::Arg))?;
    let is_first = first == node;
    let call = list.parent()?;
    if !matches!(
        kind(&call),
        Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
    ) {
        return None;
    }
    let (method, receiver) = call_parts(&call)?;
    let lower = method.to_ascii_lowercase();
    // Static DQL belongs to this literal/query, never aliases borrowed from
    // other builder calls in the enclosing PHP function.
    if lower == "createquery" && !in_array && is_first {
        let doctrine = doctrine?;
        let ty = receiver_type(db, path, &root, &call, &receiver)?;
        if !Doctrine::is_query_manager(db, &ty) {
            return None;
        }
        let (decoded, map) = super::doctrine::dql::literal(&text)?;
        let raw = offset - usize::from(range.start());
        let caret = map.iter().position(|&boundary| boundary == raw)?;
        let ctx = super::doctrine::dql::context(db, doctrine, &decoded, caret)?;
        let start = usize::from(range.start()) + *map.get(ctx.start)?;
        return Some(OrmContext {
            target: match ctx.target {
                super::doctrine::dql::Target::Entity => OrmTarget::DoctrineEntity,
                super::doctrine::dql::Target::Field(entity) => OrmTarget::DoctrineField(entity),
            },
            range: TextRange::new(TextSize::new(start as u32), TextSize::new(offset as u32)),
            prefix: ctx.prefix,
        });
    }
    // Doctrine criteria: `findBy(['field' => …])`.
    if in_array {
        let doctrine = doctrine?;
        if !is_first
            || !(CRITERIA_METHODS.contains(&lower.as_str())
                || lower.starts_with("findby")
                || lower.starts_with("findoneby"))
        {
            return None;
        }
        let ty = receiver_type(db, path, &root, &call, &receiver)?;
        let entity = doctrine.repository_entity(db, &ty)?;
        return Some(OrmContext {
            target: OrmTarget::DoctrineField(entity),
            range: TextRange::new(
                TextSize::new(inner_start as u32),
                TextSize::new(offset as u32),
            ),
            prefix: typed,
        });
    }
    // Doctrine QueryBuilder / DQL: `'u.na|'` with `u` an entity alias.
    if let Some(doctrine) = doctrine {
        if let Some(ctx) = dql_context(db, path, &root, &call, &typed, offset, doctrine) {
            return Some(ctx);
        }
    }
    // Eloquent: the first argument of a column method.
    let eloquent = eloquent?;
    if !is_first || !COLUMN_METHODS.contains(&lower.as_str()) {
        return None;
    }
    let ty = receiver_type(db, path, &root, &call, &receiver)?;
    let model = eloquent_model(db, &ty)?;
    let _ = eloquent;
    Some(OrmContext {
        target: OrmTarget::EloquentColumn(model),
        range: TextRange::new(
            TextSize::new(inner_start as u32),
            TextSize::new(offset as u32),
        ),
        prefix: typed,
    })
}

/// `alias.field` in a QueryBuilder string: the alias's entity from
/// `createQueryBuilder('alias')` on a repository or `->from(X::class, 'alias')`
/// in the enclosing function.
fn dql_context(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    call: &PhpSyntaxNode,
    typed: &str,
    offset: usize,
    doctrine: &Doctrine,
) -> Option<OrmContext> {
    // The `alias.prefix` before the caret.
    let tail_start = typed
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .map_or(0, |i| i + 1);
    let tail = &typed[tail_start..];
    let (alias, field) = tail.split_once('.')?;
    if alias.is_empty() || field.contains('.') {
        return None;
    }
    // The enclosing function (or the file).
    let scope = call
        .ancestors()
        .find(|n| {
            matches!(
                kind(n),
                Some(N::MethodDecl | N::FunctionDecl | N::Closure | N::ArrowFunction)
            )
        })
        .unwrap_or_else(|| root.clone());
    let quoted = [format!("'{alias}'"), format!("\"{alias}\"")];
    for n in scope.descendants() {
        if !matches!(kind(&n), Some(N::MethodCall | N::NullsafeMethodCall)) {
            continue;
        }
        let Some((method, receiver)) = call_parts(&n) else {
            continue;
        };
        let Some(args) = n.children().find(|c| kind(c) == Some(N::ArgList)) else {
            continue;
        };
        let arg_texts: Vec<String> = args
            .children()
            .filter(|c| kind(c) == Some(N::Arg))
            .map(|a| a.text().to_string().trim().to_string())
            .collect();
        let lower = method.to_ascii_lowercase();
        let entity = if lower == "createquerybuilder"
            && arg_texts.first().is_some_and(|a| quoted.contains(a))
        {
            let ty = receiver_type(db, path, root, &n, &receiver)?;
            doctrine.repository_entity(db, &ty)
        } else if lower == "from" && arg_texts.get(1).is_some_and(|a| quoted.contains(a)) {
            let class = arg_texts[0].strip_suffix("::class")?.trim().to_string();
            let names = NameContext::at(root, n.text_range().start());
            Some(names.resolve_class_name(&class))
        } else {
            None
        };
        if let Some(entity) = entity {
            let start = offset - field.len();
            return Some(OrmContext {
                target: OrmTarget::DoctrineField(entity),
                range: TextRange::new(TextSize::new(start as u32), TextSize::new(offset as u32)),
                prefix: field.to_string(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    #[test]
    fn finds_eloquent_column_and_doctrine_field_strings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("database/migrations")).unwrap();
        std::fs::write(
            dir.path().join("database/migrations/m.php"),
            "<?php\nreturn new class { public function up(): void { Schema::create('users', function ($t) { $t->id(); $t->string('email'); }); } };\n",
        )
        .unwrap();
        let source = MemorySource::new();
        source.insert(
            "/v/Model.php",
            "<?php\nnamespace Illuminate\\Database\\Eloquent;\nabstract class Model {}\n/** @template TModel */\nclass Builder { /** @return $this */ public function where($c) { return $this; } }\n",
        );
        source.insert(
            "/app/Models/User.php",
            "<?php\nnamespace App\\Models;\nclass User extends \\Illuminate\\Database\\Eloquent\\Model {}\n",
        );
        source.insert(
            "/v/Repo.php",
            "<?php\nnamespace Doctrine\\ORM;\n/** @template T */\nclass EntityRepository { public function createQueryBuilder(string $alias): QueryBuilder {} }\nclass QueryBuilder { /** @return $this */ public function where($w) { return $this; } }\n",
        );
        source.insert(
            "/src/Entity/Book.php",
            "<?php\nnamespace App\\Entity;\nuse Doctrine\\ORM\\Mapping as ORM;\n#[ORM\\Entity]\nclass Book {\n  #[ORM\\Column]\n  private string $title;\n}\n",
        );
        source.insert(
            "/src/Repository/BookRepository.php",
            "<?php\nnamespace App\\Repository;\nuse App\\Entity\\Book;\n/** @extends \\Doctrine\\ORM\\EntityRepository<Book> */\nclass BookRepository extends \\Doctrine\\ORM\\EntityRepository {\n  public function recent() {\n    return $this->createQueryBuilder('b')->where('b.ti');\n  }\n}\n",
        );
        let db = PhpDb::new(Arc::new(source));
        let eloquent = Arc::new(Eloquent::new(dir.path()));
        let doctrine = Arc::new(Doctrine::new(Path::new("/none")));
        db.add_extension(eloquent.clone());
        db.add_extension(doctrine.clone());
        let path = Path::new("/app/C.php");
        let src = "<?php\nuse App\\Models\\User;\nuse App\\Repository\\BookRepository;\nUser::where('em');\nUser::query()->orderBy('');\nfunction f(BookRepository $r) { $r->findBy(['ti' => 1]); }\nfoo('em');\n";
        db.set_overlay(path, src);
        let at = |needle: &str, back: usize| {
            let offset = src.find(needle).unwrap() + needle.len() - back;
            orm_context(&db, path, offset, Some(&eloquent), Some(&doctrine))
        };
        let ctx = at("where('em", 0).unwrap();
        assert_eq!(
            ctx.target,
            OrmTarget::EloquentColumn("App\\Models\\User".into())
        );
        assert_eq!(ctx.prefix, "em");
        assert_eq!(&src[ctx.range], "em");
        let ctx = at("orderBy('", 0).unwrap();
        assert_eq!(
            ctx.target,
            OrmTarget::EloquentColumn("App\\Models\\User".into())
        );
        let ctx = at("findBy(['ti", 0).unwrap();
        assert_eq!(
            ctx.target,
            OrmTarget::DoctrineField("App\\Entity\\Book".into())
        );
        assert!(at("foo('em", 0).is_none());
        // DQL alias in the repository.
        let repo = Path::new("/src/Repository/BookRepository.php");
        let text = db.text(repo).unwrap();
        let offset = text.find("b.ti").unwrap() + 4;
        let ctx = orm_context(&db, repo, offset, Some(&eloquent), Some(&doctrine)).unwrap();
        assert_eq!(
            ctx.target,
            OrmTarget::DoctrineField("App\\Entity\\Book".into())
        );
        assert_eq!(ctx.prefix, "ti");
        assert_eq!(&text[ctx.range], "ti");
    }
}

#[cfg(test)]
mod static_dql_tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;
    #[test]
    fn native_context_uses_query_literal_aliases_and_exact_escaped_ranges() {
        let source = MemorySource::new();
        source.insert("/vendor/Manager.php", "<?php namespace Doctrine\\ORM; interface EntityManagerInterface { public function createQuery(string $q); }");
        source.insert("/src/User.php", "<?php namespace App\\Entity; use Doctrine\\ORM\\Mapping as ORM; #[ORM\\Entity] class User { #[ORM\\Column] public string $name; }");
        let db = PhpDb::new(Arc::new(source));
        let doctrine = Doctrine::new(Path::new("/no-dql-files"));
        let path = Path::new("/src/Controller.php");
        let src = r#"<?php function f(\Doctrine\ORM\EntityManagerInterface $em) {
$em->createQuery('SELECT u.na FROM App\\Entity\\User u');
$em->createQuery("SELECT u.na FROM App\\Entity\\User u");
$em->createQuery('SELECT u.na FROM Missing u');
$em->createQuery('SELECT u FROM App\\Entity\\Us');
$other->createQuery('SELECT u.na FROM App\\Entity\\User u');
}"#;
        db.set_overlay(path, src);
        let first = src.find("u.na").unwrap() + 4;
        let ctx = orm_context(&db, path, first, None, Some(&doctrine)).unwrap();
        assert_eq!(
            ctx.target,
            OrmTarget::DoctrineField(r"App\Entity\User".into())
        );
        assert_eq!(&src[ctx.range], "na");
        let second = src[first..].find("u.na").unwrap() + first + 4;
        assert_eq!(
            orm_context(&db, path, second, None, Some(&doctrine))
                .unwrap_or_else(|| {
                    let token = significant_token_at(&db.parse(path).unwrap().syntax_node(), TextSize::new(second as u32)).unwrap();
                    panic!("missing second DQL context: token={:?}, literal={:?}, ancestors={:?}, variables={:?}",
                        token.text(), super::super::doctrine::dql::literal(token.text()),
                        token.parent_ancestors().take(6).map(|node| node.kind()).collect::<Vec<_>>(),
                        super::super::query::variables_at(&db, path, TextSize::new(second as u32)))
                })
                .target,
            ctx.target
        );
        let missing = src.find("SELECT u.na FROM Missing").unwrap() + "SELECT u.na".len();
        assert!(orm_context(&db, path, missing, None, Some(&doctrine)).is_none());
        let at = src.find("Entity\\\\Us'").unwrap() + "Entity\\\\Us".len();
        let ctx = orm_context(&db, path, at, None, Some(&doctrine)).unwrap();
        assert_eq!(ctx.target, OrmTarget::DoctrineEntity);
        assert_eq!(&src[ctx.range], r"App\\Entity\\Us");
        assert_eq!(ctx.prefix, r"App\Entity\Us");
        assert_eq!(
            doctrine.entity_names(&db, r"App\Entity\Us"),
            vec![r"App\Entity\User"]
        );
        let other = src.rfind("u.na").unwrap() + 4;
        assert!(orm_context(&db, path, other, None, Some(&doctrine)).is_none());
        let changed =
            r"<?php $em = new stdClass; $em->createQuery('SELECT u.na FROM App\Entity\User u');";
        db.set_overlay(path, changed);
        let caret = changed.find("u.na").unwrap() + 4;
        assert!(orm_context(&db, path, caret, None, Some(&doctrine)).is_none());
    }
}
