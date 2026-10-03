//! Append-only persistence and read API for typed review-readiness snapshots.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool, types::Json as SqlxJson};
use uuid::Uuid;

use crate::{
    company_os::{
        review_intelligence::{authorize_artifact_read, load_projection_bound},
        review_readiness::{
            DecisionReadinessVector, ReviewRuleRequirement, ReviewRuleResult, TypedReviewEvidence,
        },
    },
    console::ConsoleState,
};

const AUTHORITY: &str = "intelligence_only";

#[derive(Debug, FromRow)]
struct ReadinessRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    review_artifact_id: Uuid,
    projection_id: Uuid,
    review_map_id: Uuid,
    patch_digest: String,
    manifest_digest: String,
    evidence_digest: String,
    rules_digest: String,
    evidence: SqlxJson<Value>,
    rule_requirements: SqlxJson<Value>,
    rule_results: SqlxJson<Value>,
    readiness: SqlxJson<Value>,
    created_at: DateTime<Utc>,
}

fn store_error(status: StatusCode, error: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error":error.into(),"authority":AUTHORITY})),
    )
}

fn digest_value(value: &Value) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn canonical_payloads(
    evidence: &[TypedReviewEvidence],
    requirements: &[ReviewRuleRequirement],
    results: &[ReviewRuleResult],
) -> Result<(Value, Value, Value, String, String), String> {
    let mut evidence = evidence.to_vec();
    evidence.sort_by(|left, right| left.id.cmp(&right.id));
    let mut requirements = requirements.to_vec();
    requirements.sort_by(|left, right| {
        (&left.rule_id, &left.rule_version).cmp(&(&right.rule_id, &right.rule_version))
    });
    let mut results = results.to_vec();
    results.sort_by(|left, right| {
        (&left.rule_id, &left.rule_version).cmp(&(&right.rule_id, &right.rule_version))
    });
    let evidence = serde_json::to_value(evidence).map_err(|error| error.to_string())?;
    let requirements = serde_json::to_value(requirements).map_err(|error| error.to_string())?;
    let results = serde_json::to_value(results).map_err(|error| error.to_string())?;
    let evidence_digest = digest_value(&evidence)?;
    let rules_digest = digest_value(&json!({"requirements":requirements,"results":results}))?;
    Ok((
        evidence,
        requirements,
        results,
        evidence_digest,
        rules_digest,
    ))
}

/// Append one exact readiness snapshot. Evidence order does not affect retry
/// identity; changed evidence creates a new immutable snapshot.
pub async fn persist_decision_readiness(
    pool: &PgPool,
    evidence: &[TypedReviewEvidence],
    requirements: &[ReviewRuleRequirement],
    results: &[ReviewRuleResult],
    readiness: &DecisionReadinessVector,
) -> Result<Uuid, String> {
    if readiness.authority != AUTHORITY
        || readiness.approval_authority
        || readiness.task_mutation_authority
        || !readiness.full_diff_authoritative
        || readiness.scalar_confidence.is_some()
    {
        return Err("readiness snapshot attempted to gain authority or scalar confidence".into());
    }
    let scope = &readiness.scope;
    if evidence.iter().any(|item| &item.scope != scope)
        || results.iter().any(|item| &item.scope != scope)
    {
        return Err("readiness snapshot contains foreign-scope evidence or rule results".into());
    }
    let (evidence_json, requirements_json, results_json, evidence_digest, rules_digest) =
        canonical_payloads(evidence, requirements, results)?;
    let readiness_json = serde_json::to_value(readiness).map_err(|error| error.to_string())?;
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let binding_exists: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_review_maps
              WHERE company_id=$1 AND task_id=$2 AND run_id=$3
                AND review_artifact_id=$4 AND projection_id=$5 AND id=$6
                AND patch_digest=$7 AND manifest_digest=$8
           )"#,
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(scope.review_artifact_id)
    .bind(scope.projection_id)
    .bind(scope.review_map_id)
    .bind(&scope.patch_digest)
    .bind(&scope.manifest_digest)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    if !binding_exists {
        return Err("readiness snapshot does not match an exact persisted Review Map".into());
    }
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_review_readiness_snapshots
              (company_id,task_id,run_id,review_artifact_id,projection_id,review_map_id,
               patch_digest,manifest_digest,evidence_digest,rules_digest,evidence,
               rule_requirements,rule_results,readiness)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
           ON CONFLICT (company_id,review_map_id,evidence_digest,rules_digest) DO NOTHING
           RETURNING id"#,
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(scope.review_artifact_id)
    .bind(scope.projection_id)
    .bind(scope.review_map_id)
    .bind(&scope.patch_digest)
    .bind(&scope.manifest_digest)
    .bind(&evidence_digest)
    .bind(&rules_digest)
    .bind(SqlxJson(evidence_json))
    .bind(SqlxJson(requirements_json))
    .bind(SqlxJson(results_json))
    .bind(SqlxJson(readiness_json))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    let id = if let Some(id) = inserted {
        id
    } else {
        sqlx::query_scalar(
            r#"SELECT id FROM company_review_readiness_snapshots
               WHERE company_id=$1 AND review_map_id=$2
                 AND evidence_digest=$3 AND rules_digest=$4"#,
        )
        .bind(scope.company_id)
        .bind(scope.review_map_id)
        .bind(&evidence_digest)
        .bind(&rules_digest)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| error.to_string())?
    };
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(id)
}

const READINESS_COLUMNS: &str = "id,company_id,task_id,run_id,review_artifact_id,projection_id,review_map_id,patch_digest,manifest_digest,evidence_digest,rules_digest,evidence,rule_requirements,rule_results,readiness,created_at";

async fn latest_row(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Option<ReadinessRow>, sqlx::Error> {
    let query = format!(
        "SELECT {READINESS_COLUMNS} FROM company_review_readiness_snapshots WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 ORDER BY created_at DESC,id DESC LIMIT 1"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .fetch_optional(pool)
        .await
}

fn response(row: ReadinessRow, proof_fresh: bool) -> Value {
    json!({
        "readiness_snapshot_id":row.id,
        "review_map_id":row.review_map_id,
        "projection_id":row.projection_id,
        "patch_digest":row.patch_digest,
        "manifest_digest":row.manifest_digest,
        "evidence_digest":row.evidence_digest,
        "rules_digest":row.rules_digest,
        "evidence":row.evidence.0,
        "rule_requirements":row.rule_requirements.0,
        "rule_results":row.rule_results.0,
        "readiness":row.readiness.0,
        "created_at":row.created_at,
        "proof_fresh":proof_fresh,
        "authority":AUTHORITY,
        "approval_authority":false,
        "task_mutation_authority":false,
        "full_diff_authoritative":true,
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/readiness",
        get(get_readiness_http),
    )
}

async fn get_readiness_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        store_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let artifact =
        authorize_artifact_read(pool, &headers, company_id, task_id, run_id, artifact_id).await?;
    let row = latest_row(pool, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            store_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review readiness lookup failed: {error}"),
            )
        })?
        .ok_or_else(|| store_error(StatusCode::NOT_FOUND, "review readiness not generated"))?;
    let projection = load_projection_bound(pool, &artifact, row.projection_id)
        .await
        .map_err(|error| {
            store_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("readiness projection lookup failed: {error}"),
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
mod tests {
    use super::*;
    use crate::company_os::review_readiness::{ReviewScopeBinding, ReviewVerifierKind};

    #[test]
    fn canonical_payload_identity_ignores_input_order() {
        let scope = ReviewScopeBinding {
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            review_artifact_id: Uuid::new_v4(),
            projection_id: Uuid::new_v4(),
            review_map_id: Uuid::new_v4(),
            patch_digest: "a".repeat(64),
            manifest_digest: "b".repeat(64),
        };
        let make = |id: &str| TypedReviewEvidence {
            id: id.into(),
            scope: scope.clone(),
            kind: crate::company_os::review_readiness::ReviewEvidenceKind::Test,
            basis: crate::company_os::review_manifest::EvidenceBasis::Observed,
            state: crate::company_os::review_readiness::ReviewEvidenceState::Passed,
            verifier: Some(ReviewVerifierKind::Deterministic),
            summary: id.into(),
            source_ref: None,
            focus_refs: vec![],
            blocking: false,
        };
        let left = canonical_payloads(&[make("b"), make("a")], &[], &[]).unwrap();
        let right = canonical_payloads(&[make("a"), make("b")], &[], &[]).unwrap();
        assert_eq!(left.3, right.3);
        assert_eq!(left.4, right.4);
    }
}
