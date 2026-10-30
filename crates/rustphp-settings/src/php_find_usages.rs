//! Native PHP Find Usages source categories, independently snapshotted per search.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NativePhpUsageOptions {
    pub docs: bool,
    pub strings: bool,
    /// Unresolved/ambiguous callable evidence is a candidate, never identity proof.
    pub potential: bool,
}
impl Default for NativePhpUsageOptions {
    fn default() -> Self {
        Self {
            docs: true,
            strings: true,
            potential: true,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_settings_preserve_doc_and_string_searches_and_enable_explicit_candidates() {
        let defaults = NativePhpUsageOptions::default();
        assert!(defaults.docs && defaults.strings && defaults.potential);
        assert_eq!(
            serde_json::from_str::<NativePhpUsageOptions>("{}").unwrap(),
            defaults
        );
        let partial: NativePhpUsageOptions = serde_json::from_str(r#"{"docs":false}"#).unwrap();
        assert!(!partial.docs && partial.strings && partial.potential);
        let options = NativePhpUsageOptions {
            docs: false,
            strings: true,
            potential: false,
        };
        assert_eq!(
            serde_json::from_str::<NativePhpUsageOptions>(
                &serde_json::to_string(&options).unwrap()
            )
            .unwrap(),
            options
        );
    }
}
