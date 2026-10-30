//! PHP-version boundaries for directives in the bundled 8.4 catalog and a
//! small documented set removed before 8.4. Unknown names retain the bundled
//! catalog rather than guessing an introduction or removal date.

pub(super) struct Introduction {
    pub name: &'static str,
    pub version_id: u32,
}

// Primary sources: php.net/manual/en/{ini.list,opcache.configuration,
// session.configuration,mbstring.configuration,errorfunc.configuration,
// var.configuration,mysqli.configuration}.php; migration70/74.new-features.
// Tagged php-src 7.0.0 confirms file-cache/huge-pages and PCRE JIT entries;
// sqlite/multipart patch backports are selected in minimum_for below.
pub(super) const INTRODUCTIONS: &[Introduction] = &[
    Introduction {
        name: "session.cookie_samesite",
        version_id: 70300,
    },
    Introduction {
        name: "opcache.preload",
        version_id: 70400,
    },
    Introduction {
        name: "opcache.preload_user",
        version_id: 70400,
    },
    Introduction {
        name: "zend.exception_string_param_max_len",
        version_id: 80000,
    },
    Introduction {
        name: "fiber.stack_size",
        version_id: 80100,
    },
    Introduction {
        name: "zend.max_allowed_stack_size",
        version_id: 80300,
    },
    Introduction {
        name: "zend.reserved_stack_size",
        version_id: 80300,
    },
    Introduction {
        name: "opcache.opt_debug_level",
        version_id: 70100,
    },
    Introduction {
        name: "opcache.record_warnings",
        version_id: 80000,
    },
    Introduction {
        name: "opcache.validate_permission",
        version_id: 50629,
    },
    Introduction {
        name: "opcache.validate_root",
        version_id: 50629,
    },
    Introduction {
        name: "opcache.file_cache",
        version_id: 70000,
    },
    Introduction {
        name: "opcache.file_cache_only",
        version_id: 70000,
    },
    Introduction {
        name: "opcache.file_cache_consistency_checks",
        version_id: 70000,
    },
    Introduction {
        name: "opcache.huge_code_pages",
        version_id: 70000,
    },
    Introduction {
        name: "hard_timeout",
        version_id: 70100,
    },
    Introduction {
        name: "zend.exception_ignore_args",
        version_id: 70400,
    },
    Introduction {
        name: "zend.assertions",
        version_id: 70000,
    },
    Introduction {
        name: "assert.exception",
        version_id: 70000,
    },
    Introduction {
        name: "pcre.jit",
        version_id: 70000,
    },
    Introduction {
        name: "session.lazy_write",
        version_id: 70000,
    },
    Introduction {
        name: "session.sid_length",
        version_id: 70100,
    },
    Introduction {
        name: "session.sid_bits_per_character",
        version_id: 70100,
    },
    Introduction {
        name: "session.trans_sid_tags",
        version_id: 70100,
    },
    Introduction {
        name: "session.trans_sid_hosts",
        version_id: 70100,
    },
    Introduction {
        name: "url_rewriter.hosts",
        version_id: 70100,
    },
    Introduction {
        name: "syslog.facility",
        version_id: 70300,
    },
    Introduction {
        name: "syslog.filter",
        version_id: 70300,
    },
    Introduction {
        name: "syslog.ident",
        version_id: 70300,
    },
    Introduction {
        name: "mbstring.regex_stack_limit",
        version_id: 70305,
    },
    Introduction {
        name: "mbstring.regex_retry_limit",
        version_id: 70400,
    },
    Introduction {
        name: "ffi.enable",
        version_id: 70400,
    },
    Introduction {
        name: "ffi.preload",
        version_id: 70400,
    },
    Introduction {
        name: "mysqli.local_infile_directory",
        version_id: 80100,
    },
    Introduction {
        name: "error_log_mode",
        version_id: 80200,
    },
    Introduction {
        name: "mail.mixed_lf_and_crlf",
        version_id: 80204,
    },
    Introduction {
        name: "max_multipart_body_parts",
        version_id: 80028,
    },
    Introduction {
        name: "sqlite3.defensive",
        version_id: 70217,
    },
    Introduction {
        name: "unserialize_max_depth",
        version_id: 70400,
    },
    Introduction {
        name: "opcache.lockfile_path",
        version_id: 70006,
    },
];

pub(super) struct Removal {
    pub name: &'static str,
    pub first_unsupported: u32,
    pub default: &'static str,
    pub access: &'static str,
    pub extension: &'static str,
    pub doc: &'static str,
    pub source: &'static str,
}

/// Historical boundaries use the PHP migration manuals. PHP 8.5 removes
/// disable_classes: https://www.php.net/manual/en/migration85.incompatible.php
/// Its existing catalog URL/default/access are deliberately preserved.
/// PHP's 8.0 migration guide confirms the other two removals:
/// https://www.php.net/manual/en/migration80.incompatible.php
/// The configuration pages record defaults and access levels.
pub(super) const REMOVALS: &[Removal] = &[
    Removal {
        name: "disable_classes",
        first_unsupported: 80500,
        default: "",
        access: "system",
        extension: "Core",
        doc: "Disables named classes; removed in PHP 8.5.",
        source: "https://php.net/disable-classes",
    },
    Removal {
        name: "track_errors",
        first_unsupported: 80000,
        default: "0",
        access: "all",
        extension: "Core",
        doc: "Expose the last error as $php_errormsg (deprecated in PHP 7.2; removed in PHP 8.0).",
        source: "https://www.php.net/manual/en/errorfunc.configuration.php#ini.track-errors",
    },
    Removal {
        name: "mbstring.func_overload",
        first_unsupported: 80000,
        default: "0",
        access: "system",
        extension: "mbstring",
        doc: "Overload byte-string functions with mbstring variants (deprecated in PHP 7.2; removed in PHP 8.0).",
        source: "https://www.php.net/manual/en/mbstring.configuration.php#ini.mbstring.func-overload",
    },
    Removal {
        name: "opcache.fast_shutdown",
        first_unsupported: 70200,
        default: "0",
        access: "system",
        extension: "opcache",
        doc: "Historical PHP directive; removed in PHP 7.2.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "opcache.inherited_hack",
        first_unsupported: 70300,
        default: "1",
        access: "system",
        extension: "opcache",
        doc: "Historical PHP directive; removed in PHP 7.3.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "opcache.consistency_checks",
        first_unsupported: 80300,
        default: "0",
        access: "all",
        extension: "opcache",
        doc: "Historical PHP directive; removed in PHP 8.3.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "log_errors_max_len",
        first_unsupported: 80100,
        default: "1024",
        access: "all",
        extension: "Core",
        doc: "Historical PHP directive; removed in PHP 8.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "opcache.load_comments",
        first_unsupported: 70000,
        default: "1",
        access: "all",
        extension: "opcache",
        doc: "Historical PHP directive; removed in PHP 7.0.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "assert.quiet_eval",
        first_unsupported: 80000,
        default: "0",
        access: "all",
        extension: "standard",
        doc: "Historical PHP directive; removed in PHP 8.0.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "mysqli.reconnect",
        first_unsupported: 80200,
        default: "0",
        access: "system",
        extension: "mysqli",
        doc: "Historical PHP directive; removed in PHP 8.2.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "mysqlnd.fetch_data_copy",
        first_unsupported: 80100,
        default: "0",
        access: "all",
        extension: "mysqlnd",
        doc: "Historical PHP directive; removed in PHP 8.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "session.hash_function",
        first_unsupported: 70100,
        default: "0",
        access: "all",
        extension: "session",
        doc: "Historical PHP directive; removed in PHP 7.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "session.hash_bits_per_character",
        first_unsupported: 70100,
        default: "4",
        access: "all",
        extension: "session",
        doc: "Historical PHP directive; removed in PHP 7.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "session.entropy_file",
        first_unsupported: 70100,
        default: "",
        access: "all",
        extension: "session",
        doc: "Historical PHP directive; removed in PHP 7.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "session.entropy_length",
        first_unsupported: 70100,
        default: "0",
        access: "all",
        extension: "session",
        doc: "Historical PHP directive; removed in PHP 7.1.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
    Removal {
        name: "sql.safe_mode",
        first_unsupported: 70200,
        default: "0",
        access: "system",
        extension: "standard",
        doc: "Historical PHP directive; removed in PHP 7.2.",
        source: "https://www.php.net/manual/en/ini.list.php",
    },
];

pub(super) fn first_unsupported(name: &str) -> Option<u32> {
    REMOVALS
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.first_unsupported)
}

/// Every `opcache.jit*` setting was introduced with the PHP 8.0 JIT.
pub(super) fn minimum(name: &str) -> Option<u32> {
    if name == "opcache.jit" || name.starts_with("opcache.jit_") {
        return Some(80000);
    }
    if let Some(addition) = ADDITIONS.iter().find(|entry| entry.name == name) {
        return Some(addition.minimum);
    }
    INTRODUCTIONS
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.version_id)
}

/// Supplements to the generated PHP 8.4 catalog. Descriptions are summaries;
/// exact defaults/access follow the linked PHP manual and tagged PHP source.
pub(super) struct Addition {
    pub name: &'static str,
    pub minimum: u32,
    pub default: &'static str,
    pub access: &'static str,
    pub extension: &'static str,
    pub doc: &'static str,
    pub source: &'static str,
}
pub(super) const ADDITIONS: &[Addition] = &[
    Addition {
        name: "fatal_error_backtraces",
        minimum: 80500,
        default: "1",
        access: "all",
        extension: "Core",
        doc: "Include backtraces in fatal errors (PHP 8.5+).",
        source: "https://www.php.net/manual/en/errorfunc.configuration.php#ini.fatal-error-backtraces",
    },
    Addition {
        name: "max_memory_limit",
        minimum: 80500,
        default: "-1",
        access: "system",
        extension: "Core",
        doc: "Startup-only ceiling for memory_limit, including subsequent runtime changes; -1 leaves it unlimited (PHP 8.5+).",
        source: "https://www.php.net/manual/en/ini.core.php#ini.max-memory-limit",
    },
    Addition {
        name: "opcache.file_cache_read_only",
        minimum: 80500,
        default: "0",
        access: "system",
        extension: "opcache",
        doc: "Read an existing OPcache file cache without writing cache files (PHP 8.5+).",
        source: "https://www.php.net/manual/en/migration85.other-changes.php",
    },
    Addition {
        name: "fastcgi.script_path_encoded",
        minimum: 80500,
        default: "1",
        access: "system",
        extension: "Core",
        doc: "PHP-FPM: keep an encoded script path instead of URL-decoding it (PHP 8.5+).",
        source: "https://raw.githubusercontent.com/php/php-src/php-8.5.0/sapi/fpm/fpm/fpm_main.c",
    },
    Addition {
        name: "memory_hard_limit_percent",
        minimum: 80235,
        default: "",
        access: "all",
        extension: "Core",
        doc: "Hard allocation ceiling as a percentage of memory_limit: at least 100, or -1 for the automatic default. Available from PHP 8.2.35, 8.3.36, 8.4.27 and 8.5.12; unset uses the engine's automatic limit.",
        source: "https://www.php.net/manual/en/ini.core.php#ini.memory-hard-limit-percent",
    },
    Addition {
        name: "session.cookie_partitioned",
        minimum: 80500,
        default: "0",
        access: "all",
        extension: "session",
        doc: "Mark the session cookie as partitioned (PHP 8.5+).",
        source: "https://www.php.net/manual/en/session.configuration.php#ini.session.cookie-partitioned",
    },
];
/// Patch backports cannot be represented by a single monotonically increasing
/// minimum: 8.4.0 is newer than 8.3.36 but lacks this directive.
/// SQLite: php.net/manual/en/sqlite3.configuration.php.
/// Multipart: tagged php-src main/main.c in 8.0.27/28, 8.1.15/16 and
/// 8.2.2/3 proves the branch-specific introduction (not 8.2.4).
/// OPcache validate_*: tagged ext/opcache/zend_accelerator_module.c in
/// php-5.6.28/29 and php-7.0.13/14 proves the security backport boundary.
/// lockfile_path is absent in php-7.0.5, present in php-7.0.6.
pub(super) fn minimum_for(name: &str, current: u32) -> Option<u32> {
    if name == "memory_hard_limit_percent" {
        return Some(match current / 100 {
            802 => 80235,
            803 => 80336,
            804 => 80427,
            805 => 80512,
            _ if current < 80200 => 80235,
            _ => 80512,
        });
    }
    match name {
        "opcache.validate_permission" | "opcache.validate_root" => {
            Some(if current < 70000 { 50629 } else { 70014 })
        }
        "sqlite3.defensive" => Some(if current < 70300 { 70217 } else { 70304 }),
        "max_multipart_body_parts" => Some(match current / 100 {
            800 => 80028,
            801 => 80116,
            _ if current < 80000 => 80028,
            _ => 80203,
        }),
        _ => minimum(name),
    }
}
/// Sources: PHP manual runtime-configuration tables and migration56/72/74/81/83/85
/// deprecation guides. Conditional/nondefault deprecations are separate notes.
pub(super) fn deprecation(name: &str, current: Option<u32>) -> Option<&'static str> {
    let version = current?;
    let (since, note) = match name {
        "iconv.input_encoding"
        | "iconv.output_encoding"
        | "iconv.internal_encoding"
        | "mbstring.http_input"
        | "mbstring.http_output"
        | "mbstring.internal_encoding" => (
            50600,
            "Deprecated in PHP 5.6: use the core input/output encoding or default_charset settings instead.",
        ),
        "track_errors" | "mbstring.func_overload" => {
            (70200, "Deprecated in PHP 7.2; removed in PHP 8.0.")
        }
        "allow_url_include" => (70400, "Deprecated in PHP 7.4: avoid URL-based includes."),
        "filter.default" => (
            80100,
            "Deprecated in PHP 8.1: filter input explicitly instead.",
        ),
        "auto_detect_line_endings" => (
            80100,
            "Deprecated in PHP 8.1: normalize line endings explicitly.",
        ),
        "assert.active" | "assert.bail" | "assert.warning" | "assert.callback"
        | "assert.exception" => (
            80300,
            "Deprecated in PHP 8.3: configure assertions with zend.assertions instead.",
        ),
        "report_memleaks" => (
            80500,
            "Deprecated in PHP 8.5: the report_memleaks configuration directive is deprecated.",
        ),
        "intl.error_level" => (
            80500,
            "Deprecated in PHP 8.5: check Intl errors explicitly or use intl.use_exceptions.",
        ),
        _ => return None,
    };
    (version >= since).then_some(note)
}

/// Built-in defaults, never distribution php.ini-development/production values.
/// Source: PHP manual configuration changelogs; OPcache 7.1.1/7.1.2 tagged
/// ext/opcache/zend_accelerator_module.c confirms the exact patch boundary.
/// register_argc_argv's 8.5 default follows tagged main/main.c (the manual's
/// directive list still shows the older 1); CLI argv creation remains intrinsic.
pub(super) fn default_value(name: &str, current: Option<u32>) -> Option<&'static str> {
    let version = current?;
    Some(match name {
        "register_argc_argv" if version >= 80500 => "0",
        "serialize_precision" if version < 70100 => "17",
        // The bundled CLI-generated catalog records 0; select the pinned
        // upstream core default explicitly instead of inheriting that value.
        // php-src php-8.0.0/main/main.c and php-8.4.26/main/main.c:
        // STD_PHP_INI_BOOLEAN("display_startup_errors", "1", ...).
        "display_startup_errors" => {
            if version < 80000 {
                "0"
            } else {
                "1"
            }
        }
        "assert.exception" if version < 80000 => "0",
        "date.sunrise_zenith" | "date.sunset_zenith" if version < 80000 => "90.583333",
        "session.cookie_secure" | "session.cookie_httponly" if version < 70200 => "",
        "url_rewriter.tags" if version < 70100 => "a=href,area=href,frame=src,form=,fieldset=",
        "mysqlnd.net_read_timeout" if version < 70200 => "31536000",
        "mysqli.allow_local_infile"
            if version < 70216 || version / 100 == 703 && version < 70303 =>
        {
            "1"
        }
        "realpath_cache_size" if version < 70016 || version / 100 == 701 && version < 70102 => {
            "16K"
        }
        "opcache.enable_cli" if (70102..=70106).contains(&version) => "1",
        "opcache.memory_consumption" if version < 70102 => "64",
        "opcache.interned_strings_buffer" if version < 70102 => "4",
        "opcache.max_accelerated_files" if version < 70102 => "2000",
        "opcache.optimization_level" if version < 70300 => "0x7FFFBFFF",
        "opcache.jit" if version < 80400 => "tracing",
        "opcache.jit_buffer_size" if version < 80400 => "0",
        "opcache.jit_hot_loop" if version >= 80500 => "61",
        _ => return None,
    })
}

pub(super) fn access(name: &str, current: Option<u32>) -> Option<&'static str> {
    let version = current?;
    match name {
        "sqlite3.defensive" if version < 80200 => Some("system"),
        "mysqlnd.net_read_timeout" if version < 70200 => Some("system"),
        _ => None,
    }
}

/// Ineffective is different from unavailable: these settings remain recognized
/// until their separate removal boundary. Never warn from unknown versions.
pub(super) fn lifecycle_note(name: &str, current: Option<u32>) -> Option<&'static str> {
    let version = current?;
    match name {
        "log_errors_max_len" if (80000..80100).contains(&version) => {
            Some("This directive has no effect in PHP 8.0.")
        }
        "opcache.consistency_checks"
            if version / 100 == 801 && version >= 80118
                || version / 100 == 802 && version >= 80205 =>
        {
            Some("This directive is disabled in this PHP release.")
        }
        "register_argc_argv" if version >= 80500 => Some(
            "PHP 8.5 deprecates deriving argc/argv from a query string for non-CLI SAPIs; CLI argument handling is unchanged.",
        ),
        "session.use_only_cookies" if version >= 80400 => {
            Some("PHP 8.4 deprecates disabling this setting.")
        }
        "session.use_trans_sid" if version >= 80400 => {
            Some("PHP 8.4 deprecates enabling this setting.")
        }
        "session.referer_check" | "session.trans_sid_hosts" if version >= 80400 => {
            Some("PHP 8.4 deprecates setting a non-empty value.")
        }
        "session.sid_length" | "session.sid_bits_per_character" | "session.trans_sid_tags"
            if version >= 80400 =>
        {
            Some("PHP 8.4 deprecates changing this setting from its default.")
        }
        _ => None,
    }
}

pub(super) fn ineffective(name: &str, current: Option<u32>) -> Option<&'static str> {
    if matches!(name, "log_errors_max_len" | "opcache.consistency_checks") {
        lifecycle_note(name, current)
    } else {
        None
    }
}
/// Warn only for a statically recognizable deprecated configuration value.
/// Environment substitutions/constants remain unknown, not guessed defaults.
pub(super) fn conditional_deprecation(
    name: &str,
    current: Option<u32>,
    value: &str,
    sapi: Option<&str>,
) -> Option<&'static str> {
    let version = current?;
    let raw = value.trim();
    let quoted = (raw.starts_with('"') && raw.ends_with('"'))
        || (raw.starts_with('\'') && raw.ends_with('\''));
    let value = if quoted && raw.len() >= 2 {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    let lowered = value.to_ascii_lowercase();
    let value = if !quoted && matches!(lowered.as_str(), "off" | "false" | "no" | "none" | "null") {
        ""
    } else {
        value
    };
    if value.contains('$') || value.contains('{') {
        return None;
    }
    let boolean = match value.to_ascii_lowercase().as_str() {
        "1" | "on" | "yes" | "true" => Some(true),
        "" | "0" | "off" | "no" | "false" | "none" => Some(false),
        _ => None,
    };
    let deprecated = match name {
        "register_argc_argv" => {
            version >= 80500
                && boolean == Some(true)
                && sapi.is_some_and(|sapi| {
                    matches!(
                        sapi,
                        "fpm-fcgi" | "cgi-fcgi" | "apache2handler" | "litespeed" | "cli-server"
                    )
                })
        }
        "session.use_only_cookies" => version >= 80400 && boolean == Some(false),
        "session.use_trans_sid" => version >= 80400 && boolean == Some(true),
        "session.referer_check" | "session.trans_sid_hosts" => {
            version >= 80400
                && !value.is_empty()
                && (quoted
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        }
        "session.sid_length" => {
            version >= 80400 && value.parse::<u32>().is_ok_and(|value| value != 32)
        }
        "session.sid_bits_per_character" => {
            version >= 80400 && value.parse::<u32>().is_ok_and(|value| value != 4)
        }
        "session.trans_sid_tags" => version >= 80400 && value != "a=href,area=href,frame=src,form=",
        _ => false,
    };
    deprecated
        .then(|| lifecycle_note(name, Some(version)))
        .flatten()
}
