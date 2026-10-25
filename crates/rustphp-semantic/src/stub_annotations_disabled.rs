//! PHP-only build: Python PEP 484 type comments and docstring annotations
//! are not interpreted. Keep the inference API for shared clients; the native
//! PHP semantic model and PHPDoc inference live in `php` instead.

use crate::{
    db::FileInfo,
    infer::Inferer,
    scope::{Binding, ScopeId},
    types::Type,
};
use rustphp_syntax::ast;
use std::sync::Arc;

impl Inferer<'_> {
    pub fn annotation_text_in_scope(
        &self,
        _file: &Arc<FileInfo>,
        _scope: ScopeId,
        _text: &str,
    ) -> Option<Type> {
        None
    }

    pub fn documentation_type_in_scope(
        &self,
        _file: &Arc<FileInfo>,
        _scope: ScopeId,
        _text: &str,
    ) -> Option<Type> {
        None
    }

    pub(crate) fn stub_parameter_type(
        &self,
        _file: &Arc<FileInfo>,
        _function: &ast::FuncDef,
        _name: &str,
    ) -> Option<Type> {
        None
    }

    pub(crate) fn stub_return_type(
        &self,
        _file: &Arc<FileInfo>,
        _function: &ast::FuncDef,
    ) -> Option<Type> {
        None
    }

    pub(crate) fn stub_binding_type(
        &self,
        _file: &Arc<FileInfo>,
        _binding: &Binding,
    ) -> Option<Type> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Analysis;
    use std::path::Path;

    #[test]
    fn python_type_comments_are_not_interpreted_without_python() {
        let db = Analysis::for_project(Path::new("/p"));
        let id = db.set_file_text(Path::new("/p/model.py"), "value = 1  # type: int\n");
        let file = db.file(id).unwrap();
        let infer = Inferer::new(&db);
        assert!(infer
            .annotation_text_in_scope(&file, ScopeId(0), "int")
            .is_none());
        assert!(infer
            .documentation_type_in_scope(&file, ScopeId(0), "int")
            .is_none());
    }
}
