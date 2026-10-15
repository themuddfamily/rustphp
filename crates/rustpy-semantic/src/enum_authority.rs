//! Pure enum identities over a bounded, caller-owned source world.
use crate::{
    db::FileInfo,
    scope::{BindingId, BindingKind},
    types::{ClassRef, LiteralValue},
};
use rustpy_core::TextSize;
use rustpy_syntax::{
    ast::{self, AstNode},
    SyntaxKind,
};
use smol_str::SmolStr;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Enum,
    Int,
    Str,
    Flag,
    IntFlag,
}
#[derive(Clone)]
pub struct EnumModel {
    pub class: ClassRef,
    flavor: Flavor,
    entries: Vec<(SmolStr, SmolStr, LiteralValue)>,
}
impl EnumModel {
    pub fn is_flag(&self) -> bool {
        matches!(self.flavor, Flavor::Flag | Flavor::IntFlag)
    }
    pub fn is_int_flag(&self) -> bool {
        self.flavor == Flavor::IntFlag
    }
    pub fn values(&self) -> Vec<LiteralValue> {
        self.entries
            .iter()
            .filter(|(name, canonical, _)| name == canonical)
            .map(|(_, member, _)| LiteralValue::EnumMember {
                class: self.class.clone(),
                member: member.clone(),
            })
            .collect()
    }
    pub fn member(&self, name: &str) -> Option<LiteralValue> {
        let (_, member, _) = self.entries.iter().find(|(key, _, _)| key == name)?;
        Some(LiteralValue::EnumMember {
            class: self.class.clone(),
            member: member.clone(),
        })
    }
    pub fn underlying(&self, name: &str) -> Option<LiteralValue> {
        self.entries
            .iter()
            .find(|(key, _, _)| key == name)
            .map(|(_, _, value)| value.clone())
    }
    pub fn primitive(&self, name: &str) -> Option<LiteralValue> {
        if matches!(self.flavor, Flavor::Enum | Flavor::Flag) {
            return None;
        }
        self.entries
            .iter()
            .find(|(key, _, _)| key == name)
            .map(|(_, _, value)| value.clone())
    }
}

/// Resolves only physical class declarations and captured import/assignment aliases.
pub fn resolve_class(
    file: &FileInfo,
    expression: &ast::Expr,
    imports: &impl Fn(&FileInfo, BindingId) -> Option<Arc<FileInfo>>,
) -> Option<(Option<Arc<FileInfo>>, ClassRef)> {
    resolve(file, expression, imports, 0, &mut 256)
}
fn resolve(
    file: &FileInfo,
    expression: &ast::Expr,
    imports: &impl Fn(&FileInfo, BindingId) -> Option<Arc<FileInfo>>,
    depth: usize,
    budget: &mut usize,
) -> Option<(Option<Arc<FileInfo>>, ClassRef)> {
    if depth >= 16 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let expression = expression.clone().unparen();
    let (from, name, cutoff) = match &expression {
        ast::Expr::Name(name) => (None, name.name_text(), expression.text_range().start()),
        ast::Expr::Attribute(attribute) => {
            let ast::Expr::Name(module) = attribute.object()?.unparen() else {
                return None;
            };
            let ids = file.scopes.resolve(
                file.scopes.scope_at(module.text_range().start()),
                &module.name_text(),
            )?;
            if ids.len() != 1 {
                return None;
            }
            let binding = file.scopes.binding(ids[0]);
            let BindingKind::Import(import) = &binding.kind else {
                return None;
            };
            if import.name.is_some() || binding.range.start() >= expression.text_range().start() {
                return None;
            }
            (
                Some(imports(file, ids[0])?),
                attribute.attr_text(),
                TextSize::new(u32::MAX),
            )
        }
        _ => return None,
    };
    let from_owner = from;
    let from = from_owner.as_deref().unwrap_or(file);
    let scope = if from.id == file.id {
        let mut scope = from.scopes.scope_at(expression.text_range().start());
        if let Some(class) = expression
            .syntax()
            .ancestors()
            .take(32)
            .find_map(ast::ClassDef::cast)
        {
            if class
                .body()
                .is_some_and(|body| expression.text_range().end() <= body.text_range().start())
                && from.scopes.scope(scope).kind == crate::scope::ScopeKind::Class
            {
                scope = from.scopes.scope(scope).parent?;
            }
        }
        scope
    } else {
        from.scopes.module_scope()
    };
    let ids = from.scopes.resolve(scope, &name)?;
    if ids.len() != 1 {
        return None;
    }
    let binding = from.scopes.binding(ids[0]);
    if binding.range.start() >= cutoff {
        return None;
    }
    match &binding.kind {
        BindingKind::Class => Some((
            from_owner.clone(),
            ClassRef {
                file: from.id,
                range: binding.node_range,
                name: binding.name.clone(),
            },
        )),
        BindingKind::Import(import) => imported_class(
            imports(from, ids[0])?,
            import.name.as_deref()?,
            imports,
            depth + 1,
            budget,
        ),
        BindingKind::Assignment => {
            let range = binding.value?;
            let node = from.parse.syntax_node().covering_element(range);
            let expr = node
                .as_node()
                .cloned()
                .or_else(|| node.parent())?
                .ancestors()
                .take(32)
                .find(|node| node.text_range() == range)
                .and_then(ast::Expr::cast)?;
            let (owner, class) = resolve(from, &expr, imports, depth + 1, budget)?;
            Some((owner.or(from_owner), class))
        }
        _ => None,
    }
}

pub fn model(
    file: &FileInfo,
    class: &ClassRef,
    imports: &impl Fn(&FileInfo, BindingId) -> Option<Arc<FileInfo>>,
) -> Option<EnumModel> {
    if file.id != class.file || file.text.len() > 4 * 1024 * 1024 {
        return None;
    }
    let declaration = file
        .parse
        .syntax_node()
        .token_at_offset(class.range.start())
        .right_biased()?
        .parent_ancestors()
        .take(64)
        .find_map(ast::ClassDef::cast)?;
    if declaration.text_range() != class.range
        || declaration.name_text() != class.name.as_str()
        || declaration.decorators().next().is_some()
        || declaration.text_range().len() > TextSize::new(65_536)
    {
        return None;
    }
    let arguments = declaration.arguments()?;
    let args: Vec<_> = arguments.args().take(3).collect();
    if args.len() != 1 || !matches!(args[0], ast::AnyArg::Positional(_)) {
        return None;
    }
    let bases = declaration.bases();
    if bases.len() != 1 {
        return None;
    }
    let (owner, base) = resolve_class(file, &bases[0], imports)?;
    let owner = owner.as_deref().unwrap_or(file);
    if !owner.is_stub || owner.path != std::path::Path::new("<typeshed>/enum.pyi") {
        return None;
    }
    let flavor = match base.name.as_str() {
        "Enum" => Flavor::Enum,
        "IntEnum" => Flavor::Int,
        "StrEnum" => Flavor::Str,
        "Flag" => Flavor::Flag,
        "IntFlag" => Flavor::IntFlag,
        _ => return None,
    };
    let mut model = EnumModel {
        class: class.clone(),
        flavor,
        entries: Vec::new(),
    };
    let body = declaration.body()?;
    for statement in body.statements().take(257) {
        match statement {
            ast::Stmt::Assign(assign) => {
                let targets = assign.targets();
                if targets.len() != 1 {
                    return None;
                }
                let ast::Expr::Name(name) = targets[0].clone().unparen() else {
                    return None;
                };
                let name = name.name_text();
                if name.starts_with("__") && name.ends_with("__") {
                    continue;
                }
                if name.starts_with('_') && name.ends_with('_') {
                    return None;
                }
                if model.entries.len() >= 128
                    || model.entries.iter().any(|(old, _, _)| old == name.as_str())
                {
                    return None;
                }
                let value = assign.value()?.unparen();
                let primitive = if let ast::Expr::Call(call) = &value {
                    if call.arg_list()?.args().next().is_some() {
                        return None;
                    }
                    let (owner, constructor) = resolve_class(file, &call.callee()?, imports)?;
                    let owner = owner.as_deref().unwrap_or(file);
                    if !owner.is_stub
                        || owner.path != std::path::Path::new("<typeshed>/enum.pyi")
                        || constructor.name != "auto"
                    {
                        return None;
                    }
                    if flavor == Flavor::Str {
                        LiteralValue::Str(name.to_lowercase().into())
                    } else {
                        let mut maximum: Option<i64> = None;
                        for (_, _, old) in &model.entries {
                            let number = match old {
                                LiteralValue::Int(value) => *value,
                                LiteralValue::Bool(value) => i64::from(*value),
                                _ => return None,
                            };
                            maximum = Some(maximum.map_or(number, |old| old.max(number)));
                        }
                        let next = if model.is_flag() {
                            let maximum = u64::try_from(maximum.unwrap_or(0)).ok()?;
                            let power = maximum.checked_next_power_of_two()?;
                            let power = if power <= maximum {
                                power.checked_mul(2)?
                            } else {
                                power
                            };
                            i64::try_from(power).ok()?
                        } else {
                            maximum.map_or(Some(1), |maximum| maximum.checked_add(1))?
                        };
                        LiteralValue::Int(next)
                    }
                } else if let ast::Expr::Name(alias) = &value {
                    model
                        .entries
                        .iter()
                        .find(|(old, _, _)| old == alias.name_text().as_str())?
                        .2
                        .clone()
                } else {
                    initializer(&value, &model, 0, &mut 512)?
                };
                if (matches!(flavor, Flavor::Int | Flavor::Flag | Flavor::IntFlag)
                    && !matches!(primitive, LiteralValue::Int(_) | LiteralValue::Bool(_)))
                    || (flavor == Flavor::Str && !matches!(primitive, LiteralValue::Str(_)))
                {
                    return None;
                }
                let canonical = model
                    .entries
                    .iter()
                    .find(|(_, _, old)| primitive_equal(old, &primitive))
                    .map(|(_, canonical, _)| canonical.clone())
                    .unwrap_or_else(|| name.clone().into());
                model.entries.push((name.into(), canonical, primitive));
            }
            ast::Stmt::FuncDef(function) => {
                if matches!(
                    function.name_text().as_str(),
                    "__new__"
                        | "__init__"
                        | "__eq__"
                        | "__ne__"
                        | "__hash__"
                        | "__getattribute__"
                        | "__getattr__"
                        | "__setattr__"
                        | "__index__"
                        | "__or__"
                        | "__and__"
                        | "__xor__"
                        | "__invert__"
                        | "_missing_"
                        | "_generate_next_value_"
                        | "name"
                        | "value"
                ) || function.decorators().next().is_some()
                {
                    return None;
                }
            }
            ast::Stmt::Pass(_) => {}
            ast::Stmt::Expr(expr) if matches!(expr.expr(), Some(ast::Expr::String(_))) => {}
            _ => return None,
        }
    }
    if body.statements().take(257).count() > 256 || model.entries.is_empty() {
        return None;
    }
    namespace_intact(file, &model).then_some(model)
}

/// Applies the same captured namespace-retirement policy to the querying file.
pub fn namespace_intact(file: &FileInfo, model: &EnumModel) -> bool {
    if file.text.len() > 4 * 1024 * 1024 {
        return false;
    }
    // Any visible namespace store with a relevant slot retires the model. This
    // intentionally over-approximates receivers rather than guessing aliases.
    let mut nodes = 0;
    for node in file.parse.syntax_node().descendants() {
        nodes += 1;
        if nodes > 16_384 {
            return false;
        }
        let targets = match ast::Stmt::cast(node.clone()) {
            Some(ast::Stmt::Assign(assign)) => assign.targets(),
            Some(ast::Stmt::AnnAssign(assign)) => assign.target().into_iter().collect(),
            Some(ast::Stmt::AugAssign(assign)) => assign.target().into_iter().collect(),
            Some(ast::Stmt::Del(delete)) => delete.targets(),
            _ => Vec::new(),
        };
        for target in targets {
            for node in target.syntax().descendants().take(258) {
                nodes += 1;
                if nodes > 16_384 {
                    return false;
                }
                if let Some(attribute) = ast::AttributeExpr::cast(node) {
                    let member = attribute.attr_text();
                    if matches!(
                        member.as_str(),
                        "Enum"
                            | "IntEnum"
                            | "StrEnum"
                            | "Flag"
                            | "IntFlag"
                            | "auto"
                            | "__new__"
                            | "__eq__"
                            | "__ne__"
                    ) || model
                        .entries
                        .iter()
                        .any(|(name, _, _)| name == member.as_str())
                    {
                        return false;
                    }
                }
            }
            if target.syntax().descendants().take(258).count() > 257 {
                return false;
            }
        }
    }
    true
}

fn primitive(expression: &ast::Expr) -> Option<LiteralValue> {
    if expression.text_range().len() > TextSize::new(4096) {
        return None;
    }
    match expression {
        ast::Expr::Literal(value) => match value.kind()? {
            SyntaxKind::TRUE_KW => Some(LiteralValue::Bool(true)),
            SyntaxKind::FALSE_KW => Some(LiteralValue::Bool(false)),
            SyntaxKind::INT_NUMBER => {
                let text = value.syntax().text().to_string().replace('_', "");
                let (radix, digits) = if let Some(x) =
                    text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
                {
                    (16, x)
                } else if let Some(x) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B"))
                {
                    (2, x)
                } else if let Some(x) = text.strip_prefix("0o").or_else(|| text.strip_prefix("0O"))
                {
                    (8, x)
                } else {
                    (10, text.as_str())
                };
                Some(LiteralValue::Int(i64::from_str_radix(digits, radix).ok()?))
            }
            _ => None,
        },
        ast::Expr::Unary(value) => {
            let operand = primitive(&value.operand()?.unparen())?;
            match (value.op()?.kind(), operand) {
                (SyntaxKind::MINUS, LiteralValue::Int(value)) => {
                    Some(LiteralValue::Int(value.checked_neg()?))
                }
                (SyntaxKind::PLUS, LiteralValue::Int(value)) => Some(LiteralValue::Int(value)),
                _ => None,
            }
        }
        ast::Expr::String(value) => {
            match rustpy_syntax::string_literal::string(&value.syntax().text().to_string()).ok()? {
                rustpy_syntax::string_literal::Decoded::Text(text, _) => {
                    Some(LiteralValue::Str(text.into()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
fn primitive_equal(a: &LiteralValue, b: &LiteralValue) -> bool {
    match (a, b) {
        (LiteralValue::Int(a), LiteralValue::Bool(b))
        | (LiteralValue::Bool(b), LiteralValue::Int(a)) => *a == i64::from(*b),
        _ => a == b,
    }
}

/// Class prefix from a dotted match pattern; no synthetic expressions or inference.
pub fn resolve_class_names(
    file: &FileInfo,
    scope: crate::scope::ScopeId,
    names: &[String],
    imports: &impl Fn(&FileInfo, BindingId) -> Option<Arc<FileInfo>>,
) -> Option<(Option<Arc<FileInfo>>, ClassRef)> {
    if names.is_empty() || names.len() > 2 || names.iter().any(|name| name.len() > 4096) {
        return None;
    }
    let ids = file.scopes.resolve(scope, &names[0])?;
    if ids.len() != 1 {
        return None;
    }
    let binding = file.scopes.binding(ids[0]);
    if names.len() == 2 {
        let BindingKind::Import(import) = &binding.kind else {
            return None;
        };
        if import.name.is_some() {
            return None;
        }
        return imported_class(imports(file, ids[0])?, &names[1], imports, 0, &mut 256);
    }
    match &binding.kind {
        BindingKind::Class => Some((
            None,
            ClassRef {
                file: file.id,
                range: binding.node_range,
                name: binding.name.clone(),
            },
        )),
        BindingKind::Import(import) => imported_class(
            imports(file, ids[0])?,
            import.name.as_deref()?,
            imports,
            0,
            &mut 256,
        ),
        BindingKind::Assignment => {
            let range = binding.value?;
            let element = file.parse.syntax_node().covering_element(range);
            let expression = element
                .as_node()
                .cloned()
                .or_else(|| element.parent())?
                .ancestors()
                .take(32)
                .find(|node| node.text_range() == range)
                .and_then(ast::Expr::cast)?;
            resolve_class(file, &expression, imports)
        }
        _ => None,
    }
}

/// Equality of supported enum atoms in this captured world. Unknown models do
/// not turn into inequality, which would incorrectly remove residual cases.
pub fn pattern_equal(
    left: &LiteralValue,
    right: &LiteralValue,
    singleton: bool,
    models: &impl Fn(&ClassRef) -> Option<EnumModel>,
) -> Option<bool> {
    for value in [left, right] {
        if let LiteralValue::EnumMember { class, member } = value {
            let model = models(class)?;
            if model.member(member).as_ref() != Some(value) {
                return None;
            }
        }
    }
    if left == right {
        return Some(true);
    }
    if singleton {
        return Some(false);
    }
    let primitive = |value: &LiteralValue| -> Option<LiteralValue> {
        match value {
            LiteralValue::EnumMember { class, member } => models(class)?.primitive(member),
            _ => Some(value.clone()),
        }
    };
    match (primitive(left), primitive(right)) {
        (Some(a), Some(b)) => Some(primitive_equal(&a, &b)),
        _ => Some(false),
    }
}

fn imported_class(
    target: Arc<FileInfo>,
    name: &str,
    imports: &impl Fn(&FileInfo, BindingId) -> Option<Arc<FileInfo>>,
    depth: usize,
    budget: &mut usize,
) -> Option<(Option<Arc<FileInfo>>, ClassRef)> {
    if depth >= 16 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let ids = target
        .scopes
        .bindings_in(target.scopes.module_scope(), name);
    if ids.len() != 1 {
        return None;
    }
    let id = ids[0];
    let definition = target.scopes.binding(id);
    match &definition.kind {
        BindingKind::Class => Some((
            Some(target.clone()),
            ClassRef {
                file: target.id,
                range: definition.node_range,
                name: definition.name.clone(),
            },
        )),
        BindingKind::Import(import) => imported_class(
            imports(&target, id)?,
            import.name.as_deref()?,
            imports,
            depth + 1,
            budget,
        ),
        BindingKind::Assignment => {
            let range = definition.value?;
            let element = target.parse.syntax_node().covering_element(range);
            let expression = element
                .as_node()
                .cloned()
                .or_else(|| element.parent())?
                .ancestors()
                .take(32)
                .find(|node| node.text_range() == range)
                .and_then(ast::Expr::cast)?;
            let (owner, class) = resolve(&target, &expression, imports, depth + 1, budget)?;
            Some((owner.or(Some(target)), class))
        }
        _ => None,
    }
}

fn initializer(
    expression: &ast::Expr,
    model: &EnumModel,
    depth: usize,
    budget: &mut usize,
) -> Option<LiteralValue> {
    if depth >= 16 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let expression = expression.clone().unparen();
    if let ast::Expr::Name(name) = &expression {
        return model.underlying(&name.name_text());
    }
    if let ast::Expr::Binary(binary) = &expression {
        let left = initializer(&binary.lhs()?, model, depth + 1, budget)?;
        let right = initializer(&binary.rhs()?, model, depth + 1, budget)?;
        let integer = |value| match value {
            LiteralValue::Int(value) => Some(value),
            LiteralValue::Bool(value) => Some(i64::from(value)),
            _ => None,
        };
        let a = integer(left)?;
        let b = integer(right)?;
        let value = match binary.op()?.kind() {
            SyntaxKind::PIPE => a | b,
            SyntaxKind::AMP => a & b,
            SyntaxKind::CARET => a ^ b,
            SyntaxKind::PLUS => a.checked_add(b)?,
            SyntaxKind::MINUS => a.checked_sub(b)?,
            SyntaxKind::STAR => a.checked_mul(b)?,
            SyntaxKind::SHL => a.checked_shl(u32::try_from(b).ok()?)?,
            SyntaxKind::SHR => a.checked_shr(u32::try_from(b).ok()?)?,
            _ => return None,
        };
        return Some(LiteralValue::Int(value));
    }
    primitive(&expression)
}
