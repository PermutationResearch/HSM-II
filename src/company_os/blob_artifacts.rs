//! Fil One blob index — Postgres pointers to S3-compatible cold storage.

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/blob-store",
            post(post_blob_store).layer(DefaultBodyLimit::max(24 * 1024 * 1024)),
        )
        .route(
            "/api/company/companies/:company_id/blob-artifacts",
            get(list_blob_artifacts),
        )
        .route(
            "/api/company/companies/:company_id/blob-artifacts/:artifact_id/content",
            get(read_blob_artifact),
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
    /// Binary payloads are sent as base64 so browser screenshots and other
    /// non-UTF8 artifacts retain their exact bytes at the object-store edge.
    #[serde(default)]
    pub body_base64: Option<String>,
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
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BlobStoreRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(body.company_id)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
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
    let decoded_body = match body.body_base64.as_deref() {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("body_base64 is invalid: {error}") })),
                )
            })?,
        None => body.body.as_bytes().to_vec(),
    };
    const MAX_BLOB_BYTES: usize = 16 * 1024 * 1024;
    if decoded_body.len() > MAX_BLOB_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": format!("blob exceeds {MAX_BLOB_BYTES} bytes") })),
        ));
    }
    // The digest is server-owned integrity evidence. Caller metadata may be
    // retained for provenance, but it can never choose the digest used by the
    // authenticated readback path.
    let content_digest = format!("sha256:{:x}", Sha256::digest(&decoded_body));
    let mut indexed_metadata = body.metadata.clone().unwrap_or_else(|| json!({}));
    if let Value::Object(metadata) = &mut indexed_metadata {
        metadata.insert(
            "content_digest".into(),
            Value::String(content_digest.clone()),
        );
    } else {
        indexed_metadata = json!({ "content_digest": content_digest });
    }
    // Do not write a tenant object before the mutation authority has been
    // locked and revalidated. Commit this short preflight before the remote
    // upload; the write transaction below revalidates again and cleans up the
    // uploaded object if authority or indexing fails in the meantime.
    let mut admission_tx =
        company_os_core::database::begin_tenant_transaction(pool, body.company_id)
            .await
            .map_err(|error| db_err("blob artifact admission", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut admission_tx,
        body.company_id,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut admission_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    admission_tx
        .commit()
        .await
        .map_err(|error| db_err("commit blob artifact admission", error))?;

    let put = match body.task_id {
        Some(task_id) => {
            crate::object_storage::put_json_blob(body.company_id, task_id, label, &decoded_body)
                .await
        }
        None => {
            crate::object_storage::put_company_blob(
                body.company_id,
                artifact_type,
                body.host_id.as_deref(),
                body.run_label.as_deref(),
                &decoded_body,
            )
            .await
        }
    };
    match put {
        Ok(res) => {
            let mut commit_started = false;
            let indexed = async {
                let mut tx =
                    company_os_core::database::begin_tenant_transaction(pool, body.company_id)
                        .await
                        .map_err(|error| db_err("blob artifact admission", error))?;
                super::http_api::lock_mutation_authority_tx(
                    &mut tx,
                    body.company_id,
                    super::work_package_governance::SCOPE_MEMORY,
                )
                .await?;
                let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
                    &mut tx,
                    &headers,
                    &admission,
                    super::work_package_governance::SCOPE_MEMORY,
                )
                .await?;
                let artifact_id = record_blob_index_tx(
                    &mut tx,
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
                    Some(&indexed_metadata),
                )
                .await
                .map_err(|error| db_err("record blob artifact", error))?;
                super::tool_catalog::record_governed_receipt_tx(
                    &mut tx,
                    body.company_id,
                    &actor,
                    "blob_artifact_indexed",
                    "blob_artifact",
                    &artifact_id.to_string(),
                    json!({
                        "artifact_type": artifact_type,
                        "bucket": &res.bucket,
                        "key": &res.key,
                        "bytes": res.bytes,
                        "content_digest": &content_digest,
                        "task_id": body.task_id,
                        "run_id": body.run_id,
                        "trace_id": body.trace_id,
                    }),
                    &governance,
                )
                .await?;
                commit_started = true;
                tx.commit().await.map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({
                            "error": format!("commit blob artifact is ambiguous; uploaded object retained for reconciliation: {error}")
                        })),
                    )
                })?;
                Ok::<Uuid, (StatusCode, Json<Value>)>(artifact_id)
            }
            .await;
            let artifact_id = match indexed {
                Ok(artifact_id) => artifact_id,
                Err(error) => {
                    if !commit_started {
                        if let Err(cleanup_error) =
                            crate::object_storage::delete_object(&res.bucket, &res.key).await
                        {
                            tracing::warn!(
                                company_id = %body.company_id,
                                artifact_key = %res.key,
                                error = %cleanup_error,
                                "failed to remove unindexed blob after admission failure"
                            );
                        }
                    }
                    return Err(error);
                }
            };
            Ok(Json(json!({
                "ok": true,
                "key": res.key,
                "bucket": res.bucket,
                "bytes": res.bytes,
                "content_digest": content_digest,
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
pub(crate) async fn record_blob_index_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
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
    .fetch_one(&mut **tx)
    .await
}

#[derive(Deserialize)]
struct ListBlobQuery {
    #[serde(default)]
    artifact_type: Option<String>,
    #[serde(default)]
    artifact_id: Option<Uuid>,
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
             AND ($3::uuid IS NULL OR b.id = $3)
             AND COALESCE(
                   b.created_at > company_retention_cutoff($1, 'artifacts'),
                   TRUE)
           ORDER BY b.created_at DESC
           LIMIT $4"#;

async fn list_blob_artifacts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListBlobQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db_read_only else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("list blob artifacts transaction", error))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(LIST_BLOB_ARTIFACTS_SQL)
        .bind(company_id)
        .bind(q.artifact_type.as_deref().unwrap_or(""))
        .bind(q.artifact_id)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit list blob artifacts transaction", error))?;
    let artifacts: Vec<Value> = rows.into_iter().map(|r| r.0).collect();
    Ok(Json(json!({
        "artifacts": artifacts,
        "count": artifacts.len(),
    })))
}

const MAX_ARTIFACT_READ_BYTES: usize = 16 * 1024 * 1024;

/// Read one indexed artifact through the tenant-authorized, read-only lane.
///
/// The object key is never accepted from the request. PostgreSQL resolves the
/// `(company_id, artifact_id)` pointer with an explicit tenant predicate and
/// retention policy; the table itself has RLS disabled. Only then is the
/// object fetched. The indexed byte size and server-owned digest are checked
/// before any bytes leave the endpoint.
async fn read_blob_artifact(
    State(st): State<ConsoleState>,
    Path((company_id, artifact_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db_read_only else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("artifact read transaction", error))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let row: Option<(String, String, i32, Option<String>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT fil_one_bucket, fil_one_key, byte_size, content_type, metadata
             FROM company_blob_artifacts
            WHERE id=$1
              AND company_id=$2
              AND COALESCE(
                    created_at > company_retention_cutoff($2, 'artifacts'),
                    TRUE)"#,
    )
    .bind(artifact_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("read blob artifact index", error))?;
    let Some((bucket, key, indexed_size, content_type, metadata)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "artifact not found for this company or retention policy" })),
        ));
    };
    if indexed_size < 0 || indexed_size as usize > MAX_ARTIFACT_READ_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "indexed artifact exceeds the read limit" })),
        ));
    }
    let expected_digest = metadata
        .0
        .get("content_digest")
        .and_then(Value::as_str)
        .filter(|digest| digest.starts_with("sha256:") && digest.len() == 71)
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "artifact is missing server-owned content integrity metadata"
                })),
            )
        })?;
    // The tenant-authorized index lookup is complete. Release the read-only
    // connection before the potentially slow 16 MiB object-store fetch.
    tx.commit()
        .await
        .map_err(|error| db_err("commit artifact read transaction", error))?;
    let bytes = crate::object_storage::get_object(&bucket, &key, indexed_size as usize)
        .await
        .map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("artifact object read failed: {error}") })),
            )
        })?;
    let actual_digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    if bytes.len() != indexed_size as usize || actual_digest != expected_digest {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "artifact failed indexed size or digest verification",
                "indexed_bytes": indexed_size,
                "actual_bytes": bytes.len(),
            })),
        ));
    }
    let content_type = content_type
        .as_deref()
        .and_then(|value| axum::http::HeaderValue::from_str(value).ok())
        .unwrap_or_else(|| axum::http::HeaderValue::from_static("application/octet-stream"));
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .header("x-hsm-artifact-id", artifact_id.to_string())
        .header("x-hsm-artifact-bytes", indexed_size.to_string())
        .header("x-hsm-artifact-digest", actual_digest)
        .body(Body::from(bytes))
        .map_err(|error| db_err("build artifact response", error))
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
            .bind(None::<Uuid>)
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
