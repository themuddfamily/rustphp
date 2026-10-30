//! Static Phing projects and explicit execution via the common PHP Run binding.
mod model;
#[cfg(test)]
mod tests;
pub use model::{
    load, load_with_properties, BuildModel, Candidate, Location, Property, Reference,
    ReferenceKind, Target,
};
use rustphp_project::RunConfig;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
pub type Overlays = BTreeMap<PathBuf, String>;
pub type Properties = BTreeMap<String, String>;
pub const SETTINGS_FILE: &str = ".rustphp/phing.json";
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub build_file: String,
    pub script: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            build_file: "build.xml".into(),
            script: String::new(),
        }
    }
}
impl Settings {
    pub fn read(root: &Path) -> Result<Self, String> {
        let path = root.join(SETTINGS_FILE);
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn save(&self, root: &Path) -> Result<(), String> {
        if self.build_file.trim().is_empty() {
            return Err("Choose a Phing build file".into());
        }
        let path = root.join(SETTINGS_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(
            path,
            serde_json::to_string_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }
}
/// One property per line; values are literal argv bytes, never shell text.
pub fn parse_properties(text: &str) -> Result<Properties, String> {
    if text.len() > 64 * 1024 {
        return Err("Phing overrides exceed 64 KiB".into());
    }
    let mut out = Properties::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (key, value) = line
            .split_once('=')
            .ok_or("Use name=value for each Phing property")?;
        let key = key.trim();
        if key.is_empty()
            || key.len() > 256
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
            || value.contains('\0')
        {
            return Err("Invalid Phing property name or value".into());
        }
        if out.insert(key.into(), value.into()).is_some() {
            return Err("Duplicate Phing property override".into());
        }
        if out.len() > 128 {
            return Err("Phing overrides exceed 128 properties".into());
        }
    }
    Ok(out)
}
/// Exact argv preview. Overrides must match the snapshot used to resolve imports
/// and target names, since -D may change the static build graph.
pub fn arguments(
    model: &BuildModel,
    targets: &[String],
    properties: &Properties,
) -> Result<Vec<String>, String> {
    if properties != &model.overrides {
        return Err("Phing properties changed; refresh the project snapshot".into());
    }
    let chosen = if targets.is_empty() {
        vec![model
            .default_target
            .clone()
            .ok_or("Phing project has no statically resolved default target")?]
    } else {
        targets.to_vec()
    };
    if chosen.len() > 128 {
        return Err("Too many Phing targets".into());
    }
    if chosen
        .iter()
        .any(|t| t.starts_with('-') || !model.targets.contains_key(t))
    {
        return Err("Choose a statically discovered Phing target".into());
    }
    let file = model
        .entry
        .strip_prefix(&model.root)
        .map_err(|_| "Phing build file is outside project")?;
    let mut args = vec![
        "-f".into(),
        file.to_string_lossy().into_owned(),
        "-inputhandler".into(),
        "Phing\\Input\\NoInteractionInputHandler".into(),
    ];
    args.extend(properties.iter().map(|(k, v)| format!("-D{k}={v}")));
    args.extend(chosen);
    Ok(args)
}
pub fn plan(
    model: &BuildModel,
    targets: &[String],
    properties: &Properties,
) -> Result<RunConfig, String> {
    model.validate()?;
    if !model.script.is_file() {
        return Err("Phing PHP script / PHAR is missing; configure it in PHP › Phing".into());
    }
    let args = arguments(model, targets, properties)?;
    let mut cfg = super::script_config(&model.script);
    cfg.name = format!("Phing {}", targets.join(" "));
    cfg.working_dir = Some(model.root.clone());
    if let Some(spec) = cfg.type_options.as_mut() {
        spec.arguments = args;
    }
    if let Some(spec) = cfg.type_options.as_ref() {
        let lowered = spec.materialize(&cfg).map_err(|e| e.to_string())?;
        cfg.kind = lowered.kind;
    }
    Ok(cfg)
}

pub(super) fn validate_properties(properties: &Properties) -> Result<(), String> {
    if properties.len() > 128
        || properties
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum::<usize>()
            > 64 * 1024
    {
        return Err("Phing overrides exceed source budget".into());
    }
    for (key, value) in properties {
        if key.is_empty()
            || key.len() > 256
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
            || value.contains('\0')
        {
            return Err("Invalid Phing property name or value".into());
        }
    }
    Ok(())
}
