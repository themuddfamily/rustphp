//! RustPHP metadata names and compatibility recognition for third-party PHP helpers.
//!
//! RustPHP owns its bundled runtime definitions. Legacy vendor identifiers remain
//! recognised by stable hashes for user projects and generated metadata files.

/// FNV-1a 64-bit hash of the ASCII-lowercased bytes of `text`.
pub const fn fnv1a64(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i].to_ascii_lowercase() as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    hash
}

/// RustPHP's attribute namespace, also used by synthetic regression fixtures.
pub const STUB_ATTRIBUTE_NAMESPACE: &str = "RustPHP\\Stub";
/// RustPHP's version-availability attribute short name.
pub const STUB_AVAILABILITY_ATTRIBUTE: &str = "PhpVersion";

/// The legacy two-segment vendor namespace of stub attributes.
pub const ATTRIBUTE_NAMESPACE_HASH: u64 = 0x492c_e1e1_c12e_3d2e;
/// The short class name of the stubs' version-availability attribute
/// (`#[…(from: '8.0', to: '8.3')]`, in the attributes' `Internal` namespace).
pub const AVAILABILITY_ATTRIBUTE_HASH: u64 = 0x7474_5171_2977_77ae;
/// The vendor metadata namespace (RustPHP's own is [`META_NAMESPACE`]).
pub const LEGACY_META_NAMESPACE_HASH: u64 = 0x91f4_d1a7_b376_a4a0;
/// The vendor metadata file / directory name (RustPHP's own is [`META_FILE`]).
pub const LEGACY_META_FILE_HASH: u64 = 0x3c46_cfe5_06cb_01f5;
/// The upstream stubs directory name (a checkout or Composer package).
pub const LEGACY_STUBS_DIR_HASH: u64 = 0xddf5_b1e3_436a_8af4;

/// RustPHP's metadata file (or directory of `*.php` files).
pub const META_FILE: &str = ".rustphp.meta.php";
/// RustPHP's metadata namespace.
pub const META_NAMESPACE: &str = "RUSTPHP_META";
/// Directory the bundled stubs are unpacked into (`<cache>/<this>-<commit>`)
/// and the name of their shared-index bundle (`<this>@<commit>`).
pub const BUNDLED_STUBS: &str = "php-runtime-stubs";

/// `name` relative to the stub attribute namespace, when it is in it:
/// `\Vendor\Ide\Deprecated` → `Some("Deprecated")`,
/// `Vendor\Ide\Internal\TentativeType` → `Some("Internal\TentativeType")`.
pub fn stub_attribute(name: &str) -> Option<&str> {
    let name = name.trim_start_matches('\\');
    let first = name.find('\\')?;
    let second = first + 1 + name[first + 1..].find('\\')?;
    (name[..second].eq_ignore_ascii_case(STUB_ATTRIBUTE_NAMESPACE)
        || fnv1a64(&name[..second]) == ATTRIBUTE_NAMESPACE_HASH)
        .then(|| &name[second + 1..])
}

/// Whether `name` (resolved, optionally `\`-prefixed) is the stub attribute
/// `short` (`"Deprecated"`, `"Pure"`, `"Internal\LanguageLevelTypeAware"`, …).
pub fn is_stub_attribute(name: &str, short: &str) -> bool {
    stub_attribute(name).is_some_and(|rest| rest.eq_ignore_ascii_case(short))
}

/// Whether the last segment of `name` is the stubs' availability attribute.
pub fn is_availability_attribute(name: &str) -> bool {
    let short = name.rsplit('\\').next().unwrap_or(name);
    short.eq_ignore_ascii_case(STUB_AVAILABILITY_ATTRIBUTE)
        || fnv1a64(short) == AVAILABILITY_ATTRIBUTE_HASH
}

/// Whether `text` contains the availability attribute's short name.
pub fn mentions_availability_attribute(text: &str) -> bool {
    // The name is an identifier: test every identifier-sized window that
    // starts at an identifier boundary.
    let bytes = text.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0;
    while i < bytes.len() {
        if is_ident(bytes[i]) && (i == 0 || !is_ident(bytes[i - 1])) {
            let end = (i..bytes.len())
                .find(|&j| !is_ident(bytes[j]))
                .unwrap_or(bytes.len());
            if is_availability_attribute(&text[i..end]) {
                return true;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    false
}

/// Whether `name` is a metadata namespace: RustPHP's or the vendor one.
pub fn is_meta_namespace(name: &str) -> bool {
    let name = name.trim_start_matches('\\');
    name.eq_ignore_ascii_case(META_NAMESPACE) || fnv1a64(name) == LEGACY_META_NAMESPACE_HASH
}

/// Whether a file or directory name is a metadata file: RustPHP's or the
/// vendor one that generated helpers (and the bundled stubs) ship.
pub fn is_meta_file_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(META_FILE) || fnv1a64(name) == LEGACY_META_FILE_HASH
}

/// Whether a path component names a stubs directory: `stubs`, the bundled
/// runtime stubs' cache directory (`php-runtime-stubs[-<commit>]`) or an
/// upstream stubs checkout / Composer package.
pub fn is_stubs_dir(name: &str) -> bool {
    name == "stubs"
        || name == BUNDLED_STUBS
        || name
            .strip_prefix(BUNDLED_STUBS)
            .is_some_and(|rest| rest.starts_with('-'))
        || fnv1a64(name) == LEGACY_STUBS_DIR_HASH
}

/// Whether any component of `path` (`/` or `\` separated) is a stubs
/// directory per [`is_stubs_dir`].
pub fn path_in_stubs(path: &str) -> bool {
    path.split(['/', '\\']).any(is_stubs_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_matches_the_reference_vectors_and_ignores_ascii_case() {
        // Published FNV-1a 64 test vectors.
        assert_eq!(fnv1a64(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64("foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(fnv1a64("FooBar"), fnv1a64("foobar"));
    }

    #[test]
    fn own_names_and_shapes() {
        assert!(is_meta_file_name(".rustphp.meta.php"));
        assert!(is_meta_file_name(".RustPHP.Meta.PHP"));
        assert!(!is_meta_file_name(".meta.php"));
        assert!(is_meta_namespace("RUSTPHP_META"));
        assert!(is_meta_namespace("\\rustphp_meta"));
        assert!(!is_meta_namespace("App"));
        assert!(is_stubs_dir("stubs"));
        assert!(is_stubs_dir("php-runtime-stubs"));
        assert!(is_stubs_dir("php-runtime-stubs-912ae721089f"));
        assert!(!is_stubs_dir("php-runtime-stubsx"));
        assert!(
            !is_stubs_dir("php-stubs"),
            "the php-stubs/* Composer vendor is a project dependency"
        );
        assert!(path_in_stubs(
            "/cache/php-runtime-stubs-1234/standard/standard_0.php"
        ));
        assert!(!path_in_stubs(
            "/p/vendor/php-stubs/wordpress-stubs/wordpress-stubs.php"
        ));
        assert_eq!(stub_attribute("App\\Attr\\Pure"), None);
        assert_eq!(stub_attribute("Pure"), None);
        assert!(is_stub_attribute("\\RustPHP\\Stub\\Pure", "Pure"));
        assert!(is_availability_attribute(
            "RustPHP\\Stub\\Internal\\PhpVersion"
        ));
        assert!(mentions_availability_attribute(
            "#[PhpVersion(from: '8.0')]"
        ));
        assert!(!is_stub_attribute("App\\Deprecated", "Deprecated"));
        assert!(!is_availability_attribute("Available"));
        assert!(!mentions_availability_attribute(
            "#[Available(from: '8.0')]"
        ));
    }
}
