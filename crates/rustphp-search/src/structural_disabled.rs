//! Saved structural-search settings shared by PHP and the optional Python engine.
//! PHP patterns are compiled by `rustphp_semantic::php::structural`; this module
//! does not compile or match Python syntax in a PHP-only build.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use rustphp_core::{Severity, TextRange};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKindFilter {
    Expression,
    Statement,
    Identifier,
    Literal,
    Call,
    String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Constraint {
    pub regex: Option<String>,
    pub min: usize,
    pub max: usize,
    pub kind: Option<NodeKindFilter>,
    pub type_regex: Option<String>,
    /// The type regex also matches when any ancestor class, interface or
    /// trait of the inferred class type satisfies it (`App\User` admits `App\Admin`).
    pub subtype: bool,
    pub script: Option<String>,
}

impl Default for Constraint {
    fn default() -> Self {
        Self {
            regex: None,
            min: 0,
            max: usize::MAX,
            kind: None,
            type_regex: None,
            subtype: false,
            script: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PatternOptions {
    /// Explicit template language; absent preserves legacy Python libraries.
    pub language: Option<String>,
    pub constraints: HashMap<String, Constraint>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub name: String,
    pub pattern: String,
    pub replacement: String,
    pub replace: bool,
    pub options: PatternOptions,
    pub inspection: bool,
    /// Severity reported when the template runs as an inspection (weak warning by default).
    pub severity: Option<Severity>,
    /// Problem message reported by the inspection; empty uses "Structural search: <name>".
    pub message: String,
}

impl Template {
    pub fn inspection_severity(&self) -> Severity {
        self.severity.unwrap_or(Severity::WeakWarning)
    }
    pub fn inspection_message(&self) -> String {
        if self.message.trim().is_empty() {
            format!("Structural search: {}", self.name)
        } else {
            self.message.trim().to_owned()
        }
    }
}

const LIBRARY_LIMIT: usize = 1_048_576;

/// Names in a PHP template, in first-occurrence order. Listing placeholders
/// does not imply that any of the optional Python constraints are evaluated.
pub fn placeholder_names(pattern: &str) -> Vec<String> {
    static RE: once_cell::sync::OnceCell<regex::Regex> = once_cell::sync::OnceCell::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)(?:\.\.\.)?\$")
            .expect("valid placeholder regex")
    });
    let mut names = Vec::new();
    for captures in re.captures_iter(pattern) {
        let name = captures[1].to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn validate_library(templates: &[Template]) -> Result<(), String> {
    if templates.len() > 128 {
        return Err("At most 128 saved templates are supported".into());
    }
    let mut names = HashSet::new();
    for template in templates {
        if template
            .options
            .language
            .as_deref()
            .is_some_and(|language| !matches!(language, "php" | "python"))
        {
            return Err("Unknown structural template language".into());
        }
        if template.options.language.as_deref() == Some("php") {
            crate::php_structural::compile(&template.pattern, &template.options)?;
        }
        if template.name.trim().is_empty()
            || template.name.len() > 256
            || !names.insert(&template.name)
        {
            return Err("Template names must be unique, nonempty and at most 256 bytes".into());
        }
        if template.pattern.trim().is_empty() || template.pattern.len() > 65_536 {
            return Err("Structural pattern must be nonempty and at most 64 KiB".into());
        }
        if template.replacement.len() > 65_536 {
            return Err("Replacement exceeds 64 KiB".into());
        }
        if template.message.len() > 1024 {
            return Err("Inspection message exceeds 1024 bytes".into());
        }
        if template.options.constraints.len() > 64 {
            return Err("At most 64 placeholder filters are supported".into());
        }
        if template.options.language.as_deref() == Some("php") {
            continue;
        }
        let placeholders = placeholder_names(&template.pattern);
        for (name, constraint) in &template.options.constraints {
            if !placeholders.contains(name) {
                return Err(format!("Unknown placeholder: {name}"));
            }
            if constraint.min > constraint.max {
                return Err(format!("Invalid count range for ${name}$"));
            }
            for expression in [&constraint.regex, &constraint.type_regex]
                .into_iter()
                .flatten()
            {
                if expression.len() > 4096 {
                    return Err("Filter regex exceeds 4096 bytes".into());
                }
                regex::RegexBuilder::new(expression)
                    .size_limit(262_144)
                    .dfa_size_limit(262_144)
                    .build()
                    .map_err(|error| format!("{name}: {error}"))?;
            }
            if constraint
                .script
                .as_ref()
                .is_some_and(|script| script.len() > 4096)
            {
                return Err("Script filter exceeds 4096 bytes".into());
            }
        }
    }
    Ok(())
}

pub fn load_library(path: &Path) -> Result<Vec<Template>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take((LIBRARY_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > LIBRARY_LIMIT {
        return Err("Template library exceeds 1 MiB".into());
    }
    let templates: Vec<Template> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    validate_library(&templates)?;
    Ok(templates)
}

/// Stable cache key independent of insertion order in placeholder options.
pub fn library_key(templates: &[Template]) -> Vec<u8> {
    let normalized: Vec<_> = templates
        .iter()
        .map(|template| {
            let constraints: std::collections::BTreeMap<_, _> =
                template.options.constraints.iter().collect();
            (
                &template.name,
                &template.pattern,
                &template.replacement,
                template.inspection,
                template.replace,
                constraints,
                &template.options.language,
                template.severity,
                &template.message,
            )
        })
        .collect();
    serde_json::to_vec(&normalized).unwrap_or_default()
}

pub fn save_library(path: &Path, templates: &[Template]) -> Result<(), String> {
    validate_library(templates)?;
    let bytes = serde_json::to_vec_pretty(templates).map_err(|error| error.to_string())?;
    if bytes.len() > LIBRARY_LIMIT {
        return Err("Template library exceeds 1 MiB".into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temporary = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut owned = false;
    use std::io::Write;
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        owned = true;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        fs::rename(&temporary, path).map_err(|error| error.to_string())
    })();
    if result.is_err() && owned {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Apply PHP structural edits without invoking Python's pattern compiler.
pub fn apply_edits(text: &str, edits: &[(TextRange, String)]) -> String {
    let mut edits: Vec<&(TextRange, String)> = edits.iter().collect();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
    let mut output = text.to_string();
    for (range, replacement) in edits {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        if start <= end && end <= output.len() {
            output.replace_range(start..end, replacement);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_template_library_round_trips_without_python_ast() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("saved.json");
        let template = Template {
            name: "PHP method".into(),
            pattern: "$obj$->save($args...$)".into(),
            replacement: "$obj$->persist($args...$)".into(),
            inspection: true,
            severity: Some(Severity::Error),
            message: "Use persist()".into(),
            ..Default::default()
        };
        assert_eq!(placeholder_names(&template.pattern), ["obj", "args"]);
        save_library(&path, &[template]).unwrap();
        let restored = load_library(&path).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].pattern, "$obj$->save($args...$)");
        assert_eq!(restored[0].inspection_severity(), Severity::Error);
        assert_eq!(restored[0].inspection_message(), "Use persist()");
        let key = library_key(&restored);
        assert_eq!(key, library_key(&load_library(&path).unwrap()));
        assert_eq!(
            apply_edits(
                "<?php abc",
                &[(TextRange::new(6.into(), 9.into()), "xyz".into())]
            ),
            "<?php xyz"
        );
    }
}
