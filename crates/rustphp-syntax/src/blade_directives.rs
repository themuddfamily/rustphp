//! Declarative editor support for custom Blade directives; never PHP compiler code.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomDirective {
    pub name: String,
    pub end: Option<String>,
    pub branch: Option<String>,
    pub php_arguments: bool,
    pub conditional: bool,
}
impl Default for CustomDirective {
    fn default() -> Self {
        Self {
            name: String::new(),
            end: None,
            branch: None,
            php_arguments: true,
            conditional: false,
        }
    }
}
pub fn validate(custom: &[CustomDirective]) -> Result<(), String> {
    if custom.len() > 128 {
        return Err("At most 128 custom Blade directives are supported".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for directive in custom {
        if directive.conditional && directive.end.is_none() {
            return Err("A conditional Blade directive needs a closing directive".into());
        }
        if directive.branch.is_some() && (!directive.conditional || directive.end.is_none()) {
            return Err("An else directive needs a conditional block".into());
        }
        for name in std::iter::once(&directive.name)
            .chain(directive.end.iter())
            .chain(directive.branch.iter())
        {
            if name.is_empty()
                || name.len() > 80
                || !name.bytes().enumerate().all(|(i, c)| {
                    c == b'_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit()
                })
            {
                return Err(format!("Invalid Blade directive name: {name}"));
            }
            if super::DIRECTIVES.contains(&name.as_str())
                || super::PAIRS
                    .iter()
                    .any(|(_, closers)| closers.contains(&name.as_str()))
                || matches!(
                    name.as_str(),
                    "endempty"
                        | "elseauth"
                        | "elseguest"
                        | "elsecan"
                        | "elsecannot"
                        | "elsecanany"
                        | "elseenv"
                        | "elseproduction"
                )
            {
                return Err(format!(
                    "A custom directive cannot replace built-in @{name}"
                ));
            }
            if !names.insert(name) {
                return Err(format!("Duplicate Blade directive name: {name}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_rejects_collisions_malformed_names_and_unpaired_conditions() {
        for custom in [
            vec![CustomDirective {
                name: "if".into(),
                ..Default::default()
            }],
            vec![CustomDirective {
                name: "a-b".into(),
                ..Default::default()
            }],
            vec![CustomDirective {
                name: "approved".into(),
                conditional: true,
                ..Default::default()
            }],
            vec![
                CustomDirective {
                    name: "approved".into(),
                    end: Some("done".into()),
                    ..Default::default()
                },
                CustomDirective {
                    name: "done".into(),
                    ..Default::default()
                },
            ],
        ] {
            assert!(validate(&custom).is_err());
        }
    }
}
