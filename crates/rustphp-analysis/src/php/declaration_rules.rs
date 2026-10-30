//! Native declaration constraints, separate from metadata immutability and
//! method LSP checks. Contracts: PHP manuals for properties, property hooks,
//! visibility, backed enums and interfaces; php-src php-8.4.0 Zend compiler /
//! object handlers for hook signatures and readonly reference access.
use super::*;
use rustphp_semantic::php::{
    db::MemberRef,
    model::{declared_type, Location},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Property {
    node: PhpSyntaxNode,
    name: String,
    modifiers: Vec<Modifier>,
    ty: Option<PhpType>,
    hooks: Vec<PhpSyntaxNode>,
    default: bool,
}
fn modifiers(node: &PhpSyntaxNode) -> Vec<Modifier> {
    node.children()
        .find_map(ast::ModifierList::cast)
        .map(|m| m.modifiers().collect())
        .unwrap_or_default()
}
fn read_visibility(mods: &[Modifier]) -> Visibility {
    if mods.contains(&Modifier::Private) {
        Visibility::Private
    } else if mods.contains(&Modifier::Protected) {
        Visibility::Protected
    } else {
        Visibility::Public
    }
}
fn set_visibility(mods: &[Modifier]) -> Option<Visibility> {
    if mods.contains(&Modifier::PrivateSet) {
        Some(Visibility::Private)
    } else if mods.contains(&Modifier::ProtectedSet) {
        Some(Visibility::Protected)
    } else if mods.contains(&Modifier::PublicSet) {
        Some(Visibility::Public)
    } else {
        None
    }
}
fn hook_name(node: &PhpSyntaxNode) -> String {
    node.children()
        .find_map(ast::Identifier::cast)
        .map(|n| n.name().to_ascii_lowercase())
        .unwrap_or_default()
}
fn hook_body(node: &PhpSyntaxNode) -> bool {
    node.children()
        .any(|n| kind(&n) == Some(N::Block) || ast::Expr::cast(n).is_some())
}
fn hook_reference(node: &PhpSyntaxNode) -> bool {
    node.children_with_tokens()
        .filter_map(|n| n.into_token())
        .any(|t| t.text() == "&")
}
fn property(node: &PhpSyntaxNode, name: &str) -> Option<Property> {
    let (hooks, default) = if let Some(decl) = ast::PropertyDecl::cast(node.clone()) {
        (
            decl.hooks().map(|h| h.syntax().clone()).collect(),
            decl.items()
                .find(|p| p.name().as_deref() == Some(name))?
                .default()
                .is_some(),
        )
    } else {
        let param = ast::Param::cast(node.clone()).filter(|p| p.is_promoted())?;
        (param.hooks().map(|h| h.syntax().clone()).collect(), false)
    };
    let names = NameContext::at(&node.ancestors().last()?, node.text_range().start());
    Some(Property {
        node: node.clone(),
        name: name.into(),
        modifiers: modifiers(node),
        ty: node
            .children()
            .find_map(ast::Type::cast)
            .map(|t| declared_type(&t, &names)),
        hooks,
        default,
    })
}
fn physical_property(db: &PhpDb, location: &Location, name: &str) -> Option<Property> {
    let root = db.parse(&location.path)?.syntax_node();
    let node = rustphp_syntax::php::query::covering_node(&root, location.range)
        .ancestors()
        .find(|n| matches!(kind(n), Some(N::PropertyDecl | N::Param)))?;
    property(&node, name)
}
impl Property {
    fn has(&self, modifier: Modifier) -> bool {
        self.modifiers.contains(&modifier)
    }
    /// None means a dynamic backing-store access makes virtualness unproven.
    fn virtual_(&self) -> Option<bool> {
        if self.hooks.is_empty() {
            return Some(false);
        }
        for hook in &self.hooks {
            for access in hook.descendants().filter_map(ast::PropertyFetch::cast) {
                if access
                    .object()
                    .is_some_and(|o| o.syntax().text().to_string().trim() == "$this")
                {
                    let name = access.name()?;
                    if name.name() == self.name {
                        return Some(false);
                    }
                }
            }
        }
        Some(true)
    }
    fn operation(&self, name: &str) -> Option<bool> {
        if let Some(hook) = self.hooks.iter().find(|h| hook_name(h) == name) {
            return Some(hook_body(hook));
        }
        match self.virtual_()? {
            true => Some(false),
            false => Some(true),
        }
    }
    fn requirements(&self) -> (bool, bool) {
        if self.hooks.is_empty() {
            (true, true)
        } else {
            (
                self.hooks.iter().any(|h| hook_name(h) == "get"),
                self.hooks.iter().any(|h| hook_name(h) == "set"),
            )
        }
    }
}
impl Cx<'_> {
    pub(super) fn declaration_rules(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(
                N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass,
            ) => {
                let class = if kind(node) == Some(N::AnonymousClass) {
                    self.db
                        .anonymous_type_at(self.path, node.text_range())
                        .and_then(|ty| match ty {
                            PhpType::AnonymousClass(identity) => self.db.anonymous_class(&identity),
                            _ => None,
                        })
                } else {
                    ClassLike::cast(node.clone()).and_then(|c| self.enclosing_class_of_decl(&c))
                };
                let Some(class) = class else {
                    return;
                };
                if class.kind == ClassKind::Enum {
                    self.enum_declaration(node, &class);
                }
                if kind(node) == Some(N::AnonymousClass) {
                    self.duplicate_members(&class);
                    let methods = ast::AnonymousClass::cast(node.clone())
                        .map(|c| {
                            c.members()
                                .filter_map(|m| match m {
                                    Member::MethodDecl(method) => Some(method),
                                    _ => None,
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    // An anonymous class has no legal "make abstract" rewrite.
                    self.inheritance_rules(methods, None, &class);
                }

                if let Some(parent) = class
                    .parent
                    .as_ref()
                    .and_then(|name| self.db.class(name))
                    .filter(|p| p.kind == ClassKind::Class)
                {
                    if kind(node) == Some(N::AnonymousClass) && parent.is_final {
                        self.declaration_error(
                            FINAL_CLASS_EXTENSION,
                            node,
                            format!("Cannot extend final class '{}'", parent.display_name()),
                        );
                    }
                    if class.kind == ClassKind::Class && parent.is_readonly != class.is_readonly {
                        self.declaration_error(
                            READONLY_PROPERTY,
                            node,
                            "Readonly and non-readonly classes cannot extend each other",
                        );
                    }
                }
                self.trait_collisions(node, &class);
                self.constant_overrides(&class);
                self.required_properties(node, &class);
            }
            Some(N::PropertyDecl) => {
                if let Some(decl) = ast::PropertyDecl::cast(node.clone()) {
                    for item in decl.items() {
                        if let Some(name) = item.name() {
                            if let Some(p) = property(node, &name) {
                                self.property_declaration(&p);
                            }
                        }
                    }
                }
            }
            Some(N::Param) => {
                if let Some(param) = ast::Param::cast(node.clone()).filter(|p| p.is_promoted()) {
                    if let Some(name) = param.name() {
                        if let Some(p) = property(node, &name) {
                            self.property_declaration(&p);
                        }
                    }
                }
            }
            Some(N::StaticCall) => self.parent_hook_call(node),
            Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch) => {
                self.native_property_write(node)
            }
            _ => {}
        }
    }
    fn declaration_error(
        &mut self,
        code: &'static str,
        node: &PhpSyntaxNode,
        message: impl Into<String>,
    ) {
        self.problem(code, node.text_range(), message.into());
    }
    fn version(&self) -> (u8, u8) {
        self.options.level.unwrap_or((8, 5))
    }
    /// These are declared contracts, so a source-proven untyped declaration is
    /// the top type, rather than an unknown inferred value.
    fn native_subtype(&self, value: &PhpType, target: &PhpType) -> Option<bool> {
        if target.is_mixed() {
            Some(true)
        } else if value.is_mixed() {
            Some(false)
        } else if let (
            PhpType::Named {
                fqn: value_name,
                args: a,
            },
            PhpType::Named {
                fqn: target_name,
                args: b,
            },
        ) = (value, target)
        {
            // Declared nominal contracts differ from uncertain runtime values:
            // a complete Base declaration is not a subtype of its Child.
            if a.is_empty() && b.is_empty() {
                if let (Some(value_class), Some(target_class)) =
                    (self.db.class(value_name), self.db.class(target_name))
                {
                    if self.hierarchy_complete(&value_class)
                        && self.hierarchy_complete(&target_class)
                    {
                        return Some(self.db.is_subclass(value_name, target_name));
                    }
                }
            }
            self.assignable(value, target, true)
        } else {
            self.assignable(value, target, true)
        }
    }
    fn declaration_receiver_classes(&self, receiver: &PhpType) -> Option<Vec<Arc<ClassInfo>>> {
        let mut classes = Vec::new();
        for member in receiver.members() {
            let class = match member {
                PhpType::AnonymousClass(identity) => self.db.anonymous_class(identity)?,
                PhpType::Named { fqn, .. } => self.db.class(fqn)?,
                _ => return None,
            };
            if !self.hierarchy_complete(&class) {
                return None;
            }
            classes.push(class);
        }
        (!classes.is_empty()).then_some(classes)
    }
    fn property_declaration(&mut self, p: &Property) {
        let Some(class) = self.enclosing_class(&p.node) else {
            return;
        };
        let readonly = p.has(Modifier::Readonly) || class.is_readonly;
        if p.has(Modifier::Abstract) && class.kind == ClassKind::Class && !class.is_abstract {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "A class declaring abstract properties must be abstract",
            );
        }
        let read = read_visibility(&p.modifiers);
        let set = set_visibility(&p.modifiers);
        if readonly && (p.ty.is_none() || p.has(Modifier::Static) || p.default) {
            self.declaration_error(
                READONLY_PROPERTY,
                &p.node,
                "Readonly properties must be typed, non-static and have no property default",
            );
        }
        if let Some(set) = set {
            if p.ty.is_none() || set < read {
                self.declaration_error(ASYMMETRIC_VISIBILITY,&p.node,"Set visibility requires a typed property and cannot be wider than read visibility");
            }
        }
        if p.has(Modifier::Abstract)
            && (p.hooks.is_empty() || read == Visibility::Private || p.has(Modifier::Final))
        {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "Abstract properties require hooks and cannot be private or final",
            );
        }
        if class.kind == ClassKind::Interface
            && (p.hooks.is_empty()
                || read != Visibility::Public
                || set.is_some_and(|v| v != Visibility::Public)
                || readonly
                || p.default)
        {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "Interface properties require public abstract hooks without defaults or readonly",
            );
        }
        if !p.hooks.is_empty() {
            if readonly || p.has(Modifier::Static) {
                self.declaration_error(
                    PROPERTY_HOOK,
                    &p.node,
                    "Property hooks are incompatible with readonly or static properties",
                );
            }
            if ast::PropertyDecl::cast(p.node.clone()).is_some_and(|p| p.items().count() != 1) {
                self.declaration_error(
                    PROPERTY_HOOK,
                    &p.node,
                    "Hooked declarations must contain exactly one property",
                );
            }
            if p.default && p.virtual_() == Some(true) {
                self.declaration_error(
                    PROPERTY_HOOK,
                    &p.node,
                    "Virtual properties cannot have a default value",
                );
            }
            let mut seen = BTreeSet::new();
            for hook in &p.hooks {
                let name = hook_name(hook);
                if !matches!(name.as_str(), "get" | "set") || !seen.insert(name.clone()) {
                    self.declaration_error(
                        PROPERTY_HOOK,
                        hook,
                        "Property hooks must be unique get or set hooks",
                    );
                    continue;
                }
                let mods = modifiers(hook);
                if mods.iter().any(|m| *m != Modifier::Final) {
                    self.declaration_error(
                        PROPERTY_HOOK,
                        hook,
                        "Only the final modifier is permitted on an individual property hook",
                    );
                }
                let abstract_ = class.kind == ClassKind::Interface
                    || p.has(Modifier::Abstract) && !hook_body(hook);
                if class.kind == ClassKind::Interface && hook_body(hook)
                    || !abstract_ && !hook_body(hook)
                    || abstract_ && (mods.contains(&Modifier::Final) || read == Visibility::Private)
                {
                    self.declaration_error(PROPERTY_HOOK,hook,"Abstract hooks must be non-private and non-final; concrete hooks require a body");
                }
                let Some(function) = FunctionLike::cast(hook.clone()) else {
                    continue;
                };
                let params: Vec<_> = function.params().collect();
                let has_params = hook.children().any(|n| kind(&n) == Some(N::ParamList));
                if name == "get" && has_params
                    || name == "set" && (has_params && params.len() != 1 || hook_reference(hook))
                {
                    self.declaration_error(PROPERTY_HOOK,hook,"Get hooks cannot declare parameters; set hooks accept one value and cannot return by reference");
                }
                if name == "set" {
                    if let Some(param) = params.first() {
                        if param.by_ref()
                            || param.is_variadic()
                            || param.default().is_some()
                            || param.is_promoted()
                        {
                            self.declaration_error(PROPERTY_HOOK,param.syntax(),"Set-hook parameters cannot be referenced, variadic, promoted or optional");
                        }
                        if let Some(ty) = param.ty() {
                            let names =
                                NameContext::at(&self.root, param.syntax().text_range().start());
                            let ty = declared_type(&ty, &names);
                            if self.native_subtype(p.ty.as_ref().unwrap_or(&PhpType::Mixed), &ty)
                                == Some(false)
                            {
                                self.declaration_error(PROPERTY_HOOK,param.syntax(),"A set-hook parameter must accept every value allowed by the property type");
                            }
                        }
                    }
                }
            }
            if p.virtual_() == Some(false)
                && p.hooks
                    .iter()
                    .any(|h| hook_name(h) == "get" && hook_reference(h))
                && p.hooks.iter().any(|h| hook_name(h) == "set")
            {
                self.declaration_error(
                    PROPERTY_HOOK,
                    &p.node,
                    "A backed property cannot combine a reference get hook with a set hook",
                );
            }
        }
        let mut parent = class.parent.as_ref().and_then(|name| self.db.class(name));
        let mut compared = false;
        for _ in 0..64 {
            let Some(base) = parent else {
                break;
            };
            if let Some(declared) = base
                .properties
                .iter()
                .find(|own| own.name == p.name && !own.magic)
            {
                if let Some(inherited) = physical_property(self.db, &declared.location, &p.name) {
                    if !compared {
                        self.property_override(p, &class, &inherited, &base);
                        compared = true;
                    } else {
                        for hook in &p.hooks {
                            if inherited.hooks.iter().any(|h| {
                                hook_name(h) == hook_name(hook)
                                    && modifiers(h).contains(&Modifier::Final)
                            }) {
                                self.declaration_error(
                                    PROPERTY_HOOK,
                                    hook,
                                    "Cannot override an inherited final property hook",
                                );
                            }
                        }
                    }
                    if read_visibility(&inherited.modifiers) == Visibility::Private {
                        break;
                    }
                }
            }
            parent = base.parent.as_ref().and_then(|name| self.db.class(name));
        }
    }
    fn property_override(
        &mut self,
        p: &Property,
        class: &ClassInfo,
        base: &Property,
        owner: &ClassInfo,
    ) {
        let base_read = read_visibility(&base.modifiers);
        if base.has(Modifier::Final) || set_visibility(&base.modifiers) == Some(Visibility::Private)
        {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "Cannot redeclare a final or private(set) inherited property",
            );
            return;
        }
        if base_read == Visibility::Private {
            return;
        }
        if read_visibility(&p.modifiers) > base_read
            || set_visibility(&p.modifiers).unwrap_or(read_visibility(&p.modifiers))
                > set_visibility(&base.modifiers).unwrap_or(base_read)
        {
            self.declaration_error(
                ASYMMETRIC_VISIBILITY,
                &p.node,
                "An inherited property's read or set visibility cannot be narrowed",
            );
        }
        if p.has(Modifier::Static) != base.has(Modifier::Static)
            || (p.has(Modifier::Readonly) || class.is_readonly)
                != (base.has(Modifier::Readonly) || owner.is_readonly)
        {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "Inherited properties must preserve static and readonly declarations",
            );
        }
        let own =
            p.ty.clone()
                .unwrap_or(PhpType::Mixed)
                .substitute(Some(&class.self_type()), &[]);
        let inherited = base
            .ty
            .clone()
            .unwrap_or(PhpType::Mixed)
            .substitute(Some(&owner.self_type()), &[]);
        let (read, write) = if base.virtual_() == Some(true) {
            base.requirements()
        } else {
            (true, true)
        };
        if read && self.native_subtype(&own, &inherited) == Some(false)
            || write && self.native_subtype(&inherited, &own) == Some(false)
        {
            self.declaration_error(
                PROPERTY_HOOK,
                &p.node,
                "Inherited property types must preserve their read/write variance contract",
            );
        }
        for hook in &p.hooks {
            if base
                .hooks
                .iter()
                .any(|h| hook_name(h) == hook_name(hook) && modifiers(h).contains(&Modifier::Final))
            {
                self.declaration_error(
                    PROPERTY_HOOK,
                    hook,
                    "Cannot override an inherited final property hook",
                );
            }
        }
    }
    fn enum_declaration(&mut self, node: &PhpSyntaxNode, class: &ClassInfo) {
        if class
            .backing
            .as_ref()
            .is_some_and(|ty| !matches!(ty, PhpType::Int | PhpType::String))
        {
            self.declaration_error(ENUM_CASE, node, "Enum backing types must be int or string");
        }
        let mut values = Vec::new();
        for case in node
            .children()
            .flat_map(|n| n.children().collect::<Vec<_>>())
            .filter_map(ast::EnumCase::cast)
        {
            match (class.backing.as_ref(), case.value()) {
                (None, Some(_)) => self.declaration_error(
                    ENUM_CASE,
                    case.syntax(),
                    "A pure enum case cannot declare a backing value",
                ),
                (Some(_), None) => self.declaration_error(
                    ENUM_CASE,
                    case.syntax(),
                    "Every backed enum case requires an explicit value",
                ),
                (Some(backing), Some(value)) => {
                    if self.version() < (8, 2)
                        && value
                            .syntax()
                            .descendants()
                            .any(|n| matches!(kind(&n), Some(N::ConstFetch | N::ClassConstFetch)))
                    {
                        self.declaration_error(
                            ENUM_CASE,
                            value.syntax(),
                            "Enum case values cannot refer to constants before PHP 8.2",
                        );
                    }
                    let names = NameContext::at(&self.root, value.syntax().text_range().start());
                    let context = rustphp_semantic::php::types::DependentContext {
                        lexical_class: Some(class.fqn.clone()),
                        ..Default::default()
                    };
                    let ty = self
                        .db
                        .evaluate_constant_expression(value.syntax(), &names, &context);
                    if matches!(ty, PhpType::IntLiteral(_) | PhpType::StringLiteral(_)) {
                        if ty.base_type() != *backing {
                            self.declaration_error(
                                ENUM_CASE,
                                value.syntax(),
                                "An enum case value must match the declared backing type",
                            );
                        }
                        if values.contains(&ty) {
                            self.declaration_error(
                                ENUM_CASE,
                                value.syntax(),
                                "Backed enum case values must be unique",
                            );
                        } else {
                            values.push(ty);
                        }
                    } else if ty.is_known()
                        && !matches!(ty, PhpType::Int | PhpType::String | PhpType::Union(_))
                    {
                        self.declaration_error(
                            ENUM_CASE,
                            value.syntax(),
                            "Enum case values must be constant int or string expressions",
                        );
                    }
                }
                _ => {}
            }
        }
        for method in &class.methods {
            if !method.magic
                && (method.name.eq_ignore_ascii_case("cases")
                    || class.backing.is_some()
                        && matches!(
                            method.name.to_ascii_lowercase().as_str(),
                            "from" | "tryfrom"
                        ))
            {
                self.problem(
                    ENUM_CASE,
                    method.location.range,
                    "Enums cannot redeclare their engine-provided case methods".into(),
                );
            }
        }
        // Exact forbidden methods from php-src php-8.4.0 zend_enum.c;
        // allow ordinary __call/__callStatic/__invoke and trait implementations.
        let forbidden = [
            "__construct",
            "__destruct",
            "__clone",
            "__get",
            "__set",
            "__unset",
            "__isset",
            "__tostring",
            "__debuginfo",
            "__serialize",
            "__unserialize",
            "__sleep",
            "__wakeup",
            "__set_state",
        ];
        for member in self
            .db
            .members(&class.self_type())
            .into_iter()
            .filter(|m| m.kind == MemberKind::Method && !m.magic)
        {
            if forbidden.contains(&member.name.to_ascii_lowercase().as_str()) {
                self.declaration_error(
                    ENUM_CASE,
                    node,
                    format!(
                        "Enums cannot declare or import magic method '{}'",
                        member.name
                    ),
                );
            }
        }
        if class
            .traits
            .iter()
            .filter_map(|name| self.db.class(name))
            .any(|t| {
                self.db
                    .members(&t.self_type())
                    .iter()
                    .any(|m| m.kind == MemberKind::Property && !m.magic)
            })
        {
            self.declaration_error(
                ENUM_PROPERTY,
                node,
                "Enums cannot import traits that declare properties",
            );
        }
    }
    fn native_property_write(&mut self, node: &PhpSyntaxNode) {
        let mutation = self.is_immutable_mutation(node) || destructuring_target(node);
        let (receiver, name) = if matches!(
            kind(node),
            Some(N::PropertyFetch | N::NullsafePropertyFetch)
        ) {
            let (Some(object), Some(name)) = (
                node.first_child(),
                node.children().find_map(ast::Identifier::cast),
            ) else {
                return;
            };
            if super::rebound_this(&object) {
                return;
            }
            let Some(ty) = self.type_of(&object) else {
                return;
            };
            (ty.without_null(), name.name())
        } else {
            let Some(written) = node.first_child() else {
                return;
            };
            let spelling = written.text().to_string();
            let receiver = if matches!(
                spelling.trim().to_ascii_lowercase().as_str(),
                "self" | "static"
            ) {
                let Some(class) = self.enclosing_class(node) else {
                    return;
                };
                class.self_type()
            } else {
                let Some(class) = self
                    .class_name_at(&written)
                    .and_then(|name| self.db.class(&name))
                else {
                    return;
                };
                class.self_type()
            };
            let Some(variable) = node.children().find_map(ast::Variable::cast) else {
                return;
            };
            (receiver, variable.name())
        };
        if self
            .declaration_receiver_classes(&receiver)
            .is_none_or(|c| c.len() != 1)
        {
            return;
        }
        let Some(mut member) = self.db.member(&receiver, MemberKind::Property, &name) else {
            let readonly_class = self
                .declaration_receiver_classes(&receiver)
                .and_then(|c| c.into_iter().next())
                .is_some_and(|c| c.is_readonly);
            if mutation
                && readonly_class
                && self
                    .db
                    .member(&receiver, MemberKind::Method, "__set")
                    .is_none()
            {
                self.declaration_error(
                    READONLY_PROPERTY,
                    node,
                    "Readonly classes cannot acquire dynamic properties",
                );
            }
            return;
        };
        if member.is_static != (kind(node) == Some(N::StaticPropertyFetch)) {
            return;
        }
        if member.magic {
            if mutation
                && member.class.kind == ClassKind::Enum
                && matches!(name.as_str(), "name" | "value")
            {
                self.declaration_error(
                    READONLY_PROPERTY,
                    node,
                    "Engine-provided enum properties are readonly",
                );
            }
            return;
        }
        let Some(p) = physical_property(self.db, &member.location, &name) else {
            return;
        };
        // Trait storage acquires the scope of the class that physically imports
        // it, rather than every descendant that happens to use the trait.
        if member.class.kind == ClassKind::Trait {
            if let Some(owner) = self
                .db
                .hierarchy(&receiver)
                .into_iter()
                .map(|(c, _)| c)
                .find(|c| {
                    c.kind == ClassKind::Class
                        && c.traits
                            .iter()
                            .any(|t| self.db.is_subclass(t, &member.class.fqn))
                })
            {
                member.class = owner;
            }
        }
        let readonly = p.has(Modifier::Readonly) || member.class.is_readonly;
        let array_access = array_storage_access(node);
        let own_hook = self.path == member.location.path
            && node
                .ancestors()
                .find(|n| kind(n) == Some(N::PropertyHook))
                .is_some_and(|hook| p.node.text_range().contains_range(hook.text_range()));
        if !mutation {
            let probe = node.ancestors().take(6).any(|n| {
                matches!(kind(&n), Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt))
                    || ast::BinaryExpr::cast(n)
                        .and_then(|b| b.op())
                        .is_some_and(|op| op.text() == "??")
            });
            if !probe
                && !own_hook
                && p.virtual_() == Some(true)
                && p.operation("get") == Some(false)
                && !self.inherited_hook(&member.class, &name, "get")
            {
                self.declaration_error(
                    PROPERTY_HOOK,
                    node,
                    "A write-only virtual property cannot be read",
                );
            }
            return;
        }
        if !own_hook && !p.hooks.is_empty() {
            if node
                .ancestors()
                .take(5)
                .any(|n| kind(&n) == Some(N::UnsetStmt))
                && !array_access
            {
                self.declaration_error(PROPERTY_HOOK, node, "Hooked properties cannot be unset");
                return;
            }
            let reference = reference_write(node);
            let reference_target = reference_target(node);
            let mut reference_get = false;
            if reference && !array_access {
                let ref_get = p
                    .hooks
                    .iter()
                    .any(|h| hook_name(h) == "get" && hook_reference(h));
                if reference_target || !ref_get {
                    self.declaration_error(PROPERTY_HOOK,node,"Hooked properties can expose a reference only through a reference get hook");
                    return;
                }
                reference_get = true;
            }
            if p.virtual_() == Some(true) && !reference_get {
                if array_access {
                    if p.operation("get") == Some(false)
                        && !self.inherited_hook(&member.class, &name, "get")
                    {
                        self.declaration_error(
                            PROPERTY_HOOK,
                            node,
                            "A write-only virtual property cannot be read",
                        );
                    }
                    return; // mutate the getter result, not property storage
                }
                if !plain_property_write(node)
                    && p.operation("get") == Some(false)
                    && !self.inherited_hook(&member.class, &name, "get")
                {
                    self.declaration_error(
                        PROPERTY_HOOK,
                        node,
                        "A write-only virtual property cannot be read",
                    );
                    return;
                }
                if p.operation("set") == Some(false)
                    && !self.inherited_hook(&member.class, &name, "set")
                {
                    self.declaration_error(
                        PROPERTY_HOOK,
                        node,
                        "A get-only virtual property cannot be written",
                    );
                    return;
                }
            }
        }
        let definitely_not_object = self
            .type_of(node)
            .or_else(|| p.ty.clone())
            .is_some_and(|ty| {
                ty.members().iter().all(|m| {
                    matches!(
                        m,
                        PhpType::Array { .. }
                            | PhpType::Shape(_)
                            | PhpType::Collection(_)
                            | PhpType::Int
                            | PhpType::IntLiteral(_)
                            | PhpType::String
                            | PhpType::StringLiteral(_)
                            | PhpType::Float
                            | PhpType::FloatLiteral(_)
                            | PhpType::Bool
                            | PhpType::True
                            | PhpType::False
                            | PhpType::Null
                    )
                })
            });
        if !own_hook
            && array_access
            && definitely_not_object
            && p.virtual_() == Some(false)
            && !p.hooks.is_empty()
            && !(p.hooks.len() == 1
                && hook_name(&p.hooks[0]) == "get"
                && hook_reference(&p.hooks[0]))
        {
            self.declaration_error(
                PROPERTY_HOOK,
                node,
                "Array elements of a backed hooked property require a reference-get-only hook",
            );
            return;
        }
        // ArrayAccess objects mutate interior state; fetching that object does
        // not acquire a reference to the readonly/asymmetric property cell.
        if array_access && !definitely_not_object {
            return;
        }
        let set = set_visibility(&p.modifiers).or_else(|| {
            readonly.then_some(if self.version() >= (8, 4) {
                Visibility::Protected
            } else {
                Visibility::Private
            })
        });
        let Some(set) = set else {
            return;
        };
        member.visibility = set;
        let caller = self.enclosing_class(node);
        let scope = rustphp_semantic::php::query::bound_scope_at(
            self.db,
            self.path,
            &self.root,
            node.text_range().start(),
        );
        if !self
            .db
            .member_accessible(&member, caller.as_deref(), scope.as_ref())
        {
            // Unknown/magic writes may be delegated after explicit unsetting.
            if self
                .db
                .member(&receiver, MemberKind::Method, "__set")
                .is_some()
            {
                return;
            }
            self.declaration_error(
                if readonly {
                    READONLY_PROPERTY
                } else {
                    ASYMMETRIC_VISIBILITY
                },
                node,
                if readonly {
                    "Readonly property initialization is not allowed from this scope"
                } else {
                    "This scope cannot modify the property's set visibility"
                },
            );
            return;
        }
        if !readonly {
            return;
        }
        if destructuring_target(node) || plain_foreach_target(node) {
            return;
        }
        let direct = node.parent().and_then(ast::AssignExpr::cast).filter(|a| {
            a.target().is_some_and(|v| v.syntax() == node)
                && !a.by_ref()
                && a.op().is_some_and(|op| op.text() == "=")
        });
        if let Some(assign) = direct {
            let in_constructor = node
                .ancestors()
                .find_map(ast::MethodDecl::cast)
                .and_then(|m| m.name())
                .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct"));
            let this_receiver = ast::PropertyFetch::cast(node.clone())
                .and_then(|f| f.object())
                .is_some_and(|o| o.syntax().text().to_string().trim() == "$this");
            let promoted_here = this_receiver
                && kind(&p.node) == Some(N::Param)
                && caller
                    .as_ref()
                    .is_some_and(|c| c.fqn.eq_ignore_ascii_case(&member.class.fqn))
                && in_constructor;
            if promoted_here || repeated_initialization(node, &assign) {
                self.declaration_error(
                    READONLY_PROPERTY,
                    node,
                    "This readonly property has already been initialized on this path",
                );
            }
            return;
        }
        // PHP 8.3 permits reinitialization throughout __clone's call tree, so
        // an arbitrary helper cannot be proven outside that window. PHP 8.4
        // again forbids acquiring property references/indirect array writes,
        // even in that window (Zend object handlers, not a guessed ctor rule).
        let reference = reference_write(node);
        if self.version() < (8, 3)
            || self.version() >= (8, 4) && (reference || array_access && definitely_not_object)
        {
            // An uninitialized readonly property may be unset from its owner;
            // that is not a modification of an established readonly value.
            if node
                .ancestors()
                .take(4)
                .any(|n| kind(&n) == Some(N::UnsetStmt))
            {
                return;
            }
            if array_access && !definitely_not_object {
                return;
            }
            self.declaration_error(READONLY_PROPERTY,node,"Readonly properties cannot be modified indirectly or exposed by reference in this context");
        }
    }
    fn parent_hook_call(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::StaticCall::cast(node.clone()) else {
            return;
        };
        let Some(target) = call
            .class()
            .filter(|n| kind(n) == Some(N::StaticPropertyFetch))
        else {
            return;
        };
        if target
            .first_child()
            .is_none_or(|n| !n.text().to_string().trim().eq_ignore_ascii_case("parent"))
        {
            return;
        }
        let property = target
            .children()
            .find_map(ast::Variable::cast)
            .map(|v| v.name());
        let name = call.name().map(|n| n.name().to_ascii_lowercase());
        let current = node.ancestors().find(|n| kind(n) == Some(N::PropertyHook));
        let valid = current.as_ref().is_some_and(|hook| {
            let declared = hook.ancestors().find_map(|n| {
                if let Some(p) = ast::PropertyDecl::cast(n.clone()) {
                    p.items().next().and_then(|p| p.name())
                } else {
                    ast::Param::cast(n)
                        .filter(|p| p.is_promoted())
                        .and_then(|p| p.name())
                }
            });
            declared == property && name.as_deref() == Some(hook_name(hook).as_str())
        });
        if !valid {
            self.declaration_error(PROPERTY_HOOK,node,"A parent property hook call must target the same property and operation from inside its overriding hook");
        }
    }
    fn trait_collisions(&mut self, node: &PhpSyntaxNode, class: &ClassInfo) {
        #[derive(Clone)]
        struct Provider {
            via: String,
            member: MemberRef,
        }
        let mut all: BTreeMap<String, Vec<Provider>> = BTreeMap::new();
        for name in &class.traits {
            let Some(trait_) = self.db.class(name).filter(|t| t.kind == ClassKind::Trait) else {
                return;
            };
            for member in self
                .db
                .members(&trait_.self_type())
                .into_iter()
                .filter(|m| {
                    m.kind == MemberKind::Method
                        && !m.magic
                        && m.method.as_ref().is_some_and(|m| !m.is_abstract)
                })
            {
                all.entry(member.name.to_ascii_lowercase())
                    .or_default()
                    .push(Provider {
                        via: trait_.fqn.clone(),
                        member,
                    });
            }
        }
        let mut selected = all.clone();
        for precedence in &class.trait_precedences {
            if let Some(providers) = selected.get_mut(&precedence.method.to_ascii_lowercase()) {
                // An invalid/unresolved adaptation does not establish a winner.
                if !providers
                    .iter()
                    .any(|p| p.via.eq_ignore_ascii_case(&precedence.trait_fqn))
                {
                    continue;
                }
                providers.retain(|p| {
                    !precedence
                        .use_traits
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&p.via))
                        || !precedence
                            .instead_of
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(&p.via))
                });
            }
        }
        for alias in &class.trait_aliases {
            let Some(name) = &alias.alias else {
                continue;
            };
            let source = if alias.trait_fqn.is_some() {
                &all
            } else {
                &selected
            };
            if let Some(providers) = source.get(&alias.method.to_ascii_lowercase()) {
                let providers = providers
                    .iter()
                    .filter(|p| {
                        alias
                            .use_traits
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(&p.via))
                            && alias
                                .trait_fqn
                                .as_ref()
                                .is_none_or(|n| n.eq_ignore_ascii_case(&p.via))
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                selected
                    .entry(name.to_ascii_lowercase())
                    .or_default()
                    .extend(providers);
            }
        }
        for (name, providers) in selected {
            if class
                .methods
                .iter()
                .any(|m| !m.magic && !m.is_abstract && m.name.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            let origins: BTreeSet<_> = providers
                .iter()
                .map(|p| {
                    (
                        p.member.location.path.clone(),
                        u32::from(p.member.location.range.start()),
                        u32::from(p.member.location.range.end()),
                    )
                })
                .collect();
            if origins.len() > 1 {
                self.declaration_error(TRAIT_COLLISION,node,format!("Trait method '{name}' has multiple concrete implementations; select one with insteadof or declare an override"));
            }
        }
    }
    fn constant_overrides(&mut self, class: &Arc<ClassInfo>) {
        let mut ancestors = self
            .implementation_chain(class)
            .into_iter()
            .skip(1)
            .filter(|c| c.kind != ClassKind::Trait)
            .collect::<Vec<_>>();
        ancestors.extend(self.interfaces(class));
        for own in class.constants.iter().filter(|c| !c.is_case) {
            let Some(root) = self.db.parse(&own.location.path).map(|p| p.syntax_node()) else {
                continue;
            };
            let Some(decl) = super::signature::declaration_at(&root, own.location.range) else {
                continue;
            };
            let own_ty = ast::ClassConstDecl::cast(decl.clone())
                .and_then(|c| c.ty())
                .map(|t| declared_type(&t, &NameContext::at(&root, decl.text_range().start())));
            let mut reported = BTreeSet::new();
            for ancestor in &ancestors {
                for inherited in ancestor.constants.iter().filter(|c| {
                    c.name == own.name && !c.is_case && c.visibility != Visibility::Private
                }) {
                    if !reported.insert((
                        inherited.location.path.clone(),
                        u32::from(inherited.location.range.start()),
                    )) {
                        continue;
                    }
                    let Some(parent_root) = self
                        .db
                        .parse(&inherited.location.path)
                        .map(|p| p.syntax_node())
                    else {
                        continue;
                    };
                    let Some(parent) =
                        super::signature::declaration_at(&parent_root, inherited.location.range)
                    else {
                        continue;
                    };
                    let parent_ty = ast::ClassConstDecl::cast(parent.clone())
                        .and_then(|c| c.ty())
                        .map(|t| {
                            declared_type(
                                &t,
                                &NameContext::at(&parent_root, parent.text_range().start()),
                            )
                        });
                    let forbidden = modifiers(&parent).contains(&Modifier::Final)
                        || ancestor.kind == ClassKind::Interface && self.version() < (8, 1);
                    let weaker = own.visibility > inherited.visibility
                        && (ancestor.kind != ClassKind::Interface || self.version() >= (8, 3));
                    let incompatible = parent_ty.as_ref().is_some_and(|base| {
                        self.native_subtype(own_ty.as_ref().unwrap_or(&PhpType::Mixed), base)
                            == Some(false)
                    });
                    if forbidden || weaker || incompatible {
                        self.problem(CONSTANT_OVERRIDE,own.location.range,format!("Constant '{}' cannot override the final, visibility or type contract inherited from '{}'",own.name,ancestor.name));
                    }
                }
            }
        }
    }
    fn inherited_hook(&self, owner: &ClassInfo, property_name: &str, hook: &str) -> bool {
        let mut parent = owner.parent.as_ref().and_then(|n| self.db.class(n));
        for _ in 0..64 {
            let Some(class) = parent else {
                break;
            };
            if let Some(p) = class
                .properties
                .iter()
                .find(|p| p.name == property_name && !p.magic)
            {
                if p.visibility == Visibility::Private {
                    return false;
                }
                if let Some(decl) = physical_property(self.db, &p.location, property_name) {
                    if let Some(h) = decl.hooks.iter().find(|h| hook_name(h) == hook) {
                        return hook_body(h);
                    }
                }
            }
            parent = class.parent.as_ref().and_then(|n| self.db.class(n));
        }
        false
    }
    fn required_properties(&mut self, node: &PhpSyntaxNode, class: &Arc<ClassInfo>) {
        if class.kind != ClassKind::Class || class.is_abstract || !self.hierarchy_complete(class) {
            return;
        }
        let mut requirements = self
            .implementation_chain(class)
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>();
        requirements.extend(self.interfaces(class));
        let mut seen = BTreeSet::new();
        for owner in requirements {
            for required in owner.properties.iter().filter(|p| !p.magic) {
                let Some(contract) = physical_property(self.db, &required.location, &required.name)
                else {
                    continue;
                };
                let abstract_hooks: Vec<_> =
                    contract.hooks.iter().filter(|h| !hook_body(h)).collect();
                if abstract_hooks.is_empty() {
                    continue;
                }
                let key = (required.name.clone(), owner.fqn.clone());
                if !seen.insert(key) {
                    continue;
                }
                let member = self
                    .db
                    .member(&class.self_type(), MemberKind::Property, &required.name)
                    .filter(|m| !m.magic);
                let implementation = member
                    .as_ref()
                    .and_then(|m| physical_property(self.db, &m.location, &required.name));
                let mut missing = implementation.is_none();
                if let Some(implementation) = &implementation {
                    let read = read_visibility(&implementation.modifiers);
                    let set = set_visibility(&implementation.modifiers).unwrap_or(read);
                    for hook in abstract_hooks {
                        let name = hook_name(hook);
                        let needs_visibility = if name == "get" { read } else { set };
                        let readonly = implementation.has(Modifier::Readonly)
                            || member.as_ref().is_some_and(|m| m.class.is_readonly);
                        let inherited = member
                            .as_ref()
                            .is_some_and(|m| self.inherited_hook(&m.class, &required.name, &name));
                        if implementation.operation(&name) == Some(false) && !inherited
                            || needs_visibility > required.visibility
                            || name == "set" && readonly
                        {
                            missing = true;
                        }
                    }
                    let actual = implementation.ty.as_ref().unwrap_or(&PhpType::Mixed);
                    let target = contract.ty.as_ref().unwrap_or(&PhpType::Mixed);
                    let (read, write) = contract.requirements();
                    if read && self.native_subtype(actual, target) == Some(false)
                        || write && self.native_subtype(target, actual) == Some(false)
                    {
                        missing = true;
                    }
                }
                if missing {
                    self.declaration_error(PROPERTY_HOOK,node,format!("Class must implement the readable/writeable property '${}' required by '{}'",required.name,owner.display_name()));
                }
            }
        }
    }
}
fn reference_target(node: &PhpSyntaxNode) -> bool {
    let mut storage = node.clone();
    while let Some(parent) = storage.parent().filter(|p| kind(p) == Some(N::ParenExpr)) {
        storage = parent;
    }
    storage
        .parent()
        .and_then(ast::AssignExpr::cast)
        .is_some_and(|a| a.by_ref() && a.target().is_some_and(|t| t.syntax() == &storage))
}
fn plain_foreach_target(node: &PhpSyntaxNode) -> bool {
    let Some(loop_) = node.parent().and_then(ast::ForeachStmt::cast) else {
        return false;
    };
    let exprs: Vec<_> = loop_.exprs().collect();
    let Some(collection) = exprs.first() else {
        return false;
    };
    exprs.iter().skip(1).any(|target| {
        target.syntax() == node
            && !ast::significant_tokens(loop_.syntax()).any(|t| {
                t.text() == "&"
                    && t.text_range().start() > collection.syntax().text_range().end()
                    && t.text_range().end() <= target.syntax().text_range().start()
            })
    })
}
fn plain_property_write(node: &PhpSyntaxNode) -> bool {
    destructuring_target(node)
        || plain_foreach_target(node)
        || node
            .parent()
            .and_then(ast::AssignExpr::cast)
            .is_some_and(|a| {
                !a.by_ref()
                    && a.op().is_some_and(|op| op.text() == "=")
                    && a.target().is_some_and(|t| t.syntax() == node)
            })
}
fn destructuring_target(node: &PhpSyntaxNode) -> bool {
    let mut storage = node.clone();
    let mut nested = false;
    for _ in 0..32 {
        let Some(parent) = storage.parent() else {
            return false;
        };
        match kind(&parent) {
            Some(N::ParenExpr) => storage = parent,
            Some(N::ArrayItem) => {
                if ast::ArrayItem::cast(parent.clone())
                    .is_none_or(|i| i.by_ref() || i.value().is_none_or(|v| v.syntax() != &storage))
                {
                    return false;
                }
                storage = parent;
            }
            Some(N::ListExpr | N::ArrayExpr) => {
                storage = parent;
                nested = true;
            }
            Some(N::AssignExpr) => {
                return nested
                    && ast::AssignExpr::cast(parent).is_some_and(|a| {
                        !a.by_ref()
                            && a.op().is_some_and(|op| op.text() == "=")
                            && a.target().is_some_and(|t| t.syntax() == &storage)
                    })
            }
            Some(N::ForeachStmt) => return nested && plain_foreach_target(&storage),
            _ => return false,
        }
    }
    false
}
fn reference_write(node: &PhpSyntaxNode) -> bool {
    let mut storage = node.clone();
    while let Some(parent) = storage.parent().filter(|p| kind(p) == Some(N::ParenExpr)) {
        storage = parent;
    }
    let Some(parent) = storage.parent() else {
        return false;
    };
    if ast::AssignExpr::cast(parent.clone()).is_some_and(|a| a.by_ref()) {
        return true;
    }
    if ast::ArrayItem::cast(parent.clone()).is_some_and(|a| a.by_ref()) {
        return true;
    }
    if matches!(kind(&parent), Some(N::Arg | N::ReturnStmt | N::ForeachStmt)) {
        return true;
    }
    false
}
fn array_storage_access(node: &PhpSyntaxNode) -> bool {
    let mut storage = node.clone();
    while let Some(parent) = storage.parent().filter(|p| kind(p) == Some(N::ParenExpr)) {
        storage = parent;
    }
    storage.parent().is_some_and(|p| {
        kind(&p) == Some(N::ArrayDimFetch) && p.first_child().as_ref() == Some(&storage)
    })
}
fn repeated_initialization(node: &PhpSyntaxNode, assign: &ast::AssignExpr) -> bool {
    if ast::PropertyFetch::cast(node.clone())
        .and_then(|f| f.object())
        .and_then(|o| ast::Variable::cast(o.syntax().clone()))
        .is_none()
    {
        return false;
    }
    let literal = |node: &PhpSyntaxNode| {
        matches!(kind(node), Some(N::Literal))
            || kind(node) == Some(N::ConstFetch)
                && matches!(
                    node.text().to_string().trim().to_ascii_lowercase().as_str(),
                    "null" | "true" | "false"
                )
    };
    if assign.value().is_none_or(|v| !literal(v.syntax())) {
        return false;
    }
    let Some(statement) = assign
        .syntax()
        .parent()
        .filter(|n| kind(n) == Some(N::ExprStmt))
    else {
        return false;
    };
    let Some(previous) = statement
        .parent()
        .and_then(|p| p.children().take_while(|n| n != &statement).last())
    else {
        return false;
    };
    if kind(&previous) != Some(N::ExprStmt) {
        return false;
    }
    let Some(previous) = previous.children().find_map(ast::AssignExpr::cast) else {
        return false;
    };
    !previous.by_ref()
        && previous.op().is_some_and(|op| op.text() == "=")
        && previous.target().is_some_and(|target| {
            target.syntax().text().to_string().trim() == node.text().to_string().trim()
        })
        && previous.value().is_some_and(|v| literal(v.syntax()))
}
#[cfg(test)]
#[path = "declaration_rules_tests.rs"]
mod tests;
