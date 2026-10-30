use crate::php::{
    inspect_with,
    registry::{ARRAY_KEY_TYPE, REDUNDANT_CAST},
    Options,
};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};

fn ranges(code: &str, id: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/scalar-casts.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/scalar-casts.php"), &Options::default())
        .into_iter()
        .filter(|problem| problem.diagnostic.code == id)
        .map(|problem| code[problem.diagnostic.range].to_string())
        .collect()
}

#[test]
fn builtin_boolean_constants_are_certain_but_coercions_are_not_redundant() {
    let code = "<?php $a=(bool)true;$b=(bool)false;$c=(bool)\\TRUE;$d=(bool)1;$e=(bool)'true';$f=(string)false;$g=(int)true;";
    assert_eq!(ranges(code, REDUNDANT_CAST), ["(bool)", "(bool)", "(bool)"]);
}

#[test]
fn array_refinements_are_illegal_keys_while_native_key_coercions_remain_legal() {
    let code = "<?php $a=[];$a[[]]=1;$a[['nested']]=2;$a[true]=3;$a[null]=4;$a[1.0]=5;$a['01']=6;";
    assert_eq!(ranges(code, ARRAY_KEY_TYPE), ["[]", "['nested']"]);
}
