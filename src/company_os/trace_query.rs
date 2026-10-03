//! Tenant-scoped, read-only OpenSearch PPL queries for projected agent traces.
//!
//! PostgreSQL remains authoritative. This route only reads the disposable
//! `otel-v1-apm-span-*` projection and always injects the authenticated company
//! boundary before any caller-supplied pipeline stages.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use reqwest::redirect::Policy as RedirectPolicy;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub const TRACE_QUERY_SCHEMA_V1: &str = "hsm.company_os.trace_query.v1";
pub const TRACE_INDEX_PATTERN: &str = "otel-v1-apm-span-*";
const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 200;
const MAX_STATEMENT_CHARS: usize = 4_000;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/traces/query",
        post(post_trace_query),
    )
}

#[derive(Debug, Deserialize)]
struct TraceQueryBody {
    statement: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledTraceQuery {
    pub statement: String,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpenSearchAuth {
    Bearer(String),
    Basic { username: String, password: String },
}

fn select_opensearch_auth(
    bearer_token: Option<String>,
    username: Option<String>,
    password: Option<String>,
) -> Option<OpenSearchAuth> {
    bearer_token
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(OpenSearchAuth::Bearer)
        .or_else(|| {
            username
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(|username| OpenSearchAuth::Basic {
                    username,
                    password: password.unwrap_or_default(),
                })
        })
}

fn bad_request(error: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": error.into(), "schema": TRACE_QUERY_SCHEMA_V1 })),
    )
}

fn service_unavailable(error: impl Into<String>, set: Option<&str>) -> ApiError {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": error.into(),
            "schema": TRACE_QUERY_SCHEMA_V1,
            "set": set,
        })),
    )
}

fn operator_name(segment: &str) -> &str {
    segment
        .trim_start()
        .split(|character: char| character.is_ascii_whitespace())
        .next()
        .unwrap_or("")
}

/// Compile a caller PPL statement into a tenant-scoped, bounded query.
///
/// The first stage must be the one trace index pattern. Later stages use a
/// strict read-only allowlist; cross-index joins, subsearches, commands, and
/// alternate `source` stages are rejected. A final `head` is appended even
/// when the caller supplied an earlier one so the response stays bounded.
pub fn compile_trace_query(
    company_id: Uuid,
    statement: &str,
    requested_limit: Option<usize>,
) -> Result<CompiledTraceQuery, String> {
    let statement = statement.trim();
    let char_count = statement.chars().count();
    if char_count == 0 {
        return Err("statement is required".to_string());
    }
    if char_count > MAX_STATEMENT_CHARS {
        return Err(format!(
            "statement exceeds the {MAX_STATEMENT_CHARS}-character limit"
        ));
    }
    if statement.contains(';') || statement.chars().any(char::is_control) {
        return Err("statement must be one single-line PPL pipeline".to_string());
    }

    let segments: Vec<&str> = statement.split('|').map(str::trim).collect();
    let source = segments.first().copied().unwrap_or_default();
    let normalized_source: String = source
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if normalized_source != format!("source={TRACE_INDEX_PATTERN}") {
        return Err(format!(
            "statement must start with source={TRACE_INDEX_PATTERN}"
        ));
    }

    const ALLOWED_OPERATORS: &[&str] = &[
        "where", "fields", "stats", "sort", "head", "eval", "rename", "dedup", "top", "rare",
        "parse", "patterns",
    ];
    for segment in segments.iter().skip(1) {
        if segment.is_empty() {
            return Err("statement contains an empty pipeline stage".to_string());
        }
        let operator = operator_name(segment).to_ascii_lowercase();
        if !ALLOWED_OPERATORS.contains(&operator.as_str()) {
            return Err(format!(
                "PPL operator '{operator}' is not available on the read-only trace surface"
            ));
        }
    }

    let limit = requested_limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let caller_pipeline = segments
        .iter()
        .skip(1)
        .map(|segment| format!(" | {segment}"))
        .collect::<String>();
    let tenant_stage = format!(" | where `attributes.hsm.company_id` = '{company_id}'");
    Ok(CompiledTraceQuery {
        statement: format!(
            "source={TRACE_INDEX_PATTERN}{tenant_stage}{caller_pipeline} | head {limit}"
        ),
        limit,
    })
}

fn opensearch_base_url() -> Result<reqwest::Url, ApiError> {
    let raw = std::env::var("HSM_OPENSEARCH_QUERY_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            service_unavailable(
                "OpenSearch trace query is not configured",
                Some("HSM_OPENSEARCH_QUERY_URL"),
            )
        })?;
    let mut url = reqwest::Url::parse(&raw).map_err(|_| {
        service_unavailable(
            "HSM_OPENSEARCH_QUERY_URL must be a valid http(s) origin",
            Some("HSM_OPENSEARCH_QUERY_URL"),
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(service_unavailable(
            "HSM_OPENSEARCH_QUERY_URL must be a valid http(s) origin",
            Some("HSM_OPENSEARCH_QUERY_URL"),
        ));
    }
    url.set_path("/_plugins/_ppl");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

async fn read_response_capped(mut response: reqwest::Response) -> Result<Vec<u8>, ApiError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "OpenSearch trace response could not be read",
                "schema": TRACE_QUERY_SCHEMA_V1,
            })),
        )
    })? {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err((
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": "OpenSearch trace response exceeded the bounded response limit",
                    "schema": TRACE_QUERY_SCHEMA_V1,
                    "max_response_bytes": MAX_RESPONSE_BYTES,
                })),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn normalized_rows(raw: &Value) -> (Vec<Value>, Vec<Value>) {
    let columns = raw
        .get("schema")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let names: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            column
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("column_{index}"))
        })
        .collect();
    let rows = raw
        .get("datarows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| match row {
                    Value::Array(values) => {
                        let object: Map<String, Value> = names
                            .iter()
                            .enumerate()
                            .map(|(index, name)| {
                                (
                                    name.clone(),
                                    values.get(index).cloned().unwrap_or(Value::Null),
                                )
                            })
                            .collect();
                        Value::Object(object)
                    }
                    Value::Object(_) => row.clone(),
                    _ => json!({ "value": row }),
                })
                .collect()
        })
        .unwrap_or_default();
    (columns, rows)
}

async fn post_trace_query(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TraceQueryBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = state
        .company_db_read_only
        .as_ref()
        .or(state.company_db.as_ref())
        .ok_or_else(no_db)?;
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    let compiled =
        compile_trace_query(company_id, &body.statement, body.limit).map_err(bad_request)?;
    let url = opensearch_base_url()?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(RedirectPolicy::none())
        .build()
        .map_err(|_| service_unavailable("OpenSearch trace client could not start", None))?;
    let mut request = client.post(url).json(&json!({
        "query": compiled.statement,
        "format": "jdbc",
    }));
    let auth = select_opensearch_auth(
        std::env::var("HSM_OPENSEARCH_QUERY_BEARER_TOKEN").ok(),
        std::env::var("HSM_OPENSEARCH_QUERY_USERNAME").ok(),
        std::env::var("HSM_OPENSEARCH_QUERY_PASSWORD").ok(),
    );
    match auth {
        Some(OpenSearchAuth::Bearer(token)) => request = request.bearer_auth(token),
        Some(OpenSearchAuth::Basic { username, password }) => {
            request = request.basic_auth(username, Some(password));
        }
        None => {}
    }
    let response = request.send().await.map_err(|_| {
        service_unavailable(
            "OpenSearch trace query is unavailable",
            Some("HSM_OPENSEARCH_QUERY_URL"),
        )
    })?;
    let upstream_status = response.status();
    let bytes = read_response_capped(response).await?;
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "OpenSearch trace query returned invalid JSON",
                "schema": TRACE_QUERY_SCHEMA_V1,
            })),
        )
    })?;
    if !upstream_status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "OpenSearch rejected the trace query",
                "schema": TRACE_QUERY_SCHEMA_V1,
                "upstream_status": upstream_status.as_u16(),
                "detail": raw.get("error").cloned().unwrap_or(Value::Null),
            })),
        ));
    }
    let (columns, rows) = normalized_rows(&raw);
    let total = raw.get("total").and_then(Value::as_u64);
    Ok(Json(json!({
        "schema": TRACE_QUERY_SCHEMA_V1,
        "company_id": company_id,
        "authenticated_principal": actor,
        "read_only": true,
        "source": TRACE_INDEX_PATTERN,
        "limit": compiled.limit,
        "row_count": rows.len(),
        "total": total,
        "truncated": total.is_some_and(|value| value > rows.len() as u64),
        "columns": columns,
        "rows": rows,
        "observed_at": chrono::Utc::now().to_rfc3339(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company_id() -> Uuid {
        Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap()
    }

    #[test]
    fn compiler_injects_tenant_before_caller_pipeline_and_bounds_rows() {
        let compiled = compile_trace_query(
            company_id(),
            "source=otel-v1-apm-span-* | where `attributes.gen_ai.operation.name` = 'chat' | stats count() as calls by traceId",
            Some(50),
        )
        .unwrap();
        assert_eq!(compiled.limit, 50);
        assert_eq!(
            compiled.statement,
            "source=otel-v1-apm-span-* | where `attributes.hsm.company_id` = '11111111-1111-4111-8111-111111111111' | where `attributes.gen_ai.operation.name` = 'chat' | stats count() as calls by traceId | head 50"
        );
    }

    #[test]
    fn compiler_refuses_other_indexes_and_cross_index_operators() {
        let other = compile_trace_query(company_id(), "source=secrets-* | head 1", None);
        assert!(other.unwrap_err().contains(TRACE_INDEX_PATTERN));
        let join = compile_trace_query(
            company_id(),
            "source=otel-v1-apm-span-* | join source=other-*",
            None,
        );
        assert!(join.unwrap_err().contains("join"));
    }

    #[test]
    fn compiler_refuses_multiple_or_multiline_statements() {
        assert!(
            compile_trace_query(
                company_id(),
                "source=otel-v1-apm-span-*; source=other-*",
                None
            )
            .is_err()
        );
        assert!(
            compile_trace_query(company_id(), "source=otel-v1-apm-span-*\n| head 1", None).is_err()
        );
    }

    #[test]
    fn compiler_clamps_requested_limit() {
        let compiled =
            compile_trace_query(company_id(), "source=otel-v1-apm-span-*", Some(50_000)).unwrap();
        assert_eq!(compiled.limit, MAX_LIMIT);
        assert!(compiled.statement.ends_with("| head 200"));
    }

    #[test]
    fn jdbc_rows_are_named_from_the_schema() {
        let raw = json!({
            "schema": [{"name":"traceId","type":"string"},{"name":"calls","type":"long"}],
            "datarows": [["abc", 3]],
        });
        let (_, rows) = normalized_rows(&raw);
        assert_eq!(rows, vec![json!({"traceId":"abc","calls":3})]);
    }

    #[test]
    fn empty_bearer_token_falls_back_to_basic_auth() {
        assert_eq!(
            select_opensearch_auth(
                Some("  ".to_string()),
                Some(" operator ".to_string()),
                Some("secret".to_string()),
            ),
            Some(OpenSearchAuth::Basic {
                username: "operator".to_string(),
                password: "secret".to_string(),
            })
        );
        assert_eq!(
            select_opensearch_auth(
                Some(" bearer-secret ".to_string()),
                Some("operator".to_string()),
                Some("basic-secret".to_string()),
            ),
            Some(OpenSearchAuth::Bearer("bearer-secret".to_string()))
        );
    }
}
