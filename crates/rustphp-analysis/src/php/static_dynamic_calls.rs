//! Static/instance call mismatches: an instance method called with `::`
//! (a fatal error since PHP 8, deprecated before) and a static method called
//! through an instance other than `$this` (`$x->m()`), with the reference IDE's
//! "replace with static call" fix. Unknown receivers, closures (which may be rebound), magic
//! `__call`/`__callStatic` classes and incomplete hierarchies stay silent.
use super::*;

/// The calling context of an expression as far as `$this` is concerned.
enum CallContext {
    /// Inside a non-static method of the class with this FQN.
    Instance(String),
    /// A static method, static closure or outside any class.
    Static,
    /// A closure or arrow function that may be bound to any object.
    Unknown,
}

fn call_context(db: &PhpDb, path: &Path, node: &PhpSyntaxNode) -> CallContext {
    for a in node.ancestors() {
        match kind(&a) {
            Some(N::Closure | N::ArrowFunction) => {
                if first_token(&a).is_some_and(|t| t.kind() == T::Static) {
                    return CallContext::Static;
                }
                return CallContext::Unknown;
            }
            Some(N::MethodDecl) => {
                let is_static = ast::MethodDecl::cast(a.clone())
                    .and_then(|m| m.modifiers())
                    .is_some_and(|m| m.has(Modifier::Static));
                if is_static {
                    return CallContext::Static;
                }
                return match rustphp_semantic::php::query::enclosing_class(db, path, &a) {
                    Some(class) => CallContext::Instance(class.fqn.clone()),
                    None => CallContext::Unknown,
                };
            }
            Some(N::PropertyHook) => {
                return match rustphp_semantic::php::query::enclosing_class(db, path, &a) {
                    Some(class) => CallContext::Instance(class.fqn.clone()),
                    None => CallContext::Unknown,
                };
            }
            Some(N::FunctionDecl) => return CallContext::Static,
            Some(
                N::ClassDecl | N::TraitDecl | N::EnumDecl | N::InterfaceDecl | N::AnonymousClass,
            ) => return CallContext::Static,
            _ => {}
        }
    }
    CallContext::Static
}

impl Cx<'_> {
    pub(super) fn static_dynamic_calls(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(N::StaticCall) => self.instance_method_called_statically(node),
            Some(N::MethodCall) => self.static_method_called_dynamically(node),
            _ => {}
        }
    }

    /// `X::m()` where `m` is an instance method and no compatible `$this` is
    /// available.
    fn instance_method_called_statically(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::StaticCall::cast(node.clone()) else {
            return;
        };
        let (Some(class), Some(name)) = (call.class(), call.name()) else {
            return;
        };
        if kind(&class) != Some(N::Name) {
            return;
        }
        if call.args().is_some_and(|a| a.is_first_class_callable()) {
            return;
        }
        let written = name_text(&class);
        let lower = written.to_ascii_lowercase();
        let relative = matches!(lower.as_str(), "self" | "static" | "parent");
        let fqn = match lower.as_str() {
            "self" | "static" => match self.enclosing_class(node) {
                Some(c) => c.fqn.clone(),
                None => return,
            },
            "parent" => match self.enclosing_class(node).and_then(|c| c.parent.clone()) {
                Some(p) => p,
                None => return,
            },
            _ => self.names(node).resolve_class_name(&written),
        };
        let Some(info) = self.db.class(&fqn) else {
            return;
        };
        if info.kind != ClassKind::Class || !self.hierarchy_complete(&info) {
            return;
        }
        let ty = PhpType::named(fqn.clone());
        let method = name.name();
        if self.has_magic(&ty, "__callStatic") || self.has_magic(&ty, "__call") {
            return;
        }
        let Some(member) = self.db.member(&ty, MemberKind::Method, &method) else {
            return;
        };
        if member.is_static || member.magic || member.method.is_none() {
            return;
        }
        match call_context(self.db, self.path, node) {
            CallContext::Unknown => return,
            CallContext::Instance(current) => {
                // A compatible `$this` makes the call an ordinary instance
                // call (`parent::m()`, `self::m()`, `Base::m()` from a child).
                if relative || self.db.is_subclass(&current, &fqn) {
                    return;
                }
            }
            CallContext::Static => {}
        }
        let severity = if self.options.level() >= (8, 0) {
            Severity::Error
        } else {
            Severity::Warning
        };
        let name_range = name.syntax().text_range();
        self.report(
            DYNAMIC_AS_STATIC_CALL,
            severity,
            TextRange::new(class.text_range().start(), name_range.end()),
            format!(
                "Non-static method '{}::{method}' cannot be called statically",
                info.name
            ),
            Vec::new(),
        );
    }

    /// `$x->m()` where `m` is static: `X::m()` is the intended form.
    fn static_method_called_dynamically(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::MethodCall::cast(node.clone()) else {
            return;
        };
        let (Some(object), Some(name)) = (call.object(), call.name()) else {
            return;
        };
        if rebound_this(object.syntax()) || self.anonymous_instance(object.syntax()) {
            return;
        }
        if call.args().is_some_and(|a| a.is_first_class_callable()) {
            return;
        }
        let Some(ty) = self.type_of(object.syntax()) else {
            return;
        };
        let Some(classes) = self.known_classes(&ty) else {
            return;
        };
        let ty = ty.without_null();
        let method = name.name();
        if self.has_magic(&ty, "__call") || self.trait_alias(&ty, &method) {
            return;
        }
        let Some(member) = self.db.member(&ty, MemberKind::Method, &method) else {
            return;
        };
        if !member.is_static || member.magic || member.method.is_none() {
            return;
        }
        // `$this->staticMethod()` is the accepted late-static-binding form
        // (PHPUnit assertions, WordPress helpers); the reference IDE does not report it.
        if kind(object.syntax()) == Some(N::Variable)
            && object.syntax().text().to_string().trim() == "$this"
        {
            return;
        }
        let receiver = if let [single] = classes.as_slice() {
            let short = single.name.clone();
            let resolved = self.names(node).resolve_class_name(&short);
            if resolved.eq_ignore_ascii_case(&single.fqn) {
                Some(short)
            } else {
                Some(format!("\\{}", single.fqn.trim_start_matches('\\')))
            }
        } else {
            None
        };
        let name_range = name.syntax().text_range();
        let message = format!(
            "Static method '{}::{method}' should be called statically",
            member.class.name
        );
        let range = name_range;
        match receiver {
            Some(receiver) => self.fix(
                STATIC_AS_DYNAMIC_CALL,
                range,
                message,
                "Replace with static call",
                vec![(
                    TextRange::new(object.syntax().text_range().start(), name_range.start()),
                    format!("{receiver}::"),
                )],
            ),
            None => self.problem(STATIC_AS_DYNAMIC_CALL, range, message),
        }
    }
}

#[cfg(test)]
#[path = "static_dynamic_calls_tests.rs"]
mod tests;
