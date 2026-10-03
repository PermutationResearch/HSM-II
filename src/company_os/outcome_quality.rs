//! Governed producer for independently evaluated run-quality verdicts.
//!
//! The read-side trust projection consumes only the dedicated append-only
//! ledger written here. Generic execution-event producers therefore cannot
//! turn a correctly settled run into a quality pass.

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, run_status::RunStatus};

const QUALITY_SCHEMA: &str = "hsm.company_os.outcome_quality_verdict.v1";
const QUALITY_EVIDENCE_TTL_HOURS: i64 = 168;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/quality-verdicts",
        post(record_quality_verdict),
    )
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct QualityEvidenceRef {
    kind: String,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordQualityVerdictBody {
    state: String,
    eval_run_id: Uuid,
    idempotency_key: String,
    #[serde(default)]
    evidence_refs: Vec<QualityEvidenceRef>,
}

#[derive(sqlx::FromRow)]
struct EvalRunRow {
    scorer_version: Option<String>,
    dataset_content_hash: Option<String>,
    n_tasks: i32,
    passed: bool,
    summary: SqlxJson<Value>,
    finished_at: DateTime<Utc>,
}

#[derive(Clone, sqlx::FromRow)]
struct QualityVerdictRow {
    id: Uuid,
    run_id: Uuid,
    eval_run_id: Uuid,
    verdict_state: String,
    evaluator: String,
    evaluated_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    scorer_version: String,
    dataset_content_hash: String,
    evidence_refs: SqlxJson<Value>,
    idempotency_key: String,
    recorded_at: DateTime<Utc>,
}

fn bad_request(code: &'static str, message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": code, "message": message.into()})),
    )
}

fn conflict(code: &'static str, message: impl Into<String>) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({"error": code, "message": message.into()})),
    )
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": error.to_string()})),
    )
}

fn valid_idempotency_key(value: &str) -> bool {
    let mut chars = value.chars();
    !value.is_empty()
        && value.len() <= 256
        && chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-'))
}

fn normalize_evidence_refs(
    mut refs: Vec<QualityEvidenceRef>,
    eval_run_id: Uuid,
) -> Result<Vec<QualityEvidenceRef>, ApiError> {
    if refs.len() > 49 {
        return Err(bad_request(
            "quality_evidence_limit_exceeded",
            "at most 49 caller evidence references are allowed",
        ));
    }
    for reference in &mut refs {
        reference.kind = reference.kind.trim().to_string();
        reference.id = reference.id.trim().to_string();
        reference.digest = reference
            .digest
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        if reference.kind.is_empty()
            || reference.kind.len() > 128
            || reference.id.is_empty()
            || reference.id.len() > 1024
        {
            return Err(bad_request(
                "quality_evidence_reference_invalid",
                "evidence kind and id must be non-empty and bounded",
            ));
        }
        if reference.digest.as_deref().is_some_and(|digest| {
            digest.len() != 71
                || !digest.starts_with("sha256:")
                || !digest[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(bad_request(
                "quality_evidence_digest_invalid",
                "evidence digests must use sha256:<64 hex characters>",
            ));
        }
    }
    refs.push(QualityEvidenceRef {
        kind: "company_eval_run".into(),
        id: eval_run_id.to_string(),
        digest: None,
    });
    refs.sort();
    refs.dedup();
    Ok(refs)
}

fn validate_state(state: &str, eval_passed: bool) -> Result<(), ApiError> {
    match state {
        "pass" if eval_passed => Ok(()),
        "fail" if !eval_passed => Ok(()),
        "needs_review" => Ok(()),
        "pass" | "fail" => Err(conflict(
            "quality_verdict_eval_disagreement",
            "the requested verdict contradicts the referenced evaluation result",
        )),
        _ => Err(bad_request(
            "quality_verdict_state_invalid",
            "state must be pass, fail, or needs_review",
        )),
    }
}

fn verdict_document(row: &QualityVerdictRow) -> Value {
    json!({
        "schema": QUALITY_SCHEMA,
        "run_id": row.run_id,
        "state": row.verdict_state,
        "evaluator": row.evaluator,
        "evaluated_at": row.evaluated_at,
        "expires_at": row.expires_at,
        "instrument": {
            "eval_run_id": row.eval_run_id,
            "scorer_version": row.scorer_version,
            "dataset_content_hash": row.dataset_content_hash,
        },
        "evidence_refs": row.evidence_refs.0,
    })
}

fn response_document(row: &QualityVerdictRow, replayed: bool) -> Value {
    json!({
        "replayed": replayed,
        "verdict_id": row.id,
        "idempotency_key": row.idempotency_key,
        "recorded_at": row.recorded_at,
        "verdict": verdict_document(row),
    })
}

fn replay_matches(
    row: &QualityVerdictRow,
    run_id: Uuid,
    body: &RecordQualityVerdictBody,
    evaluator: &str,
    evidence_refs: &[QualityEvidenceRef],
) -> bool {
    row.run_id == run_id
        && row.eval_run_id == body.eval_run_id
        && row.verdict_state == body.state
        && row.evaluator == evaluator
        && row.idempotency_key == body.idempotency_key
        && serde_json::from_value::<Vec<QualityEvidenceRef>>(row.evidence_refs.0.clone())
            .is_ok_and(|stored| stored == evidence_refs)
}

async fn record_quality_verdict(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(mut body): Json<RecordQualityVerdictBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    body.state = body.state.trim().to_ascii_lowercase();
    body.idempotency_key = body.idempotency_key.trim().to_string();
    if !valid_idempotency_key(&body.idempotency_key) {
        return Err(bad_request(
            "quality_verdict_idempotency_key_invalid",
            "idempotency_key must be 1-256 safe identifier characters",
        ));
    }
    if !matches!(body.state.as_str(), "pass" | "fail" | "needs_review") {
        return Err(bad_request(
            "quality_verdict_state_invalid",
            "state must be pass, fail, or needs_review",
        ));
    }
    let evidence_refs = normalize_evidence_refs(body.evidence_refs.clone(), body.eval_run_id)?;

    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;

    let run_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM agent_runs_stored WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(run_status) = run_status else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "quality_verdict_run_not_found"})),
        ));
    };
    let terminal = RunStatus::parse(&run_status).is_some_and(RunStatus::is_finished);
    if !terminal {
        return Err(conflict(
            "quality_verdict_run_not_terminal",
            "outcome quality can be certified only after canonical run termination",
        ));
    }

    let existing = sqlx::query_as::<_, QualityVerdictRow>(
        r#"SELECT id,run_id,eval_run_id,verdict_state,evaluator,evaluated_at,expires_at,
                  scorer_version,dataset_content_hash,evidence_refs,idempotency_key,recorded_at
             FROM company_run_quality_verdicts
            WHERE company_id=$1 AND run_id=$2 AND idempotency_key=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(&body.idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(existing) = existing {
        if !replay_matches(&existing, run_id, &body, &actor, &evidence_refs) {
            return Err(conflict(
                "quality_verdict_idempotency_conflict",
                "idempotency_key is already bound to a different quality verdict",
            ));
        }
        tx.commit().await.map_err(internal)?;
        return Ok((StatusCode::OK, Json(response_document(&existing, true))));
    }

    let eval = sqlx::query_as::<_, EvalRunRow>(
        r#"SELECT scorer_version,dataset_content_hash,n_tasks,passed,summary,finished_at
             FROM company_eval_runs
            WHERE company_id=$1 AND id=$2
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(body.eval_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| {
        bad_request(
            "quality_verdict_eval_not_found",
            "the referenced evaluation run does not exist in this company",
        )
    })?;
    validate_state(&body.state, eval.passed)?;
    let scorer_version = eval
        .scorer_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            bad_request(
                "quality_verdict_instrument_incomplete",
                "the evaluation run has no scorer version",
            )
        })?
        .to_string();
    let dataset_content_hash = eval
        .dataset_content_hash
        .as_deref()
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| {
            bad_request(
                "quality_verdict_instrument_incomplete",
                "the evaluation run has no valid dataset content hash",
            )
        })?
        .to_string();
    if eval.n_tasks <= 0 {
        return Err(bad_request(
            "quality_verdict_instrument_incomplete",
            "the evaluation run did not evaluate any tasks",
        ));
    }
    let run_id_text = run_id.to_string();
    if eval
        .summary
        .0
        .pointer("/subject/kind")
        .and_then(Value::as_str)
        != Some("agent_run")
        || eval
            .summary
            .0
            .pointer("/subject/run_id")
            .and_then(Value::as_str)
            != Some(run_id_text.as_str())
    {
        return Err(bad_request(
            "quality_verdict_eval_subject_mismatch",
            "the evaluation summary is not bound to the target agent run",
        ));
    }
    let current_dataset_hash: String =
        sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if dataset_content_hash != current_dataset_hash {
        return Err(conflict(
            "quality_verdict_eval_dataset_stale",
            "the evaluation used a dataset revision that is no longer current",
        ));
    }
    let expires_at = eval.finished_at + Duration::hours(QUALITY_EVIDENCE_TTL_HOURS);
    if expires_at <= Utc::now() {
        return Err(conflict(
            "quality_verdict_eval_stale",
            "the evaluation evidence is older than seven days",
        ));
    }

    let row = sqlx::query_as::<_, QualityVerdictRow>(
        r#"INSERT INTO company_run_quality_verdicts(
               company_id,run_id,eval_run_id,verdict_state,evaluator,evaluated_at,
               expires_at,scorer_version,dataset_content_hash,evidence_refs,governance,
               idempotency_key)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           RETURNING id,run_id,eval_run_id,verdict_state,evaluator,evaluated_at,expires_at,
                     scorer_version,dataset_content_hash,evidence_refs,idempotency_key,recorded_at"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(body.eval_run_id)
    .bind(&body.state)
    .bind(&actor)
    .bind(eval.finished_at)
    .bind(expires_at)
    .bind(&scorer_version)
    .bind(&dataset_content_hash)
    .bind(SqlxJson(json!(evidence_refs)))
    .bind(SqlxJson(governance.clone()))
    .bind(&body.idempotency_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "run_quality_verdict_recorded",
        "agent_run",
        &run_id.to_string(),
        json!({
            "quality_verdict_id": row.id,
            "eval_run_id": row.eval_run_id,
            "state": row.verdict_state,
            "expires_at": row.expires_at,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    Ok((StatusCode::CREATED, Json(response_document(&row, false))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_state_must_agree_with_eval_outcome() {
        assert!(validate_state("pass", true).is_ok());
        assert!(validate_state("fail", false).is_ok());
        assert!(validate_state("needs_review", true).is_ok());
        assert!(validate_state("needs_review", false).is_ok());
        assert_eq!(
            validate_state("pass", false).unwrap_err().0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            validate_state("fail", true).unwrap_err().0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn evidence_is_bounded_normalized_and_eval_bound() {
        let eval = Uuid::new_v4();
        let refs = normalize_evidence_refs(
            vec![QualityEvidenceRef {
                kind: " artifact ".into(),
                id: " report-1 ".into(),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
            eval,
        )
        .unwrap();
        assert!(refs.iter().any(|reference| {
            reference.kind == "company_eval_run" && reference.id == eval.to_string()
        }));
        assert!(
            refs.iter()
                .any(|reference| reference.kind == "artifact" && reference.id == "report-1")
        );
    }

    #[test]
    fn idempotency_keys_are_tightly_bounded() {
        assert!(valid_idempotency_key("eval:run-1.v2"));
        assert!(!valid_idempotency_key(""));
        assert!(!valid_idempotency_key("bad key"));
        assert!(!valid_idempotency_key(&"a".repeat(257)));
    }
}
