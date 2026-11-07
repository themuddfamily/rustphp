//! Static wp-config.php awareness. No PHP, includes, environment lookup or
//! database connections are executed. Values never appear in Debug output.
use rustphp_syntax::php::{self, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use std::{
    collections::BTreeMap,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
};
const LIMIT: usize = 1 << 20;
#[derive(Clone, PartialEq, Eq)]
pub enum Value {
    String(String),
    Bool(bool),
    Integer(i64),
}
#[derive(Clone)]
pub struct Declaration {
    pub name: String,
    pub range: Range<usize>,
    /// None means dynamic, conditional, duplicated or otherwise unproven.
    pub value: Option<Value>,
}
#[derive(Clone)]
pub struct Config {
    pub path: PathBuf,
    pub declarations: Vec<Declaration>,
    pub table_prefix: Option<Declaration>,
    pub diagnostics: Vec<String>,
}
#[derive(Clone)]
pub struct DatabaseConfig {
    pub host: String,
    pub port: Option<u16>,
    pub socket: Option<PathBuf>,
    pub database: String,
    pub user: String,
    pub password: String,
    pub table_prefix: Option<String>,
    pub charset: Option<String>,
    pub collation: Option<String>,
}
impl Config {
    pub fn declaration(&self, name: &str) -> Option<&Declaration> {
        if name == "$table_prefix" {
            return self.table_prefix.as_ref();
        }
        self.declarations.iter().find(|item| item.name == name)
    }
    pub fn string(&self, name: &str) -> Option<&str> {
        match self.declaration(name)?.value.as_ref()? {
            Value::String(value) => Some(value),
            _ => None,
        }
    }
    pub fn database(&self) -> Result<DatabaseConfig, String> {
        let required = |name| {
            self.string(name).map(str::to_string).ok_or_else(|| {
                format!("{name} is missing or not an unambiguous static string in wp-config.php")
            })
        };
        let (host, port, socket) = parse_host(&required("DB_HOST")?)?;
        let table_prefix = match self.table_prefix.as_ref() {
            None => None,
            Some(declaration) => match &declaration.value {
                Some(Value::String(value))
                    if !value.is_empty()
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
                {
                    Some(value.clone())
                }
                _ => return Err("The WordPress table prefix is dynamic or invalid".into()),
            },
        };
        Ok(DatabaseConfig {
            host,
            port,
            socket,
            database: required("DB_NAME")?,
            user: required("DB_USER")?,
            password: required("DB_PASSWORD")?,
            table_prefix,
            charset: self.string("DB_CHARSET").map(str::to_string),
            collation: self.string("DB_COLLATE").map(str::to_string),
        })
    }
}
/// Follow WordPress wp-load.php: installation first, then exactly one parent
/// only when that parent is not itself another installation (wp-settings.php).
/// Overlay None means absent; Some includes a newly created unsaved document.
/// The wp-config.php WordPress would load for `install` (see [`load`]),
/// without reading it. The index adds it when it lies outside the project so
/// its `define()` constants are known to inspections and completion.
pub fn locate(install: &Path, overlays: &BTreeMap<PathBuf, Option<String>>) -> Option<PathBuf> {
    let exists = |path: &Path| {
        overlays
            .get(path)
            .map_or_else(|| path.is_file(), Option::is_some)
    };
    let own = install.join("wp-config.php");
    if exists(&own) {
        return Some(own);
    }
    let parent = install.parent()?;
    let parent_config = parent.join("wp-config.php");
    (exists(&parent_config) && !exists(&parent.join("wp-settings.php"))).then_some(parent_config)
}
pub fn load(
    install: &Path,
    overlays: &BTreeMap<PathBuf, Option<String>>,
) -> Result<Option<Config>, String> {
    let Some(path) = locate(install, overlays) else {
        return Ok(None);
    };
    let text = if let Some(Some(text)) = overlays.get(&path) {
        text.clone()
    } else {
        let file = std::fs::File::open(&path).map_err(|_| "Cannot read wp-config.php")?;
        let mut bytes = Vec::new();
        file.take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read wp-config.php")?;
        if bytes.len() > LIMIT {
            return Err("wp-config.php exceeds the static analysis limit".into());
        }
        String::from_utf8(bytes)
            .map_err(|_| "Decode wp-config.php in the editor before static analysis")?
    };
    parse(&path, &text).map(Some)
}
fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}
fn range(node: &PhpSyntaxNode) -> Range<usize> {
    usize::from(node.text_range().start())..usize::from(node.text_range().end())
}
fn top_statement(node: &PhpSyntaxNode, root: &PhpSyntaxNode) -> bool {
    node.parent().is_some_and(|parent| {
        kind(&parent) == Some(N::ExprStmt) && parent.parent().as_ref() == Some(root)
    })
}
/// Parse syntactic declarations, retaining navigation even when value proof fails.
pub fn parse(path: &Path, text: &str) -> Result<Config, String> {
    if text.len() > LIMIT {
        return Err("wp-config.php exceeds the static analysis limit".into());
    }
    let parsed = php::parse(text);
    let root = parsed.syntax_node();
    let mut result = Config {
        path: path.into(),
        declarations: Vec::new(),
        table_prefix: None,
        diagnostics: Vec::new(),
    };
    let mut known = BTreeMap::new();
    let mut unknown_effects = false;
    let mut prefix_effects = false;
    if !parsed.errors().is_empty() {
        result
            .diagnostics
            .push("Fix wp-config.php syntax errors before importing configuration".into());
        unknown_effects = true;
    }
    if root
        .descendants()
        .any(|node| matches!(kind(&node), Some(N::NamespaceDecl | N::UseDecl)))
    {
        unknown_effects = true;
        result
            .diagnostics
            .push("Namespaced configuration values are not assumed global".into());
    }
    for node in root.descendants() {
        match kind(&node) {
            Some(N::FuncCall) => {
                let Some(callee) = node.first_child() else {
                    continue;
                };
                let name = callee.text().to_string();
                if !matches!(
                    name.trim().to_ascii_lowercase().as_str(),
                    "define" | "\\define"
                ) {
                    if matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "eval" | "extract"
                    ) {
                        unknown_effects = true;
                    }
                    continue;
                }
                let args: Vec<_> = node
                    .children()
                    .find(|child| kind(child) == Some(N::ArgList))
                    .into_iter()
                    .flat_map(|list| {
                        list.children()
                            .filter(|child| kind(child) == Some(N::Arg))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                if args.len() != 2 {
                    unknown_effects = true;
                    continue;
                }
                let Some(Value::String(name)) = literal(&args[0].text().to_string(), path, &known)
                else {
                    unknown_effects = true;
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let mut value = top_statement(&node, &root)
                    .then(|| literal(&args[1].text().to_string(), path, &known))
                    .flatten();
                if result.declarations.iter().any(|item| item.name == name) {
                    value = None;
                    for previous in &mut result.declarations {
                        if previous.name == name {
                            previous.value = None;
                        }
                    }
                    known.remove(&name);
                } else if let Some(value) = &value {
                    known.insert(name.clone(), value.clone());
                }
                let first = args[0]
                    .descendants_with_tokens()
                    .filter_map(|element| element.into_token())
                    .find(|token| !token.kind().is_trivia());
                let mut location = first
                    .map(|token| {
                        usize::from(token.text_range().start())
                            ..usize::from(token.text_range().end())
                    })
                    .unwrap_or_else(|| range(&args[0]));
                if location.end > location.start + 1 {
                    location.start += 1;
                    location.end -= 1;
                }
                result.declarations.push(Declaration {
                    name,
                    range: location,
                    value,
                });
            }
            Some(N::AssignExpr) => {
                let Some(left) = node.first_child() else {
                    continue;
                };
                if left.text().to_string().trim() != "$table_prefix" {
                    continue;
                }
                let plain_assignment = node
                    .children_with_tokens()
                    .filter_map(|element| element.into_token())
                    .any(|token| token.kind().token() == Some(T::Eq));
                let value = if plain_assignment
                    && top_statement(&node, &root)
                    && result.table_prefix.is_none()
                {
                    node.last_child()
                        .and_then(|right| literal(&right.text().to_string(), path, &known))
                } else {
                    None
                };
                result.table_prefix = Some(Declaration {
                    name: "$table_prefix".into(),
                    range: range(&left),
                    value,
                });
            }
            Some(N::ConstItem)
                if node.ancestors().all(|parent| {
                    !matches!(
                        kind(&parent),
                        Some(N::ClassDecl | N::TraitDecl | N::InterfaceDecl | N::EnumDecl)
                    )
                }) =>
            {
                let Some(token) = node
                    .descendants_with_tokens()
                    .filter_map(|element| element.into_token())
                    .find(|token| !token.kind().is_trivia())
                else {
                    continue;
                };
                let name = token.text().trim().to_string();
                if name.is_empty() {
                    continue;
                }
                let value = node
                    .last_child()
                    .and_then(|value| literal(&value.text().to_string(), path, &known));
                let duplicate = result.declarations.iter().any(|item| item.name == name);
                if duplicate {
                    for previous in &mut result.declarations {
                        if previous.name == name {
                            previous.value = None;
                        }
                    }
                    known.remove(&name);
                } else if let Some(value) = &value {
                    known.insert(name.clone(), value.clone());
                }
                result.declarations.push(Declaration {
                    name,
                    range: usize::from(token.text_range().start())
                        ..usize::from(token.text_range().end()),
                    value: if duplicate { None } else { value },
                });
            }
            Some(N::EvalExpr) => unknown_effects = true,
            Some(N::IncludeExpr) => {
                let argument = node
                    .last_child()
                    .map(|child| child.text().to_string())
                    .unwrap_or_default();
                let compact: String = argument.chars().filter(|c| !c.is_whitespace()).collect();
                if !matches!(
                    compact.as_str(),
                    "ABSPATH.'wp-settings.php'" | "ABSPATH.\"wp-settings.php\""
                ) {
                    unknown_effects = true;
                }
            }
            Some(N::Variable) if node.text().to_string().trim() == "$table_prefix" => {
                let plain_lhs = node.parent().is_some_and(|parent| {
                    kind(&parent) == Some(N::AssignExpr)
                        && parent.first_child().as_ref() == Some(&node)
                });
                if !plain_lhs {
                    prefix_effects = true;
                }
            }
            _ => {}
        }
    }
    if prefix_effects {
        if let Some(prefix) = &mut result.table_prefix {
            prefix.value = None;
        }
    }
    if unknown_effects {
        for declaration in &mut result.declarations {
            declaration.value = None;
        }
        if let Some(prefix) = &mut result.table_prefix {
            prefix.value = None;
        }
        result
            .diagnostics
            .push("Dynamic or ambiguous definitions prevent static configuration import".into());
    }
    Ok(result)
}
fn literal(text: &str, path: &Path, known: &BTreeMap<String, Value>) -> Option<Value> {
    let source = format!("<?php {text}");
    let lexed = php::lex(&source, php::LexOptions::default());
    if !lexed.errors().is_empty() {
        return None;
    }
    let tokens: Vec<_> = lexed
        .tokens()
        .iter()
        .filter(|token| !token.kind.is_trivia() && token.kind != T::OpenTag)
        .collect();
    let atom = |token: &&php::PhpToken| -> Option<Value> {
        let value = token.text(&source);
        Some(match token.kind {
            T::ConstantEncapsedString => Value::String(unquote(value)?),
            T::LNumber => Value::Integer(value.parse().ok()?),
            _ => match value.to_ascii_lowercase().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "__dir__" => Value::String(path.parent()?.to_str()?.into()),
                "__file__" => Value::String(path.to_str()?.into()),
                _ => known.get(value)?.clone(),
            },
        })
    };
    if tokens.len() == 1 {
        return atom(&tokens[0]);
    }
    if tokens.len() % 2 == 0 {
        return None;
    }
    let mut out = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index % 2 == 1 {
            if token.text(&source) != "." {
                return None;
            }
        } else {
            match atom(token)? {
                Value::String(value) => out.push_str(&value),
                _ => return None,
            }
        }
    }
    Some(Value::String(out))
}
fn unquote(text: &str) -> Option<String> {
    let quote = text.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || text.as_bytes().last() != Some(&quote) {
        return None;
    }
    let mut result = String::new();
    let mut chars = text[1..text.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        let next = chars.next()?;
        match next {
            '\\' => result.push('\\'),
            '\'' if quote == b'\'' => result.push('\''),
            '"' if quote == b'"' => result.push('"'),
            '$' if quote == b'"' => result.push('$'),
            'n' if quote == b'"' => result.push('\n'),
            'r' if quote == b'"' => result.push('\r'),
            't' if quote == b'"' => result.push('\t'),
            _ if quote == b'\'' => {
                result.push('\\');
                result.push(next);
            }
            _ => return None,
        }
    }
    (!result.contains('\0')).then_some(result)
}
pub fn parse_host(value: &str) -> Result<(String, Option<u16>, Option<PathBuf>), String> {
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("Invalid static DB_HOST".into());
    }
    let (address, socket) = value
        .split_once(":/")
        .map_or((value, None), |(host, socket)| {
            (host, Some(PathBuf::from(format!("/{socket}"))))
        });
    let (host, port) = if let Some(ip) = address.strip_prefix('[') {
        let (ip, tail) = ip.split_once(']').ok_or("Invalid bracketed DB_HOST")?;
        ip.parse::<std::net::Ipv6Addr>()
            .map_err(|_| "Invalid IPv6 DB_HOST")?;
        (
            ip,
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').ok_or("Invalid DB_HOST port")?)
            },
        )
    } else if address.matches(':').count() > 1 {
        address
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| "Invalid IPv6 DB_HOST")?;
        (address, None)
    } else {
        address
            .split_once(':')
            .map_or((address, None), |(host, port)| (host, Some(port)))
    };
    if host.is_empty() && socket.is_none() {
        return Err("DB_HOST has no host or socket".into());
    }
    if host.chars().any(|character| {
        character.is_whitespace() || matches!(character, '/' | '\\' | '@' | '?' | '#')
    }) {
        return Err("Invalid static DB_HOST hostname".into());
    }
    let port = port
        .map(|port| {
            port.parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or("Invalid DB_HOST port")
        })
        .transpose()?;
    Ok((host.into(), port, socket))
}

#[cfg(test)]
mod tests {
    use super::*;
    const STATIC: &str = r#"<?php
// define('DB_PASSWORD', 'commented-out');
define('DB_NAME', 'site');
\define( 'DB_USER', 'developer' );
define('DB_PASSWORD', 'p\\ass\'word');
define('DB_HOST', '[::1]:3307');
define('DB_CHARSET', 'utf8mb4');
define('DB_COLLATE', '');
define('WP_DEBUG', true);
define('WP_CONTENT_DIR', __DIR__ . '/content');
const CUSTOM_FLAG = 'custom';
$table_prefix = 'site_';
require_once ABSPATH . 'wp-settings.php';
"#;
    #[test]
    fn static_values_declarations_prefix_and_database_are_available_without_execution() {
        let path = Path::new("/site/wp-config.php");
        let config = parse(path, STATIC).unwrap();
        let db = config.database().unwrap();
        assert_eq!(db.database, "site");
        assert_eq!(db.user, "developer");
        assert_eq!(db.password, "p\\ass'word");
        assert_eq!(db.host, "::1");
        assert_eq!(db.port, Some(3307));
        assert_eq!(db.table_prefix.as_deref(), Some("site_"));
        assert_eq!(db.charset.as_deref(), Some("utf8mb4"));
        assert_eq!(config.string("WP_CONTENT_DIR"), Some("/site/content"));
        assert_eq!(config.string("CUSTOM_FLAG"), Some("custom"));
        assert!(matches!(
            config.declaration("WP_DEBUG").unwrap().value,
            Some(Value::Bool(true))
        ));
        let declaration = config.declaration("DB_USER").unwrap();
        assert_eq!(&STATIC[declaration.range.clone()], "DB_USER");
        assert!(config.diagnostics.is_empty());
    }
    #[test]
    fn dynamic_duplicate_conditional_and_mutated_values_are_never_imported_as_literals() {
        for replacement in [
            "define('DB_NAME', getenv('DB_NAME'));",
            "if ($production) define('DB_NAME', 'prod');",
            "define('DB_NAME', 'site'); define('DB_NAME', 'other');",
            "define($name, 'site');",
            "eval($source); define('DB_NAME', 'site');",
            "include 'secrets.php'; define('DB_NAME', 'site');",
        ] {
            let text = STATIC.replace("define('DB_NAME', 'site');", replacement);
            assert!(
                parse(Path::new("/site/wp-config.php"), &text)
                    .unwrap()
                    .database()
                    .is_err(),
                "{replacement}"
            );
        }
        for replacement in [
            "$table_prefix = getenv('PREFIX');",
            "$table_prefix .= 'more_';",
            "$table_prefix = 'site_'; unset($table_prefix);",
            "$table_prefix = 'site_'; mutate($table_prefix);",
        ] {
            let text = STATIC.replace("$table_prefix = 'site_';", replacement);
            assert!(
                parse(Path::new("/site/wp-config.php"), &text)
                    .unwrap()
                    .database()
                    .is_err(),
                "{replacement}"
            );
        }
        let text = STATIC.replace(
            "define('DB_PASSWORD', 'p\\\\ass\\'word');",
            "define('DB_PASSWORD', '');",
        );
        assert_eq!(
            parse(Path::new("/site/wp-config.php"), &text)
                .unwrap()
                .database()
                .unwrap()
                .password,
            ""
        );
    }
    #[test]
    fn discovery_matches_parent_guard_and_all_unsaved_overlays_override_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let install = root.join("wordpress");
        std::fs::create_dir_all(&install).unwrap();
        let parent = root.join("wp-config.php");
        std::fs::write(&parent, STATIC).unwrap();
        assert_eq!(
            load(&install, &BTreeMap::new()).unwrap().unwrap().path,
            parent
        );
        std::fs::write(root.join("wp-settings.php"), "<?php").unwrap();
        assert!(load(&install, &BTreeMap::new()).unwrap().is_none());
        let own = install.join("wp-config.php");
        let mut overlays =
            BTreeMap::from([(own.clone(), Some(STATIC.replace("'site'", "'unsaved'")))]);
        let config = load(&install, &overlays).unwrap().unwrap();
        assert_eq!(config.path, own);
        assert_eq!(config.database().unwrap().database, "unsaved");
        overlays.insert(own, None);
        overlays.insert(root.join("wp-settings.php"), None);
        assert_eq!(
            load(&install, &overlays)
                .unwrap()
                .unwrap()
                .database()
                .unwrap()
                .database,
            "site"
        );
        std::fs::write(&parent, [0xff]).unwrap();
        assert!(load(&install, &overlays).is_err());
        overlays.insert(parent, Some(STATIC.into()));
        assert!(load(&install, &overlays)
            .unwrap()
            .unwrap()
            .database()
            .is_ok());
    }
    #[test]
    fn database_hosts_preserve_transport_and_refuse_unproven_endpoints() {
        for (input, host, port, socket) in [
            ("localhost", "localhost", None, None),
            ("db:3307", "db", Some(3307), None),
            (
                "localhost:/run/mysql.sock",
                "localhost",
                None,
                Some("/run/mysql.sock"),
            ),
            (
                "localhost:3307:/run/mysql.sock",
                "localhost",
                Some(3307),
                Some("/run/mysql.sock"),
            ),
            ("[::1]:3307", "::1", Some(3307), None),
            ("::1", "::1", None, None),
        ] {
            let parsed = parse_host(input).unwrap();
            assert_eq!(parsed, (host.into(), port, socket.map(PathBuf::from)));
        }
        for input in [
            "",
            "db:70000",
            "db:0",
            "db:port",
            "[broken]:3306",
            "db\nsecret",
        ] {
            assert!(parse_host(input).is_err());
        }
    }
}
