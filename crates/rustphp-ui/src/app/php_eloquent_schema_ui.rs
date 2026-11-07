//! Explicit Laravel connection bindings to already captured database catalogs.
use super::*;
use crate::a11y::AccessibleCombo;
use crate::i18n::tr_static;
use rustphp_db::workspace::{Object, Source};
use rustphp_semantic::php::laravel::eloquent::{CachedColumn, CachedSchema, CachedTable};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::time::SystemTime;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Binding {
    connection: String,
    source: u64,
    namespace: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    enabled: bool,
    bindings: Vec<Binding>,
    /// Read the tables of the project's SQLite connections (`.env` /
    /// `config/database.php`) directly from the database file, read-only.
    sqlite: bool,
}
impl Default for Options {
    fn default() -> Self {
        Options {
            enabled: false,
            bindings: Vec::new(),
            sqlite: true,
        }
    }
}
#[derive(Default)]
pub(super) struct State {
    root: Option<PathBuf>,
    options: Options,
    file_stamp: Option<(SystemTime, u64)>,
    key: Option<u64>,
    error: Option<String>,
    /// The SQLite files of the project's connections, polled every few seconds.
    sqlite_checked: Option<std::time::Instant>,
    sqlite_stamp: Vec<(PathBuf, Option<SystemTime>, u64)>,
}
fn path(root: &Path) -> PathBuf {
    root.join(".rustphp/eloquent-schema.json")
}
impl State {
    fn load(&mut self, root: &Path) {
        let file = path(root);
        let stamp = std::fs::metadata(&file)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        if self.root.as_deref() == Some(root) && stamp == self.file_stamp {
            return;
        }
        self.root = Some(root.into());
        self.file_stamp = stamp;
        self.error = None;
        let loaded = (|| -> Result<Options, String> {
            let mut bytes = Vec::new();
            let file = match std::fs::File::open(&file) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Options::default()),
                Err(e) => return Err(e.to_string()),
            };
            file.take(65537)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() > 65536 {
                return Err("Eloquent schema settings exceed 64 KiB".into());
            }
            let options: Options = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if options.bindings.len() > 256 {
                return Err("Eloquent schema settings exceed 256 connections".into());
            }
            Ok(options)
        })();
        self.options = match loaded {
            Ok(options) => options,
            Err(error) => {
                self.error = Some(error);
                // An unreadable selected policy cannot prove migration storage facts.
                Options {
                    enabled: true,
                    bindings: Vec::new(),
                    sqlite: false,
                }
            }
        };
        self.key = None;
    }
}

impl State {
    /// Refreshes the SQLite file stamp at most every two seconds; true when it changed.
    fn poll_sqlite(&mut self, root: &Path) -> bool {
        let now = std::time::Instant::now();
        if self
            .sqlite_checked
            .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_secs(2))
        {
            return false;
        }
        self.sqlite_checked = Some(now);
        let stamp = rustphp_db::laravel_schema::sqlite_stamp(root);
        if stamp == self.sqlite_stamp {
            return false;
        }
        self.sqlite_stamp = stamp;
        true
    }
}

/// Cached tables of the project's SQLite connections: the default connection's
/// tables match models without `$connection`, the others keep their name.
fn sqlite_tables(schemas: &[rustphp_db::laravel_schema::SqliteSchema]) -> Vec<CachedTable> {
    let mut out = Vec::new();
    for schema in schemas {
        let connection = if schema.default {
            None
        } else {
            schema.connection.clone()
        };
        for (name, columns) in &schema.tables {
            if columns.len() > 4096 {
                continue;
            }
            out.push(CachedTable {
                connection: connection.clone(),
                name: name.clone(),
                columns: columns
                    .iter()
                    .map(|column| CachedColumn {
                        name: column.name.clone(),
                        data_type: column.data_type.clone(),
                        nullable: column.nullable,
                        location: None,
                    })
                    .collect(),
            });
        }
    }
    out
}

/// The cached schema the Eloquent provider binds to, or `None` to keep the
/// migration-derived columns. Explicit connection bindings (when enabled) are
/// authoritative, even when they capture nothing; the default-on SQLite source
/// only adds tables the bindings lack and, alone, applies only when the
/// project's SQLite files actually hold tables.
fn compose_cached(
    options: &Options,
    catalogs: &Catalogs<'_>,
    revision: u64,
    sqlite: impl FnOnce() -> Vec<CachedTable>,
) -> Option<CachedSchema> {
    let mut captured = if options.enabled {
        snapshot(options, catalogs, revision)
    } else {
        CachedSchema {
            revision,
            tables: Vec::new(),
        }
    };
    if options.sqlite {
        // Explicitly bound catalogs stay authoritative over the SQLite file.
        for table in sqlite() {
            if !captured
                .tables
                .iter()
                .any(|t| t.name == table.name && t.connection == table.connection)
            {
                captured.tables.push(table);
            }
        }
    }
    (options.enabled || !captured.tables.is_empty()).then_some(captured)
}

type Catalogs<'a> = Vec<(&'a Source, Vec<&'a [Object]>)>;
type TableSignature = (String, Vec<(String, String, bool)>);

fn tables(objects: &[Object], namespace: &str) -> Option<Vec<TableSignature>> {
    if objects.len() > 4096 {
        return None;
    }
    let mut out = Vec::new();
    for object in objects {
        if !matches!(
            object.kind.to_ascii_lowercase().as_str(),
            "table" | "view" | "base table" | "materialized view" | "foreign table"
        ) {
            continue;
        }
        if object.columns.len() > 4096 {
            return None;
        }
        let full = object.qualified();
        let name = if namespace.is_empty() {
            full
        } else {
            let Some(local) = full.strip_prefix(&format!("{namespace}.")) else {
                continue;
            };
            local.to_string()
        };
        let mut columns = object
            .columns
            .iter()
            .map(|column| {
                (
                    column.name.clone(),
                    column.data_type.clone(),
                    column.nullable,
                )
            })
            .collect::<Vec<_>>();
        columns.sort();
        if columns.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            continue;
        }
        out.push((name, columns));
    }
    out.sort();
    (out.iter().map(|(_, columns)| columns.len()).sum::<usize>() <= 65536).then_some(out)
}

fn snapshot(options: &Options, rows: &Catalogs<'_>, revision: u64) -> CachedSchema {
    let mut result = Vec::new();
    for binding in &options.bindings {
        if options
            .bindings
            .iter()
            .filter(|other| other.connection == binding.connection)
            .count()
            != 1
        {
            continue;
        }
        let Some((_, catalogs)) = rows.iter().find(|(source, _)| source.id == binding.source)
        else {
            continue;
        };
        let mut captures = catalogs
            .iter()
            .map(|objects| tables(objects, &binding.namespace));
        let Some(Some(first)) = captures.next() else {
            continue;
        };
        // Two sessions with different catalogs cannot establish one authoritative schema.
        if captures.any(|other| other.as_ref() != Some(&first)) {
            continue;
        }
        let connection = (!binding.connection.is_empty()).then(|| binding.connection.clone());
        result.extend(first.into_iter().map(|(name, columns)| {
            CachedTable {
                connection: connection.clone(),
                name,
                columns: columns
                    .into_iter()
                    .map(|(name, data_type, nullable)| CachedColumn {
                        name,
                        data_type,
                        nullable,
                        location: None,
                    })
                    .collect(),
            }
        }));
    }
    CachedSchema {
        revision,
        tables: result,
    }
}

impl IdeApp {
    pub(super) fn sync_eloquent_cached_schema(&mut self) {
        self.ensure_php_framework_extensions();
        let Some(provider) = self.orm_ui.eloquent.clone() else {
            return;
        };
        let root = self.project_root();
        self.orm_ui.schema.load(&root);
        let options = self.orm_ui.schema.options.clone();
        let (revision, catalogs) = self.db_panel.database_schema_catalogs(&root);
        let admitted = !self.project_safe_mode();
        if options.sqlite && admitted {
            self.orm_ui.schema.poll_sqlite(&root);
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        root.hash(&mut hash);
        admitted.hash(&mut hash);
        serde_json::to_vec(&options)
            .unwrap_or_default()
            .hash(&mut hash);
        revision.hash(&mut hash);
        if options.sqlite {
            for (file, modified, len) in &self.orm_ui.schema.sqlite_stamp {
                file.hash(&mut hash);
                modified.hash(&mut hash);
                len.hash(&mut hash);
            }
        }
        for (source, captures) in &catalogs {
            serde_json::to_vec(source)
                .unwrap_or_default()
                .hash(&mut hash);
            captures.len().hash(&mut hash);
        }
        let key = hash.finish();
        if self.orm_ui.schema.key == Some(key) {
            return;
        }
        let captured = if admitted {
            compose_cached(&options, &catalogs, key, || {
                sqlite_tables(&rustphp_db::laravel_schema::sqlite_schemas(&root))
            })
        } else {
            None
        };
        provider.set_cached_schema(captured);
        self.orm_ui.schema.key = Some(key);
        self.php_native.reset();
        self.php_inspections.reset_framework_snapshot();
    }

    pub(super) fn eloquent_schema_settings_ui(&mut self, ui: &mut egui::Ui, root: &Path) {
        self.ensure_php_framework_extensions();
        self.orm_ui.schema.load(root);
        let state = &mut self.orm_ui.schema;
        let before = state.options.clone();
        ui.separator();
        ui.checkbox(
            &mut state.options.sqlite,
            tr_static("Read the project's SQLite database schema for Eloquent (tables created by migrations)"),
        );
        if state.options.sqlite {
            if state.sqlite_stamp.is_empty() {
                ui.label(tr_static(
                    "No SQLite connection with a database file (.env DB_CONNECTION / config/database.php)",
                ));
            }
            for (file, modified, _) in &state.sqlite_stamp {
                let shown = file
                    .strip_prefix(root)
                    .unwrap_or(file)
                    .display()
                    .to_string();
                if modified.is_some() {
                    ui.label(shown);
                } else {
                    ui.label(crate::i18n::tr_fmt(
                        "{file} (not created yet)",
                        &[("file", &shown)],
                    ));
                }
            }
        }
        ui.checkbox(
            &mut state.options.enabled,
            tr_static("Use cached database schemas for Eloquent"),
        );
        if let Some(error) = &state.error {
            ui.colored_label(self.theme.error, error);
        }
        if state.options.enabled {
            ui.label(tr_static(
                "Uses cached introspection only. Refresh the database catalog to update types.",
            ));
            ui.label(tr_static(
                "Select a namespace to use unqualified table names.",
            ));
            let (_, catalogs) = self.db_panel.database_schema_catalogs(root);
            let mut remove = None;
            for (index, binding) in state.options.bindings.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr_static("Laravel connection"));
                        ui.add(
                            egui::TextEdit::singleline(&mut binding.connection)
                                .hint_text(tr_static("Default connection"))
                                .desired_width(130.0),
                        );
                        egui::ComboBox::from_id_salt("eloquent-schema-source")
                            .selected_text(
                                catalogs
                                    .iter()
                                    .find(|(s, _)| s.id == binding.source)
                                    .map(|(s, _)| s.name.as_str())
                                    .unwrap_or(tr_static("Select data source")),
                            )
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut binding.source,
                                    0,
                                    tr_static("Select data source"),
                                );
                                for (source, _) in &catalogs {
                                    ui.selectable_value(
                                        &mut binding.source,
                                        source.id,
                                        &source.name,
                                    );
                                }
                            })
                            .combo_named(tr_static("Data source"));
                        if ui.button(tr_static("Remove")).clicked() {
                            remove = Some(index);
                        }
                    });
                    let captures = catalogs
                        .iter()
                        .find(|(s, _)| s.id == binding.source)
                        .map(|(_, c)| c);
                    let mut namespaces = std::collections::BTreeSet::new();
                    if let Some(captures) = captures {
                        for objects in captures {
                            for object in *objects {
                                if !object.catalog.is_empty() {
                                    namespaces.insert(object.catalog.clone());
                                }
                                let namespace = [&object.catalog, &object.schema]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join(".");
                                if !namespace.is_empty() {
                                    namespaces.insert(namespace);
                                }
                            }
                        }
                    }
                    egui::ComboBox::from_id_salt("eloquent-schema-namespace")
                        .selected_text(if binding.namespace.is_empty() {
                            tr_static("Fully qualified table names")
                        } else {
                            &binding.namespace
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut binding.namespace,
                                String::new(),
                                tr_static("Fully qualified table names"),
                            );
                            for namespace in namespaces {
                                ui.selectable_value(
                                    &mut binding.namespace,
                                    namespace.clone(),
                                    namespace,
                                );
                            }
                        })
                        .combo_named(tr_static("Table namespace"));
                    if captures.is_none_or(|captures| captures.is_empty()) {
                        ui.label(tr_static(
                            "No cached schema. Refresh database introspection first.",
                        ));
                    }
                });
            }
            if let Some(index) = remove {
                state.options.bindings.remove(index);
            }
            if state.options.bindings.len() < 256
                && ui.button(tr_static("Add connection")).clicked()
            {
                state.options.bindings.push(Binding::default());
            }
        }
        if state.options != before {
            let file = path(root);
            let saved = (|| -> Result<(), String> {
                let bytes = serde_json::to_vec_pretty(&state.options).map_err(|e| e.to_string())?;
                std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
                let staged = file.with_extension("json.new");
                std::fs::write(&staged, bytes).map_err(|e| e.to_string())?;
                std::fs::rename(&staged, &file).map_err(|e| e.to_string())
            })();
            match saved {
                Ok(()) => {
                    state.root = None;
                    state.error = None;
                }
                Err(error) => state.error = Some(error),
            }
            state.key = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sqlite_tables_follow_the_default_connection_and_keep_named_ones() {
        use rustphp_db::laravel_schema::SqliteSchema;
        let column = |name: &str, data_type: &str, nullable: bool| rustphp_db::ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            primary_key: false,
            default: None,
        };
        let schemas = vec![
            SqliteSchema {
                connection: Some("sqlite".into()),
                default: true,
                file: "/p/database/database.sqlite".into(),
                tables: vec![(
                    "users".into(),
                    vec![
                        column("id", "INTEGER", false),
                        column("email_verified_at", "datetime", true),
                    ],
                )],
            },
            SqliteSchema {
                connection: Some("archive".into()),
                default: false,
                file: "/p/database/archive.sqlite".into(),
                tables: vec![("logs".into(), vec![column("id", "integer", false)])],
            },
        ];
        let tables = sqlite_tables(&schemas);
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].name, "users");
        assert_eq!(tables[0].connection, None);
        assert_eq!(tables[0].columns[1].data_type, "datetime");
        assert!(tables[0].columns[1].nullable);
        assert_eq!(tables[1].connection.as_deref(), Some("archive"));
        let json: Options = serde_json::from_str("{}").unwrap();
        assert!(json.sqlite && !json.enabled);
    }
    #[test]
    fn sqlite_source_without_tables_keeps_migration_columns() {
        let table = |name: &str| CachedTable {
            connection: None,
            name: name.into(),
            columns: Vec::new(),
        };
        let defaults = Options::default();
        // Regression: the default-on SQLite source with no database file must
        // not install an empty cached schema that hides migration columns.
        assert!(compose_cached(&defaults, &Vec::new(), 1, Vec::new).is_none());
        let found = compose_cached(&defaults, &Vec::new(), 2, || vec![table("users")]).unwrap();
        assert_eq!(found.tables.len(), 1);
        assert_eq!(found.revision, 2);
        // Disabled explicit bindings never contribute tables.
        let source = Source {
            id: 1,
            ..Default::default()
        };
        let objects = vec![object("public", "bigint")];
        let rows = vec![(&source, vec![objects.as_slice()])];
        let disabled = Options {
            enabled: false,
            bindings: vec![Binding {
                source: 1,
                ..Default::default()
            }],
            sqlite: true,
        };
        assert!(compose_cached(&disabled, &rows, 3, Vec::new).is_none());
        // Enabled bindings stay authoritative even when they capture nothing.
        let enabled = Options {
            enabled: true,
            bindings: Vec::new(),
            sqlite: false,
        };
        let empty = compose_cached(&enabled, &Vec::new(), 4, || unreachable!()).unwrap();
        assert!(empty.tables.is_empty());
    }
    fn object(namespace: &str, data_type: &str) -> Object {
        Object {
            routine: None,
            related_ddl: Vec::new(),
            catalog: "app".into(),
            schema: namespace.into(),
            name: "users".into(),
            kind: "table".into(),
            columns: vec![rustphp_db::workspace::Column {
                name: "id".into(),
                data_type: data_type.into(),
                nullable: false,
                primary: true,
                default: None,
            }],
            keys: Vec::new(),
            ddl: String::new(),
        }
    }
    #[test]
    fn namespaces_are_only_removed_by_an_explicit_connection_binding() {
        let source = Source {
            id: 1,
            ..Default::default()
        };
        let objects = vec![object("public", "bigint"), object("audit", "varchar")];
        let rows = vec![(&source, vec![objects.as_slice()])];
        let mut options = Options {
            enabled: true,
            bindings: vec![Binding {
                source: 1,
                ..Default::default()
            }],
            sqlite: false,
        };
        let qualified = snapshot(&options, &rows, 1);
        assert_eq!(
            qualified
                .tables
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>(),
            ["app.audit.users", "app.public.users"]
        );
        options.bindings[0].namespace = "app.public".into();
        options.bindings[0].connection = "primary".into();
        let selected = snapshot(&options, &rows, 2);
        assert_eq!(selected.tables.len(), 1);
        assert_eq!(selected.tables[0].name, "users");
        assert_eq!(selected.tables[0].connection.as_deref(), Some("primary"));
        assert_eq!(selected.tables[0].columns[0].data_type, "bigint");
        assert!(!selected.tables[0].columns[0].nullable);
    }
    #[test]
    fn conflicting_catalogs_and_duplicate_connections_do_not_blend_storage_facts() {
        let source = Source {
            id: 1,
            ..Default::default()
        };
        let first = vec![object("public", "bigint")];
        let second = vec![object("public", "varchar")];
        let options = Options {
            enabled: true,
            bindings: vec![Binding {
                source: 1,
                namespace: "app.public".into(),
                ..Default::default()
            }],
            sqlite: false,
        };
        assert!(
            snapshot(&options, &vec![(&source, vec![&first, &second])], 1)
                .tables
                .is_empty()
        );
        assert!(snapshot(&options, &vec![(&source, Vec::new())], 2)
            .tables
            .is_empty());
        let duplicates = Options {
            bindings: vec![options.bindings[0].clone(), options.bindings[0].clone()],
            ..options
        };
        assert!(snapshot(&duplicates, &vec![(&source, vec![&first])], 3)
            .tables
            .is_empty());
    }
}
