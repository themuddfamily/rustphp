//! Static Laravel connection settings. No config PHP or user helpers execute.
use super::*;
use rustphp_syntax::php::ast::{self, Expr, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use std::path::Path;

#[derive(Clone, Debug)]
enum Value {
    Text(String),
    Bool(bool),
    Map(BTreeMap<String, Value>),
    Null,
    Unknown,
}
impl Value {
    fn complete(&self) -> bool {
        match self {
            Self::Unknown => false,
            Self::Map(values) => values.values().all(Self::complete),
            _ => true,
        }
    }
    fn text(&self) -> Option<&str> {
        if let Self::Text(text) = self {
            Some(text)
        } else {
            None
        }
    }
    fn map(&self) -> Option<&BTreeMap<String, Value>> {
        if let Self::Map(map) = self {
            Some(map)
        } else {
            None
        }
    }
}

fn integer(raw: &str) -> Option<u64> {
    let raw = raw.replace('_', "").to_ascii_lowercase();
    let (digits, base) = if let Some(value) = raw.strip_prefix("0x") {
        (value, 16)
    } else if let Some(value) = raw.strip_prefix("0b") {
        (value, 2)
    } else if let Some(value) = raw.strip_prefix("0o") {
        (value, 8)
    } else if raw.starts_with('0') && raw.len() > 1 {
        (&raw[1..], 8)
    } else {
        (raw.as_str(), 10)
    };
    u64::from_str_radix(digits, base).ok()
}

fn quoted(raw: &str) -> Option<String> {
    let quote = *raw.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') || raw.as_bytes().last() != Some(&quote) {
        return None;
    }
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    let mut out = String::new();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let Some(next) = chars.next() else {
            out.push('\\');
            break;
        };
        if quote == b'\'' {
            if !matches!(next, '\\' | '\'') {
                out.push('\\');
            }
            out.push(next);
            continue;
        }
        match next {
            '\\' | '"' | '$' => out.push(next),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\u{b}'),
            'e' => out.push('\u{1b}'),
            'f' => out.push('\u{c}'),
            'x' if chars.peek().is_some_and(char::is_ascii_hexdigit) => {
                let mut value = chars.next()?.to_digit(16)?;
                if chars.peek().is_some_and(char::is_ascii_hexdigit) {
                    value = value * 16 + chars.next()?.to_digit(16)?;
                }
                // Non-UTF-8 byte escapes cannot name a UTF-8 host source safely.
                if value > 127 {
                    return None;
                }
                out.push(char::from_u32(value)?);
            }
            '0'..='7' => {
                let mut value = next.to_digit(8)?;
                for _ in 0..2 {
                    if chars.peek().is_some_and(|ch| matches!(ch, '0'..='7')) {
                        value = value * 8 + chars.next()?.to_digit(8)?;
                    }
                }
                if value > 127 {
                    return None;
                }
                out.push(char::from_u32(value)?);
            }
            'u' if chars.peek() == Some(&'{') => {
                chars.next();
                let mut digits = String::new();
                while chars.peek().is_some_and(char::is_ascii_hexdigit) {
                    digits.push(chars.next()?);
                }
                if chars.next() != Some('}') {
                    return None;
                }
                out.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
            }
            _ => {
                out.push('\\');
                out.push(next);
            }
        }
    }
    Some(out)
}

struct Reader<'a> {
    root: &'a Path,
    env: &'a BTreeMap<String, String>,
    helpers: bool,
    budget: usize,
}
impl Reader<'_> {
    fn value(&mut self, node: &PhpSyntaxNode, depth: u8) -> Value {
        if depth > 32 || self.budget == 0 {
            return Value::Unknown;
        }
        self.budget -= 1;
        match node.kind().node() {
            Some(N::Literal) => {
                let Some(literal) = ast::Literal::cast(node.clone()) else {
                    return Value::Unknown;
                };
                let Some(token) = literal.token() else {
                    return Value::Unknown;
                };
                match token.kind().token() {
                    Some(T::ConstantEncapsedString) => quoted(token.text())
                        .map(Value::Text)
                        .unwrap_or(Value::Unknown),
                    Some(T::LNumber) => integer(token.text())
                        .map(|value| Value::Text(value.to_string()))
                        .unwrap_or(Value::Unknown),
                    Some(T::Dir) => {
                        Value::Text(self.root.join("config").to_string_lossy().into_owned())
                    }
                    Some(T::File) => Value::Text(
                        self.root
                            .join("config/database.php")
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    _ => Value::Unknown,
                }
            }
            Some(N::ConstFetch) => match node.text().to_string().to_ascii_lowercase().as_str() {
                "null" => Value::Null,
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "directory_separator" => Value::Text(std::path::MAIN_SEPARATOR.to_string()),
                _ => Value::Unknown,
            },
            Some(N::ParenExpr) => node
                .children()
                .find_map(Expr::cast)
                .map(|expr| self.value(expr.syntax(), depth + 1))
                .unwrap_or(Value::Unknown),
            Some(N::BinaryExpr) => {
                let Some(binary) = ast::BinaryExpr::cast(node.clone()) else {
                    return Value::Unknown;
                };
                if !binary.op().is_some_and(|op| op.text() == ".") {
                    return Value::Unknown;
                }
                let (Some(left), Some(right)) = (binary.lhs(), binary.rhs()) else {
                    return Value::Unknown;
                };
                match (
                    self.value(left.syntax(), depth + 1),
                    self.value(right.syntax(), depth + 1),
                ) {
                    (Value::Text(left), Value::Text(right)) => Value::Text(left + &right),
                    _ => Value::Unknown,
                }
            }
            Some(N::ArrayExpr) => {
                let Some(array) = ast::ArrayExpr::cast(node.clone()) else {
                    return Value::Unknown;
                };
                let mut map = BTreeMap::new();
                for item in array.items() {
                    if item.is_spread() || item.by_ref() {
                        return Value::Unknown;
                    }
                    let Some(key) = item.key() else { continue };
                    let Value::Text(key) = self.value(key.syntax(), depth + 1) else {
                        return Value::Unknown;
                    };
                    let value = item
                        .value()
                        .map(|value| self.value(value.syntax(), depth + 1))
                        .unwrap_or(Value::Unknown);
                    map.insert(key, value);
                }
                Value::Map(map)
            }
            Some(N::FuncCall) => self.call(node, depth),
            _ => Value::Unknown,
        }
    }
    fn call(&mut self, node: &PhpSyntaxNode, depth: u8) -> Value {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return Value::Unknown;
        };
        let Some(name) = call.name().map(|name| name.text()) else {
            return Value::Unknown;
        };
        if !self.helpers && !name.starts_with('\\') {
            return Value::Unknown;
        }
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        let Some(args) = call.args() else {
            return Value::Unknown;
        };
        if args.is_first_class_callable() || args.is_partial_application() {
            return Value::Unknown;
        }
        let parameters: &[&str] = match name.as_str() {
            "env" => &["key", "default"],
            "base_path" | "database_path" | "storage_path" => &["path"],
            _ => return Value::Unknown,
        };
        let mut values = vec![None; parameters.len()];
        let mut position = 0;
        let mut named = false;
        for arg in args.args() {
            if arg.is_spread() {
                return Value::Unknown;
            }
            let index = if let Some(name) = arg.name() {
                named = true;
                let Some(index) = parameters
                    .iter()
                    .position(|parameter| *parameter == name.name())
                else {
                    return Value::Unknown;
                };
                index
            } else {
                if named {
                    return Value::Unknown;
                }
                let index = position;
                position += 1;
                index
            };
            if index >= values.len() || values[index].is_some() {
                return Value::Unknown;
            }
            let Some(expr) = arg.value() else {
                return Value::Unknown;
            };
            let value = self.value(expr.syntax(), depth + 1);
            if !value.complete() {
                return Value::Unknown;
            }
            values[index] = Some(value);
        }
        if name == "env" {
            let Some(Value::Text(key)) = values[0].as_ref() else {
                return Value::Unknown;
            };
            if let Some(value) = self.env.get(key) {
                return match value.to_ascii_lowercase().as_str() {
                    "null" | "(null)" => Value::Null,
                    "empty" | "(empty)" => Value::Text(String::new()),
                    "true" | "(true)" => Value::Bool(true),
                    "false" | "(false)" => Value::Bool(false),
                    _ => Value::Text(value.clone()),
                };
            }
            return values[1].take().unwrap_or(Value::Null);
        }
        let base = match name.as_str() {
            "base_path" => self.root.to_path_buf(),
            "database_path" => self.root.join("database"),
            "storage_path" => self.root.join("storage"),
            _ => return Value::Unknown,
        };
        let relative = values[0].take();
        match relative {
            None | Some(Value::Null) => Value::Text(base.to_string_lossy().into_owned()),
            Some(Value::Text(relative)) => Value::Text(
                base.join(relative.trim_start_matches(['/', '\\']))
                    .to_string_lossy()
                    .into_owned(),
            ),
            _ => Value::Unknown,
        }
    }
}

pub(super) fn sources(
    root: &Path,
    text: &str,
    env: &BTreeMap<String, String>,
) -> Vec<DetectedSource> {
    if text.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let parse = rustphp_syntax::php::parse(text);
    if !parse.errors().is_empty() {
        return Vec::new();
    }
    let syntax = parse.syntax_node();
    // Return expressions must belong to the config file itself, not a nested
    // callback/function/class. Arbitrary user statements never run.
    let Some(return_) = syntax
        .descendants()
        .filter_map(ast::ReturnStmt::cast)
        .find(|return_| {
            !return_.syntax().ancestors().skip(1).any(|parent| {
                matches!(
                    parent.kind().node(),
                    Some(
                        N::FunctionDecl
                            | N::MethodDecl
                            | N::Closure
                            | N::ArrowFunction
                            | N::PropertyHook
                            | N::ClassDecl
                            | N::TraitDecl
                            | N::InterfaceDecl
                            | N::EnumDecl
                            | N::AnonymousClass
                    )
                )
            })
        })
    else {
        return Vec::new();
    };
    // A conditional earlier return makes the active connection map unknown.
    // Namespace and ordinary lexical blocks do not make a return conditional.
    if return_.syntax().ancestors().skip(1).any(|parent| {
        !matches!(
            parent.kind().node(),
            Some(N::NamespaceDecl | N::Block | N::SourceFile)
        )
    }) {
        return Vec::new();
    }
    let Some(value) = return_.expr() else {
        return Vec::new();
    };
    let helpers = !syntax.descendants().any(|node| {
        matches!(node.kind().node(), Some(N::NamespaceDecl | N::FunctionDecl))
            || node.kind().node() == Some(N::UseDecl)
                && node
                    .descendants_with_tokens()
                    .filter_map(|item| item.into_token())
                    .any(|token| token.kind().token() == Some(T::Function))
    });
    let mut reader = Reader {
        root,
        env,
        helpers,
        budget: 16_384,
    };
    let value = reader.value(value.syntax(), 0);
    let Some(config) = value.map() else {
        return Vec::new();
    };
    let default = config.get("default").and_then(Value::text);
    let Some(connections) = config.get("connections").and_then(Value::map) else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for (name, value) in connections {
        let Some(connection) = value.map() else {
            continue;
        };
        if let Some(source) = connection_source(root, name, connection) {
            sources.push((default == Some(name), source));
        }
    }
    sources.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.source.name.cmp(&right.1.source.name))
    });
    sources.into_iter().map(|(_, source)| source).collect()
}

fn connection_source(
    root: &Path,
    name: &str,
    config: &BTreeMap<String, Value>,
) -> Option<DetectedSource> {
    let driver = config.get("driver")?.text()?;
    let dialect = match driver.to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => Dialect::Mysql,
        "pgsql" | "postgres" | "postgresql" => Dialect::Postgres,
        "sqlsrv" => Dialect::SqlServer,
        "sqlite" => Dialect::Sqlite,
        _ => return None,
    };
    let mut secret = String::new();
    let mut source = match config.get("url") {
        Some(Value::Text(url)) if !url.is_empty() => {
            let (source, password) = source_from_url(url, 0).ok()?;
            if source.dialect != dialect {
                return None;
            }
            secret = password;
            source
        }
        Some(Value::Unknown | Value::Map(_) | Value::Bool(true)) => return None,
        _ => Source {
            dialect,
            ..Default::default()
        },
    };
    source.name = format!("Laravel ({name})");
    let get = |key: &str| -> Option<String> {
        match config.get(key) {
            None | Some(Value::Null) => Some(String::new()),
            Some(value) => value.text().map(str::to_string),
        }
    };
    let has_url = matches!(config.get("url"), Some(Value::Text(url)) if !url.is_empty());
    if !has_url {
        if dialect == Dialect::Sqlite {
            let database = get("database")?;
            if database.is_empty() {
                return None;
            }
            source.file = if database == ":memory:" || Path::new(&database).is_absolute() {
                database.into()
            } else {
                root.join(database)
            };
        } else {
            source.host = get("host")?;
            source.database = get("database")?;
            source.user = get("username")?;
            let port = get("port")?;
            source.port = if port.is_empty() {
                match dialect {
                    Dialect::Mysql => 3306,
                    Dialect::Postgres => 5432,
                    Dialect::SqlServer => 1433,
                    _ => 0,
                }
            } else {
                port.parse().ok()?
            };
        }
        secret = match config.get("password") {
            Some(Value::Bool(value)) => {
                if *value {
                    "1".into()
                } else {
                    String::new()
                }
            }
            _ => get("password")?,
        };
    }
    Some(DetectedSource {
        origin: format!("config/database.php connections.{name}"),
        source,
        secret,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"<?php return [
        'default' => 'reports',
        'connections' => [
            'local' => ['driver'=>'sqlite', 'database'=>database_path('local.sqlite')],
            'reports' => ['driver'=>'pgsql', 'host'=>'db.internal', 'port'=>6432,
                'database'=>'reports', 'username'=>'reader', 'password'=>'it\'s a fixture'],
        ],
    ];"#;

    #[test]
    fn literal_connections_use_actual_driver_and_default_first() {
        let root = tempfile::tempdir().unwrap();
        let found = sources(root.path(), CONFIG, &BTreeMap::new());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].source.name, "Laravel (reports)");
        assert_eq!(found[0].source.dialect, Dialect::Postgres);
        assert_eq!(found[0].source.host, "db.internal");
        assert_eq!(found[0].source.port, 6432);
        assert_eq!(found[0].source.database, "reports");
        assert_eq!(found[0].secret, "it's a fixture");
        assert_eq!(
            found[1].source.file,
            root.path().join("database/local.sqlite")
        );
    }

    #[test]
    fn php_integer_port_literals_keep_their_base() {
        let root = tempfile::tempdir().unwrap();
        for (literal, port) in [
            ("0x10", 16),
            ("0b1010", 10),
            ("0o20", 16),
            ("020", 16),
            ("6_432", 6432),
        ] {
            let config = format!("<?php return ['connections'=>['db'=>['driver'=>'mysql','port'=>{literal},'database'=>'data']]];");
            assert_eq!(
                sources(root.path(), &config, &BTreeMap::new())[0]
                    .source
                    .port,
                port
            );
        }
    }

    #[test]
    fn captured_env_and_config_override_disk_without_running_php() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::write(
            root.path().join("config/database.php"),
            "<?php return run_config();",
        )
        .unwrap();
        std::fs::write(
            root.path().join(".env"),
            "DB_CONNECTION=wrong\nDB_PASSWORD=old\n",
        )
        .unwrap();
        let config = "<?php return ['default'=>env('DB_CONNECTION', 'sqlite'), 'connections'=>['pg'=>['driver'=>'pgsql','host'=>env('DB_HOST','localhost'),'database'=>'data','password'=>env('DB_PASSWORD')], 'sqlite'=>['driver'=>'sqlite','database'=>database_path('app.sqlite')]]];";
        let documents = vec![
            (root.path().join("config/database.php"), config.into()),
            (
                root.path().join(".env"),
                "DB_CONNECTION=pg\nDB_PASSWORD=initial\n".into(),
            ),
            (
                root.path().join(".env.local"),
                "DB_HOST=overlay.host\nDB_PASSWORD=false\n".into(),
            ),
        ];
        let found = php_data_sources_with_documents(root.path(), &documents);
        assert_eq!(found[0].source.name, "Laravel (pg)");
        assert_eq!(found[0].source.host, "overlay.host");
        assert_eq!(found[0].source.port, 5432);
        assert_eq!(found[0].secret, "");
        assert!(!found[0].source.options.contains_key("password"));
    }

    #[test]
    fn unknown_existing_config_does_not_invent_sqlite_or_execute_helpers() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::write(root.path().join("artisan"), "").unwrap();
        let marker = root.path().join("executed");
        let config = format!("<?php file_put_contents({}, 'bad'); return ['connections'=>['custom'=>['driver'=>project_driver(),'database'=>'data']]];", serde_json::to_string(&marker.to_string_lossy()).unwrap());
        std::fs::write(root.path().join("config/database.php"), config).unwrap();
        assert!(php_data_sources(root.path()).is_empty());
        assert!(!marker.exists());
        for config in [
            "<?php return ['connections'=>['db'=>['driver'=>'sqlite','database'=>database_path(...)]]];",
            "<?php function env($k,$d=null){return 'mysql';} return ['connections'=>['db'=>['driver'=>env('DB_CONNECTION','sqlite'),'database'=>'x']]];",
            "<?php return ['connections'=>['db'=>['driver'=>'mysql','host'=>hostname_from_service(),'database'=>'x']]];",
        ] {
            assert!(sources(root.path(), config, &BTreeMap::new()).is_empty());
        }
    }

    #[test]
    fn named_known_helpers_bind_arguments_without_evaluating_opaque_defaults() {
        let root = tempfile::tempdir().unwrap();
        let config = "<?php return ['connections'=>['db'=>['driver'=>env(default:'sqlite',key:'DRIVER'),'database'=>database_path(path:'named.sqlite')]]];";
        let found = sources(root.path(), config, &BTreeMap::new());
        assert_eq!(
            found[0].source.file,
            root.path().join("database/named.sqlite")
        );
        let config = "<?php return ['connections'=>['db'=>['driver'=>env('DRIVER', project_default()),'database'=>'data']]];";
        let env = BTreeMap::from([("DRIVER".into(), "mysql".into())]);
        assert!(sources(root.path(), config, &env).is_empty());
    }

    #[test]
    fn file_returns_respect_namespace_and_conditional_precedence() {
        let root = tempfile::tempdir().unwrap();
        let namespaced = "<?php namespace Config; return ['connections'=>['db'=>['driver'=>'mysql','database'=>'literal']]];";
        assert_eq!(sources(root.path(), namespaced, &BTreeMap::new()).len(), 1);
        let conditional = "<?php if (tenant_enabled()) { return tenant_connections(); } return ['connections'=>['db'=>['driver'=>'mysql','database'=>'fallback']]];";
        assert!(sources(root.path(), conditional, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn known_paths_urls_and_string_bytes_are_preserved() {
        let root = tempfile::tempdir().unwrap();
        let config = r#"<?php return ['connections'=>[
          'one'=>['driver'=>'mysql','url'=>'mysql://u:fixture%40secret@db:3307/blog'],
          'two'=>['driver'=>'sqlite','database'=>__DIR__.'/../database/local.sqlite'],
          'memory'=>['driver'=>'sqlite','database'=>':memory:'],
        ]];"#;
        let found = sources(root.path(), config, &BTreeMap::new());
        let mysql = found
            .iter()
            .find(|source| source.source.dialect == Dialect::Mysql)
            .unwrap();
        assert_eq!(mysql.source.host, "db");
        assert_eq!(mysql.source.port, 3307);
        assert_eq!(mysql.secret, "fixture@secret");
        assert!(found
            .iter()
            .any(|source| source.source.file == Path::new(":memory:")));
        assert!(found.iter().any(
            |source| source.source.file == root.path().join("config/../database/local.sqlite")
        ));
        assert_eq!(
            quoted(r#""quoted\"\\\$\n\u{3c0}""#).unwrap(),
            "quoted\"\\$\nπ"
        );
    }
}
