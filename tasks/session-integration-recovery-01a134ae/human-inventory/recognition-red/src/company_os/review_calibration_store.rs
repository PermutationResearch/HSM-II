//! Append-only persistence and human promotion for review calibration.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        http_api::{
            lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
        },
        review_artifacts::ReviewArtifact,
        review_calibration::{
            evaluate_calibration_candidate, BoundedReviewPolicyDelta, CalibrationDecision,
            ExplicitFindingOutcome, FindingOutcomeKind, HeldOutReviewEval,
        },
        review_delivery_store::require_human_owner_admin,
        review_intelligence::authorize_artifact_read,
        tool_catalog::record_governed_receipt_idempotent_tx,
        work_package_governance::{PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS},
    },
    console::ConsoleState,
};

#[derive(Clone, Debug)]
pub struct RecordFindingOutcome {
    pub submission_key: Uuid,
    pub pattern_fingerprint: String,
    pub outcome: FindingOutcomeKind,
    pub reason: String,
    pub evidence_refs: Vec<String>,
}

#[derive(FromRow)]
struct OutcomeRow {
    id: Uuid,
    annotation_id: Uuid,
    review_artifact_id: Uuid,
    patch_digest: String,
    pattern_fingerprint: String,
    outcome: String,
    reason: String,
    evidence_refs: SqlxJson<Vec<String>>,
}

fn outcome_name(outcome: FindingOutcomeKind) -> &'static str {
    match outcome {
        FindingOutcomeKind::Accepted => "accepted",
        FindingOutcomeKind::Fixed => "fixed",
        FindingOutcomeKind::FalsePositive => "false_positive",
        FindingOutcomeKind::LowValue => "low_value",
        FindingOutcomeKind::Duplicate => "duplicate",
        FindingOutcomeKind::Disputed => "disputed",
    }
}

fn parse_outcome(value: &str) -> Result<FindingOutcomeKind, String> {
    match value {
        "accepted" => Ok(FindingOutcomeKind::Accepted),
        "fixed" => Ok(FindingOutcomeKind::Fixed),
        "false_positive" => Ok(FindingOutcomeKind::FalsePositive),
        "low_value" => Ok(FindingOutcomeKind::LowValue),
        "duplicate" => Ok(FindingOutcomeKind::Duplicate),
        "disputed" => Ok(FindingOutcomeKind::Disputed),
        _ => Err("stored finding outcome has an unsupported taxonomy value".into()),
    }
}

fn materialize(row: OutcomeRow) -> Result<ExplicitFindingOutcome, String> {
    Ok(ExplicitFindingOutcome {
        id: row.id,
        annotation_id: row.annotation_id,
        review_artifact_id: row.review_artifact_id,
        patch_digest: row.patch_digest,
        pattern_fingerprint: row.pattern_fingerprint,
        outcome: parse_outcome(&row.outcome)?,
        reason: row.reason,
        evidence_refs: row.evidence_refs.0,
    })
}

pub async fn persist_explicit_finding_outcome(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    annotation_id: Uuid,
    request: &RecordFindingOutcome,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let id = persist_explicit_finding_outcome_tx(
        &mut tx,
        artifact,
        annotation_id,
        request,
        principal_token_id,
        principal_token,
        actor,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(id)
}

async fn persist_explicit_finding_outcome_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    annotation_id: Uuid,
    request: &RecordFindingOutcome,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
) -> Result<Uuid, String> {
    let candidate = ExplicitFindingOutcome {
        id: Uuid::nil(),
        annotation_id,
        review_artifact_id: artifact.id,
        patch_digest: artifact.patch_digest.clone(),
        pattern_fingerprint: request.pattern_fingerprint.clone(),
        outcome: request.outcome,
        reason: request.reason.clone(),
        evidence_refs: request.evidence_refs.clone(),
    };
    candidate.validate()?;
    if actor.trim().is_empty() || actor.len() > 256 {
        return Err("finding outcome actor is invalid".into());
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(artifact.company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    let annotation_scope: Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT task_id,run_id FROM company_os_review_annotations WHERE company_id=$1 AND id=$2 FOR SHARE",
    )
    .bind(artifact.company_id)
    .bind(annotation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if annotation_scope != Some((Some(artifact.task_id), Some(artifact.run_id))) {
        return Err(
            "finding outcome annotation is not bound to the exact artifact task/run".into(),
        );
    }
    if let Some((id, stored)) = sqlx::query_as::<_, (Uuid, Value)>(
        r#"SELECT id,jsonb_build_object('pattern',pattern_fingerprint,'outcome',outcome,
             'reason',reason,'evidence',evidence_refs,'task_id',task_id,'run_id',run_id,
             'review_artifact_id',review_artifact_id,'patch_digest',patch_digest,
             'recorded_by',recorded_by)
           FROM company_review_finding_outcomes
           WHERE company_id=$1 AND annotation_id=$2 AND submission_key=$3"#,
    )
    .bind(artifact.company_id)
    .bind(annotation_id)
    .bind(request.submission_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    {
        let expected = json!({
            "pattern":request.pattern_fingerprint,
            "outcome":outcome_name(request.outcome),
            "reason":request.reason,
            "evidence":request.evidence_refs,
            "task_id":artifact.task_id,
            "run_id":artifact.run_id,
            "review_artifact_id":artifact.id,
            "patch_digest":artifact.patch_digest,
            "recorded_by":actor,
        });
        if stored != expected {
            return Err("finding outcome idempotency key already owns a different request".into());
        }
        return Ok(id);
    }
    let id: Uuid = sqlx::query_scalar(
        r#"SELECT company_review_record_finding_outcome(
             $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(annotation_id)
    .bind(request.submission_key)
    .bind(&artifact.patch_digest)
    .bind(&request.pattern_fingerprint)
    .bind(outcome_name(request.outcome))
    .bind(&request.reason)
    .bind(SqlxJson(&request.evidence_refs))
    .bind(principal_token_id)
    .bind(principal_token)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok(id)
}

pub async fn persist_calibration_candidate(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    delta: &BoundedReviewPolicyDelta,
    outcome_ids: &[Uuid],
    held_out: &HeldOutReviewEval,
    minimum_support: usize,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
) -> Result<(Uuid, CalibrationDecision), String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let result = persist_calibration_candidate_tx(
        &mut tx,
        artifact,
        delta,
        outcome_ids,
        held_out,
        minimum_support,
        principal_token_id,
        principal_token,
        actor,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(result)
}

async fn persist_calibration_candidate_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    delta: &BoundedReviewPolicyDelta,
    outcome_ids: &[Uuid],
    held_out: &HeldOutReviewEval,
    minimum_support: usize,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
) -> Result<(Uuid, CalibrationDecision), String> {
    if outcome_ids.is_empty() || outcome_ids.len() > 200 {
        return Err("calibration candidate requires 1..=200 explicit outcome ids".into());
    }
    // company_review_persist_policy_candidate asserts the human bearer through
    // RLS-guarded principal-token reads; the signed tenant context is bound to
    // this transaction, so set it before the definer routine runs.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(artifact.company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    let rows = sqlx::query_as::<_, OutcomeRow>(
        r#"SELECT id,annotation_id,review_artifact_id,patch_digest,pattern_fingerprint,
                  outcome,reason,evidence_refs
           FROM company_review_finding_outcomes
          WHERE company_id=$1 AND id=ANY($2) AND review_artifact_id=$3
            AND task_id=$4 AND run_id=$5 AND patch_digest=$6"#,
    )
    .bind(artifact.company_id)
    .bind(outcome_ids)
    .bind(artifact.id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(&artifact.patch_digest)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if rows.len() != outcome_ids.len() {
        return Err("calibration candidate references missing or foreign outcomes".into());
    }
    let outcomes = rows
        .into_iter()
        .map(materialize)
        .collect::<Result<Vec<_>, _>>()?;
    let decision = evaluate_calibration_candidate(delta, &outcomes, held_out, minimum_support)?;
    let id = sqlx::query_scalar(
        r#"SELECT company_review_persist_policy_candidate(
             $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(&artifact.patch_digest)
    .bind(SqlxJson(delta))
    .bind(outcome_ids)
    .bind(SqlxJson(held_out))
    .bind(i32::try_from(minimum_support).map_err(|_| "minimum support exceeds i32")?)
    .bind(&decision.support_outcome_ids)
    .bind(&decision.counterexample_outcome_ids)
    .bind(decision.eligible_for_human_promotion)
    .bind(&decision.refusal_reasons)
    .bind(principal_token_id)
    .bind(principal_token)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok((id, decision))
}

pub async fn promote_candidate(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    candidate_id: Uuid,
    decision_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let event = promote_candidate_tx(
        &mut tx,
        artifact,
        candidate_id,
        decision_key,
        principal_token_id,
        principal_token,
        actor,
        reason,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(event)
}

async fn promote_candidate_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    candidate_id: Uuid,
    decision_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    require_human_owner_admin(
        tx,
        artifact.company_id,
        principal_token_id,
        actor,
        "review policy promotion",
    )
    .await?;
    sqlx::query_scalar(r#"SELECT company_review_promote_policy_candidate($1,$2,$3,$4,$5,$6,$7,$8)"#)
        .bind(artifact.company_id)
        .bind(artifact.id)
        .bind(candidate_id)
        .bind(decision_key)
        .bind(principal_token_id)
        .bind(principal_token)
        .bind(actor)
        .bind(reason)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| error.to_string())
}

pub async fn rollback_promotion(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    promotion_event_id: Uuid,
    candidate_id: Uuid,
    decision_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let event = rollback_promotion_tx(
        &mut tx,
        artifact,
        promotion_event_id,
        candidate_id,
        decision_key,
        principal_token_id,
        principal_token,
        actor,
        reason,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(event)
}

async fn rollback_promotion_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    promotion_event_id: Uuid,
    candidate_id: Uuid,
    decision_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    require_human_owner_admin(
        tx,
        artifact.company_id,
        principal_token_id,
        actor,
        "review policy rollback",
    )
    .await?;
    sqlx::query_scalar(
        r#"SELECT company_review_rollback_policy_promotion($1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .bind(promotion_event_id)
    .bind(candidate_id)
    .bind(decision_key)
    .bind(principal_token_id)
    .bind(principal_token)
    .bind(actor)
    .bind(reason)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutcomeBody {
    submission_key: Uuid,
    pattern_fingerprint: String,
    outcome: FindingOutcomeKind,
    reason: String,
    evidence_refs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateBody {
    delta: BoundedReviewPolicyDelta,
    outcome_ids: Vec<Uuid>,
    held_out: HeldOutReviewEval,
    minimum_support: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    decision_key: Uuid,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookProposalBody {
    submission_key: Uuid,
    proposal_json: String,
    proposal_digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookDecisionBody {
    decision_key: Uuid,
    proposal_digest: String,
    base_snapshot_digest: String,
    base_document_digest: String,
    decision: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookRevisionBody {
    revision_key: Uuid,
    kind: String,
    proposal_digest: String,
    #[serde(default)]
    expected_revision_id: Option<Uuid>,
    #[serde(default)]
    decision_id: Option<Uuid>,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookRevisionRevocationBody {
    revocation_key: Uuid,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookSearchQuery {
    q: String,
    #[serde(default = "default_true")]
    semantic: bool,
}

fn default_true() -> bool {
    true
}

fn validate_handbook_search_query(query: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if query.is_empty() || query.len() > 4096 || query.chars().all(char::is_whitespace) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "handbook search query must contain 1 to 4096 UTF-8 bytes",
        ));
    }
    Ok(())
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(
            json!({"error":message.into(),"authority":"intelligence_only","task_mutation_authority":false}),
        ),
    )
}

fn principal_token_id(governance: &Value) -> Result<Uuid, (StatusCode, Json<Value>)> {
    governance
        .pointer("/identity/principal_token_id")
        .or_else(|| governance.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            api_error(
                StatusCode::UNAUTHORIZED,
                "authenticated principal token identity is required",
            )
        })
}

fn principal_token(headers: &HeaderMap) -> Result<&str, (StatusCode, Json<Value>)> {
    headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            api_error(
                StatusCode::UNAUTHORIZED,
                "authenticated principal bearer is required",
            )
        })
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/annotations/:annotation_id/outcomes",
            post(post_outcome),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/calibration-candidates",
            post(post_candidate),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/calibration-candidates/:candidate_id/promote",
            post(post_promote),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence/calibration-candidates/:candidate_id/promotions/:promotion_id/rollback",
            post(post_rollback),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals",
            post(post_handbook_proposal),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/decision",
            post(post_handbook_decision),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions",
            post(post_handbook_revision),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/index",
            post(post_handbook_revision_index),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/revoke",
            post(post_handbook_revision_revocation),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/search",
            get(get_handbook_revision_search),
        )
}

async fn post_handbook_proposal(
    State(state): State<ConsoleState>,
    Path((company, task, run)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<HandbookProposalBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    admission.require_company(company)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let proposal_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_handbook_submit_proposal($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(company)
    .bind(task)
    .bind(run)
    .bind(body.submission_key)
    .bind(&body.proposal_json)
    .bind(&body.proposal_digest)
    .bind(token_id)
    .bind(token)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "handbook_proposal_submitted",
        "company_handbook_proposal",
        &proposal_id.to_string(),
        json!({"proposal_id": proposal_id, "task_id": task, "run_id": run}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"proposal_id": proposal_id, "proposed_by": actor, "status": "draft_not_approved"}),
        ),
    ))
}

async fn post_handbook_decision(
    State(state): State<ConsoleState>,
    Path((company, task, run, proposal_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<HandbookDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let proposal_bound: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_handbook_proposals \
         WHERE company_id=$1 AND id=$2 AND task_id=$3 AND run_id=$4)",
    )
    .bind(company)
    .bind(proposal_id)
    .bind(task)
    .bind(run)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if !proposal_bound {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "handbook proposal is not bound to this task and run",
        ));
    }
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let decision_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_handbook_decide_proposal($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
    )
    .bind(company)
    .bind(proposal_id)
    .bind(&body.proposal_digest)
    .bind(&body.base_snapshot_digest)
    .bind(&body.base_document_digest)
    .bind(body.decision_key)
    .bind(&body.decision)
    .bind(token_id)
    .bind(token)
    .bind(&actor)
    .bind(&body.reason)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "handbook_proposal_decided",
        "company_handbook_decision",
        &decision_id.to_string(),
        json!({"decision_id": decision_id, "proposal_id": proposal_id, "decision": body.decision}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({
        "decision_id": decision_id,
        "proposal_id": proposal_id,
        "decision": body.decision,
        "decided_by": actor,
    })))
}

async fn post_handbook_revision(
    State(state): State<ConsoleState>,
    Path((company, task, run, proposal_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<HandbookRevisionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    admission.require_company(company)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    require_human_owner_admin(
        &mut tx,
        company,
        token_id,
        &actor,
        "handbook revision publication",
    )
    .await
    .map_err(|error| api_error(StatusCode::FORBIDDEN, error))?;
    let revision_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_handbook_publish_revision($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
    )
    .bind(company)
    .bind(task)
    .bind(run)
    .bind(proposal_id)
    .bind(&body.proposal_digest)
    .bind(&body.kind)
    .bind(body.revision_key)
    .bind(body.expected_revision_id)
    .bind(body.decision_id)
    .bind(token_id)
    .bind(token)
    .bind(&actor)
    .bind(&body.reason)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "handbook_revision_published",
        "company_handbook_revision",
        &revision_id.to_string(),
        json!({
            "revision_id": revision_id,
            "proposal_id": proposal_id,
            "decision_id": body.decision_id,
            "kind": body.kind,
            "task_id": task,
            "run_id": run,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "revision_id": revision_id,
            "proposal_id": proposal_id,
            "decision_id": body.decision_id,
            "kind": body.kind,
            "indexing": "pending",
        })),
    ))
}

async fn require_handbook_revision_bound_tx(
    tx: &mut Transaction<'_, Postgres>,
    scope: (Uuid, Uuid, Uuid, Uuid, Uuid),
) -> Result<(), (StatusCode, Json<Value>)> {
    let (company, task, run, proposal, revision) = scope;
    let bound: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_handbook_revisions revision \
         JOIN company_handbook_proposals proposal ON proposal.company_id=revision.company_id \
         AND proposal.id=revision.source_proposal_id WHERE revision.company_id=$1 \
         AND revision.id=$2 AND proposal.id=$3 AND proposal.task_id=$4 AND proposal.run_id=$5)",
    )
    .bind(company)
    .bind(revision)
    .bind(proposal)
    .bind(task)
    .bind(run)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if !bound {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "handbook revision is not bound to this proposal, task and run",
        ));
    }
    Ok(())
}

async fn handbook_revision_chunks_tx(
    tx: &mut Transaction<'_, Postgres>,
    scope: (Uuid, Uuid, Uuid, Uuid, Uuid),
) -> Result<Vec<(i32, String, String)>, (StatusCode, Json<Value>)> {
    let (company, _task, _run, _proposal, revision) = scope;
    require_handbook_revision_bound_tx(tx, scope).await?;
    sqlx::query_as(
        "SELECT chunk_index,content,content_digest FROM company_handbook_chunks($1,$2) ORDER BY chunk_index",
    )
    .bind(company)
    .bind(revision)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))
}

async fn post_handbook_revision_revocation(
    State(state): State<ConsoleState>,
    Path((company, task, run, proposal_id, revision_id)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<HandbookRevisionRevocationBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    require_human_owner_admin(
        &mut tx,
        company,
        token_id,
        &actor,
        "handbook revision emergency revocation",
    )
    .await
    .map_err(|error| api_error(StatusCode::FORBIDDEN, error))?;
    let revocation_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_handbook_revoke_revision($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(company)
    .bind(task)
    .bind(run)
    .bind(proposal_id)
    .bind(revision_id)
    .bind(body.revocation_key)
    .bind(token_id)
    .bind(token)
    .bind(&actor)
    .bind(&body.reason)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "handbook_revision_revoked",
        "company_handbook_revision_revocation",
        &revocation_id.to_string(),
        json!({
            "revocation_id": revocation_id,
            "revision_id": revision_id,
            "proposal_id": proposal_id,
            "task_id": task,
            "run_id": run,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({
        "revocation_id": revocation_id,
        "revision_id": revision_id,
        "status": "revoked",
        "revoked_by": actor,
    })))
}

async fn post_handbook_revision_index(
    State(state): State<ConsoleState>,
    Path(scope): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (company, _, _, _, revision) = scope;
    admission.require_company(company)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token = principal_token(&headers)?.to_string();
    let chunks = handbook_revision_chunks_tx(&mut tx, scope).await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let client = reqwest::Client::new();
    let mut vectors = Vec::with_capacity(chunks.len());
    for (index, content, digest) in chunks {
        let vector = super::company_memory_hybrid::cached_embed_text(&client, &content)
            .await
            .map_err(|error| {
                tracing::warn!(target: "hsm.handbook", %company, %revision, %error, "handbook embedding unavailable");
                api_error(StatusCode::SERVICE_UNAVAILABLE, "handbook embedding provider unavailable; revision remains current and indexing remains pending")
            })?;
        vectors.push((
            index,
            digest,
            super::company_memory_hybrid::pgvector_literal(&vector),
        ));
    }
    let space = super::company_memory_hybrid::current_embedding_space();
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    for (index, digest, vector) in &vectors {
        sqlx::query("SELECT company_handbook_index_chunk($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(company)
            .bind(revision)
            .bind(index)
            .bind(digest)
            .bind(&space)
            .bind(vector)
            .bind(token_id)
            .bind(&token)
            .bind(&actor)
            .execute(&mut *tx)
            .await
            .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    }
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "handbook_revision_indexed",
        "company_handbook_embedding_space",
        &format!("{revision}:{space}"),
        json!({"revision_id":revision,"embedding_space":space,"indexed_chunks":vectors.len()}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({
        "revision_id": revision,
        "embedding_space": space,
        "indexed_chunks": vectors.len(),
        "semantic_status": "ready",
    })))
}

async fn get_handbook_revision_search(
    State(state): State<ConsoleState>,
    Path(scope): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Query(query): Query<HandbookSearchQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (company, _, _, _, revision) = scope;
    validate_handbook_search_query(&query.q)?;
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    // The handbook tables are FORCE ROW LEVEL SECURITY and every handbook SQL function
    // raises without app_current_company_id(); the read-only principal check does not
    // install that context, so the tenant transaction helper must open both transactions.
    let mut auth = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut auth,
        company,
        &headers,
        SCOPE_TASKS,
    )
    .await?;
    require_handbook_revision_bound_tx(&mut auth, scope).await?;
    auth.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let space = super::company_memory_hybrid::current_embedding_space();
    let (query_vector, embedding_error) = if query.semantic {
        match super::company_memory_hybrid::cached_embed_text(&reqwest::Client::new(), &query.q)
            .await
        {
            Ok(vector) => (
                Some(super::company_memory_hybrid::pgvector_literal(&vector)),
                None,
            ),
            Err(error) => {
                tracing::warn!(target: "hsm.handbook", %company, %revision, %error, "semantic handbook query unavailable; using lexical retrieval");
                (None, Some("embedding_provider_unavailable"))
            }
        }
    } else {
        (None, None)
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company,
        &headers,
        SCOPE_TASKS,
    )
    .await?;
    require_handbook_revision_bound_tx(&mut tx, scope).await?;
    let mut result: Value = sqlx::query_scalar("SELECT company_handbook_search($1,$2,$3,$4,$5)")
        .bind(company)
        .bind(revision)
        .bind(&query.q)
        .bind(&space)
        .bind(query_vector.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error.to_string()))?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if let Some(error) = embedding_error {
        result["semantic_status"] = json!("unavailable");
        result["semantic_error"] = json!(error);
    }
    Ok(Json(result))
}

async fn admitted_artifact(
    state: &ConsoleState,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: (Uuid, Uuid, Uuid, Uuid),
) -> Result<ReviewArtifact, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(scope.0)?;
    authorize_artifact_read(pool, headers, scope.0, scope.1, scope.2, scope.3).await
}

async fn post_outcome(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact_id, annotation_id)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<OutcomeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let artifact = admitted_artifact(
        &state,
        &headers,
        &admission,
        (company, task, run, artifact_id),
    )
    .await?;
    let pool = state
        .company_db
        .as_ref()
        .expect("admitted artifact requires database");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let request = RecordFindingOutcome {
        submission_key: body.submission_key,
        pattern_fingerprint: body.pattern_fingerprint,
        outcome: body.outcome,
        reason: body.reason,
        evidence_refs: body.evidence_refs,
    };
    let id = persist_explicit_finding_outcome_tx(
        &mut tx,
        &artifact,
        annotation_id,
        &request,
        principal_token_id(&governance)?,
        principal_token(&headers)?,
        &actor,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "review_finding_outcome_recorded",
        "review_finding_outcome",
        &id.to_string(),
        json!({"artifact_id":artifact.id,"annotation_id":annotation_id,"outcome":outcome_name(request.outcome)}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"finding_outcome_id":id,"authority":"intelligence_only","approval_authority":false,"task_mutation_authority":false}),
    ))
}

async fn post_candidate(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CandidateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let artifact = admitted_artifact(
        &state,
        &headers,
        &admission,
        (company, task, run, artifact_id),
    )
    .await?;
    let pool = state
        .company_db
        .as_ref()
        .expect("admitted artifact requires database");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let (id, decision) = persist_calibration_candidate_tx(
        &mut tx,
        &artifact,
        &body.delta,
        &body.outcome_ids,
        &body.held_out,
        body.minimum_support,
        token_id,
        token,
        &actor,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "review_policy_candidate_proposed",
        "review_policy_candidate",
        &id.to_string(),
        json!({"artifact_id":artifact.id,"eligible":decision.eligible_for_human_promotion,"refusals":&decision.refusal_reasons}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"candidate_id":id,"decision":decision,"authority":"intelligence_only","human_approval_required":true}),
    ))
}

async fn post_promote(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact_id, candidate_id)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let artifact = admitted_artifact(
        &state,
        &headers,
        &admission,
        (company, task, run, artifact_id),
    )
    .await?;
    let pool = state
        .company_db
        .as_ref()
        .expect("admitted artifact requires database");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let event = promote_candidate_tx(
        &mut tx,
        &artifact,
        candidate_id,
        body.decision_key,
        token_id,
        token,
        &actor,
        &body.reason,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "review_policy_promoted",
        "review_policy_version_event",
        &event.to_string(),
        json!({"artifact_id":artifact.id,"candidate_id":candidate_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"promotion_event_id":event,"candidate_id":candidate_id,"human_approved_by":actor,"versioned":true,"rollback_available":true}),
    ))
}

async fn post_rollback(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact_id, candidate_id, promotion_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
    )>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let artifact = admitted_artifact(
        &state,
        &headers,
        &admission,
        (company, task, run, artifact_id),
    )
    .await?;
    let pool = state
        .company_db
        .as_ref()
        .expect("admitted artifact requires database");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let event = rollback_promotion_tx(
        &mut tx,
        &artifact,
        promotion_id,
        candidate_id,
        body.decision_key,
        token_id,
        token,
        &actor,
        &body.reason,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_idempotent_tx(
        &mut tx,
        company,
        &actor,
        "review_policy_rolled_back",
        "review_policy_version_event",
        &event.to_string(),
        json!({"artifact_id":artifact.id,"candidate_id":candidate_id,"reverses":promotion_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"rollback_event_id":event,"candidate_id":candidate_id,"human_approved_by":actor,"reversible_lineage":true}),
    ))
}

#[cfg(test)]
#[path = "review_calibration_store/tests.rs"]
mod tests;
