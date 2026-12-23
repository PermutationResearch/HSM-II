//! Model governance: the swap-parity gate (Choice) and cost-aware model
//! selection (Cost).
//!
//! Both features hang off one thing the company owns: its **eval scores** — its
//! definition of "good". That makes the two compose:
//!
//! - **Cost** — `recommend_cost_effective_model` picks the cheapest model that
//!   still clears the company's eval quality floor (models with no eval evidence
//!   are ineligible — you cannot auto-route to a model you have not measured).
//! - **Choice** — `adopt` runs that candidate through `evaluate_swap_parity`
//!   against the incumbent and **blocks adoption on regression** (or on missing
//!   evidence — fail-closed). The adopted model is recorded in
//!   `company_active_model`, a ledger row that is model-independent: the
//!   company's "veteran" capability (evals, skills, memory) survives any swap.
//!
//! The eval scores themselves come from `company_eval_runs` (attributed to a
//! `model_id`), produced by the external eval-pack harness or by the bounded
//! in-process `parity_probe` below. No model weights are trained anywhere.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::quality_ratchet;
use super::{bad_request, db_err, no_db, verify_company};

pub(crate) mod transport;

/// Default max eval-score regression a candidate may show vs the incumbent
/// before adoption is blocked. Env-tunable per deploy.
pub(crate) fn parity_tolerance() -> f64 {
    std::env::var("HSM_MODEL_PARITY_TOLERANCE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: f64| v.clamp(0.0, 1.0))
        .unwrap_or(0.05)
}

/// Blended $/Mtok used to rank models. Agent workloads are output-heavy, so
/// completion price is weighted 3:1 over prompt price.
fn blended_cost(input_per_mtok: f64, output_per_mtok: f64) -> f64 {
    (input_per_mtok + 3.0 * output_per_mtok) / 4.0
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/models/active",
            get(get_active_model),
        )
        .route(
            "/api/company/companies/:company_id/models/adopt",
            post(adopt_model),
        )
        .route(
            "/api/company/companies/:company_id/models/parity",
            get(list_parity_verdicts),
        )
        .route(
            "/api/company/companies/:company_id/models/parity-check",
            post(parity_check),
        )
        .route(
            "/api/company/companies/:company_id/models/parity-probe",
            post(parity_probe),
        )
        .route(
            "/api/company/companies/:company_id/models/recommend-cost-effective",
            get(recommend_cost_effective),
        )
}

// ── Eval-score helpers ────────────────────────────────────────────────────────

/// The latest eval run that counts as evidence for one model: its quality
/// score and, when the harness recorded one, its error rate (tasks that
/// crashed, failed to parse, or never finished) from that same run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ModelEvidence {
    pub(crate) mean_score: f64,
    pub(crate) error_rate: Option<f64>,
}

/// Most recent eval evidence attributed to `model_id` for this company, if any.
pub(crate) async fn latest_model_evidence_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    model_id: &str,
) -> Result<Option<ModelEvidence>, sqlx::Error> {
    let row = sqlx::query_as::<_, (Option<f64>, Option<f64>)>(
        // Evidence only counts on the CURRENT dataset (never compare across
        // instruments): a run pinned to an edited-away pack set is stale, and
        // legacy rows with a NULL pin never match. Fail-closed — the parity
        // probe regenerates fresh evidence cheaply.
        //
        // The same invariant holds on the model axis: a row only counts when a
        // governed authority named model_id (model_source is CHECK-constrained
        // to governed discriminants; NULL means unattributed). A host-chosen
        // model therefore cannot become eval evidence.
        r#"SELECT mean_score::float8, error_rate::float8 FROM company_eval_runs
           WHERE company_id = $1 AND model_id = $2 AND mean_score IS NOT NULL
             AND dataset_content_hash = company_eval_dataset_content_hash($1)
             AND model_source IS NOT NULL
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(model_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.and_then(|(mean_score, error_rate)| {
        mean_score.map(|mean_score| ModelEvidence {
            mean_score,
            error_rate,
        })
    }))
}

/// Most recent eval mean-score attributed to `model_id` for this company, if any.
/// This is the quality signal both features read.
/// Transaction-bound core of `latest_model_score`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `latest_model_score` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn latest_model_score_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    model_id: &str,
) -> Result<Option<f64>, sqlx::Error> {
    Ok(latest_model_evidence_tx(tx, company_id, model_id)
        .await?
        .map(|evidence| evidence.mean_score))
}

pub async fn latest_model_score(
    pool: &PgPool,
    company_id: Uuid,
    model_id: &str,
) -> Result<Option<f64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let score = latest_model_score_tx(&mut tx, company_id, model_id).await?;
    tx.commit().await?;
    Ok(score)
}

/// The company's currently-adopted model, if one has been adopted through the
/// parity gate. This is the runtime resolution point (Choice): worker dispatch
/// can route runs to this model.
pub async fn resolve_runtime_model(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "SELECT model_id FROM company_active_model WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

// ── Swap-parity gate (Choice) ─────────────────────────────────────────────────

pub(crate) struct ParityVerdict {
    pub(crate) verdict_id: Uuid,
    pub(crate) blocked: bool,
    pub(crate) candidate_score: Option<f64>,
    pub(crate) baseline_score: Option<f64>,
    pub(crate) reason: String,
    /// Blended price of candidate vs baseline from `model_pricing`. Recorded,
    /// never gating: spend caps and the degradation ladder in
    /// `spend_projection` bound what a pricier model can cost.
    pub(crate) cost: Value,
}

/// An error-rate regression beyond `tolerance`, when both runs recorded one.
/// A model can score well on the tasks it finishes while failing more of
/// them outright (unparseable output, malformed tool calls), and the mean
/// score alone does not show that.
fn error_rate_regression(
    candidate: Option<ModelEvidence>,
    baseline: Option<ModelEvidence>,
    tolerance: f64,
) -> Option<String> {
    let candidate_rate = candidate?.error_rate?;
    let baseline_rate = baseline?.error_rate?;
    (candidate_rate > baseline_rate + tolerance).then(|| {
        format!(
            "candidate fails more eval tasks: error rate {candidate_rate:.3} > baseline {baseline_rate:.3} + tolerance {tolerance:.3}"
        )
    })
}

/// Blended cost per million tokens for each side, from `model_pricing`.
async fn parity_cost_evidence_tx(
    tx: &mut Transaction<'_, Postgres>,
    candidate: &str,
    baseline: Option<&str>,
) -> Result<Value, sqlx::Error> {
    async fn blended(
        tx: &mut Transaction<'_, Postgres>,
        model_id: &str,
    ) -> Result<Option<f64>, sqlx::Error> {
        let price = sqlx::query_as::<_, (f64, f64)>(
            r#"SELECT input_cost_per_mtok::float8, output_cost_per_mtok::float8
               FROM model_pricing WHERE model_id = $1"#,
        )
        .bind(model_id)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(price.map(|(input, output)| blended_cost(input, output)))
    }
    let candidate_cost = blended(&mut *tx, candidate).await?;
    let baseline_cost = match baseline {
        Some(b) if !b.is_empty() => blended(&mut *tx, b).await?,
        _ => None,
    };
    let ratio = match (candidate_cost, baseline_cost) {
        (Some(c), Some(b)) if b > 0.0 => Some(c / b),
        _ => None,
    };
    Ok(json!({
        "candidate_blended_cost_per_mtok": candidate_cost,
        "baseline_blended_cost_per_mtok": baseline_cost,
        "candidate_to_baseline_cost_ratio": ratio,
    }))
}

/// Evaluate whether adopting `candidate` regresses the company's evals vs
/// `baseline`, persist the verdict + a `system`-origin governance receipt, and
/// return it. Fail-closed: a candidate with no eval evidence is blocked.
///
/// Two comparisons, not one. The parity check against `baseline` is relative
/// and the baseline moves: each adoption writes the candidate in as the next
/// incumbent, so N adoptions each landing inside `tolerance` walk the bar down
/// by up to N*`tolerance` with every hop recording `blocked: false`. The
/// ratchet check is absolute — `tolerance` against the best score this company
/// has ever demonstrated on the current instrument — so the allowance is spent
/// once rather than once per hop. A candidate must satisfy both.
/// Transaction-bound core of `evaluate_swap_parity`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `evaluate_swap_parity` remains a pool
/// wrapper so every existing caller is unchanged.
pub(crate) async fn evaluate_swap_parity_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    candidate: &str,
    baseline: Option<&str>,
    tolerance: f64,
) -> Result<ParityVerdict, sqlx::Error> {
    let candidate_evidence = latest_model_evidence_tx(&mut *tx, company_id, candidate).await?;
    let baseline_evidence = match baseline {
        Some(b) if !b.is_empty() => latest_model_evidence_tx(&mut *tx, company_id, b).await?,
        _ => None,
    };
    let candidate_score = candidate_evidence.map(|e| e.mean_score);
    let baseline_score = baseline_evidence.map(|e| e.mean_score);
    let error_regression = error_rate_regression(candidate_evidence, baseline_evidence, tolerance);
    let cost = parity_cost_evidence_tx(&mut *tx, candidate, baseline).await?;

    // Both scores are measured evidence about the current instrument, so they
    // are recorded BEFORE the candidate is judged against the bound. Order
    // matters: judging first would mean that on a freshly-edited eval pack the
    // very first candidate is refused for lacking a bound it is itself about to
    // establish — and would then pass on a second identical call. `observe_tx`
    // has no downward path, so recording first can only ever raise the bar the
    // candidate must clear, never lower it.
    let instrument = quality_ratchet::instrument_for_tx(
        &mut *tx,
        company_id,
        quality_ratchet::METRIC_MEAN_SCORE,
    )
    .await?;
    for (model_id, score) in [
        (Some(candidate), candidate_score),
        (baseline, baseline_score),
    ] {
        if let (Some(model_id), Some(score)) = (model_id, score) {
            quality_ratchet::observe_tx(
                &mut *tx,
                company_id,
                quality_ratchet::METRIC_MEAN_SCORE,
                "",
                &instrument,
                true,
                score,
                None,
                json!({ "source": "model_parity", "model_id": model_id }),
            )
            .await?;
        }
    }

    // Absolute check: does the candidate still clear the company's high-water
    // mark, less one tolerance? Evaluated for every candidate that has a score,
    // independently of whether a baseline model exists to compare against.
    let ratchet = match candidate_score {
        Some(c) => Some(
            quality_ratchet::evaluate_tx(
                &mut *tx,
                company_id,
                quality_ratchet::METRIC_MEAN_SCORE,
                "",
                &instrument,
                true,
                c,
                tolerance,
            )
            .await?,
        ),
        None => None,
    };

    let (blocked, reason) = match (candidate_score, baseline_score) {
        (None, _) => (
            true,
            format!(
                "candidate '{candidate}' has no eval evidence on the current dataset — run a parity probe or eval pack before adopting"
            ),
        ),
        (Some(c), Some(b)) if c < b - tolerance => (
            true,
            format!(
                "candidate regresses evals: {c:.3} < baseline {b:.3} - tolerance {tolerance:.3}"
            ),
        ),
        _ if error_regression.is_some() => (true, error_regression.clone().unwrap_or_default()),
        // Parity held against the (moving) incumbent — now the absolute one.
        _ => match ratchet.as_ref() {
            Some(verdict) if !verdict.passes() => (
                true,
                format!(
                    "candidate clears parity but not the quality ratchet: {}",
                    verdict
                        .refusal_reason()
                        .unwrap_or_else(|| "below the demonstrated floor".to_string())
                ),
            ),
            _ => match (candidate_score, baseline_score) {
                (Some(c), Some(b)) => (
                    false,
                    format!(
                        "candidate {c:.3} within tolerance of baseline {b:.3} and clears the quality ratchet"
                    ),
                ),
                (Some(c), None) => (
                    false,
                    format!(
                        "candidate {c:.3} has eval evidence and clears the quality ratchet; no baseline to regress against"
                    ),
                ),
                _ => (true, "candidate has no eval evidence".to_string()),
            },
        },
    };

    let verdict_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO model_parity_verdicts
           (company_id, candidate_model, baseline_model, candidate_score, baseline_score, tolerance, blocked, reason)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id"#,
    )
    .bind(company_id)
    .bind(candidate)
    .bind(baseline)
    .bind(candidate_score)
    .bind(baseline_score)
    .bind(tolerance)
    .bind(blocked)
    .bind(&reason)
    .fetch_one(&mut **tx)
    .await?;

    // Trusted internal writer → origin='system' explicitly.
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'model_governance', 'model_parity_evaluated', 'model', $2, $3, $4, 'system')"#,
    )
    .bind(company_id)
    .bind(candidate)
    .bind(SqlxJson(json!({
        "verdict_id": verdict_id,
        "candidate_model": candidate,
        "baseline_model": baseline,
        "candidate_score": candidate_score,
        "baseline_score": baseline_score,
        "tolerance": tolerance,
        "blocked": blocked,
        "reason": reason,
        "quality_ratchet": ratchet.as_ref().map(|v| v.as_evidence()),
        "candidate_error_rate": candidate_evidence.and_then(|e| e.error_rate),
        "baseline_error_rate": baseline_evidence.and_then(|e| e.error_rate),
        "cost": cost,
    })))
    .bind(if blocked { "warn" } else { "info" })
    .execute(&mut **tx)
    .await?;

    Ok(ParityVerdict {
        verdict_id,
        blocked,
        candidate_score,
        baseline_score,
        reason,
        cost,
    })
}

/// Pool-based wrapper retained for callers that own no transaction, including this module's
/// tests. Handler-owned routes use `evaluate_swap_parity_tx` on their own transaction.
#[cfg_attr(not(test), allow(dead_code))]
async fn evaluate_swap_parity(
    pool: &PgPool,
    company_id: Uuid,
    candidate: &str,
    baseline: Option<&str>,
    tolerance: f64,
) -> Result<ParityVerdict, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let verdict =
        evaluate_swap_parity_tx(&mut tx, company_id, candidate, baseline, tolerance).await?;
    tx.commit().await?;
    Ok(verdict)
}

#[derive(Deserialize)]
struct AdoptBody {
    model_id: String,
    #[serde(default)]
    baseline_model: Option<String>,
    #[serde(default)]
    adopted_by: Option<String>,
    #[serde(default)]
    force: Option<bool>,
}

/// Adopt a model for the company — gated on swap-parity. Blocks on regression or
/// missing eval evidence unless `force` is set (which is recorded).
async fn adopt_model(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AdoptBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let candidate = body.model_id.trim();
    if candidate.is_empty() {
        return Err(bad_request("model_id required"));
    }

    // Baseline defaults to the current active model.
    let baseline = match body.baseline_model.as_deref().map(str::trim) {
        Some(b) if !b.is_empty() => Some(b.to_string()),
        _ => resolve_runtime_model(pool, company_id)
            .await
            .map_err(|e| db_err("model_governance.baseline", e))?,
    };

    let tolerance = parity_tolerance();
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    // The admitted principal is the adopter of record. The body's
    // `adopted_by` used to be written verbatim, which let any admitted caller
    // sign the adoption receipt with someone else's name.
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    if let Some(claimed) = body
        .adopted_by
        .as_deref()
        .map(str::trim)
        .filter(|claimed| !claimed.is_empty() && *claimed != "operator")
    {
        if claimed != actor {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "adopted_by does not match the authenticated principal",
                    "authenticated_principal": &actor,
                })),
            ));
        }
    }
    let verdict = evaluate_swap_parity_tx(
        &mut tx,
        company_id,
        candidate,
        baseline.as_deref(),
        tolerance,
    )
    .await
    .map_err(|e| db_err("model_governance.parity", e))?;

    let force = body.force.unwrap_or(false);
    // `force` overrides both the kill-criteria breach and the parity gate; that
    // is a governance decision, so only an owner/admin principal may take it
    // (same bar as a forced self-improvement apply).
    if force {
        let is_admin: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM company_agents
                 WHERE company_id=$1 AND name=$2 AND status='active'
                   AND lower(role) IN ('owner','admin') AND adapter_type IS NULL
               )"#,
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("model_governance.force_role", e))?;
        if !is_admin {
            let refusal = (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "force adoption requires an authenticated owner/admin principal",
                    "code": "owner_admin_authority_required",
                    "authenticated_principal": &actor,
                })),
            );
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %error, "force model adoption refusal rollback failed");
            }
            super::http_worker::record_governance_refusal(
                &st,
                company_id,
                &actor,
                "model_force_adoption_refused",
                "company_model",
                candidate.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
    }

    // A firing kill criterion is the company's own pre-registered statement
    // that quality is already unacceptable. Swapping the model underneath a
    // breach changes what produced the evidence while the breach is unresolved,
    // and the next comparison is then made against a worse instrument-state.
    let firing = super::eval_packs::evaluate_and_list_firing_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("model_governance.kill_criteria", e))?;
    if !firing.is_empty() && !force {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "adoption blocked: kill criteria firing",
                "firing_criteria": firing,
                "candidate_model": candidate,
                "override": "resolve the breach, or resubmit with force=true to adopt anyway (recorded)",
            })),
        ));
    }

    if verdict.blocked && !force {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "adoption blocked by swap-parity gate",
                "verdict_id": verdict.verdict_id,
                "candidate_model": candidate,
                "baseline_model": baseline,
                "candidate_score": verdict.candidate_score,
                "baseline_score": verdict.baseline_score,
                "reason": verdict.reason,
                "cost": verdict.cost,
                "override": "resubmit with force=true to adopt anyway (recorded)",
            })),
        ));
    }

    let adopted_by = actor.as_str();
    let binding = super::host_model_binding::HostModelBinding::company_adopted_fallback(candidate)
        .map_err(|message| bad_request(&message))?;
    let transport = transport::snapshot(&binding).map_err(|message| bad_request(&message))?;
    sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE model_parity_verdicts SET adopted_transport=$3
           WHERE company_id=$1 AND id=$2 AND adopted_transport IS NULL RETURNING id"#,
    )
    .bind(company_id)
    .bind(verdict.verdict_id)
    .bind(SqlxJson(&transport))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("model_governance.pin_transport", e))?;
    sqlx::query(
        r#"INSERT INTO company_active_model
           (company_id, model_id, adopted_by, parity_verdict_id, forced)
           VALUES ($1,$2,$3,$4,$5)
           ON CONFLICT (company_id) DO UPDATE
           SET model_id = EXCLUDED.model_id,
               adopted_by = EXCLUDED.adopted_by,
               adopted_at = now(),
               parity_verdict_id = EXCLUDED.parity_verdict_id,
               forced = EXCLUDED.forced"#,
    )
    .bind(company_id)
    .bind(candidate)
    .bind(adopted_by)
    .bind(verdict.verdict_id)
    .bind(force)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("model_governance.adopt", e))?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'model_adopted', 'model', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(adopted_by)
    .bind(candidate)
    .bind(SqlxJson(json!({
        "model_id": candidate,
        "adopted_transport": transport,
        "baseline_model": baseline,
        "parity_verdict_id": verdict.verdict_id,
        "forced": force,
        "candidate_score": verdict.candidate_score,
        // A forced adoption over a blocked verdict or a firing criterion is
        // the one path that can still move the standard down. It is named
        // here so the drift is attributable rather than reconstructed later.
        "overridden_gates": {
            "parity_blocked": verdict.blocked,
            "firing_criteria": firing,
        },
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("model_governance.adopt_receipt", e))?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.model_governance.adopt.v1",
        "company_id": company_id,
        "active_model": candidate,
        "host_model_binding": binding,
        "baseline_model": baseline,
        "parity_verdict_id": verdict.verdict_id,
        "blocked": verdict.blocked,
        "forced": force,
        "reason": verdict.reason,
        "cost": verdict.cost,
    })))
}

async fn get_active_model(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let row = transport::load(pool, company_id)
        .await
        .map_err(|e| db_err("model_governance.active", e))?;
    Ok(Json(match row {
        Some(active) => {
            let binding = active.binding().map_err(|message| {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "model_transport_changed", "message": message,
                    })),
                )
            })?;
            json!({
                "active_model": active.model_id, "adopted_by": active.adopted_by,
                "forced": active.forced, "host_model_binding": binding,
            })
        }
        None => json!({ "active_model": Value::Null }),
    }))
}

#[derive(Deserialize)]
struct ParityCheckBody {
    candidate_model: String,
    #[serde(default)]
    baseline_model: Option<String>,
}

async fn parity_check(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ParityCheckBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let candidate = body.candidate_model.trim();
    if candidate.is_empty() {
        return Err(bad_request("candidate_model required"));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("model_governance.parity_check", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let verdict = evaluate_swap_parity_tx(
        &mut tx,
        company_id,
        candidate,
        body.baseline_model.as_deref(),
        parity_tolerance(),
    )
    .await
    .map_err(|e| db_err("model_governance.parity_check", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("model_governance.parity_check", e))?;
    Ok(Json(json!({
        "verdict_id": verdict.verdict_id,
        "candidate_model": candidate,
        "candidate_score": verdict.candidate_score,
        "baseline_score": verdict.baseline_score,
        "blocked": verdict.blocked,
        "reason": verdict.reason,
        "cost": verdict.cost,
    })))
}

async fn list_parity_verdicts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<String>,
            Option<f64>,
            Option<f64>,
            bool,
            String,
            String,
        ),
    >(
        r#"SELECT id, candidate_model, baseline_model, candidate_score, baseline_score,
                  blocked, reason, created_at::text
           FROM model_parity_verdicts WHERE company_id = $1
           ORDER BY created_at DESC LIMIT 50"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("model_governance.list_parity", e))?;
    let verdicts: Vec<Value> = rows
        .into_iter()
        .map(|(id, cand, base, cs, bs, blocked, reason, at)| {
            json!({
                "id": id, "candidate_model": cand, "baseline_model": base,
                "candidate_score": cs, "baseline_score": bs,
                "blocked": blocked, "reason": reason, "created_at": at,
            })
        })
        .collect();
    Ok(Json(json!({ "verdicts": verdicts })))
}

// ── Bounded live parity probe (answer_keywords packs) ─────────────────────────

#[derive(Deserialize)]
struct ProbeBody {
    model_id: String,
}

#[path = "model_governance_probe.rs"]
mod probe_measurement;

/// Measure every enabled pack against the explicit candidate. Subscription
/// transports remain unsupported here; host-run receipts are not model evals.
async fn score_model_answer_keyword_packs(
    model_id: &str,
    dataset_hash: String,
    packs: Vec<probe_measurement::Pack>,
) -> Result<probe_measurement::Measurement, &'static str> {
    if !std::env::var("HSM_MODEL_PARITY_PROBE")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
    {
        return Err("probe_disabled");
    }
    let client = crate::llm::LlmClient::new().map_err(|_| "probe_provider_unavailable")?;
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        probe_measurement::measure(model_id, dataset_hash, packs, |prompt| {
            let client = &client;
            async move {
                let completion = client
                    .complete_parity(model_id, &prompt)
                    .await
                    .map_err(|_| "probe_provider_failed")?;
                Ok(probe_measurement::Response {
                    model: completion.response.model,
                    provider: completion.provider_label,
                    answer: completion.response.content,
                })
            }
        }),
    )
    .await
    .map_err(|_| "probe_deadline_exceeded")?
}

async fn parity_probe(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ProbeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let actor = admission.actor.clone();
    let admitted_company = admission.company_id;
    let subject: String = body.model_id.trim().chars().take(256).collect();
    let result = parity_probe_inner(&st, company_id, headers, admission, body).await;
    if let Err((status, body)) = &result {
        // Inner transactions have ended before this choke-boundary append.
        // In particular, authority revocation during inference must be ledgered.
        // Receipt failures cannot replace the original refusal (src/AGENTS.md).
        if admitted_company == company_id {
            super::http_worker::record_governance_refusal(
                &st,
                company_id,
                &actor,
                "model_parity_probe_refused",
                "company_model",
                subject,
                *status,
                &body.0,
            )
            .await;
        }
    }
    result
}

async fn parity_probe_inner(
    st: &ConsoleState,
    company_id: Uuid,
    headers: HeaderMap,
    admission: super::http_api::VerifiedMutationAdmission,
    body: ProbeBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let model_id = body.model_id.trim();
    if model_id.is_empty() || model_id.len() > 256 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"model_id must contain 1–256 bytes", "code":"probe_model_invalid"}),
            ),
        ));
    }
    // Nonblocking admission bounds concurrent probe work in this API process.
    // This is not a claim of a cross-process tenant billing-budget lease.
    static PROBE_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _slot = PROBE_SLOT.try_acquire().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"another parity probe is active", "code":"probe_busy"})),
        )
    })?;
    // Revalidate before spending provider work; one SQL statement freezes both
    // the complete enabled instrument and its canonical dataset hash.
    let mut snapshot_tx = pool
        .begin()
        .await
        .map_err(|e| db_err("model_governance.probe_snapshot", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut snapshot_tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut snapshot_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (dataset_hash, packs): (String, SqlxJson<Vec<probe_measurement::Pack>>) = sqlx::query_as(
        r#"SELECT company_eval_dataset_content_hash($1),
                  COALESCE((SELECT jsonb_agg(jsonb_build_object(
                      'label',label,'prompt',prompt,'scorer',scorer,'kpis',kpis) ORDER BY label)
                    FROM company_eval_packs WHERE company_id=$1 AND enabled=true), '[]'::jsonb)"#,
    )
    .bind(company_id)
    .fetch_one(&mut *snapshot_tx)
    .await
    .map_err(|e| db_err("model_governance.probe_snapshot", e))?;
    snapshot_tx
        .commit()
        .await
        .map_err(|e| db_err("model_governance.probe_snapshot", e))?;
    let measurement = match score_model_answer_keyword_packs(model_id, dataset_hash, packs.0).await
    {
        Ok(measurement) => measurement,
        Err(code) => {
            let refusal = (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error":"probe produced no complete score", "code":code,
                    "hint":"requires a complete answer_keywords instrument and matching provider responses",
                })),
            );
            return Err(refusal);
        }
    };
    let score = measurement.mean_score;
    let threshold: f64 = 0.75;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("model_governance.probe_insert", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    // A short SHARE lock fences all CRUD writers, including inserts. It is
    // deliberately acquired after network I/O, and held only until recording.
    sqlx::query("LOCK TABLE company_eval_packs IN SHARE MODE")
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("model_governance.probe_instrument", e))?;
    let current_hash: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("model_governance.probe_instrument", e))?;
    if let Err(code) = probe_measurement::require_current_instrument(
        &measurement.dataset_content_hash,
        &current_hash,
    ) {
        let refusal = (
            StatusCode::CONFLICT,
            Json(json!({"error":"eval instrument changed during probe", "code":code})),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %error, "parity probe drift rollback failed");
        }
        return Err(refusal);
    }
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_eval_runs
           (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at, dataset_content_hash, model_source, scorer_version)
           VALUES ($1, $2, $2, $3, $4, $5, $6, $7, now(), $8, 'parity_probe', $9) RETURNING id"#,
    )
    .bind(company_id).bind(model_id).bind(measurement.n_tasks).bind(score)
    .bind(threshold).bind(score >= threshold)
    .bind(SqlxJson(json!({"probe":"answer_keywords", "measurement":measurement})))
    .bind(&measurement.dataset_content_hash).bind(probe_measurement::SCORER_VERSION)
    .fetch_one(&mut *tx).await.map_err(|e| db_err("model_governance.probe_insert", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "model_parity_probe_recorded",
        "eval_run",
        &run_id.to_string(),
        json!({"model_id":model_id,"mean_score":score,"passed":score>=threshold,
               "probe":"answer_keywords","n_tasks":measurement.n_tasks,
               "dataset_content_hash":measurement.dataset_content_hash,
               "scorer_version":probe_measurement::SCORER_VERSION}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("model_governance.probe_insert", e))?;
    Ok(Json(
        json!({"ok":true,"model_id":model_id,"mean_score":score,"passed":score>=threshold,
        "eval_run_id":run_id,"n_tasks":measurement.n_tasks,"dataset_content_hash":measurement.dataset_content_hash}),
    ))
}

// ── Cost-aware selection (Cost) ───────────────────────────────────────────────

#[derive(Deserialize)]
struct RecommendQuery {
    #[serde(default)]
    floor: Option<f64>,
}

/// Recommend the cheapest model that clears the eval quality floor. Ties the two
/// features together: the returned model is a good candidate to `adopt` (which
/// then re-verifies parity vs the incumbent).
pub async fn recommend_cost_effective_model(
    pool: &PgPool,
    company_id: Uuid,
    floor: f64,
) -> Result<Option<Value>, sqlx::Error> {
    // Every priced model + its latest eval score for this company.
    let rows = sqlx::query_as::<_, (String, Option<String>, f64, f64, Option<f64>)>(
        r#"SELECT p.model_id, p.provider,
                  p.input_cost_per_mtok::float8,
                  p.output_cost_per_mtok::float8,
                  (SELECT r.mean_score::float8 FROM company_eval_runs r
                   WHERE r.company_id = $1 AND r.model_id = p.model_id AND r.mean_score IS NOT NULL
                     AND r.dataset_content_hash = company_eval_dataset_content_hash($1)
                     AND r.model_source IS NOT NULL
                   ORDER BY r.created_at DESC LIMIT 1) AS score
           FROM model_pricing p"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let mut eligible: Vec<(String, Option<String>, f64, f64, f64, f64)> = rows
        .into_iter()
        .filter_map(|(model_id, provider, input, output, score)| {
            let score = score?; // ineligible without eval evidence
            if score + f64::EPSILON < floor {
                return None; // below the quality floor
            }
            Some((
                model_id,
                provider,
                input,
                output,
                score,
                blended_cost(input, output),
            ))
        })
        .collect();
    // Cheapest blended cost first.
    eligible.sort_by(|a, b| a.5.partial_cmp(&b.5).unwrap_or(std::cmp::Ordering::Equal));

    Ok(eligible
        .into_iter()
        .next()
        .map(|(model_id, provider, input, output, score, blended)| {
            json!({
                "model_id": model_id,
                "provider": provider,
                "input_cost_per_mtok": input,
                "output_cost_per_mtok": output,
                "blended_cost_per_mtok": blended,
                "eval_score": score,
                "quality_floor": floor,
            })
        }))
}

async fn recommend_cost_effective(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<RecommendQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let floor = q.floor.unwrap_or(0.7).clamp(0.0, 1.0);
    let rec = recommend_cost_effective_model(pool, company_id, floor)
        .await
        .map_err(|e| db_err("model_governance.recommend", e))?;
    Ok(Json(match rec {
        Some(r) => json!({ "recommendation": r }),
        None => json!({
            "recommendation": Value::Null,
            "reason": "no priced model has an eval score at or above the quality floor; run a parity probe or eval pack first",
            "quality_floor": floor,
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(mean_score: f64, error_rate: Option<f64>) -> Option<ModelEvidence> {
        Some(ModelEvidence {
            mean_score,
            error_rate,
        })
    }

    #[test]
    fn error_rate_regression_needs_both_rates_and_a_real_gap() {
        assert!(
            error_rate_regression(evidence(0.9, Some(0.30)), evidence(0.9, Some(0.02)), 0.05)
                .is_some(),
            "0.30 vs 0.02 is a regression beyond 0.05"
        );
        assert_eq!(
            error_rate_regression(evidence(0.9, Some(0.06)), evidence(0.9, Some(0.02)), 0.05),
            None,
            "a gap inside tolerance is not a regression"
        );
        assert_eq!(
            error_rate_regression(evidence(0.9, None), evidence(0.9, Some(0.02)), 0.05),
            None,
            "a run without an error rate cannot be compared on it"
        );
        assert_eq!(
            error_rate_regression(evidence(0.9, Some(0.30)), None, 0.05),
            None,
            "no baseline means nothing to regress against"
        );
    }

    async fn seed_run_with_error_rate(
        pool: &PgPool,
        company_id: Uuid,
        model_id: &str,
        score: f64,
        error_rate: f64,
    ) {
        sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id, candidate, model_id, n_tasks, mean_score, error_rate, pass_threshold, passed, summary, finished_at, dataset_content_hash, model_source)
               VALUES ($1, $2, $2, 5, $3, $4, 0.75, $5, '{"note":"seed"}'::jsonb, now(), company_eval_dataset_content_hash($1), 'parity_probe')"#,
        )
        .bind(company_id)
        .bind(model_id)
        .bind(score)
        .bind(error_rate)
        .bind(score >= 0.75)
        .execute(pool)
        .await
        .expect("seed run with error rate");
    }

    async fn seed_price(pool: &PgPool, model_id: &str, input: f64, output: f64) {
        sqlx::query(
            r#"INSERT INTO model_pricing (model_id, input_cost_per_mtok, output_cost_per_mtok)
               VALUES ($1, $2, $3)
               ON CONFLICT (model_id) DO UPDATE
               SET input_cost_per_mtok = EXCLUDED.input_cost_per_mtok,
                   output_cost_per_mtok = EXCLUDED.output_cost_per_mtok"#,
        )
        .bind(model_id)
        .bind(input)
        .bind(output)
        .execute(pool)
        .await
        .expect("seed price");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parity_gate_blocks_a_candidate_that_fails_more_tasks(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-error-rate").await;
        let incumbent = "test/incumbent-error-rate";
        let brittle = "test/brittle-candidate";
        let steady = "test/steady-candidate";
        seed_run_with_error_rate(&pool, company_id, incumbent, 0.90, 0.02).await;
        seed_price(&pool, incumbent, 2.0, 10.0).await;
        seed_price(&pool, brittle, 4.0, 20.0).await;

        // Scores higher on the tasks it finishes, but breaks on far more.
        seed_run_with_error_rate(&pool, company_id, brittle, 0.92, 0.30).await;
        let verdict = evaluate_swap_parity(&pool, company_id, brittle, Some(incumbent), 0.05)
            .await
            .expect("parity");
        assert!(
            verdict.blocked,
            "error rate 0.30 vs 0.02 must block: {}",
            verdict.reason
        );
        assert!(
            verdict.reason.contains("error rate"),
            "the reason must name the error rate: {}",
            verdict.reason
        );
        assert_eq!(
            verdict.cost["candidate_to_baseline_cost_ratio"].as_f64(),
            Some(2.0),
            "cost evidence must compare blended prices: {}",
            verdict.cost
        );
        let receipt: Value = sqlx::query_scalar(
            r#"SELECT payload FROM governance_events
               WHERE company_id = $1 AND action = 'model_parity_evaluated' AND subject_id = $2
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(brittle)
        .fetch_one(&pool)
        .await
        .expect("parity receipt");
        assert_eq!(receipt["candidate_error_rate"].as_f64(), Some(0.30));
        assert_eq!(
            receipt["cost"]["candidate_to_baseline_cost_ratio"].as_f64(),
            Some(2.0)
        );

        // Inside tolerance on both axes: admitted, with no price on record.
        seed_run_with_error_rate(&pool, company_id, steady, 0.89, 0.04).await;
        let verdict = evaluate_swap_parity(&pool, company_id, steady, Some(incumbent), 0.05)
            .await
            .expect("parity");
        assert!(
            !verdict.blocked,
            "steady candidate must pass: {}",
            verdict.reason
        );
        assert!(verdict.cost["candidate_to_baseline_cost_ratio"].is_null());
    }

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn seed_run(pool: &PgPool, company_id: Uuid, model_id: &str, score: f64) {
        sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at, dataset_content_hash, model_source)
               VALUES ($1, $2, $2, 5, $3, 0.75, $4, '{"note":"seed"}'::jsonb, now(), company_eval_dataset_content_hash($1), 'parity_probe')"#,
        )
        .bind(company_id)
        .bind(model_id)
        .bind(score)
        .bind(score >= 0.75)
        .execute(pool)
        .await
        .expect("seed run");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn host_chosen_models_cannot_become_eval_evidence(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-model-provenance").await;

        // A host-selection discriminant is unrepresentable as evidence: the
        // governed CHECK refuses the row outright.
        let forged = sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at, dataset_content_hash, model_source)
               VALUES ($1, 'zeron/host-picked', 'zeron/host-picked', 1, 0.99, 0.75, true, '{}'::jsonb, now(), company_eval_dataset_content_hash($1), 'zeron_selected')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await;
        assert!(
            forged.is_err(),
            "host discriminant must violate company_eval_runs_model_source_governed"
        );

        // An unattributed row (NULL model_source) still writes, but never
        // counts as model evidence — same fail-closed posture as a NULL
        // dataset pin.
        sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at, dataset_content_hash)
               VALUES ($1, 'anon/model', 'anon/model', 1, 0.99, 0.75, true, '{}'::jsonb, now(), company_eval_dataset_content_hash($1))"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("unattributed row still writes");
        assert_eq!(
            latest_model_score(&pool, company_id, "anon/model")
                .await
                .expect("score read"),
            None,
            "unattributed evidence must not count"
        );

        // Probe-attributed evidence counts.
        seed_run(&pool, company_id, "governed/model", 0.9).await;
        let score = latest_model_score(&pool, company_id, "governed/model")
            .await
            .expect("score read");
        assert!(
            score.is_some_and(|s| (s - 0.9).abs() < 1e-9),
            "governed evidence must count, got {score:?}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parity_gate_blocks_regression_and_admits_parity(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-parity").await;
        seed_run(&pool, company_id, "openai/gpt-4o", 0.90).await; // incumbent

        // A clearly worse candidate is blocked.
        let bad = evaluate_swap_parity(
            &pool,
            company_id,
            "meta-llama/llama-3.3-70b-instruct",
            Some("openai/gpt-4o"),
            0.05,
        )
        .await
        .expect("parity");
        // No eval evidence for the candidate yet → fail-closed block.
        assert!(bad.blocked, "candidate without evidence must be blocked");

        // Give the candidate a regressing score.
        seed_run(&pool, company_id, "meta-llama/llama-3.3-70b-instruct", 0.70).await;
        let bad2 = evaluate_swap_parity(
            &pool,
            company_id,
            "meta-llama/llama-3.3-70b-instruct",
            Some("openai/gpt-4o"),
            0.05,
        )
        .await
        .expect("parity");
        assert!(bad2.blocked, "0.70 vs 0.90 must be blocked");

        // An at-parity candidate is admitted.
        seed_run(&pool, company_id, "anthropic/claude-3.5-haiku", 0.88).await;
        let ok = evaluate_swap_parity(
            &pool,
            company_id,
            "anthropic/claude-3.5-haiku",
            Some("openai/gpt-4o"),
            0.05,
        )
        .await
        .expect("parity");
        assert!(!ok.blocked, "0.88 within 0.05 of 0.90 must be admitted");

        // Every evaluation left a system-origin receipt.
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='model_parity_evaluated' AND origin='system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipts");
        assert_eq!(receipts, 3);
    }

    /// The boiled-frog case, end to end. Each swap regresses by less than the
    /// tolerance and so passes the parity gate; the adopted model then becomes
    /// the baseline for the next one. Left to itself the sequence walks the
    /// company from 0.90 to 0.66 without a single blocked verdict.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_sequence_of_within_tolerance_swaps_cannot_walk_the_bar_down(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-ratchet-drift").await;
        let tolerance = 0.05;

        seed_run(&pool, company_id, "model-0", 0.90).await;
        // Establish the high-water mark the way production does: by evaluating.
        evaluate_swap_parity(&pool, company_id, "model-0", None, tolerance)
            .await
            .expect("seed bound");

        let mut incumbent = "model-0".to_string();
        let mut score = 0.90;
        let mut blocked_at: Option<(usize, f64)> = None;

        for step in 1..=6 {
            score -= 0.04; // strictly inside the tolerance, every time
            let candidate = format!("model-{step}");
            seed_run(&pool, company_id, &candidate, score).await;
            let verdict =
                evaluate_swap_parity(&pool, company_id, &candidate, Some(&incumbent), tolerance)
                    .await
                    .expect("parity");

            // The relative half never objects — that is the defect.
            let relative_ok = score >= score + 0.04 - tolerance;
            assert!(
                relative_ok,
                "step {step} is within tolerance by construction"
            );

            if verdict.blocked {
                blocked_at = Some((step, score));
                assert!(
                    verdict.reason.contains("ratchet"),
                    "step {step} must be stopped by the ratchet, not by parity: {}",
                    verdict.reason
                );
                break;
            }
            incumbent = candidate;
        }

        let (step, stopped_score) =
            blocked_at.expect("the drift must be stopped before it runs to completion");
        // 0.90 high-water, 0.05 tolerance → the floor is 0.85, so the second
        // 0.04 step (0.82) is the first that cannot be justified.
        assert_eq!(step, 2, "the walk must stop as soon as it leaves the floor");
        assert!(
            stopped_score < 0.85,
            "stopped at {stopped_score}, which should be below the 0.85 floor"
        );

        // The bound itself never moved down, and the refusal is on the record.
        let bound: Option<f64> =
            sqlx::query_scalar("SELECT company_quality_bound($1, 'mean_score', '')::float8")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("bound");
        assert_eq!(bound, Some(0.90), "the high-water mark must not drift");

        let refusals: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
                WHERE company_id = $1 AND action = 'model_parity_evaluated'
                  AND payload -> 'quality_ratchet' ->> 'state' = 'below_floor'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("refusals");
        assert!(refusals >= 1, "the ratchet refusal must leave a receipt");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parity_gate_ignores_evidence_from_a_stale_dataset(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-dataset-scope").await;
        seed_run(&pool, company_id, "openai/gpt-4o-mini", 0.92).await;

        // Fresh evidence on the current dataset admits (no incumbent).
        let fresh = evaluate_swap_parity(&pool, company_id, "openai/gpt-4o-mini", None, 0.05)
            .await
            .expect("parity");
        assert!(!fresh.blocked, "fresh evidence must be admitted");

        // Editing the pack set moves the dataset hash; the old run is now
        // evidence about a dataset that no longer exists → fail-closed block.
        sqlx::query(
            "INSERT INTO company_eval_packs (company_id,label,persona,prompt,scorer) VALUES ($1,'task-a','ops','Do the task','answer_keywords')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("pack edit");
        let stale = evaluate_swap_parity(&pool, company_id, "openai/gpt-4o-mini", None, 0.05)
            .await
            .expect("parity");
        assert!(stale.blocked, "stale-dataset evidence must not count");
        assert!(
            stale.reason.contains("current dataset"),
            "block reason must name dataset currency, got: {}",
            stale.reason
        );

        // A new run on the current dataset restores admission.
        seed_run(&pool, company_id, "openai/gpt-4o-mini", 0.91).await;
        let refreshed = evaluate_swap_parity(&pool, company_id, "openai/gpt-4o-mini", None, 0.05)
            .await
            .expect("parity");
        assert!(!refreshed.blocked, "re-measured evidence must be admitted");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn cost_selector_picks_cheapest_above_floor(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-cost").await;
        // Three priced models with eval evidence: an expensive strong one, a
        // cheap strong one, and a cheap-but-weak one.
        seed_run(&pool, company_id, "openai/gpt-4o", 0.92).await; // expensive, strong
        seed_run(&pool, company_id, "google/gemini-2.0-flash-001", 0.85).await; // cheap, strong
        seed_run(&pool, company_id, "meta-llama/llama-3.3-70b-instruct", 0.60).await; // cheap, weak

        let rec = recommend_cost_effective_model(&pool, company_id, 0.8)
            .await
            .expect("recommend")
            .expect("a recommendation");
        assert_eq!(
            rec["model_id"], "google/gemini-2.0-flash-001",
            "cheapest model clearing the 0.8 floor wins (the weak one is excluded, the strong-but-pricey one is not cheapest)"
        );

        // Raise the floor above the cheap-strong model → the pricey one is the
        // only qualifier.
        let rec2 = recommend_cost_effective_model(&pool, company_id, 0.9)
            .await
            .expect("recommend")
            .expect("a recommendation");
        assert_eq!(rec2["model_id"], "openai/gpt-4o");

        // Floor above everything → no recommendation (fail-closed).
        let none = recommend_cost_effective_model(&pool, company_id, 0.99)
            .await
            .expect("recommend");
        assert!(none.is_none(), "no model clears a 0.99 floor");
    }

    /// AG-3: `role` on a model-backed agent is a job title, not authority. A
    /// `company_os:tools` delegation clears mutation admission for an
    /// `admin`-titled agent wired to a model adapter (without it, revalidation
    /// would refuse before this test ever reached the force-adoption check),
    /// but `force` adoption is a stricter, owner/admin-only decision that a
    /// delegation does not satisfy.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_force_adopt(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-force-model-admin").await;

        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'delegation-root','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let admin_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,adapter_type) VALUES($1,'model-admin','admin','claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_mg_force_model_admin";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'model-admin',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
        // A `company_os:tools` delegation clears mutation admission for this
        // model-backed agent. Without it, `revalidate_mutation_admission_tx`
        // would already refuse the request (its own owner/admin exemption
        // also excludes model-backed agents) before this call ever reached
        // the force-adoption check this test is about.
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root','model-admin',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TOOLS)
        .bind(owner_id)
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new("/tmp/hsm-mg-force-model-admin".into(), Some(pool.clone()));

        let refused = adopt_model(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "model-admin".to_string(),
                platform_authority: false,
            }),
            Json(AdoptBody {
                model_id: "anthropic/claude-3.5-haiku".to_string(),
                baseline_model: None,
                adopted_by: None,
                force: Some(true),
            }),
        )
        .await
        .expect_err("a model-backed agent carries no owner/admin authority for force adoption");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refused.1 .0["error"],
            "force adoption requires an authenticated owner/admin principal"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='model_force_adoption_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind("anthropic/claude-3.5-haiku")
        .fetch_one(&pool)
        .await
        .expect("force model adoption refusal receipt");
        assert_eq!(reason, "owner_admin_authority_required");
        let adopted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_active_model WHERE company_id=$1)",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            !adopted,
            "a refused force-adoption must not write an active model"
        );

        // Positive control: stripping the adapter binding restores the same
        // delegated identity's owner/admin standing. The identical forced
        // adoption -- for a candidate with no eval evidence, which would
        // otherwise be blocked -- now succeeds outright because `force` is
        // honored once the actor clears the owner/admin check.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();
        let allowed = adopt_model(
            State(state.clone()),
            Path(company_id),
            headers,
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "model-admin".to_string(),
                platform_authority: false,
            }),
            Json(AdoptBody {
                model_id: "anthropic/claude-3.5-haiku".to_string(),
                baseline_model: None,
                adopted_by: None,
                force: Some(true),
            }),
        )
        .await
        .expect("a human-equivalent admin may force adoption")
        .0;
        assert_eq!(allowed["ok"], true);
        assert_eq!(allowed["forced"], true);
        let read_active = || get_active_model(State(state.clone()), Path(company_id));
        let Json(current) = read_active().await.unwrap();
        assert_eq!(current["host_model_binding"]["provider"], "openrouter");
        assert_eq!(current["host_model_binding"], allowed["host_model_binding"]);
        assert_eq!(
            current["host_model_binding"]["effective_model"],
            allowed["active_model"]
        );
        let active = resolve_runtime_model(&pool, company_id)
            .await
            .expect("resolve");
        assert_eq!(active.as_deref(), Some("anthropic/claude-3.5-haiku"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn adopt_records_active_model_after_gate(pool: PgPool) {
        let company_id = seed_company(&pool, "mg-adopt").await;
        seed_run(&pool, company_id, "openai/gpt-4o-mini", 0.88).await;
        // No incumbent yet; candidate has evidence → not blocked.
        let v = evaluate_swap_parity(&pool, company_id, "openai/gpt-4o-mini", None, 0.05)
            .await
            .expect("parity");
        assert!(!v.blocked);
        // Simulate the adopt upsert path.
        sqlx::query(
            r#"INSERT INTO company_active_model (company_id, model_id, adopted_by, parity_verdict_id, forced)
               VALUES ($1, 'openai/gpt-4o-mini', 'operator', $2, false)"#,
        )
        .bind(company_id)
        .bind(v.verdict_id)
        .execute(&pool)
        .await
        .expect("adopt");
        let active = resolve_runtime_model(&pool, company_id)
            .await
            .expect("resolve");
        assert_eq!(active.as_deref(), Some("openai/gpt-4o-mini"));
    }
}
