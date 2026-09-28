//! Default-off, owner/admin-controlled task-choice exploration canary.
//!
//! A canary assignment may select only rank 1 or rank 2 from the already
//! admissible immutable selector slate. It remains an advisory selection: the
//! canonical claim and admission transactions re-attest all authority.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::exploration::{
    self, EffectiveExplorationAssignment, EffectivePropensity, CANARY_POLICY_VERSION,
    CANARY_RISK_STRATUM, CANARY_RNG_ALGORITHM,
};
use super::FlywheelRecommendation;
use crate::company_os::work_package_governance::{
    resolve_admin_principal_tx, PRINCIPAL_TOKEN_HEADER,
};
use crate::company_os::{db_err, no_db, verify_company};

const MAX_APPROVAL_LIFETIME_DAYS: i64 = 7;
type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Debug, FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanaryControlRow {
    id: Uuid,
    company_id: Uuid,
    policy_version: String,
    action: String,
    supersedes_id: Option<Uuid>,
    max_score_gap: Option<i64>,
    blast_radius_bps: Option<i16>,
    approval_expires_at: Option<DateTime<Utc>>,
    review_artifact_id: Option<Uuid>,
    calibration_candidate_id: Option<Uuid>,
    reason: String,
    actor: String,
    receipt_id: Uuid,
    ledger_sequence: i64,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CanaryControlBody {
    action: String,
    reason: String,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    max_score_gap: Option<i64>,
    #[serde(default)]
    blast_radius_bps: Option<i16>,
    #[serde(default)]
    approval_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    review_artifact_id: Option<Uuid>,
    #[serde(default)]
    calibration_candidate_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CanarySelectionMetadata {
    pub control_id: Uuid,
    pub requested_task_id: Uuid,
    pub chosen_task_id: Uuid,
    pub assignment_mode: &'static str,
    pub score_gap: i64,
    pub selection_count_after: i64,
    pub canary_count_after: i64,
    pub blast_radius_bps: i16,
    pub risk_stratum: &'static str,
}

pub(crate) struct CanaryPlan {
    pub chosen_task_id: Uuid,
    pub slate_context_digest: String,
    pub assignment: EffectiveExplorationAssignment,
    pub metadata: CanarySelectionMetadata,
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":message.into()})),
    )
}

async fn lock_control_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    super::promotion::lock_exploration_controls_tx(tx, company_id).await?;
    Ok(())
}

async fn latest_control_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Option<CanaryControlRow>, sqlx::Error> {
    sqlx::query_as::<_, CanaryControlRow>(
        r#"SELECT id,company_id,policy_version,action,supersedes_id,max_score_gap,
                  blast_radius_bps,approval_expires_at,review_artifact_id,
                  calibration_candidate_id,reason,actor,receipt_id,ledger_sequence,
                  created_at
             FROM company_flywheel_exploration_canary_controls
            WHERE company_id=$1 AND policy_version=$2
            ORDER BY ledger_sequence DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(CANARY_POLICY_VERSION)
    .fetch_optional(&mut **tx)
    .await
}

fn component<'a>(
    candidate: &'a FlywheelRecommendation,
    name: &str,
) -> Option<&'a super::ScoreComponent> {
    candidate
        .score_components
        .iter()
        .find(|component| component.name == name)
}

fn component_limit(component: &super::ScoreComponent) -> Option<i64> {
    component
        .detail
        .split(';')
        .map(str::trim)
        .find_map(|field| field.strip_prefix("limit="))?
        .parse()
        .ok()
}

fn has_capacity_headroom(candidate: &FlywheelRecommendation) -> bool {
    component(candidate, "company_capacity").is_some_and(|value| {
        value.detail.starts_with("status=available;")
            && component_limit(value).is_some_and(|limit| {
                value.value >= 0 && limit > value.value && limit - value.value >= 2
            })
    })
}

fn has_budget_headroom(candidate: &FlywheelRecommendation, name: &str) -> bool {
    component(candidate, name).is_some_and(|value| {
        value.detail.starts_with("status=available;")
            && component_limit(value).is_some_and(|limit| {
                value.value >= 0
                    && limit > value.value
                    && (limit - value.value).saturating_mul(5) >= limit
            })
    })
}

fn pair_is_low_risk(candidates: &[FlywheelRecommendation], max_score_gap: i64) -> bool {
    let Some((first, rest)) = candidates.split_first() else {
        return false;
    };
    let Some(second) = rest.first() else {
        return false;
    };
    (first.score - second.score).abs() <= max_score_gap
        && [first, second].iter().all(|candidate| {
            candidate.required_skills.is_empty()
                && matches!(
                    candidate.bead_evidence.status.as_str(),
                    "current" | "not_linked"
                )
                && component(candidate, "priority").is_some_and(|value| value.value <= 0)
                && component(candidate, "urgency").is_some_and(|value| value.contribution == 0)
                && has_capacity_headroom(candidate)
                && has_budget_headroom(candidate, "company_daily_budget_cents")
                && has_budget_headroom(candidate, "agent_monthly_budget_cents")
        })
}

fn evidence_rate(numerator: i64, denominator: i64) -> f64 {
    if denominator <= 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

async fn pair_has_no_active_external_operation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    first: Uuid,
    second: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT NOT EXISTS (
               SELECT 1 FROM company_bead_outbox_operations operation
                WHERE operation.company_id=$1
                  AND operation.task_id IN ($2,$3)
                  AND operation.operation IN ('claim','close')
                  AND operation.status IN ('prepared','executing','applied','reconciliation_required')
           )"#,
    )
    .bind(company_id)
    .bind(first)
    .bind(second)
    .fetch_one(&mut **tx)
    .await
}

/// Return a live randomized assignment only when every canary gate is true.
/// Any absent, stale, unsafe, or exhausted control resolves to `None`; the
/// caller persists the existing deterministic shadow assignment unchanged.
pub(crate) async fn plan_assignment_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    requested_task_id: Uuid,
    candidates: &[FlywheelRecommendation],
) -> Result<Option<CanaryPlan>, sqlx::Error> {
    lock_control_tx(tx, company_id).await?;
    if !super::promotion::exploration_runtime_allowed_tx(tx, company_id, CANARY_POLICY_VERSION)
        .await?
    {
        return Ok(None);
    }
    let Some(control) = latest_control_tx(tx, company_id).await? else {
        return Ok(None);
    };
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?;
    let decision_time = candidates
        .first()
        .map(|candidate| candidate.evaluated_at)
        .unwrap_or(now);
    let Some(expires_at) = control.approval_expires_at else {
        return Ok(None);
    };
    if control.action != "approve"
        || control.created_at > decision_time
        || expires_at <= now
        || candidates.first().map(|candidate| candidate.task_id) != Some(requested_task_id)
    {
        return Ok(None);
    }
    let max_score_gap = control.max_score_gap.unwrap_or(-1);
    let blast_radius_bps = control.blast_radius_bps.unwrap_or(0);
    if !pair_is_low_risk(candidates, max_score_gap) {
        return Ok(None);
    }
    let first = candidates[0].task_id;
    let second = candidates[1].task_id;
    let mut readiness_pair = candidates[..2]
        .iter()
        .map(|candidate| {
            (
                candidate.task_id,
                candidate
                    .agent_ref
                    .as_deref()
                    .unwrap_or("canary")
                    .to_string(),
            )
        })
        .collect::<Vec<_>>();
    readiness_pair.sort_by_key(|(task_id, _)| *task_id);
    for (task_id, agent_ref) in readiness_pair {
        let readiness = company_os_core::task_admission::check_task_readiness_tx(
            tx, company_id, task_id, &agent_ref,
        )
        .await?;
        if !matches!(
            readiness,
            Ok(company_os_core::task_admission::TaskAdmissionKind::Fresh)
        ) {
            return Ok(None);
        }
    }
    if !pair_has_no_active_external_operation_tx(tx, company_id, first, second).await? {
        return Ok(None);
    }

    let already_today: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM company_flywheel_exploration_decisions decision
                WHERE decision.company_id=$1
                  AND decision.assignment_mode='randomized_canary'
                  AND (decision.decision_time AT TIME ZONE 'UTC')::date=
                      ($2::timestamptz AT TIME ZONE 'UTC')::date
           )"#,
    )
    .bind(company_id)
    .bind(decision_time)
    .fetch_one(&mut **tx)
    .await?;
    if already_today {
        return Ok(None);
    }
    let selection_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1 AND created_at>=$2",
    )
    .bind(company_id)
    .bind(control.created_at)
    .fetch_one(&mut **tx)
    .await?;
    let canary_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_decisions WHERE company_id=$1 AND assignment_mode='randomized_canary' AND created_at>=$2",
    )
    .bind(company_id)
    .bind(control.created_at)
    .fetch_one(&mut **tx)
    .await?;
    let selection_count_after = selection_count + 1;
    let canary_count_after = canary_count + 1;
    if canary_count_after * 10_000 > selection_count_after * i64::from(blast_radius_bps) {
        return Ok(None);
    }

    let Some(slate_context_digest) =
        exploration::canary_slate_context_digest(company_id, candidates)
    else {
        return Ok(None);
    };
    let score_gap = (candidates[0].score - candidates[1].score).abs();
    let policy_body = json!({
        "schema":exploration::EXPLORATION_POLICY_VERSION,
        "feature_schema_version":exploration::FEATURE_SCHEMA_VERSION,
        "action_identity_version":exploration::ACTION_IDENTITY_VERSION,
        "mode":"randomized_canary",
        "canary_policy_version":CANARY_POLICY_VERSION,
        "control_id":control.id,
        "approval_expires_at":expires_at,
        "review_artifact_id":control.review_artifact_id,
        "calibration_candidate_id":control.calibration_candidate_id,
        "max_score_gap":max_score_gap,
        "blast_radius_bps":blast_radius_bps,
        "selection_count_after":selection_count_after,
        "canary_count_after":canary_count_after,
        "daily_company_limit":1,
        "score_gap":score_gap,
        "risk_stratum":CANARY_RISK_STRATUM,
        "slate_context_digest":slate_context_digest,
        "authority":"advisory-selection-only-canonical-recheck-required",
    });
    let policy_hash = exploration::policy_hash(&policy_body);
    let mut seed_bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut seed_bytes);
    let seed = seed_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let draw = exploration::rng_draw_for_canary_evidence(
        company_id,
        candidates,
        &slate_context_digest,
        &policy_hash,
        &seed,
    )
    .ok_or_else(|| sqlx::Error::Protocol("canary RNG binding is invalid".into()))?;
    let chosen_index = exploration::canary_index_for_draw(&draw)
        .ok_or_else(|| sqlx::Error::Protocol("canary RNG draw is not canonical".into()))?;
    let chosen_task_id = candidates[chosen_index].task_id;
    let propensities = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| EffectivePropensity {
            task_id: candidate.task_id,
            rank: (index + 1) as i16,
            probability: match index {
                0 => "0.900000000000000000",
                1 => "0.100000000000000000",
                _ => "0.000000000000000000",
            }
            .into(),
            selected: index == chosen_index,
        })
        .collect();
    Ok(Some(CanaryPlan {
        chosen_task_id,
        slate_context_digest: slate_context_digest.clone(),
        assignment: EffectiveExplorationAssignment {
            policy_version: exploration::EXPLORATION_POLICY_VERSION.into(),
            feature_schema_version: exploration::FEATURE_SCHEMA_VERSION.into(),
            action_identity_version: exploration::ACTION_IDENTITY_VERSION.into(),
            policy_snapshot: policy_body,
            policy_hash,
            assignment_mode: "randomized_canary".into(),
            fallback_reason: None,
            rng_algorithm: Some(CANARY_RNG_ALGORITHM.into()),
            rng_seed: Some(seed),
            rng_draw: Some(draw),
            expires_at,
            operator_response: "approved".into(),
            propensities,
        },
        metadata: CanarySelectionMetadata {
            control_id: control.id,
            requested_task_id,
            chosen_task_id,
            assignment_mode: "randomized_canary",
            score_gap,
            selection_count_after,
            canary_count_after,
            blast_radius_bps,
            risk_stratum: CANARY_RISK_STRATUM,
        },
    }))
}

async fn require_admin_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, String), ApiError> {
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    if auth
        .as_ref()
        .and_then(|value| value.get("auth_mode"))
        .and_then(Value::as_str)
        != Some("principal_token")
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"an authenticated owner or admin token is required"})),
        ));
    }
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("verify canary administrator", error))?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"owner or admin authority required for exploration canary control",
                "code":"owner_admin_authority_required",
                "verified_actor":actor,
            })),
        ));
    }
    let token = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"an authenticated owner or admin token is required"})),
            )
        })?;
    Ok((actor, token.to_string()))
}

async fn mutate_control(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CanaryControlBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let action = body.action.trim();
    let reason = body.reason.trim();
    if !matches!(action, "approve" | "revoke") {
        return Err(bad_request("action must be approve or revoke"));
    }
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(bad_request("reason must contain 1 to 500 characters"));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin canary control", error))?;
    // zwzy D1 (admin-only class): canonical authority lock inside the handler's
    // own tenant transaction, before the admin revalidation.
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let admin = require_admin_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
    )
    .await;
    let (_actor, principal_token) = match admin {
        Ok(admin) => admin,
        Err(refusal) if refusal.0 == StatusCode::FORBIDDEN => {
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %error, "canary authority refusal rollback failed");
            }
            let actor = refusal.1 .0["verified_actor"].as_str().unwrap_or("unknown");
            super::super::http_worker::record_governance_refusal(
                &st,
                company_id,
                actor,
                "flywheel_canary_control_refused",
                "company",
                company_id.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
        Err(refusal) => return Err(refusal),
    };
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("read canary control ledger clock", error))?;
    let (
        max_score_gap,
        blast_radius_bps,
        approval_expires_at,
        review_artifact_id,
        calibration_candidate_id,
    ) = if action == "approve" {
        let gap = body
            .max_score_gap
            .ok_or_else(|| bad_request("max_score_gap is required"))?;
        let bps = body
            .blast_radius_bps
            .ok_or_else(|| bad_request("blast_radius_bps is required"))?;
        let expiry = body
            .approval_expires_at
            .ok_or_else(|| bad_request("approval_expires_at is required"))?;
        if !(0..=100).contains(&gap) {
            return Err(bad_request("max_score_gap must be between 0 and 100"));
        }
        if !(100..=500).contains(&bps) {
            return Err(bad_request("blast_radius_bps must be between 100 and 500"));
        }
        if expiry <= now || expiry > now + Duration::days(MAX_APPROVAL_LIFETIME_DAYS) {
            return Err(bad_request("approval must expire within seven days"));
        }
        let review_artifact_id = body
            .review_artifact_id
            .ok_or_else(|| bad_request("review_artifact_id is required"))?;
        let calibration_candidate_id = body
            .calibration_candidate_id
            .ok_or_else(|| bad_request("calibration_candidate_id is required"))?;
        (
            Some(gap),
            Some(bps),
            Some(expiry),
            Some(review_artifact_id),
            Some(calibration_candidate_id),
        )
    } else {
        if body.review_artifact_id.is_some() || body.calibration_candidate_id.is_some() {
            return Err(bad_request(
                "revocation cannot carry review or calibration readiness",
            ));
        }
        (None, None, None, None, None)
    };
    let row = sqlx::query_as::<_, CanaryControlRow>(
        r#"SELECT id,company_id,policy_version,action,supersedes_id,max_score_gap,
                  blast_radius_bps,approval_expires_at,review_artifact_id,
                  calibration_candidate_id,reason,actor,receipt_id,ledger_sequence,
                  created_at
             FROM company_apply_flywheel_canary_control(
                 $1,$2,$3,$4,$5,$6,$7,$8,$9
             )"#,
    )
    .bind(company_id)
    .bind(principal_token)
    .bind(action)
    .bind(reason)
    .bind(max_score_gap)
    .bind(blast_radius_bps)
    .bind(approval_expires_at)
    .bind(review_artifact_id)
    .bind(calibration_candidate_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("apply authenticated canary control", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit canary control", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema":"hsm.flywheel.near-tie-canary-control.v1",
            "control":row,
            "effective":action=="approve",
            "randomizationActivated":action=="approve",
            "activationNote":if action=="approve" {
                "approval is active immediately for otherwise eligible assignments; daily and blast-radius gates remain mandatory"
            } else {
                "revocation is committed under the same company-policy lock used by selection; subsequent assignments are deterministic"
            },
        })),
    ))
}

async fn control_status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin canary status", error))?;
    let control = latest_control_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("load canary status", error))?;
    let window_started_at = control.as_ref().map(|row| row.created_at);
    let (
        lifetime_selection_count,
        lifetime_canary_count,
        lifetime_complete_count,
        lifetime_mature_count,
        selection_count,
        canary_count,
        complete_count,
        mature_count,
        now,
    ): (i64, i64, i64, i64, i64, i64, i64, i64, DateTime<Utc>) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1),
             (SELECT count(*) FROM company_flywheel_exploration_decisions
               WHERE company_id=$1 AND assignment_mode='randomized_canary'),
             (SELECT count(*)
                FROM company_flywheel_exploration_decisions decision
               WHERE decision.company_id=$1
                 AND decision.assignment_mode='randomized_canary'
                 AND (SELECT count(*)
                        FROM company_flywheel_exploration_propensities propensity
                       WHERE propensity.company_id=decision.company_id
                         AND propensity.exploration_decision_id=decision.id)
                     = decision.returned_candidate_count),
             (SELECT count(*)
                FROM company_flywheel_exploration_outcomes($1,clock_timestamp()) outcome
                JOIN company_flywheel_exploration_decisions decision
                  ON decision.company_id=$1
                 AND decision.id=outcome.exploration_decision_id
               WHERE decision.assignment_mode='randomized_canary'
                 AND outcome.scorable AND NOT outcome.censored),
             (SELECT count(*) FROM company_flywheel_selection_decisions
               WHERE company_id=$1 AND $2::timestamptz IS NOT NULL AND created_at>=$2),
             (SELECT count(*) FROM company_flywheel_exploration_decisions
               WHERE company_id=$1 AND assignment_mode='randomized_canary'
                 AND $2::timestamptz IS NOT NULL AND created_at>=$2),
             (SELECT count(*)
                FROM company_flywheel_exploration_decisions decision
               WHERE decision.company_id=$1
                 AND decision.assignment_mode='randomized_canary'
                 AND $2::timestamptz IS NOT NULL AND decision.created_at>=$2
                 AND (SELECT count(*)
                        FROM company_flywheel_exploration_propensities propensity
                       WHERE propensity.company_id=decision.company_id
                         AND propensity.exploration_decision_id=decision.id)
                     = decision.returned_candidate_count),
             (SELECT count(*)
                FROM company_flywheel_exploration_outcomes($1,clock_timestamp()) outcome
                JOIN company_flywheel_exploration_decisions decision
                  ON decision.company_id=$1
                 AND decision.id=outcome.exploration_decision_id
               WHERE decision.assignment_mode='randomized_canary'
                 AND $2::timestamptz IS NOT NULL AND decision.created_at>=$2
                 AND outcome.scorable AND NOT outcome.censored),
             clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(window_started_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("load canary guardrails", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit canary status", error))?;
    let effective = control.as_ref().is_some_and(|row| {
        row.action == "approve" && row.approval_expires_at.is_some_and(|expiry| expiry > now)
    });
    Ok(Json(json!({
        "schema":"hsm.flywheel.near-tie-canary-status.v1",
        "companyId":company_id,
        "defaultOff":control.is_none(),
        "effective":effective,
        "control":control,
        "guardrails":{
            "windowStartedAt":window_started_at,
            "selectionCount":selection_count,
            "canaryCount":canary_count,
            "completeIntegrityCanaryCount":complete_count,
            "matureCanaryCount":mature_count,
            "integrityRate":evidence_rate(complete_count, canary_count),
            "maturityRate":evidence_rate(mature_count, canary_count),
            "realizedBlastRadius":if selection_count==0 { 0.0 } else { canary_count as f64/selection_count as f64 },
            "lifetimeSelectionCount":lifetime_selection_count,
            "lifetimeCanaryCount":lifetime_canary_count,
            "lifetimeCompleteIntegrityCanaryCount":lifetime_complete_count,
            "lifetimeMatureCanaryCount":lifetime_mature_count,
            "dailyCompanyLimit":1,
            "propensities":{"rank1":0.9,"rank2":0.1},
            "riskStratum":CANARY_RISK_STRATUM,
            "canonicalAuthorityRecheckRequired":true,
        }
    })))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/flywheel/exploration-canary",
        get(control_status).post(mutate_control),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::flywheel_selector::{
        BeadEvidenceProjection, ScoreComponent, SELECTOR_VERSION,
    };

    fn component(
        name: &'static str,
        value: i64,
        contribution: i64,
        detail: &str,
    ) -> ScoreComponent {
        ScoreComponent {
            name,
            value,
            contribution,
            detail: detail.into(),
        }
    }

    fn low_risk_candidate(score: i64) -> FlywheelRecommendation {
        FlywheelRecommendation {
            task_id: Uuid::new_v4(),
            title: "bounded canary candidate".into(),
            agent_ref: None,
            score,
            score_components: vec![
                component("priority", 0, 0, "task priority × 10"),
                component("urgency", 0, 0, "overdue/near-due deadline tier"),
                component(
                    "company_capacity",
                    0,
                    0,
                    "status=available; active=0; limit=4",
                ),
                component(
                    "company_daily_budget_cents",
                    0,
                    0,
                    "status=available; used=0; limit=10000",
                ),
                component(
                    "agent_monthly_budget_cents",
                    0,
                    0,
                    "status=available; used=0; limit=10000",
                ),
            ],
            required_skills: vec![],
            matched_skills: vec![],
            capability_fit: "not_required".into(),
            bead_evidence: BeadEvidenceProjection {
                status: "not_linked".into(),
                bead_id: None,
                snapshot_digest: None,
                captured_at: None,
                expires_at: None,
                source_revision: None,
                gate_summary: None,
                capacity_summary: None,
            },
            advisory_context_digest: None,
            advisory_context: None,
            selector_version: SELECTOR_VERSION,
            evaluated_at: Utc::now(),
            advisory_only: true,
            canary: None,
        }
    }

    #[test]
    fn canary_pair_requires_near_tie_and_every_low_risk_guardrail() {
        let first = low_risk_candidate(10);
        let second = low_risk_candidate(9);
        assert!(pair_is_low_risk(&[first.clone(), second.clone()], 1));
        assert!(!pair_is_low_risk(&[first.clone(), second.clone()], 0));

        let mut urgent = second.clone();
        urgent
            .score_components
            .iter_mut()
            .find(|component| component.name == "urgency")
            .unwrap()
            .contribution = 25;
        assert!(!pair_is_low_risk(&[first.clone(), urgent], 100));

        let mut capability_bearing = second.clone();
        capability_bearing.required_skills.push("rust".into());
        assert!(!pair_is_low_risk(&[first.clone(), capability_bearing], 100));

        let mut budget_edge = second.clone();
        budget_edge
            .score_components
            .iter_mut()
            .find(|component| component.name == "company_daily_budget_cents")
            .unwrap()
            .detail = "status=not_configured; used=0; limit=unavailable".into();
        assert!(!pair_is_low_risk(&[first.clone(), budget_edge], 100));

        let mut capacity_edge = second.clone();
        capacity_edge
            .score_components
            .iter_mut()
            .find(|component| component.name == "company_capacity")
            .unwrap()
            .value = 3;
        capacity_edge
            .score_components
            .iter_mut()
            .find(|component| component.name == "company_capacity")
            .unwrap()
            .detail = "status=available; active=3; limit=4".into();
        assert!(!pair_is_low_risk(&[first.clone(), capacity_edge], 100));

        let mut narrow_budget = second.clone();
        narrow_budget
            .score_components
            .iter_mut()
            .find(|component| component.name == "agent_monthly_budget_cents")
            .unwrap()
            .value = 9_000;
        narrow_budget
            .score_components
            .iter_mut()
            .find(|component| component.name == "agent_monthly_budget_cents")
            .unwrap()
            .detail = "status=available; used=9000; limit=10000".into();
        assert!(!pair_is_low_risk(&[first.clone(), narrow_budget], 100));

        let mut stale = second;
        stale.bead_evidence.status = "stale".into();
        assert!(!pair_is_low_risk(&[first, stale], 100));
    }

    #[test]
    fn evidence_rate_is_zero_without_observations() {
        assert_eq!(evidence_rate(0, 0), 0.0);
        assert_eq!(evidence_rate(4, -1), 0.0);
        assert!((evidence_rate(19, 20) - 0.95).abs() < f64::EPSILON);
    }
}
