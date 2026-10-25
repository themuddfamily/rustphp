//! Artisan commands from `php artisan list --format=json` and the
//! completion of a command line typed in Tools › Run Artisan Command.

use serde::Deserialize;

/// A command with its arguments and options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtisanCommand {
    pub name: String,
    pub description: String,
    pub usage: String,
    pub arguments: Vec<ArtisanArgument>,
    pub options: Vec<ArtisanOption>,
    pub hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtisanArgument {
    pub name: String,
    pub required: bool,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtisanOption {
    /// `--force`.
    pub name: String,
    /// `-f` (may be empty).
    pub shortcut: String,
    pub accepts_value: bool,
    pub description: String,
}

#[derive(Deserialize)]
struct ListJson {
    #[serde(default)]
    commands: Vec<CommandJson>,
}

#[derive(Deserialize)]
struct CommandJson {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    usage: Vec<String>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    definition: Option<DefinitionJson>,
}

#[derive(Deserialize)]
struct DefinitionJson {
    #[serde(default)]
    arguments: serde_json::Value,
    #[serde(default)]
    options: serde_json::Value,
}

/// Parses `artisan list --format=json` (Symfony Console's JSON
/// descriptor). Text before the JSON (deprecation notices) is skipped.
pub fn parse_list_json(text: &str) -> Result<Vec<ArtisanCommand>, String> {
    let start = text.find('{').ok_or("artisan printed no JSON")?;
    let list: ListJson = serde_json::from_str(&text[start..]).map_err(|e| e.to_string())?;
    let str_of = |v: &serde_json::Value, key: &str| {
        v.get(key)
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // Arguments/options are objects keyed by name (an empty definition is
    // serialized as `[]`).
    let entries = |v: &serde_json::Value| -> Vec<serde_json::Value> {
        match v {
            serde_json::Value::Object(map) => map.values().cloned().collect(),
            serde_json::Value::Array(items) => items.clone(),
            _ => Vec::new(),
        }
    };
    Ok(list
        .commands
        .into_iter()
        .map(|c| {
            let (arguments, options) = match &c.definition {
                Some(d) => (
                    entries(&d.arguments)
                        .iter()
                        .map(|a| ArtisanArgument {
                            name: str_of(a, "name"),
                            required: a
                                .get("is_required")
                                .and_then(|r| r.as_bool())
                                .unwrap_or(false),
                            description: str_of(a, "description"),
                        })
                        .collect(),
                    entries(&d.options)
                        .iter()
                        .map(|o| ArtisanOption {
                            name: str_of(o, "name"),
                            shortcut: str_of(o, "shortcut"),
                            accepts_value: o
                                .get("accept_value")
                                .and_then(|r| r.as_bool())
                                .unwrap_or(false),
                            description: str_of(o, "description"),
                        })
                        .collect(),
                ),
                None => (Vec::new(), Vec::new()),
            };
            ArtisanCommand {
                name: c.name,
                description: c.description,
                usage: c.usage.into_iter().next().unwrap_or_default(),
                arguments,
                options,
                hidden: c.hidden,
            }
        })
        .collect())
}

/// Splits a command line into words (single and double quotes group).
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => word.push(c),
        }
    }
    if started || !word.is_empty() {
        out.push(word);
    }
    out
}

/// A completion proposal for the command line: the text replacing the word
/// at the end of the line, and a description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub insert: String,
    pub description: String,
}

/// Completes the last word of `line`: a command name first, then that
/// command's options (`--name`) not given yet.
pub fn complete(commands: &[ArtisanCommand], line: &str) -> Vec<Proposal> {
    let words = split_command_line(line);
    let ends_with_space = line.ends_with(char::is_whitespace);
    let current = if ends_with_space {
        ""
    } else {
        words.last().map(String::as_str).unwrap_or("")
    };
    let completed = if ends_with_space {
        &words[..]
    } else {
        &words[..words.len().saturating_sub(1)]
    };
    if completed.is_empty() {
        let mut out: Vec<Proposal> = commands
            .iter()
            .filter(|c| !c.hidden && c.name.starts_with(current))
            .map(|c| Proposal {
                insert: c.name.clone(),
                description: c.description.clone(),
            })
            .collect();
        // Then substring matches (`migrate` finds `make:migration`).
        out.extend(
            commands
                .iter()
                .filter(|c| {
                    !c.hidden
                        && !current.is_empty()
                        && !c.name.starts_with(current)
                        && c.name.contains(current)
                })
                .map(|c| Proposal {
                    insert: c.name.clone(),
                    description: c.description.clone(),
                }),
        );
        return out;
    }
    let Some(command) = commands.iter().find(|c| c.name == completed[0]) else {
        return Vec::new();
    };
    if !current.is_empty() && !current.starts_with('-') {
        return Vec::new();
    }
    command
        .options
        .iter()
        .filter(|o| {
            o.name.starts_with(current)
                && !completed
                    .iter()
                    .any(|w| w == &o.name || w.starts_with(&format!("{}=", o.name)))
        })
        .map(|o| Proposal {
            insert: if o.accepts_value {
                format!("{}=", o.name)
            } else {
                o.name.clone()
            },
            description: o.description.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"Deprecated: something
{"application": {"name": "Laravel Framework", "version": "11.0"},
 "commands": [
  {"name": "make:controller", "description": "Create a new controller class", "usage": ["make:controller [--api] [--] <name>"], "hidden": false,
   "definition": {"arguments": {"name": {"name": "name", "is_required": true, "description": "The name of the controller"}},
                  "options": {"--api": {"name": "--api", "shortcut": "", "accept_value": false, "description": "Exclude the create and edit methods"},
                              "--model": {"name": "--model", "shortcut": "-m", "accept_value": true, "description": "Generate a resource controller for the given model"}}}},
  {"name": "migrate", "description": "Run the database migrations", "usage": ["migrate"], "hidden": false,
   "definition": {"arguments": [], "options": {"--force": {"name": "--force", "shortcut": "", "accept_value": false, "description": "Force"}}}},
  {"name": "make:migration", "description": "Create a new migration file", "usage": [], "hidden": false},
  {"name": "_complete", "description": "", "usage": [], "hidden": true}
 ]}"#;

    #[test]
    fn parses_commands_and_completes_command_lines() {
        let commands = parse_list_json(JSON).unwrap();
        assert_eq!(commands.len(), 4);
        assert_eq!(commands[0].arguments[0].name, "name");
        assert!(commands[0].arguments[0].required);
        assert_eq!(commands[0].options[1].shortcut, "-m");
        let inserts = |line: &str| -> Vec<String> {
            complete(&commands, line)
                .into_iter()
                .map(|p| p.insert)
                .collect()
        };
        assert_eq!(inserts("make:"), ["make:controller", "make:migration"]);
        assert_eq!(inserts("migr"), ["migrate", "make:migration"]);
        assert_eq!(inserts("make:controller User --"), ["--api", "--model="]);
        assert_eq!(inserts("make:controller User --api "), ["--model="]);
        assert_eq!(inserts("migrate "), ["--force"]);
        assert!(inserts("").iter().all(|c| c != "_complete"));
        assert_eq!(
            split_command_line("make:model 'Blog Post' -m"),
            ["make:model", "Blog Post", "-m"]
        );
    }

    #[test]
    fn lists_the_commands_of_a_real_application() {
        let root = std::path::Path::new("/tmp/rustpy-work/tmp/p4idx/laravel");
        if !root.join("vendor/autoload.php").is_file()
            || std::process::Command::new("php")
                .arg("-v")
                .output()
                .is_err()
        {
            return;
        }
        let output = std::process::Command::new("php")
            .args(["artisan", "list", "--format=json"])
            .current_dir(root)
            .output()
            .unwrap();
        let commands = parse_list_json(&String::from_utf8_lossy(&output.stdout)).unwrap();
        assert!(commands.iter().any(|c| c.name == "make:controller"));
        assert!(commands.iter().any(|c| c.name == "route:list"));
    }
}
