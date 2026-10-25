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

/// The declaration a string literal names: a class, `Class::method`, or a
/// method of a callable array's object.
fn string_target(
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

fn pest_expectation_chain(
    db: &PhpDb,
    root: &rustphp_syntax::php::PhpSyntaxNode,
    receiver: &rustphp_syntax::php::PhpSyntaxNode,
    vendor: &Path,
) -> bool {
    match receiver.kind().node() {
        Some(N::FuncCall) => {
            let Some(callee) = receiver.first_child() else {
                return false;
            };
            if callee.kind().node() != Some(N::Name) {
                return false;
            }
            let written = rustphp_semantic::php::names::compact_text(&callee);
            if written.trim_start_matches('\\') != "expect" {
                return false;
            }
            let path = vendor.join("src/Functions.php");
            let Some(source) = std::fs::read_to_string(&path).ok() else {
                return false;
            };
            let parse = rustphp_syntax::php::parse(&source);
            let model = rustphp_semantic::php::model::build(&path, &parse.syntax_node());
            let declared = model.functions.iter().any(|function| {
                function.fqn == "expect"
                    && function
                        .return_type
                        .class_names()
                        .iter()
                        .any(|name| *name == "Pest\\Expectation")
            });
            if !declared {
                return false;
            }
            let names =
                rustphp_semantic::php::names::NameContext::at(root, receiver.text_range().start());
            let candidates = names.resolve_function_or_constant(
                &written,
                rustphp_semantic::php::names::NameRole::Function,
            );
            db.first_function(&candidates)
                .is_none_or(|function| function.location.path == path)
        }
        Some(N::MethodCall) => {
            let mut children = receiver.children();
            let (Some(previous), Some(method)) = (children.next(), children.next()) else {
                return false;
            };
            pest_expectation_chain(db, root, &previous, vendor)
                && pest_method_target(db, vendor, method.text().trim())
                    .is_some_and(|(_, chainable)| chainable)
        }
        _ => false,
    }
}

fn pest_expectation_target(
    db: &PhpDb,
    root: &rustphp_syntax::php::PhpSyntaxNode,
    token: &rustphp_syntax::php::PhpSyntaxToken,
    project: &Path,
) -> Option<rustphp_semantic::php::model::Location> {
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
    if !pest_expectation_chain(db, root, &receiver, &vendor) {
        return None;
    }
    pest_method_target(db, &vendor, token.text()).map(|(location, _)| location)
}

/// The first definition of `$name` in the function around `node` (a
/// parameter, `use` import or the first assignment).
fn variable_definition(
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
    fn php_native_nav_tab(&self) -> Option<usize> {
        self.active.filter(|i| {
            self.tabs[*i].state.language == Language::Php
                && self.settings.php_language_server.native_code_insight()
        })
    }

    fn php_nav_db(&mut self, i: usize) -> (Arc<PhpDb>, PathBuf) {
        let path = self.tabs[i].state.path.clone().unwrap_or_else(|| {
            PathBuf::from(format!("untitled-{}.php", self.tabs[i].view.id.value()))
        });
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        (db, path)
    }

    /// Native Go to Declaration in PHP editors; `false` when not handled.
    pub(super) fn php_native_declaration(&mut self, offset: TextSize) -> bool {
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
        if let Some(location) = pest_expectation_target(&db, &root, &token, &self.project_root()) {
            self.navigate_to(&location.path, location.range);
            return true;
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
        let Some(i) = self.php_native_nav_tab() else {
            return false;
        };
        let offset = self.tabs[i].state.primary().head();
        let (db, path) = self.php_nav_db(i);
        let Some(ty) = type_at(&db, &path, offset) else {
            self.set_status("Cannot find type declaration");
            return true;
        };
        let locations: Vec<_> = ty
            .without_null()
            .class_names()
            .iter()
            .filter_map(|fqn| db.class(fqn).map(|c| c.location.clone()))
            .collect();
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
        let Some(model) = db.file_model(&path) else {
            return false;
        };
        let method = token
            .parent_ancestors()
            .find(|a| a.kind().node() == Some(N::MethodDecl));
        let class_node = token.parent_ancestors().find(|a| {
            matches!(
                a.kind().node(),
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
            )
        });
        let Some(class_node) = class_node else {
            self.set_status("No super method found");
            return true;
        };
        let Some(class) = model
            .classes
            .iter()
            .find(|c| class_node.text_range().contains_range(c.location.range))
            .cloned()
        else {
            return false;
        };
        let target = match method.and_then(|m| {
            m.children()
                .find(|c| c.kind().node() == Some(N::Identifier))
                .map(|n| n.text().to_string().trim().to_string())
        }) {
            Some(name) => db
                .hierarchy(&PhpType::named(class.fqn.clone()))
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

/// The usage group of an occurrence (rustphp's Find Usages grouping).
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

impl IdeApp {
    /// Native Find Usages (Alt+F7) in PHP editors: occurrences of the
    /// symbol under the caret across the project's PHP files (overriding
    /// and implementing methods included), grouped by how they use it.
    pub(super) fn php_native_find_usages(&mut self) -> bool {
        let Some(i) = self.php_native_nav_tab() else {
            return false;
        };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let offset = self.tabs[i].state.primary().head();
        let Some(model) = self.php_project_model() else {
            return false;
        };
        let ws = model.ws();
        let Some(symbol) = rustphp_refactor::php::occurrences::symbol_at(&ws, &path, offset, true)
        else {
            return false;
        };
        let name = symbol.name();
        let occurrences = rustphp_refactor::php::occurrences::occurrences(
            &ws,
            &symbol,
            rustphp_refactor::php::occurrences::Search {
                docs: true,
                strings: true,
            },
        );
        let mut parsed: std::collections::HashMap<
            PathBuf,
            (String, rustphp_syntax::php::PhpSyntaxNode),
        > = Default::default();
        let mut hits = Vec::new();
        for occurrence in occurrences {
            let entry = parsed.entry(occurrence.path.clone()).or_insert_with(|| {
                let text = ws
                    .db
                    .text(&occurrence.path)
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                let root = rustphp_syntax::php::parse(&text).syntax_node();
                (text, root)
            });
            let (text, root) = (&entry.0, &entry.1);
            let start = usize::from(occurrence.range.start()).min(text.len());
            let line_start = text[..start].rfind('\n').map_or(0, |p| p + 1);
            let line_end = text[start..].find('\n').map_or(text.len(), |p| start + p);
            let line = text[..start].bytes().filter(|b| *b == b'\n').count();
            let (kind, group, write) = usage_group(root, text, &occurrence);
            let usage = rustphp_semantic::usages::Usage {
                path: occurrence.path.clone(),
                range: occurrence.range,
                line,
                column: start - line_start,
                line_text: text[line_start..line_end].to_string(),
                is_write: write,
                is_definition: kind == rustphp_search::usages::results::Kind::Definition,
                dynamic: false,
                non_code: matches!(
                    occurrence.kind,
                    rustphp_refactor::php::occurrences::OccurrenceKind::Doc
                        | rustphp_refactor::php::occurrences::OccurrenceKind::String
                ),
            };
            let mut hit = rustphp_search::usages::results::Hit::from_usage(usage);
            hit.kind = kind;
            hit.class = group.to_string();
            hits.push(hit);
        }
        let count = hits
            .iter()
            .filter(|h| h.kind != rustphp_search::usages::results::Kind::Definition)
            .count();
        self.set_status(format!("{count} usage(s) of '{name}'"));
        self.usages_title = format!("Usages of '{name}' ({count})");
        self.usages = hits.iter().map(|h| h.usage.clone()).collect();
        self.usage_ui.adopt(self.usages_title.clone(), hits);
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
}
