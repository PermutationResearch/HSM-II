//! Persistent, advisory Review Maps and reviewer navigation progress.
//!
//! Maps are deterministic projections over immutable broker artifacts. Focus
//! progress records attention only; neither table has task or approval authority.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        http_api::{
            lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
        },
        review_artifacts::{get_review_artifact_tx, ReviewArtifact},
        review_intelligence::{
            authorize_artifact_read, load_projection_bound, ReviewIntelligenceProjection,
        },
        review_manifest::{DiffManifest, ValidatedReviewMap},
        work_package_governance::SCOPE_TASKS,
    },
    console::ConsoleState,
};

const AUTHORITY: &str = "intelligence_only";

#[derive(Clone, Debug, FromRow)]
struct ReviewMapRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    review_artifact_id: Uuid,
    projection_id: Uuid,
    patch_digest: String,
    manifest_digest: String,
    map_digest: String,
    recomputed_map_digest: String,
    manifest: SqlxJson<Value>,
    review_map: SqlxJson<Value>,
    created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, FromRow, Serialize)]
struct FocusProgress {
    focus_id: String,
    status: String,
    status_reason: Option<String>,
    reviewed_by: Option<String>,
    reviewed_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateFocusProgressRequest {
    status: String,
    status_reason: Option<String>,
}

fn review_map_error(status: StatusCode, error: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error":error.into(),"authority":AUTHORITY})),
    )
}

fn validate_storage_binding(
    artifact: &ReviewArtifact,
    projection: &ReviewIntelligenceProjection,
    manifest: &DiffManifest,
    review_map: &ValidatedReviewMap,
) -> Result<(), String> {
    if !projection.proof_fresh
        || projection.company_id != artifact.company_id
        || projection.task_id != artifact.task_id
        || projection.run_id != artifact.run_id
        || projection.review_artifact_id != artifact.id
        || projection.patch_digest != artifact.patch_digest
        || projection.root_content_digest != artifact.root_content_digest
        || projection.changed_file_proof_key != artifact.changed_file_proof_key
        || manifest.patch_digest != artifact.patch_digest
        || review_map.projection_id != projection.id
        || review_map.review_artifact_id != artifact.id
        || review_map.patch_digest != artifact.patch_digest
        || review_map.manifest_digest != manifest.manifest_digest
        || review_map.authority != AUTHORITY
        || review_map
            .focuses
            .iter()
            .any(|focus| !focus.evidence.is_empty())
    {
        return Err(
            "review map storage binding requires the exact fresh artifact and canonical evidence"
                .into(),
        );
    }
    Ok(())
}

/// Persist a validated map exactly once and settle its projection. An exact
/// replay is idempotent; a different map for the same projection is refused.
pub async fn persist_validated_review_map(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    projection: &ReviewIntelligenceProjection,
    manifest: &DiffManifest,
    review_map: &ValidatedReviewMap,
) -> Result<Uuid, String> {
    validate_storage_binding(artifact, projection, manifest, review_map)?;
    let manifest_json = serde_json::to_value(manifest).map_err(|error| error.to_string())?;
    let map_json = serde_json::to_value(review_map).map_err(|error| error.to_string())?;
    if serde_json::to_vec(&manifest_json)
        .map_err(|error| error.to_string())?
        .len()
        > 4_194_304
        || serde_json::to_vec(&map_json)
            .map_err(|error| error.to_string())?
            .len()
            > 2_097_152
    {
        return Err("review map persistence payload exceeds its storage bound".into());
    }

    sqlx::query_scalar(
        r#"SELECT company_review_persist_map(
             $1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(projection.id)
    .bind(&artifact.patch_digest)
    .bind(&manifest.manifest_digest)
    .bind(SqlxJson(manifest_json))
    .bind(SqlxJson(map_json))
    .fetch_one(pool)
    .await
    .map_err(|error| error.to_string())
}

const MAP_COLUMNS: &str = "id,company_id,task_id,run_id,review_artifact_id,projection_id,patch_digest,manifest_digest,map_digest,company_review_jsonb_digest(review_map) AS recomputed_map_digest,manifest,review_map,created_at";

async fn latest_map_pool(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Option<ReviewMapRow>, sqlx::Error> {
    let query = format!(
        "SELECT {MAP_COLUMNS} FROM company_review_maps WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 ORDER BY created_at DESC,id DESC LIMIT 1"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .fetch_optional(pool)
        .await
}

async fn latest_map_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Option<ReviewMapRow>, sqlx::Error> {
    let query = format!(
        "SELECT {MAP_COLUMNS} FROM company_review_maps WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 ORDER BY created_at DESC,id DESC LIMIT 1 FOR UPDATE"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .fetch_optional(&mut **tx)
        .await
}

async fn progress_pool(
    pool: &PgPool,
    company_id: Uuid,
    map_id: Uuid,
) -> Result<Vec<FocusProgress>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT focus_id,status,status_reason,reviewed_by,reviewed_at,updated_at
           FROM company_review_focus_progress
           WHERE company_id=$1 AND review_map_id=$2 ORDER BY focus_id"#,
    )
    .bind(company_id)
    .bind(map_id)
    .fetch_all(pool)
    .await
}

fn proof_matches(row: &ReviewMapRow, artifact: &ReviewArtifact) -> bool {
    row.company_id == artifact.company_id
        && row.task_id == artifact.task_id
        && row.run_id == artifact.run_id
        && row.review_artifact_id == artifact.id
        && row.patch_digest == artifact.patch_digest
        && row.map_digest == row.recomputed_map_digest
        && row
            .manifest
            .0
            .get("manifest_digest")
            .and_then(Value::as_str)
            == Some(row.manifest_digest.as_str())
        && row
            .review_map
            .0
            .get("projection_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            == Some(row.projection_id)
}

fn map_response(row: ReviewMapRow, progress: Vec<FocusProgress>, proof_fresh: bool) -> Value {
    json!({
        "review_map_id":row.id,
        "projection_id":row.projection_id,
        "patch_digest":row.patch_digest,
        "manifest_digest":row.manifest_digest,
        "map_digest":row.map_digest,
        "manifest":row.manifest.0,
        "review_map":row.review_map.0,
        "progress":progress,
        "created_at":row.created_at,
        "proof_fresh":proof_fresh,
        "usable_for_decision_support":proof_fresh,
        "authority":AUTHORITY,
        "full_diff_authoritative":true,
    })
}

pub fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/review-map";
    Router::new().route(base, get(get_latest_map_http)).route(
        &format!("{base}/focuses/:focus_id"),
        patch(update_focus_progress_http),
    )
}

async fn get_latest_map_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        review_map_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let artifact =
        authorize_artifact_read(pool, &headers, company_id, task_id, run_id, artifact_id).await?;
    let row = latest_map_pool(pool, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            review_map_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review map lookup failed: {error}"),
            )
        })?
        .ok_or_else(|| review_map_error(StatusCode::NOT_FOUND, "review map not generated"))?;
    let projection = load_projection_bound(pool, &artifact, row.projection_id)
        .await
        .map_err(|error| {
            review_map_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review map projection lookup failed: {error}"),
            )
        })?;
    let proof_fresh = proof_matches(&row, &artifact)
        && projection.is_some_and(|projection| projection.proof_fresh);
    let progress = progress_pool(pool, company_id, row.id)
        .await
        .map_err(|error| {
            review_map_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review progress lookup failed: {error}"),
            )
        })?;
    Ok(Json(map_response(row, progress, proof_fresh)))
}

fn normalized_progress(
    request: UpdateFocusProgressRequest,
) -> Result<(String, Option<String>), String> {
    if !["todo", "in_progress", "reviewed", "ignored"].contains(&request.status.as_str()) {
        return Err("focus status must be todo, in_progress, reviewed, or ignored".into());
    }
    let reason = request
        .status_reason
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty());
    if reason
        .as_ref()
        .is_some_and(|reason| reason.len() > 4096 || reason.chars().any(char::is_control))
    {
        return Err("focus status reason must be at most 4096 printable bytes".into());
    }
    if request.status == "ignored" && reason.is_none() {
        return Err("ignored focus progress requires an explicit reason".into());
    }
    Ok((request.status, reason))
}

async fn update_focus_progress_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id, focus_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        String,
    )>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(request): Json<UpdateFocusProgressRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        review_map_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(company_id)?;
    let (status, reason) = normalized_progress(request)
        .map_err(|error| review_map_error(StatusCode::BAD_REQUEST, error))?;
    let mut tx = pool.begin().await.map_err(|error| {
        review_map_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review progress transaction failed: {error}"),
        )
    })?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (principal, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let artifact = get_review_artifact_tx(&mut tx, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| review_map_error(StatusCode::CONFLICT, error))?
        .ok_or_else(|| review_map_error(StatusCode::NOT_FOUND, "review artifact not found"))?;
    let row = latest_map_tx(&mut tx, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            review_map_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review map lookup failed: {error}"),
            )
        })?
        .ok_or_else(|| review_map_error(StatusCode::NOT_FOUND, "review map not generated"))?;
    if !proof_matches(&row, &artifact) {
        return Err(review_map_error(
            StatusCode::CONFLICT,
            "review map proof is stale; Full Diff remains available",
        ));
    }
    let focus_exists = row
        .review_map
        .0
        .get("focuses")
        .and_then(Value::as_array)
        .is_some_and(|focuses| {
            focuses
                .iter()
                .any(|focus| focus.get("id").and_then(Value::as_str) == Some(focus_id.as_str()))
        });
    if !focus_exists {
        return Err(review_map_error(
            StatusCode::BAD_REQUEST,
            "focus id is not part of the exact persisted Review Map",
        ));
    }
    let progress = sqlx::query_as::<_, FocusProgress>(
        r#"INSERT INTO company_review_focus_progress
              (company_id,review_map_id,focus_id,status,status_reason,reviewed_by,reviewed_at)
           VALUES($1,$2,$3,$4,$5,$6,CASE WHEN $4='reviewed' THEN now() ELSE NULL END)
           ON CONFLICT (company_id,review_map_id,focus_id) DO UPDATE
           SET status=EXCLUDED.status,status_reason=EXCLUDED.status_reason,
               reviewed_by=EXCLUDED.reviewed_by,reviewed_at=EXCLUDED.reviewed_at,
               updated_at=now()
           RETURNING focus_id,status,status_reason,reviewed_by,reviewed_at,updated_at"#,
    )
    .bind(company_id)
    .bind(row.id)
    .bind(&focus_id)
    .bind(&status)
    .bind(&reason)
    .bind(&principal)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        review_map_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review progress update failed: {error}"),
        )
    })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &principal,
        "review_focus_progress_updated",
        "review_map_focus",
        &format!("{}:{focus_id}", row.id),
        json!({
            "review_map_id": row.id,
            "focus_id": &focus_id,
            "status": &status,
            "status_reason": &reason,
            "review_artifact_id": artifact.id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        review_map_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review progress commit was ambiguous: {error}"),
        )
    })?;
    Ok(Json(json!({
        "progress":progress,
        "authority":AUTHORITY,
        "approval_authority":false,
        "task_mutation_authority":false,
        "full_diff_authoritative":true,
    })))
}

#[cfg(test)]
#[path = "review_maps/tests.rs"]
mod tests;
