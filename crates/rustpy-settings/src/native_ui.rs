//! Opt-in operating-system file panels. Missing providers fall back to the IDE browser.
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinuxProvider {
    #[default]
    Auto,
    Zenity,
    Kdialog,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub file_chooser: bool,
    pub linux_provider: LinuxProvider,
}
