//! Optional, caller-supplied cached schema. This module never connects to a DB.
use super::*;
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CachedSchema {
    pub revision: u64,
    pub tables: Vec<CachedTable>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CachedTable {
    pub connection: Option<String>,
    pub name: String,
    pub columns: Vec<CachedColumn>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CachedColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub location: Option<Location>,
}
impl Eloquent {
    /// Some opts in to an authoritative cached snapshot. Missing or ambiguous
    /// matches stay unknown instead of resurrecting migration-only columns.
    pub fn set_cached_schema(&self, schema: Option<CachedSchema>) {
        let mut cached = self.cached_schema.write();
        if cached.as_deref() == schema.as_ref() {
            return;
        }
        *cached = schema.map(Arc::new);
        self.schema_generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn cached_columns(&self, db: &PhpDb, class: &ClassInfo) -> Option<Vec<Column>> {
        let cached = self.cached_schema.read().clone()?;
        let mut table = None;
        let mut table_known = false;
        let mut connection = None;
        let mut connection_known = false;
        for (owner, _) in db.hierarchy(&class.self_type()).into_iter().take(32) {
            let source = db
                .text(&owner.location.path)
                .map(|text| model_source(&text, &owner.name))
                .unwrap_or_default();
            if !table_known && source.table_declared {
                if source.table_dynamic {
                    return Some(Vec::new());
                }
                table = source.table;
                table_known = true;
            }
            if !connection_known && source.connection_declared {
                if source.connection_dynamic {
                    return Some(Vec::new());
                }
                connection = source.connection;
                connection_known = true;
            }
        }
        let table = table.unwrap_or_else(|| default_table(&class.name));
        let mut matches = cached
            .tables
            .iter()
            .filter(|item| item.name == table && item.connection == connection);
        let Some(selected) = matches.next() else {
            return Some(Vec::new());
        };
        if matches.next().is_some() {
            return Some(Vec::new());
        }
        if selected.columns.len() > 4096 {
            return Some(Vec::new());
        }
        let mut columns = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for column in &selected.columns {
            if column.name.is_empty() || !seen.insert(&column.name) {
                return Some(Vec::new());
            }
            let location = column.location.as_ref().unwrap_or(&class.location);
            columns.push(Column {
                name: column.name.clone(),
                ty: cached_column_type(&column.data_type),
                nullable: column.nullable,
                file: location.path.clone(),
                range: location.range,
            });
        }
        Some(columns)
    }
}
/// Storage types are hints, not driver-dependent casts. Unknown domains stay mixed.
pub(super) fn cached_column_type(data_type: &str) -> PhpType {
    let ty = data_type.trim().to_ascii_lowercase();
    let ty = ty.split(['(', ' ']).next().unwrap_or("");
    match ty {
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "int2" | "int4"
        | "int8" | "serial" | "bigserial" | "smallserial" => PhpType::Int,
        "float" | "float4" | "float8" | "double" | "real" | "decimal" | "numeric" | "money" => {
            PhpType::Float
        }
        "bool" | "boolean" => PhpType::Bool,
        "char" | "varchar" | "nvarchar" | "nchar" | "text" | "tinytext" | "mediumtext"
        | "longtext" | "uuid" | "enum" | "set" | "binary" | "varbinary" | "blob" | "bytea" => {
            PhpType::String
        }
        "json" | "jsonb" => PhpType::mixed_array(),
        "date" | "datetime" | "timestamp" | "timestamptz" | "time" | "timetz" => carbon(),
        _ => PhpType::Mixed,
    }
}
