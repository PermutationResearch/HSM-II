//! Fail-closed task-choice policy promotion and exploration rollback controls.
//!
//! A passing assessment plus an expiring, separately authored operator
//! approval authorizes a policy artifact for a future runtime consumer. It does
//! not itself change selector scoring, admission, claims, budgets, or task
//! state. Global, company, and policy revocations are live inputs to the
//! existing bounded canary and therefore restore deterministic selection.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;
use crate::company_os::{db_err, no_db, verify_company};

#[cfg(test)]
pub(crate) const MIN_INTEGRITY_RATE: f64 = 0.95;
#[cfg(test)]
pub(crate) const MIN_MATURITY_RATE: f64 = 0.80;
#[cfg(test)]
pub(crate) const MIN_MATURE_DECISIONS: i64 = 300;
#[cfg(test)]
pub(crate) const MIN_EXPLORATION_SELECTIONS: i64 = 75;
#[cfg(test)]
pub(crate) const MIN_EFFECTIVE_SAMPLE_SIZE: f64 = 100.0;
#[cfg(test)]
pub(crate) const NONINFERIORITY_MARGIN: f64 = -0.02;
#[cfg(test)]
pub(crate) const MATERIAL_GAIN: f64 = 0.05;
#[cfg(test)]
pub(crate) const MAX_STRATUM_RATE_REGRESSION: f64 = 0.01;
#[cfg(test)]
pub(crate) const MAX_STRATUM_COST_REGRESSION: f64 = 0.10;

const GLOBAL_CONTROL_LOCK_KEY: &str = "hsm.flywheel.exploration-global-control.v1";
const COMPANY_CONTROL_LOCK_KEY: &str = "hsm.flywheel.near-tie-canary.v1";
const PROMOTION_EVIDENCE_WINDOW_SECONDS: [i64; 2] = [7 * 24 * 60 * 60, 30 * 24 * 60 * 60];

type ApiError = (StatusCode, Json<Value>);

fn supported_evidence_window(start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
    PROMOTION_EVIDENCE_WINDOW_SECONDS.contains(&end.signed_duration_since(start).num_seconds())
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct PromotionThresholdInput {
    pub integrity_rate: f64,
    pub maturity_rate: f64,
    pub mature_decisions: i64,
    pub power_required_sample: i64,
    pub exploration_selections: i64,
    pub effective_sample_size: f64,
    pub confidence_lower: f64,
    pub confidence_upper: f64,
    pub primary_lift: f64,
    pub cost_gain: f64,
    pub latency_gain: f64,
    pub chronological_holdout_stable: bool,
    pub authority_breach_count: i64,
    pub cost_evidence_complete: bool,
    pub latency_evidence_complete: bool,
    pub major_strata: Vec<MajorStratumThresholdInput>,
}

#[cfg(test)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MajorStratumThresholdInput {
    pub key: String,
    pub decisions: i64,
    pub reopen_rate_delta: f64,
    pub reconciliation_rate_delta: f64,
    pub refusal_rate_delta: f64,
    pub cost_rate_delta: f64,
}

#[cfg(test)]
fn finite(values: &[f64]) -> bool {
    values.iter().all(|value| value.is_finite())
}

#[cfg(test)]
pub(crate) fn promotion_failures(input: &PromotionThresholdInput) -> Vec<String> {
    let mut failures = Vec::new();
    if !finite(&[
        input.integrity_rate,
        input.maturity_rate,
        input.effective_sample_size,
        input.confidence_lower,
        input.confidence_upper,
        input.primary_lift,
        input.cost_gain,
        input.latency_gain,
    ]) {
        failures.push("non_finite_metric".into());
        return failures;
    }
    if input.integrity_rate < MIN_INTEGRITY_RATE {
        failures.push("integrity_below_95_percent".into());
    }
    if input.maturity_rate < MIN_MATURITY_RATE {
        failures.push("maturity_below_80_percent".into());
    }
    if input.mature_decisions < MIN_MATURE_DECISIONS {
        failures.push("mature_sample_below_300".into());
    }
    if input.power_required_sample < 1
        || input.mature_decisions < input.power_required_sample.max(MIN_MATURE_DECISIONS)
    {
        failures.push("mature_sample_below_power_requirement".into());
    }
    if input.exploration_selections < MIN_EXPLORATION_SELECTIONS {
        failures.push("exploration_selections_below_75".into());
    }
    if input.effective_sample_size < MIN_EFFECTIVE_SAMPLE_SIZE {
        failures.push("effective_sample_size_below_100".into());
    }
    if !input.chronological_holdout_stable {
        failures.push("chronological_holdout_unstable".into());
    }
    if input.authority_breach_count != 0 {
        failures.push("authority_invariant_breach".into());
    }
    if input.confidence_upper < input.confidence_lower
        || input.primary_lift < input.confidence_lower
        || input.primary_lift > input.confidence_upper
    {
        failures.push("invalid_confidence_interval".into());
    } else {
        let positive = input.confidence_lower > 0.0;
        let noninferior_with_gain = input.confidence_lower >= NONINFERIORITY_MARGIN
            && (input.cost_gain >= MATERIAL_GAIN || input.latency_gain >= MATERIAL_GAIN);
        if !positive && !noninferior_with_gain {
            failures.push("confidence_or_material_gain_gate_failed".into());
        }
    }
    if !input.cost_evidence_complete {
        failures.push("cost_evidence_incomplete".into());
    }
    if !input.latency_evidence_complete {
        failures.push("latency_evidence_incomplete".into());
    }
    if input.major_strata.is_empty() {
        failures.push("major_strata_missing".into());
    }
    for stratum in &input.major_strata {
        if stratum.key.trim().is_empty()
            || stratum.decisions <= 0
            || !finite(&[
                stratum.reopen_rate_delta,
                stratum.reconciliation_rate_delta,
                stratum.refusal_rate_delta,
                stratum.cost_rate_delta,
            ])
        {
            failures.push("major_stratum_invalid".into());
            continue;
        }
        if stratum.reopen_rate_delta > MAX_STRATUM_RATE_REGRESSION {
            failures.push(format!("stratum:{}:reopen_regression", stratum.key));
        }
        if stratum.reconciliation_rate_delta > MAX_STRATUM_RATE_REGRESSION {
            failures.push(format!("stratum:{}:reconciliation_regression", stratum.key));
        }
        if stratum.refusal_rate_delta > MAX_STRATUM_RATE_REGRESSION {
            failures.push(format!("stratum:{}:refusal_regression", stratum.key));
        }
        if stratum.cost_rate_delta > MAX_STRATUM_COST_REGRESSION {
            failures.push(format!("stratum:{}:cost_regression", stratum.key));
        }
    }
    failures.sort();
    failures.dedup();
    failures
}

/// All selectors take the global shared lock before the company/policy lock.
/// A global revoke takes the exclusive form of the first lock, so once it
/// commits no randomized assignment can cross the revocation boundary.
pub(crate) async fn lock_exploration_controls_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtext($1),0)")
        .bind(GLOBAL_CONTROL_LOCK_KEY)
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(COMPANY_CONTROL_LOCK_KEY)
        .bind(company_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn exploration_runtime_allowed_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    policy_version: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT public.company_flywheel_exploration_allowed($1,$2)")
        .bind(company_id)
        .bind(policy_version)
        .fetch_one(&mut **tx)
        .await
}

fn principal_token(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"authenticated owner or admin token required"})),
            )
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssessmentBody {
    policy_version: String,
    policy_snapshot: Value,
    source_ref: String,
    evidence_window_start: DateTime<Utc>,
    evidence_window_end: DateTime<Utc>,
}

async fn record_assessment(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AssessmentBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if !supported_evidence_window(body.evidence_window_start, body.evidence_window_end) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error":"evidence window must be exactly seven or thirty days"
            })),
        ));
    }
    let token = principal_token(&headers)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin flywheel promotion assessment", error))?;
    admission.require_company(company_id)?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(result) FROM public.company_record_flywheel_promotion_assessment(
               $1,$2,$3,$4,$5,$6,$7
           ) result"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(body.policy_version.trim())
    .bind(body.policy_snapshot)
    .bind(body.source_ref.trim())
    .bind(body.evidence_window_start)
    .bind(body.evidence_window_end)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("record flywheel promotion assessment", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit flywheel promotion assessment", error))?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PromotionControlBody {
    action: String,
    reason: String,
    #[serde(default)]
    assessment_id: Option<Uuid>,
    #[serde(default)]
    policy_version: Option<String>,
    #[serde(default)]
    approval_expires_at: Option<DateTime<Utc>>,
}

async fn mutate_promotion_control(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromotionControlBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let token = principal_token(&headers)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin flywheel promotion control", error))?;
    admission.require_company(company_id)?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(result) FROM public.company_apply_flywheel_promotion_control(
               $1,$2,$3,$4,$5,$6,$7
           ) result"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(body.action.trim())
    .bind(body.reason.trim())
    .bind(body.assessment_id)
    .bind(body.policy_version.as_deref().map(str::trim))
    .bind(body.approval_expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("apply flywheel promotion control", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit flywheel promotion control", error))?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KillBody {
    scope: String,
    reason: String,
    #[serde(default)]
    policy_version: Option<String>,
}

async fn revoke_exploration(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<KillBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let token = principal_token(&headers)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin flywheel exploration revoke", error))?;
    admission.require_company(company_id)?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(result) FROM public.company_revoke_flywheel_exploration(
               $1,$2,$3,$4,$5
           ) result"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(body.scope.trim())
    .bind(body.policy_version.as_deref().map(str::trim))
    .bind(body.reason.trim())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("revoke flywheel exploration", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit flywheel exploration revoke", error))?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn promotion_status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin flywheel promotion status", error))?;
    let row: Value =
        sqlx::query_scalar("SELECT public.company_flywheel_promotion_status($1,clock_timestamp())")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| db_err("load flywheel promotion status", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit flywheel promotion status", error))?;
    Ok(Json(row))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/flywheel/promotion-assessments",
            get(promotion_status).post(record_assessment),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/promotion-controls",
            get(promotion_status).post(mutate_promotion_control),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/exploration-kill",
            get(promotion_status).post(revoke_exploration),
        )
}
