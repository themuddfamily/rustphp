//! Array syntax invokes the indexed global ArrayAccess contract. Namespaced
//! lookalikes, mixin-only methods and ambiguous declarations are not evidence.
use super::{
    db::MemberRef,
    model::{ClassKind, Visibility},
    MemberKind, PhpDb, PhpType,
};
impl PhpDb {
    pub fn array_access_method(&self, receiver: &PhpType, name: &str) -> Option<MemberRef> {
        if !matches!(
            name,
            "offsetGet" | "offsetSet" | "offsetExists" | "offsetUnset"
        ) {
            return None;
        }
        // hierarchy() also contains @mixin delegates. Only physical native
        // extends/implements edges prove that array syntax invokes this API.
        let PhpType::Named { fqn, .. } = receiver else {
            return None;
        };
        let mut pending = vec![fqn.clone()];
        let mut seen = std::collections::HashSet::new();
        let mut proven = false;
        while let Some(name) = pending.pop() {
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            if seen.len() > 128 {
                return None;
            }
            // An undeclared supertype proves nothing; a duplicated one is
            // ambiguous evidence for the whole receiver.
            let declarations = self.class_declaration_files(&name).len();
            if declarations > 1 {
                return None;
            }
            let Some(class) = self.class(&name).filter(|_| declarations == 1) else {
                continue;
            };
            if class.fqn.eq_ignore_ascii_case("ArrayAccess") && class.kind == ClassKind::Interface {
                proven = true;
                break;
            }
            pending.extend(class.parent.iter().chain(&class.interfaces).cloned());
        }
        if !proven {
            return None;
        }
        let hierarchy = self.hierarchy(receiver);
        let interface = hierarchy.iter().find(|(class, _)| {
            class.fqn.eq_ignore_ascii_case("ArrayAccess") && class.kind == ClassKind::Interface
        })?;
        if self.class_declaration_files(&interface.0.fqn).len() != 1
            || hierarchy
                .iter()
                .any(|(class, _)| self.class_declaration_files(&class.fqn).len() != 1)
        {
            return None;
        }
        let member = self.member(receiver, MemberKind::Method, name)?;
        if member.magic
            || member.is_static
            || member.visibility != Visibility::Public
            || !hierarchy
                .iter()
                .any(|(class, _)| class.fqn.eq_ignore_ascii_case(&member.class.fqn))
        {
            return None;
        }
        member.method.as_ref()?;
        Some(member)
    }
}
#[cfg(test)]
#[path = "generic_offsets_tests.rs"]
mod tests;
