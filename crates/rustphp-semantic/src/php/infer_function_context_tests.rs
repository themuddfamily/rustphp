use super::*;
use crate::php::{
    db::{FunctionContext, MemorySource, PhpExtension},
    query,
};
use std::{path::Path, sync::Mutex};

#[derive(Default)]
struct Contexts(Mutex<Vec<std::path::PathBuf>>);
impl PhpExtension for Contexts {
    fn function_context(
        &self,
        _: &PhpDb,
        path: &Path,
        _: &PhpSyntaxNode,
    ) -> Option<FunctionContext> {
        self.0.lock().unwrap().push(path.to_path_buf());
        Some(FunctionContext {
            this_type: Some(PhpType::named("FrameworkContext")),
            parameters: vec![Some(PhpType::String)],
            bound_scope: None,
        })
    }
}
fn queried(source: &str) -> (PhpType, Arc<Contexts>) {
    let offset = source.find("/*query*/").unwrap();
    let source = source.replace("/*query*/", "");
    let files = MemorySource::new();
    files.insert("/real/project/context.php", &source);
    let db = PhpDb::new(Arc::new(files));
    let provider = Arc::new(Contexts::default());
    db.add_extension(provider.clone());
    let ty = query::type_at(
        &db,
        Path::new("/real/project/context.php"),
        TextSize::new(offset as u32),
    )
    .unwrap();
    (ty, provider)
}
#[test]
fn live_query_passes_exact_file_and_applies_untyped_function_and_closure_contexts() {
    for source in [
        "<?php function subject($value) { return /*query*/$value; }",
        "<?php $callback=function($value) { return /*query*/$value; };",
        "<?php $callback=fn($value)=>/*query*/$value;",
    ] {
        let (ty, provider) = queried(source);
        assert_eq!(ty, PhpType::String);
        assert!(provider
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|path| path == Path::new("/real/project/context.php")));
    }
    assert_eq!(
        queried("<?php $callback=function() { return /*query*/$this; };").0,
        PhpType::named("FrameworkContext")
    );
}
#[test]
fn source_types_explicit_mixed_and_static_or_real_this_bindings_win() {
    for (source, expected) in [
        ("<?php function subject(int $value) {return /*query*/$value;}", PhpType::Int),
        ("<?php function subject(mixed $value) {return /*query*/$value;}", PhpType::Mixed),
        ("<?php /** @param mixed $value */ function subject($value) {return /*query*/$value;}", PhpType::Mixed),
        ("<?php /** @param bool $value */ function subject($value) {return /*query*/$value;}", PhpType::Bool),
        ("<?php $f=static function() {return /*query*/$this;};", PhpType::Mixed),
        ("<?php $f=static fn()=>/*query*/$this;", PhpType::Mixed),
        ("<?php class RealContext { function subject() {$f=function() {return /*query*/$this;};}}", PhpType::named("RealContext")),
        ("<?php class RealContext { static function subject() {$f=function() {return /*query*/$this;};}}", PhpType::Mixed),
    ] {
        assert_eq!(queried(source).0, expected, "{source}");
    }
}
#[test]
fn pathless_analyzer_does_not_invoke_source_context_providers() {
    let source = MemorySource::new();
    source.insert(
        "/synthetic.php",
        "<?php function subject($value) {return $value;}",
    );
    let db = PhpDb::new(Arc::new(source));
    let provider = Arc::new(Contexts::default());
    db.add_extension(provider.clone());
    let root = db.parse(Path::new("/synthetic.php")).unwrap().syntax_node();
    let function = root.descendants().find_map(FunctionLike::cast).unwrap();
    let mut analyzer = Analyzer::new(&db, NameContext::default(), None);
    assert_eq!(analyzer.function(&function, Env::default()), PhpType::Mixed);
    assert!(provider.0.lock().unwrap().is_empty());
}

#[test]
fn inferred_callee_uses_its_own_real_file_path() {
    let files = MemorySource::new();
    let source = "<?php function subject() { return helper(); }";
    files.insert("/caller.php", source);
    files.insert(
        "/callee.php",
        "<?php function helper($value) { return $value; }",
    );
    let db = PhpDb::new(Arc::new(files));
    let provider = Arc::new(Contexts::default());
    db.add_extension(provider.clone());
    let root = db.parse(Path::new("/caller.php")).unwrap().syntax_node();
    let function = root.descendants().find_map(FunctionLike::cast).unwrap();
    let mut analyzer =
        Analyzer::at_path(&db, NameContext::default(), None, Path::new("/caller.php"));
    assert_eq!(
        analyzer.function(&function, Env::default()),
        PhpType::String
    );
    let paths = provider.0.lock().unwrap();
    assert!(paths.iter().any(|path| path == Path::new("/caller.php")));
    assert!(paths.iter().any(|path| path == Path::new("/callee.php")));
}
