//! Nette DI NEON configuration: documented top-level sections and service
//! definition keys. Arbitrary extension, parameter, factory and service names
//! remain valid; see https://doc.nette.org/en/dependency-injection/configuration.

use std::path::Path;

use super::neon;
use super::phpstan::{NeonCompletion, NeonProblem};

const SECTIONS: &[(&str, &str)] = &[
    (
        "parameters",
        "Named values and expressions injected into services.",
    ),
    ("services", "Service definitions, keyed by service name."),
    ("factories", "Factory definitions, keyed by factory name."),
    (
        "extensions",
        "Compiler extensions, keyed by extension name.",
    ),
    (
        "includes",
        "Other NEON configuration files, as a list of paths.",
    ),
    ("decorator", "Setup shared by services matching a type."),
    ("di", "Dependency injection compiler settings."),
];

const SERVICE_KEYS: &[(&str, &str)] = &[
    (
        "create",
        "Construct the service from a class, factory or expression.",
    ),
    (
        "setup",
        "Calls and assignments performed after construction.",
    ),
    (
        "autowired",
        "Enable autowiring or list the types under which this service is available.",
    ),
    ("tags", "Tags attached to the service."),
    (
        "inject",
        "Enable injection of dependencies into this service.",
    ),
];

/// Recognize Nette's `config/*.neon` configuration without treating every NEON
/// file (including PHPStan's) as a Nette application.
pub fn is_nette_config(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    let in_config = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("config"));
    in_config
        && (matches!(
            name.as_str(),
            "common.neon" | "local.neon" | "services.neon" | "config.neon"
        ) || name.starts_with("config.") && name.ends_with(".neon"))
}

fn keys(path: &[String]) -> &'static [(&'static str, &'static str)] {
    match path {
        [] => SECTIONS,
        [section, _] if section == "services" || section == "factories" => SERVICE_KEYS,
        _ => &[],
    }
}

/// Complete section and service keys, and boolean values for `inject`.
pub fn complete(text: &str, offset: usize) -> Vec<NeonCompletion> {
    let (path, prefix, in_key, start) = neon::context_at(text, offset);
    if !in_key {
        if matches!(path.as_slice(), [section, _, key] if (section == "services" || section == "factories") && key == "inject")
        {
            return ["true", "false"]
                .iter()
                .filter(|value| value.starts_with(&prefix.to_ascii_lowercase()))
                .map(|value| NeonCompletion {
                    label: (*value).into(),
                    insert: (*value).into(),
                    detail: "enable dependency injection".into(),
                    start,
                })
                .collect();
        }
        return Vec::new();
    }
    let doc = neon::parse(text);
    keys(&path)
        .iter()
        .filter(|(key, _)| {
            key.to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
        })
        .filter(|(key, _)| {
            let mut member_path: Vec<&str> = path.iter().map(String::as_str).collect();
            member_path.push(key);
            *key == prefix || doc.member(&member_path).is_none()
        })
        .map(|(key, description)| NeonCompletion {
            label: (*key).into(),
            insert: format!("{key}: "),
            detail: (*description).into(),
            start,
        })
        .collect()
}

/// Documentation of a known Nette section or service property.
pub fn documentation_at(text: &str, offset: usize) -> Option<String> {
    let doc = neon::parse(text);
    let member = doc
        .members
        .iter()
        .find(|member| member.key_range.start <= offset && offset <= member.key_range.end)?;
    let key = member.path.last()?;
    keys(&member.path[..member.path.len() - 1])
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(name, description)| format!("**{name}**\n\n{description}"))
}

/// Validate NEON syntax plus known Nette section and service value types.
/// Unknown extension-defined keys and arbitrary service names are not errors.
pub fn validate(text: &str) -> Vec<NeonProblem> {
    let doc = neon::parse(text);
    let mut problems: Vec<NeonProblem> = doc
        .errors
        .iter()
        .map(|error| NeonProblem {
            range: error.range.clone(),
            message: error.message.clone(),
            error: true,
        })
        .collect();
    for member in &doc.members {
        let path: Vec<&str> = member.path.iter().map(String::as_str).collect();
        let Some(value) = doc.get(&path) else {
            continue;
        };
        let message = match path.as_slice() {
            ["includes"] if !value.is_array() => Some("includes must be a list of paths"),
            [section]
                if matches!(
                    *section,
                    "parameters" | "services" | "factories" | "extensions" | "decorator" | "di"
                ) && !value.is_object() =>
            {
                Some("Nette section must be a mapping")
            }
            ["services" | "factories", _, "inject"]
                if !value.is_boolean() && !value.as_str().is_some_and(|s| s.starts_with('%')) =>
            {
                Some("inject must be true or false")
            }
            ["services" | "factories", _, "autowired"]
                if !value.is_boolean()
                    && !value.is_array()
                    && !value.as_str().is_some_and(|s| s.starts_with('%')) =>
            {
                Some("autowired must be true, false or a list of types")
            }
            _ => None,
        };
        if let Some(message) = message {
            problems.push(NeonProblem {
                range: member.value_range.clone(),
                message: message.into(),
                error: true,
            });
        }
    }
    problems.sort_by_key(|problem| problem.range.start);
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_nette_config_without_claiming_other_neon() {
        assert!(is_nette_config(Path::new("/p/config/common.neon")));
        assert!(is_nette_config(Path::new(
            "/p/config/config.production.neon"
        )));
        assert!(!is_nette_config(Path::new("/p/phpstan.neon")));
        assert!(!is_nette_config(Path::new("/p/config/custom.neon")));
        assert!(!is_nette_config(Path::new("/p/another/common.neon")));
    }

    #[test]
    fn completes_nette_sections_service_keys_and_boolean_values() {
        let labels = |text: &str| {
            complete(text, text.len())
                .into_iter()
                .map(|item| item.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("serv"), ["services"]);
        assert_eq!(labels("services:\n    mailer:\n        inj"), ["inject"]);
        assert_eq!(
            labels("services:\n    mailer:\n        inject: f"),
            ["false"]
        );
        assert!(labels("services:\n    mailer:\n        inject: true\n        inj").is_empty());
        assert!(
            documentation_at("services:\n    mailer:\n        inject: true\n", 31)
                .unwrap()
                .contains("injection")
        );
    }

    #[test]
    fn validates_documented_shapes_without_rejecting_extension_keys() {
        let fixture = include_str!("nette_fixture.neon");
        assert!(validate(fixture).is_empty(), "{:?}", validate(fixture));
        let text = "includes: common.neon\nservices:\n    mailer:\n        inject: sometimes\n        autowired: 7\nmyExtension:\n    anything: [ok]\n";
        let problems = validate(text);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().all(|problem| problem.error));
        assert!(problems
            .iter()
            .any(|problem| problem.message.contains("list of paths")));
        assert!(problems
            .iter()
            .any(|problem| problem.message.contains("inject")));
        assert!(problems
            .iter()
            .any(|problem| problem.message.contains("autowired")));
    }
}
