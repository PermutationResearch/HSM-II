//! Fil One blob index — Postgres pointers to S3-compatible cold storage.

use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/blob-store", post(post_blob_store))
        .route(
            "/api/company/companies/:company_id/blob-artifacts",
            get(list_blob_artifacts),
        )
}

#[derive(Debug, Deserialize)]
pub struct BlobStoreRequest {
    pub company_id: Uuid,
    #[serde(default)]
    pub task_id: Option<Uuid>,
    #[serde(default)]
    pub run_id: Option<Uuid>,
    #[serde(default)]
    pub trace_id: Option<Uuid>,
    #[serde(default)]
    pub label: Option<String>,
    pub body: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub artifact_type: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub run_label: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
}

pub async fn post_blob_store(
    State(st): State<ConsoleState>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BlobStoreRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(body.company_id)?;
    if !crate::object_storage::s3_enabled() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "object store disabled (set HSM_OBJECT_STORE=s3)" })),
        ));
    }
    let label = body
        .label
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("blob");
    let artifact_type = body
        .artifact_type
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(label);
    let bytes = body.body.as_bytes();
    let put = match body.task_id {
        Some(task_id) => {
            crate::object_storage::put_json_blob(body.company_id, task_id, label, bytes).await
        }
        None => {
            crate::object_storage::put_company_blob(
                body.company_id,
                artifact_type,
                body.host_id.as_deref(),
                body.run_label.as_deref(),
                bytes,
            )
            .await
        }
    };
    match put {
        Ok(res) => {
            let artifact_id = if let Some(ref pool) = st.company_db {
                record_blob_index(
                    pool,
                    body.company_id,
                    artifact_type,
                    &res.bucket,
                    &res.key,
                    res.bytes,
                    body.content_type.as_deref(),
                    body.task_id,
                    body.run_id,
                    body.trace_id,
                    body.host_id.as_deref(),
                    body.run_label.as_deref(),
                    body.metadata.as_ref(),
                )
                .await
                .ok()
            } else {
                None
            };
            Ok(Json(json!({
                "ok": true,
                "key": res.key,
                "bucket": res.bucket,
                "bytes": res.bytes,
                "content_type": body.content_type,
                "artifact_type": artifact_type,
                "artifact_id": artifact_id,
                "run_id": body.run_id,
                "trace_id": body.trace_id,
            })))
        }
        Err(e) => Err((StatusCode::BAD_GATEWAY, Json(json!({ "error": e })))),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn record_blob_index(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    artifact_type: &str,
    bucket: &str,
    key: &str,
    byte_size: usize,
    content_type: Option<&str>,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    trace_id: Option<Uuid>,
    host_id: Option<&str>,
    run_label: Option<&str>,
    metadata: Option<&Value>,
) -> Result<Uuid, sqlx::Error> {
    let meta = metadata.cloned().unwrap_or(json!({}));
    sqlx::query_scalar(
        r#"INSERT INTO company_blob_artifacts
           (company_id, artifact_type, fil_one_bucket, fil_one_key, byte_size, content_type,
            task_id, run_id, trace_id, host_id, run_label, metadata)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           ON CONFLICT (fil_one_bucket, fil_one_key) DO UPDATE SET
             byte_size = EXCLUDED.byte_size,
             metadata = company_blob_artifacts.metadata || EXCLUDED.metadata
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(artifact_type)
    .bind(bucket)
    .bind(key)
    .bind(byte_size as i32)
    .bind(content_type)
    .bind(task_id)
    .bind(run_id)
    .bind(trace_id)
    .bind(host_id)
    .bind(run_label)
    .bind(SqlxJson(&meta))
    .fetch_one(pool)
    .await
}

#[derive(Deserialize)]
struct ListBlobQuery {
    #[serde(default)]
    artifact_type: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_blob_artifacts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListBlobQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(b)::jsonb
           FROM company_blob_artifacts b
           WHERE b.company_id = $1
             AND ($2::text = '' OR b.artifact_type = $2)
           ORDER BY b.created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.artifact_type.as_deref().unwrap_or(""))
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let artifacts: Vec<Value> = rows.into_iter().map(|r| r.0).collect();
    Ok(Json(json!({
        "artifacts": artifacts,
        "count": artifacts.len(),
    })))
}
