//! Minimum PHP releases for version-sensitive directives in the bundled 8.4 catalog.
//! Versions and directive names follow the PHP manual's configuration pages:
//! https://www.php.net/manual/en/ini.list.php and
//! https://www.php.net/manual/en/opcache.configuration.php.
//! Only include introductions with a documented boundary; unknown names retain
//! the bundled catalog rather than guessing a version.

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
