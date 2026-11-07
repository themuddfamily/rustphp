//! The schema of a Laravel project's SQLite connections (roadmap "Eloquent":
//! the optional DB-schema source). The connections come from the same static
//! `.env` / `config/database.php` discovery as the Database tool window; the
//! database file is opened read-only and only `sqlite_master` and `PRAGMA
//! table_info` are read, so an empty file (no migrations run yet) simply
//! yields no tables. Server databases are never contacted here.
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::injection::php_data_sources_with_documents;
use crate::workspace::Dialect;
use crate::{quote_ident, ColumnInfo};

/// One SQLite connection of the project and its tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqliteSchema {
    /// The Laravel connection name (`sqlite`, `testing`, …) when known.
    pub connection: Option<String>,
    /// The project's default connection (Eloquent models without a
    /// `$connection` read from it).
    pub default: bool,
    pub file: PathBuf,
    /// `(table, columns)`, tables sorted by name; views are excluded.
    pub tables: Vec<(String, Vec<ColumnInfo>)>,
}

/// A change stamp of the SQLite files of the project's connections
/// (`(path, modified, length)`), cheap enough to poll every frame.
pub fn sqlite_stamp(root: &Path) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    sqlite_files(root, &[])
        .into_iter()
        .map(|(_, _, file)| {
            let meta = std::fs::metadata(&file).ok();
            (
                file,
                meta.as_ref().and_then(|m| m.modified().ok()),
                meta.map_or(0, |m| m.len()),
            )
        })
        .collect()
}

fn connection_name(origin: &str, name: &str) -> Option<String> {
    origin
        .rsplit_once("connections.")
        .map(|(_, connection)| connection.trim().to_string())
        .or_else(|| {
            name.strip_prefix("Laravel (")
                .and_then(|rest| rest.strip_suffix(')'))
                .map(str::to_string)
        })
}

/// `(connection, default, file)` of every SQLite connection with a database file.
fn sqlite_files(
    root: &Path,
    documents: &[(PathBuf, String)],
) -> Vec<(Option<String>, bool, PathBuf)> {
    let laravel = root.join("artisan").is_file() || root.join("config/database.php").is_file();
    if !laravel {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (index, detected) in php_data_sources_with_documents(root, documents)
        .into_iter()
        .enumerate()
    {
        let source = detected.source;
        if source.dialect != Dialect::Sqlite
            || source.ddl_only
            || source.file.as_os_str().is_empty()
            || source.file.as_os_str() == ":memory:"
        {
            continue;
        }
        let file = if source.file.is_absolute() {
            source.file
        } else {
            root.join(source.file)
        };
        out.push((
            connection_name(&detected.origin, &source.name),
            index == 0,
            file,
        ));
    }
    out
}

/// The tables of every SQLite connection whose database file exists.
/// Unreadable or non-SQLite files are skipped rather than reported.
pub fn sqlite_schemas(root: &Path) -> Vec<SqliteSchema> {
    sqlite_schemas_with_documents(root, &[])
}

/// The same with captured unsaved `.env` / config documents.
pub fn sqlite_schemas_with_documents(
    root: &Path,
    documents: &[(PathBuf, String)],
) -> Vec<SqliteSchema> {
    sqlite_files(root, documents)
        .into_iter()
        .filter_map(|(connection, default, file)| {
            let tables = read_tables(&file).ok()?;
            Some(SqliteSchema {
                connection,
                default,
                file,
                tables,
            })
        })
        .collect()
}

/// Base tables (no views, no SQLite internals) with their columns, read-only.
pub fn read_tables(file: &Path) -> anyhow::Result<Vec<(String, Vec<ColumnInfo>)>> {
    if !file.is_file() {
        anyhow::bail!("{} is not a file", file.display());
    }
    let conn = rusqlite::Connection::open_with_flags(
        file,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    let mut names = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let tables: Vec<String> = names
        .query_map([], |row| row.get::<_, String>(0))?
        .filter_map(Result::ok)
        .take(4096)
        .collect();
    let mut out = Vec::with_capacity(tables.len());
    for table in tables {
        let mut info = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(&table)))?;
        let columns: Vec<ColumnInfo> = info
            .query_map([], |row| {
                Ok(ColumnInfo {
                    name: row.get::<_, String>(1)?,
                    data_type: row.get::<_, String>(2).unwrap_or_default(),
                    nullable: row.get::<_, i64>(3).unwrap_or(0) == 0,
                    primary_key: row.get::<_, i64>(5).unwrap_or(0) > 0,
                    default: row.get::<_, Option<String>>(4).unwrap_or(None),
                })
            })?
            .filter_map(Result::ok)
            .collect();
        out.push((table, columns));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("database")).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("artisan"), "#!/usr/bin/env php\n<?php\n").unwrap();
        std::fs::write(
            root.join(".env"),
            "DB_CONNECTION=sqlite\nDB_DATABASE=database/database.sqlite\n",
        )
        .unwrap();
        std::fs::write(
            root.join("config/database.php"),
            r#"<?php return ['default' => env('DB_CONNECTION', 'sqlite'), 'connections' => [
                'sqlite' => ['driver' => 'sqlite', 'database' => env('DB_DATABASE', database_path('database.sqlite'))],
                'archive' => ['driver' => 'sqlite', 'database' => database_path('archive.sqlite')],
                'mysql' => ['driver' => 'mysql', 'host' => env('DB_HOST', '127.0.0.1'), 'database' => 'app', 'username' => 'root', 'password' => ''],
            ]];"#,
        )
        .unwrap();
        let conn = rusqlite::Connection::open(root.join("database/database.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, name varchar NOT NULL, email_verified_at datetime, remember_token varchar);
             CREATE TABLE migrations (id integer primary key, migration varchar not null);
             CREATE VIEW active_users AS SELECT * FROM users;",
        )
        .unwrap();
        dir
    }

    #[test]
    fn migrated_sqlite_connections_expose_their_tables_read_only() {
        let dir = project();
        let schemas = sqlite_schemas(dir.path());
        assert_eq!(schemas.len(), 1, "{schemas:?}");
        let schema = &schemas[0];
        assert_eq!(schema.connection.as_deref(), Some("sqlite"));
        assert!(schema.default);
        assert_eq!(schema.file, dir.path().join("database/database.sqlite"));
        let names: Vec<&str> = schema.tables.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(names, ["migrations", "users"]);
        let users = &schema.tables[1].1;
        let columns: Vec<(&str, &str, bool)> = users
            .iter()
            .map(|c| (c.name.as_str(), c.data_type.as_str(), c.nullable))
            .collect();
        assert_eq!(
            columns,
            [
                ("id", "INTEGER", false),
                ("name", "varchar", false),
                ("email_verified_at", "datetime", true),
                ("remember_token", "varchar", true),
            ]
        );
        assert!(users[0].primary_key);
        // The stamp follows the migrated file only (the archive file does not exist).
        let stamp = sqlite_stamp(dir.path());
        assert_eq!(stamp.len(), 2, "{stamp:?}");
        assert!(stamp
            .iter()
            .any(|(_, modified, len)| modified.is_some() && *len > 0));
    }

    /// The real Laravel 12 skeleton (gated; see rustphp-semantic's skeleton tests).
    #[test]
    fn real_skeleton_sqlite_database_exposes_migrated_tables() {
        let root = Path::new("/root/.local/share/rustphp-tools/laravel-app");
        if !root.join("database/database.sqlite").is_file() || !root.join("artisan").is_file() {
            return;
        }
        let schemas = sqlite_schemas(root);
        let schema = schemas
            .iter()
            .find(|s| s.default)
            .unwrap_or_else(|| panic!("{schemas:?}"));
        assert_eq!(schema.connection.as_deref(), Some("sqlite"));
        assert_eq!(schema.file, root.join("database/database.sqlite"));
        let (_, users) = schema
            .tables
            .iter()
            .find(|(name, _)| name == "users")
            .expect("users table from the default migrations");
        let names: Vec<&str> = users.iter().map(|c| c.name.as_str()).collect();
        for column in [
            "id",
            "name",
            "email",
            "email_verified_at",
            "password",
            "nickname",
        ] {
            assert!(names.contains(&column), "{names:?}");
        }
        assert!(schema.tables.iter().any(|(name, _)| name == "migrations"));
    }

    #[test]
    fn empty_and_missing_databases_yield_no_tables() {
        let dir = project();
        std::fs::write(dir.path().join("database/database.sqlite"), b"").unwrap();
        let schemas = sqlite_schemas(dir.path());
        assert_eq!(schemas.len(), 1, "{schemas:?}");
        assert!(schemas[0].tables.is_empty());
        std::fs::remove_file(dir.path().join("database/database.sqlite")).unwrap();
        assert!(sqlite_schemas(dir.path()).is_empty());
        assert!(read_tables(Path::new("/nonexistent/x.sqlite")).is_err());
        let plain = tempfile::tempdir().unwrap();
        assert!(sqlite_schemas(plain.path()).is_empty());
    }
}
