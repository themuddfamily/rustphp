//! The PHP semantic query API for completion, navigation and inspections:
//!
//! * [`type_at`]: the type of the expression at an offset;
//! * [`resolve_at`]: what the name, member or variable at an offset refers
//!   to (with its declaration's location);
//! * [`members_of`]: the members of a type (inheritance, traits,
//!   interfaces, `@mixin`, `@property`/`@method`, runtime stubs through the
//!   source);
//! * [`variables_at`]: the variables in scope at an offset with their types.

use std::path::Path;
use std::sync::Arc;

use rustphp_core::TextSize;
use rustphp_syntax::php::ast::{ClassLike, FunctionLike, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::db::{MemberKind, MemberRef, PhpDb};
use super::infer::{Analyzer, BodyTypes, Env};
use super::model::{ClassInfo, ConstInfo, FunctionInfo, Location};
use super::names::{NameContext, NameRole};
use super::types::PhpType;

/// What a name, member or variable refers to.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    Class {
        fqn: String,
        class: Option<Arc<ClassInfo>>,
    },
    Function {
        fqn: String,
        function: Option<Arc<FunctionInfo>>,
    },
    Constant {
        fqn: String,
        constant: Option<ConstInfo>,
    },
    Member(Box<MemberRef>),
    Variable {
        name: String,
        ty: PhpType,
    },
}

impl Resolved {
    /// The declaration's location, when it is known.
    pub fn location(&self) -> Option<Location> {
        match self {
            Resolved::Class { class, .. } => class.as_ref().map(|c| c.location.clone()),
            Resolved::Function { function, .. } => function.as_ref().map(|f| f.location.clone()),
            Resolved::Constant { constant, .. } => constant.as_ref().map(|c| c.location.clone()),
            Resolved::Member(m) => {
                (!m.location.path.as_os_str().is_empty()).then(|| m.location.clone())
            }
            Resolved::Variable { .. } => None,
        }
    }
}

/// The analysed unit around an offset: the outermost function or method
/// containing it (closures inside are walked with it), else the file's
/// top-level code.
pub struct Unit {
    pub types: BodyTypes,
    pub class: Option<Arc<ClassInfo>>,
    pub names: NameContext,
}

/// The lexical class containing `node`, including physical anonymous bodies.
/// Anonymous constructor arguments execute in the enclosing scope and therefore
/// do not acquire the anonymous body's class context. This performs no inference.
pub fn enclosing_class(db: &PhpDb, path: &Path, node: &PhpSyntaxNode) -> Option<Arc<ClassInfo>> {
    let enclosing = node.ancestors().find(|candidate| {
        if candidate.kind().node() == Some(N::AnonymousClass) {
            return candidate
                .children()
                .find(|child| child.kind().node() == Some(N::MemberList))
                .is_some_and(|body| body.text_range().contains_range(node.text_range()));
        }
        matches!(
            candidate.kind().node(),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
        )
    })?;
    if enclosing.kind().node() == Some(N::AnonymousClass) {
        let ty = db.anonymous_type_at(path, enclosing.text_range())?;
        if let PhpType::AnonymousClass(identity) = ty {
            return db.anonymous_class(&identity);
        }
        return None;
    }
    let class = ClassLike::cast(enclosing)?;
    let name_range = class.name()?.syntax().text_range();
    db.file_model(path)?
        .classes
        .iter()
        .find(|c| c.location.range == name_range)
        .cloned()
}

/// Analyses the unit containing `offset` of the parsed file `root`.
pub fn unit_at(db: &PhpDb, path: &Path, root: &PhpSyntaxNode, offset: TextSize) -> Unit {
    let token = significant_token_at(root, offset);
    let anchor = token
        .as_ref()
        .and_then(|t| t.parent())
        .unwrap_or_else(|| root.clone());
    // The outermost named function-like (closures are walked inside it).
    let func = anchor
        .ancestors()
        .take_while(|node| {
            node.kind().node() != Some(N::AnonymousClass)
                || !node
                    .children()
                    .find(|child| child.kind().node() == Some(N::MemberList))
                    .is_some_and(|body| body.text_range().contains_range(anchor.text_range()))
        })
        .filter_map(FunctionLike::cast)
        .filter(|f| {
            matches!(
                f,
                FunctionLike::FunctionDecl(_)
                    | FunctionLike::MethodDecl(_)
                    | FunctionLike::PropertyHook(_)
            )
        })
        .last();
    let unit_node = func
        .as_ref()
        .map_or_else(|| root.clone(), |f| f.syntax().clone());
    // Top-level code: the namespace and imports in effect at the offset.
    let names = NameContext::at(
        root,
        if func.is_some() {
            unit_node.text_range().start()
        } else {
            offset
        },
    );
    let class = enclosing_class(db, path, &unit_node);
    let mut analyzer = Analyzer::at_path(db, names.clone(), class.clone(), path);
    match &func {
        Some(f) => {
            analyzer.function(f, Env::default());
        }
        None => {
            analyzer.statements(root, Some(Env::default()));
        }
    }
    Unit {
        types: analyzer.out,
        class,
        names,
    }
}

/// The type of the innermost expression at `offset` of `path`.
pub fn type_at(db: &PhpDb, path: &Path, offset: TextSize) -> Option<PhpType> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    let unit = unit_at(db, path, &root, offset);
    type_of_token(&unit, &token)
}

fn type_of_token(unit: &Unit, token: &PhpSyntaxToken) -> Option<PhpType> {
    let parent = token.parent()?;
    if let Some(t) = unit
        .types
        .exprs
        .get(&(token.text_range(), parent.kind().raw()))
    {
        return Some(t.clone());
    }
    for node in token.parent_ancestors() {
        if let Some(t) = unit.types.type_of(&node) {
            return Some(t.clone());
        }
        if matches!(
            node.kind().node(),
            Some(N::ExprStmt | N::Block | N::SourceFile)
        ) {
            break;
        }
    }
    None
}

/// The members of a value of type `ty`.
pub fn members_of(db: &PhpDb, ty: &PhpType) -> Vec<MemberRef> {
    db.members(ty)
}

/// The variables in scope at `offset` with their types (from the statement
/// before it in the unit).
pub fn variables_at(db: &PhpDb, path: &Path, offset: TextSize) -> Vec<(String, PhpType)> {
    let Some(parse) = db.parse(path) else {
        return Vec::new();
    };
    let root = parse.syntax_node();
    let unit = unit_at(db, path, &root, offset);
    let env = unit
        .types
        .scopes
        .iter()
        .filter(|(range, _)| range.end() <= offset)
        .max_by_key(|(range, _)| range.end())
        .map(|(_, env)| env.clone())
        .unwrap_or_default();
    let mut vars: Vec<(String, PhpType)> =
        env.into_iter().filter(|(k, _)| !k.contains("->")).collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    vars
}

fn name_text(n: &PhpSyntaxNode) -> String {
    rustphp_syntax::php::ast::significant_tokens(n)
        .next()
        .map(|t| t.text().to_string())
        .unwrap_or_default()
}

/// What the name, member or variable at `offset` refers to.
pub fn resolve_at(db: &PhpDb, path: &Path, offset: TextSize) -> Option<Resolved> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    if token.kind().token() == Some(T::DocComment) {
        return doc_reference(db, &root, &token, offset);
    }
    let node = token.parent()?;
    let names = NameContext::at(&root, node.text_range().start());
    let class_of = |db: &PhpDb, fqn: String| {
        let class = db.class(&fqn);
        let fqn = class
            .as_ref()
            .filter(|class| class.anonymous_id().is_some())
            .map_or(fqn, |class| class.display_name().to_string());
        Resolved::Class { class, fqn }
    };
    if token.kind().token() == Some(T::Class) && node.kind().node() == Some(N::AnonymousClass) {
        if let PhpType::AnonymousClass(identity) = db.anonymous_type_at(path, node.text_range())? {
            let class = db.anonymous_class(&identity)?;
            return Some(Resolved::Class {
                fqn: class.display_name().into(),
                class: Some(class),
            });
        }
    }
    match node.kind().node()? {
        N::Name => {
            let text = name_text(&node);
            let parent = node.parent()?;
            let lower = text.to_ascii_lowercase();
            if matches!(lower.as_str(), "self" | "static" | "parent") {
                let class = enclosing_class(db, path, &node)?;
                let fqn = if lower == "parent" {
                    class.parent.clone()?
                } else {
                    class.fqn.clone()
                };
                return Some(class_of(db, fqn));
            }
            match parent.kind().node()? {
                N::FuncCall => {
                    let candidates = names.resolve_function_or_constant(&text, NameRole::Function);
                    let function = db.first_function(&candidates);
                    Some(Resolved::Function {
                        fqn: function
                            .as_ref()
                            .map_or_else(|| candidates[0].clone(), |f| f.fqn.clone()),
                        function,
                    })
                }
                N::ConstFetch => {
                    if matches!(lower.trim_start_matches('\\'), "true" | "false" | "null") {
                        return None;
                    }
                    let candidates = names.resolve_function_or_constant(&text, NameRole::Constant);
                    let constant = db.first_constant(&candidates);
                    Some(Resolved::Constant {
                        fqn: constant
                            .as_ref()
                            .map_or_else(|| candidates[0].clone(), |c| c.fqn.clone()),
                        constant,
                    })
                }
                N::UseClause | N::GroupUse => {
                    let fqn = text.trim_start_matches('\\').to_string();
                    Some(class_of(db, fqn))
                }
                N::NamespaceDecl => None,
                _ => Some(class_of(db, names.resolve_class_name(&text))),
            }
        }
        N::Identifier => {
            let parent = node.parent()?;
            let ident = token.text().to_string();
            match parent.kind().node()? {
                N::MethodCall
                | N::NullsafeMethodCall
                | N::PropertyFetch
                | N::NullsafePropertyFetch => {
                    let receiver = parent.first_child()?;
                    let unit = unit_at(db, path, &root, offset);
                    let ty = unit.types.type_of(&receiver)?.without_null();
                    let kind = if matches!(
                        parent.kind().node(),
                        Some(N::MethodCall | N::NullsafeMethodCall)
                    ) {
                        MemberKind::Method
                    } else {
                        MemberKind::Property
                    };
                    db.member(&ty, kind, &ident)
                        .map(|m| Resolved::Member(Box::new(m)))
                }
                N::StaticCall | N::ClassConstFetch => {
                    let class = parent.first_child()?;
                    let ty = static_class_type(db, path, &root, &class, offset, &names)?;
                    if parent.kind() == N::ClassConstFetch && ident.eq_ignore_ascii_case("class") {
                        if let PhpType::AnonymousClass(identity) = &ty {
                            let class = db.anonymous_class(identity)?;
                            return Some(Resolved::Class {
                                fqn: class.display_name().into(),
                                class: Some(class),
                            });
                        }
                        let fqn = ty.class_names().first()?.to_string();
                        return Some(class_of(db, fqn));
                    }
                    let kind = if parent.kind() == N::StaticCall {
                        MemberKind::Method
                    } else {
                        MemberKind::Constant
                    };
                    db.member(&ty, kind, &ident)
                        .map(|m| Resolved::Member(Box::new(m)))
                }
                // A declaration's own name.
                N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl => {
                    let class = enclosing_class(db, path, &node)?;
                    Some(class_of(db, class.fqn.clone()))
                }
                N::FunctionDecl => {
                    let fqn = if names.namespace.is_empty() {
                        ident
                    } else {
                        format!("{}\\{ident}", names.namespace)
                    };
                    Some(Resolved::Function {
                        function: db.function(&fqn),
                        fqn,
                    })
                }
                N::MethodDecl | N::ConstItem | N::EnumCase => {
                    let class = enclosing_class(db, path, &node)?;
                    let kind = match parent.kind().node()? {
                        N::MethodDecl => MemberKind::Method,
                        _ => MemberKind::Constant,
                    };
                    db.member(&class.self_type(), kind, &ident)
                        .map(|m| Resolved::Member(Box::new(m)))
                }
                _ => None,
            }
        }
        N::Variable => {
            let name = token.text().trim_start_matches('$').to_string();
            let parent = node.parent();
            // `A::$prop`: a static property.
            if let Some(p) = parent
                .as_ref()
                .filter(|p| p.kind() == N::StaticPropertyFetch)
            {
                if p.first_child().as_ref() != Some(&node) {
                    let class = p.first_child()?;
                    let ty = static_class_type(db, path, &root, &class, offset, &names)?;
                    return db
                        .member(&ty, MemberKind::Property, &name)
                        .map(|m| Resolved::Member(Box::new(m)));
                }
            }
            let unit = unit_at(db, path, &root, offset);
            let ty = unit.types.type_of(&node).cloned().unwrap_or(PhpType::Mixed);
            Some(Resolved::Variable { name, ty })
        }
        N::PropertyItem | N::Param => {
            if token.kind() != T::Variable {
                return None;
            }
            let name = token.text().trim_start_matches('$').to_string();
            let class = enclosing_class(db, path, &node)?;
            db.member(&class.self_type(), MemberKind::Property, &name)
                .map(|m| Resolved::Member(Box::new(m)))
                .or_else(|| {
                    let unit = unit_at(db, path, &root, offset);
                    let ty = type_of_token(&unit, &token).unwrap_or(PhpType::Mixed);
                    Some(Resolved::Variable { name, ty })
                })
        }
        _ => None,
    }
}

/// The class type of the class part of `X::…`.
fn static_class_type(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    class: &PhpSyntaxNode,
    offset: TextSize,
    names: &NameContext,
) -> Option<PhpType> {
    if class.kind() == N::Name {
        let text = name_text(class);
        let lower = text.to_ascii_lowercase();
        return Some(match lower.as_str() {
            "self" | "static" => enclosing_class(db, path, class)?.self_type(),
            "parent" => PhpType::named(enclosing_class(db, path, class)?.parent.clone()?),
            _ => PhpType::named(names.resolve_class_name(&text)),
        });
    }
    let unit = unit_at(db, path, root, offset);
    match unit.types.type_of(class)? {
        PhpType::ClassString(Some(t)) => Some((**t).clone()),
        t @ PhpType::Named { .. } => Some(t.clone()),
        _ => None,
    }
}

/// A class (or `Class::member`) named in a doc comment at `offset`: types of
/// `@param`/`@return`/`@var`/`@throws`, `@see`, `{@link}`.
fn doc_reference(
    db: &PhpDb,
    root: &PhpSyntaxNode,
    token: &PhpSyntaxToken,
    offset: TextSize,
) -> Option<Resolved> {
    let text = token.text();
    let rel = usize::from(offset - token.text_range().start()).min(text.len());
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\\' || c == ':' || c == '$';
    let start = text[..rel]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(rel, |(i, _)| i);
    let end = text[rel..]
        .find(|c: char| !is_word(c))
        .map_or(text.len(), |i| rel + i);
    let word = text[start..end].trim_end_matches("()");
    if word.is_empty() || word.starts_with('$') || word.starts_with('@') {
        return None;
    }
    if text[..start].ends_with('@') {
        return None;
    }
    let names = NameContext::at(root, token.text_range().start());
    let (class, member) = match word.split_once("::") {
        Some((c, m)) => (c, Some(m)),
        None => (word, None),
    };
    if super::types::keyword_type(class).is_some() {
        return None;
    }
    let fqn = names.resolve_class_name(class);
    let found = db.class(&fqn);
    match (found, member) {
        (Some(c), Some(m)) => {
            let ty = c.self_type();
            let m = m.trim_end_matches("()");
            let member = if let Some(p) = m.strip_prefix('$') {
                db.member(&ty, MemberKind::Property, p)
            } else {
                db.member(&ty, MemberKind::Method, m)
                    .or_else(|| db.member(&ty, MemberKind::Constant, m))
            }?;
            Some(Resolved::Member(Box::new(member)))
        }
        (Some(c), None) => Some(Resolved::Class {
            fqn: c.fqn.clone(),
            class: Some(c),
        }),
        (None, None) => {
            // A function named in `@see`.
            let candidates = names.resolve_function_or_constant(class, NameRole::Function);
            db.first_function(&candidates).map(|f| Resolved::Function {
                fqn: f.fqn.clone(),
                function: Some(f),
            })
        }
        (None, Some(_)) => None,
    }
}

/// Proven runtime callback scope at source location, independent of lexical
/// class/type annotations. Nested nonstatic closures inherit that bound scope.
pub fn bound_scope_at(
    db: &PhpDb,
    path: &Path,
    root: &PhpSyntaxNode,
    offset: TextSize,
) -> Option<super::db::FunctionScope> {
    let anchor = significant_token_at(root, offset)?.parent()?;
    if enclosing_class(db, path, &anchor).is_some() {
        return None;
    }
    for function in anchor.ancestors().filter_map(FunctionLike::cast).take(32) {
        match &function {
            FunctionLike::Closure(closure) if closure.is_static() => return None,
            FunctionLike::ArrowFunction(arrow) if arrow.is_static() => return None,
            FunctionLike::Closure(_) | FunctionLike::ArrowFunction(_) => {
                let context = db.extension_function_context(path, function.syntax());
                if let Some(scope) = context.bound_scope {
                    // Preserve provider correlation; an unrelated union hint
                    // cannot borrow another provider's generated scope.
                    if db.valid_function_scope(&scope)
                        && context.this_type.as_ref() == Some(&scope.receiver())
                    {
                        return Some(scope);
                    }
                    return None;
                }
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;

    fn setup(files: &[(&str, &str)]) -> PhpDb {
        let source = MemorySource::new();
        for (p, t) in files {
            source.insert(*p, t);
        }
        PhpDb::new(Arc::new(source))
    }

    /// The type at the `/*^*/`-marked position (the marker is removed).
    fn ty(db: &PhpDb, path: &str, src: &str, needle: &str) -> String {
        let offset = src.find(needle).unwrap_or_else(|| panic!("{needle}"));
        type_at(db, Path::new(path), TextSize::new(offset as u32))
            .map_or_else(|| "?".into(), |t| t.to_string())
    }

    const MODELS: &str = r#"<?php
namespace App\Models;

/**
 * @property int $id
 * @method static static|null find(int $id)
 */
class User extends Model {
    public ?Profile $profile = null;
    /** @var list<Post> */
    public array $posts = [];
    public function name(): string { return ''; }
    public function profile(): ?Profile { return $this->profile; }
    public function self(): static { return $this; }
    public function untyped() { return new Post(); }
}
class Profile { public string $bio = ''; }
class Post { public function title(): string { return ''; } }
/** @template T */
class Model {
    /** @return Collection<int, static> */
    public static function all() {}
}
/**
 * @template TKey
 * @template TValue
 */
class Collection implements \IteratorAggregate {
    /** @return TValue|null */
    public function first() {}
}
function helper(): User { return new User(); }
"#;

    const CODE: &str = r#"<?php
namespace App\Http;

use App\Models\User;
use App\Models\Post;
use function App\Models\helper;

class Controller {
    private User $user;

    public function show(int $id, ?User $maybe, $mixed, string|int $key)
    {
        $u = User::find($id);
        $u;
        $name = $this->user->name();
        $name;
        $p = $this->user->profile;
        if ($p !== null) {
            $p->bio;
        }
        if ($maybe instanceof User) {
            $maybe;
        }
        if (!$maybe) {
            return;
        }
        $maybe;
        $all = User::all();
        $first = $all->first();
        $first;
        foreach ($this->user->posts as $post) {
            $post->title();
        }
        $h = helper();
        $h;
        if (is_string($key)) {
            $key;
        } else {
            $key;
        }
        $arr = ['a' => 1, 'b' => 'x'];
        $bv = $arr['b'];
        $bv;
        $n = $id + 1.5;
        $n;
        $c = $mixed ?? 'default';
        $c;
        $self = $this->user->self();
        $self;
        $guess = $this->user->untyped();
        $guess;
        $f = fn(Post $x) => $x->title();
        $closure = function () use ($u) { return $u; };
        /** @var Post $hinted */
        $hinted = make();
        $hinted;
        $m = match ($id) { 1 => 'one', default => 2 };
        $m;
    }
}
"#;

    #[test]
    fn types_of_expressions() {
        let db = setup(&[("/p/Models.php", MODELS), ("/p/Controller.php", CODE)]);
        let t = |needle: &str| ty(&db, "/p/Controller.php", CODE, needle);
        assert_eq!(t("$u;"), "\\App\\Models\\User|null");
        assert_eq!(t("$name;"), "string");
        assert_eq!(t("$p->bio"), "\\App\\Models\\Profile");
        assert_eq!(t("bio;"), "string");
        assert_eq!(t("$maybe;\n        }"), "\\App\\Models\\User");
        assert_eq!(t("$maybe;\n        $all"), "\\App\\Models\\User");
        assert_eq!(t("$first;"), "\\App\\Models\\User|null");
        assert_eq!(t("$post->title"), "\\App\\Models\\Post");
        assert_eq!(t("title();\n        }"), "string");
        assert_eq!(t("$h;"), "\\App\\Models\\User");
        assert_eq!(t("$key;\n        } else"), "string");
        assert_eq!(t("$key;\n        }\n        $arr"), "int");
        assert_eq!(t("$bv;"), "'x'");
        assert_eq!(t("$n;"), "float");
        assert_eq!(t("$c;"), "mixed");
        assert_eq!(t("$self;"), "\\App\\Models\\User");
        assert_eq!(t("$guess;"), "\\App\\Models\\Post");
        assert_eq!(t("$x->title"), "\\App\\Models\\Post");
        assert_eq!(t("$u; };"), "\\App\\Models\\User|null");
        assert_eq!(t("$hinted;"), "\\App\\Models\\Post");
        let matched = type_at(
            &db,
            Path::new("/p/Controller.php"),
            TextSize::new(CODE.find("$m;").unwrap() as u32),
        )
        .unwrap();
        let alternatives = matched.members();
        assert_eq!(alternatives.len(), 2);
        assert!(alternatives.contains(&&PhpType::StringLiteral("one".into())));
        assert!(alternatives.contains(&&PhpType::IntLiteral(2)));
        assert_eq!(t("$this->user"), "\\App\\Http\\Controller");
    }

    #[test]
    fn native_predicates_preserve_value_bindings_without_overriding_namespaced_functions() {
        let code = r"<?php namespace App;
function is_string(&$value): bool { return true; }
function native(string|int $native) { \is_string($native); $native; }
function shadow(string|int $shadow) { is_string($shadow); $shadow; }
function external(string|int $external) { \Vendor\is_string($external); $external; }
function output($value) { $result='before'; \is_callable($value, false, $result); $result; }
";
        let db = setup(&[("/p/predicates.php", code)]);
        assert_eq!(ty(&db, "/p/predicates.php", code, "$native;"), "string|int");
        assert_eq!(ty(&db, "/p/predicates.php", code, "$shadow;"), "mixed");
        assert_eq!(ty(&db, "/p/predicates.php", code, "$external;"), "mixed");
        assert_eq!(ty(&db, "/p/predicates.php", code, "$result;"), "mixed");
    }

    #[test]
    fn abstract_unknown_returns_preserve_caller_flow_but_declared_never_stays_terminal() {
        let code = r"<?php
interface Provider { public function unknown(); public function terminal(): never; }
function kept(Provider $provider) { $provider->unknown(); $kept=42; $kept; }
function ended(Provider $provider) { $provider->terminal(); $unreachable=42; $unreachable; }
";
        let db = setup(&[("/p/abstract.php", code)]);
        assert_eq!(ty(&db, "/p/abstract.php", code, "$kept;"), "42");
        // Unreachable code intentionally retains completion types. The return
        // summary proves terminal flow without requiring that data to vanish.
        let path = Path::new("/p/abstract.php");
        let root = db.parse(path).unwrap().syntax_node();
        let unit = unit_at(
            &db,
            path,
            &root,
            TextSize::new(code.find("$unreachable;").unwrap() as u32),
        );
        assert_eq!(PhpType::union(unit.types.returns), PhpType::Never);
    }

    #[test]
    fn resolve_and_members() {
        let db = setup(&[("/p/Models.php", MODELS), ("/p/Controller.php", CODE)]);
        let at = |needle: &str, delta: usize| {
            let offset = CODE.find(needle).unwrap() + delta;
            resolve_at(
                &db,
                Path::new("/p/Controller.php"),
                TextSize::new(offset as u32),
            )
        };
        match at("User::find", 0) {
            Some(Resolved::Class { fqn, class }) => {
                assert_eq!(fqn, "App\\Models\\User");
                assert_eq!(class.unwrap().location.path, Path::new("/p/Models.php"));
            }
            other => panic!("{other:?}"),
        }
        match at("find($id)", 0) {
            Some(Resolved::Member(m)) => {
                assert!(m.magic && m.is_static);
                assert_eq!(m.ty.to_string(), "\\App\\Models\\User|null");
            }
            other => panic!("{other:?}"),
        }
        match at("name();", 0) {
            Some(Resolved::Member(m)) => assert_eq!(m.class.fqn, "App\\Models\\User"),
            other => panic!("{other:?}"),
        }
        match at("helper();", 0) {
            Some(Resolved::Function { fqn, function }) => {
                assert_eq!(fqn, "App\\Models\\helper");
                assert!(function.is_some());
            }
            other => panic!("{other:?}"),
        }
        match at("$name;", 0) {
            Some(Resolved::Variable { name, ty }) => {
                assert_eq!((name.as_str(), ty), ("name", PhpType::String))
            }
            other => panic!("{other:?}"),
        }
        let members = members_of(&db, &PhpType::named("App\\Models\\User"));
        let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
        for expected in ["name", "profile", "self", "find", "all", "id", "posts"] {
            assert!(names.contains(&expected), "{expected} in {names:?}");
        }
        let vars: Vec<String> = variables_at(
            &db,
            Path::new("/p/Controller.php"),
            TextSize::new(CODE.find("$all = ").unwrap() as u32),
        )
        .into_iter()
        .map(|(n, _)| n)
        .collect();
        assert!(
            vars.contains(&"u".to_string()) && vars.contains(&"this".to_string()),
            "{vars:?}"
        );
    }

    #[test]
    fn names_in_doc_comments_resolve() {
        let source = crate::php::db::MemorySource::new();
        source.insert("/p/U.php", "<?php namespace App;\nclass User { public function save() {} public $name; }\nfunction helper() {}\n");
        let db = PhpDb::new(std::sync::Arc::new(source));
        let code = "<?php namespace App;\n/**\n * @param User $u\n * @see User::save()\n * @see User::$name\n * @see helper()\n * @return int\n */\nfunction f($u) {}\n";
        db.set_overlay("/p/c.php", code);
        let at = |s: &str, d: usize| {
            resolve_at(
                &db,
                Path::new("/p/c.php"),
                TextSize::new((code.find(s).unwrap() + d) as u32),
            )
        };
        assert!(
            matches!(at("User $u", 1), Some(Resolved::Class { fqn, .. }) if fqn == "App\\User")
        );
        assert!(matches!(at("User::save", 7), Some(Resolved::Member(m)) if m.name == "save"));
        assert!(matches!(at("User::$name", 8), Some(Resolved::Member(m)) if m.name == "name"));
        assert!(matches!(at("helper()", 1), Some(Resolved::Function { .. })));
        assert!(at("int\n", 1).is_none());
        assert!(at("@param", 2).is_none());
    }
}
