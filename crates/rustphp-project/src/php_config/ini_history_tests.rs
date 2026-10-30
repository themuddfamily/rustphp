use super::*;
fn context(version: u32) -> DirectiveContext<'static> {
    DirectiveContext {
        version_id: Some(version),
        ..Default::default()
    }
}
fn offered(name: &str, version: u32) -> bool {
    complete_for(name, name.len(), context(version))
        .iter()
        .any(|item| item.label == name)
}
#[test]
fn release_and_patch_introductions_reach_real_completion_and_validation() {
    for (name, before, after) in [
        ("opcache.opt_debug_level", 70099, 70100),
        ("opcache.record_warnings", 70499, 80000),
        ("opcache.validate_permission", 50628, 50629),
        ("opcache.validate_permission", 70013, 70014),
        ("opcache.validate_root", 50628, 50629),
        ("opcache.validate_root", 70013, 70014),
        ("opcache.lockfile_path", 70005, 70006),
        ("mbstring.regex_stack_limit", 70304, 70305),
        ("mbstring.regex_retry_limit", 70399, 70400),
        ("sqlite3.defensive", 70216, 70217),
        ("sqlite3.defensive", 70303, 70304),
        ("max_multipart_body_parts", 80027, 80028),
        ("max_multipart_body_parts", 80115, 80116),
        ("max_multipart_body_parts", 80202, 80203),
        ("mail.mixed_lf_and_crlf", 80203, 80204),
        ("session.cookie_partitioned", 80499, 80500),
        ("session.sid_length", 70099, 70100),
        ("session.trans_sid_tags", 70099, 70100),
        ("mysqli.local_infile_directory", 80099, 80100),
        ("error_log_mode", 80199, 80200),
        ("ffi.enable", 70399, 70400),
        ("pcre.jit", 50640, 70000),
    ] {
        assert!(!offered(name, before), "{name} {before}");
        assert!(offered(name, after), "{name} {after}");
        let value = directive(name).unwrap().default_for(context(after));
        assert!(
            validate_for(&format!("{name}={value}"), context(before))
                .iter()
                .any(|problem| problem.message.contains("requires PHP")),
            "{name}"
        );
    }
    assert!(!offered("sqlite3.defensive", 70300));
    assert!(!offered("max_multipart_body_parts", 80100));
    assert!(!offered("opcache.validate_root", 70000));
}
#[test]
fn historical_directives_remain_known_and_are_filtered_only_after_actual_removal() {
    for (name, last, removed) in [
        ("opcache.load_comments", 50640, 70000),
        ("opcache.fast_shutdown", 70133, 70200),
        ("opcache.inherited_hack", 70234, 70300),
        ("opcache.consistency_checks", 80204, 80300),
        ("log_errors_max_len", 80030, 80100),
        ("assert.quiet_eval", 70433, 80000),
        ("session.hash_function", 70033, 70100),
        ("session.entropy_file", 70033, 70100),
        ("mysqli.reconnect", 80133, 80200),
        ("mysqlnd.fetch_data_copy", 80030, 80100),
        ("sql.safe_mode", 70133, 70200),
    ] {
        assert!(offered(name, last), "{name}");
        assert!(!offered(name, removed), "{name}");
        let text = format!("{name}={}", directive(name).unwrap().default);
        assert!(
            validate_for(&text, context(removed))
                .iter()
                .any(|problem| problem.message.contains("removed in PHP")),
            "{name}"
        );
    }
    assert_eq!(
        directive("session.hash_function").unwrap().kind,
        ValueKind::Text
    );
}
#[test]
fn defaults_follow_branch_patch_boundaries_and_transient_reversions() {
    for (name, version, expected) in [
        ("serialize_precision", 50640, "17"),
        ("serialize_precision", 70100, "-1"),
        ("opcache.memory_consumption", 70033, "64"),
        ("opcache.memory_consumption", 70101, "64"),
        ("opcache.memory_consumption", 70102, "128"),
        ("opcache.interned_strings_buffer", 70101, "4"),
        ("opcache.interned_strings_buffer", 70102, "8"),
        ("opcache.max_accelerated_files", 70101, "2000"),
        ("opcache.max_accelerated_files", 70102, "10000"),
        ("opcache.enable_cli", 70101, "0"),
        ("opcache.enable_cli", 70102, "1"),
        ("opcache.enable_cli", 70106, "1"),
        ("opcache.enable_cli", 70107, "0"),
        ("realpath_cache_size", 70015, "16K"),
        ("realpath_cache_size", 70016, "4096K"),
        ("realpath_cache_size", 70100, "16K"),
        ("realpath_cache_size", 70102, "4096K"),
        ("mysqli.allow_local_infile", 70215, "1"),
        ("mysqli.allow_local_infile", 70216, "0"),
        ("mysqli.allow_local_infile", 70302, "1"),
        ("mysqli.allow_local_infile", 70303, "0"),
        ("mysqlnd.net_read_timeout", 70133, "31536000"),
        ("mysqlnd.net_read_timeout", 70200, "86400"),
        ("display_startup_errors", 70433, "0"),
        ("display_startup_errors", 80000, "1"),
        ("assert.exception", 70433, "0"),
        ("assert.exception", 80000, "1"),
        ("date.sunrise_zenith", 70433, "90.583333"),
        ("date.sunrise_zenith", 80000, "90.833333"),
        ("session.cookie_secure", 70133, ""),
        ("session.cookie_secure", 70200, "0"),
        ("opcache.jit", 80300, "tracing"),
        ("opcache.jit", 80400, "disable"),
        ("opcache.jit_buffer_size", 80300, "0"),
        ("opcache.jit_buffer_size", 80400, "64M"),
        ("opcache.jit_hot_loop", 80400, "64"),
        ("opcache.jit_hot_loop", 80500, "61"),
        ("register_argc_argv", 80400, "1"),
        ("register_argc_argv", 80500, "0"),
    ] {
        let directive = directive(name).unwrap();
        assert_eq!(
            directive.default_for(context(version)),
            expected,
            "{name} {version}"
        );
        assert!(
            directive
                .documentation_for(context(version))
                .contains(&format!(
                    "Default: `{}`",
                    if expected.is_empty() {
                        "\"\""
                    } else {
                        expected
                    }
                )),
            "{name}"
        );
    }
}
#[test]
fn historical_access_levels_reach_user_ini_gating_and_hover() {
    assert_eq!(
        directive("sqlite3.defensive")
            .unwrap()
            .access_for(context(80100)),
        "system"
    );
    assert_eq!(
        directive("sqlite3.defensive")
            .unwrap()
            .access_for(context(80200)),
        "user"
    );
    assert!(validate_for(
        "sqlite3.defensive=1",
        DirectiveContext {
            user_ini: true,
            ..context(80100)
        }
    )
    .iter()
    .any(|problem| problem.message.contains("cannot be set in .user.ini")));
    assert!(validate_for(
        "sqlite3.defensive=1",
        DirectiveContext {
            user_ini: true,
            ..context(80200)
        }
    )
    .is_empty());
    let old = DirectiveContext {
        user_ini: true,
        ..context(70133)
    };
    let new = DirectiveContext {
        user_ini: true,
        ..context(70200)
    };
    assert!(validate_for("mysqlnd.net_read_timeout=30", old)
        .iter()
        .any(|problem| problem.message.contains("cannot be set in .user.ini")));
    assert!(validate_for("mysqlnd.net_read_timeout=30", new).is_empty());
    assert!(directive("mysqlnd.net_read_timeout")
        .unwrap()
        .documentation_for(context(70133))
        .contains("php.ini only"));
}
#[test]
fn deprecation_ineffectiveness_removal_and_conditional_values_remain_distinct() {
    for (name, before, since) in [
        ("iconv.input_encoding", 50599, 50600),
        ("allow_url_include", 70399, 70400),
        ("filter.default", 80099, 80100),
        ("auto_detect_line_endings", 80099, 80100),
        ("assert.active", 80299, 80300),
    ] {
        let directive = directive(name).unwrap();
        assert!(!directive
            .documentation_for(context(before))
            .contains("Deprecated in PHP"));
        assert!(directive
            .documentation_for(context(since))
            .contains("Deprecated in PHP"));
    }
    for (version, disabled) in [
        (80117, false),
        (80118, true),
        (80200, false),
        (80204, false),
        (80205, true),
    ] {
        let problems = validate_for("opcache.consistency_checks=1", context(version));
        assert_eq!(
            problems
                .iter()
                .any(|problem| problem.message.contains("disabled")),
            disabled,
            "{version}"
        );
        assert!(!problems
            .iter()
            .any(|problem| problem.message.contains("removed in PHP")));
    }
    assert!(validate_for("log_errors_max_len=1024", context(80000))
        .iter()
        .any(|problem| problem.message.contains("no effect")));
    assert!(validate_for("log_errors_max_len=1024", context(80100))
        .iter()
        .any(|problem| problem.message.contains("removed in PHP")));
    assert!(validate_for(
        "session.use_only_cookies=1\nsession.use_trans_sid=0\nsession.sid_length=32",
        context(80400)
    )
    .is_empty());
    assert!(validate_for("session.use_only_cookies=0", context(80400))
        .iter()
        .any(|problem| problem.message.contains("deprecates")));
    assert!(validate_for(
        "register_argc_argv=1",
        DirectiveContext {
            sapi: Some("cli"),
            ..context(80500)
        }
    )
    .is_empty());
    assert!(validate_for(
        "register_argc_argv=1",
        DirectiveContext {
            sapi: Some("fpm-fcgi"),
            ..context(80500)
        }
    )
    .iter()
    .any(|problem| problem.message.contains("non-CLI")));
}
#[test]
fn unknown_context_preserves_catalog_defaults_access_and_no_historical_guess() {
    for name in [
        "opcache.enable_cli",
        "opcache.jit",
        "serialize_precision",
        "sqlite3.defensive",
        "register_argc_argv",
    ] {
        let directive = directive(name).unwrap();
        assert_eq!(
            directive.default_for(DirectiveContext::default()),
            directive.default
        );
        assert_eq!(
            directive.access_for(DirectiveContext::default()),
            directive.access
        );
    }
    assert!(ini_versions::minimum("memory_limit").is_none());
    assert!(ini_versions::default_value("vendor.custom", Some(50600)).is_none());
    assert!(validate_for("opcache.consistency_checks=1", DirectiveContext::default()).is_empty());
}

#[test]
fn conditional_deprecations_preserve_ini_literal_keywords_and_unknown_substitutions() {
    assert!(validate_for("session.referer_check=none", context(80400)).is_empty());
    assert!(
        validate_for("session.referer_check=\"none\"", context(80400))
            .iter()
            .any(|problem| problem.message.contains("deprecates"))
    );
    assert!(ini_versions::conditional_deprecation(
        "session.referer_check",
        Some(80400),
        "MY_DYNAMIC_CONSTANT",
        None
    )
    .is_none());
    assert!(ini_versions::conditional_deprecation(
        "session.use_trans_sid",
        Some(80400),
        "${USE_TRANS_SID}",
        None
    )
    .is_none());
    assert!(
        ini_versions::conditional_deprecation("register_argc_argv", Some(80500), "1", None)
            .is_none()
    );
}
