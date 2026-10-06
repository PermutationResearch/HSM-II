//! Dead Star Protocol — preserve departed contributors' judgment as permanent reviewers,
//! with a local royalty ledger feeding any external settlement channel (Solana / Base /
//! payroll / foundation grant).
//!
//! Statica describes this as on-chain royalties; we keep the **ledger** as the source of
//! truth in Postgres and treat settlement as a separate concern that can be wired to any
//! mechanism — the schema's `beneficiary_meta` and `settlement_meta` JSONB columns carry
//! whatever the chosen channel needs (Solana address, ENS, payroll vendor ID, etc.).
//!
//! Routes:
//!   GET  /api/company/companies/:id/dead-star/contributors
//!   POST /api/company/companies/:id/dead-star/contributors
//!   PATCH /api/company/companies/:id/dead-star/contributors/:contrib_id
//!   POST /api/company/companies/:id/dead-star/contributors/:contrib_id/review
//!   POST /api/company/companies/:id/dead-star/contributors/:contrib_id/accrue
//!   GET  /api/company/companies/:id/dead-star/royalty-ledger
//!   POST /api/company/dead-star/royalty-events/:event_id/settle

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

// ── Contributor rows ──────────────────────────────────────────────────────────

#[derive(sqlx::FromRow, Serialize)]
struct ContributorRow {
    id: Uuid,
    company_id: Uuid,
    contributor_name: String,
    role: Option<String>,
    departed_at: Option<chrono::DateTime<chrono::Utc>>,
    judgment_corpus: String,
    beneficiary_meta: SqlxJson<Value>,
    royalty_rate_bps: i32,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

fn contributor_to_json(r: &ContributorRow) -> Value {
    json!({
        "id": r.id,
        "company_id": r.company_id,
        "contributor_name": r.contributor_name,
        "role": r.role,
        "departed_at": r.departed_at.map(|d| d.to_rfc3339()),
        "judgment_corpus": r.judgment_corpus,
        "beneficiary_meta": r.beneficiary_meta.0,
        "royalty_rate_bps": r.royalty_rate_bps,
        "royalty_rate_pct": (r.royalty_rate_bps as f64) / 100.0,
        "status": r.status,
        "created_at": r.created_at.to_rfc3339(),
        "updated_at": r.updated_at.to_rfc3339(),
    })
}

// ── Create / list ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct CreateContributorBody {
    contributor_name: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    departed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    judgment_corpus: Option<String>,
    #[serde(default)]
    beneficiary_meta: Value,
    #[serde(default)]
    royalty_rate_bps: Option<i32>,
}

/// `POST /api/company/companies/:company_id/dead-star/contributors`
async fn create_contributor(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateContributorBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let name = body.contributor_name.trim();
    if name.is_empty() || name.len() > 200 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "contributor_name required (≤ 200 chars)" })),
        ));
    }
    let rate = body.royalty_rate_bps.unwrap_or(0);
    if !(0..=10_000).contains(&rate) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "royalty_rate_bps must be in [0, 10000]" })),
        ));
    }
    let beneficiary = if body.beneficiary_meta.is_null() {
        json!({})
    } else {
        body.beneficiary_meta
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
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, ContributorRow>(
        r#"INSERT INTO dead_star_contributors
            (company_id, contributor_name, role, departed_at, judgment_corpus, beneficiary_meta, royalty_rate_bps)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id, company_id, contributor_name, role, departed_at, judgment_corpus,
                     beneficiary_meta, royalty_rate_bps, status, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(body.role)
    .bind(body.departed_at)
    .bind(body.judgment_corpus.unwrap_or_default())
    .bind(&beneficiary)
    .bind(rate)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        let msg = e.to_string();
        let status = if msg.contains("duplicate") || msg.contains("unique") {
            StatusCode::CONFLICT
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        (status, Json(json!({ "error": msg })))
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dead_star_contributor_created",
        "dead_star_contributor",
        &row.id.to_string(),
        json!({
            "schema": "company_os.dead_star_contributor_created.v1",
            "contributor_name": name,
            "royalty_rate_bps": rate,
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
    Ok(Json(json!({ "contributor": contributor_to_json(&row) })))
}

/// `GET /api/company/companies/:company_id/dead-star/contributors`
async fn list_contributors(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_as::<_, ContributorRow>(
        r#"SELECT id, company_id, contributor_name, role, departed_at, judgment_corpus,
                  beneficiary_meta, royalty_rate_bps, status, created_at, updated_at
           FROM dead_star_contributors
           WHERE company_id = $1
           ORDER BY status, contributor_name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let contributors: Vec<Value> = rows.iter().map(contributor_to_json).collect();
    Ok(Json(json!({
        "contributors": contributors,
        "total": contributors.len(),
    })))
}

// ── Update ────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct PatchContributorBody {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    judgment_corpus: Option<String>,
    #[serde(default)]
    beneficiary_meta: Option<Value>,
    #[serde(default)]
    royalty_rate_bps: Option<i32>,
    #[serde(default)]
    status: Option<String>,
}

/// `PATCH /api/company/companies/:company_id/dead-star/contributors/:contrib_id`
async fn patch_contributor(
    State(st): State<ConsoleState>,
    Path((company_id, contrib_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PatchContributorBody>,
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
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, ContributorRow>(
        r#"UPDATE dead_star_contributors
           SET role = COALESCE($3, role),
               judgment_corpus = COALESCE($4, judgment_corpus),
               beneficiary_meta = COALESCE($5, beneficiary_meta),
               royalty_rate_bps = COALESCE($6, royalty_rate_bps),
               status = COALESCE($7, status),
               updated_at = now()
           WHERE company_id = $1 AND id = $2
           RETURNING id, company_id, contributor_name, role, departed_at, judgment_corpus,
                     beneficiary_meta, royalty_rate_bps, status, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(contrib_id)
    .bind(body.role)
    .bind(body.judgment_corpus)
    .bind(body.beneficiary_meta)
    .bind(body.royalty_rate_bps)
    .bind(body.status)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "contributor not found" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dead_star_contributor_updated",
        "dead_star_contributor",
        &row.id.to_string(),
        json!({
            "schema": "company_os.dead_star_contributor_updated.v1",
            "status": row.status,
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
    Ok(Json(json!({ "contributor": contributor_to_json(&row) })))
}

// ── Review (deterministic heuristic against preserved corpus) ─────────────────

#[derive(Deserialize)]
struct ReviewBody {
    task_id: Uuid,
    #[serde(default)]
    work_summary: Option<String>,
}

/// `POST /api/company/companies/:company_id/dead-star/contributors/:contrib_id/review`
///
/// Returns a verdict by scoring the task's text against the preserved corpus.
/// The current implementation is a transparent rule-based scorer (keyword overlap +
/// flagged-phrase detection) — small, deterministic, no model dependency.
/// Higher-fidelity verdicts can be layered on by a downstream LLM call without
/// changing this endpoint's contract.
async fn review_with_contributor(
    State(st): State<ConsoleState>,
    Path((company_id, contrib_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ReviewBody>,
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
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let contributor = sqlx::query_as::<_, ContributorRow>(
        r#"SELECT id, company_id, contributor_name, role, departed_at, judgment_corpus,
                  beneficiary_meta, royalty_rate_bps, status, created_at, updated_at
           FROM dead_star_contributors
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(contrib_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "contributor not found" })),
        )
    })?;

    if contributor.status != "active" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": format!("contributor status is '{}'", contributor.status) })),
        ));
    }

    // Pull the task text (title + spec) for comparison
    let task = sqlx::query_as::<_, (String, Option<String>)>(
        r#"SELECT title, specification FROM tasks WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(body.task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        )
    })?;

    let task_text = format!(
        "{}\n{}\n{}",
        task.0,
        task.1.unwrap_or_default(),
        body.work_summary.unwrap_or_default()
    );

    let verdict = compute_verdict(&contributor.judgment_corpus, &task_text);

    // Record the review as an event in the ledger (zero-amount unless caller accrues)
    let event_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO dead_star_royalty_events
            (company_id, contributor_id, task_id, event_kind, verdict, amount_usd)
           VALUES ($1, $2, $3, 'review', $4, 0)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(contributor.id)
    .bind(body.task_id)
    .bind(&verdict.verdict)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dead_star_review_recorded",
        "dead_star_royalty_event",
        &event_id.to_string(),
        json!({
            "schema": "company_os.dead_star_review_recorded.v1",
            "contributor_id": contributor.id,
            "task_id": body.task_id,
            "verdict": &verdict.verdict,
            "score": verdict.score,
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
    Ok(Json(json!({
        "event_id": event_id,
        "contributor": contributor_to_json(&contributor),
        "verdict": verdict.verdict,
        "score": verdict.score,
        "matched_phrases": verdict.matched_phrases,
        "flagged_phrases": verdict.flagged_phrases,
    })))
}

struct Verdict {
    verdict: String,
    score: f64,
    matched_phrases: Vec<String>,
    flagged_phrases: Vec<String>,
}

/// Scan `task_text` against the contributor's `corpus`:
///   - Lines starting with `!` are red flags (presence in task → veto)
///   - Lines starting with `+` are positive patterns (presence → approval signal)
///   - Other lines are weighted by keyword overlap
fn compute_verdict(corpus: &str, task_text: &str) -> Verdict {
    let task_lower = task_text.to_lowercase();
    let mut matched = Vec::new();
    let mut flagged = Vec::new();
    let mut positive = 0.0;
    let mut total = 0.0;

    for raw in corpus.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(flag_text) = line.strip_prefix('!') {
            let needle = flag_text.trim().to_lowercase();
            if !needle.is_empty() && task_lower.contains(&needle) {
                flagged.push(flag_text.trim().to_string());
            }
            continue;
        }
        let (weight, phrase) = if let Some(p) = line.strip_prefix('+') {
            (2.0_f64, p.trim().to_lowercase())
        } else {
            (1.0_f64, line.to_lowercase())
        };
        if phrase.is_empty() {
            continue;
        }
        total += weight;
        if task_lower.contains(&phrase) {
            positive += weight;
            matched.push(line.trim_start_matches('+').trim().to_string());
        }
    }

    let score = if total > 0.0 { positive / total } else { 0.0 };
    let verdict = if !flagged.is_empty() {
        "veto"
    } else if score >= 0.66 {
        "approve"
    } else if score >= 0.33 {
        "approve_with_notes"
    } else {
        "request_changes"
    }
    .to_string();

    Verdict {
        verdict,
        score,
        matched_phrases: matched,
        flagged_phrases: flagged,
    }
}

// ── Manual accrual (book a royalty against a contributor) ─────────────────────

#[derive(Deserialize)]
struct AccrueBody {
    amount_usd: f64,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    event_kind: Option<String>, // 'reference' | 'manual' (defaults to 'manual')
}

/// `POST /api/company/companies/:company_id/dead-star/contributors/:contrib_id/accrue`
async fn accrue_royalty(
    State(st): State<ConsoleState>,
    Path((company_id, contrib_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AccrueBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if !(body.amount_usd >= 0.0 && body.amount_usd.is_finite()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "amount_usd must be a non-negative finite number" })),
        ));
    }
    let kind = body.event_kind.unwrap_or_else(|| "manual".into());
    if !["reference", "manual"].contains(&kind.as_str()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "event_kind must be 'reference' or 'manual'" })),
        ));
    }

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
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let contributor_exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM dead_star_contributors WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(contrib_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if contributor_exists.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "contributor not found" })),
        ));
    }
    let event_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO dead_star_royalty_events
            (company_id, contributor_id, task_id, event_kind, verdict, amount_usd, settlement_meta)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(contrib_id)
    .bind(body.task_id)
    .bind(&kind)
    .bind(body.note)
    .bind(body.amount_usd)
    .bind(json!({}))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dead_star_royalty_accrued",
        "dead_star_royalty_event",
        &event_id.to_string(),
        json!({
            "schema": "company_os.dead_star_royalty_accrued.v1",
            "contributor_id": contrib_id,
            "task_id": body.task_id,
            "amount_usd": body.amount_usd,
            "event_kind": &kind,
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
    Ok(Json(json!({ "event_id": event_id })))
}

// ── Ledger ────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct LedgerQuery {
    #[serde(default)]
    contributor_id: Option<Uuid>,
    #[serde(default)]
    settlement_status: Option<String>,
}

/// `GET /api/company/companies/:company_id/dead-star/royalty-ledger`
async fn royalty_ledger(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LedgerQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    #[derive(sqlx::FromRow)]
    struct EventRow {
        id: Uuid,
        contributor_id: Uuid,
        contributor_name: String,
        task_id: Option<Uuid>,
        event_kind: String,
        verdict: Option<String>,
        amount_usd: sqlx::types::BigDecimal,
        settlement_status: String,
        settlement_meta: SqlxJson<Value>,
        created_at: chrono::DateTime<chrono::Utc>,
        settled_at: Option<chrono::DateTime<chrono::Utc>>,
    }

    let rows = sqlx::query_as::<_, EventRow>(
        r#"SELECT e.id, e.contributor_id, c.contributor_name, e.task_id, e.event_kind,
                  e.verdict, e.amount_usd, e.settlement_status, e.settlement_meta,
                  e.created_at, e.settled_at
           FROM dead_star_royalty_events e
           JOIN dead_star_contributors c ON c.id = e.contributor_id
           WHERE e.company_id = $1
             AND ($2::uuid IS NULL OR e.contributor_id = $2)
             AND ($3::text IS NULL OR e.settlement_status = $3)
           ORDER BY e.created_at DESC
           LIMIT 500"#,
    )
    .bind(company_id)
    .bind(q.contributor_id)
    .bind(q.settlement_status.as_deref())
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    use std::str::FromStr;
    let mut events = Vec::with_capacity(rows.len());
    let mut total_pending = sqlx::types::BigDecimal::from_str("0").unwrap();
    let mut total_settled = sqlx::types::BigDecimal::from_str("0").unwrap();
    for r in &rows {
        match r.settlement_status.as_str() {
            "pending" => total_pending += &r.amount_usd,
            "settled" => total_settled += &r.amount_usd,
            _ => {}
        }
        events.push(json!({
            "id": r.id,
            "contributor_id": r.contributor_id,
            "contributor_name": r.contributor_name,
            "task_id": r.task_id,
            "event_kind": r.event_kind,
            "verdict": r.verdict,
            "amount_usd": r.amount_usd.to_string(),
            "settlement_status": r.settlement_status,
            "settlement_meta": r.settlement_meta.0,
            "created_at": r.created_at.to_rfc3339(),
            "settled_at": r.settled_at.map(|d| d.to_rfc3339()),
        }));
    }

    Ok(Json(json!({
        "events": events,
        "total_events": rows.len(),
        "totals_usd": {
            "pending": total_pending.to_string(),
            "settled": total_settled.to_string(),
        },
    })))
}

// ── Settlement marker ─────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct SettleBody {
    #[serde(default)]
    settlement_meta: Value,
}

/// `POST /api/company/dead-star/royalty-events/:event_id/settle`
///
/// Marks an event as settled and stores any payout metadata (tx hash, payroll batch ID,
/// etc.) in `settlement_meta`. Settlement itself happens outside this service.
async fn settle_event(
    State(st): State<ConsoleState>,
    Path(event_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SettleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Resolve the tenant without retaining a row lock, then repeat the authoritative
    // company binding inside the canonical handler-owned transaction below. This keeps
    // the required lock order (company authority before mutable rows) for a route whose
    // path carries only the global event id.
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM dead_star_royalty_events WHERE id=$1")
            .bind(event_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "royalty event not found" })),
                )
            })?;
    admission.require_company(company_id)?;

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let settlement_meta = if body.settlement_meta.is_null() {
        json!({})
    } else {
        body.settlement_meta
    };
    let updated = sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE dead_star_royalty_events
           SET settlement_status = 'settled',
               settled_at = now(),
               settlement_meta = CASE WHEN $2::jsonb = '{}'::jsonb THEN settlement_meta ELSE $2 END
           WHERE id = $1 AND company_id=$3 AND settlement_status = 'pending'
           RETURNING id"#,
    )
    .bind(event_id)
    .bind(&settlement_meta)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if updated.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "event not found or already settled" })),
        ));
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dead_star_royalty_event_settled",
        "dead_star_royalty_event",
        &event_id.to_string(),
        json!({
            "schema": "company_os.dead_star_royalty_event_settled.v1",
            "settlement_meta": &settlement_meta,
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

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/dead-star/contributors",
            get(list_contributors).post(create_contributor),
        )
        .route(
            "/api/company/companies/:company_id/dead-star/contributors/:contrib_id",
            patch(patch_contributor),
        )
        .route(
            "/api/company/companies/:company_id/dead-star/contributors/:contrib_id/review",
            post(review_with_contributor),
        )
        .route(
            "/api/company/companies/:company_id/dead-star/contributors/:contrib_id/accrue",
            post(accrue_royalty),
        )
        .route(
            "/api/company/companies/:company_id/dead-star/royalty-ledger",
            get(royalty_ledger),
        )
        .route(
            "/api/company/dead-star/royalty-events/:event_id/settle",
            post(settle_event),
        )
}
