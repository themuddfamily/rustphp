//! PHP intentions and quick-fixes offered at the caret (Alt+Enter):
//!
//! - Imports: import a class (one entry per candidate; the UI folds several
//!   candidates of one short name into a chooser), import and simplify a
//!   qualified name, expand an imported name to its fully qualified form,
//!   optimize imports, split a group `use` and group single statements (both
//!   keep the comments of every clause).
//! - Create from usage: method, static method, property, constant, enum
//!   case, function, class / interface / enum (in the PSR-4 file, from
//!   `new`, type positions, `extends`/`implements`, static calls, constant
//!   fetches, `instanceof`, `catch` and attributes), local variable,
//!   parameter, closure `use` of an outer variable, `@property` / `@method`
//!   for magic access.
//! - Types & declarations: `void` / `never` return type, declared types
//!   from PHPDoc (with the language level's native spelling, optionally
//!   removing the tag) and from inference (parameters, return, property),
//!   make nullable (parameters, return, properties), `#[\Override]` (8.3),
//!   `final`, `readonly`, implement missing methods, missing enum `match`
//!   arms, change visibility (methods, properties, constants), make static
//!   / non-static, `declare(strict_types=1)`, constructor promotion.
//! - Code conversions: `array()` ↔ `[]`, `switch` → `match`, closure ↔
//!   arrow function, closure → first-class callable, `isset($a) ? $a : $b`
//!   → `??`, `$a = $a ?? $b` → `??=`, `get_class($x)` → `$x::class`,
//!   `strpos() !== false` → `str_contains()`, double → single quotes,
//!   concatenation → interpolation / `sprintf()`, `list()` → `[]`,
//!   positional → named arguments, invert / split / merge `if`, ternary ↔
//!   `if`, flip binary operands, `define()` → `const`.
//!
//! Every intention is a title with text edits of the current file, or a
//! new file to create.
//!
//! Semantic-safety rules of the conversions (each is a precondition; the
//! intention is not offered otherwise):
//! - concatenation → interpolation: only plain variables and property
//!   chains (`$a`, `$a->b->c`) are interpolated; calls, array accesses and
//!   other expressions keep `sprintf()` / concatenation.
//! - `strpos(...) !== false` → `str_contains()`: PHP ≥ 8.0, exactly two
//!   positional arguments.
//! - `switch` → `match`: PHP ≥ 8.0; every non-empty case is one statement
//!   ending in `break` or a `return`; direct `match` only for homogeneous
//!   literal labels (strict equality equals loose equality), otherwise the
//!   loose comparison is kept through `match (true)` on a frozen subject.
//! - closure → arrow function: a single `return` body, no by-reference
//!   capture or return, and every free variable of the body is a parameter
//!   or captured with `use` (arrow functions capture implicitly).
//! - positional → named arguments: PHP ≥ 8.0, a statically known callee
//!   (function, constructor, `self`/final method), no variadic or spread.
//! - flip binary operands: both operands free of side effects (no calls,
//!   assignments, `++`/`--`, `new`); `&&`/`||` are only flipped between
//!   such operands because evaluation order changes; `+` is not flipped for
//!   arrays (array union is not commutative).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::model::{ClassKind, Visibility};
use rustphp_semantic::php::names::{NameContext, NameRole};
use rustphp_semantic::php::{MemberKind, PhpDb, PhpType};
use rustphp_syntax::php::ast::{self, ClassLike, Expr, FunctionLike, Member, PhpAstNode, Stmt};
use rustphp_syntax::php::query::doc_comment;
use rustphp_syntax::php::{PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::registry::UNUSED_IMPORT;
use super::smells::{line_indent, trimmed};
use super::{kind, name_text, own_descendants, Cx, Options, N};

#[path = "intentions_conversions.rs"]
mod conversions;
#[path = "intentions_match_switch.rs"]
mod match_switch;
#[path = "intentions_strings.rs"]
mod string_forms;

/// A class declaration and the text of its file.
struct ClassSite {
    path: PathBuf,
    node: PhpSyntaxNode,
    text: String,
}

fn closure_use_edit(closure: &ast::Closure, name: &str) -> Option<(TextRange, String)> {
    let variable = format!("${name}");
    if closure.uses().any(|capture| {
        ast::significant_tokens(capture.syntax())
            .any(|token| token.kind().token() == Some(T::Variable) && token.text() == variable)
    }) || FunctionLike::Closure(closure.clone())
        .params()
        .any(|param| param.name().as_deref() == Some(name))
    {
        return None;
    }
    if let Some(list) = closure
        .syntax()
        .children()
        .find(|child| kind(child) == Some(N::ClosureUseList))
    {
        let tokens = ast::significant_tokens(&list).collect::<Vec<_>>();
        let close = tokens
            .iter()
            .rposition(|token| token.kind().token() == Some(T::RParen))?;
        let close_at = usize::from(tokens[close].text_range().start() - list.text_range().start());
        let text = list.text().to_string();
        let before = text.get(..close_at)?.trim_end();
        let separator = if before.ends_with('(') || before.ends_with(',') {
            ""
        } else {
            ", "
        };
        return Some((
            TextRange::empty(tokens[close].text_range().start()),
            format!("{separator}{variable}"),
        ));
    }
    let params = closure
        .syntax()
        .children()
        .find(|child| kind(child) == Some(N::ParamList))?;
    Some((
        TextRange::empty(params.text_range().end()),
        format!(" use ({variable})"),
    ))
}

#[cfg(test)]
#[path = "intentions_create_tests.rs"]
mod create_tests;
#[path = "intentions_declarations.rs"]
mod declarations;
#[cfg(test)]
#[path = "intentions_declarations_tests.rs"]
mod declarations_tests;
#[path = "intentions_imports.rs"]
mod imports;
#[cfg(test)]
#[path = "intentions_imports_tests.rs"]
mod imports_tests;
#[path = "intentions_inferred.rs"]
mod inferred;
#[cfg(test)]
#[path = "intentions_safety_tests.rs"]
mod safety_tests;

#[cfg(test)]
#[path = "intentions_inferred_tests.rs"]
mod inferred_tests;

#[cfg(test)]
#[path = "intentions_closure_tests.rs"]
mod closure_use_tests;

#[cfg(test)]
#[path = "intentions_magic_doc_tests.rs"]
mod magic_doc_tests;

#[cfg(test)]
#[path = "intentions_parameter_tests.rs"]
mod parameter_tests;

#[derive(Clone, Copy)]
enum NewClassLike {
    Class,
    Interface,
    Enum,
}

impl NewClassLike {
    fn label(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Enum => "enum",
        }
    }
}

#[cfg(test)]
#[path = "intentions_classlike_tests.rs"]
mod classlike_tests;
#[cfg(test)]
#[path = "intentions_conversion_behavior_tests.rs"]
mod conversion_behavior_tests;
#[cfg(test)]
#[path = "intentions_implementation_tests.rs"]
mod implementation_tests;

/// One intention: edits of the current file and/or a file to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpIntention {
    pub title: String,
    pub edits: Vec<(TextRange, String)>,
    /// `(path, content)` of a new file (create class in its PSR-4 location).
    pub new_file: Option<(PathBuf, String)>,
    /// Edits of another project file (create a member in a class declared
    /// there); `edits` is then empty.
    pub other_file: Option<(PathBuf, Vec<(TextRange, String)>)>,
}

fn edit(title: impl Into<String>, edits: Vec<(TextRange, String)>) -> PhpIntention {
    PhpIntention {
        title: title.into(),
        edits,
        new_file: None,
        other_file: None,
    }
}

/// Intentions available at `offset` in `path` (text from the database).
/// `candidates` maps a short class name to the fully qualified names the
/// index knows (for "Import class").
pub fn intentions_at(
    db: &PhpDb,
    path: &Path,
    offset: TextSize,
    options: &Options,
    candidates: &dyn Fn(&str) -> Vec<String>,
) -> Vec<PhpIntention> {
    let Some(parse) = db.parse(path) else {
        return Vec::new();
    };
    let root = parse.syntax_node();
    let text = db.text(path).unwrap_or_default();
    let mut cx = Cx {
        db,
        path,
        root: root.clone(),
        text: &text,
        problems: Vec::new(),
        names: Default::default(),
        units: Default::default(),
        options,
        signatures: Default::default(),
        throws: Default::default(),
        anonymous_vars: Default::default(),
    };
    let Some(token) = token_at(&root, offset) else {
        return Vec::new();
    };
    let Some(start) = token.parent() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    cx.import_intentions(&start, candidates, &mut out);
    cx.create_intentions(&start, &mut out);
    cx.declaration_intentions(&start, &token, &mut out);
    cx.conversion_intentions(&start, &token, &mut out);
    if let Some(call) = start.ancestors().find(|n| {
        matches!(
            kind(n),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
        )
    }) {
        let unit =
            rustphp_semantic::php::query::unit_at(db, path, &root, call.text_range().start());
        if let Some(metadata) = rustphp_semantic::php::signature::callee_of(db, &unit, &call)
            .and_then(|c| c.location)
            .and_then(|l| rustphp_semantic::php::deprecation::declaration(db, &l))
        {
            if let Some(replacement) = rustphp_semantic::php::deprecation::replacement_edit(
                db,
                path,
                &call,
                &metadata,
                options.level(),
            ) {
                out.push(edit(
                    format!("Replace deprecated call with '{}'", replacement.replacement),
                    vec![(replacement.range, replacement.replacement)],
                ));
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|i| seen.insert(i.title.clone()));
    out
}

fn token_at(root: &PhpSyntaxNode, offset: TextSize) -> Option<PhpSyntaxToken> {
    let at = rustphp_syntax::php::query::token_at_offset(root, offset);
    let mut significant = None;
    let mut trivia = None;
    for t in at {
        if t.kind().is_trivia() {
            trivia = Some(t);
        } else if t.text_range().contains(offset) {
            // At a shared boundary the token beginning here owns the caret;
            // the previous punctuation must not select an unrelated statement.
            return Some(t);
        } else {
            significant = Some(t);
        }
    }
    // At the end of a token followed by whitespace/EOF, retain that token.
    significant.or(trivia)
}

fn ancestor<A: PhpAstNode>(node: &PhpSyntaxNode) -> Option<A> {
    node.ancestors().find_map(A::cast)
}

/// Where a new `use` line goes: after the last `use` of the scope, else
/// after the namespace declaration, else after `<?php` / `declare`.
fn import_insertion(root: &PhpSyntaxNode, at: &PhpSyntaxNode, text: &str) -> (TextSize, String) {
    let scope = at
        .ancestors()
        .find(|a| kind(a) == Some(N::NamespaceDecl))
        .map(|ns| {
            ns.children()
                .find(|c| kind(c) == Some(N::Block))
                .unwrap_or_else(|| root.clone())
        })
        .unwrap_or_else(|| root.clone());
    let uses: Vec<PhpSyntaxNode> = scope
        .children()
        .filter(|c| kind(c) == Some(N::UseDecl))
        .filter(|c| c.text_range().start() <= at.text_range().start())
        .collect();
    if let Some(last) = uses.last() {
        let indent = line_indent(text, last.text_range().start());
        return (last.text_range().end(), format!("\n{indent}use {{}};"));
    }
    let namespace = root.descendants().find(|n| {
        kind(n) == Some(N::NamespaceDecl) && n.text_range().start() <= at.text_range().start()
    });
    if let Some(ns) = namespace {
        if let Some(semi) =
            ast::significant_tokens(&ns).find(|t| t.kind().token() == Some(T::Semicolon))
        {
            return (semi.text_range().end(), "\n\nuse {};".into());
        }
        if let Some(brace) = ns
            .children()
            .find(|c| kind(c) == Some(N::Block))
            .and_then(|b| ast::significant_tokens(&b).next())
        {
            return (brace.text_range().end(), "\n    use {};".into());
        }
    }
    let declare = root.children().find(|c| kind(c) == Some(N::DeclareStmt));
    if let Some(d) = declare {
        return (d.text_range().end(), "\n\nuse {};".into());
    }
    let open = root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind().token() == Some(T::OpenTag));
    match open {
        Some(o) => (
            o.text_range().end(),
            if o.text().ends_with('\n') {
                "\nuse {};\n".into()
            } else {
                "\n\nuse {};\n".into()
            },
        ),
        None => (TextSize::from(0), "use {};\n".into()),
    }
}

fn use_edit(
    root: &PhpSyntaxNode,
    at: &PhpSyntaxNode,
    text: &str,
    fqn: &str,
) -> (TextRange, String) {
    let (offset, template) = import_insertion(root, at, text);
    (TextRange::empty(offset), template.replace("{}", fqn))
}

/// Parameter names for a stub from call arguments (`$user` → `$user`, else `$argN`).
fn param_names(args: Option<ast::ArgList>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, arg) in args
        .iter()
        .flat_map(|a| a.args().collect::<Vec<_>>())
        .enumerate()
    {
        let name = match arg.value() {
            Some(Expr::Variable(v)) if v.name() != "this" => v.name(),
            Some(Expr::PropertyFetch(p)) => p.name().map(|n| n.name()).unwrap_or_default(),
            _ => String::new(),
        };
        let name = if name.is_empty() || out.contains(&format!("${name}")) {
            format!("$arg{}", i + 1)
        } else {
            format!("${name}")
        };
        out.push(name);
    }
    out
}

/// The offset before the closing `}` of a class-like body and the member indent.
fn class_body_end(class: &PhpSyntaxNode, text: &str) -> Option<(TextSize, String)> {
    let list = class.children().find(|c| kind(c) == Some(N::MemberList))?;
    let close = ast::significant_tokens(&list).last()?;
    if close.kind().token() != Some(T::RBrace) {
        return None;
    }
    let class_indent = line_indent(text, class.text_range().start());
    Some((close.text_range().start(), format!("{class_indent}    ")))
}

fn class_body_start(class: &PhpSyntaxNode, text: &str) -> Option<(TextSize, String)> {
    let list = class.children().find(|c| kind(c) == Some(N::MemberList))?;
    let open = ast::significant_tokens(&list).next()?;
    let class_indent = line_indent(text, class.text_range().start());
    Some((open.text_range().end(), format!("{class_indent}    ")))
}

/// Inserts a member before the closing brace: keeps a blank line before it.
fn member_insertion(
    class: &PhpSyntaxNode,
    text: &str,
    member: &str,
) -> Option<(TextRange, String)> {
    let (at, indent) = class_body_end(class, text)?;
    let before = &text[..usize::from(at)];
    let trimmed_end = before.trim_end();
    let start = TextSize::from(trimmed_end.len() as u32);
    let empty_body = trimmed_end.ends_with('{');
    let class_indent = indent.strip_suffix("    ").unwrap_or("").to_string();
    let body: String = member
        .lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{indent}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lead = if empty_body { "\n" } else { "\n\n" };
    Some((
        TextRange::new(start, at),
        format!("{lead}{body}\n{class_indent}"),
    ))
}

fn negate(cond: &str, expr: Option<&Expr>) -> String {
    let c = cond.trim();
    if let Some(rest) = c.strip_prefix('!') {
        let rest = rest.trim();
        if rest.starts_with('(') && rest.ends_with(')') && balanced(&rest[1..rest.len() - 1]) {
            return rest[1..rest.len() - 1].to_string();
        }
        if !rest.contains(' ') {
            return rest.to_string();
        }
    }
    if let Some(Expr::BinaryExpr(b)) = expr {
        if let (Some(op), Some(l), Some(r)) = (b.op(), b.lhs(), b.rhs()) {
            let flipped = match op.text() {
                "==" => Some("!="),
                "!=" => Some("=="),
                "===" => Some("!=="),
                "!==" => Some("==="),
                "<" => Some(">="),
                ">=" => Some("<"),
                ">" => Some("<="),
                "<=" => Some(">"),
                _ => None,
            };
            if let Some(f) = flipped {
                return format!("{} {f} {}", trimmed(l.syntax()).1, trimmed(r.syntax()).1);
            }
        }
    }
    if c.contains(' ') || c.contains("&&") || c.contains("||") {
        format!("!({c})")
    } else {
        format!("!{c}")
    }
}

fn balanced(s: &str) -> bool {
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// The inner statements text of a `{ … }` block, dedented by one level.
fn block_inner(block: &PhpSyntaxNode, indent_from: &str, indent_to: &str) -> String {
    let text = block.text().to_string();
    let inner = text
        .trim()
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .unwrap_or("")
        .trim_matches('\n')
        .trim_end();
    inner
        .lines()
        .map(|l| match l.strip_prefix(indent_from) {
            Some(rest) => format!("{indent_to}{rest}"),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const NATIVE: &[&str] = &[
    "int", "float", "string", "bool", "array", "callable", "iterable", "object", "mixed", "void",
    "null", "false", "true", "never", "static", "self", "parent",
];

/// A PHPDoc type that can be written natively as is at language `level`
/// (`?T` from 7.1, unions from 8.0, `mixed` from 8.0, standalone `null` /
/// `false` / `true` from 8.2, `never` from 8.1). `T|null` is written as
/// `?T` before 8.0. `void`, `never` and `static` are return types only.
fn native_doc_type(doc: &str, level: (u8, u8), return_position: bool) -> Option<String> {
    let t = doc.trim();
    if t.is_empty() || t.contains(['<', '{', '[', '(', '&', ' ']) {
        return None;
    }
    let nullable_prefix = t.starts_with('?');
    let parts: Vec<&str> = t.trim_start_matches('?').split('|').collect();
    if nullable_prefix && (parts.len() > 1 || level < (7, 1)) {
        return None;
    }
    for p in &parts {
        let lower = p.to_ascii_lowercase();
        let class_like = p
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c == '\\');
        if !(NATIVE.contains(&lower.as_str()) || class_like) {
            return None;
        }
        if lower == "void" && (parts.len() > 1 || level < (7, 1)) {
            return None;
        }
        if matches!(lower.as_str(), "void" | "never" | "static") && !return_position {
            return None;
        }
        if lower == "never" && level < (8, 1)
            || lower == "mixed" && level < (8, 0)
            || lower == "object" && level < (7, 2)
            || lower == "iterable" && level < (7, 1)
            || lower == "static" && level < (8, 0)
        {
            return None;
        }
        if matches!(lower.as_str(), "null" | "false" | "true") && parts.len() == 1 && level < (8, 2)
        {
            return None;
        }
        if matches!(lower.as_str(), "true") && level < (8, 2) {
            return None;
        }
    }
    if parts.len() == 1 {
        return Some(t.to_string());
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case("mixed")) {
        return None;
    }
    let without_null: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| !p.eq_ignore_ascii_case("null"))
        .collect();
    if level < (8, 0) {
        // Only `T|null` has a pre-8.0 spelling.
        return match without_null.as_slice() {
            [single] if parts.len() == 2 && level >= (7, 1) => Some(format!("?{single}")),
            _ => None,
        };
    }
    if without_null.len() == 1 && parts.len() == 2 {
        return Some(format!("?{}", without_null[0]));
    }
    if without_null.iter().any(|p| p.eq_ignore_ascii_case("false")) && level < (8, 0) {
        return None;
    }
    Some(t.to_string())
}

fn doc_tag_type(doc: &str, tag: &str, var: Option<&str>) -> Option<String> {
    for line in doc.lines() {
        let line = line.trim().trim_start_matches(['/', '*']).trim();
        let Some(rest) = line.strip_prefix(tag) else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let mut words = rest.split_whitespace();
        let ty = words.next()?;
        match var {
            Some(v) => {
                if words.next() == Some(&format!("${v}")) {
                    return Some(ty.to_string());
                }
            }
            None => return Some(ty.to_string()),
        }
    }
    None
}

impl Cx<'_> {
    // ----- imports ----------------------------------------------------------------------

    fn import_intentions(
        &mut self,
        start: &PhpSyntaxNode,
        candidates: &dyn Fn(&str) -> Vec<String>,
        out: &mut Vec<PhpIntention>,
    ) {
        if let Some(group) = ancestor::<ast::UseDecl>(start) {
            self.use_decl_intentions(&group, out);
            return;
        }
        let Some(name) = start.ancestors().find(|a| kind(a) == Some(N::Name)) else {
            return;
        };
        if name.ancestors().any(|a| {
            kind(&a) == Some(N::NamespaceDecl) && a.children().next().as_ref() == Some(&name)
        }) {
            return;
        }
        let written = name_text(&name);
        let lower = written.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "self" | "static" | "parent" | "true" | "false" | "null"
        ) || rustphp_semantic::php::types::keyword_type(&written).is_some()
        {
            return;
        }
        let parent_kind = name.parent().and_then(|p| kind(&p));
        let function_position = matches!(parent_kind, Some(N::FuncCall));
        let constant_position = matches!(parent_kind, Some(N::ConstFetch));
        let names = self.names(&name);
        if function_position || constant_position {
            let role = if function_position {
                NameRole::Function
            } else {
                NameRole::Constant
            };
            let resolved = names.resolve_function_or_constant(&written, role);
            let found = if function_position {
                self.db.first_function(&resolved).is_some()
            } else {
                self.db.first_constant(&resolved).is_some()
            };
            if !found && !written.contains('\\') {
                for fqn in candidates(&written).into_iter().take(8) {
                    let exists = if function_position {
                        self.db.function(&fqn).is_some()
                    } else {
                        self.db.constant(&fqn).is_some()
                    };
                    if exists {
                        let what = if function_position {
                            "function"
                        } else {
                            "const"
                        };
                        let (range, text) =
                            use_edit(&self.root, &name, self.text, &format!("{what} {fqn}"));
                        out.push(edit(
                            format!(
                                "Import {} '{fqn}'",
                                if function_position {
                                    "function"
                                } else {
                                    "constant"
                                }
                            ),
                            vec![(range, text)],
                        ));
                    }
                }
            }
            return;
        }
        let fqn = names.resolve_class_name(&written);
        let short = written
            .trim_start_matches('\\')
            .rsplit('\\')
            .next()
            .unwrap_or(&written)
            .to_string();
        match self.db.class(&fqn) {
            None if !written.contains('\\') => {
                let mut list: Vec<String> = candidates(&short)
                    .into_iter()
                    .filter(|c| {
                        c.rsplit('\\')
                            .next()
                            .is_some_and(|s| s.eq_ignore_ascii_case(&short))
                    })
                    .collect();
                list.sort();
                list.dedup();
                for candidate in list.into_iter().take(10) {
                    let (range, text) = use_edit(&self.root, &name, self.text, &candidate);
                    let mut edits = vec![(range, text)];
                    let declared = candidate
                        .rsplit('\\')
                        .next()
                        .unwrap_or(&candidate)
                        .to_string();
                    if declared != short {
                        edits.push((name.text_range(), declared.clone()));
                    }
                    out.push(edit(format!("Import class '{candidate}'"), edits));
                    // With an alias (`use Vendor\Http\Client as HttpClient;`).
                    let segments: Vec<&str> = candidate.split('\\').collect();
                    if segments.len() >= 2 {
                        let prev = segments[segments.len() - 2];
                        let alias = if prev.eq_ignore_ascii_case(&declared) {
                            format!("{declared}Alias")
                        } else {
                            format!("{prev}{declared}")
                        };
                        let (range, text) = use_edit(
                            &self.root,
                            &name,
                            self.text,
                            &format!("{candidate} as {alias}"),
                        );
                        out.push(edit(
                            format!("Import class '{candidate}' as '{alias}'"),
                            vec![(range, text), (name.text_range(), alias)],
                        ));
                    }
                }
            }
            Some(class) if written.contains('\\') => {
                let current = names.resolve_class_name(&short);
                let free =
                    current.eq_ignore_ascii_case(&class.fqn) || self.db.class(&current).is_none();
                if free && !name.ancestors().any(|a| kind(&a) == Some(N::UseDecl)) {
                    let mut edits = vec![(name.text_range(), short.clone())];
                    if !current.eq_ignore_ascii_case(&class.fqn) {
                        edits.insert(0, use_edit(&self.root, &name, self.text, &class.fqn));
                    }
                    out.push(edit(
                        format!("Import '{}' and use the short name", class.fqn),
                        edits,
                    ));
                }
            }
            Some(class) => {
                let namespace = names.namespace.clone();
                let same_namespace = class
                    .fqn
                    .rsplit_once('\\')
                    .map_or(namespace.is_empty(), |(ns, _)| {
                        ns.eq_ignore_ascii_case(&namespace)
                    });
                if !same_namespace && class.fqn.contains('\\') {
                    out.push(edit(
                        format!("Replace with the fully qualified name '\\{}'", class.fqn),
                        vec![(name.text_range(), format!("\\{}", class.fqn))],
                    ));
                }
            }
            None => {}
        }
    }

    fn use_decl_intentions(&mut self, decl: &ast::UseDecl, out: &mut Vec<PhpIntention>) {
        let kind_of = |d: &ast::UseDecl| match d.kind() {
            ast::UseKind::Function => "function ",
            ast::UseKind::Const => "const ",
            _ => "",
        };
        // Split a group use; comments stay with their clause.
        if let Some(group) = decl.groups().next() {
            let prefix = group
                .prefix()
                .map(|p| name_text(p.syntax()))
                .unwrap_or_default();
            let keyword = kind_of(decl);
            let indent = line_indent(self.text, decl.syntax().text_range().start());
            let (clauses, orphans) = imports::group_clauses(self.text, decl, &group);
            let lines: Vec<String> = clauses
                .iter()
                .filter_map(|(c, commented)| {
                    let name = name_text(c.name()?.syntax());
                    let own = match c.own_kind() {
                        Some(ast::UseKind::Function) => "function ",
                        Some(ast::UseKind::Const) => "const ",
                        _ => "",
                    };
                    let alias = c
                        .alias()
                        .map(|a| format!(" as {}", a.name()))
                        .unwrap_or_default();
                    let statement = imports::Commented {
                        text: format!(
                            "use {keyword}{own}{}\\{name}{alias};",
                            prefix.trim_end_matches('\\')
                        ),
                        ..commented.clone()
                    };
                    Some(statement.render(&indent))
                })
                .chain(orphans.iter().map(|comment| format!("{indent}{comment}")))
                .collect();
            if !lines.is_empty() {
                let (range, _) = trimmed(decl.syntax());
                out.push(edit(
                    "Split into separate 'use' statements",
                    vec![(range, lines.join("\n").trim_start().to_string())],
                ));
            }
        }
        // Group single `use` statements of the same namespace. With comments
        // the group is written one clause per line so that every comment
        // keeps its clause (a trailing comma needs PHP 7.2).
        if decl.groups().next().is_none() && decl.clauses().count() == 1 {
            let clause_of = |d: &ast::UseDecl| -> Option<(String, String)> {
                let c = d.clauses().next()?;
                let fqn = name_text(c.name()?.syntax())
                    .trim_start_matches('\\')
                    .to_string();
                let alias = c
                    .alias()
                    .map(|a| format!(" as {}", a.name()))
                    .unwrap_or_default();
                Some((fqn, alias))
            };
            if let (Some((fqn, _)), Some(scope)) = (clause_of(decl), decl.syntax().parent()) {
                if let Some((prefix, _)) = fqn.rsplit_once('\\') {
                    let keyword = kind_of(decl);
                    let members: Vec<(ast::UseDecl, String)> = scope
                        .children()
                        .filter_map(ast::UseDecl::cast)
                        .filter(|d| {
                            d.groups().next().is_none()
                                && d.clauses().count() == 1
                                && kind_of(d) == keyword
                        })
                        .filter_map(|d| {
                            let (f, alias) = clause_of(&d)?;
                            let (p, rest) = f.rsplit_once('\\')?;
                            p.eq_ignore_ascii_case(prefix)
                                .then(|| (d.clone(), format!("{rest}{alias}")))
                        })
                        .collect();
                    if members.len() >= 2 {
                        let nodes: Vec<PhpSyntaxNode> =
                            members.iter().map(|(d, _)| d.syntax().clone()).collect();
                        let (commented, orphans) = imports::statements(self.text, &scope, &nodes);
                        let names: Vec<String> = members.iter().map(|(_, n)| n.clone()).collect();
                        let with_comments = commented
                            .iter()
                            .any(|c| !c.leading.is_empty() || c.trailing.is_some())
                            || !orphans.is_empty();
                        let indent = line_indent(self.text, nodes[0].text_range().start());
                        let grouped = if with_comments {
                            let inner = format!("{indent}    ");
                            let last = names.len() - 1;
                            let lines: Vec<String> = names
                                .iter()
                                .zip(&commented)
                                .enumerate()
                                .map(|(i, (name, c))| {
                                    let comma = if i < last || self.options.level() >= (7, 2) {
                                        ","
                                    } else {
                                        ""
                                    };
                                    imports::Commented {
                                        text: format!("{name}{comma}"),
                                        ..c.clone()
                                    }
                                    .render(&inner)
                                })
                                .chain(orphans.iter().map(|o| format!("{inner}{o}")))
                                .collect();
                            format!(
                                "use {keyword}{prefix}\\{{\n{}\n{indent}}};",
                                lines.join("\n")
                            )
                        } else {
                            format!("use {keyword}{prefix}\\{{{}}};", names.join(", "))
                        };
                        let mut edits = Vec::new();
                        for (i, c) in commented.iter().enumerate() {
                            if i == 0 {
                                // The statement and its trailing comment (moved
                                // into the group).
                                edits.push((
                                    TextRange::new(trimmed(&nodes[0]).0.start(), c.range.end()),
                                    grouped.clone(),
                                ));
                            } else {
                                // The whole lines of the statement and its comments.
                                edits.push((imports::line_range(self.text, c), String::new()));
                            }
                        }
                        out.push(edit(format!("Group 'use' statements of '{prefix}'"), edits));
                    }
                }
            }
        }
        // Optimize imports: remove unused, sort the single-clause class imports.
        let problems = super::inspect_with(self.db, self.path, self.options);
        let unused: Vec<TextRange> = problems
            .iter()
            .filter(|p| p.diagnostic.code == UNUSED_IMPORT)
            .map(|p| p.diagnostic.range)
            .collect();
        let Some(scope) = decl.syntax().parent() else {
            return;
        };
        let uses: Vec<PhpSyntaxNode> = scope
            .children()
            .filter(|c| kind(c) == Some(N::UseDecl))
            .collect();
        let (Some(first), Some(last)) = (uses.first(), uses.last()) else {
            return;
        };
        let contiguous = scope
            .children()
            .filter(|c| {
                c.text_range().start() >= first.text_range().start()
                    && c.text_range().end() <= last.text_range().end()
            })
            .all(|c| kind(&c) == Some(N::UseDecl));
        if !contiguous {
            return;
        }
        let (commented, orphans) = imports::statements(self.text, &scope, &uses);
        let mut lines: Vec<imports::Commented> = Vec::new();
        for (u, c) in uses.iter().zip(commented) {
            if unused.iter().any(|r| u.text_range().contains_range(*r)) {
                // Keep multi-clause statements whose other clauses are used.
                let clauses = ast::UseDecl::cast(u.clone())
                    .map(|d| d.clauses().count())
                    .unwrap_or(0);
                if clauses <= 1 {
                    continue;
                }
            }
            lines.push(c);
        }
        let sort_key = |l: &imports::Commented| {
            let rank = if l.text.starts_with("use function") {
                1
            } else if l.text.starts_with("use const") {
                2
            } else {
                0
            };
            (rank, l.text.to_ascii_lowercase())
        };
        lines.sort_by_key(sort_key);
        lines.dedup_by(|a, b| a.text == b.text);
        let indent = line_indent(self.text, first.text_range().start());
        let start = trimmed(first).0.start();
        let end = lines
            .iter()
            .map(|l| l.range.end())
            .max()
            .unwrap_or(TextSize::from(0))
            .max(trimmed(last).0.end());
        let new = lines
            .iter()
            .map(|l| l.render(&indent))
            .chain(orphans.iter().map(|o| format!("{indent}{o}")))
            .collect::<Vec<_>>()
            .join("\n")
            .trim_start()
            .to_string();
        let range = TextRange::new(start, end);
        if new != self.text[range] {
            out.push(edit("Optimize imports", vec![(range, new)]));
        }
    }

    // ----- create from usage ----------------------------------------------------------------

    fn writable_create_path(&self, path: &Path) -> bool {
        let facts = self.options.composer.as_deref();
        rustphp_semantic::php::create_guard::writable_target(
            path,
            facts.map(|facts| facts.root.as_path()),
            &self.options.root_prefixes,
            facts.map(|facts| facts.vendor_dir.as_path()),
        )
    }

    fn create_intentions(&mut self, start: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        if !self.writable_create_path(self.path) {
            return;
        }
        if let Some(name) = start.ancestors().find(|node| kind(node) == Some(N::Name)) {
            if let Some(parent) = name.ancestors().skip(1).find(|node| {
                matches!(
                    kind(node),
                    Some(
                        N::ImplementsClause
                            | N::ExtendsClause
                            | N::NamedType
                            | N::InstanceofExpr
                            | N::CatchClause
                            | N::Attribute
                            | N::StaticCall
                            | N::ClassConstFetch
                    )
                )
            }) {
                // The name must be the class position of the construct, not an
                // operand or argument inside it.
                let class_position = match kind(&parent) {
                    Some(N::StaticCall | N::ClassConstFetch | N::Attribute) => {
                        parent.first_child().as_ref() == Some(&name)
                    }
                    Some(N::InstanceofExpr) => parent.children().nth(1).as_ref() == Some(&name),
                    _ => true,
                };
                let kinds: &[NewClassLike] = match kind(&parent) {
                    _ if !class_position => &[],
                    Some(N::InstanceofExpr | N::CatchClause) => {
                        &[NewClassLike::Class, NewClassLike::Interface]
                    }
                    Some(N::Attribute | N::StaticCall) => &[NewClassLike::Class],
                    Some(N::ClassConstFetch)
                        if name.next_sibling().is_some_and(|n| {
                            n.text().to_string().eq_ignore_ascii_case("class")
                        }) =>
                    {
                        &[
                            NewClassLike::Class,
                            NewClassLike::Interface,
                            NewClassLike::Enum,
                        ]
                    }
                    Some(N::ClassConstFetch) => &[NewClassLike::Class, NewClassLike::Enum],
                    Some(N::ImplementsClause) => &[NewClassLike::Interface],
                    Some(N::ExtendsClause)
                        if parent
                            .parent()
                            .is_some_and(|p| kind(&p) == Some(N::InterfaceDecl)) =>
                    {
                        &[NewClassLike::Interface]
                    }
                    Some(N::ExtendsClause) => &[NewClassLike::Class],
                    Some(N::NamedType) => &[
                        NewClassLike::Class,
                        NewClassLike::Interface,
                        NewClassLike::Enum,
                    ],
                    _ => &[],
                };
                let mut kinds_done = true;
                if !kinds.is_empty() {
                    let written = name_text(&name);
                    if matches!(
                        written.to_ascii_lowercase().as_str(),
                        "self" | "static" | "parent"
                    ) {
                        return;
                    }
                    let primitive = matches!(
                        written.to_ascii_lowercase().as_str(),
                        "int"
                            | "float"
                            | "string"
                            | "bool"
                            | "array"
                            | "callable"
                            | "iterable"
                            | "mixed"
                            | "void"
                            | "never"
                            | "null"
                            | "false"
                            | "true"
                            | "object"
                            | "self"
                            | "parent"
                            | "static"
                    );
                    let type_position = matches!(
                        kind(&parent),
                        Some(N::ImplementsClause | N::ExtendsClause | N::NamedType)
                    );
                    if !primitive {
                        let fqn = self.names(&parent).resolve_class_name(&written);
                        if self.db.class(&fqn).is_some() && !type_position {
                            // Members of the known class: handled below.
                            kinds_done = false;
                        }
                        if self.db.class(&fqn).is_none() {
                            for candidate in kinds {
                                if matches!(*candidate, NewClassLike::Enum)
                                    && self.options.level() < (8, 1)
                                {
                                    continue;
                                }
                                if let Some(intention) = self.create_class_file(&fqn, *candidate) {
                                    out.push(intention);
                                }
                            }
                        }
                    }
                    if kinds_done {
                        return;
                    }
                }
            }
        }
        let Some(node) = start.ancestors().find(|a| {
            matches!(
                kind(a),
                Some(
                    N::MethodCall
                        | N::StaticCall
                        | N::PropertyFetch
                        | N::ClassConstFetch
                        | N::FuncCall
                        | N::NewExpr
                        | N::Variable
                )
            )
        }) else {
            return;
        };
        match kind(&node) {
            Some(N::MethodCall) => {
                let Some(call) = ast::MethodCall::cast(node.clone()) else {
                    return;
                };
                let (Some(object), Some(name)) = (call.object(), call.name()) else {
                    return;
                };
                if !name
                    .syntax()
                    .text_range()
                    .contains_inclusive(start.text_range().start())
                    && start != name.syntax()
                {
                    return;
                }
                let Some(ty) = self.type_of(object.syntax()) else {
                    return;
                };
                let on_this = matches!(&object, Expr::Variable(v) if v.name() == "this");
                self.create_method(
                    &ty.without_null(),
                    &name.name(),
                    call.args(),
                    false,
                    on_this,
                    out,
                );
            }
            Some(N::StaticCall) => {
                let Some(call) = ast::StaticCall::cast(node.clone()) else {
                    return;
                };
                let (Some(class), Some(name)) = (call.class(), call.name()) else {
                    return;
                };
                let Some(fqn) = self.class_name_at(&class) else {
                    return;
                };
                let own = matches!(
                    name_text(&class).to_ascii_lowercase().as_str(),
                    "self" | "static"
                );
                self.create_method(
                    &PhpType::named(fqn),
                    &name.name(),
                    call.args(),
                    true,
                    own,
                    out,
                );
            }
            Some(N::PropertyFetch) => {
                let Some(fetch) = ast::PropertyFetch::cast(node.clone()) else {
                    return;
                };
                let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
                    return;
                };
                let Some(ty) = self.type_of(object.syntax()) else {
                    return;
                };
                let ty = ty.without_null();
                if self
                    .db
                    .member(&ty, MemberKind::Property, &name.name())
                    .is_some()
                {
                    return;
                }
                let Some(site) = self.class_site(&ty) else {
                    return;
                };
                let on_this = matches!(&object, Expr::Variable(v) if v.name() == "this");
                let visibility = if on_this { "private" } else { "public" };
                if let Some((at, indent)) = class_body_start(&site.node, &site.text) {
                    out.push(self.site_edit(
                        &site,
                        format!("Create property '${}'", name.name()),
                        vec![(
                            TextRange::empty(at),
                            format!("\n{indent}{visibility} ${};\n", name.name()),
                        )],
                    ));
                }
                self.add_magic_doc(
                    &ty,
                    &format!("@property mixed ${}", name.name()),
                    &format!("Add '@property' for '${}'", name.name()),
                    out,
                );
            }
            Some(N::ClassConstFetch) => {
                let Some(fetch) = ast::ClassConstFetch::cast(node.clone()) else {
                    return;
                };
                let (Some(class), Some(name)) = (fetch.class(), fetch.name()) else {
                    return;
                };
                let constant = name.name();
                if constant.eq_ignore_ascii_case("class") || kind(&class) != Some(N::Name) {
                    return;
                }
                let Some(fqn) = self.class_name_at(&class) else {
                    return;
                };
                let ty = PhpType::named(fqn.clone());
                if self
                    .db
                    .member(&ty, MemberKind::Constant, &constant)
                    .is_some()
                    || self
                        .db
                        .member(&ty, MemberKind::EnumCase, &constant)
                        .is_some()
                {
                    return;
                }
                let Some(site) = self.class_site(&ty) else {
                    return;
                };
                let is_enum = kind(&site.node) == Some(N::EnumDecl);
                if let Some((at, indent)) = class_body_start(&site.node, &site.text) {
                    let (title, line) = if is_enum {
                        (
                            format!("Create enum case '{constant}'"),
                            format!("case {constant};"),
                        )
                    } else {
                        (
                            format!("Create constant '{constant}'"),
                            format!("public const {constant} = null;"),
                        )
                    };
                    out.push(self.site_edit(
                        &site,
                        title,
                        vec![(TextRange::empty(at), format!("\n{indent}{line}\n"))],
                    ));
                }
            }
            Some(N::FuncCall) => {
                let Some(call) = ast::FuncCall::cast(node.clone()) else {
                    return;
                };
                let Some(name) = call.name() else { return };
                let written = name_text(name.syntax());
                if written.contains('\\') {
                    return;
                }
                let candidates = self
                    .names(&node)
                    .resolve_function_or_constant(&written, NameRole::Function);
                if self.db.first_function(&candidates).is_some() {
                    return;
                }
                let top = node
                    .ancestors()
                    .find(|a| {
                        a.parent().is_some_and(|p| {
                            matches!(kind(&p), Some(N::SourceFile))
                                || (kind(&p) == Some(N::Block)
                                    && p.parent()
                                        .is_some_and(|pp| kind(&pp) == Some(N::NamespaceDecl)))
                        })
                    })
                    .unwrap_or_else(|| node.clone());
                let params = param_names(call.args()).join(", ");
                let indent = line_indent(self.text, top.text_range().start());
                out.push(edit(
                    format!("Create function '{written}'"),
                    vec![(
                        TextRange::empty(top.text_range().end()),
                        format!("\n\n{indent}function {written}({params})\n{indent}{{\n{indent}}}"),
                    )],
                ));
            }
            Some(N::NewExpr) => {
                let Some(new) = ast::NewExpr::cast(node.clone()) else {
                    return;
                };
                let Some(class) = new.class().filter(|c| kind(c) == Some(N::Name)) else {
                    return;
                };
                let fqn = self.names(&node).resolve_class_name(&name_text(&class));
                if self.db.class(&fqn).is_some() {
                    return;
                }
                if let Some(intention) = self.create_class_file(&fqn, NewClassLike::Class) {
                    out.push(intention);
                }
            }
            Some(N::Variable) => self.create_variable(&node, out),
            _ => {}
        }
    }

    /// Where the project class `ty` is declared (this file or another
    /// project file; never vendor code or stubs).
    fn class_site(&self, ty: &PhpType) -> Option<ClassSite> {
        let classes = self.known_classes(ty)?;
        let [class] = classes.as_slice() else {
            return None;
        };
        let path = &class.location.path;
        if !self.writable_create_path(path) {
            return None;
        }
        if path == self.path {
            return Some(ClassSite {
                path: self.path.to_path_buf(),
                node: super::signature::declaration_at(&self.root, class.location.range)?,
                text: self.text.to_string(),
            });
        }
        let parse = self.db.parse(path)?;
        let root = parse.syntax_node();
        Some(ClassSite {
            path: path.clone(),
            node: super::signature::declaration_at(&root, class.location.range)?,
            text: self.db.text(path)?.to_string(),
        })
    }

    /// An intention editing `site` (here, or the other file).
    fn site_edit(
        &self,
        site: &ClassSite,
        title: String,
        edits: Vec<(TextRange, String)>,
    ) -> PhpIntention {
        if site.path == self.path {
            return edit(title, edits);
        }
        let file = site
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        PhpIntention {
            title: format!("{title} in {file}"),
            edits: Vec::new(),
            new_file: None,
            other_file: Some((site.path.clone(), edits)),
        }
    }

    fn create_method(
        &mut self,
        ty: &PhpType,
        method: &str,
        args: Option<ast::ArgList>,
        is_static: bool,
        own: bool,
        out: &mut Vec<PhpIntention>,
    ) {
        if self.db.member(ty, MemberKind::Method, method).is_some() {
            return;
        }
        let Some(site) = self.class_site(ty) else {
            return;
        };
        let visibility = if own { "private" } else { "public" };
        let modifier = if is_static { " static" } else { "" };
        let params = param_names(args).join(", ");
        let body = format!("{visibility}{modifier} function {method}({params})\n{{\n}}");
        if let Some(e) = member_insertion(&site.node, &site.text, &body) {
            let what = if is_static { "static method" } else { "method" };
            out.push(self.site_edit(&site, format!("Create {what} '{method}'"), vec![e]));
        }
        if !is_static {
            self.add_magic_doc(
                ty,
                &format!("@method mixed {method}()"),
                &format!("Add '@method' for '{method}()'"),
                out,
            );
        }
    }

    /// For classes with `__get`/`__call`: document a missing magic member.
    fn add_magic_doc(&mut self, ty: &PhpType, tag: &str, title: &str, out: &mut Vec<PhpIntention>) {
        let magic = if tag.starts_with("@property") {
            "__get"
        } else {
            "__call"
        };
        if !self.has_magic(ty, magic) {
            return;
        }
        let Some(site) = self.class_site(ty) else {
            return;
        };
        if site.path != self.path
            && self.options.composer.is_none()
            && self.options.root_prefixes.is_empty()
        {
            // Without project roots, the other declaration may be an include-path library.
            return;
        }
        let indent = line_indent(&site.text, site.node.text_range().start());
        let newline = if site.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let doc = doc_comment(&site.node);
        if let Some(doc) = &doc {
            let root = site
                .node
                .ancestors()
                .last()
                .unwrap_or_else(|| site.node.clone());
            let names = NameContext::at(&root, site.node.text_range().start());
            let parsed = rustphp_semantic::php::phpdoc::parse(doc.text(), &names);
            let duplicate = if let Some(name) = tag.strip_prefix("@property mixed $") {
                parsed
                    .properties
                    .iter()
                    .any(|property| property.name == name)
            } else if let Some(name) = tag
                .strip_prefix("@method mixed ")
                .and_then(|text| text.strip_suffix("()"))
            {
                parsed
                    .methods
                    .iter()
                    .any(|method| method.name.eq_ignore_ascii_case(name))
            } else {
                true
            };
            if duplicate {
                return;
            }
        }
        let edits = match doc {
            Some(doc) if doc.text().contains('\n') => {
                let end = doc.text_range().end() - TextSize::from(2);
                vec![(TextRange::empty(end), format!("* {tag}{newline}{indent} "))]
            }
            Some(doc) => {
                let body = doc
                    .text()
                    .trim_start_matches("/**")
                    .trim_end_matches("*/")
                    .trim();
                let description = if body.is_empty() {
                    String::new()
                } else {
                    format!("{body}{newline}{indent} * ")
                };
                vec![(
                    doc.text_range(),
                    format!("/**{newline}{indent} * {description}{tag}{newline}{indent} */"),
                )]
            }
            None => {
                let start = super::first_token(&site.node)
                    .map_or(site.node.text_range().start(), |token| {
                        token.text_range().start()
                    });
                vec![(
                    TextRange::empty(start),
                    format!("/**{newline}{indent} * {tag}{newline}{indent} */{newline}{indent}"),
                )]
            }
        };
        out.push(self.site_edit(&site, title.to_string(), edits));
    }

    fn create_class_file(&self, fqn: &str, class_kind: NewClassLike) -> Option<PhpIntention> {
        let facts = self.options.composer.as_deref();
        let (prefix, dir) = self
            .options
            .root_prefixes
            .iter()
            .map(|(prefix, dir)| (prefix.as_str(), dir, true))
            .chain(
                facts
                    .into_iter()
                    .flat_map(|facts| facts.psr4.iter())
                    .filter(|(_, dir, _)| {
                        !self
                            .options
                            .root_prefixes
                            .iter()
                            .any(|(_, configured)| configured == dir)
                    })
                    .map(|(prefix, dir, _)| (prefix.as_str(), dir, false)),
            )
            .filter(|(prefix, _, _)| {
                let prefix = prefix.trim_matches('\\');
                prefix.is_empty() || fqn.starts_with(&format!("{prefix}\\"))
            })
            .max_by_key(|(prefix, _, configured)| (prefix.trim_matches('\\').len(), *configured))
            .map(|(prefix, dir, _)| (prefix.trim_matches('\\').to_string(), dir.clone()))?;
        let rest = if prefix.is_empty() {
            fqn
        } else {
            &fqn[prefix.len() + 1..]
        };
        let mut path = dir;
        let parts: Vec<&str> = rest.split('\\').collect();
        if parts
            .iter()
            .any(|part| part.is_empty() || part.contains(['/', '.', '\0']))
        {
            return None;
        }
        for p in &parts[..parts.len() - 1] {
            path.push(p);
        }
        let short = parts.last()?;
        path.push(format!("{short}.php"));
        if !self.writable_create_path(&path)
            || path.exists()
            || self.db.text(&path).is_some()
            || rustphp_semantic::php::create_guard::symlink_in_owned_path(
                &path,
                facts.map(|facts| facts.root.as_path()),
                &self.options.root_prefixes,
            )
        {
            return None;
        }
        let namespace = fqn.rsplit_once('\\').map(|(ns, _)| ns.to_string());
        let declaration = class_kind.label();
        let content = match namespace {
            Some(ns) => format!("<?php\n\nnamespace {ns};\n\n{declaration} {short}\n{{\n}}\n"),
            None => format!("<?php\n\n{declaration} {short}\n{{\n}}\n"),
        };
        Some(PhpIntention {
            title: format!(
                "Create {declaration} '{short}' in {}",
                facts
                    .and_then(|facts| path.strip_prefix(&facts.root).ok())
                    .unwrap_or(&path)
                    .display()
            ),
            edits: Vec::new(),
            new_file: Some((path, content)),
            other_file: None,
        })
    }

    fn add_missing_parameter(&self, node: &PhpSyntaxNode, name: &str, out: &mut Vec<PhpIntention>) {
        let Some(func) = node.ancestors().find_map(FunctionLike::cast) else {
            return;
        };
        if !matches!(
            func,
            FunctionLike::FunctionDecl(_) | FunctionLike::MethodDecl(_)
        ) {
            // Closure captures and arrow functions must not change outer signatures.
            return;
        }
        if func.params().any(|param| {
            param.name().as_deref() == Some(name)
                || param.default().is_some()
                || param.is_variadic()
        }) {
            return;
        }
        let Some(list) = func
            .syntax()
            .children()
            .find(|child| kind(child) == Some(N::ParamList))
        else {
            return;
        };
        let Some(close) = ast::significant_tokens(&list)
            .filter(|token| token.kind().token() == Some(T::RParen))
            .last()
        else {
            return;
        };
        let list_text = list.text().to_string();
        if list_text.contains("/*") || list_text.contains("//") {
            return;
        }
        let before_close = usize::from(close.text_range().start() - list.text_range().start());
        let last = list_text.get(..before_close).unwrap_or("").trim_end();
        let separator = if last.ends_with('(') || last.ends_with(',') {
            ""
        } else {
            ", "
        };
        let named = func.name().map(|identifier| identifier.name());
        let same_file_calls = named.as_deref().is_some_and(|name| {
            self.root
                .descendants()
                .any(|candidate| match kind(&candidate) {
                    Some(N::FuncCall) => ast::FuncCall::cast(candidate)
                        .and_then(|call| call.name())
                        .is_some_and(|called| called.text_name().eq_ignore_ascii_case(name)),
                    Some(N::MethodCall) => ast::MethodCall::cast(candidate)
                        .and_then(|call| call.name())
                        .is_some_and(|called| called.name().eq_ignore_ascii_case(name)),
                    Some(N::StaticCall) => ast::StaticCall::cast(candidate)
                        .and_then(|call| call.name())
                        .is_some_and(|called| called.name().eq_ignore_ascii_case(name)),
                    _ => false,
                })
        });
        let title = if same_file_calls {
            format!("Add parameter '${name}' (call sites unchanged)")
        } else {
            format!("Add parameter '${name}'")
        };
        out.push(edit(
            title,
            vec![(
                TextRange::empty(close.text_range().start()),
                format!("{separator}${name}"),
            )],
        ));
    }

    fn create_variable(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(var) = ast::Variable::cast(node.clone()) else {
            return;
        };
        let name = var.name();
        if name == "this" || name.is_empty() {
            return;
        }
        let problems = super::inspect_with(self.db, self.path, self.options);
        let undefined = problems.iter().any(|p| {
            p.diagnostic.code == super::registry::UNDEFINED_VARIABLE
                && p.diagnostic.range == node.text_range()
        });
        if !undefined {
            return;
        }
        let Some(statement) = node.ancestors().find(|a| {
            Stmt::can_cast(a.kind())
                && a.parent().is_some_and(|p| {
                    matches!(
                        kind(&p),
                        Some(N::Block | N::SourceFile | N::AltBlock | N::CaseClause)
                    )
                })
        }) else {
            return;
        };
        // A closure must explicitly capture a variable that was already
        // defined in its enclosing scope; arrow functions capture implicitly.
        if let Some(closure) = node.ancestors().find_map(ast::Closure::cast) {
            let outer = closure
                .syntax()
                .ancestors()
                .skip(1)
                .find(|a| matches!(kind(a), Some(N::FunctionDecl | N::MethodDecl | N::Closure)))
                .unwrap_or_else(|| self.root.clone());
            let namespace = NameContext::at(&self.root, closure.text_range().start()).namespace;
            let defined_outside = own_descendants(&outer).any(|d| {
                kind(&d) == Some(N::Variable)
                    && d.text().to_string().trim() == format!("${name}")
                    && d.text_range().end() <= closure.text_range().start()
                    && NameContext::at(&self.root, d.text_range().start()).namespace == namespace
                    && matches!(super::variable_role(&d), super::Role::Defined { .. })
            }) || FunctionLike::cast(outer.clone()).is_some_and(|f| {
                f.params()
                    .any(|p| p.name().as_deref() == Some(name.as_str()))
            }) || ast::Closure::cast(outer).is_some_and(|enclosing| {
                enclosing.uses().any(|capture| {
                    ast::significant_tokens(capture.syntax()).any(|token| {
                        token.kind().token() == Some(T::Variable)
                            && token.text() == format!("${name}")
                    })
                })
            });
            if defined_outside {
                if let Some(e) = closure_use_edit(&closure, &name) {
                    out.push(edit(
                        format!("Import '${name}' into the closure with 'use'"),
                        vec![e],
                    ));
                }
            }
        }
        // Add a required parameter only to the owning declaration; preserve
        // call sites unless a separate signature refactoring is requested.
        self.add_missing_parameter(node, &name, out);
        let indent = line_indent(self.text, statement.text_range().start());
        out.push(edit(
            format!("Initialize '${name}' before this statement"),
            vec![(
                TextRange::empty(statement.text_range().start()),
                format!("${name} = null;\n{indent}"),
            )],
        ));
    }

    // ----- types and declarations --------------------------------------------------------------

    fn declaration_intentions(
        &mut self,
        start: &PhpSyntaxNode,
        token: &PhpSyntaxToken,
        out: &mut Vec<PhpIntention>,
    ) {
        // `declare(strict_types=1)` on the opening tag.
        if token.kind().token() == Some(T::OpenTag) && !super::signature::strict_types(&self.root) {
            let nl = if token.text().ends_with('\n') {
                ""
            } else {
                "\n"
            };
            out.push(edit(
                "Add 'declare(strict_types=1);'",
                vec![(
                    TextRange::empty(token.text_range().end()),
                    format!("{nl}\ndeclare(strict_types=1);\n"),
                )],
            ));
        }
        // Parameter under the caret.
        if let Some(param) = ancestor::<ast::Param>(start) {
            self.param_intentions(&param, out);
        }
        // Function or method by its name (or return type).
        let on_name = start
            .ancestors()
            .find(|a| matches!(kind(a), Some(N::Identifier | N::ReturnType | N::ParamList)));
        if let Some(func) = start.ancestors().find_map(FunctionLike::cast) {
            let decl_head = on_name.is_some_and(|n| n.parent().as_ref() == Some(func.syntax()));
            if decl_head {
                self.function_intentions(&func, out);
            }
        }
        // Class by its name.
        if let Some(class) = start.ancestors().find_map(ClassLike::cast) {
            let on_class_name = class
                .name()
                .is_some_and(|n| n.syntax().text_range().contains_range(token.text_range()));
            if on_class_name {
                self.class_intentions(&class, out);
            }
        }
        // Property declaration.
        if let Some(prop) = ancestor::<ast::PropertyDecl>(start) {
            self.property_intentions(&prop, out);
            self.property_declaration_intentions(&prop, out);
        }
        if let Some(constant) = ancestor::<ast::ClassConstDecl>(start) {
            self.constant_intentions(&constant, out);
        }
    }

    fn param_intentions(&mut self, param: &ast::Param, out: &mut Vec<PhpIntention>) {
        let name = param.name().unwrap_or_default();
        match param.ty() {
            Some(ty) => {
                let text = ty.syntax().text().to_string();
                let lower = text.trim().to_ascii_lowercase();
                let nullable = lower.starts_with('?')
                    || lower
                        .split('|')
                        .any(|t| matches!(t.trim(), "null" | "mixed"));
                if !nullable {
                    let (range, written) = trimmed(ty.syntax());
                    let new = if matches!(ty, ast::Type::NamedType(_)) {
                        format!("?{written}")
                    } else {
                        format!("{written}|null")
                    };
                    out.push(edit(format!("Make '${name}' nullable"), vec![(range, new)]));
                }
            }
            None => {
                let func = param
                    .syntax()
                    .ancestors()
                    .find(|a| FunctionLike::can_cast(a.kind()));
                let doc = func.as_ref().and_then(doc_comment);
                if let Some(ty) = doc
                    .as_ref()
                    .and_then(|d| doc_tag_type(d.text(), "@param", Some(&name)))
                    .and_then(|t| native_doc_type(&t, self.options.level(), false))
                {
                    let at = param
                        .syntax()
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .find(|t| {
                            matches!(
                                t.kind().token(),
                                Some(
                                    T::Variable
                                        | T::Ellipsis
                                        | T::AmpersandFollowedByVarOrVararg
                                        | T::AmpersandNotFollowedByVarOrVararg
                                )
                            )
                        })
                        .map(|t| t.text_range().start());
                    if let Some(at) = at {
                        out.push(edit(
                            format!("Add declared type '{ty}' from PHPDoc"),
                            vec![(TextRange::empty(at), format!("{ty} "))],
                        ));
                        if let Some(removal) = doc.as_ref().and_then(|d| {
                            declarations::remove_doc_tag(self.text, d, "@param", Some(&name))
                        }) {
                            out.push(edit(
                                format!("Add declared type '{ty}' from PHPDoc and remove the tag"),
                                vec![removal, (TextRange::empty(at), format!("{ty} "))],
                            ));
                        }
                    }
                }
            }
        }
        if param.ty().is_none()
            && !out.iter().any(|a| {
                a.title.starts_with("Add declared type")
                    && a.edits
                        .iter()
                        .any(|(r, _)| param.syntax().text_range().contains_inclusive(r.start()))
            })
        {
            self.inferred_parameter(param, out);
        }
        // Constructor promotion.
        if !param.is_promoted() {
            self.promote(param, out);
        }
        if param.is_promoted() {
            self.demote(param, out);
        }
        if param.is_promoted() {
            if let Some(m) = param.modifiers() {
                if !m.has(ast::Modifier::Readonly) && param.ty().is_some() {
                    out.push(edit(
                        format!("Make '${name}' readonly"),
                        vec![(
                            TextRange::empty(m.syntax().text_range().end()),
                            " readonly".into(),
                        )],
                    ));
                }
            }
        }
    }

    /// A promoted constructor parameter → a declared property assigned in the constructor.
    fn demote(&mut self, param: &ast::Param, out: &mut Vec<PhpIntention>) {
        let Some(method) = param.syntax().ancestors().find_map(ast::MethodDecl::cast) else {
            return;
        };
        let Some(name) = param.name() else { return };
        let Some(modifiers) = param.modifiers() else {
            return;
        };
        let Some(body) = method.body() else { return };
        let (mod_range, mod_text) = trimmed(modifiers.syntax());
        let ty = param.ty().map(|t| trimmed(t.syntax()).1);
        let method_start = super::first_token(method.syntax())
            .map(|t| t.text_range().start())
            .unwrap_or_else(|| method.syntax().text_range().start());
        let indent = line_indent(self.text, method_start);
        let line_start = TextSize::from(
            self.text[..usize::from(method_start)]
                .rfind('\n')
                .map_or(0, |i| i + 1) as u32,
        );
        let property = match &ty {
            Some(t) => format!("{indent}{mod_text} {t} ${name};\n\n"),
            None => format!("{indent}{mod_text} ${name};\n\n"),
        };
        let Some(open) =
            ast::significant_tokens(body.syntax()).find(|t| t.kind().token() == Some(T::LBrace))
        else {
            return;
        };
        // Remove the modifiers (and the space after them).
        let after = usize::from(mod_range.end());
        let space = self.text[after..].chars().take_while(|c| *c == ' ').count();
        let mut edits = vec![
            (TextRange::empty(line_start), property),
            (
                TextRange::new(
                    mod_range.start(),
                    mod_range.end() + TextSize::from(space as u32),
                ),
                String::new(),
            ),
            (
                TextRange::empty(open.text_range().end()),
                format!("\n{indent}    $this->{name} = ${name};"),
            ),
        ];
        edits.sort_by_key(|(r, _)| r.start());
        out.push(edit(
            format!("Convert promoted '${name}' to a regular property"),
            edits,
        ));
    }

    /// `__construct(T $x) { $this->x = $x; }` with a declared `$x` property → promoted parameter.
    fn promote(&mut self, param: &ast::Param, out: &mut Vec<PhpIntention>) {
        let Some(method) = param.syntax().ancestors().find_map(ast::MethodDecl::cast) else {
            return;
        };
        if !method
            .name()
            .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct"))
        {
            return;
        }
        let Some(name) = param.name() else { return };
        let Some(body) = method.body() else { return };
        let assignment = body.statements().find(|s| {
            let Stmt::ExprStmt(e) = s else { return false };
            let Some(Expr::AssignExpr(a)) = e.expr() else {
                return false;
            };
            let target = a.target().map(|t| trimmed(t.syntax()).1);
            let value = a.value().map(|v| trimmed(v.syntax()).1);
            target.as_deref() == Some(&format!("$this->{name}"))
                && value.as_deref() == Some(&format!("${name}"))
        });
        let Some(assignment) = assignment else { return };
        let Some(class) = method.syntax().ancestors().find_map(ClassLike::cast) else {
            return;
        };
        let property = class.members().find_map(|m| match m {
            Member::PropertyDecl(p)
                if p.items().count() == 1
                    && p.items()
                        .any(|i| i.name().as_deref() == Some(name.as_str())) =>
            {
                Some(p)
            }
            _ => None,
        });
        let Some(property) = property else { return };
        if property.items().any(|i| i.default().is_some()) {
            return;
        }
        let modifiers = property
            .modifiers()
            .map(|m| trimmed(m.syntax()).1)
            .unwrap_or_else(|| "public".into());
        let ty = property
            .ty()
            .map(|t| trimmed(t.syntax()).1)
            .or_else(|| param.ty().map(|t| trimmed(t.syntax()).1));
        let line_range = |node: &PhpSyntaxNode| {
            let start = usize::from(node.text_range().start());
            let line_start = self.text[..start].rfind('\n').unwrap_or(0);
            TextRange::new(TextSize::from(line_start as u32), node.text_range().end())
        };
        let (param_range, param_text) = trimmed(param.syntax());
        let var = format!("${name}");
        let rest = param_text
            .find(&var)
            .map(|i| param_text[i..].to_string())
            .unwrap_or(var);
        let new_param = match ty {
            Some(t) => format!("{modifiers} {t} {rest}"),
            None => format!("{modifiers} {rest}"),
        };
        let mut edits = vec![
            (line_range(property.syntax()), String::new()),
            (param_range, new_param),
            (line_range(assignment.syntax()), String::new()),
        ];
        edits.sort_by_key(|(r, _)| r.start());
        out.push(edit(
            format!("Convert '${name}' to a promoted property"),
            edits,
        ));
    }

    fn function_intentions(&mut self, func: &FunctionLike, out: &mut Vec<PhpIntention>) {
        let Some(body) = func.body() else { return };
        let params_end = func
            .syntax()
            .children()
            .find(|c| kind(c) == Some(N::ParamList))
            .map(|p| p.text_range().end());
        let is_constructor = matches!(func, FunctionLike::MethodDecl(m) if m.name().is_some_and(|n| n.name().starts_with("__")));
        if func.return_type().is_none() && !is_constructor {
            if let Some(at) = params_end {
                let returns_value = own_descendants(body.syntax())
                    .filter_map(ast::ReturnStmt::cast)
                    .any(|r| r.expr().is_some());
                let generator = own_descendants(body.syntax())
                    .any(|n| matches!(kind(&n), Some(N::YieldExpr | N::YieldFromExpr)));
                let inferred = if !generator {
                    self.inferred_function_return(func)
                } else {
                    None
                };
                if !returns_value
                    && !generator
                    && self.options.level() >= (7, 1)
                    && (inferred == Some(PhpType::Void)
                        || inferred == Some(PhpType::Never) && self.options.level() < (8, 1))
                {
                    out.push(edit(
                        "Add ': void' return type",
                        vec![(TextRange::empty(at), ": void".into())],
                    ));
                }
                let doc = doc_comment(func.syntax());
                let from_doc = doc
                    .as_ref()
                    .and_then(|d| doc_tag_type(d.text(), "@return", None))
                    .and_then(|t| native_doc_type(&t, self.options.level(), true));
                if let Some(ty) = &from_doc {
                    out.push(edit(
                        format!("Add declared return type '{ty}' from PHPDoc"),
                        vec![(TextRange::empty(at), format!(": {ty}"))],
                    ));
                    if let Some(removal) = doc
                        .as_ref()
                        .and_then(|d| declarations::remove_doc_tag(self.text, d, "@return", None))
                    {
                        out.push(edit(
                            format!(
                                "Add declared return type '{ty}' from PHPDoc and remove the tag"
                            ),
                            vec![removal, (TextRange::empty(at), format!(": {ty}"))],
                        ));
                    }
                }
                if !generator && from_doc.is_none() {
                    if let Some(ty) = inferred {
                        self.inferred_return_action(func, ty, at, out);
                    }
                }
            }
        } else if let Some(ret) = func.return_type() {
            let (range, written) = trimmed(ret.syntax());
            let lower = written.to_ascii_lowercase();
            let nullable = lower.starts_with('?')
                || lower
                    .split('|')
                    .any(|t| matches!(t.trim(), "null" | "mixed" | "void" | "never"));
            if !nullable {
                let new = if matches!(ret, ast::Type::NamedType(_)) {
                    format!("?{written}")
                } else {
                    format!("{written}|null")
                };
                out.push(edit("Make the return type nullable", vec![(range, new)]));
            }
        }
        let FunctionLike::MethodDecl(method) = func else {
            return;
        };
        let Some(name) = method.name() else { return };
        let modifiers = method.modifiers();
        let start = super::first_token(method.syntax())
            .filter(|t| t.kind().token() != Some(T::DocComment))
            .map(|t| t.text_range().start());
        let decl_start = method
            .syntax()
            .children()
            .find(|c| matches!(kind(c), Some(N::ModifierList)))
            .map(|m| m.text_range().start())
            .or_else(|| {
                ast::significant_tokens(method.syntax())
                    .find(|t| t.kind().token() == Some(T::Function))
                    .map(|t| t.text_range().start())
            })
            .or(start);
        let Some(decl_start) = decl_start else { return };
        let indent = line_indent(self.text, decl_start);
        // #[\Override].
        if let Some(info) = self.enclosing_class(method.syntax()) {
            let has_override = ast::children::<ast::AttributeGroup>(method.syntax())
                .flat_map(|g| g.attributes().collect::<Vec<_>>())
                .any(|a| {
                    a.name().is_some_and(|n| {
                        name_text(n.syntax())
                            .trim_start_matches('\\')
                            .eq_ignore_ascii_case("Override")
                    })
                });
            let overrides = self.implementation_chain(&info)[1..]
                .iter()
                .chain(self.interfaces(&info).iter())
                .any(|c| {
                    c.fqn != info.fqn
                        && c.methods.iter().any(|m| {
                            m.name.eq_ignore_ascii_case(&name.name())
                                && m.visibility != Visibility::Private
                        })
                });
            if overrides
                && !has_override
                && !name.name().starts_with("__")
                && self.options.level() >= (8, 3)
            {
                out.push(edit(
                    "Add #[\\Override]",
                    vec![(
                        TextRange::empty(decl_start),
                        format!("#[\\Override]\n{indent}"),
                    )],
                ));
            }
        }
        // Visibility.
        let current = modifiers.as_ref().and_then(|m| {
            ast::significant_tokens(m.syntax()).find(|t| {
                matches!(
                    t.kind().token(),
                    Some(T::Public | T::Protected | T::Private)
                )
            })
        });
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
                None => (TextRange::empty(decl_start), format!("{target} ")),
            };
            out.push(edit(format!("Make '{}' {target}", name.name()), vec![e]));
        }
        // Static.
        let is_static = modifiers
            .as_ref()
            .is_some_and(|m| m.has(ast::Modifier::Static));
        if is_static {
            self.make_non_static(method, out);
        }
        if !is_static {
            let uses_this = body
                .syntax()
                .descendants()
                .any(|d| kind(&d) == Some(N::Variable) && d.text().to_string().trim() == "$this");
            if !uses_this && !name.name().starts_with("__") {
                let at = current
                    .as_ref()
                    .map(|c| c.text_range().end())
                    .unwrap_or(decl_start);
                let text = if current.is_some() {
                    " static".to_string()
                } else {
                    "static ".to_string()
                };
                out.push(edit(
                    format!("Make '{}' static", name.name()),
                    vec![(TextRange::empty(at), text)],
                ));
            }
        }
    }

    fn class_intentions(&mut self, class: &ClassLike, out: &mut Vec<PhpIntention>) {
        let ClassLike::ClassDecl(decl) = class else {
            return;
        };
        let modifiers = class.modifiers();
        let has = |m: ast::Modifier| modifiers.as_ref().is_some_and(|l| l.has(m));
        let class_kw = ast::token(decl.syntax(), T::Class);
        if let Some(kw) = &class_kw {
            if !has(ast::Modifier::Final) && !has(ast::Modifier::Abstract) {
                out.push(edit(
                    "Make the class final",
                    vec![(TextRange::empty(kw.text_range().start()), "final ".into())],
                ));
            }
            if !has(ast::Modifier::Readonly) && self.options.level() >= (8, 2) {
                let all_typed = class.members().all(|m| match m {
                    Member::PropertyDecl(p) => {
                        p.ty().is_some()
                            && !p.modifiers().is_some_and(|m| m.has(ast::Modifier::Static))
                    }
                    _ => true,
                });
                if all_typed {
                    out.push(edit(
                        "Make the class readonly",
                        vec![(
                            TextRange::empty(kw.text_range().start()),
                            "readonly ".into(),
                        )],
                    ));
                }
            }
        }
        self.implement_methods(class, out);
    }

    fn implement_methods(&mut self, class: &ClassLike, out: &mut Vec<PhpIntention>) {
        let Some(info) = self.enclosing_class(
            class
                .syntax()
                .children()
                .find(|c| kind(c) == Some(N::Identifier))
                .as_ref()
                .unwrap_or(class.syntax()),
        ) else {
            return;
        };
        if info.is_abstract || info.kind != ClassKind::Class {
            return;
        }
        let chain = self.implementation_chain(&info);
        let interfaces = self.interfaces(&info);
        let implemented = |name: &str| {
            chain.iter().any(|c| {
                c.methods
                    .iter()
                    .any(|m| m.name.eq_ignore_ascii_case(name) && !m.is_abstract && !m.magic)
            })
        };
        let mut missing = Vec::new();
        for c in chain.iter().chain(interfaces.iter()) {
            for m in c.methods.iter().filter(|method| {
                !method.magic && (method.is_abstract || c.kind == ClassKind::Interface)
            }) {
                if !implemented(&m.name)
                    && !missing.iter().any(
                        |(name, _, _): &(
                            String,
                            String,
                            rustphp_semantic::php::model::MethodInfo,
                        )| name.eq_ignore_ascii_case(&m.name),
                    )
                {
                    missing.push((m.name.clone(), c.fqn.clone(), m.clone()));
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let target = self.names(class.syntax());
        let mut stubs = Vec::new();
        for (_, owner, method) in &missing {
            let Ok(signature) = rustphp_semantic::php::generate::native_method_signature(
                self.db,
                owner,
                method,
                &target,
                self.options.level(),
            ) else {
                // Offer a complete implementation only when every required
                // signature retains its native meaning in the target class.
                return;
            };
            let visibility = match method.visibility {
                Visibility::Protected => "protected",
                _ => "public",
            };
            stubs.push(format!(
                "{visibility} {}function {}{}({}){}\n{{\n    throw new \\LogicException('Not implemented');\n}}",
                if method.is_static { "static " } else { "" },
                if method.by_ref { "&" } else { "" }, method.name,
                signature.params_text(), signature.return_text(),
            ));
        }
        if stubs.is_empty() {
            return;
        }
        if let Some(e) = member_insertion(class.syntax(), self.text, &stubs.join("\n\n")) {
            out.push(edit("Implement methods", vec![e]));
        }
    }

    fn property_intentions(&mut self, prop: &ast::PropertyDecl, out: &mut Vec<PhpIntention>) {
        let Some(modifiers) = prop.modifiers() else {
            return;
        };
        if prop.ty().is_some()
            && !modifiers.has(ast::Modifier::Readonly)
            && !modifiers.has(ast::Modifier::Static)
            && prop.items().all(|i| i.default().is_none())
        {
            out.push(edit(
                "Make the property readonly",
                vec![(
                    TextRange::empty(modifiers.syntax().text_range().end()),
                    " readonly".into(),
                )],
            ));
        }
        if prop.ty().is_none() {
            let doc = doc_comment(prop.syntax());
            let from_doc = doc
                .as_ref()
                .and_then(|d| doc_tag_type(d.text(), "@var", None))
                .and_then(|t| native_doc_type(&t, self.options.level(), false));
            // Inference also serves a `@var` that has no native spelling
            // (`int[]`, `list<string>`): the tag keeps the detail.
            if from_doc.is_none() {
                self.inferred_property(prop, out);
            }
            if let Some(ty) = from_doc {
                let at = TextRange::empty(modifiers.syntax().text_range().end());
                out.push(edit(
                    format!("Add declared type '{ty}' from PHPDoc"),
                    vec![(at, format!(" {ty}"))],
                ));
                if let Some(removal) = doc
                    .as_ref()
                    .and_then(|d| declarations::remove_doc_tag(self.text, d, "@var", None))
                {
                    out.push(edit(
                        format!("Add declared type '{ty}' from PHPDoc and remove the tag"),
                        vec![removal, (at, format!(" {ty}"))],
                    ));
                }
            }
        }
    }

    // ----- code conversions -----------------------------------------------------------------

    fn conversion_intentions(
        &mut self,
        start: &PhpSyntaxNode,
        token: &PhpSyntaxToken,
        out: &mut Vec<PhpIntention>,
    ) {
        for node in start.ancestors().take(12) {
            match kind(&node) {
                Some(N::ArrayExpr) => {
                    self.array_syntax(&node, out);
                    // `[$a, $b] = …` → `list($a, $b) = …`.
                    let target = node.parent().is_some_and(|p| {
                        kind(&p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(&node)
                    });
                    let tokens: Vec<_> = ast::significant_tokens(&node).collect();
                    if let (true, Some(open), Some(close)) = (target, tokens.first(), tokens.last())
                    {
                        if open.kind().token() == Some(T::LBracket) {
                            out.push(edit(
                                "Convert '[]' to 'list()'",
                                vec![
                                    (open.text_range(), "list(".into()),
                                    (close.text_range(), ")".into()),
                                ],
                            ));
                        }
                    }
                }
                Some(N::ListExpr) => {
                    let tokens: Vec<_> = ast::significant_tokens(&node).collect();
                    if let (Some(first), Some(open), Some(close)) =
                        (tokens.first(), tokens.get(1), tokens.last())
                    {
                        if first.kind().token() == Some(T::List)
                            && open.kind().token() == Some(T::LParen)
                        {
                            out.push(edit(
                                "Convert 'list()' to '[]'",
                                vec![
                                    (
                                        TextRange::new(
                                            first.text_range().start(),
                                            open.text_range().end(),
                                        ),
                                        "[".into(),
                                    ),
                                    (close.text_range(), "]".into()),
                                ],
                            ));
                        }
                    }
                }
                Some(N::SwitchStmt) => self.switch_to_match(&node, out),
                Some(N::MatchExpr) => {
                    if let Some(action) = match_switch::convert(self, &node) {
                        out.push(action);
                    }
                    self.enum_match_arms(&node, out);
                }
                Some(N::Closure) => self.closure_conversions(&node, out),
                Some(N::ArrowFunction) => self.arrow_to_closure(&node, out),
                Some(N::TernaryExpr) => self.ternary_conversions(&node, out),
                Some(N::AssignExpr) => self.coalesce_assign(&node, out),
                Some(N::FuncCall) => self.call_conversions(&node, out),
                Some(N::BinaryExpr) => self.binary_conversions(&node, out),
                Some(N::IfStmt) => self.if_conversions(&node, out),
                Some(N::ArgList) => self.named_arguments(&node, out),
                _ => {}
            }
        }
        self.string_conversions(start, token, out);
        if token.kind().token() == Some(T::ConstantEncapsedString) && token.text().starts_with('"')
        {
            let inner = &token.text()[1..token.text().len() - 1];
            if !inner.contains('\\') && !inner.contains('\'') {
                out.push(edit(
                    "Convert to single-quoted string",
                    vec![(token.text_range(), format!("'{inner}'"))],
                ));
            }
        }
    }

    /// Interpolation → concatenation, string → heredoc / nowdoc.
    fn string_conversions(
        &self,
        start: &PhpSyntaxNode,
        token: &PhpSyntaxToken,
        out: &mut Vec<PhpIntention>,
    ) {
        string_forms::collect(self, start, token, out);
    }

    fn array_syntax(&self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let tokens: Vec<_> = ast::significant_tokens(node).collect();
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
            return;
        };
        match first.kind().token() {
            Some(T::Array) => {
                if let Some(open) = tokens.get(1) {
                    out.push(edit(
                        "Convert to short array syntax",
                        vec![
                            (
                                TextRange::new(first.text_range().start(), open.text_range().end()),
                                "[".into(),
                            ),
                            (last.text_range(), "]".into()),
                        ],
                    ));
                }
            }
            Some(T::LBracket) => {
                // Not a destructuring target.
                let target = node.parent().is_some_and(|p| {
                    kind(&p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(node)
                });
                if !target {
                    out.push(edit(
                        "Convert to 'array()' syntax",
                        vec![
                            (first.text_range(), "array(".into()),
                            (last.text_range(), ")".into()),
                        ],
                    ));
                }
            }
            _ => {}
        }
    }

    fn switch_to_match(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        if let Some(action) = conversions::switch_to_match(self, node) {
            out.push(action);
        }
    }

    fn closure_conversions(&self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(closure) = ast::Closure::cast(node.clone()) else {
            return;
        };
        let func = FunctionLike::Closure(closure.clone());
        let Some(body) = func.body() else { return };
        let stmts: Vec<Stmt> = body.statements().collect();
        let [Stmt::ReturnStmt(ret)] = stmts.as_slice() else {
            return;
        };
        let Some(expr) = ret.expr() else { return };
        let by_ref_use = closure
            .uses()
            .any(|u| u.syntax().text().to_string().contains('&'));
        if by_ref_use || func.by_ref() {
            return;
        }
        // Arrow functions capture every outer variable by value; a closure
        // only sees its parameters and `use` list, so a body naming another
        // variable (undefined in the closure) would change meaning.
        let visible: Vec<String> = func
            .params()
            .filter_map(|p| p.name())
            .chain(closure.uses().flat_map(|u| {
                ast::significant_tokens(u.syntax())
                    .filter(|t| t.kind().token() == Some(T::Variable))
                    .map(|t| t.text().trim_start_matches('$').to_string())
                    .collect::<Vec<_>>()
            }))
            .collect();
        let free_variable = own_descendants(body.syntax())
            .filter_map(ast::Variable::cast)
            .any(|v| {
                let name = v.name();
                !name.is_empty()
                    && name != "this"
                    && !visible.contains(&name)
                    && !v
                        .syntax()
                        .ancestors()
                        .take_while(|a| a != node)
                        .any(|a| matches!(kind(&a), Some(N::Closure | N::ArrowFunction)))
            });
        if free_variable {
            return;
        }
        let params = node
            .children()
            .find(|c| kind(c) == Some(N::ParamList))
            .map(|p| trimmed(&p).1)
            .unwrap_or_else(|| "()".into());
        let ret_type = func
            .return_type()
            .map(|t| format!(": {}", trimmed(t.syntax()).1))
            .unwrap_or_default();
        let prefix = if closure.is_static() { "static " } else { "" };
        let (_, value) = trimmed(expr.syntax());
        out.push(edit(
            "Convert to arrow function",
            vec![(
                node.text_range(),
                format!("{prefix}fn{params}{ret_type} => {value}"),
            )],
        ));
        // `function ($a) { return f($a); }` → `f(...)`.
        if let Expr::FuncCall(call) = &expr {
            let param_names: Vec<String> = func.params().filter_map(|p| p.name()).collect();
            let arg_names: Vec<Option<String>> = call
                .args()
                .map(|a| {
                    a.args()
                        .map(|x| match x.value() {
                            Some(Expr::Variable(v)) if !x.is_spread() && x.name().is_none() => {
                                Some(v.name())
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let all: Option<Vec<String>> = arg_names.into_iter().collect();
            if all.as_ref() == Some(&param_names) {
                if let Some(name) = call.name() {
                    out.push(edit(
                        "Convert to first-class callable",
                        vec![(
                            node.text_range(),
                            format!("{}(...)", name_text(name.syntax())),
                        )],
                    ));
                }
            }
        }
    }

    fn arrow_to_closure(&self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(arrow) = ast::ArrowFunction::cast(node.clone()) else {
            return;
        };
        let Some(body) = arrow.body() else { return };
        let func = FunctionLike::ArrowFunction(arrow.clone());
        let params: Vec<String> = func.params().filter_map(|p| p.name()).collect();
        let mut captured: Vec<String> = Vec::new();
        for v in body.syntax().descendants().filter_map(ast::Variable::cast) {
            let name = v.name();
            // Not inside a nested arrow function's own parameters.
            if name != "this"
                && !params.contains(&name)
                && !captured.contains(&name)
                && !name.is_empty()
            {
                captured.push(name);
            }
        }
        let param_text = node
            .children()
            .find(|c| kind(c) == Some(N::ParamList))
            .map(|p| trimmed(&p).1)
            .unwrap_or_else(|| "()".into());
        let ret_type = func
            .return_type()
            .map(|t| format!(": {}", trimmed(t.syntax()).1))
            .unwrap_or_default();
        let uses = if captured.is_empty() {
            String::new()
        } else {
            format!(
                " use ({})",
                captured
                    .iter()
                    .map(|c| format!("${c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let prefix = if arrow.is_static() { "static " } else { "" };
        let (_, value) = trimmed(body.syntax());
        out.push(edit(
            "Convert to closure",
            vec![(
                node.text_range(),
                format!("{prefix}function {param_text}{uses}{ret_type} {{ return {value}; }}"),
            )],
        ));
    }

    fn ternary_conversions(&self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(ternary) = ast::TernaryExpr::cast(node.clone()) else {
            return;
        };
        let parts = ternary.parts();
        if parts.len() != 3 {
            return;
        }
        // isset($a) ? $a : $b → $a ?? $b
        let condition = trimmed(parts[0].syntax()).1;
        if let Some(inner) = condition
            .strip_prefix("isset")
            .map(str::trim_start)
            .and_then(|t| t.strip_prefix('('))
            .and_then(|t| t.strip_suffix(')'))
        {
            let checked = inner.trim();
            if !checked.contains(',') && trimmed(parts[1].syntax()).1 == checked {
                out.push(edit(
                    "Replace with '??'",
                    vec![(
                        node.text_range(),
                        format!("{checked} ?? {}", trimmed(parts[2].syntax()).1),
                    )],
                ));
            }
        }
        // Ternary → if (statement contexts).
        let Some(parent) = node.parent() else { return };
        let indent = line_indent(self.text, node.text_range().start());
        let cond = trimmed(parts[0].syntax()).1;
        let a = trimmed(parts[1].syntax()).1;
        let b = trimmed(parts[2].syntax()).1;
        match kind(&parent) {
            Some(N::ReturnStmt) => {
                let stmt_indent = line_indent(self.text, parent.text_range().start());
                out.push(edit(
                    "Replace the ternary with 'if'",
                    vec![(parent.text_range(), format!("if ({cond}) {{\n{stmt_indent}    return {a};\n{stmt_indent}}}\n{stmt_indent}return {b};"))],
                ));
            }
            Some(N::AssignExpr) => {
                let Some(stmt) = parent.parent().filter(|p| kind(p) == Some(N::ExprStmt)) else {
                    return;
                };
                let Some(assign) = ast::AssignExpr::cast(parent.clone()) else {
                    return;
                };
                if assign.op().is_none_or(|o| o.text() != "=") {
                    return;
                }
                let target = assign
                    .target()
                    .map(|t| trimmed(t.syntax()).1)
                    .unwrap_or_default();
                let _ = indent;
                let si = line_indent(self.text, stmt.text_range().start());
                out.push(edit(
                    "Replace the ternary with 'if'",
                    vec![(stmt.text_range(), format!("if ({cond}) {{\n{si}    {target} = {a};\n{si}}} else {{\n{si}    {target} = {b};\n{si}}}"))],
                ));
            }
            _ => {}
        }
    }

    fn coalesce_assign(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        if let Some(action) = conversions::coalesce_assign(self, node) {
            out.push(action);
        }
    }

    fn call_conversions(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        let lower = name_text(name.syntax())
            .trim_start_matches('\\')
            .to_ascii_lowercase();
        let args: Vec<ast::Arg> = call.args().map(|a| a.args().collect()).unwrap_or_default();
        let value = |i: usize| {
            args.get(i)
                .and_then(|a| a.value())
                .map(|v| trimmed(v.syntax()).1)
        };
        // First-class callable `f(...)` → a closure.
        if call.args().is_some_and(|a| {
            a.syntax()
                .children()
                .any(|c| kind(&c) == Some(N::VariadicPlaceholder))
        }) {
            let callee = name_text(name.syntax());
            out.push(edit(
                "Convert first-class callable to a closure",
                vec![(
                    node.text_range(),
                    format!("fn(...$args) => {callee}(...$args)"),
                )],
            ));
            return;
        }
        match lower.as_str() {
            "sprintf" if !args.is_empty() => {
                // `sprintf('a %s b', $x)` with only %s/%d → interpolation.
                if let Some(Expr::Literal(lit)) = args[0].value() {
                    let raw = trimmed(lit.syntax()).1;
                    if raw.len() >= 2 && raw.starts_with('\'') {
                        let format = &raw[1..raw.len() - 1];
                        let mut result = String::new();
                        let mut rest = format;
                        let mut i = 1;
                        let mut ok = true;
                        while let Some(at) = rest.find('%') {
                            result.push_str(&rest[..at].replace('"', "\\\"").replace('$', "\\$"));
                            let spec = rest[at + 1..].chars().next();
                            match spec {
                                Some(spec @ ('s' | 'd')) => match value(i) {
                                    Some(v) => {
                                        // PHP's {…} string interpolation does not accept
                                        // arbitrary expressions or function calls. `%d` also
                                        // truncates non-integers, unlike interpolation.
                                        let simple_variable =
                                            v.strip_prefix('$').is_some_and(|name| {
                                                !name.is_empty()
                                                    && name.chars().all(|c| {
                                                        c.is_ascii_alphanumeric() || c == '_'
                                                    })
                                                    && !name.as_bytes()[0].is_ascii_digit()
                                            });
                                        if !simple_variable
                                            || (spec == 'd'
                                                && args
                                                    .get(i)
                                                    .and_then(|a| a.value())
                                                    .and_then(|expr| self.type_of(expr.syntax()))
                                                    != Some(PhpType::Int))
                                        {
                                            ok = false;
                                        }
                                        result.push_str(&format!("{{{v}}}"));
                                        i += 1;
                                    }
                                    None => ok = false,
                                },
                                Some('%') => result.push('%'),
                                _ => ok = false,
                            }
                            rest = &rest[at + 2.min(rest.len() - at)..];
                        }
                        result.push_str(&rest.replace('"', "\\\"").replace('$', "\\$"));
                        if ok && i == args.len() && !format.contains('\\') {
                            out.push(edit(
                                "Convert 'sprintf()' to interpolation",
                                vec![(node.text_range(), format!("\"{result}\""))],
                            ));
                        }
                    }
                }
            }
            "get_class" if args.len() == 1 && self.options.level() >= (8, 0) => {
                if let Some(v) = value(0) {
                    out.push(edit(
                        format!("Replace with '{v}::class'"),
                        vec![(node.text_range(), format!("{v}::class"))],
                    ));
                }
            }
            "define" if args.len() == 2 => {
                let top = node
                    .parent()
                    .filter(|p| kind(p) == Some(N::ExprStmt))
                    .filter(|s| {
                        s.parent().is_some_and(|p| {
                            kind(&p) == Some(N::SourceFile)
                                || (kind(&p) == Some(N::Block)
                                    && p.parent()
                                        .is_some_and(|pp| kind(&pp) == Some(N::NamespaceDecl)))
                        })
                    });
                let (Some(stmt), Some(name), Some(v)) = (top, value(0), value(1)) else {
                    return;
                };
                let literal = name.len() > 2 && (name.starts_with('\'') || name.starts_with('"'));
                let constant_value = args[1].value().is_some_and(|e| {
                    matches!(
                        e,
                        Expr::Literal(_)
                            | Expr::ConstFetch(_)
                            | Expr::ClassConstFetch(_)
                            | Expr::ArrayExpr(_)
                    )
                });
                if literal && constant_value {
                    let bare = &name[1..name.len() - 1];
                    if bare.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        out.push(edit(
                            "Replace 'define()' with 'const'",
                            vec![(stmt.text_range(), format!("const {bare} = {v};"))],
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    fn binary_conversions(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(binary) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        let (Some(op), Some(lhs), Some(rhs)) = (binary.op(), binary.lhs(), binary.rhs()) else {
            return;
        };
        let l = trimmed(lhs.syntax()).1;
        let r = trimmed(rhs.syntax()).1;
        // strpos(...) !== false → str_contains(...)
        if matches!(op.text(), "!==" | "===")
            && r.eq_ignore_ascii_case("false")
            && self.options.level() >= (8, 0)
        {
            if let Expr::FuncCall(call) = &lhs {
                let is_strpos = call.name().is_some_and(|n| {
                    name_text(n.syntax())
                        .trim_start_matches('\\')
                        .eq_ignore_ascii_case("strpos")
                });
                let positional = call
                    .args()
                    .is_none_or(|a| a.args().all(|x| x.name().is_none() && !x.is_spread()));
                let args: Vec<String> = call
                    .args()
                    .map(|a| {
                        a.args()
                            .filter_map(|x| x.value())
                            .map(|v| trimmed(v.syntax()).1)
                            .collect()
                    })
                    .unwrap_or_default();
                if is_strpos && positional && args.len() == 2 {
                    let negate = if op.text() == "===" { "!" } else { "" };
                    out.push(edit(
                        "Replace with 'str_contains()'",
                        vec![(
                            node.text_range(),
                            format!("{negate}str_contains({}, {})", args[0], args[1]),
                        )],
                    ));
                }
            }
        }
        // Flip operands.
        let mirrored = match op.text() {
            "==" | "===" | "!=" | "!==" | "<>" | "&&" | "||" | "+" | "*" | "&" | "|" | "^"
            | "and" | "or" | "xor" => Some(op.text().to_string()),
            "<" => Some(">".into()),
            ">" => Some("<".into()),
            "<=" => Some(">=".into()),
            ">=" => Some("<=".into()),
            _ => None,
        };
        let array_like = |ty: Option<PhpType>| {
            ty.is_some_and(|ty| {
                ty.members().iter().any(|member| {
                    matches!(
                        member,
                        PhpType::Array { .. } | PhpType::Shape(_) | PhpType::Collection(_)
                    )
                })
            })
        };
        let array_sum = op.text() == "+"
            && (matches!(lhs, Expr::ArrayExpr(_))
                || matches!(rhs, Expr::ArrayExpr(_))
                || array_like(self.type_of(lhs.syntax()))
                || array_like(self.type_of(rhs.syntax())));
        if let Some(m) = mirrored {
            if node.text_range().contains_range(op.text_range())
                && pure_operand(lhs.syntax())
                && pure_operand(rhs.syntax())
                && !array_sum
            {
                out.push(edit(
                    format!("Flip '{}'", op.text()),
                    vec![(node.text_range(), format!("{r} {m} {l}"))],
                ));
            }
        }
        // Concatenation → interpolation / sprintf.
        if op.kind().token() == Some(T::Dot)
            && node
                .parent()
                .is_none_or(|p| kind(&p) != Some(N::BinaryExpr))
        {
            let mut parts: Vec<Expr> = Vec::new();
            flatten_concat(&Expr::BinaryExpr(binary.clone()), &mut parts);
            let mut interpolated = String::new();
            let mut format = String::new();
            let mut format_args: Vec<String> = Vec::new();
            let mut ok = true;
            for p in &parts {
                match p {
                    Expr::Literal(lit)
                        if lit.token().is_some_and(|t| {
                            t.kind().token() == Some(T::ConstantEncapsedString)
                        }) =>
                    {
                        let t = lit
                            .token()
                            .map(|t| t.text().to_string())
                            .unwrap_or_default();
                        let inner = &t[1..t.len() - 1];
                        if t.starts_with('\'') {
                            if inner.contains('\\') {
                                ok = false;
                            }
                            interpolated.push_str(&inner.replace('"', "\\\"").replace('$', "\\$"));
                        } else {
                            interpolated.push_str(inner);
                        }
                        format.push_str(&inner.replace('%', "%%"));
                    }
                    Expr::Variable(_) | Expr::PropertyFetch(_)
                        if simple_interpolation_target(p.syntax()) =>
                    {
                        let text = trimmed(p.syntax()).1;
                        interpolated.push_str(&format!("{{{text}}}"));
                        format.push_str("%s");
                        format_args.push(text);
                    }
                    other => {
                        format.push_str("%s");
                        format_args.push(trimmed(other.syntax()).1);
                        ok = false;
                    }
                }
            }
            if ok && parts.len() > 1 {
                out.push(edit(
                    "Convert concatenation to interpolation",
                    vec![(node.text_range(), format!("\"{interpolated}\""))],
                ));
            }
            if parts.len() > 1 && !format_args.is_empty() && !format.contains('\'') {
                out.push(edit(
                    "Convert concatenation to 'sprintf()'",
                    vec![(
                        node.text_range(),
                        format!("sprintf('{format}', {})", format_args.join(", ")),
                    )],
                ));
            }
        }
    }

    fn if_conversions(&self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        let Some(stmt) = ast::IfStmt::cast(node.clone()) else {
            return;
        };
        if stmt.is_alternative() || stmt.else_ifs().next().is_some() {
            return;
        }
        let Some(cond) = stmt.condition() else { return };
        let cond_text = trimmed(cond.syntax()).1;
        let Some(then) = node.children().find_map(ast::Block::cast) else {
            return;
        };
        let indent = line_indent(self.text, node.text_range().start());
        let inner_indent = format!("{indent}    ");
        match stmt.else_clause() {
            Some(else_clause) => {
                let Some(else_block) = else_clause.syntax().children().find_map(ast::Block::cast)
                else {
                    return;
                };
                let negated = negate(&cond_text, Some(&cond));
                out.push(edit(
                    "Invert 'if' condition",
                    vec![(
                        node.text_range(),
                        format!(
                            "if ({negated}) {}\n{indent}else {}",
                            trimmed(else_block.syntax()).1,
                            trimmed(then.syntax()).1
                        )
                        .replace(&format!("}}\n{indent}else"), "} else"),
                    )],
                ));
                // if/else assigning one variable → ternary.
                let single = |b: &ast::Block| -> Option<(String, String)> {
                    let s: Vec<Stmt> = b.statements().collect();
                    let [Stmt::ExprStmt(e)] = s.as_slice() else {
                        return None;
                    };
                    let Some(Expr::AssignExpr(a)) = e.expr() else {
                        return None;
                    };
                    if a.op()?.text() != "=" {
                        return None;
                    }
                    Some((
                        trimmed(a.target()?.syntax()).1,
                        trimmed(a.value()?.syntax()).1,
                    ))
                };
                if let (Some((t1, v1)), Some((t2, v2))) = (single(&then), single(&else_block)) {
                    if t1 == t2 {
                        out.push(edit(
                            "Replace 'if' with a ternary",
                            vec![(
                                node.text_range(),
                                format!("{t1} = {cond_text} ? {v1} : {v2};"),
                            )],
                        ));
                    }
                }
            }
            None => {
                // Introduce `else`: the then-block leaves (return/throw/…),
                // the statements after the `if` move into an `else` block.
                let exits = then.statements().last().is_some_and(|s| match &s {
                    Stmt::ReturnStmt(_) | Stmt::BreakStmt(_) | Stmt::ContinueStmt(_) => true,
                    Stmt::ExprStmt(e) => matches!(e.expr(), Some(Expr::ThrowExpr(_))),
                    _ => false,
                });
                if exits {
                    let following: Vec<PhpSyntaxNode> = node
                        .siblings(rustphp_syntax::rowan::Direction::Next)
                        .skip(1)
                        .filter(|n| Stmt::can_cast(n.kind()))
                        .collect();
                    if let (Some(first), Some(last)) = (following.first(), following.last()) {
                        let start = usize::from(first.text_range().start());
                        let first_line = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
                        let moved = &self.text[first_line..usize::from(last.text_range().end())];
                        let body: Vec<String> = moved
                            .lines()
                            .map(|l| {
                                if l.trim().is_empty() {
                                    String::new()
                                } else {
                                    format!("    {l}")
                                }
                            })
                            .collect();
                        out.push(edit(
                            "Introduce 'else'",
                            vec![(
                                TextRange::new(node.text_range().end(), last.text_range().end()),
                                format!(" else {{\n{}\n{indent}}}", body.join("\n")),
                            )],
                        ));
                    }
                }
                // Split `&&`.
                if let Expr::BinaryExpr(b) = &cond {
                    if b.op().map(|o| o.kind().token()) == Some(Some(T::BooleanAnd)) {
                        if let (Some(l), Some(r)) = (b.lhs(), b.rhs()) {
                            let body = block_inner(
                                then.syntax(),
                                &inner_indent,
                                &format!("{inner_indent}    "),
                            );
                            out.push(edit(
                                "Split '&&' into nested 'if's",
                                vec![(
                                    node.text_range(),
                                    format!(
                                        "if ({}) {{\n{inner_indent}if ({}) {{\n{body}\n{inner_indent}}}\n{indent}}}",
                                        trimmed(l.syntax()).1,
                                        trimmed(r.syntax()).1
                                    ),
                                )],
                            ));
                        }
                    }
                }
                // Merge a sole nested if.
                let s: Vec<Stmt> = then.statements().collect();
                if let [Stmt::IfStmt(inner)] = s.as_slice() {
                    if inner.else_clause().is_none()
                        && inner.else_ifs().next().is_none()
                        && !inner.is_alternative()
                    {
                        if let (Some(c2), Some(b2)) = (
                            inner.condition(),
                            inner.syntax().children().find_map(ast::Block::cast),
                        ) {
                            let body = block_inner(
                                b2.syntax(),
                                &format!("{inner_indent}    "),
                                &inner_indent,
                            );
                            let wrap = |t: String| {
                                if t.contains("||") || t.contains(" or ") {
                                    format!("({t})")
                                } else {
                                    t
                                }
                            };
                            out.push(edit(
                                "Merge nested 'if's",
                                vec![(
                                    node.text_range(),
                                    format!(
                                        "if ({} && {}) {{\n{body}\n{indent}}}",
                                        wrap(cond_text.clone()),
                                        wrap(trimmed(c2.syntax()).1)
                                    ),
                                )],
                            ));
                        }
                    }
                }
            }
        }
    }

    fn named_arguments(&mut self, node: &PhpSyntaxNode, out: &mut Vec<PhpIntention>) {
        if self.options.level() < (8, 0) {
            return;
        }
        let Some(args) = ast::ArgList::cast(node.clone()) else {
            return;
        };
        let list: Vec<ast::Arg> = args.args().collect();
        let Some(call) = node.parent() else { return };
        if !conversions::closed_dispatch(self, &call) {
            return;
        }
        if list.iter().any(|a| a.name().is_some()) {
            if let Some(sig) = self.callee(&call).and_then(|c| self.signature(&c.location)) {
                if let Some(action) = conversions::named_to_positional(self, &args, &sig) {
                    out.push(action);
                }
            }
            return;
        }
        if list.is_empty() || list.iter().any(|a| a.is_spread() || a.name().is_some()) {
            return;
        }
        let Some(call) = node.parent() else { return };
        let Some(callee) = self.callee(&call) else {
            return;
        };
        let Some(sig) = self.signature(&callee.location) else {
            return;
        };
        if sig.params.len() < list.len() || sig.params.iter().take(list.len()).any(|p| p.variadic) {
            return;
        }
        let edits: Vec<(TextRange, String)> = list
            .iter()
            .zip(sig.params.iter())
            .filter_map(|(a, p)| {
                a.value().map(|v| {
                    (
                        TextRange::empty(trimmed(v.syntax()).0.start()),
                        format!("{}: ", p.name),
                    )
                })
            })
            .collect();
        out.push(edit("Use named arguments", edits));
    }
}

/// `$a` or a property chain (`$a->b->c`) that string interpolation accepts
/// unchanged: no calls, array access, nullsafe or dynamic member names.
fn simple_interpolation_target(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::Variable) => {
            let text = node.text().to_string();
            text.strip_prefix('$').is_some_and(|name| {
                !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !name.as_bytes()[0].is_ascii_digit()
            })
        }
        Some(N::PropertyFetch) => {
            let Some(fetch) = ast::PropertyFetch::cast(node.clone()) else {
                return false;
            };
            fetch.name().is_some()
                && fetch
                    .object()
                    .is_some_and(|o| simple_interpolation_target(o.syntax()))
        }
        _ => false,
    }
}

/// An operand whose evaluation has no side effects: variables, literals,
/// constants, property / array reads of such operands, and operators over
/// them. Calls, assignments, `++`/`--`, `new`, `yield`, `clone`, `include`
/// and `print` are effects.
fn pure_operand(node: &PhpSyntaxNode) -> bool {
    node.descendants().all(|n| {
        !matches!(
            kind(&n),
            Some(
                N::FuncCall
                    | N::MethodCall
                    | N::NullsafeMethodCall
                    | N::StaticCall
                    | N::NewExpr
                    | N::AssignExpr
                    | N::PrefixExpr
                    | N::PostfixExpr
                    | N::YieldExpr
                    | N::YieldFromExpr
                    | N::CloneExpr
                    | N::IncludeExpr
                    | N::PrintExpr
                    | N::Closure
                    | N::ArrowFunction
                    | N::MatchExpr
                    | N::ThrowExpr
                    | N::ExitExpr
                    | N::VariableVariable
            )
        ) || (matches!(kind(&n), Some(N::PrefixExpr))
            && ast::PrefixExpr::cast(n.clone())
                .and_then(|p| p.op())
                .is_some_and(|t| {
                    matches!(
                        t.kind().token(),
                        Some(T::Bang | T::Minus | T::Plus | T::Tilde)
                    )
                }))
    })
}

fn flatten_concat(expr: &Expr, out: &mut Vec<Expr>) {
    match expr {
        Expr::BinaryExpr(b) if b.op().map(|o| o.kind().token()) == Some(Some(T::Dot)) => {
            if let Some(l) = b.lhs() {
                flatten_concat(&l, out);
            }
            if let Some(r) = b.rhs() {
                flatten_concat(&r, out);
            }
        }
        Expr::ParenExpr(p) => {
            if let Some(inner) = p.syntax().children().find_map(Expr::cast) {
                if matches!(inner, Expr::BinaryExpr(_)) {
                    out.push(Expr::ParenExpr(p.clone()));
                    return;
                }
                out.push(inner);
            }
        }
        other => out.push(other.clone()),
    }
}
