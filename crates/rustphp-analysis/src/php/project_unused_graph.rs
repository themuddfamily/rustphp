#[path = "project_unused_anonymous.rs"]
mod anonymous;
use super::*;
use rustphp_semantic::php::{
    model::{Location, Visibility},
    names::{NameContext, NameRole},
};
#[derive(Clone)]
struct Declaration {
    symbol: String,
    name: String,
    location: Location,
    body: TextRange,
    doc: Option<TextRange>,
    file: usize,
    class: Option<usize>,
    kind: Kind,
    api: bool,
    entry: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Class,
    Function,
    Method,
    Property,
    Constant,
}
/// Graph classification and reachability policy, separate from source identity.
struct DeclarationRole {
    class: Option<usize>,
    kind: Kind,
    api: bool,
    entry: bool,
}

pub(super) struct Graph<'a> {
    snapshot: &'a Snapshot,
    token: &'a CancellationToken,
    db: &'a PhpDb,
    declarations: Vec<Declaration>,
    edges: Vec<HashSet<usize>>,
    class_members: Vec<Vec<usize>>,
    roots: HashSet<usize>,
    opaque: HashSet<usize>,
    anonymous: anonymous::State,
    source_paths: HashSet<PathBuf>,
    paths: super::paths::Rules<'a>,
    relative_includes: HashSet<usize>,
    include_mutators: HashSet<usize>,
    exposures: HashMap<String, usize>,
    steps: usize,
    segments: Vec<Vec<(TextRange, usize)>>,
    pub(super) failure: UnavailableReason,
}
impl<'a> Graph<'a> {
    pub(super) fn new(snapshot: &'a Snapshot, token: &'a CancellationToken, db: &'a PhpDb) -> Self {
        Self {
            snapshot,
            token,
            db,
            declarations: Vec::new(),
            edges: Vec::new(),
            class_members: Vec::new(),
            roots: HashSet::new(),
            opaque: HashSet::new(),
            anonymous: anonymous::State::default(),
            paths: super::paths::Rules::new(snapshot).expect("validated source identities"),
            source_paths: snapshot
                .files
                .iter()
                .map(|file| file.path.clone())
                .collect(),
            relative_includes: HashSet::new(),
            include_mutators: HashSet::new(),
            exposures: HashMap::new(),
            steps: 0,
            segments: Vec::new(),
            failure: UnavailableReason::InvalidSnapshot,
        }
    }
    fn tick(&mut self) -> Option<()> {
        self.steps += 1;
        if self.token.is_cancelled() {
            self.failure = UnavailableReason::Cancelled;
            None
        } else if self.steps > self.snapshot.limits.max_steps {
            self.failure = UnavailableReason::Budget;
            None
        } else {
            Some(())
        }
    }
    fn declaration(
        &mut self,
        file: usize,
        symbol: String,
        location: Location,
        role: DeclarationRole,
        root: &PhpSyntaxNode,
    ) -> Option<usize> {
        let DeclarationRole {
            class,
            kind,
            api,
            entry,
        } = role;
        if self.declarations.len() >= self.snapshot.limits.max_declarations {
            self.failure = UnavailableReason::Budget;
            return None;
        }
        let node = root
            .covering_element(location.range)
            .ancestors()
            .find(|node| {
                matches!(
                    node.kind().node(),
                    Some(
                        N::ClassDecl
                            | N::AnonymousClass
                            | N::InterfaceDecl
                            | N::TraitDecl
                            | N::EnumDecl
                            | N::FunctionDecl
                            | N::MethodDecl
                            | N::PropertyItem
                            | N::ConstItem
                            | N::EnumCase
                    )
                )
            })?;
        let comment = doc_comment(&node);
        let api = api || comment.as_ref().is_some_and(|d| d.text().contains("@api"));
        let entry = entry
            || comment.as_ref().is_some_and(|d| {
                d.text().contains("@api")
                    || d.text().contains("@test")
                    || d.text().contains("@used-by")
            });
        let name = symbol
            .rsplit(['\\', ':'])
            .next()
            .unwrap_or(&symbol)
            .trim_start_matches('$')
            .to_string();
        let index = self.declarations.len();
        self.declarations.push(Declaration {
            symbol,
            name,
            location,
            body: node.text_range(),
            doc: comment.map(|d| d.text_range()),
            file,
            class,
            kind,
            api,
            entry,
        });
        Some(index)
    }
    pub(super) fn build(&mut self) -> Option<()> {
        for (file, input) in self.snapshot.files.iter().enumerate() {
            self.tick()?;
            let parsed = self.db.parse(&input.path)?;
            if !parsed.errors().is_empty() {
                self.failure = UnavailableReason::ParseErrors;
                return None;
            }
            let root = parsed.syntax_node();
            let model = self.db.file_model(&input.path)?;
            for class in &model.classes {
                self.tick()?;
                let framework = [
                    "PHPUnit\\Framework\\TestCase",
                    "Illuminate\\Routing\\Controller",
                    "Illuminate\\Console\\Command",
                    "Symfony\\Component\\Console\\Command\\Command",
                    "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
                ]
                .iter()
                .any(|base| {
                    class.fqn.eq_ignore_ascii_case(base) || self.db.is_subclass(&class.fqn, base)
                });
                let conventional = class.name.ends_with("Controller")
                    || class.name.ends_with("Command")
                    || class.name.ends_with("Test")
                    || class.name.ends_with("TestCase");
                let node = root
                    .covering_element(class.location.range)
                    .ancestors()
                    .find(|n| {
                        matches!(
                            n.kind().node(),
                            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
                        )
                    })?;
                let attributes = node
                    .children()
                    .filter(|n| n.kind().node() == Some(N::AttributeGroup))
                    .map(|n| n.text().to_string())
                    .collect::<String>();
                let framework = framework
                    || conventional
                    || attributes.contains("AsCommand")
                    || attributes.contains("Route(");
                let owner = self.declaration(
                    file,
                    class.fqn.clone(),
                    class.location.clone(),
                    DeclarationRole {
                        class: None,
                        kind: Kind::Class,
                        api: true,
                        entry: framework,
                    },
                    &root,
                )?;
                for method in &class.methods {
                    if method.magic || method.location.path != input.path {
                        continue;
                    }
                    self.declaration(
                        file,
                        format!("{}::{}", class.fqn, method.name),
                        method.location.clone(),
                        DeclarationRole {
                            class: Some(owner),
                            kind: Kind::Method,
                            api: method.visibility != Visibility::Private,
                            entry: framework,
                        },
                        &root,
                    )?;
                }
                for property in &class.properties {
                    if property.magic
                        || property.location.path != input.path
                        || property.location.range.is_empty()
                    {
                        continue;
                    }
                    // Promoted parameters are executable constructor inputs,
                    // not independently removable field declarations.
                    if root
                        .covering_element(property.location.range)
                        .ancestors()
                        .any(|n| n.kind().node() == Some(N::Param))
                    {
                        continue;
                    }
                    self.declaration(
                        file,
                        format!("{}::${}", class.fqn, property.name),
                        property.location.clone(),
                        DeclarationRole {
                            class: Some(owner),
                            kind: Kind::Property,
                            api: property.visibility != Visibility::Private,
                            entry: framework,
                        },
                        &root,
                    )?;
                }
                for constant in &class.constants {
                    if constant.location.path != input.path {
                        continue;
                    }
                    self.declaration(
                        file,
                        format!("{}::{}", class.fqn, constant.name),
                        constant.location.clone(),
                        DeclarationRole {
                            class: Some(owner),
                            kind: Kind::Constant,
                            api: constant.visibility != Visibility::Private,
                            entry: framework,
                        },
                        &root,
                    )?;
                }
            }
            self.add_anonymous_declarations(file, &root, &model)?;
            for function in &model.functions {
                self.declaration(
                    file,
                    function.fqn.clone(),
                    function.location.clone(),
                    DeclarationRole {
                        class: None,
                        kind: Kind::Function,
                        api: true,
                        entry: false,
                    },
                    &root,
                )?;
            }
            for constant in &model.constants {
                self.declaration(
                    file,
                    constant.fqn.clone(),
                    constant.location.clone(),
                    DeclarationRole {
                        class: None,
                        kind: Kind::Constant,
                        api: true,
                        entry: false,
                    },
                    &root,
                )?;
            }
        }
        let count = self.declarations.len();
        self.edges = vec![HashSet::new(); count + self.snapshot.files.len()];
        self.class_members = vec![Vec::new(); count];
        let mut lookup: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, decl) in self.declarations.iter().enumerate() {
            if decl.kind != Kind::Class || self.external_symbol_allowed(index) {
                lookup
                    .entry(decl.name.to_ascii_lowercase())
                    .or_default()
                    .push(index);
            }
            if self.external_symbol_allowed(index) {
                lookup
                    .entry(decl.symbol.trim_start_matches('\\').to_ascii_lowercase())
                    .or_default()
                    .push(index);
            }
            if let Some(class) = decl.class {
                self.class_members[class].push(index);
                self.edges[index].insert(class);
                // Initializers and runtime magic contracts are reached with
                // the class; ordinary methods require a reachable call edge.
                if decl.kind == Kind::Property
                    || decl.kind == Kind::Constant
                    || decl.name.starts_with("__")
                {
                    self.edges[class].insert(index);
                }
            }
            if decl.entry
                || (!self.snapshot.policy.closed_world && decl.api)
                || self.snapshot.files[decl.file].origin == Origin::Dependency
            {
                self.roots.insert(index);
            }
        }
        let entries = self
            .snapshot
            .policy
            .explicit_entries
            .iter()
            .chain(&self.snapshot.policy.externally_exposed)
            .cloned()
            .collect::<Vec<_>>();
        for entry in &entries {
            let name = entry.trim_start_matches('\\').to_ascii_lowercase();
            if let Some(prefix) = name.strip_suffix('*') {
                let targets = self
                    .declarations
                    .iter()
                    .enumerate()
                    .filter(|(index, d)| {
                        self.external_symbol_allowed(*index)
                            && d.symbol.to_ascii_lowercase().starts_with(prefix)
                    })
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                for index in targets {
                    self.tick()?;
                    self.root_entry(index)?;
                }
            } else if let Some(found) = lookup.get(&name) {
                for &index in found {
                    if self.external_symbol_allowed(index) {
                        self.root_entry(index)?;
                    }
                }
            }
        }
        for reference in &self.snapshot.external_references {
            self.tick()?;
            for word in words(reference) {
                if let Some(targets) = lookup.get(&word) {
                    for &target in targets {
                        if self.external_symbol_allowed(target) {
                            self.root_entry(target)?;
                        }
                    }
                }
            }
        }
        // A selected controller/test/API class can expose all its members,
        // including lifecycle methods invoked by frameworks or dependencies.
        let entry_classes = self
            .declarations
            .iter()
            .enumerate()
            .filter(|(_, d)| d.kind == Kind::Class && d.entry)
            .map(|(i, _)| i)
            .collect::<HashSet<_>>();
        for (index, decl) in self.declarations.iter().enumerate() {
            if decl.class.is_some_and(|c| entry_classes.contains(&c)) {
                self.roots.insert(index);
            }
        }
        self.finish_anonymous_declarations()?;
        self.build_segments()?;
        let declaration_names = self
            .declarations
            .iter()
            .map(|d| (d.file, d.location.range))
            .collect::<HashSet<_>>();
        for (file, input) in self.snapshot.files.iter().enumerate() {
            self.tick()?;
            let root = self.db.parse(&input.path)?.syntax_node();
            let top = count + file;
            self.roots.insert(top);
            self.anonymous_creation_edges(file, &root, top)?;
            for element in root.descendants_with_tokens() {
                self.tick()?;
                let Some(token) = element.into_token() else {
                    continue;
                };
                let Some(kind) = token.kind().token() else {
                    continue;
                };
                let owner = self.owner(file, token.text_range()).unwrap_or(top);
                if kind == T::Eval {
                    self.opaque.insert(owner);
                }
                if token
                    .parent_ancestors()
                    .any(|n| n.kind().node() == Some(N::UseDecl))
                {
                    continue;
                }
                if declaration_names.contains(&(file, token.text_range())) {
                    continue;
                }
                if !matches!(
                    kind,
                    T::String
                        | T::Variable
                        | T::NameQualified
                        | T::NameFullyQualified
                        | T::NameRelative
                        | T::ConstantEncapsedString
                        | T::EncapsedAndWhitespace
                        | T::DocComment
                ) {
                    continue;
                }
                if let anonymous::Reference::Targets(targets) =
                    self.anonymous_reference(file, &root, &token)?
                {
                    for target in targets {
                        self.tick()?;
                        self.edges[owner].insert(target);
                    }
                    continue;
                }
                for word in words(token.text()) {
                    if let Some(targets) = lookup.get(&word) {
                        for &target in targets {
                            self.tick()?;
                            self.edges[owner].insert(target);
                            if matches!(kind, T::ConstantEncapsedString | T::EncapsedAndWhitespace)
                                && self.declarations[target].kind == Kind::Class
                            {
                                for position in 0..self.class_members[target].len() {
                                    self.tick()?;
                                    self.edges[owner].insert(self.class_members[target][position]);
                                }
                            }
                        }
                    }
                }
            }
            for node in root.descendants() {
                self.tick()?;
                let owner = self.owner(file, node.text_range()).unwrap_or(top);
                let anonymous_handled = self.anonymous_dispatch(file, &root, &node, owner)?;
                if node.kind().node() == Some(N::IncludeExpr) {
                    let value = node
                        .children()
                        .find_map(ast::Expr::cast)
                        .and_then(|expr| include_value(expr.syntax(), &input.path, 0));
                    let mut found = false;
                    if let Some(value) = value {
                        let path = PathBuf::from(&value);
                        if path.is_absolute() || value.starts_with("phar://") {
                            found = self.captured_path(path)?;
                        } else if !value.is_empty()
                            && !value.contains('\0')
                            && !value.contains("://")
                        {
                            self.relative_includes.insert(owner);
                            // Explicit ./../ paths bypass include_path and need
                            // a proven runtime CWD, which this snapshot does not
                            // invent. Bare paths union every declared candidate.
                            if !value.starts_with("./")
                                && !value.starts_with("../")
                                && !value.starts_with(".\\")
                                && !value.starts_with("..\\")
                            {
                                let mut roots = self.snapshot.include_paths.clone();
                                if let Some(parent) = input.path.parent() {
                                    roots.push(parent.into());
                                }
                                for directory in roots {
                                    self.tick()?;
                                    found |= self.captured_path(directory.join(&path))?;
                                }
                            }
                        }
                    }
                    if !found {
                        self.opaque.insert(owner);
                    }
                }
                if let Some(name) = ast::Name::cast(node.clone()) {
                    if !node
                        .ancestors()
                        .any(|n| n.kind().node() == Some(N::UseDecl))
                    {
                        let names = NameContext::at(&root, node.text_range().start());
                        let text = name.text();
                        let mut candidates =
                            names.resolve_function_or_constant(&text, NameRole::Function);
                        candidates
                            .extend(names.resolve_function_or_constant(&text, NameRole::Constant));
                        candidates.push(names.resolve_class_name(&text));
                        for candidate in candidates {
                            if let Some(targets) = lookup.get(&candidate.to_ascii_lowercase()) {
                                for &target in targets {
                                    self.tick()?;
                                    self.edges[owner].insert(target);
                                }
                            }
                        }
                    }
                }
                if let Some(fetch) = ast::ClassConstFetch::cast(node.clone()) {
                    if fetch
                        .name()
                        .is_some_and(|n| n.text().eq_ignore_ascii_case("class"))
                    {
                        if let Some(class) = fetch.class().and_then(ast::Name::cast) {
                            let names = NameContext::at(&root, node.text_range().start());
                            if let Some(targets) = lookup
                                .get(&names.resolve_class_name(&class.text()).to_ascii_lowercase())
                            {
                                for &target in targets {
                                    for position in 0..self.class_members[target].len() {
                                        self.tick()?;
                                        self.edges[owner]
                                            .insert(self.class_members[target][position]);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(call) = ast::FuncCall::cast(node.clone()) {
                    if (!anonymous_handled && call.name().is_none())
                        || include_context_mutator(&call, &root)
                    {
                        self.include_mutators.insert(owner);
                    }
                    if !anonymous_handled && call.name().is_none() {
                        self.expose(owner, None, 0)?;
                        if let Some(scope) = self.class_scope(owner) {
                            self.expose(owner, Some(&scope), 1)?;
                        }
                    }
                    if call.name().is_some_and(|n| {
                        matches!(
                            n.text()
                                .trim_start_matches('\\')
                                .to_ascii_lowercase()
                                .as_str(),
                            "call_user_func"
                                | "call_user_func_array"
                                | "forward_static_call"
                                | "class_exists"
                                | "method_exists"
                                | "constant"
                                | "unserialize"
                        )
                    }) {
                        let literal = call
                            .args()
                            .and_then(|args| args.args().next())
                            .and_then(|arg| arg.value())
                            .is_some_and(|v| {
                                v.syntax().first_token().is_some_and(|t| {
                                    t.kind().token() == Some(T::ConstantEncapsedString)
                                })
                            });
                        if !literal {
                            let name = call
                                .name()
                                .map(|n| n.text().to_ascii_lowercase())
                                .unwrap_or_default();
                            let group = if name.ends_with("constant") {
                                2
                            } else if name.ends_with("class_exists")
                                || name.ends_with("method_exists")
                                || name.ends_with("unserialize")
                            {
                                1
                            } else {
                                0
                            };
                            self.expose(owner, None, group)?;
                            if group == 0 {
                                if let Some(scope) = self.class_scope(owner) {
                                    self.expose(owner, Some(&scope), 1)?;
                                }
                            }
                        }
                    }
                }
                if let Some(call) = ast::MethodCall::cast(node.clone()) {
                    if call.name().is_none() {
                        let scope = if call.object().is_some_and(|o| o.text() == "$this") {
                            self.class_scope(owner)
                        } else {
                            None
                        };
                        self.expose(owner, scope.as_deref(), 1)?;
                    }
                }
                if let Some(call) = ast::StaticCall::cast(node.clone()) {
                    if call.name().is_none() || call.class().and_then(ast::Name::cast).is_none() {
                        let scope = call.class().and_then(ast::Name::cast).and_then(|name| {
                            let text = name.text();
                            if matches!(
                                text.to_ascii_lowercase().as_str(),
                                "self" | "static" | "parent"
                            ) {
                                self.class_scope(owner)
                            } else {
                                Some(
                                    NameContext::at(&root, node.text_range().start())
                                        .resolve_class_name(&text),
                                )
                            }
                        });
                        self.expose(owner, scope.as_deref(), 1)?;
                    }
                }
                if let Some(new) = ast::NewExpr::cast(node.clone()) {
                    // A physical anonymous class is not dynamic class-name
                    // dispatch: its creation/member edges are already captured
                    // by anonymous_creation_edges and anonymous_dispatch.
                    if new.class().is_none_or(|class| {
                        !matches!(class.kind().node(), Some(N::Name | N::AnonymousClass))
                    }) {
                        self.expose(owner, None, 1)?;
                    }
                    if new.class().is_some_and(|n| {
                        n.text()
                            .to_string()
                            .to_ascii_lowercase()
                            .contains("reflection")
                    }) {
                        let literal = new
                            .args()
                            .and_then(|args| args.args().next())
                            .and_then(|arg| arg.value())
                            .is_some_and(|v| {
                                v.syntax().first_token().is_some_and(|t| {
                                    t.kind().token() == Some(T::ConstantEncapsedString)
                                }) || v.text().ends_with("::class")
                            });
                        if !literal {
                            let function = new
                                .class()
                                .map(|n| {
                                    n.text()
                                        .to_string()
                                        .to_ascii_lowercase()
                                        .contains("reflectionfunction")
                                })
                                .unwrap_or(false);
                            self.expose(owner, None, if function { 0 } else { 1 })?;
                        }
                    }
                }
            }
        }
        // Global constant initializers execute when a file is loaded even if
        // the resulting constant is never subsequently read.
        for (index, decl) in self.declarations.iter().enumerate() {
            if decl.kind == Kind::Constant && decl.class.is_none() {
                let initializers = self.edges[index].iter().copied().collect::<Vec<_>>();
                self.edges[count + decl.file].extend(initializers);
                if self.opaque.contains(&index) {
                    self.opaque.insert(count + decl.file);
                }
            }
        }
        self.finalize_anonymous_initializers()?;
        Some(())
    }
    fn class_scope(&self, owner: usize) -> Option<String> {
        let declaration = self.declarations.get(owner)?;
        let class = if declaration.kind == Kind::Class {
            owner
        } else {
            declaration.class?
        };
        Some(self.declarations[class].symbol.clone())
    }
    // Unknown dispatch retains its possible target set, without treating a
    // vendor callback dispatcher as arbitrary code creation. Shared virtual
    // nodes avoid O(dynamic calls * declarations) edges and repeated scans.
    fn expose(&mut self, owner: usize, scope: Option<&str>, group: u8) -> Option<()> {
        let key = format!("{group}:{}", scope.unwrap_or("*").to_ascii_lowercase());
        if let Some(&target) = self.exposures.get(&key) {
            self.edges[owner].insert(target);
            return Some(());
        }
        let mut classes = HashSet::new();
        if let Some(scope) = scope {
            for index in 0..self.declarations.len() {
                self.tick()?;
                let decl = &self.declarations[index];
                if decl.kind == Kind::Class
                    && (decl.symbol.eq_ignore_ascii_case(scope)
                        || self.db.is_subclass(&decl.symbol, scope)
                        || self.db.is_subclass(scope, &decl.symbol))
                {
                    classes.insert(index);
                }
            }
        }
        let mut targets = HashSet::new();
        for index in 0..self.declarations.len() {
            self.tick()?;
            let decl = &self.declarations[index];
            let keep = if scope.is_some() {
                classes.contains(&index) || decl.class.is_some_and(|c| classes.contains(&c))
            } else {
                match group {
                    0 => decl.kind == Kind::Function || (decl.kind == Kind::Method && decl.api),
                    1 => decl.kind == Kind::Class || decl.class.is_some(),
                    _ => decl.kind == Kind::Constant,
                }
            };
            if keep {
                targets.insert(index);
            }
        }
        let target = self.edges.len();
        self.edges.push(targets);
        self.exposures.insert(key, target);
        self.edges[owner].insert(target);
        Some(())
    }
    fn root_entry(&mut self, index: usize) -> Option<()> {
        self.tick()?;
        self.roots.insert(index);
        for position in 0..self.class_members[index].len() {
            self.tick()?;
            self.roots.insert(self.class_members[index][position]);
        }
        Some(())
    }
    fn build_segments(&mut self) -> Option<()> {
        self.segments = vec![Vec::new(); self.snapshot.files.len()];
        let mut files = vec![Vec::new(); self.snapshot.files.len()];
        for (index, decl) in self.declarations.iter().enumerate() {
            for range in std::iter::once(decl.body).chain(decl.doc) {
                let start = u32::from(range.start());
                let end = u32::from(range.end());
                files[decl.file].push((start, true, end - start, index, start));
                files[decl.file].push((end, false, end - start, index, start));
            }
        }
        for (file, mut events) in files.into_iter().enumerate() {
            events.sort_unstable();
            let mut active = std::collections::BTreeSet::new();
            let mut cursor = 0;
            while cursor < events.len() {
                self.tick()?;
                let position = events[cursor].0;
                while cursor < events.len() && events[cursor].0 == position {
                    let (_, begin, length, index, start) = events[cursor];
                    if begin {
                        active.insert((length, index, start));
                    } else {
                        active.remove(&(length, index, start));
                    }
                    cursor += 1;
                }
                if let (Some((_, index, _)), Some(next)) = (active.first(), events.get(cursor)) {
                    if next.0 > position {
                        self.segments[file]
                            .push((TextRange::new(position.into(), next.0.into()), *index));
                    }
                }
            }
        }
        Some(())
    }
    fn captured_path(&mut self, path: PathBuf) -> Option<bool> {
        let Some(path) = self.paths.normalize(&path) else {
            return Some(false);
        };
        let mut pending = VecDeque::from([path]);
        let mut seen = HashSet::new();
        let mut found = false;
        while let Some(path) = pending.pop_front() {
            self.tick()?;
            if !seen.insert(path.clone()) {
                continue;
            }
            if seen.len() > 4096 {
                self.failure = UnavailableReason::Budget;
                return None;
            }
            found |= self.source_paths.contains(&path);
            for alias in 0..self.snapshot.path_aliases.len() {
                self.tick()?;
                let (from, to) = &self.snapshot.path_aliases[alias];
                if let Some(resolved) = self.paths.rewrite(&path, from, to) {
                    if !seen.contains(&resolved) {
                        pending.push_back(resolved);
                    }
                }
            }
        }
        Some(found)
    }
    fn owner(&self, file: usize, range: TextRange) -> Option<usize> {
        let segments = self.segments.get(file)?;
        let position = segments.partition_point(|(span, _)| span.start() <= range.start());
        let (span, owner) = segments.get(position.checked_sub(1)?)?;
        span.contains(range.start()).then_some(*owner)
    }
    pub(super) fn findings(&mut self) -> Option<Vec<(PathBuf, Problem)>> {
        let mut reachable = HashSet::new();
        let mut queue = VecDeque::from_iter(self.roots.iter().copied());
        while let Some(index) = queue.pop_front() {
            self.tick()?;
            if !reachable.insert(index) {
                continue;
            }
            if self.opaque.contains(&index) {
                self.failure = UnavailableReason::DynamicExposure;
                return None;
            }
            queue.extend(self.edges[index].iter().copied());
        }
        if self
            .relative_includes
            .iter()
            .any(|owner| reachable.contains(owner))
            && self
                .include_mutators
                .iter()
                .any(|owner| reachable.contains(owner))
        {
            self.failure = UnavailableReason::DynamicExposure;
            return None;
        }
        let mut problems = Vec::new();
        for (index, decl) in self.declarations.iter().enumerate() {
            if reachable.contains(&index)
                || self.snapshot.files[decl.file].origin != Origin::Project
                || decl.class.is_some_and(|class| !reachable.contains(&class))
            {
                continue;
            }
            problems.push((
                decl.location.path.clone(),
                Problem {
                    diagnostic: Diagnostic::new(
                        decl.location.range,
                        Severity::WeakWarning,
                        ID,
                        format!(
                            "Declaration '{}' is unreachable from known project entry points",
                            self.display_symbol(index)
                        ),
                    ),
                    fixes: Vec::new(),
                },
            ));
        }
        problems.sort_by(|a, b| {
            a.0.cmp(&b.0).then(
                a.1.diagnostic
                    .range
                    .start()
                    .cmp(&b.1.diagnostic.range.start()),
            )
        });
        Some(problems)
    }
}
fn words(text: &str) -> Vec<String> {
    let normalized = text.replace("\\\\", "\\").replace("::", "\\");
    normalized
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\' || c == '$'))
        .filter(|s| !s.is_empty())
        .flat_map(|s| {
            let name = s.trim_start_matches(['\\', '$']).to_ascii_lowercase();
            let short = name
                .rsplit('\\')
                .next()
                .unwrap_or(&name)
                .trim_start_matches('$')
                .to_string();
            [name, short]
        })
        .collect()
}

// PHP include semantics: https://www.php.net/manual/en/function.include.php
// Explicit ./../ bypass include_path. No filesystem calls are permitted here.
fn include_value(node: &PhpSyntaxNode, file: &std::path::Path, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    match node.text().to_string().trim() {
        "__DIR__" => return file.parent().map(|p| p.to_string_lossy().into_owned()),
        "__FILE__" => return Some(file.to_string_lossy().into_owned()),
        _ => {}
    }
    if let Some(binary) = ast::BinaryExpr::cast(node.clone()) {
        if binary.op()?.text() != "." {
            return None;
        }
        let mut left = include_value(binary.lhs()?.syntax(), file, depth + 1)?;
        left.push_str(&include_value(binary.rhs()?.syntax(), file, depth + 1)?);
        return (left.len() <= 4096).then_some(left);
    }
    if node.kind().node() == Some(N::ParenExpr) {
        return include_value(
            node.children().find_map(ast::Expr::cast)?.syntax(),
            file,
            depth + 1,
        );
    }
    match rustphp_semantic::php::model::literal_type(&ast::Expr::cast(node.clone())?) {
        rustphp_semantic::php::PhpType::StringLiteral(text) => Some(text),
        _ => None,
    }
}
fn include_context_mutator(call: &ast::FuncCall, root: &PhpSyntaxNode) -> bool {
    let Some(name) = call.name() else {
        return false;
    };
    let names =
        rustphp_semantic::php::names::NameContext::at(root, name.syntax().text_range().start())
            .resolve_function_or_constant(
                &name.text(),
                rustphp_semantic::php::names::NameRole::Function,
            );
    for name in names {
        match name.trim_start_matches('\\').to_ascii_lowercase().as_str() {
            "chdir" | "chroot" | "set_include_path" | "restore_include_path" => return true,
            "ini_set" | "ini_alter" | "ini_restore" => {
                let key = call
                    .args()
                    .and_then(|args| args.args().next())
                    .and_then(|arg| arg.value());
                return key.is_none_or(|key| {
                    match rustphp_semantic::php::model::literal_type(&key) {
                        rustphp_semantic::php::PhpType::StringLiteral(key) => key == "include_path",
                        _ => true,
                    }
                });
            }
            _ => {}
        }
    }
    false
}
