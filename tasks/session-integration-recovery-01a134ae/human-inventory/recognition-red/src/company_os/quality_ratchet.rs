//! The monotonic quality ratchet: one absolute standard the gates can lean on.
//!
//! Every quality gate in the self-improvement loop compares the system against
//! its own recent self — the incumbent model's latest score, the failure count
//! in the week before a patch, a baseline the proposer declared. Each of those
//! is individually defensible, and their composition drifts downward without
//! any single step ever failing, because the standard is a function of
//! already-degraded performance. The gates cannot detect this; they are the
//! mechanism.
//!
//! This module supplies the missing term: the best level ever *demonstrated*,
//! recorded in `company_quality_ratchet`, moved toward better automatically and
//! away from better only by an attributed human release. A gate then spends its
//! tolerance against that fixed high-water mark instead of against the previous
//! step, which turns "5% per hop, forever" into "5% off the best we ever were".
//!
//! The monotonicity rule itself is enforced by a database trigger, not here —
//! the writer this guards against is the loop this module is part of. See
//! `migrations/20260806150000__company_quality_ratchet.sql`.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::no_db;
use crate::console::ConsoleState;

/// Company-wide eval mean score. Higher is better. Measured *by* the eval
/// packs, so its bounds live on the eval-pack instrument.
pub const METRIC_MEAN_SCORE: &str = "mean_score";
/// Trailing-7d count of one failure class. Lower is better; `metric_key` is
/// the class.
pub const METRIC_FAILURE_CLASS_7D: &str = "failure_class_7d";
/// Primary metric of an improvement run. `metric_key` is the metric's name, so
/// runs judged on different primary metrics keep separate lineages.
pub const METRIC_IMPROVEMENT_RUN: &str = "improvement_run";

/// Instrument for metrics no eval pack measures — failure-class counts come
/// from `run_failure_events`, improvement-run metrics from the run itself. They
/// are pinned here rather than to the eval-pack hash so that editing the packs
/// does not retire a bound the packs were never the instrument for.
pub const INSTRUMENT_INDEPENDENT: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// The company's current eval-pack content hash — the instrument for
/// eval-derived metrics.
pub async fn eval_instrument_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
}

/// Advisory-lock namespace for per-lineage serialization of `observe`.
const RATCHET_LOCK_NAMESPACE: i32 = 20_260_806;

/// The actor automated raises are attributed to. The trigger refuses releases
/// from this name (and every other automated writer), so using it here is what
/// makes an automatic raise structurally unable to become an automatic drop.
pub const RATCHET_ACTOR: &str = "quality_ratchet";

/// What happened when an observation was offered to the ratchet.
#[derive(Debug, Clone, PartialEq)]
pub enum Observed {
    /// First bound for this lineage on this instrument.
    Established { bound: f64 },
    /// The observation beat the standing bound.
    Raised { from: f64, to: f64 },
    /// The standing bound already covers this observation.
    Held { bound: f64 },
    /// The measurement was not a number. Recorded as nothing rather than as a
    /// bound: NaN compares false in both directions, so admitting one would
    /// establish a floor no measurement could ever clear.
    Ignored,
}

/// A bound demonstrated on some instrument other than the current one.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedBound {
    pub value: f64,
    pub dataset_content_hash: String,
}

/// Whether a measurement clears the standing bound, and why not when it does
/// not. `NoComparableEvidence` is deliberately distinct from `Unbounded`: the
/// first means a standard exists but the instrument changed underneath it, and
/// callers must fail closed rather than read it as "no standard".
#[derive(Debug, Clone, PartialEq)]
pub enum BoundVerdict {
    /// Nothing has ever been demonstrated for this lineage on any instrument.
    Unbounded,
    /// No bound on the current instrument, but one was demonstrated elsewhere.
    NoComparableEvidence {
        carried: CarriedBound,
    },
    Clears {
        bound: f64,
        floor: f64,
        value: f64,
    },
    Below {
        bound: f64,
        floor: f64,
        value: f64,
    },
}

impl BoundVerdict {
    /// True only when the measurement is affirmatively known to clear the bar.
    /// Both "no comparable evidence" and "below" are false, so a caller that
    /// writes `if verdict.passes()` fails closed on an instrument change.
    pub fn passes(&self) -> bool {
        matches!(self, BoundVerdict::Unbounded | BoundVerdict::Clears { .. })
    }

    pub fn as_evidence(&self) -> Value {
        match self {
            BoundVerdict::Unbounded => json!({ "state": "unbounded" }),
            BoundVerdict::NoComparableEvidence { carried } => json!({
                "state": "no_comparable_evidence",
                "carried_bound": carried.value,
                "carried_instrument": carried.dataset_content_hash,
            }),
            BoundVerdict::Clears {
                bound,
                floor,
                value,
            } => json!({
                "state": "clears",
                "bound": bound,
                "floor": floor,
                "value": value,
            }),
            BoundVerdict::Below {
                bound,
                floor,
                value,
            } => json!({
                "state": "below_floor",
                "bound": bound,
                "floor": floor,
                "value": value,
            }),
        }
    }

    /// Operator-facing reason, or `None` when the verdict is not a refusal.
    pub fn refusal_reason(&self) -> Option<String> {
        match self {
            BoundVerdict::Unbounded | BoundVerdict::Clears { .. } => None,
            BoundVerdict::NoComparableEvidence { carried } => Some(format!(
                "a quality bound of {:.3} was demonstrated on a previous instrument ({}) and has not been re-established on the current one — re-run the evals before deciding",
                carried.value,
                &carried.dataset_content_hash[..carried.dataset_content_hash.len().min(12)]
            )),
            BoundVerdict::Below {
                bound,
                floor,
                value,
            } => Some(format!(
                "{value:.3} is below the ratchet floor {floor:.3} (best demonstrated {bound:.3}); this would move the standard down, not just this decision"
            )),
        }
    }
}

/// The bar a measurement must clear: the high-water mark, relaxed by one
/// tolerance. Tolerance absorbs measurement noise around a fixed point — it is
/// not a budget that can be spent again on the next hop.
pub fn floor_for(bound: f64, higher_is_better: bool, tolerance: f64) -> f64 {
    let tolerance = tolerance.abs();
    if higher_is_better {
        bound - tolerance
    } else {
        bound + tolerance
    }
}

fn clears(value: f64, floor: f64, higher_is_better: bool) -> bool {
    if higher_is_better {
        value >= floor
    } else {
        value <= floor
    }
}

/// Standing bound for this lineage on `instrument`.
pub async fn current_bound_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    instrument: &str,
) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<f64>>("SELECT company_quality_bound($1, $2, $3, $4)::float8")
        .bind(company_id)
        .bind(metric)
        .bind(metric_key)
        .bind(instrument)
        .fetch_one(&mut **tx)
        .await
}

/// Best bound demonstrated on any instrument, and which one demonstrated it.
pub async fn carried_bound_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
) -> Result<Option<CarriedBound>, sqlx::Error> {
    let row: Option<(Option<f64>, Option<String>)> = sqlx::query_as(
        "SELECT bound_value::float8, dataset_content_hash
           FROM company_quality_ratchet_carried($1, $2, $3)",
    )
    .bind(company_id)
    .bind(metric)
    .bind(metric_key)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.and_then(|(value, hash)| {
        Some(CarriedBound {
            value: value?,
            dataset_content_hash: hash?,
        })
    }))
}

/// Judge a measurement against the standing bound, relaxed by `tolerance`.
pub async fn evaluate_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    instrument: &str,
    higher_is_better: bool,
    value: f64,
    tolerance: f64,
) -> Result<BoundVerdict, sqlx::Error> {
    if let Some(bound) = current_bound_tx(tx, company_id, metric, metric_key, instrument).await? {
        let floor = floor_for(bound, higher_is_better, tolerance);
        return Ok(if clears(value, floor, higher_is_better) {
            BoundVerdict::Clears {
                bound,
                floor,
                value,
            }
        } else {
            BoundVerdict::Below {
                bound,
                floor,
                value,
            }
        });
    }
    // No bound under the current instrument. Distinguish "never measured" from
    // "the instrument changed and took the record with it" — the second is the
    // shape an eval-pack edit leaves behind, and it must not read as a pass.
    match carried_bound_tx(tx, company_id, metric, metric_key).await? {
        Some(carried) => Ok(BoundVerdict::NoComparableEvidence { carried }),
        None => Ok(BoundVerdict::Unbounded),
    }
}

/// Offer a measurement to the ratchet. Raises the bound when the measurement
/// beats it, establishes it when there is none, and does nothing otherwise.
/// Never lowers anything — that path does not exist here, only in `release_tx`.
pub async fn observe_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    instrument: &str,
    higher_is_better: bool,
    value: f64,
    source_run_id: Option<Uuid>,
    evidence: Value,
) -> Result<Observed, sqlx::Error> {
    if !value.is_finite() {
        return Ok(Observed::Ignored);
    }

    // Serialize the read-then-insert per lineage: two concurrent raises would
    // otherwise both read the old bound and the trigger would reject the loser
    // with a check_violation rather than the intended no-op.
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
        .bind(RATCHET_LOCK_NAMESPACE)
        .bind(format!("{company_id}:{metric}:{metric_key}:{instrument}"))
        .execute(&mut **tx)
        .await?;

    let standing = current_bound_tx(tx, company_id, metric, metric_key, instrument).await?;
    let direction = match standing {
        None => "establish",
        Some(bound) => {
            let better = if higher_is_better {
                value > bound
            } else {
                value < bound
            };
            if !better {
                return Ok(Observed::Held { bound });
            }
            "raise"
        }
    };

    sqlx::query(
        r#"INSERT INTO company_quality_ratchet
           (company_id, metric, metric_key, higher_is_better, bound_value,
            direction, established_by, dataset_content_hash, source_run_id, evidence)
           VALUES ($1, $2, $3, $4, CAST($5 AS numeric), $6, $7, $8, $9, $10)"#,
    )
    .bind(company_id)
    .bind(metric)
    .bind(metric_key)
    .bind(higher_is_better)
    .bind(value)
    .bind(direction)
    .bind(RATCHET_ACTOR)
    .bind(instrument)
    .bind(source_run_id)
    .bind(SqlxJson(evidence))
    .execute(&mut **tx)
    .await?;

    Ok(match standing {
        None => Observed::Established { bound: value },
        Some(from) => Observed::Raised { from, to: value },
    })
}

/// Deliberately lower a bound. The trigger refuses this for automated actors
/// and without a reason; `actor` must therefore be a verified principal from
/// the admission layer, never a value taken from a request body.
pub async fn release_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    instrument: &str,
    higher_is_better: bool,
    value: f64,
    actor: &str,
    reason: &str,
    evidence: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO company_quality_ratchet
           (company_id, metric, metric_key, higher_is_better, bound_value,
            direction, established_by, release_reason, dataset_content_hash, evidence)
           VALUES ($1, $2, $3, $4, CAST($5 AS numeric), 'release', $6, $7, $8, $9)"#,
    )
    .bind(company_id)
    .bind(metric)
    .bind(metric_key)
    .bind(higher_is_better)
    .bind(value)
    .bind(actor.trim())
    .bind(reason.trim())
    .bind(instrument)
    .bind(SqlxJson(evidence))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Resolve the instrument a metric's bounds live on: the eval-pack hash for
/// metrics the eval packs measure, the independent sentinel for everything
/// else.
pub async fn instrument_for_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    metric: &str,
) -> Result<String, sqlx::Error> {
    match metric {
        METRIC_MEAN_SCORE => eval_instrument_tx(tx, company_id).await,
        _ => Ok(INSTRUMENT_INDEPENDENT.to_string()),
    }
}

/// Slack a gate allows against the high-water mark. One deploy-wide knob,
/// because the point of the ratchet is that this number is spent once rather
/// than re-granted at every hop.
pub fn default_tolerance() -> f64 {
    std::env::var("HSM_QUALITY_RATCHET_TOLERANCE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: f64| v.abs().clamp(0.0, 1.0))
        .unwrap_or(0.05)
}

/// Pool wrapper for callers that own no transaction. Resolves the metric's
/// instrument itself.
pub async fn evaluate(
    pool: &PgPool,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    higher_is_better: bool,
    value: f64,
    tolerance: f64,
) -> Result<BoundVerdict, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let instrument = instrument_for_tx(&mut tx, company_id, metric).await?;
    let verdict = evaluate_tx(
        &mut tx,
        company_id,
        metric,
        metric_key,
        &instrument,
        higher_is_better,
        value,
        tolerance,
    )
    .await?;
    tx.commit().await?;
    Ok(verdict)
}

/// Pool wrapper for callers that own no transaction. Resolves the metric's
/// instrument itself.
pub async fn observe(
    pool: &PgPool,
    company_id: Uuid,
    metric: &str,
    metric_key: &str,
    higher_is_better: bool,
    value: f64,
    source_run_id: Option<Uuid>,
    evidence: Value,
) -> Result<Observed, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let instrument = instrument_for_tx(&mut tx, company_id, metric).await?;
    let observed = observe_tx(
        &mut tx,
        company_id,
        metric,
        metric_key,
        &instrument,
        higher_is_better,
        value,
        source_run_id,
        evidence,
    )
    .await?;
    tx.commit().await?;
    Ok(observed)
}

// ── Operator surface ───────────────────────────────────────────────────────
//
// A ratchet with no release path is not a safety property, it is a wedge: one
// bad measurement establishes a bound nothing can clear and every gate downs
// tools forever. The release exists so the standard can be lowered
// deliberately, by someone, for a stated reason — which is the entire
// difference between a decision and a drift.

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/quality-ratchet",
            get(list_bounds),
        )
        .route(
            "/api/company/companies/:company_id/quality-ratchet/release",
            post(release_bound),
        )
}

#[derive(sqlx::FromRow)]
struct StandingRow {
    metric: String,
    metric_key: String,
    higher_is_better: bool,
    bound_value: f64,
    dataset_content_hash: String,
    direction: String,
    established_by: String,
    release_reason: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}

/// Every standing bound for a company, flagged by whether it is enforceable
/// against the current instrument.
async fn list_bounds(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let current_hash: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(internal)?;

    let rows: Vec<StandingRow> = sqlx::query_as(
        r#"SELECT DISTINCT ON (metric, metric_key, dataset_content_hash)
                  metric, metric_key, higher_is_better,
                  bound_value::float8 AS bound_value,
                  dataset_content_hash, direction, established_by, release_reason,
                  created_at
             FROM company_quality_ratchet
            WHERE company_id = $1
            ORDER BY metric, metric_key, dataset_content_hash, created_at DESC, id DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(internal)?;

    let bounds: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let enforceable = r.dataset_content_hash == current_hash;
            json!({
                "metric": r.metric,
                "metric_key": r.metric_key,
                "higher_is_better": r.higher_is_better,
                "bound_value": r.bound_value,
                "dataset_content_hash": r.dataset_content_hash,
                // The distinction that matters: a bound on a retired
                // instrument is a claim about what this company could once do,
                // not a bar anything currently has to clear.
                "enforceable_now": enforceable,
                "last_change": {
                    "direction": r.direction,
                    "by": r.established_by,
                    "reason": r.release_reason,
                    "at": r.created_at,
                },
            })
        })
        .collect();

    Ok(Json(json!({
        "schema": "hsm.company_os.quality_ratchet.list.v1",
        "company_id": company_id,
        "current_instrument": current_hash,
        "tolerance": default_tolerance(),
        "bounds": bounds,
    })))
}

#[derive(Deserialize)]
struct ReleaseBody {
    metric: String,
    #[serde(default)]
    metric_key: Option<String>,
    #[serde(default = "default_higher_is_better")]
    higher_is_better: bool,
    bound_value: f64,
    reason: String,
}

fn default_higher_is_better() -> bool {
    true
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

/// Lower a bound on purpose. The database refuses this for automated actors and
/// without a reason; the actor bound here is the admitted principal, never a
/// value the caller supplied, so "who lowered the bar" cannot be spoofed
/// through the request body.
async fn release_bound(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ReleaseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.reason.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "reason required: a release without a stated reason is the drift this table exists to prevent"}),
            ),
        ));
    }

    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;

    let metric_key = body.metric_key.as_deref().unwrap_or("").trim().to_string();
    let instrument = instrument_for_tx(&mut tx, company_id, &body.metric)
        .await
        .map_err(internal)?;
    let previous = current_bound_tx(&mut tx, company_id, &body.metric, &metric_key, &instrument)
        .await
        .map_err(internal)?;

    release_tx(
        &mut tx,
        company_id,
        &body.metric,
        &metric_key,
        &instrument,
        body.higher_is_better,
        body.bound_value,
        &admission.actor,
        &body.reason,
        json!({ "previous_bound": previous }),
    )
    .await
    .map_err(|e| {
        // The trigger's refusals are decisions, not faults: an automated actor,
        // a "release" that does not lower anything, a first bound. Report them
        // as such instead of as a database failure.
        match e.as_database_error().and_then(|d| d.code()) {
            Some(code) if code == "23514" || code == "42501" => (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "quality ratchet refused the release",
                    "detail": e.as_database_error().map(|d| d.message().to_string()),
                })),
            ),
            _ => internal(e),
        }
    })?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'quality_ratchet_released', 'quality_bound', $3, $4, 'warn', 'system')"#,
    )
    .bind(company_id)
    .bind(&admission.actor)
    .bind(format!("{}:{}", body.metric, metric_key))
    .bind(SqlxJson(json!({
        "metric": body.metric,
        "metric_key": metric_key,
        "previous_bound": previous,
        "new_bound": body.bound_value,
        "reason": body.reason.trim(),
    })))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.quality_ratchet.release.v1",
        "company_id": company_id,
        "metric": body.metric,
        "metric_key": metric_key,
        "previous_bound": previous,
        "new_bound": body.bound_value,
        "released_by": admission.actor,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerance_is_an_allowance_against_the_high_water_mark_not_a_per_step_budget() {
        // The defect this whole module exists for: with a moving baseline,
        // five hops of "within 5%" walk the standard down 25 points and every
        // hop passes. Against a fixed bound, the fifth hop is refused.
        let tolerance = 0.05;
        let bound = 0.90;
        let floor = floor_for(bound, true, tolerance);
        assert!((floor - 0.85).abs() < 1e-9);

        let mut moving_baseline = bound;
        for step in 1..=5 {
            let candidate = moving_baseline - 0.04;
            assert!(
                candidate >= moving_baseline - tolerance,
                "step {step} passes the relative gate by construction"
            );
            moving_baseline = candidate;
        }
        assert!(
            moving_baseline < 0.71,
            "relative gate drifted to {moving_baseline}"
        );
        assert!(
            !clears(moving_baseline, floor, true),
            "the ratchet floor refuses what five relative hops allowed"
        );
    }

    #[test]
    fn downward_metrics_ratchet_toward_smaller_values() {
        // failure counts: lower is better, so the floor is bound + tolerance.
        let floor = floor_for(10.0, false, 2.0);
        assert!((floor - 12.0).abs() < 1e-9);
        assert!(clears(11.0, floor, false));
        assert!(!clears(13.0, floor, false));
    }

    #[test]
    fn an_instrument_change_does_not_read_as_a_pass() {
        let verdict = BoundVerdict::NoComparableEvidence {
            carried: CarriedBound {
                value: 0.91,
                dataset_content_hash: "a".repeat(64),
            },
        };
        assert!(
            !verdict.passes(),
            "editing the eval pack must not clear the standard"
        );
        assert!(verdict.refusal_reason().is_some());
        // Never measured at all is a different, permissible state.
        assert!(BoundVerdict::Unbounded.passes());
    }

    // ── Database-enforced invariants ───────────────────────────────────────
    //
    // The rules above are arithmetic; these are the ones that have to hold
    // against a writer that is not this module.

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("company")
    }

    /// Insert directly, bypassing `observe_tx`, to test the trigger itself.
    async fn raw_insert(
        pool: &PgPool,
        company_id: Uuid,
        direction: &str,
        value: f64,
        actor: &str,
        reason: Option<&str>,
        higher_is_better: bool,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"INSERT INTO company_quality_ratchet
               (company_id, metric, metric_key, higher_is_better, bound_value,
                direction, established_by, release_reason, dataset_content_hash)
               VALUES ($1, 'mean_score', '', $2, CAST($3 AS numeric), $4, $5, $6,
                       company_eval_dataset_content_hash($1))"#,
        )
        .bind(company_id)
        .bind(higher_is_better)
        .bind(value)
        .bind(direction)
        .bind(actor)
        .bind(reason)
        .execute(pool)
        .await
        .map(|_| ())
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_loop_can_raise_its_own_bar_but_never_lower_it(pool: PgPool) {
        let company_id = seed_company(&pool, "ratchet-monotonic").await;

        // A measurement establishes the bar, and better measurements raise it.
        assert_eq!(
            observe(
                &pool,
                company_id,
                METRIC_MEAN_SCORE,
                "",
                true,
                0.80,
                None,
                json!({})
            )
            .await
            .expect("establish"),
            Observed::Established { bound: 0.80 }
        );
        assert_eq!(
            observe(
                &pool,
                company_id,
                METRIC_MEAN_SCORE,
                "",
                true,
                0.91,
                None,
                json!({})
            )
            .await
            .expect("raise"),
            Observed::Raised {
                from: 0.80,
                to: 0.91
            }
        );
        // A worse measurement is not a new standard. This is the single most
        // important line in the module: the ONLY automatic path is upward.
        assert_eq!(
            observe(
                &pool,
                company_id,
                METRIC_MEAN_SCORE,
                "",
                true,
                0.60,
                None,
                json!({})
            )
            .await
            .expect("held"),
            Observed::Held { bound: 0.91 }
        );

        // And the automated actor cannot get there by writing the row itself.
        let refused = raw_insert(
            &pool,
            company_id,
            "release",
            0.60,
            RATCHET_ACTOR,
            Some("cheaper"),
            true,
        )
        .await
        .expect_err("an automated release must be refused");
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|d| d.code())
                .as_deref(),
            Some("42501"),
            "expected insufficient_privilege, got {refused}"
        );

        // Neither can it launder one through a mislabelled raise.
        let refused = raw_insert(&pool, company_id, "raise", 0.60, RATCHET_ACTOR, None, true)
            .await
            .expect_err("a 'raise' that lowers the bound must be refused");
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|d| d.code())
                .as_deref(),
            Some("23514")
        );

        // Nor by flipping the metric's direction so that lower reads as better.
        let refused = raw_insert(&pool, company_id, "raise", 0.60, RATCHET_ACTOR, None, false)
            .await
            .expect_err("direction flip must be refused");
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|d| d.code())
                .as_deref(),
            Some("23514")
        );

        // A named human with a reason can lower it. That is a decision, and it
        // leaves a row saying who made it.
        let mut tx = pool.begin().await.expect("tx");
        let instrument = instrument_for_tx(&mut tx, company_id, METRIC_MEAN_SCORE)
            .await
            .expect("instrument");
        release_tx(
            &mut tx,
            company_id,
            METRIC_MEAN_SCORE,
            "",
            &instrument,
            true,
            0.70,
            "operator:alice",
            "accepting a 20-point drop to halve inference cost for the pilot",
            json!({}),
        )
        .await
        .expect("human release");
        tx.commit().await.expect("commit");

        let mut tx = pool.begin().await.expect("tx");
        assert_eq!(
            current_bound_tx(&mut tx, company_id, METRIC_MEAN_SCORE, "", &instrument)
                .await
                .expect("bound"),
            Some(0.70)
        );
        tx.commit().await.expect("commit");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_pack_edit_cannot_retire_a_bound_the_packs_never_measured(pool: PgPool) {
        let company_id = seed_company(&pool, "ratchet-independent").await;
        // Failure-class counts come from run_failure_events, not from evals.
        observe(
            &pool,
            company_id,
            METRIC_FAILURE_CLASS_7D,
            "tool_timeout",
            false,
            4.0,
            None,
            json!({}),
        )
        .await
        .expect("establish");

        sqlx::query(
            r#"INSERT INTO company_eval_packs (company_id, label, persona, prompt, scorer)
               VALUES ($1, 'unrelated', 'p', 'q', 'task_state')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("edit packs");

        // The bound is untouched, because the eval packs were never its
        // instrument. Judging 30/week against a demonstrated 4/week still fails.
        let verdict = evaluate(
            &pool,
            company_id,
            METRIC_FAILURE_CLASS_7D,
            "tool_timeout",
            false,
            30.0,
            0.0,
        )
        .await
        .expect("verdict");
        assert!(
            matches!(verdict, BoundVerdict::Below { bound, .. } if (bound - 4.0).abs() < 1e-9),
            "expected the 4.0 bound to survive an unrelated pack edit, got {verdict:?}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_release_needs_a_reason_and_the_history_cannot_be_rewritten(pool: PgPool) {
        let company_id = seed_company(&pool, "ratchet-audit").await;
        observe(
            &pool,
            company_id,
            METRIC_MEAN_SCORE,
            "",
            true,
            0.90,
            None,
            json!({}),
        )
        .await
        .expect("establish");

        let refused = raw_insert(
            &pool,
            company_id,
            "release",
            0.5,
            "operator:bob",
            None,
            true,
        )
        .await
        .expect_err("a release with no reason must be refused");
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|d| d.code())
                .as_deref(),
            Some("23514")
        );

        // Erasing the history would erase the evidence of the drift.
        let refused = sqlx::query("DELETE FROM company_quality_ratchet WHERE company_id = $1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect_err("bound history must be append-only");
        assert!(
            refused.as_database_error().is_some(),
            "expected a database refusal, got {refused}"
        );

        // But erasing the COMPANY must still work: an audit table about a
        // company cannot be what blocks that company's right to erasure.
        sqlx::query("DELETE FROM companies WHERE id = $1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("company erasure must cascade through the ratchet tables");
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_quality_ratchet WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(remaining, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn editing_the_eval_pack_is_recorded_and_does_not_silently_clear_the_bar(pool: PgPool) {
        let company_id = seed_company(&pool, "ratchet-instrument").await;
        observe(
            &pool,
            company_id,
            METRIC_MEAN_SCORE,
            "",
            true,
            0.91,
            None,
            json!({}),
        )
        .await
        .expect("establish");

        assert!(
            matches!(
                evaluate(&pool, company_id, METRIC_MEAN_SCORE, "", true, 0.60, 0.05)
                    .await
                    .expect("verdict"),
                BoundVerdict::Below { .. }
            ),
            "0.60 is below a 0.91 bound less tolerance"
        );

        // Change the instrument out from under the bound.
        sqlx::query(
            r#"INSERT INTO company_eval_packs (company_id, label, persona, prompt, scorer, kpis, threshold, weight)
               VALUES ($1, 'easier', 'p', 'q', 'task_state', '{}'::jsonb, 0.1, 1.0)"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("edit packs");

        let verdict = evaluate(&pool, company_id, METRIC_MEAN_SCORE, "", true, 0.60, 0.05)
            .await
            .expect("verdict");
        // The old bound no longer applies — but the candidate must not read as
        // passing, or "edit the packs" becomes the cheapest way to clear a bad
        // result.
        assert!(
            matches!(verdict, BoundVerdict::NoComparableEvidence { .. }),
            "expected a carried-but-unverified claim, got {verdict:?}"
        );
        assert!(!verdict.passes());

        // And the edit itself is on the record, naming what it retired.
        let (previous, invalidated): (Option<String>, Value) = sqlx::query_as(
            r#"SELECT previous_hash, invalidated_bounds
                 FROM company_eval_instrument_log
                WHERE company_id = $1 AND previous_hash IS NOT NULL
                ORDER BY changed_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("instrument change logged");
        assert!(previous.is_some());
        assert_eq!(
            invalidated[0]["bound_value"].as_f64(),
            Some(0.91),
            "the log must name the bound the edit retired: {invalidated}"
        );

        let receipts: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
                WHERE company_id = $1 AND action = 'eval_instrument_changed'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert!(receipts >= 1, "instrument change must leave a receipt");
    }

    #[test]
    fn below_the_floor_reports_the_bound_it_would_have_moved() {
        let verdict = BoundVerdict::Below {
            bound: 0.90,
            floor: 0.85,
            value: 0.80,
        };
        assert!(!verdict.passes());
        let evidence = verdict.as_evidence();
        assert_eq!(evidence["state"], "below_floor");
        assert_eq!(evidence["bound"], 0.90);
    }
}
