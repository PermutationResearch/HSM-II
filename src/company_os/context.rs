//! Unified context resolution — one entry point that composes the already-layered
//! context pieces under a single budget enforcer.
//!
//! The HTTP entry point authenticates the company agent and checks the relevant
//! delegation scopes before this module assembles context. Budgets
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
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
    let authority: Result<String, (StatusCode, Json<Value>)> = async {
        let actor =
            super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers)
                .await?;
        if params.task_id.is_some() {
            // A task projection also includes the company's shared-memory index.
            for scope in [
                super::work_package_governance::SCOPE_TASKS,
                super::work_package_governance::SCOPE_MEMORY,
            ] {
                super::tool_catalog::require_governed_principal_read_only_tx(
                    &mut tx, company_id, &headers, scope,
                )
                .await?;
            }
        } else if params
            .query
            .as_deref()
            .is_some_and(|query| !query.trim().is_empty())
        {
            super::tool_catalog::require_governed_principal_read_only_tx(
                &mut tx,
                company_id,
                &headers,
                super::work_package_governance::SCOPE_MEMORY,
            )
            .await?;
        }
        let role: String = sqlx::query_scalar(
            "SELECT role FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "active company-agent principal required",
                    "actor": actor,
                })),
            )
        })?;
        Ok(role)
    }
    .await;
    let role = match authority {
        Ok(authority) => authority,
        Err(refusal) => {
            if refusal.0.is_client_error() {
                let actor = refusal.1 .0["actor"].as_str().unwrap_or("unknown");
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%company_id, %error, "context authorization refusal rollback failed");
                }
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    actor,
                    "context_resolution_refused",
                    "company_context",
                    company_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })?;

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
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn context_route_requires_live_scoped_agent_authority(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('context-access','Context access') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('context-access-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Scoped task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'context-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'context-worker','analyst','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsm_principal_context_access_worker";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) \
             VALUES($1,'context-worker',$2,'context-owner','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let service =
            router().with_state(ConsoleState::new(std::env::temp_dir(), Some(pool.clone())));
        let task_path =
            format!("/api/company/companies/{company_id}/context/resolve?task_id={task_id}");
        let query_path =
            format!("/api/company/companies/{company_id}/context/resolve?query=needle");
        let request = |path: &str, credential: Option<&str>| {
            let mut builder = Request::builder().uri(path);
            if let Some(credential) = credential {
                builder = builder.header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    credential,
                );
            }
            builder.body(Body::empty()).unwrap()
        };

        assert_eq!(
            service
                .clone()
                .oneshot(request(&task_path, None))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED,
            "transport access alone must not disclose task context",
        );
        assert_eq!(
            service
                .clone()
                .oneshot(request(&query_path, Some(token)))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN,
            "a live token without memory delegation must not retrieve memory",
        );
        let grant = |scope: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                "INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) \
                 VALUES($1,'context-owner','context-worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)",
                )
                .bind(company_id)
                .bind(scope)
                .bind(owner_id)
                .bind(worker_id)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        grant(super::super::work_package_governance::SCOPE_MEMORY).await;
        assert_eq!(
            service
                .clone()
                .oneshot(request(&task_path, Some(token)))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN,
            "task projection also requires task delegation",
        );
        grant(super::super::work_package_governance::SCOPE_TASKS).await;
        let allowed = service
            .clone()
            .oneshot(request(&task_path, Some(token)))
            .await
            .unwrap();
        assert_eq!(allowed.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(allowed.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            body["actor_role"], "analyst",
            "budget role must come from the authenticated agent"
        );
        assert!(body["text"].as_str().unwrap().contains("Scoped task"));

        let cross_company =
            format!("/api/company/companies/{other_company}/context/resolve?task_id={task_id}");
        assert_eq!(
            service
                .clone()
                .oneshot(request(&cross_company, Some(token)))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED,
            "a token for one company must not open another",
        );
        sqlx::query("UPDATE company_principal_tokens SET status='revoked' WHERE company_id=$1 AND principal='context-worker'")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .oneshot(request(&task_path, Some(token)))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED,
            "revocation must take effect on the next request",
        );
    }
}
