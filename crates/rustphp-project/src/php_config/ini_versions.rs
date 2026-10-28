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

/// PHP's 8.0 migration guide confirms both removals:
/// https://www.php.net/manual/en/migration80.incompatible.php
/// The configuration pages record defaults and access levels.
pub(super) const REMOVALS: &[Removal] = &[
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
    INTRODUCTIONS
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.version_id)
}
