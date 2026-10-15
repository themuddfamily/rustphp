//! Suspension-owned Python value views and multi-process debug metadata.
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
#[derive(Default)]
pub struct BackendWorkspace {
    pub subprocesses: Vec<Value>,
    pub labels: BTreeMap<String, String>,
    pub label_input: String,
    pub value_view: Option<(String, String, String)>,
    pub data_view: Option<Value>,
    pub renderer: String,
    pub offset: usize,
    pub rows: usize,
    pub columns: usize,
    pub filter: String,
    pub sort_column: usize,
    pub heatmap: bool,
    pub number_precision: usize,
    pub slice: String,
    pub page_counts: HashMap<i64, usize>,
    pub page_more: HashSet<i64>,
    pub dependencies: HashSet<(PathBuf, usize)>,
    pub async_tasks: Option<String>,
    pub system_info: Option<Value>,
    pub pending_view: bool,
}
