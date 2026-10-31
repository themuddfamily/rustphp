//! Language-level gates beyond `level.rs`'s core set (PHP 7.0 – 8.4 syntax
//! the parser accepts at every level), runtime methods introduced after the
//! level, and syntax deprecated or removed at the selected level (`(real)`,
//! `continue` in `switch`, optional-before-required parameters, `_` as a
//! class name, `get_class()` without arguments, non-canonical cast names,
//! the backtick operator, …), each with a quick-fix where one is
//! behaviour-preserving.
use super::*;
use rustphp_semantic::php::PhpType;

/// A `(cast)` token's type name: `(integer)` → `integer`.
fn cast_name(token: &rustphp_syntax::php::PhpSyntaxToken) -> String {
    token
        .text()
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim()
        .to_ascii_lowercase()
}

/// Whether the significant token before the closing parenthesis of a
/// list is a comma (`f($a, $b,)`).
fn trailing_comma(node: &PhpSyntaxNode) -> Option<TextRange> {
    let close = node.last_token()?;
    if close.kind().token() != Some(T::RParen) {
        return None;
    }
    let mut before = close.prev_token()?;
    while before.kind().is_trivia() {
        before = before.prev_token()?;
    }
    (before.kind().token() == Some(T::Comma)
        && node.text_range().contains_range(before.text_range()))
    .then(|| before.text_range())
}

/// The context an expression is evaluated in before PHP runs any code of
/// the enclosing declaration: a parameter default, an attribute argument,
/// a global constant or a static variable initializer.
#[derive(PartialEq)]
enum Initializer {
    ParamDefault,
    Attribute,
    GlobalConst,
    StaticVar,
}

fn initializer(node: &PhpSyntaxNode) -> Option<Initializer> {
    let range = node.text_range();
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::Attribute) => return Some(Initializer::Attribute),
            Some(N::StaticVar) => return Some(Initializer::StaticVar),
            Some(N::ConstItem) => {
                return parent
                    .parent()
                    .filter(|decl| kind(decl) == Some(N::ConstDecl))
                    .map(|_| Initializer::GlobalConst);
            }
            Some(N::Param) => {
                return ast::Param::cast(parent)
                    .and_then(|param| param.default())
                    .filter(|value| value.syntax().text_range().contains_range(range))
                    .map(|_| Initializer::ParamDefault);
            }
            Some(
                N::Block
                | N::ExprStmt
                | N::Closure
                | N::ArrowFunction
                | N::FunctionDecl
                | N::MethodDecl
                | N::PropertyHook
                | N::PropertyItem
                | N::EnumCase,
            ) => return None,
            _ => {}
        }
    }
    None
}

/// The statement a `continue` / `break` without a level targets.
fn jump_target(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.ancestors().skip(1).find(|a| {
        matches!(
            kind(a),
            Some(
                N::WhileStmt
                    | N::DoWhileStmt
                    | N::ForStmt
                    | N::ForeachStmt
                    | N::SwitchStmt
                    | N::FunctionDecl
                    | N::MethodDecl
                    | N::Closure
                    | N::ArrowFunction
            )
        )
    })
}

/// `'self::method'` / `'parent::method'` / `'static::method'`.
fn partial_callable(text: &str) -> Option<(&str, &str)> {
    let inner = text
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .or_else(|| text.strip_prefix('"').and_then(|t| t.strip_suffix('"')))?;
    let (scope, method) = inner.split_once("::")?;
    let scope_ok = matches!(
        scope.to_ascii_lowercase().as_str(),
        "self" | "parent" | "static"
    );
    let method_ok = !method.is_empty()
        && method
            .chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()));
    (scope_ok && method_ok).then_some((scope, method))
}

/// The name a class-like declaration declares (`class _ {}`).
fn declared_name(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.children().find(|c| kind(c) == Some(N::Identifier))
}

impl Cx<'_> {
    /// Availability of PHP 7.0 – 8.4 syntax not covered by [`Cx::language_level`].
    pub(super) fn gates_language_level(&mut self, node: &PhpSyntaxNode) {
        let Some(k) = kind(node) else { return };
        let range = node.text_range();
        let head = super::super::first_token(node).map_or(range, |t| t.text_range());
        match k {
            N::ParamList => {
                if let Some(comma) = trailing_comma(node) {
                    self.unavailable(comma, "Trailing commas in parameter lists", (8, 0));
                }
            }
            N::ClosureUseList => {
                if let Some(comma) = trailing_comma(node) {
                    self.unavailable(comma, "Trailing commas in closure 'use' lists", (8, 0));
                }
            }
            N::ArgList => {
                if let Some(comma) = trailing_comma(node) {
                    self.unavailable(comma, "Trailing commas in calls", (7, 3));
                }
            }
            N::ClassConstFetch => {
                let fetch = ast::ClassConstFetch::cast(node.clone());
                if ast::significant_tokens(node).any(|t| t.kind().token() == Some(T::LBrace)) {
                    self.unavailable(range, "Dynamic class constant fetch", (8, 3));
                } else if fetch
                    .as_ref()
                    .and_then(|f| f.name())
                    .is_some_and(|name| name.syntax().text().to_string().trim() == "class")
                    && fetch
                        .as_ref()
                        .and_then(|f| f.class())
                        .is_some_and(|class| kind(&class) != Some(N::Name))
                {
                    self.unavailable(range, "'::class' on objects", (8, 0));
                }
            }
            N::NewExpr => {
                if node
                    .first_child()
                    .is_some_and(|c| kind(&c) == Some(N::ParenExpr))
                {
                    self.unavailable(head, "'new' with an arbitrary expression", (8, 0));
                }
                if matches!(
                    initializer(node),
                    Some(
                        Initializer::ParamDefault
                            | Initializer::Attribute
                            | Initializer::GlobalConst
                    )
                ) {
                    self.unavailable(head, "'new' in an initializer", (8, 1));
                }
            }
            N::StaticVar => {
                let dynamic = node.descendants().skip(1).any(|d| {
                    matches!(
                        kind(&d),
                        Some(
                            N::FuncCall
                                | N::MethodCall
                                | N::NullsafeMethodCall
                                | N::StaticCall
                                | N::NewExpr
                                | N::Variable
                                | N::Closure
                                | N::ArrowFunction
                                | N::PropertyFetch
                                | N::MatchExpr
                        )
                    )
                });
                if dynamic {
                    self.unavailable(head, "Arbitrary static variable initializers", (8, 3));
                }
            }
            N::ClassConstDecl => {
                let decl = ast::ClassConstDecl::cast(node.clone());
                if let Some(m) = decl.as_ref().and_then(|d| d.modifiers()) {
                    if m.has(ast::Modifier::Final) {
                        self.unavailable(m.syntax().text_range(), "Final class constants", (8, 1));
                    }
                }
                if node
                    .parent()
                    .and_then(|list| list.parent())
                    .is_some_and(|owner| kind(&owner) == Some(N::TraitDecl))
                {
                    self.unavailable(head, "Constants in traits", (8, 2));
                }
            }
            N::Attribute => self.core_attribute_availability(node),
            N::ReturnType => self.unavailable(head, "Return type declarations", (7, 0)),
            N::NamedType => {
                let text = node.text().to_string().trim().to_ascii_lowercase();
                let parameter = node
                    .ancestors()
                    .skip(1)
                    .take_while(|a| {
                        matches!(
                            kind(a),
                            Some(N::UnionType | N::NullableType | N::IntersectionType | N::Param)
                        )
                    })
                    .any(|a| kind(&a) == Some(N::Param));
                if parameter && matches!(text.as_str(), "int" | "float" | "string" | "bool") {
                    self.unavailable(range, "Scalar type declarations", (7, 0));
                }
            }
            N::BinaryExpr => {
                if let Some(op) = ast::BinaryExpr::cast(node.clone()).and_then(|e| e.op()) {
                    match op.kind().token() {
                        Some(T::Coalesce) => {
                            self.unavailable(
                                op.text_range(),
                                "The null coalescing operator '??'",
                                (7, 0),
                            );
                        }
                        Some(T::Spaceship) => {
                            self.unavailable(
                                op.text_range(),
                                "The spaceship operator '<=>'",
                                (7, 0),
                            );
                        }
                        _ => {}
                    }
                }
            }
            N::AnonymousClass => self.unavailable(head, "Anonymous classes", (7, 0)),
            N::YieldFromExpr => self.unavailable(head, "'yield from'", (7, 0)),
            N::GroupUse => self.unavailable(head, "Group 'use' declarations", (7, 0)),
            N::DeclareItem => {
                if node
                    .text()
                    .to_string()
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("strict_types")
                {
                    self.unavailable(head, "'declare(strict_types=1)'", (7, 0));
                }
            }
            N::ArrayExpr => {
                let destructuring = node.parent().is_some_and(|p| {
                    (kind(&p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(node))
                        || (kind(&p) == Some(N::ForeachStmt)
                            && p.first_child().as_ref() != Some(node))
                });
                if destructuring {
                    self.unavailable(head, "Short list syntax '[]'", (7, 1));
                }
            }
            N::ArrayItem => {
                let in_list = node.parent().is_some_and(|p| {
                    kind(&p) == Some(N::ListExpr)
                        || (kind(&p) == Some(N::ArrayExpr)
                            && p.parent().is_some_and(|pp| {
                                (kind(&pp) == Some(N::AssignExpr)
                                    && pp.first_child().as_ref() == Some(&p))
                                    || (kind(&pp) == Some(N::ForeachStmt)
                                        && pp.first_child().as_ref() != Some(&p))
                            }))
                });
                if in_list {
                    if ast::significant_tokens(node)
                        .any(|t| t.kind().token() == Some(T::DoubleArrow))
                    {
                        self.unavailable(head, "Keyed list destructuring", (7, 1));
                    }
                    if ast::ArrayItem::cast(node.clone()).is_some_and(|item| item.by_ref()) {
                        self.unavailable(
                            head,
                            "Reference assignments in list destructuring",
                            (7, 3),
                        );
                    }
                }
            }
            N::Heredoc => {
                if let Some(end) = node
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind().token() == Some(T::EndHeredoc))
                {
                    let text = end.text();
                    if text.starts_with([' ', '\t']) {
                        self.unavailable(
                            end.text_range(),
                            "Indented heredoc/nowdoc closing markers",
                            (7, 3),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    /// Core attributes introduced after the level (`#[\Override]` 8.3,
    /// `#[\Deprecated]` 8.4, …); a project class of the same name is a
    /// compatibility polyfill and stays valid.
    fn core_attribute_availability(&mut self, node: &PhpSyntaxNode) {
        let Some(name) = ast::Attribute::cast(node.clone()).and_then(|a| a.name()) else {
            return;
        };
        let fqn = self
            .names(node)
            .resolve_class_name(&name_text(name.syntax()));
        let custom = self
            .db
            .class(&fqn)
            .is_some_and(|class| !super::super::signature::is_stub_path(&class.location.path));
        if custom {
            return;
        }
        let since = match fqn.to_ascii_lowercase().as_str() {
            "returntypewillchange" => (8, 1),
            "sensitiveparameter" | "allowdynamicproperties" => (8, 2),
            "override" => {
                // On a property the attribute is a PHP 8.5 feature (level_85).
                let on_property = node.parent().and_then(|g| g.parent()).is_some_and(|decl| {
                    kind(&decl) == Some(N::PropertyDecl)
                        || ast::Param::cast(decl).is_some_and(|p| p.is_promoted())
                });
                if on_property {
                    return;
                }
                (8, 3)
            }
            "deprecated" => (8, 4),
            _ => return,
        };
        self.unavailable(
            name.syntax().text_range(),
            &format!("The '#[\\{fqn}]' attribute"),
            since,
        );
    }

    /// Syntax deprecated or removed at the selected level.
    pub(super) fn syntax_deprecations(&mut self, node: &PhpSyntaxNode) {
        let Some(k) = kind(node) else { return };
        let level = self.options.level();
        let range = node.text_range();
        let head = super::super::first_token(node).map_or(range, |t| t.text_range());
        match k {
            N::CastExpr => {
                let Some(op) = ast::CastExpr::cast(node.clone()).and_then(|c| c.op()) else {
                    return;
                };
                let name = cast_name(&op);
                let canonical = match name.as_str() {
                    "integer" => "(int)",
                    "boolean" => "(bool)",
                    "double" | "real" => "(float)",
                    "binary" => "(string)",
                    _ => "",
                };
                match name.as_str() {
                    "integer" | "boolean" | "double" | "binary" if level >= (8, 5) => self.fix(
                        DEPRECATED_SYNTAX,
                        op.text_range(),
                        format!(
                            "The '({name})' cast is deprecated since PHP 8.5; use '{canonical}'"
                        ),
                        &format!("Replace with '{canonical}'"),
                        vec![(op.text_range(), canonical.into())],
                    ),
                    "real" if level >= (8, 0) => self.fix(
                        REMOVED_SYNTAX,
                        op.text_range(),
                        "The '(real)' cast was removed in PHP 8.0".into(),
                        "Replace with '(float)'",
                        vec![(op.text_range(), "(float)".into())],
                    ),
                    "real" if level >= (7, 4) => self.fix(
                        DEPRECATED_SYNTAX,
                        op.text_range(),
                        "The '(real)' cast is deprecated since PHP 7.4; use '(float)'".into(),
                        "Replace with '(float)'",
                        vec![(op.text_range(), "(float)".into())],
                    ),
                    "unset" if level >= (7, 2) => {
                        let (code, message) = if level >= (8, 0) {
                            (REMOVED_SYNTAX, "The '(unset)' cast was removed in PHP 8.0")
                        } else {
                            (
                                DEPRECATED_SYNTAX,
                                "The '(unset)' cast is deprecated since PHP 7.2",
                            )
                        };
                        self.fix(
                            code,
                            op.text_range(),
                            message.into(),
                            "Replace with 'null'",
                            vec![(range, "null".into())],
                        );
                    }
                    _ => {}
                }
            }
            N::ShellExec if level >= (8, 5) => {
                let text = node.text().to_string();
                let inner = text
                    .trim()
                    .strip_prefix('`')
                    .and_then(|t| t.strip_suffix('`'))
                    .map(|t| t.replace('"', "\\\""));
                let message =
                    "The backtick operator is deprecated since PHP 8.5; call shell_exec() instead"
                        .to_string();
                match inner {
                    Some(inner) => self.fix(
                        DEPRECATED_SYNTAX,
                        range,
                        message,
                        "Replace with 'shell_exec()'",
                        vec![(range, format!("shell_exec(\"{inner}\")"))],
                    ),
                    None => self.problem(DEPRECATED_SYNTAX, range, message),
                }
            }
            N::ContinueStmt if level >= (7, 3) => {
                let argument = node.first_child();
                let targets_switch = match &argument {
                    None => true,
                    Some(expr) => expr.text().to_string().trim() == "1",
                };
                if !targets_switch
                    || jump_target(node).is_none_or(|t| kind(&t) != Some(N::SwitchStmt))
                {
                    return;
                }
                let end = argument
                    .as_ref()
                    .map_or(head.end(), |a| a.text_range().end());
                let keyword = TextRange::new(head.start(), end);
                self.report(
                    DEPRECATED_SYNTAX,
                    Self::default_severity(DEPRECATED_SYNTAX),
                    keyword,
                    "'continue' targeting a 'switch' is equivalent to 'break' (deprecated since PHP 7.3); use 'continue 2' to continue the enclosing loop".into(),
                    vec![
                        QuickFix {
                            title: "Replace with 'break'".into(),
                            edits: vec![(keyword, "break".into())],
                        },
                        QuickFix {
                            title: "Replace with 'continue 2'".into(),
                            edits: vec![(keyword, "continue 2".into())],
                        },
                    ],
                );
            }
            N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction if level >= (8, 1) => {
                let Some(function) = ast::FunctionLike::cast(node.clone()) else {
                    return;
                };
                let void = function.return_type().is_some_and(|t| {
                    t.syntax()
                        .text()
                        .to_string()
                        .trim()
                        .eq_ignore_ascii_case("void")
                });
                if !void {
                    return;
                }
                let Some(amp) = ast::significant_tokens(node).find(|t| {
                    matches!(
                        t.kind().token(),
                        Some(
                            T::AmpersandFollowedByVarOrVararg
                                | T::AmpersandNotFollowedByVarOrVararg
                        )
                    )
                }) else {
                    return;
                };
                self.fix(
                    DEPRECATED_SYNTAX,
                    amp.text_range(),
                    "Returning by reference from a 'void' function is deprecated since PHP 8.1"
                        .into(),
                    "Remove '&'",
                    vec![(amp.text_range(), String::new())],
                );
            }
            N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl if level >= (8, 4) => {
                if let Some(name) =
                    declared_name(node).filter(|n| n.text().to_string().trim() == "_")
                {
                    self.problem(
                        DEPRECATED_SYNTAX,
                        name.text_range(),
                        "Using a single underscore '_' as a class name is deprecated since PHP 8.4"
                            .into(),
                    );
                }
            }
            N::FuncCall if level >= (8, 3) => self.get_class_without_argument(node),
            N::Literal if level >= (8, 2) => {
                let Some(token) = super::super::first_token(node) else {
                    return;
                };
                if token.kind().token() != Some(T::ConstantEncapsedString) {
                    return;
                }
                let text = token.text().to_string();
                let Some((scope, method)) = partial_callable(&text) else {
                    return;
                };
                let message = format!(
                    "The partially supported callable '{scope}::{method}' is deprecated since PHP 8.2"
                );
                let standalone = node.parent().is_some_and(|p| kind(&p) == Some(N::Arg));
                if standalone {
                    self.fix(
                        DEPRECATED_SYNTAX,
                        range,
                        message,
                        &format!("Replace with '{scope}::{method}(...)'"),
                        vec![(range, format!("{scope}::{method}(...)"))],
                    );
                } else {
                    self.problem(DEPRECATED_SYNTAX, range, message);
                }
            }
            N::ParamList if level >= (8, 0) => self.optional_before_required(node),
            N::StaticCall | N::StaticPropertyFetch if level >= (8, 1) => {
                let Some(class) = node.first_child().filter(|c| kind(c) == Some(N::Name)) else {
                    return;
                };
                let written = name_text(&class);
                if matches!(
                    written.to_ascii_lowercase().as_str(),
                    "self" | "static" | "parent"
                ) {
                    return;
                }
                let fqn = self.names(node).resolve_class_name(&written);
                let Some(info) = self.db.class(&fqn) else {
                    return;
                };
                if info.kind != ClassKind::Trait {
                    return;
                }
                self.problem(
                    DEPRECATED_SYNTAX,
                    class.text_range(),
                    format!(
                        "Accessing static members of trait '{}' directly is deprecated since PHP 8.1",
                        info.name
                    ),
                );
            }
            _ => {}
        }
        if matches!(k, N::ClassDecl | N::AnonymousClass) && level >= (8, 1) {
            self.serializable_without_magic(node);
        }
    }

    /// `get_class()` / `get_parent_class()` without arguments: deprecated
    /// since 8.3 (quick-fix: pass `$this`).
    fn get_class_without_argument(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        let written = name_text(name.syntax());
        let short = written.trim_start_matches('\\').to_ascii_lowercase();
        if !matches!(short.as_str(), "get_class" | "get_parent_class") {
            return;
        }
        let Some(args) = node.children().find(|c| kind(c) == Some(N::ArgList)) else {
            return;
        };
        if args.children().next().is_some() {
            return;
        }
        let in_method = node.ancestors().any(|a| kind(&a) == Some(N::MethodDecl));
        let message = format!("Calling '{short}()' without arguments is deprecated since PHP 8.3");
        let Some(open) =
            ast::significant_tokens(&args).find(|t| t.kind().token() == Some(T::LParen))
        else {
            self.problem(DEPRECATED_SYNTAX, name.syntax().text_range(), message);
            return;
        };
        if in_method {
            let at = open.text_range().end();
            self.fix(
                DEPRECATED_SYNTAX,
                name.syntax().text_range(),
                message,
                "Pass '$this'",
                vec![(TextRange::empty(at), "$this".into())],
            );
        } else {
            self.problem(DEPRECATED_SYNTAX, name.syntax().text_range(), message);
        }
    }

    /// `function f($a = 1, $b)`: deprecated since 8.0 (the default is
    /// ignored); `?T $a = null` before a required parameter since 8.3.
    /// `T $a = null` (implicitly nullable) is exempt and reported by the
    /// implicit-nullable inspection from 8.4.
    fn optional_before_required(&mut self, node: &PhpSyntaxNode) {
        let Some(list) = ast::ParamList::cast(node.clone()) else {
            return;
        };
        let level = self.options.level();
        let params: Vec<ast::Param> = list.params().collect();
        let last_required = params
            .iter()
            .rposition(|p| p.default().is_none() && !p.is_variadic());
        let Some(last_required) = last_required else {
            return;
        };
        let required_name = params[last_required].name().unwrap_or_default();
        for param in &params[..last_required] {
            let (Some(default), Some(variable)) = (param.default(), param.variable()) else {
                continue;
            };
            let null_default = default
                .syntax()
                .text()
                .to_string()
                .trim()
                .eq_ignore_ascii_case("null");
            let ty = param
                .ty()
                .map(|t| t.syntax().text().to_string().trim().to_ascii_lowercase());
            if null_default {
                match &ty {
                    None => {}
                    Some(ty) => {
                        let nullable = ty.starts_with('?')
                            || ty.split('|').any(|t| matches!(t.trim(), "null" | "mixed"));
                        if !nullable {
                            // Implicitly nullable: exempt (reported from 8.4).
                            continue;
                        }
                        if level < (8, 3) {
                            continue;
                        }
                    }
                }
            }
            let since = if null_default && ty.is_some() {
                (8, 3)
            } else {
                (8, 0)
            };
            let name = param.name().unwrap_or_default();
            let removal = TextRange::new(
                variable.text_range().end(),
                default.syntax().text_range().end(),
            );
            self.fix(
                OPTIONAL_BEFORE_REQUIRED,
                default.syntax().text_range(),
                format!(
                    "Optional parameter '${name}' declared before required parameter '${required_name}' is implicitly treated as required (deprecated since PHP {})",
                    v(since)
                ),
                "Remove the default value",
                vec![(removal, String::new())],
            );
        }
    }

    /// A class implementing `Serializable` without `__serialize()` and
    /// `__unserialize()`: deprecated since 8.1.
    fn serializable_without_magic(&mut self, node: &PhpSyntaxNode) {
        let (implements, members): (Vec<ast::Name>, Vec<ast::Member>) =
            if let Some(class) = ast::ClassLike::cast(node.clone()) {
                (class.implements(), class.members().collect())
            } else if let Some(class) = ast::AnonymousClass::cast(node.clone()) {
                let implements = node
                    .children()
                    .find_map(ast::ImplementsClause::cast)
                    .and_then(|e| e.syntax().children().find_map(ast::NameList::cast))
                    .map(|l| l.names().collect())
                    .unwrap_or_default();
                (implements, class.members().collect())
            } else {
                return;
            };
        let Some(name) = implements.iter().find(|name| {
            let written = name_text(name.syntax());
            self.names(node)
                .resolve_class_name(&written)
                .trim_start_matches('\\')
                .eq_ignore_ascii_case("Serializable")
        }) else {
            return;
        };
        let declares = |magic: &str| {
            members.iter().any(|m| {
                ast::MethodDecl::cast(m.syntax().clone())
                    .and_then(|m| m.name())
                    .is_some_and(|n| {
                        n.syntax()
                            .text()
                            .to_string()
                            .trim()
                            .eq_ignore_ascii_case(magic)
                    })
            })
        };
        let mut has_serialize = declares("__serialize");
        let mut has_unserialize = declares("__unserialize");
        if !(has_serialize && has_unserialize) {
            // Inherited magic methods count.
            if let Some(info) = ast::ClassLike::cast(node.clone())
                .and_then(|class| self.enclosing_class_of_decl(&class))
            {
                let ty = PhpType::named(info.fqn.clone());
                has_serialize = has_serialize || self.has_magic(&ty, "__serialize");
                has_unserialize = has_unserialize || self.has_magic(&ty, "__unserialize");
            }
        }
        if has_serialize && has_unserialize {
            return;
        }
        self.problem(
            DEPRECATED_SYNTAX,
            name.syntax().text_range(),
            "Implementing 'Serializable' without '__serialize()' and '__unserialize()' is deprecated since PHP 8.1".into(),
        );
    }
}

#[cfg(test)]
#[path = "level_gates_tests.rs"]
mod tests;
