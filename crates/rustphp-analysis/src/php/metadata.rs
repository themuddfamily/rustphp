//! Conservative, syntax-only consumers of rustphp metadata and attributes.
//! Never load or execute PHP code to interpret attribute arguments.

use rustphp_semantic::php::meta::{Called, MetaValue};
use rustphp_semantic::php::model::Location;
use rustphp_semantic::php::names::{NameContext, NameRole};
use rustphp_semantic::php::MemberKind;
use rustphp_semantic::php::PhpType;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::registry::{IMMUTABLE_PROPERTY_WRITE, UNEXPECTED_ARGUMENT_VALUE};
use super::{kind, name_text, signature, Cx, N};

/// Only literal scalar values are compared. Unknown expressions are not guesses.
pub(super) fn literal(text: &str) -> Option<MetaValue> {
    let text = text.trim();
    if text.len() >= 2
        && (text.starts_with('\'') && text.ends_with('\'')
            || text.starts_with('"') && text.ends_with('"'))
    {
        // Escape decoding differs between PHP's single- and double-quoted
        // strings; avoid asserting equality from their raw source spelling.
        if text.contains('\\') {
            return None;
        }
        return Some(MetaValue::String(text[1..text.len() - 1].to_owned()));
    }
    if matches!(
        text.to_ascii_lowercase().as_str(),
        "true" | "false" | "null"
    ) || text.parse::<i64>().is_ok()
    {
        return Some(MetaValue::Expr(text.to_ascii_lowercase()));
    }
    None
}

fn comparable(value: &MetaValue) -> Option<MetaValue> {
    match value {
        MetaValue::String(s) if s.contains('\\') => None,
        MetaValue::String(_) => Some(value.clone()),
        MetaValue::Expr(s) => literal(s),
    }
}

/// Recognize only the actual rustphp attribute, including aliases, not a
/// same-named application attribute. Project PHP source is never evaluated.
fn attribute_is(attr: &ast::Attribute, names: &NameContext, name: &str) -> bool {
    attr.name().is_some_and(|n| {
        names
            .resolve_class_name(&name_text(n.syntax()))
            .eq_ignore_ascii_case(&format!("rustphp\\rustphp\\{name}"))
    })
}

fn attribute_values(attr: &ast::Attribute) -> Vec<MetaValue> {
    let Some(args) = attr.args() else {
        return Vec::new();
    };
    let Some(arg) = args.args().find(|arg| {
        arg.name()
            .is_none_or(|n| n.name().eq_ignore_ascii_case("values"))
    }) else {
        return Vec::new();
    };
    let Some(value) = arg.value() else {
        return Vec::new();
    };
    // The documented `values: [...]` form; flags and constants are not
    // comparable without executing user code, so skip the entire set.
    let Some(array) = ast::ArrayExpr::cast(value.syntax().clone()) else {
        return Vec::new();
    };
    let entries: Vec<_> = array
        .syntax()
        .children()
        .filter(|n| kind(n) == Some(N::ArrayItem))
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .map(|item| literal(&item.text().to_string()))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

impl Cx<'_> {
    /// A bare `#[Immutable]` property is writable only during construction.
    /// Explicit write-scope options are deliberately left to their own rules.
    fn immutable_property(&self, location: &Location) -> bool {
        let Some(parse) = self.db.parse(&location.path) else {
            return false;
        };
        let root = parse.syntax_node();
        let Some(decl) = signature::declaration_at(&root, location.range)
            .filter(|decl| kind(decl) == Some(N::PropertyDecl))
        else {
            return false;
        };
        let names = NameContext::at(&root, decl.text_range().start());
        ast::children::<ast::AttributeGroup>(&decl)
            .flat_map(|group| group.attributes().collect::<Vec<_>>())
            .any(|attribute| {
                attribute_is(&attribute, &names, "Immutable")
                    && attribute
                        .args()
                        .is_none_or(|args| args.args().next().is_none())
            })
    }

    pub(super) fn immutable_assignment(&mut self, node: &PhpSyntaxNode) {
        let Some(assign) = ast::AssignExpr::cast(node.clone()) else {
            return;
        };
        if assign.op().is_none_or(|op| op.text() != "=") || assign.by_ref() {
            return;
        }
        let Some(ast::Expr::PropertyFetch(fetch)) = assign.target() else {
            return;
        };
        let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
            return;
        };
        let Some(receiver) = self.type_of(object.syntax()) else {
            return;
        };
        let receiver = receiver.without_null();
        if self
            .known_classes(&receiver)
            .is_none_or(|classes| classes.len() != 1)
        {
            return;
        }
        let Some(member) = self
            .db
            .member(&receiver, MemberKind::Property, &name.name())
            .filter(|member| !member.magic && !member.is_static)
        else {
            return;
        };
        if !self.immutable_property(&member.location) {
            return;
        }
        // Initializing this instance in its own constructor is permitted.
        let in_constructor = object.syntax().text().to_string().trim() == "$this"
            && node
                .ancestors()
                .take_while(|ancestor| {
                    !matches!(
                        kind(ancestor),
                        Some(N::Closure | N::ArrowFunction | N::FunctionDecl)
                    )
                })
                .find_map(ast::MethodDecl::cast)
                .is_some_and(|method| {
                    method
                        .name()
                        .is_some_and(|name| name.name().eq_ignore_ascii_case("__construct"))
                        && self
                            .enclosing_class(method.syntax())
                            .is_some_and(|class| class.fqn.eq_ignore_ascii_case(&member.class.fqn))
                });
        if !in_constructor {
            self.problem(
                IMMUTABLE_PROPERTY_WRITE,
                name.syntax().text_range(),
                format!(
                    "Immutable property '${}' cannot be reassigned here",
                    member.name
                ),
            );
        }
    }

    /// Resolved call plus declaration, so names and attributes are bound to
    /// actual symbols rather than matching arbitrary call text.
    fn metadata_callee(&mut self, node: &PhpSyntaxNode) -> Option<(Called, Location)> {
        let callee = self.callee(node)?;
        let call = match kind(node)? {
            N::FuncCall => {
                let func = ast::FuncCall::cast(node.clone())?;
                let written = name_text(func.name()?.syntax());
                let candidates = self.names(node).resolve_function_or_constant(
                    &written,
                    rustphp_semantic::php::names::NameRole::Function,
                );
                Called::Function(self.db.first_function(&candidates)?.fqn.clone())
            }
            N::MethodCall | N::NullsafeMethodCall => {
                let receiver = self.type_of(&node.first_child()?)?.without_null();
                let name = node
                    .children()
                    .find(|n| kind(n) == Some(N::Identifier))?
                    .text()
                    .to_string();
                Called::Method(receiver, name)
            }
            N::StaticCall => {
                let class = node.first_child()?;
                let fqn = self.class_name_at(&class)?;
                let name = ast::StaticCall::cast(node.clone())?.name()?.name();
                Called::Method(PhpType::named(fqn), name)
            }
            _ => return None,
        };
        Some((call, callee.location))
    }

    fn rustphp_attribute(
        &self,
        location: &Location,
        name: &str,
        parameter: Option<usize>,
    ) -> Vec<MetaValue> {
        let Some(parse) = self.db.parse(&location.path) else {
            return Vec::new();
        };
        let root = parse.syntax_node();
        let Some(decl) = signature::declaration_at(&root, location.range) else {
            return Vec::new();
        };
        let names = NameContext::at(&root, decl.text_range().start());
        let target = match parameter {
            Some(index) => ast::FunctionLike::cast(decl)
                .and_then(|f| f.params().nth(index))
                .map(|p| p.syntax().clone()),
            None => Some(decl),
        };
        let Some(target) = target else {
            return Vec::new();
        };
        ast::children::<ast::AttributeGroup>(&target)
            .flat_map(|group| group.attributes().collect::<Vec<_>>())
            .filter(|attr| attribute_is(attr, &names, name))
            .flat_map(|attr| {
                if name == "ExpectedValues" {
                    attribute_values(&attr)
                } else {
                    vec![MetaValue::Expr("true".into())]
                }
            })
            .collect()
    }

    /// Known literal outcomes for a call. A nonliteral member makes the set
    /// unsuitable for an impossible-comparison warning.
    pub(super) fn comparison_values(&mut self, node: &PhpSyntaxNode) -> Vec<MetaValue> {
        let Some((call, location)) = self.metadata_callee(node) else {
            return Vec::new();
        };
        let mut values = self.db.meta().expected_returns(self.db, &call);
        values.extend(self.rustphp_attribute(&location, "ExpectedValues", None));
        if values.is_empty() || values.iter().any(|v| comparable(v).is_none()) {
            return Vec::new();
        }
        values.iter().filter_map(comparable).collect()
    }

    pub(super) fn pure_call(&mut self, node: &PhpSyntaxNode) -> bool {
        let Some((_, location)) = self.metadata_callee(node) else {
            return false;
        };
        !self.rustphp_attribute(&location, "Pure", None).is_empty()
    }

    pub(super) fn terminating_call(&mut self, node: &PhpSyntaxNode) -> bool {
        let Some((call, location)) = self.metadata_callee(node) else {
            return false;
        };
        self.db.meta().is_exit_point(self.db, &call)
            || !self
                .rustphp_attribute(&location, "NoReturn", None)
                .is_empty()
    }

    /// Resolve only literal/constant scalar values (and bitwise OR of known
    /// integer flags). A small depth limit prevents cyclic constants; PHP is
    /// never evaluated and unknown expressions produce no diagnostic.
    fn static_scalar(&self, raw: &str, names: &NameContext, depth: u8) -> Option<MetaValue> {
        if depth == 0 {
            return None;
        }
        let raw = raw.trim();
        if let Some(value) = literal(raw) {
            return Some(value);
        }
        let number = |text: &str| -> Option<i64> {
            let text = text.trim();
            if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                i64::from_str_radix(hex, 16).ok()
            } else if let Some(binary) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B"))
            {
                i64::from_str_radix(binary, 2).ok()
            } else {
                text.parse::<i64>().ok()
            }
        };
        if let Some(value) = number(raw) {
            return Some(MetaValue::Expr(value.to_string()));
        }
        if raw.contains('|') {
            let mut bits = 0i64;
            for part in raw.split('|') {
                let MetaValue::Expr(value) = self.static_scalar(part, names, depth - 1)? else {
                    return None;
                };
                bits |= number(&value)?;
            }
            return Some(MetaValue::Expr(bits.to_string()));
        }
        let location = if let Some((class, constant)) = raw.split_once("::") {
            // `self`/`static` would require the enclosing class; skip rather
            // than binding a constant to the caller's class incorrectly.
            if matches!(
                class.to_ascii_lowercase().as_str(),
                "self" | "static" | "parent"
            ) {
                return None;
            }
            let class = names.resolve_class_name(class);
            self.db
                .member(&PhpType::named(class), MemberKind::Constant, constant)?
                .location
        } else {
            let candidates = names.resolve_function_or_constant(raw, NameRole::Constant);
            self.db.first_constant(&candidates)?.location
        };
        let parse = self.db.parse(&location.path)?;
        let root = parse.syntax_node();
        let item = root
            .covering_element(location.range)
            .ancestors()
            .find_map(ast::ConstItem::cast)?;
        let value = item.value()?;
        let context = NameContext::at(&root, item.syntax().text_range().start());
        self.static_scalar(&value.syntax().text().to_string(), &context, depth - 1)
    }

    /// Validate only resolved calls and arguments with fully known scalar
    /// values. Named arguments use the declaration parameter names; unpacked
    /// and partial calls are deliberately excluded.
    pub(super) fn expected_parameter_value(&mut self, node: &PhpSyntaxNode) {
        let Some(args) = node.children().find_map(ast::ArgList::cast) else {
            return;
        };
        if args.is_first_class_callable() || args.is_partial_application() {
            return;
        }
        let arguments: Vec<_> = args.args().collect();
        if arguments.iter().any(|arg| arg.is_spread()) {
            return;
        }
        let Some((call, location)) = self.metadata_callee(node) else {
            return;
        };
        let Some(sig) = self.signature(&location) else {
            return;
        };
        let names = self.names(node);
        for (position, arg) in arguments.iter().enumerate() {
            let Some(value) = arg.value() else { continue };
            let index = match arg.name() {
                Some(name) => sig.params.iter().position(|p| p.name == name.name()),
                None => Some(position),
            };
            let Some(index) = index else { continue };
            let groups = self
                .db
                .meta()
                .expected_argument_groups(self.db, &call, index);
            if groups.is_empty() {
                continue;
            }
            let Some(actual) = self.static_scalar(&value.syntax().text().to_string(), &names, 5)
            else {
                continue;
            };
            let mut allowed = false;
            let mut complete = true;
            for (flags, choices) in groups {
                if choices.is_empty() {
                    complete = false;
                    break;
                }
                let mut expected = Vec::new();
                for choice in choices {
                    let raw = match choice {
                        MetaValue::String(s) if !s.contains('\\') => MetaValue::String(s),
                        MetaValue::String(_) => {
                            complete = false;
                            break;
                        }
                        MetaValue::Expr(e) => {
                            let Some(v) = self.static_scalar(&e, &names, 5) else {
                                complete = false;
                                break;
                            };
                            v
                        }
                    };
                    expected.push(raw);
                }
                if !complete {
                    break;
                }
                if flags {
                    let Some(mask) = expected.iter().try_fold(0i64, |mask, v| {
                        let MetaValue::Expr(n) = v else { return None };
                        Some(mask | n.parse::<i64>().ok()?)
                    }) else {
                        complete = false;
                        break;
                    };
                    match &actual {
                        MetaValue::Expr(n) => match n.parse::<i64>() {
                            Ok(bits) => allowed |= bits & !mask == 0,
                            Err(_) => complete = false,
                        },
                        MetaValue::String(_) => complete = false,
                    }
                } else {
                    allowed |= expected.contains(&actual);
                }
            }
            if complete && !allowed {
                self.problem(
                    UNEXPECTED_ARGUMENT_VALUE,
                    value.syntax().text_range(),
                    "Argument is outside the declared expected values".into(),
                );
            }
        }
    }
}
