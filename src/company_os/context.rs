//! Unified context resolution — one entry point that composes the already-layered
//! context pieces under a single budget enforcer.
//!
//! Authorization happens upstream (admission resolves the actor); this module
//! only assembles what an already-authorized actor may see. Budgets
//! (`keep_top_k`, `chunk_chars`) are policy, enforced exactly once by
//! [`context_policy::apply_policy_to_text`]; `resolve` never returns context that
//! has not passed through it. `max_tokens` is surfaced for the caller, not
//! re-enforced here (no second tokenizer).

use crate::console::ConsoleState;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::company_memory_hybrid::{hybrid_search_memory_debug, HybridMatch, HybridSearchOptions};
use super::context_policy::{apply_policy_to_text, resolve_effective_policy, PolicyRow};
use super::context_projection::render_task_context_projection_tx;

#[derive(Debug)]
pub enum ContextError {
    Database(sqlx::Error),
    Policy { status: u16, body: Value },
}

impl std::fmt::Display for ContextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "{error}"),
            Self::Policy { status, body } => write!(f, "policy {status}: {body}"),
        }
    }
}

impl std::error::Error for ContextError {}

/// The resolved, authorized, budget-enforced context for one actor + task.
///
/// `text` is the only field meant for inference, and it is already within the
/// policy's `keep_top_k` × `chunk_chars` budget. `memory_ids` are the retrieved
/// memories whose rendered section survived the clamp (query path only; the
/// task projection does not expose per-memory ids).
#[derive(Debug, Serialize)]
pub struct ResolvedContext {
    pub company_id: Uuid,
    pub actor_role: String,
    pub phase: String,
    pub task_id: Option<Uuid>,
    pub query: Option<String>,
    pub policy: Option<PolicyRow>,
    /// Budget-enforced context; the only thing handed to inference.
    pub text: String,
    /// Retrieval ids still present in `text` after the clamp.
    pub memory_ids: Vec<Uuid>,
    /// Policy token ceiling, for the caller's token-side budget.
    pub max_tokens: Option<i32>,
}

/// Resolve authorized, budget-enforced context for an actor executing a task or
/// answering a query.
///
/// Paths, in priority order: a `task_id` resolves the task-scoped projection; a
/// `query` (without a task) resolves ranked memory retrieval. Both are passed
/// through the single budget enforcer before returning.
pub async fn resolve(
    pool: &PgPool,
    company_id: Uuid,
    actor_role: &str,
    phase: &str,
    task_id: Option<Uuid>,
    query: Option<&str>,
) -> Result<ResolvedContext, ContextError> {
    let policy = resolve_effective_policy(pool, company_id, actor_role, phase)
        .await
        .map_err(|(status, body)| ContextError::Policy {
            status: status.as_u16(),
            body: body.0,
        })?;

    let (candidate_text, candidate_ids) = if let Some(task_id) = task_id {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .map_err(ContextError::Database)?;
        let projection = render_task_context_projection_tx(&mut tx, company_id, task_id)
            .await
            .map_err(ContextError::Database)?;
        tx.commit().await.map_err(ContextError::Database)?;
        (
            projection.map(|p| p.markdown).unwrap_or_default(),
            Vec::new(),
        )
    } else if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) {
        let options = HybridSearchOptions::for_scope("shared", company_id);
        let (matches, _meta) = hybrid_search_memory_debug(pool, company_id, query, &options)
            .await
            .map_err(ContextError::Database)?;
        render_matches(matches)
    } else {
        (String::new(), Vec::new())
    };

    let (text, memory_ids) = enforce_budget(&candidate_text, candidate_ids, policy.as_ref());

    Ok(ResolvedContext {
        company_id,
        actor_role: actor_role.to_string(),
        phase: phase.to_string(),
        task_id,
        query: query.map(str::to_string),
        max_tokens: policy.as_ref().and_then(|p| p.max_tokens),
        policy,
        text,
        memory_ids,
    })
}

/// Render retrieved matches into one candidate blob, tagging each memory's
/// section with `[mem:<id>]` so the budget clamp can tell what survived.
fn render_matches(matches: Vec<HybridMatch>) -> (String, Vec<Uuid>) {
    let mut text = String::new();
    let mut ids = Vec::new();
    for matched in matches {
        ids.push(matched.id);
        text.push_str(&format!("[mem:{}]\n", matched.id));
        for chunk in matched.supporting_chunks {
            text.push_str(&chunk.text);
            text.push('\n');
        }
        text.push('\n');
    }
    (text, ids)
}

/// The single budget enforcer. `apply_policy_to_text` is the only place
/// `keep_top_k` / `chunk_chars` is applied to context. Removing that call makes
/// `resolve` hand through unbounded context — the budget test below pins this.
fn enforce_budget(
    candidate_text: &str,
    candidate_ids: Vec<Uuid>,
    policy: Option<&PolicyRow>,
) -> (String, Vec<Uuid>) {
    if candidate_text.is_empty() {
        return (String::new(), Vec::new());
    }
    let response = apply_policy_to_text(candidate_text, policy, &[]);
    let surviving_ids = candidate_ids
        .into_iter()
        .filter(|id| response.reduced_text.contains(&format!("[mem:{id}]")))
        .collect();
    (response.reduced_text, surviving_ids)
}

/// HTTP surface for [`resolve`]: the single, budget-enforced context entry point
/// that external hosts (Zeron, Codex, Claude) call instead of hand-assembling
/// search + list_tasks + get_task + memory_search.
pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/context/resolve",
        get(resolve_context),
    )
}

#[derive(Debug, Deserialize)]
pub struct ResolveQuery {
    pub task_id: Option<Uuid>,
    pub query: Option<String>,
    pub phase: Option<String>,
}

async fn resolve_context(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(params): Query<ResolveQuery>,
    headers: HeaderMap,
) -> Result<Json<ResolvedContext>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::http_helpers::no_db());
    };

    // Resolve the authenticated principal and derive the agent role, so the
    // policy budget is bound to the caller's real authority — never a
    // caller-supplied role, which would let a caller inflate its budget.
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
    let (_actor, governance) = super::work_package_governance::resolve_principal_read_only_tx(
        &mut tx, company_id, &headers, "", "agent",
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })?;

    let role = governance
        .as_ref()
        .and_then(|g| g.get("identity"))
        .and_then(|identity| identity.get("role"))
        .and_then(|role| role.as_str())
        .unwrap_or("worker")
        .to_string();
    let phase = params.phase.as_deref().unwrap_or("*");

    resolve(
        pool,
        company_id,
        &role,
        phase,
        params.task_id,
        params.query.as_deref(),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })
    .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_policy(keep_top_k: i32, chunk_chars: i32) -> PolicyRow {
        PolicyRow {
            id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            policy_name: "test".into(),
            role: "*".into(),
            workflow_phase: "*".into(),
            foreground_tags: Vec::new(),
            background_tags: Vec::new(),
            discard_tags: Vec::new(),
            keep_top_k,
            chunk_chars,
            max_tokens: None,
            priority: 1,
            active: true,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    fn candidate_blob(memories: usize, chars_each: usize) -> (String, Vec<Uuid>) {
        let mut text = String::new();
        let mut ids = Vec::new();
        for _ in 0..memories {
            let id = Uuid::new_v4();
            ids.push(id);
            text.push_str(&format!("[mem:{id}]\n"));
            text.push_str(&"x".repeat(chars_each));
            text.push('\n');
        }
        (text, ids)
    }

    #[test]
    fn budget_clamp_bounds_text_and_aligned_ids() {
        // 5 candidates × 600 chars ≈ 3,000 chars, well over a 2×512 budget.
        let policy = test_policy(2, 512);
        let (candidate, ids) = candidate_blob(5, 600);
        assert!(
            candidate.chars().count() > 2 * 512,
            "candidate must exceed the budget"
        );

        let (bounded, surviving) = enforce_budget(&candidate, ids, Some(&policy));

        // Removing the apply_policy_to_text call in enforce_budget makes these
        // fail: bounded would equal candidate (~3,000 chars), surviving would
        // equal 5.
        assert!(
            bounded.chars().count() <= 2 * 512 + 256,
            "bounded length {} exceeds the keep_top_k × chunk_chars budget",
            bounded.chars().count()
        );
        assert!(
            surviving.len() < 5,
            "budget did not reduce the candidate set"
        );
        assert!(
            surviving.len() <= 2,
            "surviving ids {} exceed keep_top_k",
            surviving.len()
        );
    }

    #[test]
    fn empty_candidates_yield_empty_context() {
        let (bounded, surviving) = enforce_budget("", Vec::new(), None);
        assert!(bounded.is_empty());
        assert!(surviving.is_empty());
    }
}
