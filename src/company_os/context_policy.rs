//! Context policy layer — role/phase-aware context budget allocation.
//!
//! Sits above the typed combinator controller and answers:
//! "Given who is asking and where the workflow is, what context budget rules apply?"
//!
//! Resolution order for a (role, phase) pair:
//!   1. Exact (role, phase) match — highest priority wins
//!   2. Exact role, wildcard phase ('*')
//!   3. Wildcard role ('*'), exact phase
//!   4. Full wildcard ('*', '*') — catch-all
//!
//! Tag semantics for scoring:
//!   - foreground_tags  → +2x base_score per matching tag (net 3x for a
//!                        single match, stacking further for multiple
//!                        matches; a base_score of 0 gets no boost, and
//!                        there is no forced inclusion in the kept top-k)
//!   - background_tags  → score multiplied by 0.5 (reduced rank)
//!   - discard_tags     → score = 0 and hard-excluded from the kept top-k

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

// ---------------------------------------------------------------------------
// DB row
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct PolicyRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub policy_name: String,
    pub role: String,
    pub workflow_phase: String,
    pub foreground_tags: Vec<String>,
    pub background_tags: Vec<String>,
    pub discard_tags: Vec<String>,
    pub keep_top_k: i32,
    pub chunk_chars: i32,
    pub max_tokens: Option<i32>,
    pub priority: i32,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Request / response shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreatePolicyBody {
    pub company_id: Uuid,
    pub policy_name: String,
    #[serde(default = "wildcard")]
    pub role: String,
    #[serde(default = "wildcard")]
    pub workflow_phase: String,
    #[serde(default)]
    pub foreground_tags: Vec<String>,
    #[serde(default)]
    pub background_tags: Vec<String>,
    #[serde(default)]
    pub discard_tags: Vec<String>,
    #[serde(default = "default_keep_top_k")]
    pub keep_top_k: i32,
    #[serde(default = "default_chunk_chars")]
    pub chunk_chars: i32,
    pub max_tokens: Option<i32>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub active: bool,
}

fn wildcard() -> String {
    "*".into()
}
fn default_keep_top_k() -> i32 {
    6
}
fn default_chunk_chars() -> i32 {
    3200
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub company_id: Uuid,
    #[serde(default)]
    pub active_only: bool,
}

#[derive(Debug, Deserialize)]
pub struct ResolveQuery {
    pub company_id: Uuid,
    pub role: String,
    pub phase: String,
}

#[derive(Debug, Deserialize)]
pub struct EvaluateBody {
    pub company_id: Uuid,
    pub role: String,
    pub phase: String,
    pub text: String,
    /// Optional override keyword list for scoring (default: auto-extracted)
    #[serde(default)]
    pub keywords: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct EvaluateResponse {
    pub policy: Option<PolicyRow>,
    pub original_chars: usize,
    pub reduced_chars: usize,
    pub chunk_count: usize,
    pub kept_chunks: usize,
    pub applied: bool,
    pub reduced_text: String,
    pub scoring_rationale: Vec<ChunkRationale>,
}

#[derive(Debug, Serialize)]
pub struct ChunkRationale {
    pub index: usize,
    pub kept: bool,
    pub base_score: i32,
    pub tag_adjustments: Vec<String>,
    pub effective_score: f64,
    pub discard_reason: Option<String>,
    pub preview: String,
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/context-policies",
            get(list_policies).post(create_policy),
        )
        .route("/api/company/context-policies/resolve", get(resolve_policy))
        .route(
            "/api/company/context-policies/evaluate",
            post(evaluate_policy),
        )
        .route(
            "/api/company/context-policies/:id",
            get(get_policy).put(update_policy).delete(delete_policy),
        )
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn create_policy(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreatePolicyBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    admission.require_company(body.company_id)?;
    validate_policy_sizing(body.chunk_chars, body.keep_top_k)?;
    let pool = require_pool(&st)?;

    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy):
    // the central guard releases before this handler runs, so serialization
    // and revalidation happen on THIS transaction.
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        body.company_id,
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
    let row = sqlx::query_as::<_, PolicyRow>(
        r#"
        INSERT INTO context_policies
            (company_id, policy_name, role, workflow_phase,
             foreground_tags, background_tags, discard_tags,
             keep_top_k, chunk_chars, max_tokens, priority, active)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
        RETURNING
            id, company_id, policy_name, role, workflow_phase,
            foreground_tags, background_tags, discard_tags,
            keep_top_k, chunk_chars, max_tokens, priority, active,
            created_at, updated_at
        "#,
    )
    .bind(body.company_id)
    .bind(body.policy_name)
    .bind(body.role)
    .bind(body.workflow_phase)
    .bind(&body.foreground_tags)
    .bind(&body.background_tags)
    .bind(&body.discard_tags)
    .bind(body.keep_top_k)
    .bind(body.chunk_chars)
    .bind(body.max_tokens)
    .bind(body.priority)
    .bind(body.active)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        body.company_id,
        &actor,
        "context_policy_created",
        "context_policy",
        &row.id.to_string(),
        json!({
            "policy_name": &row.policy_name,
            "role": &row.role,
            "workflow_phase": &row.workflow_phase,
            "active": row.active,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    Ok((StatusCode::CREATED, Json(json!(row))))
}

async fn list_policies(
    State(st): State<ConsoleState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let rows = if q.active_only {
        sqlx::query_as::<_, PolicyRow>(
            r#"
            SELECT id, company_id, policy_name, role, workflow_phase,
                   foreground_tags, background_tags, discard_tags,
                   keep_top_k, chunk_chars, max_tokens, priority, active,
                   created_at, updated_at
            FROM context_policies
            WHERE company_id = $1 AND active = TRUE
            ORDER BY priority DESC, policy_name
            "#,
        )
        .bind(q.company_id)
        .fetch_all(pool)
        .await
        .map_err(db_err)?
    } else {
        sqlx::query_as::<_, PolicyRow>(
            r#"
            SELECT id, company_id, policy_name, role, workflow_phase,
                   foreground_tags, background_tags, discard_tags,
                   keep_top_k, chunk_chars, max_tokens, priority, active,
                   created_at, updated_at
            FROM context_policies
            WHERE company_id = $1
            ORDER BY priority DESC, policy_name
            "#,
        )
        .bind(q.company_id)
        .fetch_all(pool)
        .await
        .map_err(db_err)?
    };

    Ok(Json(json!({ "policies": rows, "total": rows.len() })))
}

async fn get_policy(
    State(st): State<ConsoleState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let row = sqlx::query_as::<_, PolicyRow>(
        r#"
        SELECT id, company_id, policy_name, role, workflow_phase,
               foreground_tags, background_tags, discard_tags,
               keep_top_k, chunk_chars, max_tokens, priority, active,
               created_at, updated_at
        FROM context_policies WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("policy not found"))?;

    // Global-:id read with no company scoping in the path: bind it to a
    // company-read principal for the row's own tenant before returning the
    // policy, matching the require_company_read_principal pattern used for
    // other sensitive company-scoped reads (e.g. agents.rs get_task_llm_context).
    if let Err((status, body)) =
        super::http_ops::require_company_read_principal(pool, row.company_id, &headers).await
    {
        return Err(match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => not_found("policy not found"),
            _ => (status, body),
        });
    }

    Ok(Json(json!(row)))
}

#[derive(Debug, Deserialize)]
pub struct UpdatePolicyBody {
    pub policy_name: Option<String>,
    pub role: Option<String>,
    pub workflow_phase: Option<String>,
    pub foreground_tags: Option<Vec<String>>,
    pub background_tags: Option<Vec<String>>,
    pub discard_tags: Option<Vec<String>>,
    pub keep_top_k: Option<i32>,
    pub chunk_chars: Option<i32>,
    pub max_tokens: Option<Option<i32>>,
    pub priority: Option<i32>,
    pub active: Option<bool>,
}

async fn update_policy(
    State(st): State<ConsoleState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<UpdatePolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    // The tenant comes from the row on this global-:id path, so resolve it
    // with an unlocked pre-read; the canonical lock, revalidation, and a
    // FOR UPDATE re-read then happen in lock order canonical -> rows.
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM context_policies WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("policy not found"))?;
    admission.require_company(company_id)?;

    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    let mut tx = pool.begin().await.map_err(db_err)?;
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

    let mut row = sqlx::query_as::<_, PolicyRow>(
        r#"
        SELECT id, company_id, policy_name, role, workflow_phase,
               foreground_tags, background_tags, discard_tags,
               keep_top_k, chunk_chars, max_tokens, priority, active,
               created_at, updated_at
        FROM context_policies WHERE id = $1 AND company_id = $2
        FOR UPDATE
        "#,
    )
    .bind(id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("policy not found"))?;

    if let Some(v) = body.policy_name {
        row.policy_name = v;
    }
    if let Some(v) = body.role {
        row.role = v;
    }
    if let Some(v) = body.workflow_phase {
        row.workflow_phase = v;
    }
    if let Some(v) = body.foreground_tags {
        row.foreground_tags = v;
    }
    if let Some(v) = body.background_tags {
        row.background_tags = v;
    }
    if let Some(v) = body.discard_tags {
        row.discard_tags = v;
    }
    if let Some(v) = body.keep_top_k {
        row.keep_top_k = v;
    }
    if let Some(v) = body.chunk_chars {
        row.chunk_chars = v;
    }
    if let Some(v) = body.max_tokens {
        row.max_tokens = v;
    }
    if let Some(v) = body.priority {
        row.priority = v;
    }
    if let Some(v) = body.active {
        row.active = v;
    }

    validate_policy_sizing(row.chunk_chars, row.keep_top_k)?;

    let updated = sqlx::query_as::<_, PolicyRow>(
        r#"
        UPDATE context_policies SET
            policy_name    = $2,
            role           = $3,
            workflow_phase = $4,
            foreground_tags = $5,
            background_tags = $6,
            discard_tags   = $7,
            keep_top_k     = $8,
            chunk_chars    = $9,
            max_tokens     = $10,
            priority       = $11,
            active         = $12,
            updated_at     = NOW()
        WHERE id = $1
        RETURNING
            id, company_id, policy_name, role, workflow_phase,
            foreground_tags, background_tags, discard_tags,
            keep_top_k, chunk_chars, max_tokens, priority, active,
            created_at, updated_at
        "#,
    )
    .bind(id)
    .bind(row.policy_name)
    .bind(row.role)
    .bind(row.workflow_phase)
    .bind(&row.foreground_tags)
    .bind(&row.background_tags)
    .bind(&row.discard_tags)
    .bind(row.keep_top_k)
    .bind(row.chunk_chars)
    .bind(row.max_tokens)
    .bind(row.priority)
    .bind(row.active)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "context_policy_updated",
        "context_policy",
        &updated.id.to_string(),
        json!({
            "policy_name": &updated.policy_name,
            "role": &updated.role,
            "workflow_phase": &updated.workflow_phase,
            "active": updated.active,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!(updated)))
}

async fn delete_policy(
    State(st): State<ConsoleState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM context_policies WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("policy not found"))?;
    admission.require_company(company_id)?;

    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    let mut tx = pool.begin().await.map_err(db_err)?;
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
    let deleted_id: Option<Uuid> = sqlx::query_scalar(
        "DELETE FROM context_policies WHERE id = $1 AND company_id=$2 RETURNING id",
    )
    .bind(id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some(deleted_id) = deleted_id else {
        return Err(not_found("policy not found"));
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "context_policy_deleted",
        "context_policy",
        &deleted_id.to_string(),
        json!({ "policy_id": deleted_id }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({ "deleted": id })))
}

// ---------------------------------------------------------------------------
// Resolve — returns the effective policy for a (role, phase) pair
// ---------------------------------------------------------------------------

async fn resolve_policy(
    State(st): State<ConsoleState>,
    Query(q): Query<ResolveQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let policy = resolve_effective_policy(pool, q.company_id, &q.role, &q.phase).await?;
    Ok(Json(json!({
        "resolved": policy,
        "lookup": { "role": q.role, "phase": q.phase },
    })))
}

// ---------------------------------------------------------------------------
// Evaluate — apply resolved policy to a text block, return rationale
// ---------------------------------------------------------------------------

async fn evaluate_policy(
    State(st): State<ConsoleState>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<EvaluateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(body.company_id)?;
    let pool = require_pool(&st)?;

    let policy = resolve_effective_policy(pool, body.company_id, &body.role, &body.phase).await?;

    let result = apply_policy_to_text(&body.text, policy.as_ref(), &body.keywords);
    Ok(Json(json!(result)))
}

// ---------------------------------------------------------------------------
// Core resolution logic (also callable from other modules)
// ---------------------------------------------------------------------------

/// Resolve the highest-priority active policy for a given company_id + role + phase.
/// Falls back through: exact → (role, *) → (*, phase) → (*, *) → None.
pub async fn resolve_effective_policy(
    pool: &PgPool,
    company_id: Uuid,
    role: &str,
    phase: &str,
) -> Result<Option<PolicyRow>, (StatusCode, Json<Value>)> {
    // Single query with CASE-based priority so DB does the fallback ordering.
    // Candidates: exact match, role-wildcard, phase-wildcard, full-wildcard.
    let row = sqlx::query_as::<_, PolicyRow>(
        r#"
        SELECT id, company_id, policy_name, role, workflow_phase,
               foreground_tags, background_tags, discard_tags,
               keep_top_k, chunk_chars, max_tokens, priority, active,
               created_at, updated_at
        FROM context_policies
        WHERE company_id = $1
          AND active = TRUE
          AND (
              (role = $2 AND workflow_phase = $3)
           OR (role = $2 AND workflow_phase = '*')
           OR (role = '*' AND workflow_phase = $3)
           OR (role = '*' AND workflow_phase = '*')
          )
        ORDER BY
            CASE
                WHEN role = $2 AND workflow_phase = $3 THEN 0
                WHEN role = $2 AND workflow_phase = '*' THEN 1
                WHEN role = '*' AND workflow_phase = $3 THEN 2
                ELSE 3
            END,
            priority DESC
        LIMIT 1
        "#,
    )
    .bind(company_id)
    .bind(role)
    .bind(phase)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    Ok(row)
}

// ---------------------------------------------------------------------------
// Policy application to text — deterministic, no LLM involved
// ---------------------------------------------------------------------------

/// Apply a context policy (or defaults if None) to a text block.
/// Returns the reduced text plus per-chunk scoring rationale.
pub fn apply_policy_to_text(
    text: &str,
    policy: Option<&PolicyRow>,
    extra_keywords: &[String],
) -> EvaluateResponse {
    // Defense in depth for a policy row stored before validation existed (or
    // written directly to the DB): clamp to non-negative before the `as usize`
    // cast so a negative i32 can't sign-extend to ~usize::MAX and blow up the
    // `String::with_capacity` allocation in `chunk_text_policy` below.
    let keep_top_k = policy.map(|p| p.keep_top_k.max(0) as usize).unwrap_or(6);
    let chunk_chars = policy
        .map(|p| p.chunk_chars.max(1) as usize)
        .unwrap_or(3_200);

    let foreground_tags: Vec<String> = policy
        .map(|p| {
            p.foreground_tags
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let background_tags: Vec<String> = policy
        .map(|p| {
            p.background_tags
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let discard_tags: Vec<String> = policy
        .map(|p| {
            p.discard_tags
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();

    // Split into chunks
    let chunks = chunk_text_policy(text, chunk_chars.max(512));
    let original_chars = text.chars().count();

    if chunks.is_empty() {
        return EvaluateResponse {
            policy: policy.cloned(),
            original_chars,
            reduced_chars: 0,
            chunk_count: 0,
            kept_chunks: 0,
            applied: false,
            reduced_text: String::new(),
            scoring_rationale: vec![],
        };
    }

    // Build keyword set from extra_keywords + auto-extract from text tail
    let mut kw_set: std::collections::HashSet<String> = extra_keywords
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    // Auto-extract from last 1400 chars
    let tail: String = text.chars().rev().take(1400).collect();
    let tail: String = tail.chars().rev().collect();
    for tok in tail
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| t.len() >= 3)
        .take(64)
    {
        kw_set.insert(tok);
    }

    // Score chunks with policy tag adjustments
    struct ScoredChunk {
        index: usize,
        base_score: i32,
        effective: f64,
        discard_reason: Option<String>,
        tag_adjustments: Vec<String>,
        text: String,
    }

    let mut scored: Vec<ScoredChunk> = chunks
        .iter()
        .enumerate()
        .map(|(i, chunk)| {
            let lower = chunk.to_ascii_lowercase();

            // Base keyword score
            let mut base_score = 0i32;
            for kw in &kw_set {
                if lower.contains(kw.as_str()) {
                    base_score += 3;
                }
            }
            // Identity/task section bonuses (same as combinator controller)
            if lower.contains("## your execution identity") || lower.contains("## your identity") {
                base_score += 8;
            }
            if lower.contains("## your task") || lower.contains("## message from") {
                base_score += 10;
            }
            if lower.contains("company_id") || lower.contains("task_id") || lower.contains("run_id")
            {
                base_score += 4;
            }

            // Tag-based adjustments
            let mut tag_adjustments = Vec::<String>::new();
            let mut effective = base_score as f64;
            let mut discard_reason: Option<String> = None;

            // Discard check first (highest precedence)
            for tag in &discard_tags {
                if lower.contains(tag.as_str()) {
                    discard_reason = Some(format!("discard_tag={}", tag));
                    effective = 0.0;
                    tag_adjustments.push(format!("discard:{}", tag));
                    break;
                }
            }

            if discard_reason.is_none() {
                // Foreground — boost (×3)
                for tag in &foreground_tags {
                    if lower.contains(tag.as_str()) {
                        let boost = base_score as f64 * 2.0; // +2× extra
                        effective += boost;
                        tag_adjustments.push(format!("foreground:{}(+{:.0})", tag, boost));
                    }
                }
                // Background — reduce (×0.5)
                for tag in &background_tags {
                    if lower.contains(tag.as_str()) && discard_reason.is_none() {
                        let penalty = effective * 0.5;
                        effective -= penalty;
                        tag_adjustments.push(format!("background:{}(-{:.0})", tag, penalty));
                    }
                }
            }

            ScoredChunk {
                index: i,
                base_score,
                effective,
                discard_reason,
                tag_adjustments,
                text: chunk.clone(),
            }
        })
        .collect();

    // Sort by effective score desc, then original index asc for stable ordering
    scored.sort_by(|a, b| {
        b.effective
            .partial_cmp(&a.effective)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.index.cmp(&b.index))
    });

    // Select top-k, hard-excluding discard_tag chunks: they score 0 so they
    // usually sort last, but a tie at 0.0 or a keep_top_k >= chunk count would
    // otherwise let one through, contradicting "discard_tags → never included".
    let kept_indices: std::collections::HashSet<usize> = scored
        .iter()
        .filter(|s| s.discard_reason.is_none())
        .take(keep_top_k)
        .map(|s| s.index)
        .collect();

    // Re-sort by original index for reassembly
    scored.sort_by_key(|s| s.index);

    // Build rationale and reduced text
    let mut rationale = Vec::new();
    let mut reduced_parts = Vec::new();

    for sc in &scored {
        let kept = kept_indices.contains(&sc.index);
        // Truncation must be judged in chars, not bytes: `.len()` is a byte
        // count, so multibyte text under 120 chars but over 120 bytes was
        // getting a spurious ellipsis even though it was captured in full.
        let mut chars = sc.text.chars();
        let preview: String = chars.by_ref().take(120).collect();
        let truncated = chars.next().is_some();
        rationale.push(ChunkRationale {
            index: sc.index,
            kept,
            base_score: sc.base_score,
            tag_adjustments: sc.tag_adjustments.clone(),
            effective_score: sc.effective,
            discard_reason: sc.discard_reason.clone(),
            preview: preview + if truncated { "…" } else { "" },
        });
        if kept {
            reduced_parts.push(sc.text.as_str());
        }
    }

    let mut reduced_text = String::new();
    if chunks.len() > 1 {
        reduced_text.push_str(
            "## Context Policy Controller\n\n\
             Applied: Split → Tag-Score → Filter(top-k) → Reduce\n\n\
             ### Reduced payload\n\n",
        );
    }
    for (i, part) in reduced_parts.iter().enumerate() {
        reduced_text.push_str(&format!("#### Section {}\n{}\n\n", i + 1, part));
    }

    let reduced_chars = reduced_text.chars().count();
    let applied = chunks.len() > 1;

    EvaluateResponse {
        policy: policy.cloned(),
        original_chars,
        reduced_chars,
        chunk_count: chunks.len(),
        kept_chunks: kept_indices.len(),
        applied,
        reduced_text,
        scoring_rationale: rationale,
    }
}

fn chunk_text_policy(input: &str, chunk_chars: usize) -> Vec<String> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::with_capacity(chunk_chars.max(256));
    let mut current_len = 0usize;
    for ch in input.chars() {
        current.push(ch);
        current_len += 1;
        if current_len >= chunk_chars {
            chunks.push(std::mem::take(&mut current));
            current_len = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Reject the sizing fields no CHECK constraint enforces at the DB layer. A
/// negative `chunk_chars` sign-extends to ~usize::MAX on the `as usize` cast
/// in `apply_policy_to_text`/`chunk_text_policy` and panics `String::with_capacity`
/// with a capacity overflow, so this must run before either field reaches storage.
fn validate_policy_sizing(chunk_chars: i32, keep_top_k: i32) -> Result<(), (StatusCode, Json<Value>)> {
    if chunk_chars <= 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "chunk_chars must be a positive integer"})),
        ));
    }
    if keep_top_k < 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "keep_top_k must not be negative"})),
        ));
    }
    Ok(())
}

fn require_pool(st: &ConsoleState) -> Result<&PgPool, (StatusCode, Json<Value>)> {
    st.company_db.as_ref().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Company OS database not configured" })),
        )
    })
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn not_found(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}
