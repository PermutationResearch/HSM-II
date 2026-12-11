//! Immutable cache and read API for canonical Reading Diff outcomes.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool};
use uuid::Uuid;

use crate::{
    company_os::{
        reading_diff::ReadingDiffOutcome,
        reading_generation::{ReadingGenerationReceipt, ReadingGenerationResult},
        review_artifacts::ReviewArtifact,
        review_intelligence::{
            authorize_artifact_read, load_projection_bound, ReviewIntelligenceProjection,
        },
        review_manifest::DiffManifest,
    },
    console::ConsoleState,
};

const AUTHORITY: &str = "intelligence_only";

#[derive(FromRow)]
struct ReadingRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    review_artifact_id: Uuid,
    projection_id: Uuid,
    patch_digest: String,
    manifest_digest: String,
    policy_digest: String,
    compiler_protocol_version: String,
    plan_digest: String,
    outcome_digest: String,
    status: String,
    plan: Option<SqlxJson<Value>>,
    outcome: SqlxJson<Value>,
    refusal: Option<String>,
    latency_ms: i64,
    output_tokens: i64,
    gateway_receipt: SqlxJson<Value>,
    created_at: DateTime<Utc>,
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error":message.into(),"authority":AUTHORITY,"full_diff_authoritative":true})),
    )
}

fn digest(value: &Value) -> Result<String, String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|error| error.to_string())?)
    ))
}

fn outcome_status(outcome: &ReadingDiffOutcome) -> (&'static str, Option<String>) {
    match outcome {
        ReadingDiffOutcome::Reading { .. } => ("compiled", None),
        ReadingDiffOutcome::FullDiffFallback { refusal, .. } => ("refused", Some(refusal.clone())),
    }
}

fn validate_binding(
    artifact: &ReviewArtifact,
    projection: &ReviewIntelligenceProjection,
    manifest: &DiffManifest,
    generated: &ReadingGenerationResult,
    receipt: &ReadingGenerationReceipt,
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
        || projection.provider_route != "canonical/model-gateway"
        || !projection
            .compiler_protocol_version
            .starts_with("reading-diff/")
    {
        return Err(
            "Reading Diff storage binding is not the exact canonical artifact projection".into(),
        );
    }
    let outcome_patch = match &generated.outcome {
        ReadingDiffOutcome::Reading { projection } => &projection.patch_digest,
        ReadingDiffOutcome::FullDiffFallback { patch_digest, .. } => patch_digest,
    };
    if outcome_patch != &artifact.patch_digest || !receipt.provider_finished {
        return Err("Reading Diff outcome lacks exact patch or terminal gateway evidence".into());
    }
    Ok(())
}

pub async fn persist_reading_generation(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    projection: &ReviewIntelligenceProjection,
    manifest: &DiffManifest,
    generated: &ReadingGenerationResult,
    receipt: &ReadingGenerationReceipt,
) -> Result<Uuid, String> {
    validate_binding(artifact, projection, manifest, generated, receipt)?;
    let plan = serde_json::to_value(&generated.proposal).map_err(|error| error.to_string())?;
    let outcome = serde_json::to_value(&generated.outcome).map_err(|error| error.to_string())?;
    let plan_digest = digest(&plan)?;
    let outcome_digest = digest(&outcome)?;
    let (status, refusal) = outcome_status(&generated.outcome);
    let gateway_receipt = json!({
        "ledger":"llm_gateway_events",
        "provider_finished":receipt.provider_finished,
        "provider_cached":receipt.provider_cached,
        "latency_ms":receipt.latency_ms,
        "output_tokens":receipt.output_tokens,
    });
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let stored_status:Option<String>=sqlx::query_scalar(
        "SELECT generation_status FROM company_review_intelligence_projections WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 AND id=$5 FOR UPDATE"
    ).bind(artifact.company_id).bind(artifact.task_id).bind(artifact.run_id).bind(artifact.id).bind(projection.id)
      .fetch_optional(&mut *tx).await.map_err(|error|error.to_string())?;
    let stored_status = stored_status
        .ok_or_else(|| "Reading Diff projection was not found in exact scope".to_string())?;
    if let Some((id,old_plan,old_outcome))=sqlx::query_as::<_,(Uuid,String,String)>(
        "SELECT id,plan_digest,outcome_digest FROM company_review_reading_diffs WHERE company_id=$1 AND projection_id=$2"
    ).bind(artifact.company_id).bind(projection.id).fetch_optional(&mut *tx).await.map_err(|error|error.to_string())?{
        if old_plan!=plan_digest || old_outcome!=outcome_digest { return Err("projection already owns a different immutable Reading Diff outcome".into()); }
        tx.commit().await.map_err(|error|error.to_string())?; return Ok(id);
    }
    if matches!(stored_status.as_str(), "completed" | "failed") {
        return Err("terminal projection has no matching Reading Diff cache row".into());
    }
    if stored_status == "queued" {
        sqlx::query("UPDATE company_review_intelligence_projections SET generation_status='running' WHERE company_id=$1 AND id=$2")
            .bind(artifact.company_id).bind(projection.id).execute(&mut *tx).await.map_err(|error|error.to_string())?;
    }
    let id:Uuid=sqlx::query_scalar(
        r#"INSERT INTO company_review_reading_diffs
           (company_id,task_id,run_id,review_artifact_id,projection_id,patch_digest,manifest_digest,
            policy_digest,compiler_protocol_version,plan_digest,outcome_digest,status,plan,outcome,refusal,
            latency_ms,output_tokens,gateway_receipt)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18) RETURNING id"#
    ).bind(artifact.company_id).bind(artifact.task_id).bind(artifact.run_id).bind(artifact.id).bind(projection.id)
      .bind(&artifact.patch_digest).bind(&manifest.manifest_digest).bind(&projection.prompt_policy_digest)
      .bind(&projection.compiler_protocol_version).bind(&plan_digest).bind(&outcome_digest).bind(status)
      .bind(if generated.proposal.is_some(){Some(SqlxJson(plan))}else{None::<SqlxJson<Value>>})
      .bind(SqlxJson(outcome)).bind(refusal.as_deref()).bind(receipt.latency_ms as i64)
      .bind(receipt.output_tokens as i64).bind(SqlxJson(gateway_receipt))
      .fetch_one(&mut *tx).await.map_err(|error|error.to_string())?;
    let terminal = if status == "compiled" {
        "completed"
    } else {
        "failed"
    };
    let updated=sqlx::query(
        r#"UPDATE company_review_intelligence_projections
           SET generation_status=$3,change_summary=$4,output_tokens=$5,latency_ms=$6,cost_evidence=$7,
               completed_at=CASE WHEN $3='completed' THEN now() ELSE NULL END
           WHERE company_id=$1 AND id=$2 AND generation_status='running'"#
    ).bind(artifact.company_id).bind(projection.id).bind(terminal)
      .bind(generated.proposal.as_ref().map(|proposal|proposal.summary.as_str()))
      .bind(receipt.output_tokens as i64).bind(receipt.latency_ms as i64)
      .bind(SqlxJson(json!({"gateway_ledger":"llm_gateway_events","provider_finished":true})))
      .execute(&mut *tx).await.map_err(|error|error.to_string())?;
    if updated.rows_affected() != 1 {
        return Err("Reading Diff could not settle its exact running projection".into());
    }
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(id)
}

const COLUMNS: &str = "id,company_id,task_id,run_id,review_artifact_id,projection_id,patch_digest,manifest_digest,policy_digest,compiler_protocol_version,plan_digest,outcome_digest,status,plan,outcome,refusal,latency_ms,output_tokens,gateway_receipt,created_at";

async fn latest(
    pool: &PgPool,
    company: Uuid,
    task: Uuid,
    run: Uuid,
    artifact: Uuid,
) -> Result<Option<ReadingRow>, sqlx::Error> {
    let query = format!(
        "SELECT {COLUMNS} FROM company_review_reading_diffs WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 ORDER BY created_at DESC,id DESC LIMIT 1"
    );
    sqlx::query_as(&query)
        .bind(company)
        .bind(task)
        .bind(run)
        .bind(artifact)
        .fetch_optional(pool)
        .await
}

fn response(row: ReadingRow, proof_fresh: bool) -> Value {
    json!({"reading_diff_id":row.id,"projection_id":row.projection_id,"patch_digest":row.patch_digest,
        "manifest_digest":row.manifest_digest,"policy_digest":row.policy_digest,
        "compiler_protocol_version":row.compiler_protocol_version,"plan_digest":row.plan_digest,
        "outcome_digest":row.outcome_digest,"status":row.status,"plan":row.plan.map(|value|value.0),
        "outcome":row.outcome.0,"refusal":row.refusal,"latency_ms":row.latency_ms,
        "output_tokens":row.output_tokens,"gateway_receipt":row.gateway_receipt.0,"created_at":row.created_at,
        "proof_fresh":proof_fresh,"authority":AUTHORITY,"full_diff_authoritative":true,
        "approval_authority":false,"task_mutation_authority":false})
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
    "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/reading-diff",get(get_reading_http))
}

async fn get_reading_http(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let artifact = authorize_artifact_read(pool, &headers, company, task, run, artifact_id).await?;
    let row = latest(pool, company, task, run, artifact_id)
        .await
        .map_err(|err| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Reading Diff lookup failed: {err}"),
            )
        })?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                "Reading Diff not generated; Full Diff remains available",
            )
        })?;
    let projection = load_projection_bound(pool, &artifact, row.projection_id)
        .await
        .map_err(|err| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Reading projection lookup failed: {err}"),
            )
        })?;
    let proof_fresh = row.company_id == artifact.company_id
        && row.task_id == artifact.task_id
        && row.run_id == artifact.run_id
        && row.review_artifact_id == artifact.id
        && row.patch_digest == artifact.patch_digest
        && projection.is_some_and(|projection| projection.proof_fresh);
    Ok(Json(response(row, proof_fresh)))
}

#[cfg(test)]
#[path = "reading_store/tests.rs"]
mod tests;
