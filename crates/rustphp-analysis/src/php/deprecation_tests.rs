use crate::php::{inspect_with, intentions::intentions_at, registry::DEPRECATED, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn db(declarations: &str, source: &str) -> PhpDb {
    let memory = MemorySource::new();
    memory.insert("/project/api.php", declarations);
    memory.insert("/project/use.php", source);
    PhpDb::new(Arc::new(memory))
}
#[test]
fn resolved_rustphp_reason_diagnostic_and_fix_are_live_consumers() {
    let declarations = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Api;function modern($value){} #[\@STUBNS@\Deprecated('Use modern','modern(%parametersList%)','99.0')]function old($value){}"#,
    );
    let source = "<?php namespace App;use function Api\\old as alias;alias(effect());";
    let db = db(declarations, source);
    let options = Options {
        level: Some((8, 0)),
        ..Options::default()
    };
    let problems = inspect_with(&db, Path::new("/project/use.php"), &options);
    let deprecated: Vec<_> = problems
        .iter()
        .filter(|p| p.diagnostic.code == DEPRECATED)
        .collect();
    assert_eq!(deprecated.len(), 1);
    assert!(deprecated[0].diagnostic.message.contains("Use modern"));
    assert_eq!(deprecated[0].fixes[0].edits[0].1, "\\Api\\modern(effect())");
    let offset = rustphp_core::TextSize::new(source.rfind("alias(").unwrap() as u32);
    let intentions = intentions_at(
        &db,
        Path::new("/project/use.php"),
        offset,
        &options,
        &|_| vec![],
    );
    assert!(intentions
        .iter()
        .any(|i| i.edits.iter().any(|(_, s)| s == "\\Api\\modern(effect())")));
}
#[test]
fn properties_constants_and_parameters_share_native_deprecation_diagnostics() {
    let declarations = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Api;class Service {#[\@STUBNS@\Deprecated(reason:'field reason')]public string $field;#[\@STUBNS@\Deprecated(reason:'static reason')]public static int $shared;#[\@STUBNS@\Deprecated(reason:'constant reason')]public const OLD=1;public function run(#[\@STUBNS@\Deprecated(reason:'parameter reason')]$legacy){}}"#,
    );
    let source="<?php function useApi(\\Api\\Service $service){$service->field;\\Api\\Service::OLD;\\Api\\Service::$shared;$service->run(1);}";
    let db = db(declarations, source);
    let messages: Vec<_> = inspect_with(&db, Path::new("/project/use.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == DEPRECATED)
        .map(|p| p.diagnostic.message)
        .collect();
    for reason in [
        "field reason",
        "static reason",
        "constant reason",
        "parameter reason",
    ] {
        assert!(
            messages.iter().any(|m| m.contains(reason)),
            "{reason}: {messages:?}"
        );
    }
}
#[test]
fn same_file_uses_warn_but_deprecated_scope_suppresses_uses() {
    let source = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php #[\@STUBNS@\Deprecated(reason:'old')]function old(){} function live(){old();} #[\@STUBNS@\Deprecated]function legacy(){old();}"#,
    );
    let memory = MemorySource::new();
    memory.insert("/project/use.php", source);
    let db = PhpDb::new(Arc::new(memory));
    let problems = inspect_with(&db, Path::new("/project/use.php"), &Options::default());
    assert_eq!(
        problems
            .iter()
            .filter(|p| p.diagnostic.code == DEPRECATED)
            .count(),
        1
    );
}
#[test]
fn native_since_does_not_become_a_php_version_threshold_and_false_names_do_not_warn() {
    let declarations = r#"<?php namespace Api;#[\Deprecated(message:'native reason',since:'9999')]function old(){}class Deprecated{}#[Deprecated]function current(){}"#;
    let db = db(declarations, "<?php \\Api\\old();\\Api\\current();");
    for (level, count) in [((8, 3), 0), ((8, 4), 1)] {
        let options = Options {
            level: Some(level),
            ..Options::default()
        };
        assert_eq!(
            inspect_with(&db, Path::new("/project/use.php"), &options)
                .iter()
                .filter(|p| p.diagnostic.code == DEPRECATED)
                .count(),
            count
        );
    }
}
#[test]
fn unsafe_replacement_is_a_diagnostic_without_a_quickfix() {
    let declarations = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php function modern($x,$y){}#[\@STUBNS@\Deprecated(replacement:'modern(%parameter1%,%parameter0%)')]function old($x,$y){}"#,
    );
    let db = db(declarations, "<?php old(first(),second());");
    let problems = inspect_with(&db, Path::new("/project/use.php"), &Options::default());
    let deprecated = problems
        .iter()
        .find(|p| p.diagnostic.code == DEPRECATED)
        .unwrap();
    assert!(deprecated.fixes.is_empty());
}

#[test]
fn replacement_intention_owns_forward_call_boundary_and_retains_token_end() {
    let declarations = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Api; function modern($value) {} #[\@STUBNS@\Deprecated(replacement:'modern(%parametersList%)')] function old($value) {}"#,
    );
    let source = "<?php namespace App; use function Api\\old as alias;alias(effect());";
    let db = db(declarations, source);
    let start = source.rfind("alias(").unwrap();
    for at in [start, start + "alias".len()] {
        let intentions = intentions_at(
            &db,
            Path::new("/project/use.php"),
            rustphp_core::TextSize::new(at as u32),
            &Options::default(),
            &|_| vec![],
        );
        assert!(
            intentions.iter().any(|i| i
                .edits
                .iter()
                .any(|(_, value)| value == "\\Api\\modern(effect())")),
            "caret {at}: {intentions:?}"
        );
    }
}

#[test]
fn signature_variant_until_is_not_function_removal() {
    let db = db(
        r"<?php
#[\Until('8.2')] function passthru(string $command): ?bool {}
#[\Since('8.2')] function passthru(string $command): false|null {}
",
        "<?php passthru('ls');",
    );
    for level in [(7, 4), (8, 1), (8, 2), (8, 4)] {
        let problems = inspect_with(
            &db,
            Path::new("/project/use.php"),
            &Options {
                level: Some(level),
                ..Options::default()
            },
        );
        assert!(
            !problems
                .iter()
                .any(|p| p.diagnostic.code == crate::php::registry::REMOVED_ELEMENT),
            "{level:?}: {problems:?}"
        );
    }
}
