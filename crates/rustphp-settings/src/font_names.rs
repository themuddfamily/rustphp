//! The bundled monospace font's family name, and migration of family names
//! saved while another font was bundled.

use crate::Settings;

/// Family name of the bundled editor/monospace font.
pub const BUNDLED_MONO_FAMILY: &str = "DejaVu Sans Mono";

/// FNV-1a 64 hashes of the ASCII-lowercased family and face names of the
/// monospace font bundled before [`BUNDLED_MONO_FAMILY`]. Settings, imported
/// schemes and synced bundles may still name it; it is no longer shipped.
const RETIRED_BUNDLED_FAMILIES: [u64; 2] = [0x313e_aad5_a4cf_1fbc, 0x5cfd_76ee_faab_39be];

fn fnv1a64(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ byte.to_ascii_lowercase() as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Whether `family` names the previously bundled monospace font.
pub fn is_retired_bundled_family(family: &str) -> bool {
    RETIRED_BUNDLED_FAMILIES.contains(&fnv1a64(family.trim()))
}

/// Replaces a retired bundled family name with [`BUNDLED_MONO_FAMILY`];
/// true when it changed.
pub fn migrate_family(family: &mut String) -> bool {
    if is_retired_bundled_family(family) {
        *family = BUNDLED_MONO_FAMILY.to_owned();
        true
    } else {
        false
    }
}

impl Settings {
    /// Points every saved font family that named the retired bundled font
    /// at the current bundled one (the UI font falls back to its default).
    pub fn migrate_font_names(&mut self) {
        migrate_family(&mut self.editor.font_family);
        if is_retired_bundled_family(&self.appearance.ui_font_family) {
            self.appearance.ui_font_family.clear();
        }
        migrate_family(&mut self.run_console.font_family);
        for font in self.editor.preferences.scheme_fonts.values_mut() {
            migrate_family(&mut font.family);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_retired_bundled_font_is_migrated() {
        // The retired name is identified by hash; the current and installed
        // names stay as they are.
        let mut current = BUNDLED_MONO_FAMILY.to_owned();
        assert!(!migrate_family(&mut current));
        let mut installed = "Fira Code".to_owned();
        assert!(!migrate_family(&mut installed));
        assert_eq!(installed, "Fira Code");
        let mut empty = String::new();
        assert!(!migrate_family(&mut empty));
        assert!(!is_retired_bundled_family("DejaVuSansMono"));
    }

    #[test]
    fn hash_is_fnv1a64_of_the_lowercased_name() {
        assert_eq!(fnv1a64(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64("foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(fnv1a64("FooBar"), fnv1a64("foobar"));
    }

    #[test]
    fn settings_defaults_use_the_bundled_family() {
        let mut settings = Settings::default();
        settings.migrate_font_names();
        assert_eq!(settings.editor.font_family, BUNDLED_MONO_FAMILY);
    }
}
