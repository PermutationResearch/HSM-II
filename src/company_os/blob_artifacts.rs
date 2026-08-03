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

/// Artifacts older than the company's retention boundary are not eligible for
/// active reads.
///
/// `company_retention_cutoff` (migration 20260801060000) returns NULL to mean
/// "retain everything" — both when no enabled policy exists and when a legal
/// hold is in force. `created_at > NULL` is NULL, so the COALESCE is what turns
/// "no boundary" into "keep the row". Written this way the filter fails toward
/// showing data rather than hiding it, and the STABLE function is referenced
/// once so it is evaluated once per query rather than per row.
pub(crate) const LIST_BLOB_ARTIFACTS_SQL: &str = r#"SELECT row_to_json(b)::jsonb
           FROM company_blob_artifacts b
           WHERE b.company_id = $1
             AND ($2::text = '' OR b.artifact_type = $2)
             AND COALESCE(
                   b.created_at > company_retention_cutoff($1, 'artifacts'),
                   TRUE)
           ORDER BY b.created_at DESC
           LIMIT $3"#;

async fn list_blob_artifacts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListBlobQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(LIST_BLOB_ARTIFACTS_SQL)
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

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    async fn seed_artifact(pool: &PgPool, company_id: Uuid, key: &str, age_days: i32) {
        // (fil_one_bucket, fil_one_key) is UNIQUE globally, not per company, so
        // the bucket is scoped by company here to let two companies hold the
        // same logical key in the cross-tenant test.
        sqlx::query(
            r#"INSERT INTO company_blob_artifacts
                 (company_id, artifact_type, fil_one_bucket, fil_one_key, created_at)
               VALUES ($1,'report',$1::text,$2, now() - make_interval(days => $3))"#,
        )
        .bind(company_id)
        .bind(key)
        .bind(age_days)
        .execute(pool)
        .await
        .expect("seed artifact");
    }

    async fn visible_keys(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(LIST_BLOB_ARTIFACTS_SQL)
            .bind(company_id)
            .bind("")
            .bind(500_i64)
            .fetch_all(pool)
            .await
            .expect("list artifacts");
        let mut keys: Vec<String> = rows
            .into_iter()
            .filter_map(|r| {
                r.0.get("fil_one_key")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        keys.sort();
        keys
    }

    async fn set_policy(pool: &PgPool, company_id: Uuid, days: i32, legal_hold: bool) {
        sqlx::query(
            r#"INSERT INTO company_retention_policies
                 (company_id, policy_key, subject_type, retention_days, legal_hold)
               VALUES ($1,'artifacts-default','artifacts',$2,$3)
               ON CONFLICT (company_id, policy_key)
               DO UPDATE SET retention_days=EXCLUDED.retention_days,
                             legal_hold=EXCLUDED.legal_hold"#,
        )
        .bind(company_id)
        .bind(days)
        .bind(legal_hold)
        .execute(pool)
        .await
        .expect("set retention policy");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn artifact_reads_respect_the_company_retention_boundary(pool: PgPool) {
        let company_id = seed_company(&pool, "artifact-retention").await;
        seed_artifact(&pool, company_id, "fresh", 5).await;
        seed_artifact(&pool, company_id, "stale", 60).await;

        // No policy must retain everything, not expire everything.
        assert_eq!(
            visible_keys(&pool, company_id).await,
            vec!["fresh".to_string(), "stale".to_string()],
            "absent policy must fall open to full retention"
        );

        // A 30-day boundary hides only what is older than it.
        set_policy(&pool, company_id, 30, false).await;
        assert_eq!(
            visible_keys(&pool, company_id).await,
            vec!["fresh".to_string()],
            "artifacts past the retention boundary must not be eligible for active reads"
        );

        // A legal hold suppresses expiry entirely.
        set_policy(&pool, company_id, 30, true).await;
        assert_eq!(
            visible_keys(&pool, company_id).await,
            vec!["fresh".to_string(), "stale".to_string()],
            "a legal hold must suppress read expiry"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn retention_boundary_is_scoped_to_its_own_company_and_subject(pool: PgPool) {
        let held = seed_company(&pool, "retention-held").await;
        let other = seed_company(&pool, "retention-other").await;
        seed_artifact(&pool, held, "stale", 60).await;
        seed_artifact(&pool, other, "stale", 60).await;

        set_policy(&pool, held, 30, false).await;
        assert!(
            visible_keys(&pool, held).await.is_empty(),
            "the policy company's stale artifact must expire"
        );
        assert_eq!(
            visible_keys(&pool, other).await,
            vec!["stale".to_string()],
            "one company's retention policy must not expire another company's artifacts"
        );

        // A policy on a different subject must not reach artifacts.
        sqlx::query(
            r#"INSERT INTO company_retention_policies
                 (company_id, policy_key, subject_type, retention_days)
               VALUES ($1,'memory-only','memory',1)"#,
        )
        .bind(other)
        .execute(&pool)
        .await
        .expect("seed memory policy");
        assert_eq!(
            visible_keys(&pool, other).await,
            vec!["stale".to_string()],
            "a memory retention policy must not expire artifacts"
        );
    }
}
