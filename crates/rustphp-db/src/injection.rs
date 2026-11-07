//! SQL scopes, static connection imports and source-safe user parameters.
use crate::workspace::*;
use anyhow::{bail, Result};
use std::collections::BTreeMap;
#[path = "laravel_config.rs"]
mod laravel_config;
#[path = "query_parameters.rs"]
pub mod query_parameters;
/// Substitute user parameters only outside quoted strings, identifiers and comments.
/// Values are explicit SQL literals, never identifiers or statement fragments.
pub fn bind_user_parameters(
    sql: &str,
    prefix: &str,
    values: &BTreeMap<String, String>,
) -> Result<String> {
    if prefix.is_empty() || prefix.len() > 8 {
        bail!("Parameter prefix must have 1–8 bytes");
    }
    let bytes = sql.as_bytes();
    let mut output = String::new();
    let (mut i, mut quote, mut line, mut block) = (0, None, false, 0usize);
    let mut dollar: Option<String> = None;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(tag) = &dollar {
            if sql[i..].starts_with(tag.as_str()) {
                output.push_str(tag);
                i += tag.len();
                dollar = None;
            } else {
                let ch = sql[i..].chars().next().unwrap();
                output.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        if line {
            let ch = sql[i..].chars().next().unwrap();
            output.push(ch);
            i += ch.len_utf8();
            if c == b'\n' {
                line = false;
            }
            continue;
        }
        if block > 0 {
            if bytes[i..].starts_with(b"*/") {
                output.push_str("*/");
                block -= 1;
                i += 2;
            } else if bytes[i..].starts_with(b"/*") {
                output.push_str("/*");
                block += 1;
                i += 2;
            } else {
                let ch = sql[i..].chars().next().unwrap();
                output.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        if let Some(q) = quote {
            let ch = sql[i..].chars().next().unwrap();
            output.push(ch);
            i += ch.len_utf8();
            if c == q {
                if bytes.get(i) == Some(&q) {
                    output.push(q as char);
                    i += 1;
                } else {
                    quote = None;
                }
            }
            continue;
        }
        if bytes[i..].starts_with(b"--") {
            output.push_str("--");
            line = true;
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            output.push_str("/*");
            block = 1;
            i += 2;
            continue;
        }
        if c == b'$' {
            if let Some(end) = sql[i + 1..].find('$') {
                let tag = &sql[i..i + end + 2];
                if tag[1..tag.len() - 1]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    dollar = Some(tag.into());
                    output.push_str(tag);
                    i += tag.len();
                    continue;
                }
            }
        }
        if c == b'[' {
            quote = Some(b']');
            output.push('[');
            i += 1;
            continue;
        }
        if b"'\"`".contains(&c) {
            quote = Some(c);
            output.push(c as char);
            i += 1;
            continue;
        }
        if sql[i..].starts_with(prefix)
            && !(prefix == ":"
                && (bytes.get(i.wrapping_sub(1)) == Some(&b':') || bytes.get(i + 1) == Some(&b':')))
        {
            let start = i + prefix.len();
            let end = bytes[start..]
                .iter()
                .position(|b| !b.is_ascii_alphanumeric() && *b != b'_')
                .map(|n| start + n)
                .unwrap_or(bytes.len());
            if end > start {
                let name = &sql[start..end];
                let value = values
                    .get(name)
                    .ok_or_else(|| anyhow::anyhow!("Missing parameter {name}"))?;
                validate_literal(value)?;
                output.push_str(value);
                i = end;
                continue;
            }
        }
        let ch = sql[i..].chars().next().unwrap();
        output.push(ch);
        i += ch.len_utf8();
    }
    Ok(output)
}
fn validate_literal(s: &str) -> Result<()> {
    if s.contains('\\') {
        bail!(
            "Use a backslash-free SQL literal; use the grid for values requiring dialect-specific escaping"
        );
    }

    let s = s.trim();
    if s.eq_ignore_ascii_case("NULL")
        || s.eq_ignore_ascii_case("TRUE")
        || s.eq_ignore_ascii_case("FALSE")
        || s.parse::<i64>().is_ok()
        || s.parse::<f64>().is_ok_and(f64::is_finite)
    {
        return Ok(());
    }
    // National character literals (N'...') keep non-ASCII text intact on
    // providers such as SQL Server, where '...' uses the database code page.
    let s = s
        .strip_prefix(['N', 'n'])
        .filter(|rest| rest.starts_with('\''))
        .unwrap_or(s);
    if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2 {
        let inner = &s[1..s.len() - 1];
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\'' && chars.next() != Some('\'') {
                bail!("Single quotes in parameter literals must be doubled");
            }
        }
        return Ok(());
    }
    bail!("Parameters accept SQL literals only: 'text', N'text', numbers, TRUE/FALSE or NULL")
}
pub fn source_from_url(text: &str, id: u64) -> Result<(Source, String)> {
    let url = url::Url::parse(text.trim())?;
    if url.scheme() == "mongodb+srv" {
        bail!("MongoDB SRV discovery/TLS seed authority is not yet supported by the native single-host source; keep the original URL and configure a supported explicit host instead");
    }
    let dialect = match url.scheme().split('+').next().unwrap_or("") {
        "postgres" | "postgresql" => Dialect::Postgres,
        "mysql" | "mariadb" => Dialect::Mysql,
        "sqlite" => Dialect::Sqlite,
        "mssql" | "sqlserver" => Dialect::SqlServer,
        "oracle" => Dialect::Oracle,
        "db2" => Dialect::Db2,
        "clickhouse" => Dialect::ClickHouse,
        "snowflake" => Dialect::Snowflake,
        "bigquery" => Dialect::BigQuery,
        "redshift" => Dialect::Redshift,
        "mongodb" | "mongodb+srv" => Dialect::Mongo,
        "redis" | "rediss" => Dialect::Redis,
        "cassandra" => Dialect::Cassandra,
        "duckdb" => Dialect::DuckDb,
        _ => bail!("Unsupported database URL scheme"),
    };
    let name = url.host_str().unwrap_or("Local database").to_string();
    let mut options = BTreeMap::new();
    let mut secret = decode_url_component(url.password().unwrap_or(""))?;
    for (k, v) in url.query_pairs() {
        if ["password", "pwd", "token"].contains(&k.to_ascii_lowercase().as_str()) {
            secret = v.into_owned();
        } else {
            options.insert(k.into_owned(), v.into_owned());
        }
    }
    if url.scheme() == "rediss" {
        if options.get("tls").is_some_and(|value| value != "true") {
            bail!("A rediss URL cannot disable TLS");
        }
        options.insert("tls".into(), "true".into());
    }
    let driver = options.remove("driver").unwrap_or_default();
    let file = if dialect == Dialect::Sqlite || dialect == Dialect::DuckDb {
        url.path().into()
    } else {
        Default::default()
    };
    Ok((
        Source {
            id,
            name,
            dialect,
            file,
            host: url.host_str().unwrap_or("").into(),
            port: url.port().unwrap_or(match dialect {
                Dialect::Redis => 6379,
                Dialect::Mongo => 27017,
                _ => 0,
            }),
            database: decode_url_component(url.path().trim_start_matches('/'))?,
            user: decode_url_component(url.username())?,
            driver,
            options,
            ..Default::default()
        },
        secret,
    ))
}
pub fn completions(sql: &str, objects: &[Object]) -> Vec<String> {
    let suffix = sql
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut result = crate::keywords()
        .iter()
        .map(|s| s.to_string())
        .chain(objects.iter().flat_map(|o| {
            std::iter::once(o.name.clone()).chain(o.columns.iter().map(|c| c.name.clone()))
        }))
        .filter(|s| s.to_ascii_lowercase().starts_with(&suffix))
        .collect::<Vec<_>>();
    result.sort();
    result.dedup();
    result
}
pub fn inspect_sql(sql: &str, objects: &[Object]) -> Vec<String> {
    if objects.is_empty() {
        return vec!["Refresh the selected data source to resolve SQL objects".into()];
    }
    let tokens: Vec<_> = sql.split_whitespace().collect();
    let mut issues = vec![];
    for pair in tokens.windows(2) {
        if ["FROM", "JOIN", "UPDATE", "INTO"].contains(&pair[0].to_uppercase().as_str()) {
            let name = pair[1].trim_matches(['"', '`', '[', ']', ',', ';']);
            if !objects.iter().any(|o| {
                o.name.eq_ignore_ascii_case(name) || o.qualified().eq_ignore_ascii_case(name)
            }) && !name.starts_with('(')
                && !name.is_empty()
                && !is_placeholder_or_hole(name)
            {
                issues.push(format!(
                    "Unresolved object {name} in selected resolution scope"
                ));
            }
        }
    }
    issues
}
/// Bind placeholders (`?`, `?1`, `:name`, `$1`, `@p`) and PHP interpolation
/// remnants are values supplied at runtime, never unresolved schema objects.
fn is_placeholder_or_hole(name: &str) -> bool {
    let name = name.trim_end_matches([')', '(']);
    (name.starts_with(['?', ':', '$', '@', '{'])
        && name[1..]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '}' || c == '$'))
        || name.chars().all(|c| c == '_')
}

/// What a context-aware SQL completion item refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlCompletionKind {
    /// A column of a table referenced by the statement (or qualified by alias).
    Column {
        table: String,
        data_type: String,
    },
    /// A table or view of the resolution scope.
    Table,
    Keyword,
}

/// A completion candidate; `rank` orders candidates (lower is better).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlCompletion {
    pub label: String,
    pub kind: SqlCompletionKind,
    pub rank: u8,
}

/// Tables referenced after FROM/JOIN/UPDATE/INTO (and comma lists after FROM)
/// with their aliases.
fn referenced_tables<'a>(sql: &str, objects: &'a [Object]) -> Vec<(&'a Object, Option<String>)> {
    // Tokens: words and commas (commas continue a FROM list).
    let mut words: Vec<&str> = Vec::new();
    for chunk in sql
        .split(|c: char| c.is_whitespace() || c == ';' || c == '(' || c == ')')
        .filter(|w| !w.is_empty())
        .take(4096)
    {
        let mut rest = chunk;
        while let Some(at) = rest.find(',') {
            if at > 0 {
                words.push(&rest[..at]);
            }
            words.push(",");
            rest = &rest[at + 1..];
        }
        if !rest.is_empty() {
            words.push(rest);
        }
    }
    let reserved =
        |w: &str| crate::keywords().iter().any(|k| k.eq_ignore_ascii_case(w)) || w == ",";
    let mut out: Vec<(&Object, Option<String>)> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let upper = words[i].to_ascii_uppercase();
        let from = upper == "FROM";
        if !(from || ["JOIN", "UPDATE", "INTO"].contains(&upper.as_str())) {
            i += 1;
            continue;
        }
        i += 1;
        loop {
            let Some(word) = words.get(i) else { break };
            let name = word.trim_matches(['"', '`', '[', ']']);
            let object = objects.iter().find(|o| {
                o.name.eq_ignore_ascii_case(name) || o.qualified().eq_ignore_ascii_case(name)
            });
            i += 1;
            if words.get(i).is_some_and(|w| w.eq_ignore_ascii_case("AS")) {
                i += 1;
            }
            let alias = words
                .get(i)
                .filter(|w| !reserved(w) && w.chars().all(|c| c.is_alphanumeric() || c == '_'))
                .map(|w| w.to_string());
            if alias.is_some() {
                i += 1;
            }
            if let Some(object) = object {
                if !out.iter().any(|(o, _)| std::ptr::eq(*o, object)) {
                    out.push((object, alias));
                }
            }
            if from && words.get(i) == Some(&",") {
                i += 1;
                continue;
            }
            break;
        }
    }
    out
}

/// Context-aware completion for `sql` with the caret at byte `caret`: after
/// `alias.` only that table's columns; otherwise columns of the referenced
/// tables first, then tables, then other columns and keywords.
pub fn completion_items(sql: &str, caret: usize, objects: &[Object]) -> Vec<SqlCompletion> {
    let caret = caret.min(sql.len());
    let Some(before) = sql.get(..caret) else {
        return Vec::new();
    };
    let prefix = before
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .unwrap_or("");
    let lower = prefix.to_ascii_lowercase();
    let matches = |s: &str| s.to_ascii_lowercase().starts_with(&lower);
    let referenced = referenced_tables(sql, objects);
    let mut out: Vec<SqlCompletion> = Vec::new();
    let mut push = |out: &mut Vec<SqlCompletion>, label: &str, kind: SqlCompletionKind, rank| {
        if matches(label) && !out.iter().any(|c| c.label == label) {
            out.push(SqlCompletion {
                label: label.to_string(),
                kind,
                rank,
            });
        }
    };
    let qualifier = before[..before.len() - prefix.len()]
        .strip_suffix('.')
        .map(|q| {
            q.rsplit(|c: char| !c.is_alphanumeric() && c != '_' && c != '"' && c != '`')
                .next()
                .unwrap_or("")
                .trim_matches(['"', '`'])
        });
    if let Some(qualifier) = qualifier.filter(|q| !q.is_empty()) {
        let target = referenced
            .iter()
            .find(|(o, alias)| {
                alias
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(qualifier))
                    || o.name.eq_ignore_ascii_case(qualifier)
            })
            .map(|(o, _)| *o)
            .or_else(|| {
                objects
                    .iter()
                    .find(|o| o.name.eq_ignore_ascii_case(qualifier))
            });
        if let Some(object) = target {
            for column in &object.columns {
                push(
                    &mut out,
                    &column.name,
                    SqlCompletionKind::Column {
                        table: object.name.clone(),
                        data_type: column.data_type.clone(),
                    },
                    0,
                );
            }
        }
        return out;
    }
    for (object, _) in &referenced {
        for column in &object.columns {
            push(
                &mut out,
                &column.name,
                SqlCompletionKind::Column {
                    table: object.name.clone(),
                    data_type: column.data_type.clone(),
                },
                0,
            );
        }
    }
    for object in objects {
        push(&mut out, &object.name, SqlCompletionKind::Table, 1);
    }
    if referenced.is_empty() {
        for object in objects {
            for column in &object.columns {
                push(
                    &mut out,
                    &column.name,
                    SqlCompletionKind::Column {
                        table: object.name.clone(),
                        data_type: column.data_type.clone(),
                    },
                    2,
                );
            }
        }
    }
    if !prefix.is_empty() {
        for keyword in crate::keywords() {
            push(&mut out, keyword, SqlCompletionKind::Keyword, 3);
        }
    }
    out.sort_by_key(|c| c.rank);
    out
}

pub fn format_sql(sql: &str) -> String {
    let mut result = String::new();
    for (_, statement) in crate::split_statements(sql) {
        if !result.is_empty() {
            result.push_str(";\n\n");
        }
        result.push_str(statement.trim());
    }
    result
}
#[derive(Clone, Debug)]
pub struct Migration {
    pub path: std::path::PathBuf,
    pub framework: String,
    pub revision: String,
    pub dependencies: Vec<String>,
}
/// Reads only the captured project migration files; never imports Django or Alembic.
pub fn migrations(root: &std::path::Path) -> Vec<Migration> {
    let mut out = vec![];
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 8 || out.len() > 5000 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().ok().is_some_and(|t| t.is_symlink()) {
                continue;
            }
            if path.is_dir() {
                if ![".git", ".venv", "venv", "node_modules", "target"]
                    .contains(&entry.file_name().to_string_lossy().as_ref())
                {
                    stack.push((path, depth + 1));
                }
            } else if path.extension().is_some_and(|e| e == "py")
                && path.components().any(|c| {
                    ["migrations", "versions"].contains(&c.as_os_str().to_string_lossy().as_ref())
                })
            {
                if std::fs::metadata(&path)
                    .ok()
                    .is_none_or(|m| m.len() > 2 * 1024 * 1024)
                {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let framework = if text.contains("alembic") {
                        "Alembic"
                    } else if text.contains("migrations.Migration") {
                        "Django"
                    } else {
                        continue;
                    };
                    let revision = text
                        .lines()
                        .find(|s| s.trim_start().starts_with("revision"))
                        .and_then(|s| s.split_once('='))
                        .map(|(_, s)| s.trim().to_string())
                        .unwrap_or_else(|| {
                            path.file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into()
                        });
                    let dependencies = text
                        .lines()
                        .filter(|s| s.contains("down_revision") || s.contains("dependencies"))
                        .map(str::to_string)
                        .collect();
                    out.push(Migration {
                        path,
                        framework: framework.into(),
                        revision,
                        dependencies,
                    });
                }
            }
        }
    }
    out
}
/// Imports explicit literal Django DATABASES dictionaries supplied by the facet authority.
/// Computed settings remain unresolved rather than executing project code.
pub fn from_django_literals(
    id: u64,
    name: &str,
    values: &BTreeMap<String, String>,
) -> Result<(Source, String)> {
    let engine = values.get("ENGINE").map(String::as_str).unwrap_or("");
    let dialect = if engine.contains("sqlite") {
        Dialect::Sqlite
    } else if engine.contains("postgres") {
        Dialect::Postgres
    } else if engine.contains("mysql") {
        Dialect::Mysql
    } else if engine.contains("oracle") {
        Dialect::Oracle
    } else {
        bail!("Django database engine requires an explicitly configured native ODBC driver")
    };
    Ok((
        Source {
            id,
            name: name.into(),
            dialect,
            file: values.get("NAME").cloned().unwrap_or_default().into(),
            database: values.get("NAME").cloned().unwrap_or_default(),
            host: values.get("HOST").cloned().unwrap_or_default(),
            port: values.get("PORT").and_then(|s| s.parse().ok()).unwrap_or(0),
            user: values.get("USER").cloned().unwrap_or_default(),
            ..Default::default()
        },
        values.get("PASSWORD").cloned().unwrap_or_default(),
    ))
}

pub fn parse_hex(text: &str) -> Result<Vec<u8>> {
    let compact = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    if !compact.len().is_multiple_of(2) || !compact.is_ascii() {
        bail!("Binary edits require pairs of hexadecimal digits");
    }
    compact
        .as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn decode_url_component(text: &str) -> Result<String> {
    let mut bytes = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text.as_bytes()[i] == b'%' {
            if i + 2 >= text.len() {
                bail!("Incomplete URL escape");
            }
            bytes.push(u8::from_str_radix(&text[i + 1..i + 3], 16)?);
            i += 3;
        } else {
            bytes.push(text.as_bytes()[i]);
            i += 1;
        }
    }
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod native_url_authority_tests {
    use super::*;
    #[test]
    fn rediss_scheme_carries_tls_and_session_secret_without_plaintext_downgrade() {
        let (source, secret) =
            source_from_url("rediss://person:private%40token@db.example/2", 7).unwrap();
        assert_eq!(source.dialect, Dialect::Redis);
        assert_eq!(source.options.get("tls").map(String::as_str), Some("true"));
        assert_eq!(source.port, 6379);
        assert_eq!(secret, "private@token");
        assert!(!serde_json::to_string(&source).unwrap().contains("private"));
        assert!(source_from_url("rediss://db.example/2?tls=false", 7).is_err());
    }
    #[test]
    fn srv_url_is_rejected_before_a_single_host_definition_can_lose_discovery_authority() {
        let error =
            source_from_url("mongodb+srv://person:secret@cluster.example/data", 8).unwrap_err();
        assert!(error
            .to_string()
            .contains("SRV discovery/TLS seed authority"));
        assert!(!error.to_string().contains("secret"));
        let (source, _) = source_from_url("mongodb://localhost/data", 9).unwrap();
        assert_eq!(source.port, 27017);
    }
}

/// A data source a PHP project declares: Laravel `.env` `DB_*` keys,
/// Doctrine/Symfony `DATABASE_URL`, or Laravel's default SQLite file.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectedSource {
    /// Where it was found (`.env DB_*`, `.env.local DATABASE_URL`, …).
    pub origin: String,
    pub source: Source,
    /// Password (kept out of the saved source; goes to the credential store).
    pub secret: String,
}

/// `KEY=value` pairs of a dotenv file (quotes removed, `${VAR}` expanded
/// from earlier keys).
fn dotenv(text: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let mut value = value.trim().to_string();
        if (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
            || (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2)
        {
            value = value[1..value.len() - 1].to_string();
        } else if let Some(at) = value.find(" #") {
            value.truncate(at);
        }
        for (k, v) in out.clone() {
            value = value.replace(&format!("${{{k}}}"), &v);
        }
        out.insert(key.trim().to_string(), value);
    }
    out
}

/// The Symfony kernel environment named by `APP_ENV` (default `dev`); only
/// plain names are accepted so it can never escape the project directory.
fn app_env(env: &BTreeMap<String, String>) -> String {
    let name = env.get("APP_ENV").map(String::as_str).unwrap_or("dev");
    if !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        name.to_string()
    } else {
        "dev".to_string()
    }
}

/// Data sources declared by the PHP project at `root`.
pub fn php_data_sources(root: &std::path::Path) -> Vec<DetectedSource> {
    php_data_sources_with_documents(root, &[])
}

/// The same static discovery over captured unsaved config/dotenv documents.
pub fn php_data_sources_with_documents(
    root: &std::path::Path,
    documents: &[(std::path::PathBuf, String)],
) -> Vec<DetectedSource> {
    let read = |relative: &str| -> std::io::Result<Option<String>> {
        let path = root.join(relative);
        if let Some((_, text)) = documents.iter().find(|(candidate, _)| candidate == &path) {
            return if text.len() <= 2 * 1024 * 1024 {
                Ok(Some(text.clone()))
            } else {
                Err(std::io::Error::other(
                    "Config input exceeds the static analysis limit",
                ))
            };
        }
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.len() > 2 * 1024 * 1024 => {
                return Err(std::io::Error::other(
                    "Config input exceeds the static analysis limit",
                ))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        match std::fs::read_to_string(path) {
            Ok(text) if text.len() <= 2 * 1024 * 1024 => Ok(Some(text)),
            Ok(_) => Err(std::io::Error::other(
                "Config input exceeds the static analysis limit",
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    };
    let mut found = Vec::new();
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    let mut origin_of: BTreeMap<String, String> = BTreeMap::new();
    // Symfony's Dotenv order: .env, .env.local, .env.$APP_ENV, .env.$APP_ENV.local
    // (later files win). APP_ENV defaults to `dev`.
    let mut names = vec![".env".to_string(), ".env.local".to_string()];
    let mut index = 0;
    while index < names.len() {
        let name = names[index].clone();
        index += 1;
        let Ok(text) = read(&name) else {
            return Vec::new();
        };
        if let Some(text) = text {
            for (k, v) in dotenv(&text) {
                origin_of.insert(k.clone(), name.clone());
                env.insert(k, v);
            }
        }
        if index == 2 {
            let app_env = app_env(&env);
            if !app_env.is_empty() {
                names.push(format!(".env.{app_env}"));
                names.push(format!(".env.{app_env}.local"));
            }
        }
    }
    // Doctrine / Symfony.
    if let Some(url) = env.get("DATABASE_URL").filter(|u| !u.is_empty()) {
        // Kernel parameters are resolved before URL parsing: `%ke` is not a
        // valid percent escape.
        let url = url
            .replace("%kernel.project_dir%", &root.display().to_string())
            .replace("%kernel.environment%", &app_env(&env));
        if let Ok((mut source, secret)) = source_from_url(&url, 0) {
            if source.dialect == Dialect::Sqlite {
                let path = url
                    .split_once(":///")
                    .map(|(_, p)| p.split(['?', '#']).next().unwrap_or_default())
                    .unwrap_or_default();
                let file = std::path::PathBuf::from(path);
                source.file = if file.is_absolute() || file.as_os_str().is_empty() {
                    file
                } else {
                    root.join(file)
                };
            }
            source.name = format!("{} (DATABASE_URL)", source.name);
            found.push(DetectedSource {
                origin: format!("{} DATABASE_URL", origin_of["DATABASE_URL"]),
                source,
                secret,
            });
        }
    }
    // Actual config takes priority over the conventional .env heuristic.
    // Unknown/dynamic config is never silently replaced by a guessed SQLite DB.
    match read("config/database.php") {
        Ok(Some(text)) => {
            found.extend(laravel_config::sources(root, &text, &env));
            return found;
        }
        Err(_) => return found,
        Ok(None) => {}
    }
    // Laravel without a saved config file.
    let laravel = root.join("artisan").is_file() || root.join("config/database.php").is_file();
    if laravel {
        let connection = env
            .get("DB_CONNECTION")
            .cloned()
            .unwrap_or_else(|| "sqlite".into())
            .to_ascii_lowercase();
        let dialect = match connection.as_str() {
            "mysql" | "mariadb" => Some(Dialect::Mysql),
            "pgsql" | "postgres" | "postgresql" => Some(Dialect::Postgres),
            "sqlsrv" => Some(Dialect::SqlServer),
            "sqlite" => Some(Dialect::Sqlite),
            _ => None,
        };
        if let Some(dialect) = dialect {
            let get = |k: &str| env.get(k).cloned().unwrap_or_default();
            let database = get("DB_DATABASE");
            let mut source = Source {
                id: 0,
                name: format!("Laravel ({connection})"),
                dialect,
                ..Default::default()
            };
            if dialect == Dialect::Sqlite {
                let file = if database.is_empty() {
                    root.join("database/database.sqlite")
                } else if std::path::Path::new(&database).is_absolute() {
                    std::path::PathBuf::from(&database)
                } else {
                    root.join(&database)
                };
                source.file = file;
            } else {
                source.host = get("DB_HOST");
                source.port = get("DB_PORT").parse().unwrap_or(match dialect {
                    Dialect::Mysql => 3306,
                    Dialect::Postgres => 5432,
                    Dialect::SqlServer => 1433,
                    _ => 0,
                });
                source.database = database;
                source.user = get("DB_USERNAME");
            }
            let origin = origin_of
                .get("DB_CONNECTION")
                .map(|o| format!("{o} DB_*"))
                .unwrap_or_else(|| "config/database.php (default sqlite)".into());
            found.push(DetectedSource {
                origin,
                source,
                secret: get("DB_PASSWORD"),
            });
        }
    }
    found
}

#[cfg(test)]
mod php_source_tests {
    use super::*;

    #[test]
    fn laravel_env_and_doctrine_url_become_data_sources() {
        let dir = tempfile_dir();
        std::fs::write(dir.join("artisan"), "").unwrap();
        std::fs::write(
            dir.join(".env"),
            "APP_NAME=x\nDB_CONNECTION=pgsql\nDB_HOST=127.0.0.1\nDB_PORT=5433\nDB_DATABASE=shop\nDB_USERNAME=app\nDB_PASSWORD=\"s3cret\"\nDATABASE_URL=\"mysql://user:pw@db.local:3307/blog?serverVersion=8.0\"\n",
        )
        .unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].source.dialect, Dialect::Mysql);
        assert_eq!(found[0].source.host, "db.local");
        assert_eq!(found[0].source.port, 3307);
        assert_eq!(found[0].source.database, "blog");
        assert_eq!(found[0].secret, "pw");
        assert_eq!(found[1].source.dialect, Dialect::Postgres);
        assert_eq!(
            (found[1].source.host.as_str(), found[1].source.port),
            ("127.0.0.1", 5433)
        );
        assert_eq!(found[1].source.database, "shop");
        assert_eq!(found[1].source.user, "app");
        assert_eq!(found[1].secret, "s3cret");
        std::fs::write(dir.join(".env"), "APP_NAME=x\n").unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found[0].source.dialect, Dialect::Sqlite);
        assert_eq!(found[0].source.file, dir.join("database/database.sqlite"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn symfony_database_url_uses_app_env_files_and_kernel_placeholders() {
        let dir = std::env::temp_dir().join(format!("rustphp-db-symfony-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".env"),
            "APP_ENV=dev\n# DATABASE_URL=\"mysql://x@y/z\"\nDATABASE_URL=\"sqlite:///%kernel.project_dir%/var/data_%kernel.environment%.db\"\n",
        )
        .unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].source.dialect, Dialect::Sqlite);
        assert_eq!(found[0].source.file, dir.join("var/data_dev.db"));
        // `.env.$APP_ENV` overrides `.env`; `.env.$APP_ENV.local` overrides both.
        std::fs::write(dir.join(".env.local"), "APP_ENV=test\n").unwrap();
        std::fs::write(
            dir.join(".env.test"),
            "DATABASE_URL=\"sqlite:///%kernel.project_dir%/var/t_%kernel.environment%.db?x=1\"\n",
        )
        .unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found[0].source.file, dir.join("var/t_test.db"));
        assert_eq!(found[0].origin, ".env.test DATABASE_URL");
        std::fs::write(
            dir.join(".env.test.local"),
            "DATABASE_URL=\"postgresql://app:pw@db:5432/app?serverVersion=16\"\n",
        )
        .unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found[0].source.dialect, Dialect::Postgres);
        assert_eq!(found[0].secret, "pw");
        // Unsafe environment names never reach a file name.
        std::fs::write(dir.join(".env.local"), "APP_ENV=../../etc\n").unwrap();
        let found = php_data_sources(&dir);
        assert_eq!(found[0].source.file, dir.join("var/data_dev.db"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn table(name: &str, columns: &[&str]) -> Object {
        Object {
            routine: None,
            related_ddl: vec![],
            catalog: String::new(),
            schema: "main".into(),
            name: name.into(),
            kind: "table".into(),
            columns: columns
                .iter()
                .map(|c| crate::workspace::Column {
                    name: c.to_string(),
                    data_type: "TEXT".into(),
                    nullable: true,
                    primary: false,
                    default: None,
                })
                .collect(),
            keys: vec![],
            ddl: String::new(),
        }
    }

    #[test]
    fn completion_prefers_columns_of_referenced_tables_and_aliases() {
        let objects = [
            table("users", &["id", "email", "name"]),
            table("posts", &["id", "title", "user_id"]),
        ];
        let labels = |sql: &str| {
            let caret = sql.find('|').unwrap();
            let sql = sql.replace('|', "");
            completion_items(&sql, caret, &objects)
                .into_iter()
                .map(|c| c.label)
                .collect::<Vec<_>>()
        };
        let items = labels("SELECT * FROM users WHERE |");
        assert_eq!(&items[..3], ["id", "email", "name"]);
        assert!(items.contains(&"posts".to_string()));
        assert!(!items.contains(&"title".to_string()));
        // The FROM clause after the caret still decides the columns.
        let items = labels("SELECT e| FROM users");
        assert_eq!(items[0], "email");
        assert!(!items.contains(&"id".to_string()));
        // Alias and table qualifiers restrict to that table.
        assert_eq!(
            labels("SELECT p.| FROM users u JOIN posts AS p ON p.user_id = u.id"),
            ["id", "title", "user_id"]
        );
        assert_eq!(labels("SELECT u.e| FROM users u, posts p"), ["email"]);
        // Keywords complete a typed prefix.
        assert!(labels("SELECT * FROM users WH|").contains(&"WHERE".to_string()));
        let kinds = completion_items("SELECT  FROM users", 7, &objects);
        assert_eq!(
            kinds[0].kind,
            SqlCompletionKind::Column {
                table: "users".into(),
                data_type: "TEXT".into()
            }
        );
    }

    #[test]
    fn placeholders_and_interpolations_are_not_unresolved_objects() {
        let objects = [table("users", &["id"])];
        assert!(inspect_sql(
            "SELECT * FROM users WHERE id = ? AND name = :name AND x = $1",
            &objects
        )
        .is_empty());
        assert!(inspect_sql("SELECT * FROM :table JOIN ? ON 1", &objects).is_empty());
        assert!(inspect_sql("SELECT * FROM ____", &objects).is_empty());
        assert_eq!(
            inspect_sql("SELECT * FROM missing", &objects),
            ["Unresolved object missing in selected resolution scope"]
        );
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rustphp-db-php-sources-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
