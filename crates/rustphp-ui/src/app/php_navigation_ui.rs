//! Native PHP navigation (roadmap "PHP Go to Declaration / Implementation",
//! P4 native part): Go to Declaration for names, members, variables (their
//! first definition in the function), class names in strings
//! (`'App\Foo'`), callable strings (`'Foo::bar'`) and callable arrays
//! (`[$obj, 'method']`); Go to Type Declaration from the inferred type; Go
//! to Super Method up the class hierarchy. Go to Implementation and the
//! gutter icons live in `php_hierarchy_ui`.

use super::*;
use rustphp_semantic::php::{resolve_at, type_at, MemberKind, PhpDb, PhpType};
use rustphp_syntax::php::{PhpNodeKind as N, PhpTokenKind as T};

fn type_declaration_locations(
    db: &PhpDb,
    ty: &PhpType,
) -> Vec<rustphp_semantic::php::model::Location> {
    let ty = ty.without_null();
    let names = ty.class_names();
    db.hierarchy(&ty)
        .into_iter()
        .filter(|(class, _)| {
            class.anonymous_id().is_some()
                || names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&class.fqn))
        })
        .map(|(class, _)| class.location.clone())
        .collect()
}
fn super_class_at(
    db: &PhpDb,
    path: &Path,
    node: &rustphp_syntax::php::PhpSyntaxNode,
) -> Option<Arc<rustphp_semantic::php::model::ClassInfo>> {
    // The declaration header is a navigation target; constructor arguments
    // retain the enclosing lexical class, just as native inference does.
    if let Some(header) = node.ancestors().find(|candidate| {
        candidate.kind().node() == Some(N::AnonymousClass)
            && !candidate.children().any(|child| {
                matches!(child.kind().node(), Some(N::ArgList | N::MemberList))
                    && child.text_range().contains_range(node.text_range())
            })
    }) {
        if let PhpType::AnonymousClass(identity) =
            db.anonymous_type_at(path, header.text_range())?
        {
            return db.anonymous_class(&identity);
        }
    }
    rustphp_semantic::php::query::enclosing_class(db, path, node)
}

/// The declaration a string literal names: a class, `Class::method`, or a
/// method of a callable array's object.
pub(super) fn string_target(
    db: &PhpDb,
    path: &Path,
    root: &rustphp_syntax::php::PhpSyntaxNode,
    token: &rustphp_syntax::php::PhpSyntaxToken,
) -> Option<rustphp_semantic::php::model::Location> {
    let text = token.text();
    let content = text
        .get(1..text.len().saturating_sub(1))?
        .replace("\\\\", "\\");
    let content = content.trim().trim_start_matches('\\');
    if content.is_empty() || content.contains(char::is_whitespace) {
        return None;
    }
    // `[$object, 'method']` / `[Foo::class, 'method']`.
    let item = token
        .parent()
        .and_then(|p| p.parent())
        .filter(|n| n.kind().node() == Some(N::ArrayItem));
    if let Some(item) = item {
        let array = item.parent()?;
        let items: Vec<_> = array
            .children()
            .filter(|c| c.kind().node() == Some(N::ArrayItem))
            .collect();
        if items.len() == 2 && items[1] == item {
            let first = items[0].first_child()?;
            let ty = match first.kind().node() {
                Some(N::ClassConstFetch) => {
                    let name = first.first_child()?;
                    let names = rustphp_semantic::php::names::NameContext::at(
                        root,
                        name.text_range().start(),
                    );
                    let written = rustphp_semantic::php::names::compact_text(&name);
                    Some(PhpType::named(names.resolve_class_name(&written)))
                }
                _ => type_at(db, path, first.text_range().start()),
            }?;
            return db
                .member(&ty.without_null(), MemberKind::Method, content)
                .map(|m| m.location);
        }
    }
    let names = rustphp_semantic::php::names::NameContext::at(root, token.text_range().start());
    let looks_like_class = |s: &str| {
        s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\\')
    };
    if let Some((class, method)) = content.split_once("::") {
        if !looks_like_class(class) {
            return None;
        }
        let fqn = if class.contains('\\') {
            class.to_string()
        } else {
            names.resolve_class_name(class)
        };
        return db
            .member(&PhpType::named(fqn), MemberKind::Method, method)
            .map(|m| m.location);
    }
    if looks_like_class(content) && content.contains('\\') {
        return db.class(content).map(|c| c.location.clone());
    }
    None
}

/// A declaration in the installed Pest package, never a synthetic method on
/// an unrelated object that happens to have a `toBe`-style name.
fn pest_method_target(
    db: &PhpDb,
    vendor: &Path,
    name: &str,
) -> Option<(rustphp_semantic::php::model::Location, bool)> {
    let chainable = |ty: &PhpType| {
        matches!(ty, PhpType::SelfType | PhpType::Static)
            || ty
                .class_names()
                .iter()
                .any(|class| matches!(*class, "Pest\\Expectation" | "Pest\\Mixins\\Expectation"))
    };
    if let Some(member) = db.member(
        &PhpType::named("Pest\\Expectation"),
        MemberKind::Method,
        name,
    ) {
        if member.location.path.starts_with(vendor)
            && member.location.path.is_file()
            && matches!(
                member.class.fqn.as_str(),
                "Pest\\Expectation" | "Pest\\Mixins\\Expectation"
            )
        {
            return Some((member.location, chainable(&member.ty)));
        }
    }
    for (file, class_name) in [
        ("src/Expectation.php", "Pest\\Expectation"),
        ("src/Mixins/Expectation.php", "Pest\\Mixins\\Expectation"),
    ] {
        let path = vendor.join(file);
        let Some(source) = std::fs::read_to_string(&path).ok() else {
            continue;
        };
        let parse = rustphp_syntax::php::parse(&source);
        let model = rustphp_semantic::php::model::build(&path, &parse.syntax_node());
        let Some(method) = model
            .classes
            .iter()
            .find(|class| class.fqn == class_name)
            .and_then(|class| class.method(name))
            .filter(|method| method.visibility == rustphp_semantic::php::model::Visibility::Public)
        else {
            continue;
        };
        return Some((method.location.clone(), chainable(&method.return_type)));
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PestChain {
    Base,
    Opposite,
    Each,
}

fn pest_special_method(
    db: &PhpDb,
    vendor: &Path,
    name: &str,
    mode: PestChain,
) -> Option<(rustphp_semantic::php::model::Location, Option<PestChain>)> {
    let (class_name, file) = match mode {
        PestChain::Opposite => (
            "Pest\\Expectations\\OppositeExpectation",
            "src/Expectations/OppositeExpectation.php",
        ),
        PestChain::Each => (
            "Pest\\Expectations\\EachExpectation",
            "src/Expectations/EachExpectation.php",
        ),
        PestChain::Base => return None,
    };
    let path = vendor.join(file);
    let source = std::fs::read_to_string(&path).ok()?;
    let parse = rustphp_syntax::php::parse(&source);
    let model = rustphp_semantic::php::model::build(&path, &parse.syntax_node());
    let method = model
        .classes
        .iter()
        .find(|class| class.fqn == class_name)
        .and_then(|class| class.method(name))
        .filter(|method| method.visibility == rustphp_semantic::php::model::Visibility::Public);
    if let Some(method) = method {
        let next = if matches!(method.return_type, PhpType::SelfType | PhpType::Static) {
            Some(mode)
        } else if method
            .return_type
            .class_names()
            .contains(&"Pest\\Expectation")
        {
            Some(PestChain::Base)
        } else {
            None
        };
        return Some((method.location.clone(), next));
    }
    // The specialized classes delegate unknown methods through __call. Only
    // a method actually declared on Pest's base expectation is navigable.
    let (location, _) = pest_method_target(db, vendor, name)?;
    Some((
        location,
        Some(if mode == PestChain::Each {
            PestChain::Each
        } else {
            PestChain::Base
        }),
    ))
}

fn pest_chain_method(
    db: &PhpDb,
    vendor: &Path,
    name: &str,
    mode: PestChain,
) -> Option<(rustphp_semantic::php::model::Location, Option<PestChain>)> {
    match mode {
        PestChain::Base => pest_method_target(db, vendor, name)
            .map(|(location, chainable)| (location, chainable.then_some(PestChain::Base))),
        PestChain::Opposite | PestChain::Each => pest_special_method(db, vendor, name, mode),
    }
}

fn pest_expectation_chain(
    db: &PhpDb,
    root: &rustphp_syntax::php::PhpSyntaxNode,
    receiver: &rustphp_syntax::php::PhpSyntaxNode,
    vendor: &Path,
) -> Option<PestChain> {
    match receiver.kind().node() {
        Some(N::FuncCall) => {
            let callee = receiver.first_child()?;
            if callee.kind().node() != Some(N::Name) {
                return None;
            }
            let written = rustphp_semantic::php::names::compact_text(&callee);
            if written.trim_start_matches('\\') != "expect" {
                return None;
            }
            let path = vendor.join("src/Functions.php");
            let source = std::fs::read_to_string(&path).ok()?;
            let parse = rustphp_syntax::php::parse(&source);
            let model = rustphp_semantic::php::model::build(&path, &parse.syntax_node());
            let declared = model.functions.iter().any(|function| {
                function.fqn == "expect"
                    && function
                        .return_type
                        .class_names()
                        .contains(&"Pest\\Expectation")
            });
            if !declared {
                return None;
            }
            let names =
                rustphp_semantic::php::names::NameContext::at(root, receiver.text_range().start());
            let candidates = names.resolve_function_or_constant(
                &written,
                rustphp_semantic::php::names::NameRole::Function,
            );
            db.first_function(&candidates)
                .is_none_or(|function| function.location.path == path)
                .then_some(PestChain::Base)
        }
        Some(N::PropertyFetch) => {
            let mut children = receiver.children();
            let previous = children.next()?;
            let property = children.next()?;
            match (
                pest_expectation_chain(db, root, &previous, vendor)?,
                property.text().to_string().as_str(),
            ) {
                (PestChain::Base, "not") => Some(PestChain::Opposite),
                (PestChain::Base, "each") | (PestChain::Each, "not") => Some(PestChain::Each),
                _ => None,
            }
        }
        Some(N::MethodCall) => {
            let mut children = receiver.children();
            let previous = children.next()?;
            let method = children.next()?;
            let mode = pest_expectation_chain(db, root, &previous, vendor)?;
            pest_chain_method(db, vendor, method.text().to_string().trim(), mode)?.1
        }
        _ => None,
    }
}

/// Where a Pest expectation method resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PestExpectationNav {
    /// One declaration (a Pest method or a uniquely registered extension).
    Unique(rustphp_semantic::php::model::Location),
    /// Several registrations: the same literal name registered more than
    /// once, or expectations registered under computed names (a plugin
    /// looping over `expect()->extend($name, …)`). Literal matches first.
    Ambiguous(Vec<rustphp_semantic::php::model::Location>),
}

/// One `expect()->extend(<name>, <closure>)` registration.
struct PestExtension {
    /// The literal name, `None` for a computed one.
    name: Option<String>,
    location: rustphp_semantic::php::model::Location,
}

/// Files that can register Pest extensions at bootstrap: the project's
/// `tests/Pest.php` and Composer's autoloaded files (plugins register
/// expectations in `autoload.files`).
fn pest_registration_files(project: &Path) -> Vec<PathBuf> {
    const LIMIT: usize = 256;
    let mut files = vec![project.join("tests/Pest.php")];
    let vendor = project.join("vendor");
    if let Ok(autoload) = std::fs::read_to_string(vendor.join("composer/autoload_files.php")) {
        for line in autoload.lines() {
            let line = line.trim();
            let Some((base, rest)) = line
                .split_once("$vendorDir . '")
                .map(|(_, rest)| (vendor.clone(), rest))
                .or_else(|| {
                    line.split_once("$baseDir . '")
                        .map(|(_, rest)| (project.to_path_buf(), rest))
                })
            else {
                continue;
            };
            let Some((relative, _)) = rest.split_once('\'') else {
                continue;
            };
            let path = base.join(relative.trim_start_matches('/'));
            if !files.contains(&path) {
                files.push(path);
            }
            if files.len() >= LIMIT {
                break;
            }
        }
    }
    files
}

/// Every `expect()->extend(…)` registration in `path` (none when the file
/// does not mention `extend(`).
fn pest_extensions_in(path: &Path) -> Vec<PestExtension> {
    let Some(source) = std::fs::read_to_string(path).ok() else {
        return Vec::new();
    };
    if !source.contains("extend(") {
        return Vec::new();
    }
    let parse = rustphp_syntax::php::parse(&source);
    parse
        .syntax_node()
        .descendants()
        .filter_map(|call| {
            if call.kind().node() != Some(N::MethodCall) {
                return None;
            }
            let mut children = call.children();
            let receiver = children.next()?;
            let method = children.next()?;
            let args = children.next()?;
            if receiver.kind().node() != Some(N::FuncCall)
                || receiver
                    .first_child()?
                    .text()
                    .to_string()
                    .trim_start_matches('\\')
                    != "expect"
                || method.text() != "extend"
                || args.kind().node() != Some(N::ArgList)
            {
                return None;
            }
            let mut args = args
                .children()
                .filter(|arg| arg.kind().node() == Some(N::Arg));
            let first = args.next()?;
            let body = args.next()?.first_child()?;
            let literal = first.first_child()?;
            if literal.kind().node() == Some(N::Literal) {
                if !matches!(body.kind().node(), Some(N::Closure | N::ArrowFunction)) {
                    return None;
                }
                let token = literal
                    .descendants_with_tokens()
                    .filter_map(|element| element.into_token())
                    .find(|token| token.kind().token() == Some(T::ConstantEncapsedString))?;
                let quoted = token.text();
                let quote = quoted.chars().next()?;
                if !matches!(quote, '\'' | '"') || !quoted.ends_with(quote) {
                    return None;
                }
                let name = quoted.get(1..quoted.len().saturating_sub(1))?;
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return None;
                }
                return Some(PestExtension {
                    name: Some(name.to_string()),
                    location: rustphp_semantic::php::model::Location {
                        path: path.to_path_buf(),
                        range: rustphp_core::TextRange::at(
                            token.text_range().start() + TextSize::new(1),
                            TextSize::new(name.len() as u32),
                        ),
                    },
                });
            }
            // A computed name (`$name`, `"toBe$suffix"`, `$names[$i]`): the
            // registration site is the candidate.
            Some(PestExtension {
                name: None,
                location: rustphp_semantic::php::model::Location {
                    path: path.to_path_buf(),
                    range: first.text_range(),
                },
            })
        })
        .collect()
}

/// A project-defined or plugin Pest extension: unique when exactly one
/// literal registration of `name` exists and no plugin registers computed
/// names; otherwise every literal and computed registration is a candidate.
fn pest_extension_target(project: &Path, name: &str) -> Option<PestExpectationNav> {
    let mut literal = Vec::new();
    let mut dynamic = Vec::new();
    for file in pest_registration_files(project) {
        for extension in pest_extensions_in(&file) {
            match extension.name.as_deref() {
                Some(registered) if registered == name => literal.push(extension.location),
                Some(_) => {}
                None => dynamic.push(extension.location),
            }
        }
    }
    match (literal.len(), dynamic.len()) {
        (0, 0) => None,
        (1, 0) => literal.pop().map(PestExpectationNav::Unique),
        _ => {
            literal.extend(dynamic);
            Some(PestExpectationNav::Ambiguous(literal))
        }
    }
}

fn pest_expectation_target(
    db: &PhpDb,
    root: &rustphp_syntax::php::PhpSyntaxNode,
    token: &rustphp_syntax::php::PhpSyntaxToken,
    project: &Path,
) -> Option<PestExpectationNav> {
    let identifier = token.parent()?;
    if identifier.kind().node() != Some(N::Identifier) {
        return None;
    }
    let call = identifier.parent()?;
    if call.kind().node() != Some(N::MethodCall) {
        return None;
    }
    let vendor = project.join("vendor/pestphp/pest");
    let receiver = call.first_child()?;
    let mode = pest_expectation_chain(db, root, &receiver, &vendor)?;
    pest_chain_method(db, &vendor, token.text(), mode)
        .map(|(location, _)| PestExpectationNav::Unique(location))
        .or_else(|| pest_extension_target(project, token.text()))
}

/// The first definition of `$name` in the function around `node` (a
/// parameter, `use` import or the first assignment).
pub(super) fn variable_definition(
    node: &rustphp_syntax::php::PhpSyntaxNode,
    name: &str,
) -> Option<rustphp_core::TextRange> {
    let scope = node.ancestors().find(|a| {
        matches!(
            a.kind().node(),
            Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction | N::SourceFile)
        )
    })?;
    let target = format!("${name}");
    scope
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind().token() == Some(T::Variable) && t.text() == target)
        .find(|t| {
            t.parent().and_then(|p| p.parent()).is_some_and(|gp| {
                matches!(
                    gp.kind().node(),
                    Some(
                        N::Param
                            | N::ClosureUse
                            | N::AssignExpr
                            | N::ForeachStmt
                            | N::CatchClause
                            | N::StaticVar
                            | N::GlobalStmt
                    )
                )
            }) || t.parent().is_some_and(|p| {
                matches!(
                    p.kind().node(),
                    Some(N::Param | N::ClosureUse | N::CatchClause | N::StaticVar)
                )
            })
        })
        .map(|t| t.text_range())
}

impl IdeApp {
    pub(super) fn php_native_nav_tab(&self) -> Option<usize> {
        self.active.filter(|i| {
            self.tabs[*i].state.language == Language::Php
                && self.settings.php_language_server.native_code_insight()
        })
    }

    pub(super) fn php_nav_db(&mut self, i: usize) -> (Arc<PhpDb>, PathBuf) {
        let path = self.tabs[i].state.path.clone().unwrap_or_else(|| {
            PathBuf::from(format!("untitled-{}.php", self.tabs[i].view.id.value()))
        });
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        (db, path)
    }

    /// Native Go to Declaration in PHP editors; `false` when not handled.
    pub(super) fn php_native_declaration(&mut self, offset: TextSize) -> bool {
        if self.blade_php_declaration(offset, false) {
            return true;
        }
        let Some(i) = self.php_native_nav_tab() else {
            return false;
        };
        let (db, path) = self.php_nav_db(i);
        let Some(parse) = db.parse(&path) else {
            return false;
        };
        let root = parse.syntax_node();
        let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, offset) else {
            return false;
        };
        match pest_expectation_target(&db, &root, &token, &self.project_root()) {
            Some(PestExpectationNav::Unique(location)) => {
                self.navigate_to(&location.path, location.range);
                return true;
            }
            Some(PestExpectationNav::Ambiguous(locations)) => {
                let count = locations.len();
                let locations = locations
                    .into_iter()
                    .map(|l| features::Location {
                        path: l.path,
                        range: l.range,
                        is_stub: false,
                    })
                    .collect();
                self.navigate_locations(locations, "Cannot find declaration to go to");
                self.set_status(format!(
                    "Ambiguous Pest expectation '{}': {count} registration{} (literal and computed names)",
                    token.text(),
                    if count == 1 { "" } else { "s" }
                ));
                return true;
            }
            None => {}
        }
        if token.kind().token() == Some(T::ConstantEncapsedString) {
            if let Some(location) = string_target(&db, &path, &root, &token) {
                self.navigate_to(&location.path, location.range);
                return true;
            }
            return false;
        }
        match resolve_at(&db, &path, offset) {
            Some(rustphp_semantic::php::Resolved::Variable { name, .. }) => {
                let Some(node) = token.parent() else {
                    return false;
                };
                match variable_definition(&node, &name) {
                    Some(range) if !range.contains_inclusive(offset) => {
                        self.navigate_to(&path, range);
                        true
                    }
                    // On the definition itself: Go to Declaration or Usages.
                    Some(_) => {
                        self.show_usages_at(offset);
                        true
                    }
                    None => false,
                }
            }
            Some(resolved) => match resolved.location() {
                Some(location)
                    if location.path == path && location.range.contains_inclusive(offset) =>
                {
                    self.show_usages_at(offset);
                    true
                }
                Some(location) => {
                    self.navigate_to(&location.path, location.range);
                    true
                }
                None => {
                    self.set_status("Cannot find declaration to go to");
                    true
                }
            },
            None => false,
        }
    }

    /// Native Go to Type Declaration in PHP editors.
    pub(super) fn php_native_type_declaration(&mut self) -> bool {
        if let Some(i) = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Blade)
        {
            let caret = self.tabs[i].state.primary().head();
            return self.blade_php_declaration(caret, true);
        }
        let Some(i) = self.php_native_nav_tab() else {
            return false;
        };
        let offset = self.tabs[i].state.primary().head();
        let (db, path) = self.php_nav_db(i);
        let Some(ty) = type_at(&db, &path, offset) else {
            self.set_status("Cannot find type declaration");
            return true;
        };
        let locations = type_declaration_locations(&db, &ty);
        match locations.first() {
            Some(location) => self.navigate_to(&location.path, location.range),
            None => self.set_status("Cannot find type declaration"),
        }
        true
    }

    /// Native Go to Super Method (Ctrl+U) in PHP editors: the method this
    /// one overrides or implements, else the parent class.
    pub(super) fn php_native_super_method(&mut self) -> bool {
        let Some(i) = self.php_native_nav_tab() else {
            return false;
        };
        let offset = self.tabs[i].state.primary().head();
        let (db, path) = self.php_nav_db(i);
        let Some(parse) = db.parse(&path) else {
            return false;
        };
        let root = parse.syntax_node();
        let Some(token) = rustphp_syntax::php::query::significant_token_at(&root, offset) else {
            return false;
        };
        let Some(anchor) = token.parent() else {
            return false;
        };
        let Some(class) = super_class_at(&db, &path, &anchor) else {
            self.set_status("No super method found");
            return true;
        };
        let method = token
            .parent_ancestors()
            .find(|node| node.kind().node() == Some(N::MethodDecl))
            .filter(|method| {
                rustphp_semantic::php::query::enclosing_class(&db, &path, method)
                    .is_some_and(|owner| owner.fqn == class.fqn)
            });
        let target = match method.and_then(|m| {
            m.children()
                .find(|c| c.kind().node() == Some(N::Identifier))
                .map(|n| n.text().to_string().trim().to_string())
        }) {
            Some(name) => db
                .hierarchy(&class.self_type())
                .into_iter()
                .filter(|(c, _)| c.fqn != class.fqn)
                .find_map(|(c, _)| {
                    c.methods
                        .iter()
                        .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
                        .map(|m| m.location.clone())
                }),
            None => class
                .parent
                .as_ref()
                .and_then(|p| db.class(p))
                .map(|c| c.location.clone()),
        };
        match target {
            Some(location) => self.navigate_to(&location.path, location.range),
            None => self.set_status("No super method found"),
        }
        true
    }
}

/// The usage group of an occurrence (the reference IDE's Find Usages grouping).
fn usage_group(
    root: &rustphp_syntax::php::PhpSyntaxNode,
    text: &str,
    occurrence: &rustphp_refactor::php::occurrences::Occurrence,
) -> (rustphp_search::usages::results::Kind, &'static str, bool) {
    use rustphp_refactor::php::occurrences::OccurrenceKind as O;
    use rustphp_search::usages::results::Kind;
    match occurrence.kind {
        O::Declaration => return (Kind::Definition, "Declaration", false),
        O::Import => return (Kind::Read, "Import", false),
        O::Doc => return (Kind::Comment, "PHPDoc", false),
        O::Text => return (Kind::Comment, "Comment", false),
        O::String => return (Kind::String, "String literal", false),
        O::NamedArgument => return (Kind::Read, "Named argument", false),
        O::Reference => {}
    }
    // Writes: an assignment target (`$x = …`, `$this->x = …`, `$x++`).
    let after = text[usize::from(occurrence.range.end()).min(text.len())..].trim_start();
    let write = (after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>"))
        || after.starts_with("++")
        || after.starts_with("--")
        || ["+=", "-=", ".=", "*=", "/=", "??=", "%=", "|=", "&="]
            .iter()
            .any(|op| after.starts_with(op));
    let node = rustphp_syntax::php::query::covering_node(root, occurrence.range);
    let group = node
        .ancestors()
        .take(4)
        .find_map(|a| match a.kind().node() {
            Some(N::NewExpr) => Some("new"),
            Some(N::InstanceofExpr) => Some("instanceof"),
            Some(N::CatchClause) => Some("catch"),
            Some(N::StaticCall | N::ClassConstFetch | N::StaticPropertyFetch) => {
                Some("Static access")
            }
            Some(N::NamedType) => Some("Type hint"),
            Some(N::ExtendsClause | N::ImplementsClause | N::TraitUse) => {
                Some("Extends / implements")
            }
            Some(N::MethodCall | N::NullsafeMethodCall | N::FuncCall) => Some("Call"),
            _ => None,
        })
        .unwrap_or(if write { "Write access" } else { "Read access" });
    (if write { Kind::Write } else { Kind::Read }, group, write)
}

/// Keep only PHPDoc type slots for class usages. The refactoring scanner's
/// broader comment-name matches are useful for rename prompts, not confirmed
/// Find Usages; indexed project references also recover imported aliases.
fn phpdoc_type_usages(
    ws: &rustphp_refactor::php::PhpWorkspace<'_>,
    index: Option<&rustphp_index::php::PhpIndex>,
    open: &[(PathBuf, String)],
    fqn: &str,
    occurrences: &mut Vec<rustphp_refactor::php::occurrences::Occurrence>,
) {
    use rustphp_index::php::{PhpDocTypeRef, PhpOrigin};
    use rustphp_refactor::php::occurrences::{Occurrence, OccurrenceKind};

    const MAX_DOC_BYTES: usize = 5 * 1024 * 1024;
    let mut known = std::collections::HashMap::<PathBuf, Vec<PhpDocTypeRef>>::new();
    let scan = |path: &Path| {
        let text = open
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, text)| text.as_str());
        let text = match text {
            Some(text) => Some(std::borrow::Cow::Borrowed(text)),
            None => ws
                .db
                .text(path)
                .map(|text| std::borrow::Cow::Owned(text.to_string())),
        };
        text.filter(|text| text.len() <= MAX_DOC_BYTES)
            .map(|text| rustphp_index::php::parse_scan(&text).doc_types)
            .unwrap_or_default()
    };
    if let Some(index) = index {
        for file in index
            .files()
            .iter()
            .filter(|file| file.origin == PhpOrigin::Project)
        {
            let cached = index.current_doc_types(&file.path);
            if cached.is_some_and(|refs| !refs.iter().any(|r| r.fqn.eq_ignore_ascii_case(fqn)))
                && !open.iter().any(|(path, _)| *path == file.path)
            {
                continue;
            }
            let refs = if open.iter().any(|(path, _)| *path == file.path) || cached.is_none() {
                scan(&file.path)
            } else {
                cached.unwrap_or_default().to_vec()
            };
            known.insert(file.path.clone(), refs);
        }
    } else {
        for path in ws.files.iter().take(2_000) {
            known.insert(path.clone(), scan(path));
        }
    }
    for (path, _) in open {
        known.insert(path.clone(), scan(path));
    }
    for occurrence in occurrences.iter().filter(|o| o.kind == OccurrenceKind::Doc) {
        if !known.contains_key(&occurrence.path) {
            known.insert(occurrence.path.clone(), scan(&occurrence.path));
        }
    }
    occurrences.retain(|occurrence| {
        occurrence.kind != OccurrenceKind::Doc
            || known.get(&occurrence.path).is_some_and(|refs| {
                refs.iter().any(|reference| {
                    reference.fqn.eq_ignore_ascii_case(fqn)
                        && reference.start == u32::from(occurrence.range.start())
                        && reference.end == u32::from(occurrence.range.end())
                })
            })
    });
    for (path, refs) in known {
        for reference in refs.into_iter().filter(|r| r.fqn.eq_ignore_ascii_case(fqn)) {
            occurrences.push(Occurrence {
                path: path.clone(),
                range: TextRange::new(reference.start.into(), reference.end.into()),
                kind: OccurrenceKind::Doc,
            });
        }
    }
    occurrences.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
    occurrences.dedup();
}

/// "Search for text occurrences": whole-word matches of `name` in project
/// text files (comments, strings and non-PHP files such as README or YAML)
/// that are not already confirmed usages. Bounded by file count and size.
fn text_occurrences(
    root: &Path,
    name: &str,
    open: &[(PathBuf, String)],
    taken: &std::collections::BTreeSet<(PathBuf, u32)>,
) -> Vec<rustphp_search::usages::results::Hit> {
    const MAX_FILES: usize = 4_000;
    const MAX_BYTES: u64 = 256 * 1024;
    const MAX_HITS: usize = 500;
    const EXTENSIONS: &[&str] = &[
        "php", "phtml", "md", "txt", "json", "yaml", "yml", "xml", "html", "htm", "twig", "neon",
        "ini", "env", "js", "ts", "css", "scss", "sql", "csv", "toml", "dist", "rst",
    ];
    if name.len() < 2 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Vec::new();
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 24 || out.len() >= MAX_FILES {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if path.is_dir() {
                if !matches!(
                    file_name.as_str(),
                    "vendor" | "node_modules" | ".git" | ".rustphp" | ".idea" | "target"
                ) {
                    walk(&path, out, depth + 1);
                }
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                && file_name != "composer.lock"
            {
                out.push(path);
            }
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files, 0);
    for (path, _) in open {
        if path.starts_with(root) && !files.contains(path) {
            files.push(path.clone());
        }
    }
    let word = |text: &str, start: usize, end: usize| {
        let before = text[..start].bytes().next_back();
        let after = text[end..].bytes().next();
        !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    let mut hits = Vec::new();
    for path in files {
        if hits.len() >= MAX_HITS {
            break;
        }
        let text = match open.iter().find(|(p, _)| *p == path) {
            Some((_, text)) => std::borrow::Cow::Borrowed(text.as_str()),
            None => {
                if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES) {
                    continue;
                }
                match std::fs::read_to_string(&path) {
                    Ok(text) if !text.contains('\0') => std::borrow::Cow::Owned(text),
                    _ => continue,
                }
            }
        };
        for (start, _) in text.match_indices(name) {
            let end = start + name.len();
            if !word(&text, start, end) || taken.contains(&(path.clone(), start as u32)) {
                continue;
            }
            let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
            let line_end = text[start..].find('\n').map_or(text.len(), |at| start + at);
            let usage = rustphp_semantic::usages::Usage {
                path: path.clone(),
                range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
                line: text[..start].bytes().filter(|byte| *byte == b'\n').count(),
                column: start - line_start,
                line_text: text[line_start..line_end].to_string(),
                is_write: false,
                is_definition: false,
                dynamic: false,
                non_code: true,
            };
            let mut hit = rustphp_search::usages::results::Hit::from_usage(usage);
            hit.kind = rustphp_search::usages::results::Kind::Text;
            hit.class = "Text occurrences".into();
            hits.push(hit);
            if hits.len() >= MAX_HITS {
                break;
            }
        }
    }
    hits
}

/// Immutable declaration identity for one native usage session. Hierarchy
/// membership can grow between reruns; the declaring identity must not change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NativeTargetKey(rustphp_refactor::php::occurrences::Symbol);
impl From<&rustphp_refactor::php::occurrences::Symbol> for NativeTargetKey {
    fn from(symbol: &rustphp_refactor::php::occurrences::Symbol) -> Self {
        use rustphp_refactor::php::occurrences::Symbol;
        fn clear_family(symbol: &mut Symbol) {
            match symbol {
                Symbol::Member { family, .. } => family.clear(),
                Symbol::Variable {
                    param_of: Some(owner),
                    ..
                } => clear_family(owner),
                _ => {}
            }
        }
        let mut identity = symbol.clone();
        clear_family(&mut identity);
        Self(identity)
    }
}

impl IdeApp {
    /// Native Find Usages (Alt+F7) in PHP editors: occurrences of the
    /// symbol under the caret across the project's PHP files (overriding
    /// and implementing methods included), grouped by how they use it.
    pub(super) fn php_native_find_usages(&mut self) -> bool {
        let Some(i) = self.active.filter(|i| {
            self.tabs[*i].state.language == Language::Blade || self.php_native_nav_tab() == Some(*i)
        }) else {
            return false;
        };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let offset = self.tabs[i].state.primary().head();
        self.php_native_find_usages_at(&path, offset, None, self.settings.php_find_usages)
    }
    /// Re-run an owned search target without changing editor selection/focus.
    pub(super) fn php_native_find_usages_at(
        &mut self,
        path: &Path,
        offset: TextSize,
        expected_key: Option<&NativeTargetKey>,
        options: rustphp_settings::php_find_usages::NativePhpUsageOptions,
    ) -> bool {
        let path = path.to_path_buf();
        let blade = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".blade.php"));
        let Some(model) = self.php_project_model() else {
            return false;
        };
        let view = match self.php_projected_workspace(&model) {
            Ok(view) => view,
            Err(error) => {
                self.set_status(error);
                return expected_key.is_none();
            }
        };
        let ws = view.ws();
        let Some(native_offset) = view.offset(&path, offset) else {
            if blade {
                self.set_status("Select a PHP symbol inside Blade for Find Usages");
                return expected_key.is_none();
            }
            return false;
        };
        // "Overriding / implementing members": the member's whole hierarchy
        // family, else the declaring class only.
        let Some(symbol) = rustphp_refactor::php::occurrences::symbol_at(
            &ws,
            &path,
            native_offset,
            options.overriding,
        ) else {
            if blade {
                self.set_status("No PHP symbol at this Blade position");
                return expected_key.is_none();
            }
            return false;
        };
        let name = symbol.name();
        let target_key = NativeTargetKey::from(&symbol);
        if expected_key.is_some_and(|expected| expected != &target_key) {
            return false;
        }
        let mut occurrences = rustphp_refactor::php::occurrences::occurrences(
            &ws,
            &symbol,
            rustphp_refactor::php::occurrences::Search {
                docs: options.docs,
                strings: options.strings,
                text: false,
            },
        );
        occurrences.extend(view.alias_occurrences(&symbol));
        if let rustphp_refactor::php::occurrences::Symbol::Class { fqn } = &symbol {
            if options.docs {
                // Scan captured projected text, not cached host-file PHPDoc offsets.
                let open: Vec<_> = view
                    .files
                    .iter()
                    .filter_map(|path| Some((path.clone(), view.db.text(path)?.to_string())))
                    .collect();
                phpdoc_type_usages(&ws, None, &open, fqn, &mut occurrences);
            }
        }
        let mut classified: Vec<_> = occurrences
            .into_iter()
            .map(|occurrence| (occurrence, None))
            .collect();
        let mut partial = false;
        if options.potential {
            let candidates = rustphp_refactor::php::occurrences::potential_references(
                &ws,
                &symbol,
                &rustphp_core::CancellationToken::new(),
            );
            partial = candidates.partial;
            classified.extend(
                candidates
                    .occurrences
                    .into_iter()
                    .filter(|occurrence| {
                        options.strings
                            || occurrence.kind
                                != rustphp_refactor::php::occurrences::OccurrenceKind::String
                    })
                    .map(|occurrence| {
                        (
                            rustphp_refactor::php::occurrences::Occurrence {
                                path: occurrence.path,
                                range: occurrence.range,
                                kind: occurrence.kind,
                            },
                            Some(occurrence.reason),
                        )
                    }),
            );
        }
        let mut parsed: std::collections::HashMap<
            PathBuf,
            (String, rustphp_syntax::php::PhpSyntaxNode),
        > = Default::default();
        let mut hits = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (mut occurrence, potential) in classified {
            let Some(host_range) = view.range(&occurrence.path, occurrence.range) else {
                continue;
            };
            if !seen.insert((
                occurrence.path.clone(),
                host_range.start(),
                host_range.end(),
            )) {
                continue;
            }

            if view.doc_source(&occurrence.path, host_range) {
                occurrence.kind = rustphp_refactor::php::occurrences::OccurrenceKind::Doc;
            }
            if (!options.docs
                && occurrence.kind == rustphp_refactor::php::occurrences::OccurrenceKind::Doc)
                || (!options.strings
                    && occurrence.kind
                        == rustphp_refactor::php::occurrences::OccurrenceKind::String)
            {
                continue;
            }
            let entry = parsed.entry(occurrence.path.clone()).or_insert_with(|| {
                let text = ws
                    .db
                    .text(&occurrence.path)
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                let root = rustphp_syntax::php::parse(&text).syntax_node();
                (text, root)
            });
            let (kind, group, write) = usage_group(&entry.1, &entry.0, &occurrence);
            let kind = if potential.is_some() {
                rustphp_search::usages::results::Kind::Dynamic
            } else {
                kind
            };
            let Some(text) = view
                .inputs
                .get(&occurrence.path)
                .and_then(|text| text.as_ref())
            else {
                continue;
            };
            let start = usize::from(host_range.start()).min(text.len());
            let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
            let line_end = text[start..].find('\n').map_or(text.len(), |at| start + at);
            let line = text[..start].bytes().filter(|byte| *byte == b'\n').count();
            let usage = rustphp_semantic::usages::Usage {
                path: occurrence.path.clone(),
                range: host_range,
                line,
                column: start - line_start,
                line_text: text[line_start..line_end].to_string(),
                is_write: write,
                is_definition: kind == rustphp_search::usages::results::Kind::Definition,
                dynamic: potential.is_some(),
                non_code: matches!(
                    occurrence.kind,
                    rustphp_refactor::php::occurrences::OccurrenceKind::Doc
                        | rustphp_refactor::php::occurrences::OccurrenceKind::String
                ),
            };
            let mut hit = rustphp_search::usages::results::Hit::from_usage(usage);
            hit.kind = kind;
            hit.class = if potential.is_some() {
                "Potential references".into()
            } else {
                group.to_string()
            };
            if let Some(reason) = potential {
                hit.module = crate::i18n::tr_static(reason.label()).into();
            }
            hits.push(hit);
        }
        if options.text
            && !matches!(
                symbol,
                rustphp_refactor::php::occurrences::Symbol::Variable { .. }
            )
        {
            let open: Vec<(PathBuf, String)> = self
                .tabs
                .iter()
                .filter_map(|tab| Some((tab.state.path.clone()?, tab.state.doc.text())))
                .collect();
            let taken: std::collections::BTreeSet<(PathBuf, u32)> = hits
                .iter()
                .map(|hit| (hit.usage.path.clone(), u32::from(hit.usage.range.start())))
                .collect();
            hits.extend(text_occurrences(&self.project_root(), &name, &open, &taken));
        }
        let count = hits
            .iter()
            .filter(|h| h.kind != rustphp_search::usages::results::Kind::Definition)
            .count();
        self.set_status(if partial {
            format!("{count} usage(s) of '{name}'; potential reference search is incomplete")
        } else {
            format!("{count} usage(s) of '{name}'")
        });
        self.usages_title = format!("Usages of '{name}' ({count})");
        self.usages = hits.iter().map(|h| h.usage.clone()).collect();
        self.usage_ui.adopt(self.usages_title.clone(), hits);
        self.usage_ui.php_options = Some(options);
        self.usage_ui.php_target_key = Some(target_key);
        self.usage_ui.php_partial = partial;
        self.usage_ui.target = Some(super::usage_results_ui::Target { path, offset, name });
        self.bottom = Some(BottomTool::Find);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with(files: &[(&str, &str)]) -> (IdeApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        (app, dir)
    }

    fn caret(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at((offset as u32).into())]);
    }

    fn at(app: &IdeApp) -> (PathBuf, usize) {
        let i = app.active.unwrap();
        // Navigation selects a declaration's name, so the caret head is at
        // the end of that selection; compare the revealed symbol's start.
        (
            app.tabs[i].state.path.clone().unwrap(),
            usize::from(app.tabs[i].state.primary().range().start()),
        )
    }

    #[test]
    fn php_find_usages_indexes_doc_types_not_matching_prose_and_tracks_open_edits() {
        let model = "<?php namespace App; class Model {}";
        let use_file = "<?php namespace Other; use App\\Model as Alias;\n/** @param Alias $item A Model in prose */\nfunction useIt($item) {}\n/** @return \\App\\Model A different Model in prose */\nfunction make(): object {}\n";
        let (mut app, dir) = app_with(&[("src/Model.php", model), ("src/Use.php", use_file)]);
        let target = dir.path().join("src/Model.php");
        let use_path = dir.path().join("src/Use.php");
        app.open_file(&use_path);
        app.open_file(&target);
        caret(&mut app, model.find("Model").unwrap() + 1);
        assert!(app.php_native_find_usages());
        let docs: Vec<_> = app
            .usages
            .iter()
            .filter(|usage| usage.non_code && usage.path == use_path)
            .collect();
        assert_eq!(docs.len(), 2, "{docs:?}");
        assert!(docs.iter().any(|usage| &use_file[usage.range] == "Alias"));
        assert!(docs.iter().any(|usage| &use_file[usage.range] == "Model"));
        assert!(!docs
            .iter()
            .any(|usage| usage.line_text.contains("prose") && &use_file[usage.range] == "prose"));

        let index = app
            .tabs
            .iter()
            .position(|tab| tab.state.path.as_deref() == Some(use_path.as_path()))
            .unwrap();
        let edited = use_file.replace("@param Alias", "@param \\App\\Model");
        app.tabs[index].state.apply_text_edits(
            vec![(
                TextRange::new(
                    (use_file.find("@param Alias").unwrap() as u32 + 7).into(),
                    (use_file.find("@param Alias").unwrap() as u32 + 12).into(),
                ),
                "\\App\\Model".into(),
            )],
            "Edit PHPDoc",
        );
        assert_eq!(app.tabs[index].state.doc.text(), edited);
        caret(&mut app, model.find("Model").unwrap() + 1);
        assert!(app.php_native_find_usages());
        let docs: Vec<_> = app
            .usages
            .iter()
            .filter(|usage| usage.non_code && usage.path == use_path)
            .collect();
        assert_eq!(docs.len(), 2, "{docs:?}");
        assert!(docs.iter().all(|usage| &edited[usage.range] == "Model"));
    }

    #[test]
    fn pest_expectations_navigate_to_real_mixin_methods_not_similar_calls() {
        let functions = "<?php\nuse Pest\\Expectation;\nfunction expect(mixed $value): Expectation { return new Expectation($value); }\n";
        let mixin = "<?php\nnamespace Pest\\Mixins;\nfinal class Expectation {\n    public function toBe(mixed $expected): self { return $this; }\n    public function toEqual(mixed $expected): self { return $this; }\n}\n";
        let main = "<?php\nexpect($value)->toBe(1)->toEqual(1);\n$other->toBe(1);\nunrelated()->toEqual(1);\nexpect($value)->toMissing(1);\n";
        let (mut app, dir) = app_with(&[
            ("vendor/pestphp/pest/src/Functions.php", functions),
            ("vendor/pestphp/pest/src/Mixins/Expectation.php", mixin),
            ("src/ExampleTest.php", main),
        ]);
        let test = dir.path().join("src/ExampleTest.php");
        let declaration = dir
            .path()
            .join("vendor/pestphp/pest/src/Mixins/Expectation.php");
        for (usage, expected) in [
            (
                main.find("toBe(1)").unwrap(),
                mixin.find("function toBe").unwrap() + "function ".len(),
            ),
            (
                main.find("toEqual(1)").unwrap(),
                mixin.find("function toEqual").unwrap() + "function ".len(),
            ),
        ] {
            app.open_file(&test);
            caret(&mut app, usage + 2);
            let offset = app.tabs[app.active.unwrap()].state.primary().head();
            assert!(app.php_native_declaration(offset));
            assert_eq!(at(&app), (declaration.clone(), expected));
        }
        app.open_file(&test);
        let (db, path) = app.php_nav_db(app.active.unwrap());
        let parse = db.parse(&path).unwrap();
        let root = parse.syntax_node();
        for usage in [
            main.rfind("toBe(1)").unwrap(),
            main.rfind("toEqual(1)").unwrap(),
            main.find("toMissing").unwrap(),
        ] {
            let token = rustphp_syntax::php::query::significant_token_at(
                &root,
                ((usage + 2) as u32).into(),
            )
            .unwrap();
            assert!(pest_expectation_target(&db, &root, &token, dir.path()).is_none());
        }
        std::fs::remove_file(&declaration).unwrap();
        let token = rustphp_syntax::php::query::significant_token_at(
            &root,
            ((main.find("toBe(1)").unwrap() + 2) as u32).into(),
        )
        .unwrap();
        assert!(pest_expectation_target(&db, &root, &token, dir.path()).is_none());
    }

    #[test]
    fn pest_not_each_and_unique_plugin_extensions_follow_real_declarations() {
        let functions = "<?php\nuse Pest\\Expectation;\nfunction expect(mixed $value): Expectation { return new Expectation($value); }\n";
        let mixin = "<?php\nnamespace Pest\\Mixins;\nfinal class Expectation {\n    public function toBe(mixed $value): self { return $this; }\n    public function toEqual(mixed $value): self { return $this; }\n}\n";
        let opposite = "<?php\nnamespace Pest\\Expectations;\nfinal class OppositeExpectation {\n    public function toBeFinal(): \\Pest\\Expectation { return new \\Pest\\Expectation(1); }\n}\n";
        let each = "<?php\nnamespace Pest\\Expectations;\nfinal class EachExpectation {\n    public function not(): self { return $this; }\n}\n";
        let extension =
            "<?php\nexpect()->extend('toBeSpecial', function () { return $this->toBe(1); });\n";
        let main = "<?php\nexpect($x)->not->toBe(1);\nexpect($x)->not->toBeFinal();\nexpect($x)->each->toEqual(1);\nexpect($x)->each->not->toBe(1);\nexpect($x)->each->not()->toBe(1);\nexpect($x)->toBeSpecial();\n$other->not->toBe(1);\nexpect($x)->not->toUnknown();\n";
        let (mut app, dir) = app_with(&[
            ("vendor/pestphp/pest/src/Functions.php", functions),
            ("vendor/pestphp/pest/src/Mixins/Expectation.php", mixin),
            (
                "vendor/pestphp/pest/src/Expectations/OppositeExpectation.php",
                opposite,
            ),
            (
                "vendor/pestphp/pest/src/Expectations/EachExpectation.php",
                each,
            ),
            ("tests/Pest.php", extension),
            ("tests/Feature/ExampleTest.php", main),
        ]);
        let test = dir.path().join("tests/Feature/ExampleTest.php");
        let mixin_path = dir
            .path()
            .join("vendor/pestphp/pest/src/Mixins/Expectation.php");
        let opposite_path = dir
            .path()
            .join("vendor/pestphp/pest/src/Expectations/OppositeExpectation.php");
        let extension_path = dir.path().join("tests/Pest.php");
        let cases = [
            (
                main.find("not->toBe(1)").unwrap() + "not->".len(),
                mixin_path.clone(),
                mixin.find("function toBe").unwrap() + "function ".len(),
            ),
            (
                main.find("toBeFinal()").unwrap(),
                opposite_path,
                opposite.find("function toBeFinal").unwrap() + "function ".len(),
            ),
            (
                main.find("toEqual(1)").unwrap(),
                mixin_path.clone(),
                mixin.find("function toEqual").unwrap() + "function ".len(),
            ),
            (
                main.find("each->not->toBe(1)").unwrap() + "each->not->".len(),
                mixin_path.clone(),
                mixin.find("function toBe").unwrap() + "function ".len(),
            ),
            (
                main.find("each->not()->toBe(1)").unwrap() + "each->not()->".len(),
                mixin_path,
                mixin.find("function toBe").unwrap() + "function ".len(),
            ),
            (
                main.find("toBeSpecial()").unwrap(),
                extension_path.clone(),
                extension.find("'toBeSpecial'").unwrap() + 1,
            ),
        ];
        for (usage, target, declaration) in cases {
            app.open_file(&test);
            caret(&mut app, usage + 2);
            let offset = app.tabs[app.active.unwrap()].state.primary().head();
            assert!(app.php_native_declaration(offset), "usage {usage}");
            assert_eq!(at(&app), (target, declaration));
        }
        app.open_file(&test);
        let (db, path) = app.php_nav_db(app.active.unwrap());
        let parse = db.parse(&path).unwrap();
        let root = parse.syntax_node();
        for usage in [
            main.rfind("toBe(1)").unwrap(),
            main.find("toUnknown()").unwrap(),
        ] {
            let token = rustphp_syntax::php::query::significant_token_at(
                &root,
                ((usage + 2) as u32).into(),
            )
            .unwrap();
            assert!(pest_expectation_target(&db, &root, &token, dir.path()).is_none());
        }
        let extension_path = dir.path().join("tests/Pest.php");
        std::fs::write(&extension_path, format!("{extension}{extension}")).unwrap();
        assert!(matches!(
            pest_extension_target(dir.path(), "toBeSpecial"),
            Some(PestExpectationNav::Ambiguous(locations)) if locations.len() == 2
        ));
        std::fs::remove_file(
            dir.path()
                .join("vendor/pestphp/pest/src/Expectations/OppositeExpectation.php"),
        )
        .unwrap();
        let usage = main.find("not->toBe(1)").unwrap() + "not->".len();
        let token =
            rustphp_syntax::php::query::significant_token_at(&root, ((usage + 2) as u32).into())
                .unwrap();
        assert!(pest_expectation_target(&db, &root, &token, dir.path()).is_none());
    }

    /// Expectations a plugin registers under computed names
    /// (`expect()->extend($name, …)` in a Composer-autoloaded file) cannot be
    /// matched by name: Ctrl+B offers every registration in a chooser (the
    /// literal project one first) with an "ambiguous" status; a single
    /// computed registration is opened directly; without computed
    /// registrations a unique literal name still resolves silently.
    #[test]
    fn pest_dynamic_plugin_registrations_are_ambiguous_and_offer_a_chooser() {
        let functions = "<?php\nuse Pest\\Expectation;\nfunction expect(mixed $value = null): Expectation { return new Expectation($value); }\n";
        let mixin = "<?php\nnamespace Pest\\Mixins;\nfinal class Expectation {\n    public function toBe(mixed $value): self { return $this; }\n}\n";
        let project_extension =
            "<?php\nexpect()->extend('toBeFoo', function () { return $this->toBe('foo'); });\n";
        let plugin = "<?php\nforeach (['toBeFoo', 'toBeBar'] as $name) {\n    expect()->extend($name, fn () => $this->toBe($name));\n}\nexpect()->extend('toBeBaz', fn () => $this->toBe('baz'));\n";
        let autoload = "<?php\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\nreturn array(\n    'a1' => $vendorDir . '/acme/pest-plugin-foo/src/Autoload.php',\n    'b2' => $baseDir . '/tests/Pest.php',\n);\n";
        let main = "<?php\nexpect($x)->toBeFoo();\nexpect($x)->toBeBaz();\nexpect($x)->toBeBar();\nexpect($x)->toBe(1);\n";
        let (mut app, dir) = app_with(&[
            ("vendor/pestphp/pest/src/Functions.php", functions),
            ("vendor/pestphp/pest/src/Mixins/Expectation.php", mixin),
            ("vendor/composer/autoload_files.php", autoload),
            ("vendor/acme/pest-plugin-foo/src/Autoload.php", plugin),
            ("tests/Pest.php", project_extension),
            ("tests/Feature/ExampleTest.php", main),
        ]);
        let test = dir.path().join("tests/Feature/ExampleTest.php");
        let plugin_path = dir
            .path()
            .join("vendor/acme/pest-plugin-foo/src/Autoload.php");
        let pest_php = dir.path().join("tests/Pest.php");
        let files = pest_registration_files(dir.path());
        assert_eq!(files, [pest_php.clone(), plugin_path.clone()]);

        // Literal project registration + computed plugin ones: a chooser.
        app.open_file(&test);
        caret(&mut app, main.find("toBeFoo()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        let popup = app.choice.as_ref().expect("a declaration chooser");
        assert_eq!(popup.title, "Choose Declaration");
        assert_eq!(
            popup
                .items
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            ["Pest.php", "Autoload.php"]
        );
        assert_eq!(app.location_choices.len(), 2);
        assert_eq!(app.location_choices[0].path, pest_php);
        assert_eq!(
            usize::from(app.location_choices[0].range.start()),
            project_extension.find("'toBeFoo'").unwrap() + 1
        );
        assert_eq!(app.location_choices[1].path, plugin_path);
        assert_eq!(
            usize::from(app.location_choices[1].range.start()),
            plugin.find("$name, fn").unwrap()
        );
        assert!(app.status.as_ref().is_some_and(
            |(s, _)| s.starts_with("Ambiguous Pest expectation 'toBeFoo': 2 registrations")
        ));
        assert_eq!(at(&app).0, test, "no navigation before a choice");
        app.choice = None;

        // A unique literal plugin name and computed registrations: ambiguous too.
        caret(&mut app, main.find("toBeBaz()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert_eq!(app.location_choices.len(), 2);
        assert!(app.location_choices.iter().all(|l| l.path == plugin_path));
        app.choice = None;

        // Only computed registrations match: the single site opens directly.
        std::fs::write(
            &plugin_path,
            "<?php\nforeach ($names as $name) {\n    expect()->extend($name, fn () => $this->toBe($name));\n}\n",
        )
        .unwrap();
        app.open_file(&test);
        caret(&mut app, main.find("toBeBar()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert!(app.choice.is_none());
        assert_eq!(
            at(&app),
            (
                plugin_path.clone(),
                "<?php\nforeach ($names as $name) {\n    expect()->extend(".len()
            )
        );
        assert!(app.status.as_ref().is_some_and(
            |(s, _)| s.starts_with("Ambiguous Pest expectation 'toBeBar': 1 registration ")
        ));

        // Pest's own methods are never ambiguous, and without computed
        // registrations the unique project name resolves silently.
        std::fs::write(&plugin_path, "<?php\n").unwrap();
        app.open_file(&test);
        app.status = None;
        caret(&mut app, main.find("toBe(1)").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert_eq!(
            at(&app).0,
            dir.path()
                .join("vendor/pestphp/pest/src/Mixins/Expectation.php")
        );
        app.open_file(&test);
        caret(&mut app, main.find("toBeFoo()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert!(app.choice.is_none() && app.status.is_none());
        assert_eq!(
            at(&app),
            (pest_php, project_extension.find("'toBeFoo'").unwrap() + 1)
        );
    }

    /// Live acceptance against the installed Pest (`RUSTPHP_PHP_TEST_PROJECT`
    /// or `/tmp/rustpy-work/tmp/p3fx`, linked as `vendor`): `->not->toBe`,
    /// `->each->toBeInt`, a unique `expect()->extend('toBeFoo', …)` and a
    /// plugin registering computed names.
    #[test]
    fn pest_expectation_navigation_against_installed_pest() {
        let fixture = std::env::var_os("RUSTPHP_PHP_TEST_PROJECT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p3fx"));
        let pest = fixture.join("vendor/pestphp/pest/src");
        if !pest.join("Mixins/Expectation.php").is_file() {
            eprintln!("SKIP Pest navigation acceptance: no installed Pest fixture");
            return;
        }
        let project_extension =
            "<?php\nexpect()->extend('toBeFoo', function () { return $this->toBe('foo'); });\n";
        let plugin = "<?php\nforeach (['toBeDynamic'] as $name) {\n    expect()->extend($name, fn () => $this->toBe($name));\n}\n";
        let autoload = "<?php\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\nreturn array(\n    'a1' => $vendorDir . '/acme/pest-plugin-dyn/src/Autoload.php',\n    'b2' => $baseDir . '/tests/Pest.php',\n);\n";
        let main = "<?php\nuse App\\Calc;\n\nit('navigates', function () {\n    expect((new Calc)->add(1, 1))->not->toBe(3);\n    expect([1, 2])->each->toBeInt();\n    expect('foo')->toBeFoo();\n    expect('x')->toBeDynamic();\n});\n";
        let (mut app, dir) = app_with(&[
            ("tests/Pest.php", project_extension),
            ("tests/Feature/NavigationTest.php", main),
            ("vendor/composer/autoload_files.php", autoload),
            ("vendor/acme/pest-plugin-dyn/src/Autoload.php", plugin),
        ]);
        crate::symlink_dir_for_tests(
            fixture.join("vendor/pestphp"),
            dir.path().join("vendor/pestphp"),
        )
        .unwrap();
        let test = dir.path().join("tests/Feature/NavigationTest.php");
        let mixin = std::fs::read_to_string(pest.join("Mixins/Expectation.php")).unwrap();
        let mixin_path = dir
            .path()
            .join("vendor/pestphp/pest/src/Mixins/Expectation.php");
        for (usage, method) in [("not->toBe(3)", "toBe"), ("each->toBeInt()", "toBeInt")] {
            app.open_file(&test);
            let usage = main.find(usage).unwrap() + usage.find(method).unwrap();
            caret(&mut app, usage + 2);
            let offset = app.tabs[app.active.unwrap()].state.primary().head();
            assert!(app.php_native_declaration(offset), "{method}");
            let (path, start) = at(&app);
            // The linked vendor directory may open under its real path.
            assert_eq!(
                crate::plain_path::canonicalize(&path).unwrap(),
                crate::plain_path::canonicalize(&mixin_path).unwrap(),
                "{method}"
            );
            let declared = mixin.find(&format!("public function {method}(")).unwrap()
                + "public function ".len();
            assert_eq!(start, declared, "{method}");
        }
        app.open_file(&test);
        caret(&mut app, main.find("toBeFoo()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert_eq!(
            app.location_choices.len(),
            2,
            "literal + computed plugin registration"
        );
        assert!(app.choice.is_some());
        app.choice = None;
        caret(&mut app, main.find("toBeDynamic()").unwrap() + 2);
        let offset = app.tabs[app.active.unwrap()].state.primary().head();
        assert!(app.php_native_declaration(offset));
        assert_eq!(
            at(&app).0,
            dir.path()
                .join("vendor/acme/pest-plugin-dyn/src/Autoload.php")
        );
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(s, _)| s.starts_with("Ambiguous Pest expectation 'toBeDynamic'")));
    }

    #[test]
    fn declarations_strings_callables_variables_types_and_super_methods() {
        let model = "<?php\nnamespace App;\nclass Base { public function save(): void {} }\nclass User extends Base {\n    public function save(): void {}\n    public function name(): string { return ''; }\n}\n";
        let main = "<?php\nnamespace App;\nfunction run(User $user) {\n    $copy = $user;\n    $copy->name();\n    $fn = 'App\\\\User::name';\n    $cb = [$user, 'name'];\n    return User::class;\n}\n";
        let (mut app, dir) = app_with(&[("src/Model.php", model), ("src/main.php", main)]);
        let model_path = dir.path().join("src/Model.php");
        let main_path = dir.path().join("src/main.php");
        // The semantic database reads the files from the project index.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let ctx = egui::Context::default();
        while app.php_index.current().is_none() {
            app.index_tick(&ctx);
            assert!(std::time::Instant::now() < deadline, "PHP index");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.open_file(&main_path);
        let name_decl = model.find("function name").unwrap() + "function ".len();
        // Method call.
        caret(&mut app, main.find("name()").unwrap());
        assert!(app.php_native_declaration(app.tabs[app.active.unwrap()].state.primary().head()));
        assert_eq!(at(&app), (model_path.clone(), name_decl));
        // Callable string and array.
        app.open_file(&main_path);
        let offset = main.find("User::name'").unwrap() + 2;
        assert!(app.php_native_declaration((offset as u32).into()));
        assert_eq!(at(&app), (model_path.clone(), name_decl));
        app.open_file(&main_path);
        let offset = main.find("'name']").unwrap() + 1;
        assert!(app.php_native_declaration((offset as u32).into()));
        assert_eq!(at(&app), (model_path.clone(), name_decl));
        // Variable: its first definition.
        app.open_file(&main_path);
        let offset = main.find("$copy->").unwrap() + 1;
        assert!(app.php_native_declaration((offset as u32).into()));
        assert_eq!(at(&app), (main_path.clone(), main.find("$copy").unwrap()));
        // Type declaration of `$user`.
        caret(&mut app, main.find("$user;").unwrap() + 1);
        assert!(app.php_native_type_declaration());
        assert_eq!(at(&app).0, model_path.clone());
        // Super method of User::save.
        app.open_file(&model_path);
        caret(
            &mut app,
            model.rfind("function save").unwrap() + "function ".len(),
        );
        // Find Usages of User::name: the call, the callable string and array.
        app.open_file(&model_path);
        caret(&mut app, name_decl);
        assert!(app.php_native_find_usages());
        let groups: Vec<(String, String)> = app
            .usage_ui
            .session
            .hits
            .iter()
            .map(|h| {
                (
                    h.usage
                        .path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    h.class.clone(),
                )
            })
            .collect();
        assert!(
            groups.contains(&("Model.php".into(), "Declaration".into())),
            "{groups:?}"
        );
        assert!(
            groups.contains(&("main.php".into(), "Call".into())),
            "{groups:?}"
        );
        // Both `Class::method` and `[$object, 'method']` are callable strings.
        let callable_strings = groups
            .iter()
            .filter(|(file, group)| file == "main.php" && group == "String literal")
            .count();
        assert_eq!(callable_strings, 2, "{groups:?}");
        caret(
            &mut app,
            model.rfind("function save").unwrap() + "function ".len(),
        );
        assert!(app.php_native_super_method());
        assert_eq!(
            at(&app),
            (
                model_path,
                model.find("function save").unwrap() + "function ".len()
            )
        );
    }
    #[test]
    fn anonymous_type_and_super_navigation_preserve_physical_and_lexical_scopes() {
        let db = PhpDb::new(Arc::new(rustphp_semantic::php::MemorySource::new()));
        let path = Path::new("/project/anonymous.php");
        let code = "<?php class Base { public function run(): int { return 1; } } class Outer { public function seed(): int { return 1; } public function make() { return new class($this->seed()) extends Base { public function run(): int { return 2; } }; } } $made = (new Outer)->make(); $made;";
        db.set_overlay(path, code);
        let root = db.parse(path).unwrap().syntax_node();
        let declaration = root
            .descendants()
            .find(|node| node.kind().node() == Some(N::AnonymousClass))
            .unwrap();
        let header = super_class_at(&db, path, &declaration).unwrap();
        assert!(header.anonymous_id().is_some());
        assert_eq!(header.parent.as_deref(), Some("Base"));
        let argument = rustphp_syntax::php::query::significant_token_at(
            &root,
            TextSize::new((code.find("$this->seed").unwrap() + 8) as u32),
        )
        .unwrap()
        .parent()
        .unwrap();
        assert_eq!(super_class_at(&db, path, &argument).unwrap().fqn, "Outer");
        let ty = type_at(
            &db,
            path,
            TextSize::new((code.rfind("$made;").unwrap() + 2) as u32),
        )
        .unwrap();
        let locations = type_declaration_locations(&db, &ty);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].path, path);
        assert!(declaration.text_range().contains_range(locations[0].range));
        let named = type_declaration_locations(&db, &PhpType::named("Outer"));
        assert_eq!(named, vec![db.class("Outer").unwrap().location.clone()]);
    }
}
