use super::*;
fn info(version: u32, sapi: &str) -> crate::php::probe::PhpInfo {
    crate::php::probe::PhpInfo {
        version_id: version,
        sapi: sapi.into(),
        extensions: vec!["Core".into(), "intl".into()],
        zend_extensions: vec!["Zend OPcache".into()],
        ..Default::default()
    }
}
#[test]
fn php85_directives_have_completion_docs_types_and_exact_release_gates() {
    for (name, value, kind) in [
        ("fatal_error_backtraces", "Off", ValueKind::Bool),
        ("max_memory_limit", "512M", ValueKind::Size),
        ("opcache.file_cache_read_only", "On", ValueKind::Bool),
        ("fastcgi.script_path_encoded", "Off", ValueKind::Bool),
    ] {
        let before = info(80499, "fpm-fcgi");
        let after = info(80500, "fpm-fcgi");
        let old = DirectiveContext::for_probe(&before, Path::new("php.ini"));
        let new = DirectiveContext::for_probe(&after, Path::new("php.ini"));
        assert!(complete_for(name, name.len(), old).is_empty(), "{name}");
        assert!(complete_for(name, name.len(), new)
            .iter()
            .any(|item| item.label == name));
        let text = format!("{name}={value}");
        assert!(validate_for(&text, old)
            .iter()
            .any(|problem| problem.message.contains("requires PHP 8.5")));
        assert!(validate_for(&text, new).is_empty(), "{name}");
        assert_eq!(directive(name).unwrap().kind, kind);
        assert!(directive_at_for(&text, 2, new)
            .unwrap()
            .documentation_for(new)
            .contains("8.5"));
    }
    let runtime = info(80500, "cli");
    let cli = DirectiveContext::for_probe(&runtime, Path::new("php.ini"));
    assert!(validate_for("fastcgi.script_path_encoded=On", cli)[0]
        .message
        .contains("FPM"));
    assert!(validate_for("fatal_error_backtraces=maybe", cli)[0]
        .message
        .contains("On or Off"));
    assert!(validate_for("max_memory_limit=lots", cli)[0]
        .message
        .contains("size"));
    let user = DirectiveContext::for_probe(&runtime, Path::new(".user.ini"));
    assert!(validate_for("max_memory_limit=1G", user)[0]
        .message
        .contains("cannot be set in .user.ini"));
}
#[test]
fn removals_deprecations_builtin_modules_and_conditional_sapi_warnings_stay_distinct() {
    let old = info(80499, "cli");
    let modern = info(80500, "cli");
    let old = DirectiveContext::for_probe(&old, Path::new("php.ini"));
    let new = DirectiveContext::for_probe(&modern, Path::new("php.ini"));
    assert!(validate_for("disable_classes=UnsafeClass", old).is_empty());
    assert!(validate_for("disable_classes=UnsafeClass", new)[0]
        .message
        .contains("removed in PHP 8.5"));
    assert!(complete_for("disable_classes", 15, new).is_empty());
    for name in ["report_memleaks", "intl.error_level"] {
        assert!(validate_for(&format!("{name}=0"), old).is_empty());
        assert!(validate_for(&format!("{name}=0"), new)[0]
            .message
            .contains("Deprecated in PHP 8.5"));
        assert!(complete_for(name, name.len(), new)
            .iter()
            .any(|item| item.label == name));
        assert!(directive(name)
            .unwrap()
            .documentation_for(new)
            .contains("Deprecated in PHP 8.5"));
    }
    for module in [
        "opcache.so",
        "/usr/lib/php/opcache.so",
        r"C:\php\ext\php_opcache.dll",
    ] {
        let text = format!("zend_extension={module}");
        assert!(validate_for(&text, old).is_empty());
        assert!(validate_for(&text, new)[0]
            .message
            .contains("built into PHP 8.5"));
    }
    assert!(validate_for("zend_extension=xdebug.so", new).is_empty());
    assert!(validate_for("register_argc_argv=On", new).is_empty());
    let fpm = info(80500, "fpm-fcgi");
    let fpm = DirectiveContext::for_probe(&fpm, Path::new("php.ini"));
    assert!(validate_for("register_argc_argv=On", fpm)[0]
        .message
        .contains("non-CLI"));
    assert!(validate_for("register_argc_argv=Off", fpm).is_empty());
}
#[test]
fn current_branch_patch_backports_do_not_leak_into_earlier_minor_releases() {
    let name = "memory_hard_limit_percent";
    for (before, after) in [
        (80234, 80235),
        (80335, 80336),
        (80426, 80427),
        (80511, 80512),
    ] {
        let old = info(before, "cli");
        let new = info(after, "cli");
        let old = DirectiveContext::for_probe(&old, Path::new("php.ini"));
        let new = DirectiveContext::for_probe(&new, Path::new("php.ini"));
        assert!(complete_for(name, name.len(), old).is_empty());
        assert!(complete_for(name, name.len(), new)
            .iter()
            .any(|item| item.label == name));
        let diagnostic = &validate_for(&format!("{name}=150"), old)[0].message;
        assert!(diagnostic.contains(&(after % 100).to_string()));
        for value in ["100", "150", "-1"] {
            assert!(validate_for(&format!("{name}={value}"), new).is_empty());
        }
        for value in ["99", "0", "-2", "", "150M"] {
            assert!(validate_for(&format!("{name}={value}"), new)[0]
                .message
                .contains("at least 100"));
        }
        assert!(validate_for(&format!("{name}=${{PERCENT}}"), new).is_empty());
    }
}
#[test]
fn contextual_defaults_and_unknown_probe_fallback_never_mutate_the_bundled_catalog() {
    let old = info(80499, "cli");
    let new = info(80500, "cli");
    let old = DirectiveContext::for_probe(&old, Path::new("php.ini"));
    let new = DirectiveContext::for_probe(&new, Path::new("php.ini"));
    let directive = directive("opcache.jit_hot_loop").unwrap();
    assert_eq!(directive.default_for(old), "64");
    assert_eq!(directive.default_for(new), "61");
    assert!(directive.documentation_for(new).contains("Default: `61`"));
    let text = "opcache.jit_hot_loop=";
    assert!(complete_for(text, text.len(), new)
        .iter()
        .any(|item| item.label == "61" && item.detail == "default"));
    assert!(complete_for(text, text.len(), old)
        .iter()
        .any(|item| item.label == "64" && item.detail == "default"));
    assert_eq!(directive.default, "64");
    let fallback = DirectiveContext::default();
    assert_eq!(directive.default_for(fallback), "64");
    assert!(validate_for(
        "disable_classes=LegacyClass\nreport_memleaks=0\nfatal_error_backtraces=Off",
        fallback
    )
    .is_empty());
}
