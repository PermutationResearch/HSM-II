//! Sentinel hierarchical security memory — HSM-II side.
//!
//! Receives structured events from the Sentinel TypeScript service, persists three levels
//! of security memory, and serves heuristic policy recommendations back to Sentinel.
//!
//! ## Integration boundary
//!
//! ```text
//! Sentinel → HSM-II
//!   POST /api/company/companies/:company_id/sentinel/events
//!   POST /api/company/companies/:company_id/sentinel/baseline
//!
//! HSM-II → Sentinel
//!   GET  /api/company/companies/:company_id/sentinel/recommendations
//!   POST /api/company/companies/:company_id/sentinel/do-not-revert-check
//!
//! Operator / dashboard
//!   GET  /api/company/companies/:company_id/sentinel/patterns
//!   GET  /api/company/companies/:company_id/sentinel/policy-audit
//! ```
//!
//! ## Recommendation engine (five steps, no LLM required at MVP)
//!
//! 1. **Bandit health** — if `sentinel_tenant_baseline.bandit_oscillating`, the policy
//!    structure can't find a stable optimum; recommend a structural change, not a nudge.
//! 2. **Recurrence scan** — resolved patterns with `recurrence_count > 0` mean the fix
//!    was incomplete; recommend tightening the original resolution.
//! 3. **Baseline staleness** — if the baseline hasn't been refreshed in >48h all relative
//!    thresholds are calibrated against stale traffic; flag before any policy change.
//! 4. **Cross-tenant pre-warm** — active `sentinel_global_signatures` not yet seen by
//!    this tenant → recommend proactive adjustment before the attack arrives.
//! 5. **do_not_revert guard** — any patch that reverses a field protected by a
//!    `do_not_revert` audit entry is blocked and surfaced separately.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::FromRow;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::no_db;
use crate::console::ConsoleState;

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/sentinel/events",
            post(post_sentinel_event),
        )
        .route(
            "/api/company/companies/:company_id/sentinel/baseline",
            post(post_baseline_snapshot),
        )
        .route(
            "/api/company/companies/:company_id/sentinel/recommendations",
            get(get_recommendations),
        )
        .route(
            "/api/company/companies/:company_id/sentinel/do-not-revert-check",
            post(post_do_not_revert_check),
        )
        .route(
            "/api/company/companies/:company_id/sentinel/patterns",
            get(list_patterns),
        )
        .route(
            "/api/company/companies/:company_id/sentinel/policy-audit",
            get(list_policy_audit),
        )
}

// ── Inbound event types (Sentinel → HSM-II) ───────────────────────────────────

/// All event types Sentinel can send.
#[derive(Debug, Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
enum SentinelEventBody {
    /// An attack pattern has been observed (not yet resolved).
    PatternDetected(PatternDetectedPayload),
    /// A previously active attack pattern has stopped.
    PatternResolved(PatternResolvedPayload),
    /// A policy mutation was applied in Sentinel (write interceptor).
    PolicyChanged(PolicyChangedPayload),
    /// Periodic bandit convergence status report from `bandit.ts`.
    BanditStatus(BanditStatusPayload),
}

#[derive(Debug, Deserialize)]
struct PatternDetectedPayload {
    pattern_type: String,
    fingerprint: String,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    raw: Value,
}

#[derive(Debug, Deserialize)]
struct PatternResolvedPayload {
    pattern_type: String,
    fingerprint: String,
    /// The policy delta that stopped the attack: [{field, from, to}]
    resolved_by: Value,
    /// Mark the resolution fields as do_not_revert.
    #[serde(default)]
    do_not_revert: bool,
    #[serde(default)]
    raw: Value,
}

#[derive(Debug, Deserialize)]
struct PolicyChangedPayload {
    changed_by: String,
    policy_before: Value,
    policy_after: Value,
    /// Computed diff: [{field, from, to}]
    diff: Value,
    #[serde(default)]
    rationale: Option<String>,
    /// Pattern memory IDs this change was motivated by.
    #[serde(default)]
    pattern_ids: Vec<Uuid>,
    #[serde(default)]
    do_not_revert: bool,
}

#[derive(Debug, Deserialize)]
struct BanditStatusPayload {
    /// UCB1 reward variance across surcharge arms.
    arm_variance: f64,
    /// True if the bandit has been oscillating rather than converging.
    oscillating: bool,
}

// ── Outbound recommendation types (HSM-II → Sentinel) ────────────────────────

#[derive(Debug, Serialize)]
pub struct PolicyRecommendation {
    pub tenant_id: Uuid,
    pub generated_at: DateTime<Utc>,
    pub priority: RecommendationPriority,
    /// Proposed policy patches, in priority order.
    pub patches: Vec<PolicyPatch>,
    /// Patches the engine considered but blocked due to do_not_revert.
    pub blocked: Vec<BlockedChange>,
    /// Human-readable incident narrative (templated, no LLM).
    pub narrative: String,
    /// Estimated false-positive rate impact of applying all patches (0..1).
    pub estimated_fp_rate_delta: f64,
    /// Engine confidence in this recommendation (0..1).
    pub confidence: f64,
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationPriority {
    Routine,
    High,
    Critical,
}

#[derive(Debug, Serialize, Clone)]
pub struct PolicyPatch {
    /// e.g. "challengeThreshold"
    pub field: String,
    pub current_value: Value,
    pub recommended_value: Value,
    pub rationale: String,
    /// Which pattern_memory entry this patch addresses (if any).
    pub pattern_id: Option<Uuid>,
    /// False in Active tier; operator-configurable in Managed tier.
    pub requires_sign_off: bool,
}

#[derive(Debug, Serialize)]
pub struct BlockedChange {
    pub field: String,
    pub proposed_value: Value,
    pub blocked_reason: String,
    /// The audit entry that set do_not_revert on this field.
    pub audit_id: Uuid,
    pub audit_changed_at: DateTime<Utc>,
}

// ── do_not_revert check types ─────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct DoNotRevertCheckRequest {
    proposed_diff: Vec<ProposedPatch>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
struct ProposedPatch {
    field: String,
    from: Value,
    to: Value,
}

#[derive(Debug, Serialize)]
struct DoNotRevertCheckResponse {
    allowed: Vec<ProposedPatch>,
    blocked: Vec<BlockedChange>,
}

// ── DB row types ──────────────────────────────────────────────────────────────

#[derive(FromRow)]
struct PatternRow {
    id: Uuid,
    pattern_type: String,
    fingerprint: String,
    first_seen_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    occurrence_count: i32,
    resolved: bool,
    resolved_by: Option<SqlxJson<Value>>,
    recurrence_count: i32,
    do_not_revert: bool,
    confidence: f64,
}

#[derive(FromRow)]
struct AuditRow {
    id: Uuid,
    changed_at: DateTime<Utc>,
    changed_by: String,
    diff: SqlxJson<Value>,
    rationale: Option<String>,
    do_not_revert: bool,
    outcome: Option<SqlxJson<Value>>,
}

#[derive(FromRow)]
#[allow(dead_code)] // FromRow populates all fields; some used only in queries, not Rust code
struct BaselineRow {
    updated_at: DateTime<Utc>,
    p50_req_per_min: Option<f64>,
    p95_req_per_min: Option<f64>,
    bandit_arm_variance: Option<f64>,
    bandit_oscillating: bool,
    bandit_updated_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
#[allow(dead_code)]
struct GlobalSigRow {
    id: Uuid,
    pattern_type: String,
    fingerprint: String,
    tenant_count: i32,
    resolved_by: Option<SqlxJson<Value>>,
}

// ── Handlers ──────────────────────────────────────────────────────────────────

async fn post_sentinel_event(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Deserialize tagged union
    let event: SentinelEventBody = serde_json::from_value(body).map_err(|e| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": format!("invalid event body: {e}") })),
        )
    })?;

    let mut tx = pool.begin().await.map_err(db_err)?;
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
    match event {
        SentinelEventBody::PatternDetected(p) => {
            let fp = p.fingerprint.clone();
            let pt = p.pattern_type.clone();
            handle_pattern_detected_tx(&mut tx, company_id, p).await?;
            emit_governance_tx(
                &mut tx,
                company_id,
                "sentinel",
                "pattern_detected",
                "sentinel_pattern",
                &fp,
                json!({"pattern_type": pt}),
                "info",
            )
            .await;
            tx.commit().await.map_err(db_err)?;
            Ok(Json(json!({ "ok": true, "event": "pattern_detected" })))
        }
        SentinelEventBody::PatternResolved(p) => {
            let fp = p.fingerprint.clone();
            let pt = p.pattern_type.clone();
            let dnr = p.do_not_revert;
            let pattern_id = handle_pattern_resolved_tx(&mut tx, company_id, p).await?;
            emit_governance_tx(
                &mut tx,
                company_id,
                "sentinel",
                "pattern_resolved",
                "sentinel_pattern",
                &pattern_id.to_string(),
                json!({"pattern_type": pt, "fingerprint": fp, "do_not_revert": dnr}),
                "info",
            )
            .await;
            tx.commit().await.map_err(db_err)?;
            // Best-effort cross-tenant signature promotion, run in its own
            // transaction after the pattern_resolved write has committed: it
            // used to share `tx`, so any error inside it (e.g. a lock
            // conflict on the shared sentinel_global_signatures upsert)
            // aborted the whole transaction and rolled back the legitimate
            // pattern_resolved write it was meant to merely follow.
            promote_cross_tenant_signatures(pool, company_id).await;
            Ok(Json(
                json!({ "ok": true, "event": "pattern_resolved", "pattern_id": pattern_id }),
            ))
        }
        SentinelEventBody::PolicyChanged(p) => {
            let changed_by = p.changed_by.clone();
            let dnr = p.do_not_revert;
            let audit_id = handle_policy_changed_tx(&mut tx, company_id, p).await?;
            emit_governance_tx(
                &mut tx,
                company_id,
                &changed_by,
                "sentinel_policy_changed",
                "sentinel_policy_audit",
                &audit_id.to_string(),
                json!({"do_not_revert": dnr}),
                if dnr { "warning" } else { "info" },
            )
            .await;
            tx.commit().await.map_err(db_err)?;
            Ok(Json(
                json!({ "ok": true, "event": "policy_changed", "audit_id": audit_id }),
            ))
        }
        SentinelEventBody::BanditStatus(p) => {
            let oscillating = p.oscillating;
            handle_bandit_status_tx(&mut tx, company_id, p).await?;
            if oscillating {
                emit_governance(
                    pool,
                    company_id,
                    "sentinel_bandit",
                    "bandit_oscillating",
                    "sentinel_baseline",
                    &company_id.to_string(),
                    json!({"oscillating": true}),
                    "warning",
                )
                .await;
            }
            tx.commit().await.map_err(db_err)?;
            Ok(Json(json!({ "ok": true, "event": "bandit_status" })))
        }
    }
}

async fn post_baseline_snapshot(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BaselineSnapshot>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO sentinel_tenant_baseline
           (company_id, updated_at, p50_req_per_min, p95_req_per_min,
            domain_fingerprint, trusted_agent_ids, baseline_window_days)
           VALUES ($1, now(), $2, $3, $4, $5, $6)
           ON CONFLICT (company_id) DO UPDATE SET
               updated_at           = now(),
               p50_req_per_min      = EXCLUDED.p50_req_per_min,
               p95_req_per_min      = EXCLUDED.p95_req_per_min,
               domain_fingerprint   = EXCLUDED.domain_fingerprint,
               trusted_agent_ids    = EXCLUDED.trusted_agent_ids,
               baseline_window_days = EXCLUDED.baseline_window_days"#,
    )
    .bind(company_id)
    .bind(body.p50_req_per_min)
    .bind(body.p95_req_per_min)
    .bind(SqlxJson(&body.domain_fingerprint))
    .bind(&body.trusted_agent_ids)
    .bind(body.baseline_window_days.unwrap_or(14))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "sentinel_baseline_updated",
        "sentinel_baseline",
        &company_id.to_string(),
        json!({
            "p50_req_per_min": body.p50_req_per_min,
            "p95_req_per_min": body.p95_req_per_min,
            "domain_fingerprint": &body.domain_fingerprint,
            "trusted_agent_ids": &body.trusted_agent_ids,
            "baseline_window_days": body.baseline_window_days.unwrap_or(14),
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_recommendations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rec = run_recommendation_engine(pool, company_id)
        .await
        .map_err(db_err)?;

    Ok(Json(json!({ "recommendation": rec })))
}

async fn post_do_not_revert_check(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<DoNotRevertCheckRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let response = check_do_not_revert(pool, company_id, body.proposed_diff)
        .await
        .map_err(db_err)?;

    Ok(Json(json!(response)))
}

#[derive(Deserialize)]
struct ListPatternsQuery {
    #[serde(default)]
    resolved: Option<bool>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_patterns(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListPatternsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);

    let rows: Vec<PatternRow> = match q.resolved {
        Some(r) => {
            sqlx::query_as::<_, PatternRow>(
                r#"SELECT id, pattern_type, fingerprint, first_seen_at, last_seen_at,
                      occurrence_count, resolved, resolved_by, recurrence_count,
                      do_not_revert, confidence
               FROM sentinel_pattern_memory
               WHERE company_id = $1 AND resolved = $2
               ORDER BY last_seen_at DESC LIMIT $3"#,
            )
            .bind(company_id)
            .bind(r)
            .bind(limit)
            .fetch_all(pool)
            .await
        }

        None => {
            sqlx::query_as::<_, PatternRow>(
                r#"SELECT id, pattern_type, fingerprint, first_seen_at, last_seen_at,
                      occurrence_count, resolved, resolved_by, recurrence_count,
                      do_not_revert, confidence
               FROM sentinel_pattern_memory
               WHERE company_id = $1
               ORDER BY last_seen_at DESC LIMIT $2"#,
            )
            .bind(company_id)
            .bind(limit)
            .fetch_all(pool)
            .await
        }
    }
    .map_err(db_err)?;

    let out: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "pattern_type": r.pattern_type,
                "fingerprint": r.fingerprint,
                "first_seen_at": r.first_seen_at,
                "last_seen_at": r.last_seen_at,
                "occurrence_count": r.occurrence_count,
                "resolved": r.resolved,
                "resolved_by": r.resolved_by.map(|j| j.0),
                "recurrence_count": r.recurrence_count,
                "do_not_revert": r.do_not_revert,
                "confidence": r.confidence,
            })
        })
        .collect();

    Ok(Json(json!({ "patterns": out, "total": out.len() })))
}

#[derive(Deserialize)]
struct ListAuditQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_policy_audit(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListAuditQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);

    let rows: Vec<AuditRow> = sqlx::query_as::<_, AuditRow>(
        r#"SELECT id, changed_at, changed_by, diff, rationale, do_not_revert, outcome
           FROM sentinel_policy_audit
           WHERE company_id = $1
           ORDER BY changed_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let out: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "changed_at": r.changed_at,
                "changed_by": r.changed_by,
                "diff": r.diff.0,
                "rationale": r.rationale,
                "do_not_revert": r.do_not_revert,
                "outcome": r.outcome.map(|j| j.0),
            })
        })
        .collect();

    Ok(Json(json!({ "audit": out, "total": out.len() })))
}

// ── Event handlers (internal) ─────────────────────────────────────────────────

/// Transaction-bound core for handling a `pattern_detected` event, so an admitted route can commit
/// this work in the same transaction that revalidated its authority. There is no separate pool
/// wrapper: `post_sentinel_event`, the only caller, already owns the transaction it passes in.
async fn handle_pattern_detected_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    p: PatternDetectedPayload,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO sentinel_pattern_memory
           (company_id, pattern_type, fingerprint, confidence, raw_payload,
            first_seen_at, last_seen_at, occurrence_count)
           VALUES ($1, $2, $3, $4, $5, now(), now(), 1)
           ON CONFLICT (company_id, fingerprint) DO UPDATE SET
               last_seen_at     = now(),
               occurrence_count = sentinel_pattern_memory.occurrence_count + 1,
               -- if it was resolved before, it's recurring now
               recurrence_count = CASE
                   WHEN sentinel_pattern_memory.resolved THEN
                       sentinel_pattern_memory.recurrence_count + 1
                   ELSE sentinel_pattern_memory.recurrence_count
               END,
               resolved = FALSE"#,
    )
    .bind(company_id)
    .bind(&p.pattern_type)
    .bind(&p.fingerprint)
    .bind(p.confidence)
    .bind(SqlxJson(&p.raw))
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(())
}

/// Transaction-bound core for handling a `pattern_resolved` event, so an admitted route can commit
/// this work in the same transaction that revalidated its authority. There is no separate pool
/// wrapper: `post_sentinel_event`, the only caller, already owns the transaction it passes in.
async fn handle_pattern_resolved_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    p: PatternResolvedPayload,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    // Upsert the pattern as resolved.
    let pattern_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO sentinel_pattern_memory
           (company_id, pattern_type, fingerprint, resolved, resolved_by,
            do_not_revert, raw_payload, first_seen_at, last_seen_at)
           VALUES ($1, $2, $3, TRUE, $4, $5, $6, now(), now())
           ON CONFLICT (company_id, fingerprint) DO UPDATE SET
               resolved      = TRUE,
               resolved_by   = EXCLUDED.resolved_by,
               do_not_revert = EXCLUDED.do_not_revert,
               last_seen_at  = now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&p.pattern_type)
    .bind(&p.fingerprint)
    .bind(SqlxJson(&p.resolved_by))
    .bind(p.do_not_revert)
    .bind(SqlxJson(&p.raw))
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(pattern_id)
}

/// Transaction-bound core for handling a `policy_changed` event, so an admitted route can commit
/// this work in the same transaction that revalidated its authority. There is no separate pool
/// wrapper: `post_sentinel_event`, the only caller, already owns the transaction it passes in.
async fn handle_policy_changed_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    p: PolicyChangedPayload,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let audit_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO sentinel_policy_audit
           (company_id, changed_by, policy_before, policy_after, diff,
            rationale, pattern_ids, do_not_revert)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&p.changed_by)
    .bind(SqlxJson(&p.policy_before))
    .bind(SqlxJson(&p.policy_after))
    .bind(SqlxJson(&p.diff))
    .bind(p.rationale.as_deref())
    .bind(&p.pattern_ids)
    .bind(p.do_not_revert)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(audit_id)
}

/// Transaction-bound core for handling a `bandit_status` event, so an admitted route can commit
/// this work in the same transaction that revalidated its authority. There is no separate pool
/// wrapper: `post_sentinel_event`, the only caller, already owns the transaction it passes in.
async fn handle_bandit_status_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    p: BanditStatusPayload,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO sentinel_tenant_baseline
           (company_id, updated_at, bandit_arm_variance, bandit_oscillating, bandit_updated_at)
           VALUES ($1, now(), $2, $3, now())
           ON CONFLICT (company_id) DO UPDATE SET
               bandit_arm_variance = EXCLUDED.bandit_arm_variance,
               bandit_oscillating  = EXCLUDED.bandit_oscillating,
               bandit_updated_at   = now()"#,
    )
    .bind(company_id)
    .bind(p.arm_variance)
    .bind(p.oscillating)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(())
}

// ── Recommendation engine (five steps) ───────────────────────────────────────

async fn run_recommendation_engine(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<PolicyRecommendation, sqlx::Error> {
    let mut patches: Vec<PolicyPatch> = Vec::new();
    let mut narrative_parts: Vec<String> = Vec::new();
    let mut priority = RecommendationPriority::Routine;
    let mut confidence: f64 = 0.9;

    // ── Step 1: Bandit health ──────────────────────────────────────────────────

    let baseline: Option<BaselineRow> = sqlx::query_as::<_, BaselineRow>(
        r#"SELECT updated_at, p50_req_per_min, p95_req_per_min,
                  bandit_arm_variance, bandit_oscillating, bandit_updated_at
           FROM sentinel_tenant_baseline
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;

    if let Some(ref bl) = baseline {
        if bl.bandit_oscillating {
            priority = RecommendationPriority::High;
            let variance = bl.bandit_arm_variance.unwrap_or(0.0);
            narrative_parts.push(format!(
                "Your surcharge policy is oscillating rather than converging \
                 (UCB1 arm variance {variance:.3}). This means the current policy \
                 structure cannot express the optimal answer — parameter tuning alone \
                 won't fix it. A structural policy change is required: consider \
                 separating challenge and block thresholds into distinct tiers rather \
                 than a single scalar."
            ));
            patches.push(PolicyPatch {
                field: "policy_structure".into(),
                current_value: json!("single_threshold"),
                recommended_value: json!("tiered_thresholds"),
                rationale: format!(
                    "Bandit oscillating at variance {variance:.3}; scalar threshold \
                     cannot express optimal policy — switch to tiered structure."
                ),
                pattern_id: None,
                requires_sign_off: true,
            });
        }

        // Step 3: Baseline staleness (checked here while we have baseline in scope).
        // Only flag staleness if a real traffic baseline was ever written (p50 is not NULL).
        // A row created solely by a bandit_status event has p50=NULL and should not be
        // treated as a "fresh baseline" — it contains no traffic shape data.
        let has_real_baseline = bl.p50_req_per_min.is_some();
        let age_hours = (Utc::now() - bl.updated_at).num_hours();

        if !has_real_baseline {
            narrative_parts.push(
                "No traffic baseline has been submitted yet. Threshold calibration \
                 is running against defaults. Submit a baseline snapshot via \
                 POST /sentinel/baseline to enable drift detection and improve \
                 recommendation accuracy."
                    .into(),
            );
            confidence *= 0.6; // no baseline = low confidence in any threshold recommendation
        } else if age_hours > 48 {
            priority = higher_priority(priority, RecommendationPriority::High);
            narrative_parts.push(format!(
                "Traffic baseline is {age_hours}h stale (last updated {}). \
                 All relative thresholds are calibrated against outdated normal traffic. \
                 Refresh baseline before applying any policy changes to avoid \
                 miscalibrated false-positive rates.",
                bl.updated_at.format("%Y-%m-%d %H:%M UTC")
            ));
            confidence *= 0.75; // stale baseline = reduced confidence
        }
    }

    // ── Step 2: Pattern recurrence ────────────────────────────────────────────

    let recurring: Vec<PatternRow> = sqlx::query_as::<_, PatternRow>(
        r#"SELECT id, pattern_type, fingerprint, first_seen_at, last_seen_at,
                  occurrence_count, resolved, resolved_by, recurrence_count,
                  do_not_revert, confidence
           FROM sentinel_pattern_memory
           WHERE company_id = $1
             AND resolved = TRUE
             AND recurrence_count > 0
           ORDER BY recurrence_count DESC, last_seen_at DESC
           LIMIT 5"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    for pattern in &recurring {
        if pattern.recurrence_count > 0 {
            priority = higher_priority(priority, RecommendationPriority::High);

            let resolved_field =
                extract_first_resolved_field(pattern.resolved_by.as_ref().map(|j| &j.0));

            narrative_parts.push(format!(
                "The '{}' pattern (fingerprint: {}) recurred {} time(s) after being \
                 resolved on {}. The fix applied ({}) appears insufficient. \
                 Recommend tightening further.",
                pattern.pattern_type,
                truncate_safe(&pattern.fingerprint, 12),
                pattern.recurrence_count,
                pattern.last_seen_at.format("%Y-%m-%d"),
                resolved_field.as_deref().unwrap_or("unknown field"),
            ));

            if let Some(field) = resolved_field {
                let current =
                    extract_field_value(pattern.resolved_by.as_ref().map(|j| &j.0), &field, "to");
                patches.push(PolicyPatch {
                    field: field.clone(),
                    current_value: current.clone(),
                    recommended_value: tighten_value(&current),
                    rationale: format!(
                        "'{}' recurred {} time(s) after resolution — tighten {} further.",
                        pattern.pattern_type, pattern.recurrence_count, field
                    ),
                    pattern_id: Some(pattern.id),
                    requires_sign_off: true,
                });
            }
        }
    }

    // ── Step 4: Cross-tenant pre-warm ─────────────────────────────────────────

    let global_sigs: Vec<GlobalSigRow> = sqlx::query_as::<_, GlobalSigRow>(
        r#"SELECT gs.id, gs.pattern_type, gs.fingerprint, gs.tenant_count, gs.resolved_by
           FROM sentinel_global_signatures gs
           WHERE gs.active = TRUE
             AND NOT EXISTS (
                 SELECT 1 FROM sentinel_pattern_memory pm
                 WHERE pm.company_id = $1 AND pm.fingerprint = gs.fingerprint
             )
           ORDER BY gs.tenant_count DESC, gs.last_seen_at DESC
           LIMIT 3"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    for sig in &global_sigs {
        priority = higher_priority(priority, RecommendationPriority::High);
        narrative_parts.push(format!(
            "A '{}' attack pattern has hit {} other tenant(s) recently \
             and has not yet appeared in your traffic. Pre-emptive adjustment \
             recommended before it arrives.",
            sig.pattern_type, sig.tenant_count,
        ));

        if let Some(resolved_by) = &sig.resolved_by {
            let field = extract_first_resolved_field(Some(&resolved_by.0));
            if let Some(f) = field {
                let recommended = extract_field_value(Some(&resolved_by.0), &f, "to");
                patches.push(PolicyPatch {
                    field: f.clone(),
                    current_value: json!(null),
                    recommended_value: recommended,
                    rationale: format!(
                        "Pre-warm against '{}' pattern seen at {} other tenant(s). \
                         Canonical resolution: set {}.",
                        sig.pattern_type, sig.tenant_count, f
                    ),
                    pattern_id: None,
                    requires_sign_off: true,
                });
            }
        }
    }

    // No patches? Either all-clear or genuinely nothing to recommend.
    if patches.is_empty() && narrative_parts.is_empty() {
        narrative_parts.push(
            "No actionable issues detected. Policy is converged, no recurring patterns, \
             baseline is current, no cross-tenant threats pending."
                .into(),
        );
    }

    // ── Step 5: do_not_revert guard ───────────────────────────────────────────
    // Filter out any patches we generated that would touch a do_not_revert field.

    let protected_fields = fetch_protected_fields(pool, company_id).await?;
    let mut blocked: Vec<BlockedChange> = Vec::new();
    let allowed_patches: Vec<PolicyPatch> = patches
        .into_iter()
        .filter(|patch| {
            if let Some((audit_id, audit_changed_at)) = protected_fields.get(&patch.field) {
                blocked.push(BlockedChange {
                    field: patch.field.clone(),
                    proposed_value: patch.recommended_value.clone(),
                    blocked_reason: format!(
                        "Field '{}' is protected by a do_not_revert audit entry (id: {}, \
                         set {}). Override requires explicit sign-off.",
                        patch.field,
                        audit_id,
                        audit_changed_at.format("%Y-%m-%d %H:%M UTC"),
                    ),
                    audit_id: *audit_id,
                    audit_changed_at: *audit_changed_at,
                });
                false // filter out — goes to blocked
            } else {
                true
            }
        })
        .collect();

    if !blocked.is_empty() {
        narrative_parts.push(format!(
            "{} patch(es) were blocked by do_not_revert protection. \
             These changes would undo previously-confirmed fixes. \
             Explicit operator sign-off is required to override.",
            blocked.len()
        ));
    }

    // Lift to Critical if we have blocked + recurring simultaneously
    if !blocked.is_empty() && !recurring.is_empty() {
        priority = RecommendationPriority::Critical;
    }

    let narrative = narrative_parts.join("\n\n");

    let fp_delta = estimate_fp_delta(&allowed_patches);
    Ok(PolicyRecommendation {
        tenant_id: company_id,
        generated_at: Utc::now(),
        priority,
        patches: allowed_patches,
        blocked,
        narrative,
        estimated_fp_rate_delta: fp_delta,
        confidence,
    })
}

// ── do_not_revert check (standalone endpoint) ─────────────────────────────────

async fn check_do_not_revert(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    proposed: Vec<ProposedPatch>,
) -> Result<DoNotRevertCheckResponse, sqlx::Error> {
    let protected = fetch_protected_fields(pool, company_id).await?;
    let mut allowed = Vec::new();
    let mut blocked = Vec::new();

    for patch in proposed {
        if let Some((audit_id, audit_changed_at)) = protected.get(&patch.field) {
            blocked.push(BlockedChange {
                field: patch.field.clone(),
                proposed_value: patch.to.clone(),
                blocked_reason: format!(
                    "Field '{}' is protected (audit: {}, set {}).",
                    patch.field,
                    audit_id,
                    audit_changed_at.format("%Y-%m-%d %H:%M UTC"),
                ),
                audit_id: *audit_id,
                audit_changed_at: *audit_changed_at,
            });
        } else {
            allowed.push(patch);
        }
    }

    Ok(DoNotRevertCheckResponse { allowed, blocked })
}

// ── Cross-tenant signature promotion ─────────────────────────────────────────

/// Called after a `pattern_resolved` event. Checks whether the triggering
/// company's resolved fingerprints now appear in >=2 distinct tenants, and
/// if so promotes them to `sentinel_global_signatures`.
///
/// Scoped to only fingerprints belonging to `triggering_company_id` — avoids
/// a full table scan that would be expensive at scale.
/// Transaction-bound core of `promote_cross_tenant_signatures`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `promote_cross_tenant_signatures` is the best-effort
/// pool wrapper below, which runs this in its own transaction instead.
pub async fn promote_cross_tenant_signatures_tx(
    tx: &mut Transaction<'_, Postgres>,
    triggering_company_id: Uuid,
) -> Result<usize, sqlx::Error> {
    // Only check fingerprints that the triggering company has resolved —
    // those are the only ones whose cross-tenant count could have just changed.
    let candidates: Vec<(String, String, i64, Option<SqlxJson<Value>>)> = sqlx::query_as(
        r#"WITH triggering_fps AS (
               SELECT DISTINCT fingerprint
               FROM sentinel_pattern_memory
               WHERE company_id = $1 AND resolved = TRUE
           )
           SELECT pm.pattern_type,
                  pm.fingerprint,
                  COUNT(DISTINCT pm.company_id) AS tenant_count,
                  (SELECT pm2.resolved_by
                   FROM sentinel_pattern_memory pm2
                   WHERE pm2.fingerprint = pm.fingerprint
                     AND pm2.resolved = TRUE
                     AND pm2.resolved_by IS NOT NULL
                   ORDER BY pm2.last_seen_at DESC
                   LIMIT 1) AS canonical_resolution
           FROM sentinel_pattern_memory pm
           INNER JOIN triggering_fps tf ON tf.fingerprint = pm.fingerprint
           WHERE pm.resolved = TRUE
           GROUP BY pm.pattern_type, pm.fingerprint
           HAVING COUNT(DISTINCT pm.company_id) >= 2"#,
    )
    .bind(triggering_company_id)
    .fetch_all(&mut **tx)
    .await?;

    let count = candidates.len();

    for (pattern_type, fingerprint, tenant_count, resolved_by) in candidates {
        sqlx::query(
            r#"INSERT INTO sentinel_global_signatures
               (pattern_type, fingerprint, first_seen_at, last_seen_at, tenant_count, resolved_by, active)
               VALUES ($1, $2, now(), now(), $3, $4, TRUE)
               ON CONFLICT (fingerprint) DO UPDATE SET
                   last_seen_at = now(),
                   tenant_count = GREATEST(EXCLUDED.tenant_count,
                                           sentinel_global_signatures.tenant_count),
                   resolved_by  = COALESCE(EXCLUDED.resolved_by,
                                           sentinel_global_signatures.resolved_by),
                   active       = TRUE"#,
        )
        .bind(&pattern_type)
        .bind(&fingerprint)
        .bind(tenant_count as i32)
        .bind(resolved_by.as_ref().map(|j| SqlxJson(&j.0)))
        .execute(&mut **tx)
        .await?;
    }

    Ok(count)
}

/// Best-effort pool wrapper for [`promote_cross_tenant_signatures_tx`]. Runs
/// in its own transaction, separate from any caller's, so a failure here
/// (e.g. a lock conflict on the shared `sentinel_global_signatures` upsert)
/// cannot abort a caller's unrelated transaction. Errors are logged, not
/// propagated — callers treat this as fire-and-forget.
async fn promote_cross_tenant_signatures(pool: &sqlx::PgPool, triggering_company_id: Uuid) {
    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::warn!(target: "hsm.sentinel", company_id = %triggering_company_id, error = %e, "cross-tenant signature promotion: failed to begin transaction");
            return;
        }
    };
    if let Err(e) = promote_cross_tenant_signatures_tx(&mut tx, triggering_company_id).await {
        tracing::warn!(target: "hsm.sentinel", company_id = %triggering_company_id, error = %e, "cross-tenant signature promotion failed");
        return;
    }
    if let Err(e) = tx.commit().await {
        tracing::warn!(target: "hsm.sentinel", company_id = %triggering_company_id, error = %e, "cross-tenant signature promotion commit failed");
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct BaselineSnapshot {
    #[serde(default)]
    p50_req_per_min: Option<f64>,
    #[serde(default)]
    p95_req_per_min: Option<f64>,
    #[serde(default)]
    domain_fingerprint: Value,
    #[serde(default)]
    trusted_agent_ids: Vec<String>,
    #[serde(default)]
    baseline_window_days: Option<i32>,
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

/// Returns map of field_name → (audit_id, changed_at) for all do_not_revert fields
/// that appear in the diff of a `do_not_revert = true` audit entry.
async fn fetch_protected_fields(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<std::collections::HashMap<String, (Uuid, DateTime<Utc>)>, sqlx::Error> {
    let rows: Vec<(Uuid, DateTime<Utc>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id, changed_at, diff
           FROM sentinel_policy_audit
           WHERE company_id = $1 AND do_not_revert = TRUE
           ORDER BY changed_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let mut map = std::collections::HashMap::new();
    for (audit_id, changed_at, diff) in rows {
        if let Some(arr) = diff.0.as_array() {
            for entry in arr {
                if let Some(field) = entry.get("field").and_then(|v| v.as_str()) {
                    // First occurrence wins (most recent audit entry)
                    map.entry(field.to_string())
                        .or_insert((audit_id, changed_at));
                }
            }
        }
    }
    Ok(map)
}

/// Best-effort governance event write. Failures are swallowed — sentinel operations must
/// not fail because the governance log is temporarily unavailable.
/// Transaction-bound core of `emit_governance`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `emit_governance` remains a pool
/// wrapper so every existing caller is unchanged.
async fn emit_governance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    severity: &str,
) {
    let _ = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .bind(severity)
    .execute(&mut **tx)
    .await;
}

async fn emit_governance(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    severity: &str,
) {
    // Mirrors the original fire-and-forget contract: this returns `()`, so a failure to
    // begin or commit is swallowed exactly as the pool version always swallowed its insert.
    let Ok(mut tx) = pool.begin().await else {
        return;
    };
    emit_governance_tx(
        &mut tx,
        company_id,
        actor,
        action,
        subject_type,
        subject_id,
        payload,
        severity,
    )
    .await;
    let _ = tx.commit().await;
}

/// Truncate a string to at most `max_chars` characters without panicking on byte boundaries.
fn truncate_safe(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// Extract the first field name from a resolved_by delta array: [{field, from, to}, ...]
fn extract_first_resolved_field(resolved_by: Option<&Value>) -> Option<String> {
    resolved_by?
        .as_array()?
        .first()?
        .get("field")?
        .as_str()
        .map(str::to_string)
}

/// Extract the `key` ("from" or "to") value for a specific field from a delta array.
fn extract_field_value(resolved_by: Option<&Value>, field: &str, key: &str) -> Value {
    resolved_by
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|e| e.get("field").and_then(|f| f.as_str()) == Some(field))
        })
        .and_then(|e| e.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Heuristic: if the value is a float in (0, 1), nudge it down by 0.05.
/// If it's an integer, subtract 1 (minimum 1).
/// Falls back to returning the value unchanged.
fn tighten_value(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if (0.0..=1.0).contains(&f) {
                    let tightened = (f - 0.05_f64).max(0.05);
                    return json!(tightened);
                }
                if f > 1.0 {
                    return json!((f - 1.0).max(1.0));
                }
            }
            v.clone()
        }
        _ => v.clone(),
    }
}

/// Rough FP rate estimate: each patch that lowers a threshold adds ~1-2% FP risk.
fn estimate_fp_delta(patches: &[PolicyPatch]) -> f64 {
    let tightening_count = patches
        .iter()
        .filter(|p| {
            // "tightening" = recommended_value < current_value for numeric fields
            let cur = p.current_value.as_f64().unwrap_or(f64::MAX);
            let rec = p.recommended_value.as_f64().unwrap_or(f64::MAX);
            rec < cur
        })
        .count();
    (tightening_count as f64) * 0.015
}

fn higher_priority(a: RecommendationPriority, b: RecommendationPriority) -> RecommendationPriority {
    if b > a {
        b
    } else {
        a
    }
}
