//! Enum providers share the pure captured model with control-flow matching.
use super::*;
use crate::enum_authority::{self, EnumModel};

impl Inferer<'_> {
    fn captured_enum_model(&self, class: &ClassRef) -> Option<EnumModel> {
        let root = self.db.file(class.file)?;
        let captures = RefCell::new(vec![root.clone()]);
        let bytes = std::cell::Cell::new(root.text.len());
        let edges = std::cell::Cell::new(0usize);
        let import = |from: &FileInfo, id: BindingId| {
            if edges.get() >= 128 {
                return None;
            }
            edges.set(edges.get() + 1);
            let BindingKind::Import(import) = &from.scopes.binding(id).kind else {
                return None;
            };
            let target = self.db.module_relative(
                from,
                import.level,
                import.module.trim_start_matches('.'),
            )?;
            let mut captured = captures.borrow_mut();
            if !captured.iter().any(|file| file.id == target.id) {
                if captured.len() >= 32
                    || bytes.get().saturating_add(target.text.len()) > 4 * 1024 * 1024
                {
                    return None;
                }
                bytes.set(bytes.get() + target.text.len());
                captured.push(target.clone());
            }
            Some(target)
        };
        let model = enum_authority::model(&root, class, &import)?;
        let query = self.enum_query_file.borrow().clone();
        if let Some(query) = query {
            if !enum_authority::namespace_intact(&query, &model) {
                return None;
            }
            if !captures.borrow().iter().any(|old| old.id == query.id) {
                if captures.borrow().len() >= 32
                    || bytes.get().saturating_add(query.text.len()) > 4 * 1024 * 1024
                {
                    return None;
                }
                captures.borrow_mut().push(query);
            }
        }
        let current = captures.borrow().iter().all(|file| {
            self.db
                .file(file.id)
                .is_some_and(|current| Arc::ptr_eq(file, &current))
        });
        current.then_some(model)
    }
    pub fn enum_member_value(&self, class: &ClassRef, name: &str) -> Option<Type> {
        self.captured_enum_model(class)?
            .member(name)
            .map(Type::Literal)
    }
    pub(super) fn enum_value_attribute(
        &self,
        class: &ClassRef,
        member: &str,
        name: &str,
    ) -> Option<Type> {
        let model = self.captured_enum_model(class)?;
        match name {
            "value" => model.underlying(member).map(Type::Literal),
            "name" => Some(Type::Literal(LiteralValue::Str(member.into()))),
            _ => None,
        }
    }
    pub(super) fn enum_primitive_value(
        &self,
        class: &ClassRef,
        member: &str,
    ) -> Option<LiteralValue> {
        self.captured_enum_model(class)?.primitive(member)
    }
    pub fn enum_member_values(&self, class: &ClassRef) -> Option<Vec<Type>> {
        Some(
            self.captured_enum_model(class)?
                .values()
                .into_iter()
                .map(Type::Literal)
                .collect(),
        )
    }
    pub fn enum_pattern_equal(
        &self,
        left: &LiteralValue,
        right: &LiteralValue,
        singleton: bool,
    ) -> Option<bool> {
        enum_authority::pattern_equal(left, right, singleton, &|class| {
            self.captured_enum_model(class)
        })
    }
    pub(super) fn enum_attribute(&self, class: &ClassRef, name: &str) -> Option<Type> {
        let file = self.db.file(class.file)?;
        let declaration = file
            .parse
            .syntax_node()
            .token_at_offset(class.range.start())
            .right_biased()?
            .parent_ancestors()
            .take(64)
            .find_map(ast::ClassDef::cast)?;
        if declaration.text_range() != class.range || declaration.name_text() != class.name.as_str()
        {
            return None;
        }
        let bases = declaration.bases();
        if bases.len() != 1 {
            return None;
        }
        let (owner, base) = enum_authority::resolve_class(&file, &bases[0], &|from, id| {
            let BindingKind::Import(import) = &from.scopes.binding(id).kind else {
                return None;
            };
            self.db
                .module_relative(from, import.level, import.module.trim_start_matches('.'))
        })?;
        let owner = owner.as_deref().unwrap_or(&file);
        if !owner.is_stub
            || owner.path != std::path::Path::new("<typeshed>/enum.pyi")
            || !matches!(base.name.as_str(), "Enum" | "IntEnum" | "StrEnum")
        {
            return None;
        }
        let body = declaration.body()?;
        let mut count = 0;
        for statement in body.statements().take(257) {
            count += 1;
            if let ast::Stmt::Assign(assign) = statement {
                if assign.targets().iter().any(
                    |target| matches!(target,ast::Expr::Name(value) if value.name_text()==name),
                ) {
                    return Some(self.enum_member_value(class, name).unwrap_or(Type::Unknown));
                }
            }
        }
        if count > 256 {
            return Some(Type::Unknown);
        }
        None
    }
}
