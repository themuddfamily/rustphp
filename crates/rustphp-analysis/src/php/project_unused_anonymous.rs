//! Anonymous declarations are physical objects, not globally nameable APIs.
//! This child module deliberately keeps model keys out of diagnostics/patterns.
use super::*;
use rustphp_semantic::php::{model::FileModel, query, PhpType};
use rustphp_syntax::php::{
    ast::{FunctionLike, PhpAstNode},
    PhpSyntaxToken,
};
#[cfg(test)]
#[path = "project_unused_anonymous_tests.rs"]
mod tests;

#[derive(Default)]
pub(super) struct State {
    owned: HashSet<usize>,
    labels: HashMap<usize, String>,
    classes: Vec<Physical>,
    declarations: HashMap<Location, Vec<usize>>,
    named_members: HashMap<String, Vec<usize>>,
    skip_tokens: HashSet<(usize, TextRange)>,
    initializers: Vec<(usize, usize)>,
    targets: HashMap<(PhpType, rustphp_semantic::php::db::MemberKind, String), Option<Vec<usize>>>,
    units: HashMap<(usize, TextRange), Arc<query::Unit>>,
    unavailable: HashSet<(usize, TextRange)>,
}
struct Physical {
    file: usize,
    index: usize,
    range: TextRange,
    creation: TextRange,
    framework: bool,
    escapes: bool,
}
pub(super) enum Reference {
    NotHandled,
    Targets(Vec<usize>),
}
impl Graph<'_> {
    pub(super) fn external_symbol_allowed(&self, index: usize) -> bool {
        !self.anonymous.owned.contains(&index)
    }
    pub(super) fn display_symbol(&self, index: usize) -> &str {
        self.anonymous
            .labels
            .get(&index)
            .map(String::as_str)
            .unwrap_or(&self.declarations[index].symbol)
    }
    pub(super) fn add_anonymous_declarations(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        model: &FileModel,
    ) -> Option<()> {
        if model.anonymous_classes.is_empty() {
            return Some(());
        }
        let mut nodes = HashMap::new();
        for node in root.descendants() {
            self.tick()?;
            if node.kind().node() == Some(N::AnonymousClass) {
                nodes.insert(node.text_range(), node);
            }
        }
        for class in &model.anonymous_classes {
            self.tick()?;
            let identity = class.anonymous_id()?;
            let node = nodes.get(&identity.range())?.clone();
            let body = node
                .children()
                .find(|node| node.kind().node() == Some(N::MemberList))?;
            let index = self.declaration(
                file,
                class.fqn.clone(),
                class.location.clone(),
                DeclarationRole {
                    class: None,
                    kind: Kind::Class,
                    api: false,
                    entry: false,
                },
                root,
            )?;
            // Header arguments execute in the enclosing lexical scope. Only
            // the body is a class-owned interval, including nested expressions.
            self.declarations[index].body = body.text_range();
            let label = format!(
                "anonymous class ({}@{})",
                class.location.path.display(),
                u32::from(class.location.range.start())
            );
            self.anonymous.labels.insert(index, label.clone());
            self.anonymous.owned.insert(index);
            let framework = [
                "PHPUnit\\Framework\\TestCase",
                "Illuminate\\Routing\\Controller",
                "Illuminate\\Console\\Command",
                "Symfony\\Component\\Console\\Command\\Command",
                "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
            ]
            .iter()
            .any(|base| self.db.is_subclass(&class.fqn, base));
            self.anonymous.classes.push(Physical {
                file,
                index,
                range: identity.range(),
                creation: node
                    .parent()
                    .filter(|n| n.kind().node() == Some(N::NewExpr))
                    .map_or(node.text_range(), |n| n.text_range()),
                framework,
                escapes: node
                    .parent()
                    .and_then(|expression| expression.parent())
                    .is_some_and(|parent| {
                        matches!(
                            parent.kind().node(),
                            Some(N::ReturnStmt | N::Arg | N::ArrayItem)
                        )
                    }),
            });
            for method in &class.methods {
                if method.magic || method.location.path != self.snapshot.files[file].path {
                    continue;
                }
                let member = self.declaration(
                    file,
                    format!("{}::{}", class.fqn, method.name),
                    method.location.clone(),
                    DeclarationRole {
                        class: Some(index),
                        kind: Kind::Method,
                        api: method.visibility != Visibility::Private,
                        entry: false,
                    },
                    root,
                )?;
                self.anonymous_annotation(member, root);
                self.anonymous.owned.insert(member);
                self.anonymous
                    .labels
                    .insert(member, format!("{label}::{}", method.name));
            }
            for property in &class.properties {
                if property.magic || property.location.path != self.snapshot.files[file].path {
                    continue;
                }
                let member = self.declaration(
                    file,
                    format!("{}::${}", class.fqn, property.name),
                    property.location.clone(),
                    DeclarationRole {
                        class: Some(index),
                        kind: Kind::Property,
                        api: property.visibility != Visibility::Private,
                        entry: false,
                    },
                    root,
                )?;
                // Ordinary storage locations include their initializer, unlike
                // the variable token. Never treat the declaration itself as a
                // read of another case-insensitively matching member.
                if let Some(item) = root
                    .covering_element(property.location.range)
                    .ancestors()
                    .find_map(rustphp_syntax::php::ast::PropertyItem::cast)
                {
                    if let Some(variable) = item.variable() {
                        self.anonymous
                            .skip_tokens
                            .insert((file, variable.text_range()));
                    }
                }
                // A promoted property has a full parameter location; owning
                // its declaration must not swallow its whole constructor.
                if let Some(parameter) = root
                    .covering_element(property.location.range)
                    .ancestors()
                    .find(|n| n.kind().node() == Some(N::Param))
                {
                    self.declarations[member].body = parameter.text_range();
                    for token in parameter
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| t.kind().token() == Some(T::Variable))
                    {
                        self.anonymous
                            .skip_tokens
                            .insert((file, token.text_range()));
                    }
                }
                self.anonymous_annotation(member, root);
                self.anonymous.owned.insert(member);
                self.anonymous
                    .labels
                    .insert(member, format!("{label}::${}", property.name));
                self.anonymous.initializers.push((index, member));
            }
            for constant in &class.constants {
                if constant.location.path != self.snapshot.files[file].path {
                    continue;
                }
                let member = self.declaration(
                    file,
                    format!("{}::{}", class.fqn, constant.name),
                    constant.location.clone(),
                    DeclarationRole {
                        class: Some(index),
                        kind: Kind::Constant,
                        api: constant.visibility != Visibility::Private,
                        entry: false,
                    },
                    root,
                )?;
                self.anonymous_annotation(member, root);
                self.anonymous.owned.insert(member);
                self.anonymous
                    .labels
                    .insert(member, format!("{label}::{}", constant.name));
                self.anonymous.initializers.push((index, member));
            }
        }
        Some(())
    }
    fn anonymous_annotation(&mut self, index: usize, root: &PhpSyntaxNode) {
        let declaration = &self.declarations[index];
        let kind = declaration.kind;
        for node in root
            .covering_element(declaration.location.range)
            .ancestors()
        {
            if matches!(
                node.kind().node(),
                Some(
                    N::AnonymousClass
                        | N::ClassDecl
                        | N::TraitDecl
                        | N::InterfaceDecl
                        | N::EnumDecl
                )
            ) {
                break;
            }
            if let Some(doc) = doc_comment(&node) {
                let text = doc.text();
                if text.contains("@api") {
                    self.declarations[index].api = true;
                    self.declarations[index].entry = true;
                }
                if text.contains("@used-by") || text.contains("@test") {
                    self.declarations[index].entry = true;
                }
            }
            if matches!(
                (kind, node.kind().node()),
                (Kind::Method, Some(N::MethodDecl))
                    | (Kind::Property, Some(N::PropertyDecl | N::Param))
                    | (Kind::Constant, Some(N::ClassConstDecl))
            ) {
                break;
            }
        }
    }
    pub(super) fn finish_anonymous_declarations(&mut self) -> Option<()> {
        for index in 0..self.declarations.len() {
            self.tick()?;
            let declaration = &self.declarations[index];
            self.anonymous
                .declarations
                .entry(declaration.location.clone())
                .or_default()
                .push(index);
            if !self.anonymous.owned.contains(&index) {
                self.anonymous
                    .named_members
                    .entry(declaration.name.to_ascii_lowercase())
                    .or_default()
                    .push(index);
                continue;
            }
            // API/annotation/dependency exposure cannot instantiate a local
            // physical declaration. Apply it after removing eager initializer
            // edges, so explicit @api/@used-by fields and __invoke stay honored.
            let deferred = self.roots.remove(&index);
            if let Some(class) = declaration.class {
                // A member candidate cannot instantiate a physical class. Its
                // source NewExpr (or an explicit unknown class exposure) does.
                self.edges[index].remove(&class);
                if declaration.kind == Kind::Property
                    || declaration.kind == Kind::Constant
                    || declaration.name.eq_ignore_ascii_case("__invoke")
                {
                    self.edges[class].remove(&index);
                }
                if deferred {
                    self.edges[class].insert(index);
                }
            }
        }
        Some(())
    }
    pub(super) fn anonymous_creation_edges(
        &mut self,
        file: usize,
        _root: &PhpSyntaxNode,
        top: usize,
    ) -> Option<()> {
        let creations = self
            .anonymous
            .classes
            .iter()
            .filter(|class| class.file == file)
            .map(|class| (class.index, class.creation, class.framework, class.escapes))
            .collect::<Vec<_>>();
        for (class, creation, framework, escapes) in creations {
            self.tick()?;
            let owner = self.owner(file, creation).unwrap_or(top);
            self.edges[owner].insert(class);
            if framework {
                let members = self.class_members[class].clone();
                for member in members {
                    self.tick()?;
                    self.edges[class].insert(member);
                }
            }
            if escapes {
                self.expose_anonymous_instance(class, false)?;
            }
        }
        Some(())
    }
    pub(super) fn finalize_anonymous_initializers(&mut self) -> Option<()> {
        let initializers = self.anonymous.initializers.clone();
        for (class, initializer) in initializers {
            self.tick()?;
            let targets = self.edges[initializer]
                .iter()
                .copied()
                .filter(|target| *target != initializer)
                .collect::<Vec<_>>();
            for target in targets {
                self.tick()?;
                self.edges[class].insert(target);
            }
            if self.opaque.contains(&initializer) {
                self.opaque.insert(class);
            }
            if self.relative_includes.contains(&initializer) {
                self.relative_includes.insert(class);
            }
            if self.include_mutators.contains(&initializer) {
                self.include_mutators.insert(class);
            }
        }
        Some(())
    }
    fn expose_anonymous_instance(&mut self, class: usize, private: bool) -> Option<()> {
        let members = self.class_members[class].clone();
        for member in members {
            self.tick()?;
            if private || self.declarations[member].api {
                self.edges[class].insert(member);
            }
        }
        Some(())
    }
    // Native unit facts are optional precision. Once this bounded cache is
    // full, existing conservative name/dispatch edges remain authoritative.
    fn anonymous_unit(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        node: &PhpSyntaxNode,
    ) -> Option<Arc<query::Unit>> {
        let scope = node
            .ancestors()
            .take_while(|ancestor| {
                ancestor.kind().node() != Some(N::AnonymousClass)
                    || !ancestor
                        .children()
                        .find(|child| child.kind().node() == Some(N::MemberList))
                        .is_some_and(|body| body.text_range().contains_range(node.text_range()))
            })
            .filter_map(FunctionLike::cast)
            .filter(|function| {
                matches!(
                    function,
                    FunctionLike::FunctionDecl(_)
                        | FunctionLike::MethodDecl(_)
                        | FunctionLike::PropertyHook(_)
                )
            })
            .last()
            .map_or(root.text_range(), |function| function.syntax().text_range());
        let key = (file, scope);
        if let Some(unit) = self.anonymous.units.get(&key) {
            return Some(unit.clone());
        }
        if self.anonymous.units.len() >= 256
            || self.anonymous.unavailable.contains(&key)
            || self.token.is_cancelled()
        {
            return None;
        }
        let unit = Arc::new(query::unit_at(
            self.db,
            &self.snapshot.files[file].path,
            root,
            node.text_range().start(),
        ));
        self.steps = self.steps.saturating_add(unit.types.exprs.len());
        self.tick()?;
        if unit.types.exprs.len() > 500_000 {
            self.anonymous.unavailable.insert(key);
            return None;
        }
        self.anonymous.units.insert(key, unit.clone());
        Some(unit)
    }
    fn anonymous_receiver(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        node: &PhpSyntaxNode,
    ) -> Option<PhpType> {
        if node.kind().node() == Some(N::Name) {
            let text = node.text().to_string();
            return Some(match text.to_ascii_lowercase().as_str() {
                "self" | "static" => {
                    query::enclosing_class(self.db, &self.snapshot.files[file].path, node)?
                        .self_type()
                }
                "parent" => PhpType::named(
                    query::enclosing_class(self.db, &self.snapshot.files[file].path, node)?
                        .parent
                        .clone()?,
                ),
                _ => PhpType::named(
                    NameContext::at(root, node.text_range().start()).resolve_class_name(&text),
                ),
            });
        }
        if node.text().to_string().trim() == "$this" {
            // A trait's lexical $this may denote any composing class. Native
            // inference refines captures/returns; unresolved composition falls
            // back to the broad declaration-name graph.
            if let Some(class) =
                query::enclosing_class(self.db, &self.snapshot.files[file].path, node)
            {
                if class.kind != rustphp_semantic::php::model::ClassKind::Trait {
                    return Some(class.self_type());
                }
            }
        }
        if node.kind().node() == Some(N::NewExpr) {
            if let Some(anonymous) = node
                .children()
                .find(|child| child.kind().node() == Some(N::AnonymousClass))
            {
                return self
                    .db
                    .anonymous_type_at(&self.snapshot.files[file].path, anonymous.text_range());
            }
        }
        self.anonymous_unit(file, root, node)?
            .types
            .type_of(node)
            .cloned()
    }
    fn anonymous_member_targets(
        &mut self,
        receiver: &PhpType,
        kind: rustphp_semantic::php::db::MemberKind,
        name: &str,
    ) -> Option<Vec<usize>> {
        let key = (receiver.clone(), kind, name.to_ascii_lowercase());
        if let Some(targets) = self.anonymous.targets.get(&key) {
            return targets.clone();
        }
        let mut result = HashSet::new();
        for ty in receiver
            .members()
            .into_iter()
            .filter(|ty| !matches!(ty, PhpType::Null))
        {
            let (class, exact) = match ty {
                PhpType::AnonymousClass(id) => (self.db.anonymous_class(id)?, true),
                PhpType::Named { fqn, .. } => (self.db.class(fqn)?, false),
                _ => return None,
            };
            if let Some(member) = self.db.member(ty, kind, name) {
                if member.magic {
                    return None;
                }
                if let Some(indices) = self.anonymous.declarations.get(&member.location) {
                    result.extend(indices);
                }
            }
            // Preserve existing conservative named-class edges. Restrict only
            // unrelated anonymous instances, and retain their possible native
            // overrides for a non-exact named receiver.
            if let Some(named) = self.anonymous.named_members.get(&name.to_ascii_lowercase()) {
                result.extend(
                    named
                        .iter()
                        .copied()
                        .filter(|index| self.declarations[*index].kind != Kind::Class),
                );
            }
            if !exact {
                let classes = self
                    .anonymous
                    .classes
                    .iter()
                    .map(|physical| physical.index)
                    .collect::<Vec<_>>();
                for index in classes {
                    self.tick()?;
                    let source = &self.declarations[index].symbol;
                    if self.db.is_subclass(source, &class.fqn) {
                        let ty = self.db.class(source)?.self_type();
                        if let Some(member) = self.db.member(&ty, kind, name) {
                            if let Some(indices) = self.anonymous.declarations.get(&member.location)
                            {
                                result.extend(indices);
                            }
                        }
                    }
                }
            }
        }
        let result = result.into_iter().collect::<Vec<_>>();
        if self.anonymous.targets.len() < 128 && result.len() < 4096 {
            self.anonymous.targets.insert(key, Some(result.clone()));
        }
        Some(result)
    }
    pub(super) fn anonymous_reference(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        token: &PhpSyntaxToken,
    ) -> Option<Reference> {
        self.tick()?;
        if self
            .anonymous
            .skip_tokens
            .contains(&(file, token.text_range()))
        {
            return Some(Reference::Targets(Vec::new()));
        }
        if self.anonymous.classes.is_empty() {
            return Some(Reference::NotHandled);
        }
        let Some(parent) = token.parent() else {
            return Some(Reference::NotHandled);
        };
        let Some(access) = parent.parent() else {
            return Some(Reference::NotHandled);
        };
        if access.kind().node() == Some(N::Arg) {
            if let Some(call) = access.parent().and_then(|list| list.parent()) {
                if call.kind().node() == Some(N::AnonymousClass) {
                    if let Some(receiver) = self
                        .db
                        .anonymous_type_at(&self.snapshot.files[file].path, call.text_range())
                    {
                        return Some(
                            self.anonymous_member_targets(
                                &receiver,
                                rustphp_semantic::php::db::MemberKind::Method,
                                "__construct",
                            )
                            .map_or(Reference::NotHandled, Reference::Targets),
                        );
                    }
                }
            }
        }
        if parent.kind().node() == Some(N::Literal) {
            if let Some(array) = parent
                .parent()
                .and_then(|item| item.parent())
                .and_then(ast::ArrayExpr::cast)
            {
                if callback_context(self.db, root, array.syntax()) {
                    if let Some(targets) = self.anonymous_array_callable(file, root, &array) {
                        return Some(Reference::Targets(targets));
                    }
                }
            }
        }
        let member_kind = match access.kind().node() {
            Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall) => {
                rustphp_semantic::php::db::MemberKind::Method
            }
            Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch) => {
                rustphp_semantic::php::db::MemberKind::Property
            }
            Some(N::ClassConstFetch) => rustphp_semantic::php::db::MemberKind::Constant,
            _ => return Some(Reference::NotHandled),
        };
        if !matches!(parent.kind().node(), Some(N::Identifier | N::Variable)) {
            return Some(Reference::NotHandled);
        }
        let Some(object) = access.first_child() else {
            return Some(Reference::NotHandled);
        };
        if object == parent {
            return Some(Reference::NotHandled);
        }
        let Some(receiver) = self.anonymous_receiver(file, root, &object) else {
            return Some(Reference::NotHandled);
        };
        let name = token.text().trim_start_matches('$');
        Some(
            self.anonymous_member_targets(&receiver, member_kind, name)
                .map_or(Reference::NotHandled, Reference::Targets),
        )
    }
    fn anonymous_array_callable(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        array: &ast::ArrayExpr,
    ) -> Option<Vec<usize>> {
        let items = array.items().collect::<Vec<_>>();
        if items.len() != 2
            || items
                .iter()
                .any(|item| item.key().is_some() || item.is_spread())
        {
            return None;
        }
        let object = items[0].value()?;
        let receiver = self.anonymous_receiver(file, root, object.syntax())?;
        let method = match rustphp_semantic::php::model::literal_type(&items[1].value()?) {
            PhpType::StringLiteral(name) => name,
            _ => return None,
        };
        self.anonymous_member_targets(
            &receiver,
            rustphp_semantic::php::db::MemberKind::Method,
            &method,
        )
    }

    pub(super) fn anonymous_dispatch(
        &mut self,
        file: usize,
        root: &PhpSyntaxNode,
        node: &PhpSyntaxNode,
        owner: usize,
    ) -> Option<bool> {
        self.tick()?;
        if self.anonymous.classes.is_empty() {
            return Some(false);
        }
        if let Some(call) = ast::FuncCall::cast(node.clone()) {
            if call.name().is_none() {
                if let Some(callee) = call.callee() {
                    let mut expression = callee.clone();
                    for _ in 0..8 {
                        if expression.kind().node() != Some(N::ParenExpr) {
                            break;
                        }
                        let Some(child) = expression.children().find_map(ast::Expr::cast) else {
                            break;
                        };
                        expression = child.syntax().clone();
                    }
                    if let Some(array) = ast::ArrayExpr::cast(expression) {
                        if let Some(targets) = self.anonymous_array_callable(file, root, &array) {
                            for target in targets {
                                self.edges[owner].insert(target);
                            }
                            return Some(true);
                        }
                    }
                    if let Some(receiver) = self.anonymous_receiver(file, root, &callee) {
                        if let Some(targets) = self.anonymous_member_targets(
                            &receiver,
                            rustphp_semantic::php::db::MemberKind::Method,
                            "__invoke",
                        ) {
                            for target in targets {
                                self.edges[owner].insert(target);
                            }
                            return Some(true);
                        }
                    }
                }
            }
        }
        if matches!(
            node.kind().node(),
            Some(N::PropertyFetch | N::NullsafePropertyFetch)
        ) && node
            .children()
            .all(|child| child.kind().node() != Some(N::Identifier))
        {
            if let Some(object) = node.first_child() {
                let receiver = self.anonymous_receiver(file, root, &object);
                let scope = receiver.as_ref().and_then(|ty| match ty {
                    PhpType::AnonymousClass(id) => {
                        self.db.anonymous_class(id).map(|class| class.fqn.clone())
                    }
                    PhpType::Named { fqn, .. } => Some(fqn.clone()),
                    _ => None,
                });
                self.expose(owner, scope.as_deref(), 1)?;
            }
        }
        if let Some(assignment) = ast::AssignExpr::cast(node.clone()) {
            if assignment.target().is_some_and(|target| {
                matches!(
                    target.syntax().kind().node(),
                    Some(N::PropertyFetch | N::StaticPropertyFetch | N::ArrayDimFetch)
                )
            }) {
                if let Some(value) = assignment.value() {
                    if let Some(ty) = self.anonymous_receiver(file, root, value.syntax()) {
                        self.expose_anonymous_type(&ty, 0)?;
                    }
                }
            }
        }
        if matches!(node.kind().node(), Some(N::ReturnStmt | N::Arg)) {
            if let Some(expression) = node.children().find_map(ast::Expr::cast) {
                if node.kind().node() == Some(N::Arg)
                    && callback_context(self.db, root, expression.syntax())
                {
                    if let Some(array) = ast::ArrayExpr::cast(expression.syntax().clone()) {
                        if let Some(targets) = self.anonymous_array_callable(file, root, &array) {
                            for target in targets {
                                self.edges[owner].insert(target);
                            }
                            return Some(false);
                        }
                    } else if let Some(receiver) =
                        self.anonymous_receiver(file, root, expression.syntax())
                    {
                        if let Some(targets) = self.anonymous_member_targets(
                            &receiver,
                            rustphp_semantic::php::db::MemberKind::Method,
                            "__invoke",
                        ) {
                            for target in targets {
                                self.edges[owner].insert(target);
                            }
                            return Some(false);
                        }
                    }
                }
                if let Some(receiver) = self.anonymous_receiver(file, root, expression.syntax()) {
                    self.expose_anonymous_type(&receiver, 0)?;
                }
            }
        }
        Some(false)
    }
    fn expose_anonymous_type(&mut self, ty: &PhpType, depth: usize) -> Option<()> {
        if depth > 16 {
            return Some(());
        }
        self.tick()?;
        if let PhpType::AnonymousClass(identity) = ty {
            let index = self
                .anonymous
                .classes
                .iter()
                .find(|class| {
                    self.declarations[class.index].location.path == identity.path()
                        && class.range == identity.range()
                })
                .map(|class| class.index);
            if let Some(index) = index {
                self.expose_anonymous_instance(index, true)?;
            }
        } else {
            match ty {
                PhpType::Union(items) | PhpType::Intersection(items) => {
                    for item in items {
                        self.expose_anonymous_type(item, depth + 1)?;
                    }
                }
                PhpType::Array { value, .. } => self.expose_anonymous_type(value, depth + 1)?,
                PhpType::Shape(fields) => {
                    for (_, ty, _) in fields {
                        self.expose_anonymous_type(ty, depth + 1)?;
                    }
                }
                PhpType::Collection(facts) => {
                    self.expose_anonymous_type(&facts.array, depth + 1)?
                }
                _ => {}
            }
        }
        Some(())
    }
}

fn callback_context(db: &PhpDb, root: &PhpSyntaxNode, array: &PhpSyntaxNode) -> bool {
    let mut node = array.clone();
    for _ in 0..8 {
        let Some(parent) = node.parent() else {
            return false;
        };
        if parent.kind().node() != Some(N::ParenExpr) {
            break;
        }
        node = parent;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind().node() == Some(N::FuncCall) && parent.first_child().as_ref() == Some(&node) {
        return true;
    }
    let Some(argument) = ast::Arg::cast(parent) else {
        return false;
    };
    let Some(list) = argument.syntax().parent() else {
        return false;
    };
    let Some(call) = list.parent() else {
        return false;
    };
    let position = list
        .children()
        .filter_map(ast::Arg::cast)
        .position(|arg| arg.syntax() == argument.syntax());
    if let Some(call) = ast::StaticCall::cast(call.clone()) {
        return position == Some(0)
            && call
                .name()
                .is_some_and(|name| name.text().eq_ignore_ascii_case("fromCallable"))
            && call.class().is_some_and(|class| {
                NameContext::at(root, class.text_range().start())
                    .resolve_class_name(&class.text().to_string())
                    .eq_ignore_ascii_case("Closure")
            });
    }
    let Some(call) = ast::FuncCall::cast(call) else {
        return false;
    };
    let Some(name) = call.name() else {
        return false;
    };
    let names = NameContext::at(root, call.syntax().text_range().start());
    let candidates = names.resolve_function_or_constant(&name.text(), NameRole::Function);
    if db.first_function(&candidates).is_some() {
        return false;
    }
    let Some(name) = candidates.last() else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "call_user_func"
        | "call_user_func_array"
        | "forward_static_call"
        | "array_map"
        | "register_shutdown_function" => position == Some(0),
        "array_filter" | "usort" | "uasort" | "uksort" => position == Some(1),
        _ => false,
    }
}
