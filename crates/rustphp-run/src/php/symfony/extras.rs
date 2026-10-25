//! Symfony forms, translations, security and events (roadmap "Forms,
//! translations, security, events"): translation keys from
//! `translations/*.{yaml,yml,xlf,xliff}`, roles from `security.yaml` and the
//! code (`ROLE_*` literals, voter attribute constants), event names (the
//! kernel/console/security/form events and the application's event classes),
//! `.env` variables, and the common form type options.

use std::path::{Path, PathBuf};

use super::{Location, SymfonyProject};

/// Options of the core form types: `(option, description)`.
pub const FORM_OPTIONS: &[(&str, &str)] = &[
    ("label", "string|false — the field label"),
    ("label_attr", "array — attributes of the label"),
    ("label_format", "string"),
    ("required", "bool — HTML required"),
    ("disabled", "bool"),
    ("mapped", "bool — read/write the underlying data"),
    ("data", "mixed — initial data"),
    ("empty_data", "mixed"),
    ("attr", "array — HTML attributes"),
    ("row_attr", "array"),
    ("help", "string — help text"),
    ("help_attr", "array"),
    ("constraints", "Constraint[] — validation"),
    ("translation_domain", "string|false"),
    ("trim", "bool"),
    ("by_reference", "bool"),
    ("inherit_data", "bool"),
    ("error_bubbling", "bool"),
    ("invalid_message", "string"),
    ("data_class", "class-string — the bound object class"),
    ("csrf_protection", "bool"),
    ("csrf_field_name", "string"),
    ("csrf_token_id", "string"),
    ("validation_groups", "array|callable"),
    ("choices", "array — ChoiceType choices"),
    ("expanded", "bool — ChoiceType radios/checkboxes"),
    ("multiple", "bool — ChoiceType"),
    ("placeholder", "string|false — ChoiceType / DateType"),
    ("choice_label", "string|callable — ChoiceType / EntityType"),
    ("choice_value", "string|callable"),
    ("preferred_choices", "array|callable"),
    ("class", "class-string — EntityType entity"),
    ("query_builder", "callable — EntityType"),
    ("em", "string — EntityType manager"),
    (
        "widget",
        "string — DateType / TimeType single_text|choice|text",
    ),
    ("input", "string — DateType datetime|string|timestamp|array"),
    ("format", "string — DateType"),
    ("html5", "bool"),
    ("years", "int[] — DateType"),
    ("scale", "int — NumberType / MoneyType"),
    ("currency", "string — MoneyType"),
    ("entry_type", "class-string — CollectionType"),
    ("entry_options", "array — CollectionType"),
    ("allow_add", "bool — CollectionType"),
    ("allow_delete", "bool — CollectionType"),
    ("prototype", "bool — CollectionType"),
    ("first_options", "array — RepeatedType"),
    ("second_options", "array — RepeatedType"),
    ("type", "class-string — RepeatedType"),
    ("always_empty", "bool — PasswordType"),
    ("hash_property_path", "string — PasswordType"),
    ("max_size", "string — FileType (via constraints)"),
    ("block_prefix", "string"),
    ("priority", "int"),
];

/// Kernel, console, security and form event names.
pub const BUILTIN_EVENTS: &[(&str, &str)] = &[
    ("kernel.request", "KernelEvents::REQUEST — RequestEvent"),
    (
        "kernel.controller",
        "KernelEvents::CONTROLLER — ControllerEvent",
    ),
    (
        "kernel.controller_arguments",
        "KernelEvents::CONTROLLER_ARGUMENTS",
    ),
    ("kernel.view", "KernelEvents::VIEW — ViewEvent"),
    ("kernel.response", "KernelEvents::RESPONSE — ResponseEvent"),
    ("kernel.finish_request", "KernelEvents::FINISH_REQUEST"),
    (
        "kernel.terminate",
        "KernelEvents::TERMINATE — TerminateEvent",
    ),
    (
        "kernel.exception",
        "KernelEvents::EXCEPTION — ExceptionEvent",
    ),
    ("console.command", "ConsoleEvents::COMMAND"),
    ("console.error", "ConsoleEvents::ERROR"),
    ("console.terminate", "ConsoleEvents::TERMINATE"),
    ("console.signal", "ConsoleEvents::SIGNAL"),
    (
        "security.interactive_login",
        "SecurityEvents::INTERACTIVE_LOGIN",
    ),
    ("security.switch_user", "SecurityEvents::SWITCH_USER"),
    (
        "security.authentication.success",
        "AuthenticationEvents::AUTHENTICATION_SUCCESS",
    ),
    ("form.pre_submit", "FormEvents::PRE_SUBMIT"),
    ("form.submit", "FormEvents::SUBMIT"),
    ("form.post_submit", "FormEvents::POST_SUBMIT"),
    ("form.pre_set_data", "FormEvents::PRE_SET_DATA"),
    ("form.post_set_data", "FormEvents::POST_SET_DATA"),
];

const BUILTIN_ROLES: &[&str] = &[
    "IS_AUTHENTICATED_FULLY",
    "IS_AUTHENTICATED_REMEMBERED",
    "IS_AUTHENTICATED",
    "PUBLIC_ACCESS",
    "IS_IMPERSONATOR",
    "IS_REMEMBERED",
    "ROLE_USER",
    "ROLE_ADMIN",
    "ROLE_ALLOWED_TO_SWITCH",
];

fn files_under(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(dir).hidden(true).build();
    for entry in walker.flatten() {
        let p = entry.path();
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| extensions.contains(&e))
        {
            out.push(p.to_path_buf());
        }
    }
    out.sort();
    out
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('\'')
        .and_then(|r| r.strip_suffix('\''))
        .or_else(|| s.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
        .unwrap_or(s)
}

/// Flattened `key.sub: value` pairs of a (simple) YAML file with their lines.
pub fn yaml_keys(text: &str) -> Vec<(String, String, usize)> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim_end();
        if trimmed.trim_start().is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        let body = trimmed.trim_start();
        if body.starts_with('-') {
            continue;
        }
        let Some((key, value)) = split_key(body) else {
            continue;
        };
        while stack.last().is_some_and(|(i, _)| *i >= indent) {
            stack.pop();
        }
        let full = stack
            .iter()
            .map(|(_, k)| k.as_str())
            .chain(std::iter::once(key.as_str()))
            .collect::<Vec<_>>()
            .join(".");
        if value.is_empty() {
            stack.push((indent, key));
        } else {
            out.push((full, unquote(&value).to_string(), n + 1));
        }
    }
    out
}

/// `key: value` of a YAML line (quoted keys included).
fn split_key(body: &str) -> Option<(String, String)> {
    let (key, rest) = if let Some(q) = body.chars().next().filter(|c| *c == '\'' || *c == '"') {
        let end = body[1..].find(q)? + 1;
        let rest = body[end + 1..].trim_start().strip_prefix(':')?;
        (body[1..end].to_string(), rest)
    } else {
        let colon = body
            .find(": ")
            .or_else(|| body.strip_suffix(':').map(|b| b.len()))?;
        (
            body[..colon].trim().to_string(),
            body.get(colon + 1..).unwrap_or(""),
        )
    };
    Some((key, rest.trim().to_string()))
}

/// Translation keys of `translations/` (`messages.en.yaml`, XLIFF).
fn translations(root: &Path, project: &mut SymfonyProject) {
    let dir = root.join("translations");
    for path in files_under(&dir, &["yaml", "yml", "xlf", "xliff"]) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let domain = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('.').next())
            .unwrap_or("messages")
            .trim_end_matches("+intl-icu")
            .to_string();
        let entries: Vec<(String, String, usize)> =
            if path.extension().is_some_and(|e| e == "yaml" || e == "yml") {
                yaml_keys(&text)
            } else {
                xliff_keys(&text)
            };
        for (key, value, line) in entries {
            let detail = if domain == "messages" {
                value
            } else {
                format!("{value} ({domain})")
            };
            if !project.translations.contains_key(&key) {
                project.translations.insert(key.clone(), detail);
                project.translation_files.push((
                    key,
                    Location {
                        path: path.clone(),
                        line,
                    },
                ));
            }
        }
    }
}

/// `(key, target, line)` of the trans-units of an XLIFF file.
fn xliff_keys(text: &str) -> Vec<(String, String, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("<trans-unit") {
        let at = from + i;
        let end = text[at..]
            .find("</trans-unit>")
            .map_or(text.len(), |e| at + e);
        let unit = &text[at..end];
        let attr = |name: &str| -> Option<String> {
            let k = unit.find(&format!("{name}=\""))? + name.len() + 2;
            Some(unit[k..k + unit[k..].find('"')?].to_string())
        };
        let element = |name: &str| -> Option<String> {
            let k = unit.find(&format!("<{name}"))?;
            let k = k + unit[k..].find('>')? + 1;
            Some(
                unit[k..k + unit[k..].find(&format!("</{name}>"))?]
                    .trim()
                    .to_string(),
            )
        };
        if let Some(key) = attr("resname").or_else(|| element("source")) {
            let line = text[..at].matches('\n').count() + 1;
            out.push((key, element("target").unwrap_or_default(), line));
        }
        from = end;
    }
    out
}

fn roles(root: &Path, project: &mut SymfonyProject) {
    let mut roles: Vec<String> = BUILTIN_ROLES.iter().map(|r| r.to_string()).collect();
    let mut add = |r: &str| {
        let r = r
            .trim()
            .trim_matches(|c| c == '\'' || c == '"' || c == '[' || c == ']' || c == ',');
        if !r.is_empty()
            && r.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && !roles.iter().any(|x| x == r)
        {
            roles.push(r.to_string());
        }
    };
    for path in files_under(&root.join("config"), &["yaml", "yml"]) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !text.contains("security:") && !path.to_string_lossy().contains("security") {
            continue;
        }
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if word.starts_with("ROLE_") {
                add(word);
            }
        }
    }
    for path in files_under(&root.join("src"), &["php"]) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if word.starts_with("ROLE_") && word.len() > 5 {
                add(word);
            }
        }
        // Voter attributes: `const EDIT = 'POST_EDIT';` in voters.
        if text.contains("extends Voter") || text.contains("VoterInterface") {
            for line in text.lines() {
                let l = line.trim();
                if let Some(rest) = l.split_once("const ").map(|(_, r)| r) {
                    if let Some((_, value)) = rest.split_once('=') {
                        add(value.trim().trim_end_matches(';'));
                    }
                }
            }
        }
    }
    project.roles = roles;
}

fn events(root: &Path, project: &mut SymfonyProject) {
    let mut events: Vec<(String, String)> = BUILTIN_EVENTS
        .iter()
        .map(|(n, d)| (n.to_string(), d.to_string()))
        .collect();
    for path in files_under(&root.join("src"), &["php"]) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let is_event = text.contains("extends Event")
            || path
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().ends_with("Event"));
        if !is_event {
            continue;
        }
        let namespace = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("namespace "))
            .map(|n| n.trim_end_matches(';').trim().to_string());
        let class = text.lines().find_map(|l| {
            let l = l.trim();
            let rest = l
                .strip_prefix("final class ")
                .or_else(|| l.strip_prefix("class "))
                .or_else(|| l.strip_prefix("abstract class "))?;
            rest.split_whitespace().next().map(str::to_string)
        });
        if let (Some(ns), Some(class)) = (namespace, class) {
            events.push((format!("{ns}\\{class}"), "event class".into()));
        }
    }
    project.events = events;
}

fn env(root: &Path, project: &mut SymfonyProject) {
    for name in [".env", ".env.local", ".env.dev", ".env.test"] {
        let Ok(text) = std::fs::read_to_string(root.join(name)) else {
            continue;
        };
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = l.trim_start_matches("export ").split_once('=') {
                let k = k.trim();
                if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    project
                        .env
                        .entry(k.to_string())
                        .or_insert_with(|| unquote(v).to_string());
                }
            }
        }
    }
}

/// Fills the forms/translations/security/events parts of `project`.
pub fn load(root: &Path, project: &mut SymfonyProject) {
    translations(root, project);
    roles(root, project);
    events(root, project);
    env(root, project);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::symfony::context::{reference_at, RefKind};

    #[test]
    fn yaml_and_xliff_keys() {
        let yaml = "app:\n  title: 'My app'\n  menu:\n    home: Home\n\"quoted.key\": Value\n";
        let keys: Vec<(String, String)> = yaml_keys(yaml)
            .into_iter()
            .map(|(k, v, _)| (k, v))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("app.title".to_string(), "My app".to_string()),
                ("app.menu.home".to_string(), "Home".to_string()),
                ("quoted.key".to_string(), "Value".to_string()),
            ]
        );
        let xlf = "<xliff><file><body>\n<trans-unit id=\"a\" resname=\"login.title\"><source>login.title</source><target>Sign in</target></trans-unit>\n</body></file></xliff>";
        assert_eq!(
            xliff_keys(xlf),
            vec![("login.title".into(), "Sign in".into(), 2)]
        );
    }

    #[test]
    fn project_extras_and_reference_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("translations")).unwrap();
        std::fs::create_dir_all(root.join("config/packages")).unwrap();
        std::fs::create_dir_all(root.join("src/Event")).unwrap();
        std::fs::create_dir_all(root.join("src/Security")).unwrap();
        std::fs::write(
            root.join("translations/messages.en.yaml"),
            "app:\n  title: Hello\n",
        )
        .unwrap();
        std::fs::write(
            root.join("config/packages/security.yaml"),
            "security:\n  role_hierarchy:\n    ROLE_EDITOR: [ROLE_USER]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/Event/OrderPlacedEvent.php"),
            "<?php\nnamespace App\\Event;\nfinal class OrderPlacedEvent {}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/Security/PostVoter.php"),
            "<?php\nclass PostVoter extends Voter {\n    const EDIT = 'POST_EDIT';\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".env"),
            "APP_ENV=dev\nDATABASE_URL=\"mysql://x\"\n# NOPE=1\n",
        )
        .unwrap();
        let mut project = SymfonyProject::default();
        load(root, &mut project);
        assert_eq!(
            project.translations.get("app.title").map(String::as_str),
            Some("Hello")
        );
        assert!(
            project.roles.contains(&"ROLE_EDITOR".to_string())
                && project.roles.contains(&"POST_EDIT".to_string())
        );
        assert!(project
            .events
            .iter()
            .any(|(n, _)| n == "App\\Event\\OrderPlacedEvent"));
        assert!(project.events.iter().any(|(n, _)| n == "kernel.request"));
        assert_eq!(
            project.env.get("DATABASE_URL").map(String::as_str),
            Some("mysql://x")
        );
        assert!(!project.env.contains_key("NOPE"));

        let kind = |text: &str| {
            let at = text.find('|').unwrap();
            let text = text.replacen('|', "", 1);
            reference_at(Path::new("a.php"), &text, at).map(|r| r.kind)
        };
        assert_eq!(kind("$t->trans('ap|p.title');"), Some(RefKind::Translation));
        assert_eq!(kind("{{ 'app.ti|tle'|trans }}"), Some(RefKind::Translation));
        assert_eq!(
            kind("$this->isGranted('ROLE|_ADMIN');"),
            Some(RefKind::Role)
        );
        assert_eq!(kind("#[IsGranted('PO|ST_EDIT')]"), Some(RefKind::Role));
        assert_eq!(kind("public static function getSubscribedEvents(): array { return ['kernel.re|quest' => 'onRequest']; }"), Some(RefKind::Event));
        assert_eq!(
            kind("#[AsEventListener(event: 'kernel.ex|ception')]"),
            Some(RefKind::Event)
        );
        assert_eq!(kind("$x = $_ENV['APP|_ENV'];"), Some(RefKind::EnvVar));
        assert_eq!(
            kind("$builder->add('name', TextType::class, ['la|bel' => 'Name']);"),
            Some(RefKind::FormOption)
        );
        assert_eq!(
            kind("$resolver->setDefaults(['data_c|lass' => X::class]);"),
            Some(RefKind::FormOption)
        );
        let yaml = "parameters:\n  db: '%env(resolve:DATABASE_U|RL)%'\n";
        let at = yaml.find('|').unwrap();
        let yaml = yaml.replacen('|', "", 1);
        assert_eq!(
            reference_at(Path::new("services.yaml"), &yaml, at).map(|r| r.kind),
            Some(RefKind::EnvVar)
        );
    }
}
