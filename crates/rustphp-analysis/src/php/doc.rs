//! PHPDoc checks (roadmap "PHPDoc (P4)"): missing PHPDoc on public
//! members (opt-in), `@param` names that match no parameter (with a rename
//! fix when the mismatch is unambiguous), class names in PHPDoc types that
//! resolve to nothing, tags without their required type, and checked
//! exceptions thrown or declared by bounded local callees without a matching
//! `@throws` ("Unhandled exception", with an "Add @throws" fix; `Error`, `LogicException` and
//! `RuntimeException` subclasses are unchecked).

use std::cell::RefCell;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::phpdoc;
use rustphp_semantic::php::types::TypeNames;
use rustphp_syntax::php::ast::{self, Expr, FunctionLike, PhpAstNode};
use rustphp_syntax::php::query::doc_comment;
use rustphp_syntax::php::{PhpSyntaxNode, PhpSyntaxToken};

use super::registry::*;
use super::smells::line_indent;
use super::{kind, name_text, own_descendants, Cx, N};

/// Exception classes that need no `@throws`.
pub(super) const UNCHECKED: &[&str] = &["Error", "LogicException", "RuntimeException"];

#[cfg(test)]
#[path = "doc_tests.rs"]
mod tests;

/// Records the class names a PHPDoc type mentions.
struct Recorder<'a> {
    names: &'a NameContext,
    templates: &'a [String],
    seen: RefCell<Vec<(String, String)>>,
}

impl TypeNames for Recorder<'_> {
    fn resolve_class(&self, name: &str) -> String {
        let fqn = self.names.resolve_class_name(name);
        self.seen.borrow_mut().push((name.to_string(), fqn.clone()));
        fqn
    }
    fn is_template(&self, name: &str) -> bool {
        self.templates.iter().any(|t| t == name)
    }
}

/// PHPDoc pseudo types that are not classes.
fn pseudo_type(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.contains('-')
        || name.starts_with('$')
        || name.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && !name.contains('\\')
        || matches!(
            lower.as_str(),
            "scalar"
                | "numeric"
                | "resource"
                | "number"
                | "list"
                | "empty"
                | "this"
                | "static"
                | "self"
        )
}

/// An explicitly constructed exception, allowing parentheses but no dynamic
/// expressions, conditionals or calls whose exception type is not certain.
fn thrown_new(throw: &PhpSyntaxNode) -> Option<ast::NewExpr> {
    let mut expr = throw.children().find_map(Expr::cast)?;
    for _ in 0..8 {
        match expr {
            Expr::NewExpr(new) => return Some(new),
            Expr::ParenExpr(paren) => expr = paren.syntax().children().find_map(Expr::cast)?,
            _ => return None,
        }
    }
    None
}

/// At most one local call layer and 4,096 syntax nodes per function. Nested
/// functions and closures own their own exceptions, not the enclosing method's.
fn direct_calls(body: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    let mut calls = Vec::new();
    let mut stack: Vec<_> = body.children().collect();
    stack.reverse();
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 4_096 || calls.len() >= 64 {
            break;
        }
        if matches!(
            kind(&node),
            Some(
                N::FunctionDecl
                    | N::MethodDecl
                    | N::Closure
                    | N::ArrowFunction
                    | N::ClassDecl
                    | N::InterfaceDecl
                    | N::TraitDecl
                    | N::EnumDecl
                    | N::AnonymousClass
            )
        ) {
            continue;
        }
        if matches!(kind(&node), Some(N::FuncCall | N::MethodCall)) {
            calls.push(node.clone());
        }
        let mut children: Vec<_> = node.children().collect();
        children.reverse();
        stack.extend(children);
    }
    calls
}

fn external_source_path(path: &std::path::Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str().to_string_lossy();
        component == std::path::Component::ParentDir
            || name.eq_ignore_ascii_case("vendor")
            || name.eq_ignore_ascii_case("stubs")
    })
}

/// A declaration with known dispatch, either local or a uniquely indexed
/// project function or non-overridable method with documented throws.
struct LocalCallee {
    name_range: TextRange,
    throws: Vec<String>,
    same_file: bool,
}

impl Cx<'_> {
    fn indexed_project_path(&self, path: &std::path::Path) -> bool {
        let project_owned = self.options.composer.as_ref().is_some_and(|facts| {
            self.path.starts_with(&facts.root) && path.starts_with(&facts.root)
        }) || self
            .options
            .root_prefixes
            .iter()
            .any(|(_, root)| self.path.starts_with(root) && path.starts_with(root));
        project_owned
            && self.path.is_absolute()
            && path.is_absolute()
            && path.extension().and_then(|extension| extension.to_str()) == Some("php")
            && !external_source_path(self.path)
            && !external_source_path(path)
    }

    /// Dynamic receivers, inherited methods and overridable methods cannot
    /// identify which declaration will run, so they do not enter the call tree.
    fn local_callee(&mut self, node: &PhpSyntaxNode) -> Option<LocalCallee> {
        if let Some(call) = ast::FuncCall::cast(node.clone()) {
            let name = call.name()?;
            let candidates = self
                .names(node)
                .resolve_function_or_constant(&name_text(name.syntax()), super::NameRole::Function);
            let function = self.db.first_function(&candidates)?;
            if function.location.path.as_path() == self.path {
                return Some(LocalCallee {
                    name_range: function.location.range,
                    throws: function.throws.clone(),
                    same_file: true,
                });
            }
            // Only an indexed, uniquely resolved declaration below a known
            // project root is stable. Library/stub paths, duplicate declarations
            // and namespace/global ambiguity are skipped.
            let path = function.location.path.as_path();
            if !self.indexed_project_path(path)
                || candidates
                    .iter()
                    .take(8)
                    .filter_map(|candidate| self.db.function(candidate))
                    .count()
                    != 1
            {
                return None;
            }
            let indexed = self.db.source().function_files(&function.fqn);
            if indexed.len() != 1 || indexed[0].as_path() != path {
                return None;
            }
            let model = self.db.file_model(path)?;
            if model
                .functions
                .iter()
                .filter(|entry| entry.fqn.eq_ignore_ascii_case(&function.fqn))
                .count()
                != 1
                || !model.functions.iter().any(|entry| {
                    entry.fqn.eq_ignore_ascii_case(&function.fqn)
                        && entry.location.range == function.location.range
                })
            {
                return None;
            }
            return Some(LocalCallee {
                name_range: function.location.range,
                throws: function.throws.clone(),
                same_file: false,
            });
        }
        if let Some(call) = ast::MethodCall::cast(node.clone()) {
            let (Some(object), Some(name)) = (call.object(), call.name()) else {
                return None;
            };
            if object.syntax().text() != "$this" {
                // A precise, non-null named receiver is required: no unions,
                // interfaces, late-static receivers or inferred mixed types.
                let super::PhpType::Named { fqn, .. } = self.type_of(object.syntax())? else {
                    return None;
                };
                let indexed = self.db.source().class_files(&fqn);
                if indexed.len() != 1
                    || indexed[0].as_path() == self.path
                    || !self.indexed_project_path(&indexed[0])
                {
                    return None;
                }
                let model = self.db.file_model(&indexed[0])?;
                let mut classes = model
                    .classes
                    .iter()
                    .filter(|class| class.fqn.eq_ignore_ascii_case(&fqn));
                let class = classes.next()?;
                if classes.next().is_some() {
                    return None;
                }
                let method_name = name.name();
                let method = class.method(&method_name)?;
                if method.magic
                    || method.is_abstract
                    || method.is_static
                    || method.visibility != super::Visibility::Public
                    || (!class.is_final && !method.is_final)
                    || method.location.path.as_path() != indexed[0].as_path()
                    || class
                        .methods
                        .iter()
                        .filter(|candidate| candidate.name.eq_ignore_ascii_case(&method_name))
                        .count()
                        != 1
                {
                    return None;
                }
                return Some(LocalCallee {
                    name_range: method.location.range,
                    throws: method.throws.clone(),
                    same_file: false,
                });
            }
            let class = self.enclosing_class(node)?;
            let method = class.method(&name.name())?;
            if method.magic
                || method.is_abstract
                || method.location.path.as_path() != self.path
                || (method.visibility != super::Visibility::Private
                    && !method.is_final
                    && !class.is_final)
            {
                return None;
            }
            return Some(LocalCallee {
                name_range: method.location.range,
                throws: method.throws.clone(),
                same_file: true,
            });
        }
        None
    }

    /// Follow at most four call edges, with only one final indexed cross-file
    /// function or non-overridable method edge. A shared 256-declaration budget and path-local visited
    /// set stop cycles; nested catches stop each propagated exception.
    fn propagated_throws(
        &mut self,
        call: &PhpSyntaxNode,
        remaining: usize,
        visited: &mut Vec<TextRange>,
        budget: &mut usize,
    ) -> Vec<String> {
        if remaining == 0 || *budget == 0 {
            return Vec::new();
        }
        *budget -= 1;
        let Some(mut callee) = self.local_callee(call) else {
            return Vec::new();
        };
        if !callee.same_file {
            return callee.throws;
        }
        if visited.contains(&callee.name_range) {
            return Vec::new();
        }
        if remaining == 1 {
            return callee.throws;
        }
        let Some(declaration) = self.root.descendants().take(16_384).find(|node| {
            matches!(kind(node), Some(N::FunctionDecl | N::MethodDecl))
                && node.children().any(|child| {
                    kind(&child) == Some(N::Identifier) && child.text_range() == callee.name_range
                })
        }) else {
            return callee.throws;
        };
        let Some(body) =
            FunctionLike::cast(declaration.clone()).and_then(|function| function.body())
        else {
            return callee.throws;
        };
        visited.push(callee.name_range);
        let names = self.names(&declaration);
        for nested in direct_calls(body.syntax()) {
            for exception in self.propagated_throws(&nested, remaining - 1, visited, budget) {
                if !self.caught(&nested, &exception, &names)
                    && !callee
                        .throws
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(&exception))
                {
                    callee.throws.push(exception);
                }
            }
            if *budget == 0 {
                break;
            }
        }
        visited.pop();
        callee.throws
    }

    pub(super) fn doc_checks(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(N::FunctionDecl | N::MethodDecl) => {
                self.doc_params(node);
                self.missing_doc(node);
                self.unhandled_exceptions(node);
            }
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => {
                self.missing_doc(node)
            }
            _ => {}
        }
        if matches!(
            kind(node),
            Some(
                N::FunctionDecl
                    | N::MethodDecl
                    | N::ClassDecl
                    | N::InterfaceDecl
                    | N::TraitDecl
                    | N::EnumDecl
                    | N::PropertyDecl
                    | N::ClassConstDecl
                    | N::ExprStmt
                    | N::ReturnStmt
                    | N::ForeachStmt
            )
        ) {
            if let Some(doc) = doc_comment(node) {
                self.doc_types(node, &doc);
                self.doc_tags(&doc);
            }
        }
    }

    fn missing_doc(&mut self, node: &PhpSyntaxNode) {
        if doc_comment(node).is_some() {
            return;
        }
        let name = node.children().find(|c| kind(c) == Some(N::Identifier));
        let Some(name) = name else { return };
        if kind(node) == Some(N::MethodDecl) {
            let public = ast::MethodDecl::cast(node.clone())
                .and_then(|m| m.modifiers())
                .is_none_or(|m| !m.has(ast::Modifier::Private) && !m.has(ast::Modifier::Protected));
            let magic = name.text().to_string().starts_with("__");
            if !public || magic {
                return;
            }
        }
        let indent = line_indent(self.text, node.text_range().start());
        let start =
            super::first_token(node).map_or(node.text_range().start(), |t| t.text_range().start());
        let start = node
            .children()
            .find(|c| kind(c) == Some(N::AttributeGroup))
            .map_or(start, |a| a.text_range().start());
        let mut stub = String::from("/**\n");
        if let Some(func) = FunctionLike::cast(node.clone()) {
            for p in func.params() {
                let ty = p
                    .ty()
                    .map(|t| t.syntax().text().to_string().trim().to_string());
                stub.push_str(&format!(
                    "{indent} * @param {}${}\n",
                    ty.map(|t| format!("{t} ")).unwrap_or_default(),
                    p.name().unwrap_or_default()
                ));
            }
            if let Some(ret) = func.return_type() {
                stub.push_str(&format!(
                    "{indent} * @return {}\n",
                    ret.syntax().text().to_string().trim()
                ));
            }
        }
        stub.push_str(&format!("{indent} */\n{indent}"));
        self.fix(
            MISSING_DOC,
            name.text_range(),
            format!("Missing PHPDoc for '{}'", name.text()),
            "Generate PHPDoc",
            vec![(TextRange::empty(start), stub)],
        );
    }

    fn doc_params(&mut self, node: &PhpSyntaxNode) {
        let Some(doc) = doc_comment(node) else { return };
        let Some(func) = FunctionLike::cast(node.clone()) else {
            return;
        };
        let params: Vec<String> = func.params().filter_map(|p| p.name()).collect();
        let text = doc.text().to_string();
        let mut documented: Vec<(String, TextRange)> = Vec::new();
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let trimmed = line
                .trim_start()
                .trim_start_matches(['/', '*'])
                .trim_start();
            let tag = trimmed.split_whitespace().next().unwrap_or("");
            if matches!(tag, "@param" | "@psalm-param" | "@phpstan-param") {
                if let Some(at) = param_variable(line) {
                    let name: String = line[at + 1..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        let start = doc.text_range().start() + TextSize::from((offset + at) as u32);
                        documented.push((
                            name.clone(),
                            TextRange::at(start, TextSize::from(name.len() as u32 + 1)),
                        ));
                    }
                }
            }
            offset += line.len();
        }
        if documented.is_empty() {
            return;
        }
        // Parameters documented ahead of their declaration (`/* , int $x */`
        // in the parameter list) and variadic helpers reading func_get_args().
        let header = node
            .children()
            .find(|c| kind(c) == Some(N::ParamList))
            .map(|p| p.text().to_string())
            .unwrap_or_default();
        let dynamic = node.text().to_string().contains("func_get_arg")
            || func.params().any(|p| p.is_variadic());
        if dynamic {
            return;
        }
        documented
            .retain(|(name, _)| !header.contains(&format!("${name}")) || params.contains(name));
        let unknown: Vec<&(String, TextRange)> = documented
            .iter()
            .filter(|(n, _)| !params.contains(n))
            .collect();
        let undocumented: Vec<&String> = params
            .iter()
            .filter(|p| !documented.iter().any(|(n, _)| n == *p))
            .collect();
        for (name, range) in &unknown {
            let message = format!("PHPDoc @param '${name}' does not match any parameter");
            if unknown.len() == 1 && undocumented.len() == 1 {
                let to = undocumented[0];
                self.fix(
                    DOC_SIGNATURE_MISMATCH,
                    *range,
                    message,
                    &format!("Rename to '${to}'"),
                    vec![(*range, format!("${to}"))],
                );
            } else {
                self.problem(DOC_SIGNATURE_MISMATCH, *range, message);
            }
        }
    }

    /// Template names in scope at `node` (its own doc and the enclosing class's).
    fn templates_at(&self, node: &PhpSyntaxNode, doc: &PhpSyntaxToken) -> Vec<String> {
        let mut out = phpdoc::template_names(doc.text());
        for a in node.ancestors() {
            if matches!(
                kind(&a),
                Some(
                    N::ClassDecl
                        | N::InterfaceDecl
                        | N::TraitDecl
                        | N::FunctionDecl
                        | N::MethodDecl
                )
            ) {
                if let Some(d) = doc_comment(&a) {
                    out.extend(phpdoc::template_names(d.text()));
                }
            }
        }
        out
    }

    fn doc_types(&mut self, node: &PhpSyntaxNode, doc: &PhpSyntaxToken) {
        let text = doc.text().to_string();
        if !text.contains('@') {
            return;
        }
        let names = self.names(node);
        let templates = self.templates_at(node, doc);
        let recorder = Recorder {
            names: &names,
            templates: &templates,
            seen: RefCell::new(Vec::new()),
        };
        let _ = phpdoc::parse(&text, &recorder);
        let seen = recorder.seen.into_inner();
        let mut reported: Vec<String> = Vec::new();
        for (written, fqn) in seen {
            if pseudo_type(&written) || reported.contains(&written) {
                continue;
            }
            if self.db.class(&fqn).is_some() {
                continue;
            }
            // Template parameters of `@method` signatures and odd tags: be
            // safe and only report names written as a type in a type tag.
            let Some(at) = find_word(&text, &written) else {
                continue;
            };
            reported.push(written.clone());
            let start = doc.text_range().start() + TextSize::from(at as u32);
            self.problem(
                DOC_UNRESOLVED_TYPE,
                TextRange::at(start, TextSize::from(written.len() as u32)),
                format!("Undefined class '{written}' in PHPDoc"),
            );
        }
    }

    fn doc_tags(&mut self, doc: &PhpSyntaxToken) {
        let text = doc.text().to_string();
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let content = line
                .trim_start()
                .trim_start_matches('/')
                .trim_start_matches('*')
                .trim();
            let content = content.trim_end_matches("*/").trim();
            let mut parts = content.split_whitespace();
            let tag = parts.next().unwrap_or("");
            let body: Vec<&str> = parts.collect();
            let invalid = match tag {
                "@param" => body.is_empty(),
                "@return" | "@var" | "@throws" => body.is_empty(),
                _ => false,
            };
            if invalid {
                if let Some(at) = line.find(tag) {
                    let start = doc.text_range().start() + TextSize::from((offset + at) as u32);
                    self.problem(
                        DOC_INVALID_TAG,
                        TextRange::at(start, TextSize::from(tag.len() as u32)),
                        format!("'{tag}' needs a type"),
                    );
                }
            }
            offset += line.len();
        }
    }

    /// `throw new X` (checked) without `@throws X` or a surrounding catch.
    fn unhandled_exceptions(&mut self, node: &PhpSyntaxNode) {
        let Some(func) = FunctionLike::cast(node.clone()) else {
            return;
        };
        let Some(body) = func.body() else { return };
        let doc = doc_comment(node);
        let names = self.names(node);
        let declared: Vec<String> = doc
            .as_ref()
            .map(|d| {
                let recorder = Recorder {
                    names: &names,
                    templates: &[],
                    seen: RefCell::new(Vec::new()),
                };
                phpdoc::parse(d.text(), &recorder)
                    .throws
                    .iter()
                    .flat_map(|t| {
                        t.class_names()
                            .into_iter()
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if doc
            .as_ref()
            .is_some_and(|d| d.text().contains("@inheritdoc") || d.text().contains("@inheritDoc"))
        {
            return;
        }
        let mut missing: Vec<(String, TextRange)> = Vec::new();
        for throw in own_descendants(body.syntax()).filter(|n| kind(n) == Some(N::ThrowExpr)) {
            let Some(new) = thrown_new(&throw) else {
                continue;
            };
            let Some(class) = new.class().filter(|c| kind(c) == Some(N::Name)) else {
                continue;
            };
            let fqn = names.resolve_class_name(&name_text(&class));
            let Some(info) = self.db.class(&fqn) else {
                continue;
            };
            let unchecked = UNCHECKED
                .iter()
                .any(|u| info.fqn.eq_ignore_ascii_case(u) || self.db.is_subclass(&info.fqn, u));
            if unchecked {
                continue;
            }
            let covered =
                |c: &String| c.eq_ignore_ascii_case(&info.fqn) || self.db.is_subclass(&info.fqn, c);
            if declared.iter().any(covered) || self.caught(&throw, &info.fqn, &names) {
                continue;
            }
            if !missing.iter().any(|(m, _)| m == &info.fqn) {
                missing.push((info.fqn.clone(), class.text_range()));
            }
        }
        let mut budget = 256;
        let mut visited: Vec<TextRange> = node
            .children()
            .find(|child| kind(child) == Some(N::Identifier))
            .map(|name| name.text_range())
            .into_iter()
            .collect();
        for call in direct_calls(body.syntax()) {
            for fqn in self
                .propagated_throws(&call, 4, &mut visited, &mut budget)
                .into_iter()
                .take(16)
            {
                let Some(info) = self.db.class(&fqn) else {
                    continue;
                };
                if !self.db.is_subclass(&info.fqn, "Exception")
                    || UNCHECKED.iter().any(|unchecked| {
                        info.fqn.eq_ignore_ascii_case(unchecked)
                            || self.db.is_subclass(&info.fqn, unchecked)
                    })
                {
                    continue;
                }
                let covered = |declared: &String| {
                    declared.eq_ignore_ascii_case(&info.fqn)
                        || self.db.is_subclass(&info.fqn, declared)
                };
                if declared.iter().any(covered) || self.caught(&call, &info.fqn, &names) {
                    continue;
                }
                if !missing.iter().any(|(name, _)| name == &info.fqn) {
                    missing.push((info.fqn.clone(), call.text_range()));
                }
            }
        }
        for (fqn, range) in missing {
            let short = fqn.rsplit('\\').next().unwrap_or(&fqn).to_string();
            let written = if names.resolve_class_name(&short).eq_ignore_ascii_case(&fqn) {
                short.clone()
            } else {
                format!("\\{fqn}")
            };
            let indent = line_indent(self.text, node.text_range().start());
            let edits = match &doc {
                Some(d) => {
                    let end = d.text_range().end() - TextSize::from(2);
                    let text = d.text();
                    if text.contains('\n') {
                        vec![(
                            TextRange::empty(end),
                            format!("* @throws {written}\n{indent} "),
                        )]
                    } else {
                        let inner = text.trim_start_matches("/**").trim_end_matches("*/").trim();
                        vec![(
                            d.text_range(),
                            format!("/**\n{indent} * {inner}\n{indent} * @throws {written}\n{indent} */"),
                        )]
                    }
                }
                None => {
                    let start = super::first_token(node)
                        .map_or(node.text_range().start(), |t| t.text_range().start());
                    vec![(
                        TextRange::empty(start),
                        format!("/**\n{indent} * @throws {written}\n{indent} */\n{indent}"),
                    )]
                }
            };
            self.fix(
                UNHANDLED_EXCEPTION,
                range,
                format!("Unhandled '{short}': add '@throws {short}' or catch it"),
                &format!("Add '@throws {short}' to the PHPDoc"),
                edits,
            );
        }
    }

    /// Whether a `try` around `node` (inside its function) catches `fqn`.
    fn caught(&self, node: &PhpSyntaxNode, fqn: &str, names: &NameContext) -> bool {
        let mut child = node.clone();
        for a in node.ancestors().skip(1) {
            if matches!(
                kind(&a),
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
            ) {
                return false;
            }
            if let Some(try_stmt) = ast::TryStmt::cast(a.clone()) {
                let in_body = try_stmt
                    .body()
                    .is_some_and(|b| b.syntax().text_range().contains_range(child.text_range()));
                if in_body {
                    for clause in try_stmt.catches() {
                        for ty in clause.types() {
                            let caught = names.resolve_class_name(&name_text(ty.syntax()));
                            if caught.eq_ignore_ascii_case(fqn)
                                || caught.eq_ignore_ascii_case("Throwable")
                                || caught.eq_ignore_ascii_case("Exception")
                                || self.db.is_subclass(fqn, &caught)
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            child = a;
        }
        false
    }
}

/// The offset of the `$name` of a `@param` line: after the type, whose
/// brackets (`callable($this): mixed`, `array{a: int}`) may contain `$`.
fn param_variable(line: &str) -> Option<usize> {
    let tag = line.find("param")? + "param".len();
    let bytes = line.as_bytes();
    let mut i = tag;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut depth = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'<' | b'{' | b'[' => depth += 1,
            b')' | b'>' | b'}' | b']' => depth -= 1,
            b'$' if depth <= 0 => return Some(i),
            b' ' | b'\t' if depth <= 0 => {
                // The type ended: the variable follows (after `...`/`&`).
                let rest = &line[i..];
                let trimmed = rest.trim_start();
                let skip = rest.len() - trimmed.len();
                let var = trimmed.trim_start_matches(['.', '&']);
                return var
                    .starts_with('$')
                    .then(|| i + skip + (trimmed.len() - var.len()));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The first whole-word occurrence of `word` in `text`.
fn find_word(text: &str, word: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let at = from + i;
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        let boundary = |c: Option<char>| {
            c.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '\\' || c == '$'))
        };
        if boundary(before) && boundary(after) {
            return Some(at);
        }
        from = at + word.len();
    }
    None
}
