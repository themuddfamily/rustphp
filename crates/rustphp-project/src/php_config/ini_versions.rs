//! PHP-version boundaries for directives in the bundled 8.4 catalog and a
//! small documented set removed before 8.4. Unknown names retain the bundled
//! catalog rather than guessing an introduction or removal date.

pub(super) struct Introduction {
    pub name: &'static str,
    pub version_id: u32,
}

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
    Removal {name:"disable_classes",first_unsupported:80500,default:"",access:"system",extension:"Core",doc:"Disables named classes; removed in PHP 8.5.",source:"https://php.net/disable-classes"},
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
    Addition { name:"fatal_error_backtraces", minimum:80500, default:"1", access:"all", extension:"Core", doc:"Include backtraces in fatal errors (PHP 8.5+).", source:"https://www.php.net/manual/en/errorfunc.configuration.php#ini.fatal-error-backtraces" },
    Addition { name:"max_memory_limit", minimum:80500, default:"-1", access:"system", extension:"Core", doc:"Startup-only ceiling for memory_limit, including subsequent runtime changes; -1 leaves it unlimited (PHP 8.5+).", source:"https://www.php.net/manual/en/ini.core.php#ini.max-memory-limit" },
    Addition { name:"opcache.file_cache_read_only", minimum:80500, default:"0", access:"system", extension:"opcache", doc:"Read an existing OPcache file cache without writing cache files (PHP 8.5+).", source:"https://www.php.net/manual/en/migration85.other-changes.php" },
    Addition { name:"fastcgi.script_path_encoded", minimum:80500, default:"1", access:"system", extension:"Core", doc:"PHP-FPM: keep an encoded script path instead of URL-decoding it (PHP 8.5+).", source:"https://raw.githubusercontent.com/php/php-src/php-8.5.0/sapi/fpm/fpm/fpm_main.c" },
    Addition { name:"memory_hard_limit_percent", minimum:80235, default:"", access:"all", extension:"Core", doc:"Hard allocation ceiling as a percentage of memory_limit: at least 100, or -1 for the automatic default. Available from PHP 8.2.35, 8.3.36, 8.4.27 and 8.5.12; unset uses the engine's automatic limit.", source:"https://www.php.net/manual/en/ini.core.php#ini.memory-hard-limit-percent" },
];
/// Patch backports cannot be represented by a single monotonically increasing
/// minimum: 8.4.0 is newer than 8.3.36 but lacks this directive.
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
    minimum(name)
}
pub(super) fn deprecation(name: &str, current: Option<u32>) -> Option<&'static str> {
    if current? < 80500 {
        return None;
    }
    match name {
        "report_memleaks" => Some(
            "Deprecated in PHP 8.5: the report_memleaks configuration directive is deprecated.",
        ),
        "intl.error_level" => {
            Some("Deprecated in PHP 8.5: check Intl errors explicitly or use intl.use_exceptions.")
        }
        _ => None,
    }
}
