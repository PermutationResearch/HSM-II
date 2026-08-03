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

use super::{bad_request, db_err, no_db, verify_company};

/// Default max eval-score regression a candidate may show vs the incumbent
/// before adoption is blocked. Env-tunable per deploy.
fn parity_tolerance() -> f64 {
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
    sqlx::query_scalar::<_, Option<f64>>(
        r#"SELECT mean_score::float8 FROM company_eval_runs
           WHERE company_id = $1 AND model_id = $2 AND mean_score IS NOT NULL
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(model_id)
    .fetch_optional(&mut **tx)
    .await
    .map(Option::flatten)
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

struct ParityVerdict {
    verdict_id: Uuid,
    blocked: bool,
    candidate_score: Option<f64>,
    baseline_score: Option<f64>,
    reason: String,
}

/// Evaluate whether adopting `candidate` regresses the company's evals vs
/// `baseline`, persist the verdict + a `system`-origin governance receipt, and
/// return it. Fail-closed: a candidate with no eval evidence is blocked.
/// Transaction-bound core of `evaluate_swap_parity`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `evaluate_swap_parity` remains a pool
/// wrapper so every existing caller is unchanged.
async fn evaluate_swap_parity_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    candidate: &str,
    baseline: Option<&str>,
    tolerance: f64,
) -> Result<ParityVerdict, sqlx::Error> {
    let candidate_score = latest_model_score_tx(&mut *tx, company_id, candidate).await?;
    let baseline_score = match baseline {
        Some(b) if !b.is_empty() => latest_model_score_tx(&mut *tx, company_id, b).await?,
        _ => None,
    };

    let (blocked, reason) = match (candidate_score, baseline_score) {
        (None, _) => (
            true,
            format!(
                "candidate '{candidate}' has no eval evidence — run a parity probe or eval pack before adopting"
            ),
        ),
        (Some(c), Some(b)) if c < b - tolerance => (
            true,
            format!(
                "candidate regresses evals: {c:.3} < baseline {b:.3} - tolerance {tolerance:.3}"
            ),
        ),
        (Some(c), Some(b)) => (
            false,
            format!("candidate {c:.3} within tolerance of baseline {b:.3}"),
        ),
        (Some(c), None) => (
            false,
            format!("candidate {c:.3} has eval evidence; no baseline to regress against"),
        ),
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
        baseline.as_deref(),
        tolerance,
    )
    .await
    .map_err(|e| db_err("model_governance.parity", e))?;

    let force = body.force.unwrap_or(false);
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
                "override": "resubmit with force=true to adopt anyway (recorded)",
            })),
        ));
    }

    let adopted_by = body.adopted_by.as_deref().unwrap_or("operator");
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
        "baseline_model": baseline,
        "parity_verdict_id": verdict.verdict_id,
        "forced": force,
        "candidate_score": verdict.candidate_score,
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
        "baseline_model": baseline,
        "parity_verdict_id": verdict.verdict_id,
        "blocked": verdict.blocked,
        "forced": force,
        "reason": verdict.reason,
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
    let row: Option<(String, String, bool)> = sqlx::query_as(
        r#"SELECT model_id, COALESCE(adopted_by,''), forced
           FROM company_active_model WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("model_governance.active", e))?;
    Ok(Json(match row {
        Some((model_id, adopted_by, forced)) => json!({
            "active_model": model_id, "adopted_by": adopted_by, "forced": forced,
        }),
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

/// Score a model against the company's `answer_keywords` eval packs by running
/// each pack prompt as a raw completion and measuring keyword coverage — the one
/// scorer faithfully computable from raw model output. Writes a
/// `company_eval_runs` row attributed to `model_id` so the parity gate and cost
/// selector have real evidence. Fail-soft: returns None if the model provider is
/// unconfigured or there are no such packs. `HSM_MODEL_PARITY_PROBE` gates it.
async fn score_model_answer_keyword_packs(
    pool: &PgPool,
    company_id: Uuid,
    model_id: &str,
) -> Option<f64> {
    if !std::env::var("HSM_MODEL_PARITY_PROBE")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
    {
        return None;
    }
    #[derive(sqlx::FromRow)]
    struct PackRow {
        prompt: String,
        kpis: SqlxJson<Value>,
    }
    let packs: Vec<PackRow> = sqlx::query_as(
        r#"SELECT prompt, kpis FROM company_eval_packs
           WHERE company_id = $1 AND enabled = true AND scorer = 'answer_keywords'
           LIMIT 20"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .ok()?;
    if packs.is_empty() {
        return None;
    }
    let client = crate::llm::LlmClient::new().ok()?;
    let mut total = 0.0f64;
    let mut n = 0u32;
    for pack in packs {
        let keywords: Vec<String> = pack
            .kpis
            .get("answer_keywords")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();
        if keywords.is_empty() {
            continue;
        }
        let req = crate::llm::LlmRequest {
            model: model_id.to_string(),
            messages: vec![crate::llm::Message::user(pack.prompt.clone())],
            temperature: 0.0,
            max_tokens: Some(400),
            ..Default::default()
        };
        let Ok(resp) = client.chat(req).await else {
            continue;
        };
        let answer = resp.content.to_lowercase();
        let hit = keywords.iter().filter(|k| answer.contains(*k)).count();
        total += hit as f64 / keywords.len() as f64;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    Some(total / n as f64)
}

async fn parity_probe(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ProbeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let model_id = body.model_id.trim();
    if model_id.is_empty() {
        return Err(bad_request("model_id required"));
    }
    let Some(score) = score_model_answer_keyword_packs(pool, company_id, model_id).await else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "probe produced no score",
                "hint": "needs enabled answer_keywords eval packs and a configured model provider",
            })),
        ));
    };
    let threshold: f64 = 0.75;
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
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_eval_runs
           (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at)
           VALUES ($1, $2, $2, 1, $3, $4, $5, $6, now()) RETURNING id"#,
    )
    .bind(company_id)
    .bind(model_id)
    .bind(score)
    .bind(threshold)
    .bind(score >= threshold)
    .bind(SqlxJson(json!({
        "probe": "answer_keywords",
        "mean_score": score,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("model_governance.probe_insert", e))?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "model_id": model_id,
        "mean_score": score,
        "passed": score >= threshold,
        "eval_run_id": run_id,
    })))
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
               (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at)
               VALUES ($1, $2, $2, 5, $3, 0.75, $4, '{"note":"seed"}'::jsonb, now())"#,
        )
        .bind(company_id)
        .bind(model_id)
        .bind(score)
        .bind(score >= 0.75)
        .execute(pool)
        .await
        .expect("seed run");
    }

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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
