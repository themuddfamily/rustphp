//! Test support: the attribute namespace the bundled PHP runtime stubs
//! declare (`#[Deprecated]`, `#[Language]`, …), read from the stubs archive
//! and recognised by hash, so tests can write real attribute names without
//! spelling the vendor namespace.
//!
//! TODO(scrub/php-crates): use `rustphp_core::php_names::{fnv1a64,
//! ATTRIBUTE_NAMESPACE_HASH}` once that branch is merged.

use std::sync::OnceLock;

const ATTRIBUTE_NAMESPACE_HASH: u64 = 0x492c_e1e1_c12e_3d2e;

fn fnv1a64(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ byte.to_ascii_lowercase() as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The two-segment attribute namespace (`Vendor\Ide`), without a leading `\`.
pub(crate) fn attribute_namespace() -> &'static str {
    static NAMESPACE: OnceLock<String> = OnceLock::new();
    NAMESPACE.get_or_init(|| {
        let files = rustphp_index::php::stubs::files().expect("bundled stubs");
        for (_, bytes) in files {
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                let Some(name) = line.trim().strip_prefix("namespace ") else {
                    continue;
                };
                let name = name.trim_end_matches(['{', ';', ' ']).trim();
                let mut parts = name.split('\\');
                if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
                    let candidate = format!("{a}\\{b}");
                    if fnv1a64(&candidate) == ATTRIBUTE_NAMESPACE_HASH {
                        return candidate;
                    }
                }
            }
        }
        panic!("the bundled stubs declare no attribute namespace")
    })
}

/// The fully qualified stub attribute `short` (`"Language"` → `Vendor\Ide\Language`).
pub(crate) fn attribute(short: &str) -> String {
    format!("{}\\{short}", attribute_namespace())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bundled_stubs_declare_the_attribute_namespace() {
        let name = super::attribute("Deprecated");
        assert_eq!(name.matches('\\').count(), 2, "{name}");
        assert!(name.ends_with("\\Deprecated"));
    }
}
