//! Native PHP Find Usages source categories, independently snapshotted per search.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NativePhpUsageOptions {
    pub docs: bool,
    pub strings: bool,
    /// Unresolved/ambiguous callable evidence is a candidate, never identity proof.
    pub potential: bool,
    /// Members of overriding / implementing classes count as usages of the
    /// member under the caret (off: the declaring class only).
    pub overriding: bool,
    /// Plain-text occurrences of the name in comments and non-PHP project
    /// files ("Search for text occurrences").
    pub text: bool,
}
impl Default for NativePhpUsageOptions {
    fn default() -> Self {
        Self {
            docs: true,
            strings: true,
            potential: true,
            overriding: true,
            text: false,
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
        assert!(partial.overriding && !partial.text);
        let options = NativePhpUsageOptions {
            docs: false,
            strings: true,
            potential: false,
            overriding: false,
            text: true,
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
