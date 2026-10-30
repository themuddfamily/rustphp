//! Typed, read-only query continuation protocol for import-free WASM guests.
use super::{Capability, Request, Response, RuntimeManifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

pub const PHP_QUERY_API_VERSION: u32 = 1;
pub const MAX_PHP_QUERY_ROUNDS: usize = 4;
pub const MAX_PHP_QUERY_BATCH: usize = 8;
pub const MAX_PHP_QUERY_ITEMS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpQuery {
    pub id: u32,
    pub query: PhpQueryKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PhpQueryKind {
    SyntaxAt {
        offset: usize,
    },
    SyntaxNodes {
        start: usize,
        end: usize,
        limit: usize,
    },
    TypeAt {
        offset: usize,
    },
    SymbolAt {
        offset: usize,
    },
    VariablesAt {
        offset: usize,
        limit: usize,
    },
    MembersAt {
        offset: usize,
        limit: usize,
    },
    Members {
        class: String,
        limit: usize,
    },
    Declarations {
        limit: usize,
    },
    /// Semantic occurrences in the captured document only, excluding strings
    /// and PHPDoc; no workspace enumeration or filesystem path is accepted.
    References {
        offset: usize,
        limit: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpSpan {
    pub start: usize,
    pub end: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpSyntaxElement {
    pub kind: String,
    pub range: PhpSpan,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpLocation {
    pub path: String,
    pub range: PhpSpan,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpSymbol {
    pub kind: String,
    /// Qualified name when available; anonymous members use their local name
    /// and physical location without inventing a runtime class name.
    pub name: String,
    pub location: Option<PhpLocation>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpVariable {
    pub name: String,
    pub ty: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpMember {
    pub kind: String,
    pub name: String,
    /// Runtime class FQN; empty for an anonymous physical receiver.
    pub class: String,
    pub ty: String,
    pub is_static: bool,
    pub visibility: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpReference {
    pub kind: String,
    pub range: PhpSpan,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PhpQueryValue {
    Syntax {
        items: Vec<PhpSyntaxElement>,
        truncated: bool,
    },
    Type {
        ty: Option<String>,
    },
    Symbol {
        symbol: Option<PhpSymbol>,
    },
    Variables {
        items: Vec<PhpVariable>,
        truncated: bool,
    },
    Members {
        items: Vec<PhpMember>,
        truncated: bool,
    },
    Declarations {
        items: Vec<super::PhpDeclaration>,
        truncated: bool,
    },
    References {
        items: Vec<PhpReference>,
        truncated: bool,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpQueryResult {
    pub id: u32,
    pub value: Option<PhpQueryValue>,
    pub error: Option<String>,
}

pub(super) fn validate_queries(queries: &[PhpQuery]) -> Result<(), String> {
    if queries.len() > MAX_PHP_QUERY_BATCH {
        return Err("PHP query batch exceeds eight queries".into());
    }
    let mut ids = BTreeSet::new();
    for query in queries {
        if !ids.insert(query.id) {
            return Err("PHP query ids must be unique in each batch".into());
        }
        let limit = match &query.query {
            PhpQueryKind::SyntaxNodes { start, end, limit } => {
                if start > end {
                    return Err("PHP syntax query range is reversed".into());
                }
                Some(*limit)
            }
            PhpQueryKind::VariablesAt { limit, .. }
            | PhpQueryKind::MembersAt { limit, .. }
            | PhpQueryKind::Declarations { limit }
            | PhpQueryKind::References { limit, .. } => Some(*limit),
            PhpQueryKind::Members { class, limit } => {
                if class.is_empty()
                    || class.len() > 1024
                    || !class
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
                {
                    return Err("PHP member query requires a bounded class name".into());
                }
                Some(*limit)
            }
            _ => None,
        };
        if limit.is_some_and(|limit| limit == 0 || limit > MAX_PHP_QUERY_ITEMS) {
            return Err("PHP query limit must be between 1 and 128".into());
        }
    }
    Ok(())
}

/// Run at most four read-only query continuations, then publish one final
/// response. Every turn is a fresh fuel-metered instance and rechecks the exact
/// manifest/module grant. Host callbacks must check cancellation and bound work.
/// Intermediate contributions are rejected; queries cannot perform edits.
pub fn invoke_with_php_queries(
    dir: &Path,
    manifest: &RuntimeManifest,
    granted_digest: &str,
    mut request: Request,
    policy: &rustphp_settings::plugins::Settings,
    mut query: impl FnMut(&[PhpQuery]) -> Result<Vec<PhpQueryResult>, String>,
    mut check: impl FnMut() -> Result<(), String>,
) -> Result<Response, String> {
    if let Some(context) = request.php.as_mut() {
        context.query_api_version = PHP_QUERY_API_VERSION;
        context.query_results.clear();
    }
    for round in 0..=MAX_PHP_QUERY_ROUNDS {
        check()?;
        let response = super::invoke(dir, manifest, granted_digest, request.clone(), policy)?;
        if response.php_queries.is_empty() {
            return Ok(response);
        }
        if round == MAX_PHP_QUERY_ROUNDS {
            return Err("PHP query continuation budget exhausted".into());
        }
        if !manifest.capabilities.contains(&Capability::PhpSemantic) {
            return Err("PHP queries require php_semantic".into());
        }
        let context = request
            .php
            .as_mut()
            .ok_or("PHP queries require a captured PHP document")?;
        check()?;
        let results = query(&response.php_queries)?;
        if results.len() != response.php_queries.len()
            || results
                .iter()
                .zip(&response.php_queries)
                .any(|(result, query)| {
                    result.id != query.id || (result.value.is_some() == result.error.is_some())
                })
        {
            return Err("Invalid PHP query host results".into());
        }
        if serde_json::to_vec(&results)
            .map_err(|error| error.to_string())?
            .len()
            > 256 * 1024
        {
            return Err("PHP query results exceed 256 KiB".into());
        }
        context.query_results = results;
    }
    unreachable!()
}

#[cfg(test)]
#[path = "../../tests/fixtures/php_query_guest.rs"]
mod query_guest;

#[cfg(test)]
mod tests {
    use super::super::{PhpContext, Response};
    use super::*;

    fn fixture(
        capabilities: BTreeSet<Capability>,
        batch: serde_json::Value,
        success: serde_json::Value,
    ) -> (tempfile::TempDir, RuntimeManifest, String) {
        let directory = tempfile::tempdir().unwrap();
        let manifest = RuntimeManifest {
            api_version: 1,
            module: "plugin.wasm".into(),
            capabilities,
        };
        std::fs::write(
            directory.path().join("plugin.json"),
            serde_json::json!({"runtime":manifest}).to_string(),
        )
        .unwrap();
        std::fs::write(
            directory.path().join("plugin.wasm"),
            query_guest::guest(
                &batch,
                &success,
                &serde_json::json!({"api_version":1,"status":"wrong type"}),
            ),
        )
        .unwrap();
        let grant = super::super::digest(directory.path(), &manifest).unwrap();
        (directory, manifest, grant)
    }
    fn request() -> Request {
        Request {
            api_version: 1,
            event: "document".into(),
            action: None,
            document: None,
            php: Some(PhpContext::default()),
        }
    }
    fn batch() -> serde_json::Value {
        serde_json::json!({"api_version":1,"php_queries":[{"id":7,"query":{"kind":"type_at","offset":23}}]})
    }
    fn results(queries: &[PhpQuery]) -> Vec<PhpQueryResult> {
        queries
            .iter()
            .map(|query| PhpQueryResult {
                id: query.id,
                value: Some(PhpQueryValue::Type {
                    ty: Some("int".into()),
                }),
                error: None,
            })
            .collect()
    }

    #[test]
    fn actual_guest_requests_non_caret_type_and_consumes_typed_host_reply() {
        let (directory, manifest, grant) = fixture(
            BTreeSet::from([Capability::PhpSemantic]),
            batch(),
            serde_json::json!({"api_version":1,"status":"typed int"}),
        );
        let mut called = false;
        let response = invoke_with_php_queries(
            directory.path(),
            &manifest,
            &grant,
            request(),
            &Default::default(),
            |queries| {
                assert_eq!(
                    queries,
                    &[PhpQuery {
                        id: 7,
                        query: PhpQueryKind::TypeAt { offset: 23 }
                    }]
                );
                called = true;
                Ok(results(queries))
            },
            || Ok(()),
        )
        .unwrap();
        assert!(called);
        assert_eq!(response.status, "typed int");
        assert!(response.php_queries.is_empty());
    }
    #[test]
    fn guest_cannot_query_without_capability_or_loop_beyond_round_budget() {
        let (directory, manifest, grant) = fixture(BTreeSet::new(), batch(), batch());
        assert!(invoke_with_php_queries(
            directory.path(),
            &manifest,
            &grant,
            request(),
            &Default::default(),
            |_| panic!("unauthorized host query"),
            || Ok(())
        )
        .is_err());
        let (directory, manifest, grant) =
            fixture(BTreeSet::from([Capability::PhpSemantic]), batch(), batch());
        let mut rounds = 0;
        let error = invoke_with_php_queries(
            directory.path(),
            &manifest,
            &grant,
            request(),
            &Default::default(),
            |queries| {
                rounds += 1;
                Ok(results(queries))
            },
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(rounds, MAX_PHP_QUERY_ROUNDS);
        assert!(error.contains("budget"));
        assert!(invoke_with_php_queries(
            directory.path(),
            &manifest,
            &grant,
            request(),
            &Default::default(),
            |_| panic!("query after cancellation"),
            || Err("cancelled".into())
        )
        .unwrap_err()
        .contains("cancelled"));
    }
    #[test]
    fn duplicate_ids_unbounded_queries_and_write_contributions_fail_admission() {
        let query = PhpQuery {
            id: 1,
            query: PhpQueryKind::References {
                offset: 0,
                limit: 4,
            },
        };
        assert!(validate_queries(&[query.clone(), query]).is_err());
        assert!(validate_queries(&[PhpQuery {
            id: 2,
            query: PhpQueryKind::Declarations { limit: 129 }
        }])
        .is_err());
        let manifest = RuntimeManifest {
            api_version: 1,
            module: "p.wasm".into(),
            capabilities: BTreeSet::from([Capability::PhpSemantic, Capability::DocumentWrite]),
        };
        let response = Response {
            api_version: 1,
            php_queries: vec![PhpQuery {
                id: 1,
                query: PhpQueryKind::TypeAt { offset: 0 },
            }],
            status: "query with contributions".into(),
            ..Default::default()
        };
        assert!(super::super::validate_response(&response, &manifest, &request()).is_err());
        assert!(serde_json::from_value::<PhpQuery>(
            serde_json::json!({"id":1,"query":{"kind":"type_at","offset":0,"path":"/etc/passwd"}})
        )
        .is_err());
    }
}
