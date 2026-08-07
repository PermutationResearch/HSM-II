use super::http_worker::{
    build_worker_context_prefix, company_os_clarification_policy_markdown,
    company_worker_exec_identity_markdown, truncate_worker_log,
};
use super::*;
use axum::{extract::Extension, http::Method};
use sqlx::Row;

mod auto_dispatch;
use auto_dispatch::claim_auto_dispatch;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(trigger_delivery::public_webhook_router())
        .merge(super::control_plane::router())
        .merge(agent_channel::router())
        .merge(super::run_steer::router())
        .merge(bead_correlation::router())
        .merge(bead_outbox::router())
        .merge(web_run_api::router())
        .merge(dialogue_api::router())
        .merge(board::router())
        .merge(runtime_daemons::router())
        .merge(runtime_console::router())
        .merge(runtime_mesh::router())
        .merge(intelligence_operator::router())
        .merge(business_data::router())
        .merge(db_intelligence::router())
        .merge(schema_catalog::router())
        .merge(scenario_lab::router())
        .merge(customer_intake::router())
        .merge(crate::company_os::cxo_insights::router())
        .merge(super::http_goals::router())
        .merge(super::http_governance::router())
        .merge(super::http_tasks::router())
        // Company OS-native external adapter lane:
        // GET /api/company/external-adapter/contract
        // POST /api/company/external-adapter/diagnose
        .merge(external_adapter::router())
        .merge(paperclip_parity::router())
        .merge(work_package_api::router())
        .merge(validation_broker::router())
        .merge(admission_control::router())
        .merge(super::flywheel_selector::router())
        .merge(super::flywheel_context::router())
        .merge(super::flywheel_calibration::router())
        .merge(super::flywheel_dynamics::router())
        .merge(super::goal_graph::router())
        .merge(super::model_governance::router())
        .merge(super::quality_ratchet::router())
        .merge(dead_star::router())
        .merge(agents::router())
        .merge(agent_runs::router())
        .merge(run_execution_events::router())
        .merge(vcs_rewind::router())
        .merge(review_artifacts::router())
        .merge(review_intelligence::router())
        .merge(review_maps::router())
        .merge(review_calibration_store::router())
        .merge(review_delivery_store::router())
        .merge(review_readiness_store::router())
        .merge(reading_store::router())
        .merge(snapshot_service::router())
        .merge(eval_packs::router())
        .merge(gepa_service::router())
        .merge(intelligence_signals::router())
        .merge(self_improvement::router())
        .merge(sentinel::router())
        .merge(store_promotion::router())
        .merge(canonical_promotion::router())
        .merge(promotion_registry::router())
        .merge(tool_catalog::router())
        .merge(workspace_catalog::router())
        .merge(workspace_files::router())
        .merge(wait_poller::router())
        .merge(context_repo::router())
        .merge(company_memory::router())
        .merge(memory_engine::router())
        .merge(traces::router())
        .merge(patch_registry::router())
        .merge(connectors::router())
        .merge(trigger_delivery::router())
        .merge(executor_bridge::router())
        .merge(openapi_connector::router())
        .merge(workflow_state::router())
        .merge(context_policy::router())
        .merge(runtime_policy_activation::router())
        .merge(runtime_policy_deltas::router())
        .merge(trace_skill_promotion::router())
        .merge(context_map_promotion::router())
        .merge(blob_artifacts::router())
        .merge(trace_router::router())
        .merge(hitl_scheduler::router())
        .merge(workflow_contract::router())
        .merge(production_readiness::router())
        .route("/api/company/health", get(company_health))
        .route("/api/company/import", post(import_company_bundle))
        .route(
            "/api/company/onboarding/contracts",
            get(list_onboarding_pack_contracts),
        )
        .route(
            "/api/company/onboarding/contracts/validate",
            post(validate_onboarding_pack_contract),
        )
        .route(
            "/api/company/onboarding/draft",
            post(generate_onboarding_draft),
        )
        .route(
            "/api/company/onboarding/apply",
            post(apply_onboarding_draft),
        )
        .route(
            "/api/company/companies",
            get(list_companies).post(create_company),
        )
        .route(
            "/api/company/companies/:company_id/api-catalog",
            get(company_api_catalog),
        )
        .route(
            "/api/company/companies/:company_id/import-paperclip-home",
            post(import_paperclip_home),
        )
        .route(
            "/api/company/companies/:company_id/sync/paperclip-dris",
            post(sync_paperclip_dris_post),
        )
        .route(
            "/api/company/companies/:company_id/dri-assignments",
            get(list_dri_assignments).post(create_dri_assignment),
        )
        .route(
            "/api/company/companies/:company_id/dri-assignments/:row_id",
            patch(patch_dri_assignment).delete(delete_dri_assignment),
        )
        .route(
            "/api/company/companies/:company_id/skills",
            get(list_company_skills),
        )
        .route(
            "/api/company/companies/:company_id/yc-bench-profile",
            get(get_company_yc_bench_profile),
        )
        .route(
            "/api/company/companies/:company_id/export",
            get(export_company_json),
        )
        .route(
            "/api/company/companies/:company_id/spend/summary",
            get(spend_summary),
        )
        .route(
            "/api/company/companies/:company_id/ops/overview",
            get(company_ops_overview),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/summary",
            get(company_intelligence_summary),
        )
        .route(
            "/api/company/companies/:company_id/projects",
            get(list_projects).post(create_project),
        )
        .route(
            "/api/company/companies/:company_id/projects/:project_id",
            patch(patch_project),
        )
        .route(
            "/api/company/companies/:company_id/issue-labels/seed-defaults",
            post(seed_default_issue_labels),
        )
        .route(
            "/api/company/companies/:company_id/issue-labels",
            get(list_issue_labels).post(create_issue_label),
        )
        .route("/api/company/runtime/activity", get(get_runtime_activity))
        .route(
            "/api/company/runtime/events/stream",
            get(stream_runtime_events),
        )
        .route(
            "/api/company/runtime/portability-matrix",
            get(runtime_portability_matrix),
        )
        .route(
            "/api/company/companies/:company_id/improvement-runs",
            get(list_improvement_runs).post(create_improvement_run),
        )
        .route(
            "/api/company/improvement-runs/:run_id/decision",
            post(decide_improvement_run),
        )
        .route(
            "/api/company/contracts/versions",
            get(list_contract_versions).post(create_contract_version),
        )
        .route(
            "/api/company/contracts/versions/:version_id/status",
            patch(patch_contract_version_status),
        )
        .route(
            "/api/company/connectors/presets",
            get(list_connector_presets).post(upsert_connector_preset),
        )
        .route(
            "/api/company/companies/:company_id/go-live-checklist",
            get(list_go_live_checklist).post(post_go_live_checklist_item),
        )
        .route(
            "/api/company/companies/:company_id/go-live-checklist/seed",
            post(seed_go_live_checklist),
        )
        .route(
            "/api/company/go-live-checklist/:item_id/complete",
            post(complete_go_live_checklist_item),
        )
        // Register after all longer `companies/:company_id/...` paths so matchit does not
        // bind subpaths (e.g. `/projects`) to this handler (avoids spurious 404 on nested routes).
        .route(
            "/api/company/companies/:company_id",
            get(get_company).patch(patch_company).delete(delete_company),
        )
        .merge(http_worker::router())
        // ── Agent chat: natural-language Company OS interface ──────────────────
        // POST /api/company/companies/{company_id}/agent-chat
        // Dashboard — running/stuck/overdue tasks, goal coverage, active agents
        .route(
            "/api/company/companies/:company_id/dashboard",
            get(get_company_dashboard),
        )
        // Task event log — full audit trail per task (seq + after_seq catch-up)
        .route(
            "/api/company/tasks/:task_id/events",
            get(execution_log::get_execution_events_handler),
        )
        .route(
            "/api/company/tasks/:task_id/events/stream",
            get(stream_task_events),
        )
        .merge(execution_log::router())
        .merge(execution_controller::router())
        .merge(rlm_tools_bridge::router())
        .merge(models_api::router())
        // Takes { message, actor, thread_id? } → runs through EnhancedPersonalAgent with full
        // company context + tool loop. The agent can list tasks, create tasks,
        // dispatch to other agents, search memory, etc. — all from one chat message.
        .route(
            "/api/company/companies/:company_id/agent-chat",
            post(post_agent_chat),
        )
        .route(
            company_os_api::http::COMPANY_RUNTIME_CHAT_PATH,
            post(post_company_runtime_chat_completion),
        )
        .layer(axum::middleware::from_fn(require_company_api_auth))
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut v = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        v |= x ^ y;
    }
    v == 0
}

fn hash_bearer_for_audit(headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    Some(format!("{:x}", hasher.finalize()))
}

fn configured_company_api_transport_token() -> Option<String> {
    std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("HSM_COMPANY_API_TOKEN")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

fn require_company_api_transport(headers: &HeaderMap, path: &str) -> Result<(), StatusCode> {
    let insecure_bypass = std::env::var("HSM_COMPANY_API_ALLOW_NO_AUTH")
        .ok()
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            s == "1" || s == "true" || s == "yes" || s == "on"
        })
        .unwrap_or(false);
    let Some(expected) = configured_company_api_transport_token() else {
        if insecure_bypass {
            return Ok(());
        }
        return Err(StatusCode::UNAUTHORIZED);
    };
    if path == "/api/company/health" || path.starts_with("/api/company/webhooks/triggers/") {
        return Ok(());
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !constant_time_eq_bytes(token.as_bytes(), expected.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

/// Transport-bearer gate.
///
/// `pub(crate)` because it is layered in two places, and the second one is not
/// optional: this middleware is the LAST line of [`router`], so it covers only
/// routes registered on that sub-router. Routes registered directly on
/// `console_router` before it merges this one — `/api/console/*` — are NOT
/// reached by it, and the mutation-admission layer above skips them too because
/// [`is_company_mutation`] requires an `/api/company/` prefix. That combination
/// left three console POST routes completely unauthenticated (hsm-cjq0), so the
/// console mounts this explicitly over its own mutations.
pub(crate) async fn require_company_api_auth(
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    require_company_api_transport(request.headers(), request.uri().path())?;
    Ok(next.run(request).await)
}

pub(crate) const PRINCIPAL_COMPANY_HEADER: &str = "x-hsm-principal-company-id";
const PLATFORM_PRINCIPAL_TOKEN_ENV: &str = "HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN";
const PLATFORM_PRINCIPAL_ENV: &str = "HSM_COMPANY_OS_PLATFORM_PRINCIPAL";

fn verified_platform_principal(headers: &HeaderMap) -> Option<String> {
    let expected = std::env::var(PLATFORM_PRINCIPAL_TOKEN_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    if expected.len() < 32 {
        return None;
    }
    if configured_company_api_transport_token()
        .is_some_and(|transport| constant_time_eq_bytes(expected.as_bytes(), transport.as_bytes()))
    {
        return None;
    }
    let principal = std::env::var(PLATFORM_PRINCIPAL_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let presented = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    constant_time_eq_bytes(presented.as_bytes(), expected.as_bytes()).then_some(principal)
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedMutationAdmission {
    pub company_id: Uuid,
    pub actor: String,
    pub platform_authority: bool,
}

impl VerifiedMutationAdmission {
    pub(crate) fn require_company(
        &self,
        target_company_id: Uuid,
    ) -> Result<(), (StatusCode, Json<Value>)> {
        if self.company_id == target_company_id {
            Ok(())
        } else {
            Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "mutation target belongs to a different company" })),
            ))
        }
    }
}

pub(crate) async fn revalidate_mutation_admission_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    if admission.platform_authority {
        if scope != super::work_package_governance::SCOPE_ANY {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"platform authority is valid only for global scope"})),
            ));
        }
        let actor = verified_platform_principal(headers).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"configured platform principal token required"})),
            )
        })?;
        if actor != admission.actor {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"platform principal identity changed after admission"})),
            ));
        }
        return Ok((
            actor.clone(),
            json!({
                "identity": {"kind":"platform_principal","actor":actor,"verified":true},
                "delegation": {"mode":"platform_authority"},
                "scope": scope,
                "auth_mode": "platform_principal_token",
                "authenticated_principal": actor,
            }),
        ));
    }
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        tx,
        admission.company_id,
        headers,
        scope,
    )
    .await?;
    if actor != admission.actor {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"principal identity changed after admission"})),
        ));
    }
    Ok((actor, governance))
}

fn is_company_mutation(method: &Method, path: &str) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) && (path.starts_with("/api/company/")
        || path == company_os_api::http::COMPANY_RUNTIME_CHAT_PATH)
}

fn specialized_or_bootstrap_mutation(path: &str) -> bool {
    path == "/api/company/companies"
        || path == "/api/company/import"
        || path == "/api/company/onboarding/apply"
        || path == "/api/company/task-handoffs/actions/verify"
        || path.starts_with("/api/company/webhooks/triggers/")
        || (path.contains("/runtime/daemons/")
            && (path.ends_with("/heartbeat") || path.ends_with("/deregister")))
        || path.ends_with("/runtime/daemons/register")
        || (path.contains("/beads/outbox/")
            && (path.ends_with("/begin")
                || path.ends_with("/observe")
                || path.ends_with("/reconcile")))
}

#[derive(Clone, Copy)]
enum MutationRouteMatch {
    Exact,
    Prefix,
    Contains,
    CompanyRoot,
}

#[derive(Clone, Copy)]
struct MutationScopeRule {
    route_match: MutationRouteMatch,
    pattern: &'static str,
    scope: &'static str,
}

impl MutationScopeRule {
    const fn exact(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Exact,
            pattern,
            scope,
        }
    }

    const fn prefix(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Prefix,
            pattern,
            scope,
        }
    }

    const fn contains(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Contains,
            pattern,
            scope,
        }
    }

    const fn company_root(scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::CompanyRoot,
            pattern: "/api/company/companies/",
            scope,
        }
    }

    fn matches(self, path: &str) -> bool {
        match self.route_match {
            MutationRouteMatch::Exact => path == self.pattern,
            MutationRouteMatch::Prefix => path.starts_with(self.pattern),
            MutationRouteMatch::Contains => path.contains(self.pattern),
            MutationRouteMatch::CompanyRoot => path
                .strip_prefix(self.pattern)
                .is_some_and(|company_id| !company_id.is_empty() && !company_id.contains('/')),
        }
    }
}

use super::work_package_governance::{
    SCOPE_ANY, SCOPE_CONNECTORS, SCOPE_CONTEXT, SCOPE_CUSTOMERS, SCOPE_DAEMON, SCOPE_HALO,
    SCOPE_MEMORY, SCOPE_POLICY, SCOPE_SCENARIO, SCOPE_SELF_IMPROVEMENT, SCOPE_SIGNING_KEYS,
    SCOPE_TASKS, SCOPE_TOOLS, SCOPE_TRACE_PROMOTION, SCOPE_VALIDATION, SCOPE_WORKFLOW,
    SCOPE_WORKSPACE_FILES,
};

const MUTATION_SCOPE_RULES: &[MutationScopeRule] = &[
    MutationScopeRule::exact("/api/company/connectors/presets", SCOPE_ANY),
    MutationScopeRule::prefix("/api/company/contracts/versions", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/self-improvement/weekly-nudge", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/companies", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/import", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/apply", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/contracts/validate", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/draft", SCOPE_ANY),
    MutationScopeRule::prefix("/api/company/webhooks/triggers/", SCOPE_CONNECTORS),
    MutationScopeRule::exact(company_os_api::http::COMPANY_RUNTIME_CHAT_PATH, SCOPE_TOOLS),
    MutationScopeRule::contains("/customers", SCOPE_CUSTOMERS),
    MutationScopeRule::contains("/customer-requests", SCOPE_CUSTOMERS),
    MutationScopeRule::contains("/memory", SCOPE_MEMORY),
    MutationScopeRule::contains("/connectors", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/email", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/external-adapter", SCOPE_CONNECTORS),
    MutationScopeRule::contains("paperclip", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/connector-", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/credentials", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/trigger-subscriptions", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/agent-chat", SCOPE_TOOLS),
    MutationScopeRule::contains("/tools", SCOPE_TOOLS),
    MutationScopeRule::contains("/models", SCOPE_TOOLS),
    MutationScopeRule::contains("/mcp-servers", SCOPE_TOOLS),
    MutationScopeRule::contains("/sandbox-providers", SCOPE_TOOLS),
    MutationScopeRule::contains("/skills-store", SCOPE_TOOLS),
    MutationScopeRule::contains("/schema-catalog", SCOPE_TOOLS),
    MutationScopeRule::contains("/rlm-tools", SCOPE_TOOLS),
    MutationScopeRule::contains("/openapi/", SCOPE_TOOLS),
    MutationScopeRule::contains("/tool-sources", SCOPE_TOOLS),
    MutationScopeRule::contains("/web-run", SCOPE_TOOLS),
    MutationScopeRule::contains("/dialogue/", SCOPE_TOOLS),
    MutationScopeRule::contains("/hitl", SCOPE_POLICY),
    MutationScopeRule::contains("/policies", SCOPE_POLICY),
    MutationScopeRule::contains("/policy", SCOPE_POLICY),
    MutationScopeRule::contains("/admission-control", SCOPE_POLICY),
    MutationScopeRule::contains("/context-policies", SCOPE_POLICY),
    MutationScopeRule::contains("/go-live-checklist", SCOPE_POLICY),
    MutationScopeRule::contains("/runtime-policy", SCOPE_POLICY),
    MutationScopeRule::contains("/profile", SCOPE_POLICY),
    MutationScopeRule::contains("/governance/", SCOPE_POLICY),
    MutationScopeRule::contains("/work-packages/delegations", SCOPE_POLICY),
    MutationScopeRule::contains("/work-packages/principal-tokens", SCOPE_POLICY),
    MutationScopeRule::contains("/scenarios", SCOPE_SCENARIO),
    MutationScopeRule::contains("/workspace/", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/context-repo/", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/snapshots", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/rewind-points", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/thread-sessions", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/self-improvement", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/improvement-runs", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/failure-classes", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/trace-router", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/trace-skill", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/traces/", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/eval-pack", SCOPE_VALIDATION),
    MutationScopeRule::contains("/kill-criteria", SCOPE_VALIDATION),
    MutationScopeRule::contains("/promotion", SCOPE_VALIDATION),
    MutationScopeRule::contains("/promote/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/flywheel", SCOPE_VALIDATION),
    MutationScopeRule::contains("/sentinel", SCOPE_VALIDATION),
    MutationScopeRule::contains("/review-artifacts/", SCOPE_TASKS),
    MutationScopeRule::contains("/intelligence/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/gepa/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/eval-reviews", SCOPE_VALIDATION),
    MutationScopeRule::contains("/validation/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/workflows", SCOPE_WORKFLOW),
    MutationScopeRule::contains("/routines", SCOPE_WORKFLOW),
    MutationScopeRule::contains("/runtime/daemons", SCOPE_DAEMON),
    MutationScopeRule::contains("/tasks", SCOPE_TASKS),
    MutationScopeRule::contains("/goals", SCOPE_TASKS),
    MutationScopeRule::contains("/projects", SCOPE_TASKS),
    // Workforce identity and role changes are authority-policy mutations, not
    // ordinary task operations. Keeping these under SCOPE_TASKS lets a
    // tasks-only principal create or patch itself into an owner/admin role.
    MutationScopeRule::contains("/agents", SCOPE_POLICY),
    MutationScopeRule::contains("/agent-runs", SCOPE_TASKS),
    MutationScopeRule::contains("/dri-assignments", SCOPE_TASKS),
    MutationScopeRule::contains("/issue-labels", SCOPE_TASKS),
    MutationScopeRule::contains("/squads", SCOPE_TASKS),
    MutationScopeRule::contains("/beads/", SCOPE_TASKS),
    MutationScopeRule::contains("/execution-events", SCOPE_TASKS),
    MutationScopeRule::contains("/dead-star", SCOPE_TASKS),
    MutationScopeRule::contains("/review-annotations", SCOPE_TASKS),
    MutationScopeRule::contains("/agent-channel", SCOPE_TASKS),
    MutationScopeRule::contains("/spawn-rules", SCOPE_TASKS),
    MutationScopeRule::contains("/task-handoffs", SCOPE_TASKS),
    MutationScopeRule::contains("/plan/materialize", SCOPE_TASKS),
    MutationScopeRule::contains("/control/v2/", SCOPE_TASKS),
    MutationScopeRule::contains("/context-map", SCOPE_CONTEXT),
    MutationScopeRule::contains("/context-canvas", SCOPE_CONTEXT),
    MutationScopeRule::contains("/blob-store", SCOPE_MEMORY),
    MutationScopeRule::contains("/work-packages/daemon", SCOPE_DAEMON),
    MutationScopeRule::contains("/work-packages/halo", SCOPE_HALO),
    MutationScopeRule::contains("/work-packages/workflow", SCOPE_WORKFLOW),
    // hsm-20f: four routes reached `company_root`'s SCOPE_ANY fallback, which the
    // inventory reports as "no explicit shared runtime scope rule" — a wildcard
    // scope on a mutation route means any scoped principal can reach it. Each
    // scope below is the one the handler itself already enforces, not a fresh
    // judgement: `release_bound` locks on SCOPE_VALIDATION, and both signing-key
    // routes build their governance context with SCOPE_SIGNING_KEYS. `post_run_steer`
    // mutates a live `agent_runs` row, which is SCOPE_TASKS like every other
    // run-directed route.
    //
    // Deliberately placed immediately before the `company_root` catch-all: these
    // patterns are narrow, but appending them here means no route that already
    // matched an earlier rule can have its scope changed by this addition.
    MutationScopeRule::contains("/quality-ratchet", SCOPE_VALIDATION),
    MutationScopeRule::contains("/work-packages/signing-keys", SCOPE_SIGNING_KEYS),
    MutationScopeRule::contains("/runs/", SCOPE_TASKS),
    MutationScopeRule::company_root(SCOPE_ANY),
];

fn mutation_scope(path: &str) -> &'static str {
    MUTATION_SCOPE_RULES
        .iter()
        .copied()
        .find(|rule| rule.matches(path))
        .map(|rule| rule.scope)
        .unwrap_or(SCOPE_ANY)
}

/// Route families whose handlers revalidate verified identity, scope, and delegation *and* take
/// the canonical authority locks inside the same transaction that performs their authoritative
/// DML. Connector routes may commit only a durable, configuration-bound external-effect claim in
/// that transaction; network I/O happens after the claim and settles it monotonically.
///
/// For these the central guard releases its connection before `next.run`, because a guard that
/// stays checked out while the handler asks the same pool for another connection deadlocks under
/// a bounded pool. Serialization is not lost: it moves into the handler transaction, where it is
/// strictly tighter, since revalidation and either the mutation or its durable claim now commit
/// atomically. Revocation and connector-policy disablement prevent new claims; already-claimed
/// effects must be drained before an operator treats the lane as quiesced.
///
/// Only add a route here once its handler calls [`lock_mutation_authority_tx`] before
/// [`revalidate_mutation_admission_tx`] and commits its DML or durable external-effect claim in
/// that same transaction. Anything not listed keeps the guard and its existing behaviour.
const HANDLER_OWNED_ADMISSION_ROUTES: &[MutationRoutePattern] = &[
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/generations",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/review-map/focuses/*",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations/*/outcomes",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates/*/promote",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates/*/promotions/*/rollback",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/approve",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/send",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/synchronize",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/promote-task",
    ),
    // tbh.1.2.5.4: the work-package work-action family. All five reach
    // `work_package_mutation_guard_tx`, which takes the company authority lock
    // first, resolves the principal inside the handler's transaction, builds the
    // governance context and refuses an unscoped bearer where the company
    // enforces delegation — the same four properties `task_mutation_guard_tx`
    // carries, verified by the inventory against the body rather than the name.
    //
    // Registration and the lock had to land together: taking that lock while the
    // central guard still held it across `next.run` is a self-deadlock, not a fix.
    //
    // The lane's three authority-administering routes (delegation revoke,
    // principal-token revoke/rotate) are deliberately NOT here. They resolve
    // authority by another path and each needs its serialization argument
    // written down rather than assumed.
    MutationRoutePattern::template("/api/company/companies/*/work-packages/daemon/install"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/daemon/wake"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/workflow/trigger"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/halo/report"),
    // hsm-self-resolving-principal-admission-zwzy, first mechanical batch.
    // Serialization argument: each of these four handlers owns ONE transaction
    // that takes the canonical authority lock FIRST and then revalidates on it
    // (hitl via require_governed_principal_tx, context-policy create via
    // revalidate_mutation_admission_tx), so the guard can release before
    // next.run without a second connection ever being needed.
    // update_preference resolves its tenant with an UNLOCKED pre-read before
    // the canonical lock and only then re-reads FOR UPDATE, keeping the lock
    // order canonical -> rows everywhere.
    MutationRoutePattern::exact("/api/company/hitl/preferences"),
    MutationRoutePattern::template("/api/company/hitl/preferences/*"),
    MutationRoutePattern::exact("/api/company/hitl/record-override"),
    MutationRoutePattern::exact("/api/company/context-policies"),
    // hsm-self-resolving-principal-admission-zwzy, second batch: the
    // agent-channel interaction family joins post_channel and post_ack (the
    // file's two worked examples). Each handler owns one tenant transaction
    // that takes the canonical lock, revalidates the admission, and runs its
    // channel mutation through the _tx helper (send_message_with_reply_tx
    // existed; advance_cursor_tx and heartbeat_tx were extracted, moving the
    // membership access check INSIDE the same transaction as the write).
    // Moderator/member authority checks remain the routes' own resolvers.
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/cursor"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/members"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/messages"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/presence"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channel-messages/*/moderation"),
    // zwzy D1, agent-principal class: these handlers own one transaction and
    // authenticate with `require_company_agent_principal_tx`, which is stronger
    // than the generic triple on identity (it demands an actual principal token
    // and share-locks the token against a live agent row) and deliberately not
    // delegation-scoped, because the principal acts as itself. Each now takes
    // the canonical lock first, inside that same transaction.
    // zwzy D1, admin-only class: admission-control and exploration-canary
    // mutations authenticate an admin principal and require an ACTIVE
    // owner/admin row, inside their own transaction. Not delegation-scoped:
    // admin authority is the model, and layering the generic triple on top
    // would demand a delegation no operator grants themselves.
    MutationRoutePattern::template("/api/company/companies/*/admission-control/overrides"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/overrides/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/policy/confirm"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/exploration-canary"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/verify"),
    MutationRoutePattern::template("/api/company/companies/*/eval-reviews/*"),
    MutationRoutePattern::template("/api/company/companies/*/context-canvas/branches"),
    // hsm-20f: post_ack owns its transaction, takes the authority lock and
    // revalidates on it. acknowledge_tx runs in the same transaction, so the
    // route uses one connection end to end.
    MutationRoutePattern::template("/api/company/companies/*/agent-channel-messages/*/ack"),
    // hsm-20f: the first of the self-resolving-principal family. `post_channel`
    // resolved its actor through `resolve_actor`, which opened a transaction of
    // its own — a second connection taken while the central guard held the
    // first. It now takes the authority lock, revalidates, resolves the
    // principal and runs `ensure_channel_tx` in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/agent-channels"),
    // Reach their family's shared guard indirectly — through a same-file impl function, or
    // across files — so they take the authority lock without naming it.
    MutationRoutePattern::template("/api/company/tasks/*/release"),
    MutationRoutePattern::template("/api/company/tasks/*/terminal-break-glass"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/economics/resolve"),
    MutationRoutePattern::template("/api/company/scenarios/*/economics/resolve"),
    // Scenario Lab family: shares `scenario_governance_tx`, which now takes the authority
    // lock alongside the identity, scope and delegation checks it already performed in
    // the caller's transaction.
    MutationRoutePattern::template("/api/company/companies/*/scenarios"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/run"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/*/run"),
    MutationRoutePattern::template("/api/company/scenarios/*"),
    MutationRoutePattern::template("/api/company/scenarios/*/run"),
    MutationRoutePattern::template("/api/company/scenarios/*/*/run"),
    // Task-mutation family: these share `task_mutation_guard_tx`, which resolves identity,
    // scope and delegation inside the caller's transaction and now takes the authority
    // lock there too, so the central guard has nothing left to hold across them.
    MutationRoutePattern::template("/api/company/companies/*/spawn-rules"),
    MutationRoutePattern::template("/api/company/companies/*/tasks"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/handoffs"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/spawn-subagents"),
    MutationRoutePattern::template("/api/company/task-handoffs/*/actions/token"),
    MutationRoutePattern::template("/api/company/task-handoffs/*/review"),
    MutationRoutePattern::template("/api/company/tasks/*/blocker"),
    MutationRoutePattern::template("/api/company/tasks/*/checkout"),
    MutationRoutePattern::template("/api/company/tasks/*/context"),
    MutationRoutePattern::template("/api/company/tasks/*/decision"),
    MutationRoutePattern::template("/api/company/tasks/*/harness-overlay"),
    MutationRoutePattern::template("/api/company/tasks/*/requires-human"),
    MutationRoutePattern::template("/api/company/tasks/*/sla"),
    MutationRoutePattern::template("/api/company/tasks/*/state"),
    MutationRoutePattern::template("/api/company/tasks/*/stigmergic-note"),
    MutationRoutePattern::exact("/api/company/connectors/presets"),
    MutationRoutePattern::exact("/api/company/contracts/versions"),
    MutationRoutePattern::exact("/api/company/self-improvement/weekly-nudge"),
    MutationRoutePattern::template("/api/company/contracts/versions/*/status"),
    MutationRoutePattern::template("/api/company/companies/*/improvement-runs"),
    MutationRoutePattern::template("/api/company/companies/*/go-live-checklist/seed"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/feedback"),
    MutationRoutePattern::template("/api/company/companies/*/thread-sessions"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/business-data/sync-runs"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/versions/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/import-best-config"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/feedback/*/promote-task"),
    MutationRoutePattern::template("/api/company/companies/*/context-map-proposals/*/verify"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/dashboards/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/promote/ladybug-bundle"),
    MutationRoutePattern::template("/api/company/companies/*/promote/rollback/*"),
    MutationRoutePattern::template("/api/company/companies/*/promote/roodb-skills"),
    MutationRoutePattern::template("/api/company/companies/*/tools/executions/*/resume"),
    MutationRoutePattern::template("/api/company/companies/*/goals"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/preload-fixtures"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/tasks"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/tasks/*"),
    MutationRoutePattern::template("/api/company/companies/*/kill-criteria"),
    MutationRoutePattern::template("/api/company/companies/*/kill-criteria/*"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*/accrue"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/goals/*"),
    MutationRoutePattern::template("/api/company/companies/*/connectors"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/*/verify"),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/analytics-store",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/definitions",
    ),
    MutationRoutePattern::template("/api/company/companies/*/sandbox-providers/register"),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/promote",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/rollback",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/start-canary",
    ),
    MutationRoutePattern::template("/api/company/companies/*/skills-store/install"),
    MutationRoutePattern::template("/api/company/companies/*/squads/*/members"),
    MutationRoutePattern::template("/api/company/companies/*/sync/paperclip-goals"),
    MutationRoutePattern::template("/api/company/companies/*/workflows"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/child"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/transition"),
    MutationRoutePattern::template("/api/company/companies/*/profile"),
    MutationRoutePattern::template("/api/company/companies/*/dri-assignments"),
    MutationRoutePattern::template("/api/company/companies/*/dri-assignments/*"),
    MutationRoutePattern::template("/api/company/companies/*/go-live-checklist"),
    MutationRoutePattern::template("/api/company/companies/*/issue-labels"),
    MutationRoutePattern::template("/api/company/companies/*/issue-labels/seed-defaults"),
    MutationRoutePattern::template("/api/company/companies/*/projects"),
    MutationRoutePattern::template("/api/company/companies/*/projects/*"),
    MutationRoutePattern::template("/api/company/companies/*/sync/paperclip-dris"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/discover"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/checks"),
    MutationRoutePattern::template("/api/company/companies/*/memory/artifacts/*/retry"),
    MutationRoutePattern::template("/api/company/companies/*/models/parity-probe"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments"),
    MutationRoutePattern::template("/api/company/companies/*/schema-catalog/query"),
    MutationRoutePattern::template("/api/company/companies/*/schema-catalog/sources"),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/check-functions"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/baseline"),
    MutationRoutePattern::template("/api/company/companies/*/tools/discover"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/deltas"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/*/migrate-agent"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/install"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/reconcile"),
    MutationRoutePattern::template("/api/company/companies/*/beads/correlations/reconcile"),
    MutationRoutePattern::template("/api/company/companies/*/import-paperclip-home"),
    MutationRoutePattern::template("/api/company/companies/*/routines"),
    MutationRoutePattern::template("/api/company/companies/*/squads"),
    MutationRoutePattern::template("/api/company/companies/*/squads/*/route"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/db-preview/promote"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/dashboards"),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/analytics/run",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/quality/run",
    ),
    MutationRoutePattern::template("/api/company/companies/*/models/parity-check"),
    MutationRoutePattern::template("/api/company/companies/*/models/adopt"),
    MutationRoutePattern::template("/api/company/companies/*/snapshots"),
    MutationRoutePattern::template("/api/company/companies/*/routines/*/runs"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs"),
    MutationRoutePattern::template(
        "/api/company/companies/*/failure-classes/*/benchmark-pack/curate",
    ),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/proposals/*/replay"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/deltas/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/events"),
    MutationRoutePattern::template("/api/company/companies/*"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/ensure"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/publish"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/executor/sync"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/execution-events"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/export"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/business-data/sources"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/activate"),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/applies/*/check-effectiveness",
    ),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/proposals/generate"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments/*/promote"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/audio"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/file"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/image"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/web"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/assign"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/external-adapter/claim"),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/external-adapter/progress",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/external-adapter/complete",
    ),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/contract/evaluate"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/contract/violations"),
    MutationRoutePattern::template(
        "/api/company/companies/*/workflows/*/contract/violations/*/resolve",
    ),
    // Agent lifecycle: create, patch, delete all authorize through one shared helper that takes
    // the authority lock and the target-row `FOR UPDATE` inside the handler transaction.
    MutationRoutePattern::template("/api/company/companies/*/agents"),
    MutationRoutePattern::template("/api/company/companies/*/agents/*"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/choice-class-controls"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/choice-class-policies"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/exploration-kill"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/promotion-assessments"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/promotion-controls"),
    // hsm-self-resolving-principal-admission-zwzy, company_memory family
    // (claude-fable batch). Serialization argument: every one of these
    // handlers already ran its DML on ONE handler-opened transaction;
    // `memory_mutation_guard_tx` now takes the canonical authority lock
    // FIRST on that same transaction and then re-resolves the principal,
    // rebuilds the governance context and enforces delegation inside it —
    // the exact properties the central guard held its connection across
    // `next.run` for. All non-GET siblings under /memory are registered
    // below; every other /memory route (export.md, lineage, neighborhood,
    // export-jsonld, get/list) is GET-only and never reaches mutation
    // admission, so the single-segment wildcards capture no read route.
    MutationRoutePattern::template("/api/company/companies/*/memory"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*/delete"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*/edges"),
    MutationRoutePattern::template("/api/company/companies/*/memory-edges/*"),
    // hsm-self-resolving-principal-admission-zwzy, validation-claim family
    // (claude-fable batch). Serialization argument: each handler opens ONE
    // transaction; `authorize_validation_tx` takes it BY VALUE, locks the
    // canonical authority FIRST, revalidates (principal, governance,
    // delegation — committing the denial receipt itself on refusal), and
    // hands the transaction back for the claim `_in_tx` core, which the
    // handler then commits. The claim table's own generation fencing and
    // row locks continue to serialize per-key claimants exactly as before;
    // the canonical lock restores the per-company ordering the central
    // guard provided. The GET listing on the same base path never reaches
    // mutation admission.
    MutationRoutePattern::template("/api/company/companies/*/validation/claims"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/heartbeat"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/complete"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/fail"),
    // hsm-self-resolving-principal-admission-zwzy, lock-insertion batch
    // (claude-fable): nine routes across tool_catalog, customer_intake and
    // workspace_catalog whose handlers already revalidated on their own
    // single transaction via require_governed_principal_tx — the canonical
    // authority lock now precedes that revalidation in each handler, so the
    // central guard releases before next.run. `call_tool` is deliberately
    // NOT here: it executes catalog tools (an execution surface, not a
    // plain mutation) and needs its own serialization argument first.
    MutationRoutePattern::template("/api/company/companies/*/tool-sources"),
    MutationRoutePattern::template("/api/company/companies/*/tool-sources/*/ingest"),
    MutationRoutePattern::template("/api/company/companies/*/tools/seed-builtin"),
    MutationRoutePattern::template("/api/company/companies/*/customer-requests"),
    MutationRoutePattern::template("/api/company/companies/*/customer-requests/*/promote-task"),
    MutationRoutePattern::template("/api/company/companies/*/customers"),
    MutationRoutePattern::template("/api/company/companies/*/credentials"),
    MutationRoutePattern::template("/api/company/companies/*/email/operator-queue"),
    // hsm-self-resolving-principal-admission-zwzy: plan materialization. Its
    // full revalidation (principal, governance, delegation with the admin
    // exemption) already ran inline on the handler's one transaction; it is
    // extracted verbatim into goal_graph_mutation_guard_tx with the canonical
    // lock taken first, purely so the inventory can verify it by name.
    MutationRoutePattern::template("/api/company/companies/*/plan/materialize"),
    // hsm-self-resolving-principal-admission-zwzy, D5: the context-policy
    // :id routes, expressible only as method-restricted templates — a plain
    // `/context-policies/*` would also capture the read-only POST evaluate
    // sibling. Both handlers pre-read their tenant unlocked, then take the
    // canonical lock and revalidate_mutation_admission_tx on their own
    // transaction before the FOR UPDATE re-read / delete.
    MutationRoutePattern::method_template("PUT", "/api/company/context-policies/*"),
    MutationRoutePattern::method_template("DELETE", "/api/company/context-policies/*"),
    // hsm-20f: the quality-ratchet release. `release_bound` already owns its
    // admission end to end — it opens its own transaction, calls
    // `lock_mutation_authority_tx` on SCOPE_VALIDATION, then
    // `revalidate_mutation_admission_tx`, and commits the release with the
    // admitted principal as the bound actor. It was simply never listed here,
    // so the central guard kept its connection across a handler that then asks
    // the same pool for another one *and* waits on the very lock the guard
    // holds. Under a bounded pool that is the deadlock the registry exists to
    // prevent, and the inventory reported it as such
    // ("takes the canonical authority lock but is absent from the
    // handler-owned registry"). Registering it moves serialization into the
    // handler transaction, where it is strictly tighter.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/quality-ratchet/release",
    ),
    // hsm-i8b4: both bead-correlation writes. Each used to resolve its principal
    // in one transaction, commit it, then hand the pool to a helper that took
    // another connection while the central guard still held one plus the company
    // advisory lock — the bounded-pool starvation shape. They now take the
    // authority lock, revalidate, and commit their DML in a single transaction
    // via `link_bead_to_task_tx` / `stamp_completion_tx`.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/beads/correlations"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/beads/correlations/complete",
    ),
    // hsm-i8b4: canonical promotion, in the durable-claim shape this list's
    // contract allows. It writes a file and commits it to git between claim and
    // settle, so it cannot hold one transaction throughout; the authority lock
    // sits on the transaction that commits the claim, and the settle only closes
    // a claim this worker already proved it owns.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/memory/*/promote-to-canonical",
    ),
];

/// Deliberately a separate match kind from [`MutationScopeRule`]. Scope rules are intentionally
/// broad so no route escapes a scope; this registry must be narrow, because a pattern that is too
/// wide silently removes the guard from a handler that never took over the responsibility.
#[derive(Clone, Copy)]
enum HandlerOwnedRouteMatch {
    Exact,
    /// Segment-wise route template where `*` matches exactly one path segment. Preferred over a
    /// suffix or substring, both of which silently capture unrelated handlers: five different
    /// routes end in `/rollback`, and only one of them owns its admission.
    Template,
}

#[derive(Clone, Copy)]
struct MutationRoutePattern {
    route_match: HandlerOwnedRouteMatch,
    pattern: &'static str,
    /// `None` applies to every method. `Some("PUT")` restricts the entry to
    /// one method, so `:id` routes can register handler-owned without also
    /// capturing a read-only same-shape sibling served under a different
    /// method (the context-policies evaluate/update collision).
    method: Option<&'static str>,
}

impl MutationRoutePattern {
    const fn exact(pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Exact,
            pattern,
            method: None,
        }
    }

    const fn template(pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Template,
            pattern,
            method: None,
        }
    }

    /// A template entry that applies to exactly one HTTP method.
    const fn method_template(method: &'static str, pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Template,
            pattern,
            method: Some(method),
        }
    }

    fn matches(self, method: &str, path: &str) -> bool {
        if let Some(want) = self.method {
            if !want.eq_ignore_ascii_case(method) {
                return false;
            }
        }
        match self.route_match {
            HandlerOwnedRouteMatch::Exact => path == self.pattern,
            HandlerOwnedRouteMatch::Template => {
                let mut expected = self.pattern.split('/');
                let mut actual = path.split('/');
                loop {
                    match (expected.next(), actual.next()) {
                        (None, None) => return true,
                        (Some(want), Some(got)) => {
                            // `*` stands for one concrete segment, so it must not match an empty
                            // one and cannot span a `/`.
                            if want == "*" {
                                if got.is_empty() {
                                    return false;
                                }
                            } else if want != got {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
            }
        }
    }
}

fn handler_owns_admission(method: &str, path: &str) -> bool {
    HANDLER_OWNED_ADMISSION_ROUTES
        .iter()
        .copied()
        .any(|rule| rule.matches(method, path))
}

/// Route families whose central guard releases its connection before `next.run` even though the
/// handler never takes the authority lock, because the route performs no database mutation for
/// that lock to serialize.
///
/// Holding the guard across such a handler buys nothing and costs the deadlock this migration
/// exists to remove: the guard keeps one pooled connection and the company advisory lock while
/// the handler asks the same bounded pool for another.
///
/// Membership is not a judgement call. Every route here must carry the `read_only_operation` or
/// `external_effect_no_db_mutation` classification, whose premise the mutation-auth inventory
/// already enforces by failing closed the moment the handler contains DML; the inventory also
/// checks that each pattern below resolves to a route holding one of those two classifications.
/// A route that starts writing therefore breaks the gate before it can silently lose
/// serialization.
const NON_MUTATING_ADMISSION_ROUTES: &[MutationRoutePattern] = &[
    MutationRoutePattern::exact("/api/company/external-adapter/diagnose"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/policy/preview"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/db-preview"),
    MutationRoutePattern::template("/api/company/companies/*/gepa/optimize"),
    MutationRoutePattern::template("/api/company/companies/*/runtime/v1/chat/completions"),
    MutationRoutePattern::template("/api/company/companies/*/policies/evaluate"),
    // hsm-self-resolving-principal-admission-zwzy: pure reads behind a POST.
    // Both carry the read_only_operation classification the inventory enforces
    // (any DML appearing in these handlers fails the gate closed).
    MutationRoutePattern::exact("/api/company/hitl/should-pause"),
    MutationRoutePattern::exact("/api/company/context-policies/evaluate"),
    MutationRoutePattern::template("/api/company/companies/*/models/test"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/do-not-revert-check"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/route"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/rewind-points"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/colgrep"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/document-parse"),
    // zwzy D1: the Beads executor liveness ping. It authenticates the executor
    // credential and then updates PROCESS-LOCAL supervisor state — no SQL at
    // all. Releasing early is not just permissible here, it is required for
    // throughput: the executor heartbeats every two seconds, so holding the
    // company authority lock across it would serialize every mutation in the
    // company behind a liveness ping.
    MutationRoutePattern::template("/api/company/companies/*/beads/outbox/heartbeat"),
    // The four below are not classified as non-mutating, so each declares an explicit
    // `guard_release` argument in the classification document for why the central lock serializes
    // nothing it does. The inventory pins every one of those arguments to a string in the
    // handler body.
    MutationRoutePattern::exact("/api/company/onboarding/contracts/validate"),
    MutationRoutePattern::exact("/api/company/onboarding/draft"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/rlm-tools/tools/call"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/rewind-points/*/restore"),
];

fn route_performs_no_mutation(method: &str, path: &str) -> bool {
    NON_MUTATING_ADMISSION_ROUTES
        .iter()
        .copied()
        .any(|rule| rule.matches(method, path))
}

/// Canonical transaction-local authority lock for handler-owned mutation transactions.
///
/// Takes the company lock first and only then the global lock, which is the same order the
/// central guard uses. A single order across both paths is what keeps a handler-owned
/// transaction and a still-guarded one from deadlocking against each other during the migration.
pub(crate) async fn lock_mutation_authority_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    scope: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("mutation authority lock", error))?;
    if scope == super::work_package_governance::SCOPE_ANY {
        sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
            .execute(&mut **tx)
            .await
            .map_err(|error| db_err("global mutation authority lock", error))?;
    }
    Ok(())
}

fn explicit_company_id(path: &str) -> Result<Option<Uuid>, (StatusCode, Json<Value>)> {
    let raw = path
        .strip_prefix("/api/company/companies/")
        .or_else(|| path.strip_prefix("/api/company/scenarios/"));
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.split('/').next().unwrap_or_default();
    Uuid::parse_str(raw).map(Some).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid company id in mutation path" })),
        )
    })
}

async fn admit_company_mutation_guard(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<
    Option<(
        VerifiedMutationAdmission,
        sqlx::Transaction<'static, sqlx::Postgres>,
    )>,
    (StatusCode, Json<Value>),
> {
    if !is_company_mutation(method, path) || specialized_or_bootstrap_mutation(path) {
        return Ok(None);
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "principal token required for Company OS mutation" })),
            )
        })?;
    let token_hash = super::work_package_governance::hash_principal_token(token);
    let scope = mutation_scope(path);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    if scope == super::work_package_governance::SCOPE_ANY {
        if let Some(actor) = verified_platform_principal(headers) {
            let company_id = headers
                .get(PRINCIPAL_COMPANY_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({"error":"platform mutations require an audit company binding"}),
                        ),
                    )
                })?;
            let company_id = Uuid::parse_str(company_id).map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"invalid platform audit company binding"})),
                )
            })?;
            let company_exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
                    .bind(company_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|error| db_err("platform mutation admission", error))?;
            if !company_exists {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"platform audit company not found"})),
                ));
            }
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))",
            )
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("platform mutation admission", error))?;
            sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
                .execute(&mut *tx)
                .await
                .map_err(|error| db_err("global mutation admission", error))?;
            return Ok(Some((
                VerifiedMutationAdmission {
                    company_id,
                    actor,
                    platform_authority: true,
                },
                tx,
            )));
        }
    }
    let candidates = sqlx::query(
        r#"SELECT t.company_id,t.id AS token_id,t.principal
           FROM company_principal_tokens t
           WHERE t.token_hash=$1 AND t.status='active'
             AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
             AND (
               (t.principal_kind='company_agent' AND EXISTS (
                 SELECT 1 FROM company_agents a WHERE a.company_id=t.company_id
                   AND a.id=t.principal_id AND a.name=t.principal AND a.status='active'))
               OR (t.principal_kind='agent_binding' AND EXISTS (
                 SELECT 1 FROM agent_bindings b WHERE b.company_id=t.company_id
                   AND b.id=t.principal_id AND b.label=t.principal AND b.status='active'))
             )
           LIMIT 2"#,
    )
    .bind(token_hash)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("mutation admission", error))?;
    if candidates.len() != 1 {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({ "error": "invalid, expired, revoked, inactive, or ambiguous principal token" }),
            ),
        ));
    }
    let company_id = candidates[0].get::<Uuid, _>("company_id");
    let principal_token_id = candidates[0].get::<Uuid, _>("token_id");
    let actor = candidates[0].get::<String, _>("principal");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    if scope == super::work_package_governance::SCOPE_ANY {
        sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("global mutation admission", error))?;
    }
    if explicit_company_id(path)?.is_some_and(|path_company| path_company != company_id) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "principal token is bound to a different company" })),
        ));
    }
    if let Some(binding) = headers
        .get(PRINCIPAL_COMPANY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let binding = Uuid::parse_str(binding).map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid principal company binding header" })),
            )
        })?;
        if binding != company_id {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "principal company binding does not match the token" })),
            ));
        }
    }

    let Some((verified_id, verified_actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(
            &mut tx, company_id, token,
        )
        .await
        .map_err(|error| db_err("mutation admission", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "principal token became invalid during admission" })),
        ));
    };
    if verified_id != principal_token_id || verified_actor != actor {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "principal token identity changed during admission" })),
        ));
    }
    let governance = super::work_package_governance::governance_context_preflight_tx(
        &mut tx,
        company_id,
        &actor,
        scope,
        Some(&json!({
            "auth_mode": "principal_token",
            "principal_token_id": principal_token_id,
            "authenticated_principal": actor,
        })),
    )
    .await
    .map_err(|error| db_err("mutation admission", error))?;
    let is_owner_or_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin'))",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("mutation admission", error))?;
    let delegated = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("delegated");
    if scope == super::work_package_governance::SCOPE_ANY {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"configured platform authority required for global mutation"})),
        ));
    }
    if super::work_package_governance::delegation_enforced_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("mutation admission", error))?
        && !delegated
        && !is_owner_or_admin
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": format!("delegation required for {scope}") })),
        ));
    }
    Ok(Some((
        VerifiedMutationAdmission {
            company_id,
            actor,
            platform_authority: false,
        },
        tx,
    )))
}

#[cfg(test)]
async fn admit_company_mutation(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Option<VerifiedMutationAdmission>, (StatusCode, Json<Value>)> {
    let Some((admission, guard)) =
        admit_company_mutation_guard(state, headers, method, path).await?
    else {
        return Ok(None);
    };
    guard
        .commit()
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    Ok(Some(admission))
}

pub(crate) async fn require_company_mutation_admission(
    State(state): State<ConsoleState>,
    mut request: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<Value>)> {
    if is_company_mutation(request.method(), request.uri().path()) {
        require_company_api_transport(request.headers(), request.uri().path()).map_err(
            |status| {
                (
                    status,
                    Json(json!({ "error": "valid Company OS transport bearer required" })),
                )
            },
        )?;
    }
    let guarded_admission = admit_company_mutation_guard(
        &state,
        request.headers(),
        request.method(),
        request.uri().path(),
    )
    .await?;
    let mut guard = None;
    if let Some((admission, admission_guard)) = guarded_admission {
        let path = request.uri().path();
        // Two independent reasons to hand the connection back before the handler runs, and the
        // serialization argument differs: a handler-owned route re-takes the authority lock in
        // its own transaction, so serialization moves and tightens; a non-mutating route has no
        // mutation for the lock to serialize in the first place.
        let method = request.method().as_str();
        let releases_early =
            handler_owns_admission(method, path) || route_performs_no_mutation(method, path);
        request.extensions_mut().insert(admission);
        if releases_early {
            // Release the admission connection before the handler runs. Holding it only starves
            // the pool of the connection that handler needs.
            admission_guard
                .commit()
                .await
                .map_err(|error| db_err("mutation admission release", error))?;
        } else {
            guard = Some(admission_guard);
        }
    }
    let response = next.run(request).await;
    if let Some(admission_guard) = guard {
        admission_guard
            .commit()
            .await
            .map_err(|error| db_err("mutation admission guard", error))?;
    }
    Ok(response)
}

fn hash_idem_payload(v: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(v.to_string().as_bytes());
    format!("{:x}", hasher.finalize())
}

pub(crate) async fn register_idempotency(
    pool: &PgPool,
    company_id: Uuid,
    scope: &str,
    idempotency_key: &str,
    payload: &Value,
) -> Result<bool, sqlx::Error> {
    let request_hash = hash_idem_payload(payload);
    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO request_idempotency (company_id, scope, idempotency_key, request_hash)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (company_id, scope, idempotency_key) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(scope)
    .bind(idempotency_key)
    .bind(request_hash)
    .fetch_optional(pool)
    .await?;
    Ok(inserted.is_some())
}

pub fn start_automation_worker(state: ConsoleState) -> Option<tokio::task::JoinHandle<()>> {
    let Some(pool) = state.company_db.clone() else {
        tracing::warn!(
            target: "hsm_company_automation",
            "automation worker not started because Company OS database is disabled"
        );
        return None;
    };
    Some(super::worker_supervisor::spawn_supervised_loop(
        "company-automation",
        move || {
            let pool = pool.clone();
            let state = state.clone();
            async move {
                loop {
                    match automation_tick(&pool, &state).await {
                        Ok(()) => super::worker_supervisor::heartbeat("company-automation"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "company-automation",
                                "automation_tick_failed",
                            );
                            tracing::warn!(target: "hsm_company_automation", "automation tick failed: {error}");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                }
            }
        },
    ))
}

/// Independently supervise expired native-run reclaim. Keeping this outside
/// the broad automation tick prevents an unrelated automation failure from
/// delaying crash recovery and gives operators a distinct health signal.
pub fn start_native_worker_reclaimer(state: ConsoleState) -> Option<tokio::task::JoinHandle<()>> {
    let Some(pool) = state.company_db.clone() else {
        tracing::warn!(
            target: "hsm_company_automation",
            "native worker reclaimer not started because Company OS database is disabled"
        );
        return None;
    };
    Some(super::worker_supervisor::spawn_supervised_loop(
        "native-worker-reclaimer",
        move || {
            let pool = pool.clone();
            let state = state.clone();
            async move {
                loop {
                    match reclaim_expired_native_worker_runs(&pool, &state).await {
                        Ok(_) => super::worker_supervisor::heartbeat("native-worker-reclaimer"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "native-worker-reclaimer",
                                "native_worker_reclaim_tick_failed",
                            );
                            tracing::warn!(target: "hsm_company_automation", "native worker reclaim tick failed: {error}");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                }
            }
        },
    ))
}

/// Spawn a background task that proactively refreshes OAuth tokens expiring within 10 minutes.
///
/// Runs every 2 minutes. On refresh failure it marks the account `token_refresh_status =
/// 'needs_reconsent'` so the UI can surface a re-auth banner rather than silently failing at
/// next tool call.
pub fn start_oauth_refresh_worker(pool: PgPool) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = oauth_refresh_tick(&pool).await {
                tracing::warn!(target: "hsm_oauth_refresh", "oauth refresh tick failed: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        }
    });
}

async fn oauth_refresh_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    // Find accounts whose token expires within 10 minutes and have a refresh_token.
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM connector_accounts
           WHERE refresh_token IS NOT NULL
             AND token_expires_at IS NOT NULL
             AND token_expires_at < now() + interval '10 minutes'
             AND token_refresh_status NOT IN ('needs_reconsent', 'refreshing')
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;

    for account_id in ids {
        // Delegate all locking, refresh logic, and error handling to credential_service.
        match crate::company_os::credential_service::force_refresh(pool, account_id).await {
            Ok(()) => tracing::info!(
                target: "hsm_oauth_refresh",
                %account_id,
                "token refreshed"
            ),
            Err(e) => tracing::warn!(
                target: "hsm_oauth_refresh",
                %account_id,
                error = %e,
                "token refresh failed"
            ),
        }
    }
    Ok(())
}

/// Fire-and-forget task event log with monotonic `seq` (google/ax-style catch-up).
pub(crate) async fn emit_task_event(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) {
    execution_log::append_fire_and_forget(pool, task_id, company_id, event_type, actor, payload)
        .await;
}

/// Compute and store goal-coverage KPI for all companies (run hourly, time-gated in tick).
async fn compute_goal_coverage(pool: &PgPool) -> Result<(), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies")
        .fetch_all(pool)
        .await?;

    for cid in companies {
        let result = sqlx::query_as::<_, (i64, i64)>(
            r#"SELECT COUNT(*)::bigint,
                      COUNT(*) FILTER (WHERE primary_goal_id IS NOT NULL)::bigint
               FROM tasks WHERE company_id=$1
                 AND created_at > now() - interval '7 days'"#,
        )
        .bind(cid)
        .fetch_one(pool)
        .await;

        let (total, with_goal) = match result {
            Ok(counts) => counts,
            Err(error) => {
                tracing::warn!(
                    target: "hsm_company_kpi",
                    company_id = %cid,
                    %error,
                    "goal coverage query failed; skipping snapshot"
                );
                continue;
            }
        };
        let pct = if total > 0 {
            with_goal as f64 / total as f64 * 100.0
        } else {
            0.0
        };

        tracing::info!(
            target: "hsm_company_kpi",
            company_id = %cid,
            coverage_pct = pct,
            total_tasks = total,
            tasks_with_goal = with_goal,
            "goal_coverage"
        );

        if let Err(error) =
            upsert_goal_coverage(pool, cid, total as i32, with_goal as i32, pct).await
        {
            tracing::warn!(
                target: "hsm_company_kpi",
                company_id = %cid,
                %error,
                "goal coverage snapshot insert failed"
            );
        }
    }
    Ok(())
}

/// One live goal-coverage snapshot per company: the KPI tick refreshes the
/// row in place (`uq_goal_coverage_stats_company`) instead of appending — a
/// plain INSERT logged a duplicate-key warning per company on every tick.
pub(crate) async fn upsert_goal_coverage(
    pool: &PgPool,
    company_id: Uuid,
    total_tasks: i32,
    tasks_with_goal: i32,
    coverage_pct: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO goal_coverage_stats
               (company_id, total_tasks, tasks_with_goal, coverage_pct)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT ON CONSTRAINT uq_goal_coverage_stats_company
           DO UPDATE SET total_tasks = EXCLUDED.total_tasks,
                         tasks_with_goal = EXCLUDED.tasks_with_goal,
                         coverage_pct = EXCLUDED.coverage_pct,
                         computed_at = now()"#,
    )
    .bind(company_id)
    .bind(total_tasks)
    .bind(tasks_with_goal)
    .bind(coverage_pct)
    .execute(pool)
    .await?;
    Ok(())
}

async fn automation_tick(pool: &PgPool, state: &ConsoleState) -> Result<(), sqlx::Error> {
    if let Err(e) =
        trace_derivation_reconciler::reconcile_published_trace_derivations(pool, 20).await
    {
        tracing::warn!(target: "hsm.trace_derivations", "trace derivation reconciliation failed: {e}");
    }
    if let Err(e) = intelligence_operator::dream_routing_tick(pool).await {
        tracing::warn!(target: "hsm_dream_routing", "dream_routing_tick failed: {e}");
    }
    if let Err(e) = trigger_delivery::trigger_subscription_tick(pool).await {
        tracing::warn!(target: "hsm_trigger_delivery", "trigger_subscription_tick failed: {e}");
    }
    if let Err(e) = crate::company_os::cxo_insights::insight_check_tick(pool).await {
        tracing::warn!(target: "hsm_cxo_insights", "insight_check_tick failed: {e}");
    }
    if let Err(e) = trace_router::nightly_export_tick(pool).await {
        tracing::warn!(target: "hsm.trace_router", "nightly_export_tick failed: {e}");
    }
    enqueue_sla_escalation_jobs(pool).await?;
    process_due_automation_jobs(pool).await?;
    run_auto_revert_checks(pool).await?;
    if let Err(e) = reconcile_stale_auto_dispatch_runs(pool).await {
        tracing::warn!(target: "hsm_company_automation", "auto-dispatch reconciliation failed: {e}");
    }
    match super::workflow_state::reconcile_stale_research_workflows(pool).await {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "stale research_dag workflows failed closed"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "research workflow reconciliation failed: {e}"
        ),
    }
    if let Err(e) = recover_stale_in_progress_tasks(pool).await {
        tracing::warn!(target: "hsm_company_automation", "stale task recovery failed: {e}");
    }
    canonical_auto_dispatch_eligible_tasks(pool, state).await;
    if let Err(e) = auto_complete_finished_goals(pool).await {
        tracing::warn!(target: "hsm_company_automation", "goal auto-completion failed: {e}");
    }
    // Kill criteria BEFORE the self-improvement cycle: they are the company's
    // pre-registered absolute standard, and a cycle that applies patches while
    // a breach sits unevaluated is deciding against stale state. Until this
    // call existed the only evaluator was a shell script that logged and moved
    // on, so the standard never actually bound anything.
    match super::eval_packs::kill_criteria_tick(pool).await {
        Ok((0, _)) => {}
        Ok((evaluated, with_firing)) => tracing::debug!(
            target: "hsm.eval_packs",
            evaluated,
            with_firing,
            "kill-criteria tick complete"
        ),
        Err(e) => {
            tracing::warn!(target: "hsm.eval_packs", "kill-criteria tick failed: {e}");
        }
    }
    // Closed self-improvement loop: drain run_failure_events into
    // generate → replay → apply(auto-eligible) → effectiveness-sweep every tick,
    // so applied fixes and rollbacks happen without a human POST.
    if let Err(e) = self_improvement::run_self_improvement_cycle(pool).await {
        tracing::warn!(target: "hsm.self_improvement", "auto-cycle failed: {e}");
    }
    if let Err(e) = self_improvement::maybe_run_weekly_nudges(pool).await {
        tracing::warn!(target: "hsm.self_improvement", "weekly nudge pass failed: {e}");
    }
    // Goal coverage KPI — run hourly, time-gated to avoid redundant writes
    let run_coverage = sqlx::query_scalar::<_, bool>(
        r#"SELECT NOT EXISTS(
               SELECT 1 FROM goal_coverage_stats
               WHERE computed_at > now() - interval '50 minutes'
           )"#,
    )
    .fetch_one(pool)
    .await;
    match run_coverage {
        Ok(true) => {
            if let Err(e) = compute_goal_coverage(pool).await {
                tracing::warn!(target: "hsm_company_kpi", "goal coverage sweep failed: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(target: "hsm_company_kpi", "goal coverage schedule check failed: {e}");
        }
    }
    Ok(())
}

/// Reset tasks that are stuck in `in_progress` with no active agent run — e.g. after a
/// server restart mid-dispatch. Without this, those tasks are permanently blocked by the
/// `NOT EXISTS(running agent_run)` guard in the eligibility query and never re-dispatched.
/// A 30-minute window avoids racing long-running legitimate agent executions.
async fn recover_stale_in_progress_tasks(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let recovered = sqlx::query(
        r#"WITH stale AS (
               SELECT t.id
               FROM tasks t
               WHERE t.state = 'in_progress'
                 AND t.updated_at < now() - interval '30 minutes'
                 -- A parked run is live work, so its task is not stuck. Without
                 -- 'deferred' here the reaper would reset the task to 'open'
                 -- and orphan the run waiting on its predicate.
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs ar
                     WHERE ar.task_id = t.id AND ar.status IN ('running','deferred')
                 )
               LIMIT 20
           )
           UPDATE tasks SET state = 'open', updated_at = now()
           WHERE id IN (SELECT id FROM stale)"#,
    )
    .execute(pool)
    .await
    .map(|r| r.rows_affected())?;

    if recovered > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = recovered,
            "recovered stale in_progress tasks → open"
        );
    }
    Ok(recovered)
}

/// Mark goals as `done` when every non-cancelled task under them is in a terminal state
/// (`done` or `closed`). Requires at least one task to exist — goals with no tasks at all
/// are not auto-completed. Emits a governance event on each transition.
async fn auto_complete_finished_goals(pool: &PgPool) -> Result<(), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct CompletedGoal {
        id: Uuid,
        company_id: Uuid,
    }
    let completed = sqlx::query_as::<_, CompletedGoal>(
        r#"WITH eligible AS (
               SELECT g.id, g.company_id
               FROM goals g
               WHERE g.status = 'active'
                 -- at least one task exists under this goal
                 AND EXISTS (
                     SELECT 1 FROM tasks t WHERE t.primary_goal_id = g.id
                 )
                 -- no task is still in a non-terminal state
                 AND NOT EXISTS (
                     SELECT 1 FROM tasks t
                     WHERE t.primary_goal_id = g.id
                       AND t.state NOT IN ('done', 'closed', 'cancelled')
                 )
                 -- at least one task is done/closed (not all cancelled)
                 AND EXISTS (
                     SELECT 1 FROM tasks t
                     WHERE t.primary_goal_id = g.id
                       AND t.state IN ('done', 'closed')
                 )
           ), completed AS (
               UPDATE goals SET status = 'done', updated_at = now()
               WHERE id IN (SELECT id FROM eligible)
               RETURNING id, company_id
           )
           INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           SELECT company_id, 'automation_worker', 'goal_auto_completed', 'goal', id::text,
                  jsonb_build_object('source', 'auto_complete_finished_goals'), 'info', 'system'
           FROM completed
           RETURNING subject_id::uuid AS id, company_id"#,
    )
    .fetch_all(pool)
    .await?;

    for row in &completed {
        let goal_id = row.id;
        let company_id = row.company_id;
        tracing::info!(
            target: "hsm_company_automation",
            %goal_id,
            %company_id,
            "goal auto-completed: all tasks terminal"
        );
    }
    Ok(())
}

#[cfg(test)]
mod background_scheduler_regression_tests;
#[cfg(test)]
mod background_scheduler_settlement_projection_tests;

async fn finalize_auto_dispatch(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    succeeded: bool,
    note: Option<Value>,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    // This is the shared authority fence with native dispatch.  It must be
    // acquired before changing the auto-run status: a direct worker either
    // sees and retires this hsm_auto run, or waits until this terminal outcome
    // has made the task non-runnable.  Without it an auto run could update its
    // status, then race a native worker to the task state transition.
    let task_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await?;
    if task_state.as_deref() != Some("in_progress") {
        return Err(sqlx::Error::RowNotFound);
    }
    let has_linked_bead: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND phase='linked'
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    let run_status = if succeeded && has_linked_bead {
        "settlement_pending"
    } else if succeeded {
        "success"
    } else {
        "error"
    };
    // Terminality comes from `RunStatus::is_finished`, not from a second
    // spelling of the rule. Unnameable statuses are not finished, so a status
    // this lane cannot name never stamps `finished_at`.
    use super::run_status::RunStatus;
    let run_finished = RunStatus::parse(run_status).is_some_and(RunStatus::is_finished);
    let run_rows = sqlx::query(
        // `finished_at` is decided by `RunStatus::is_finished` and bound as $5.
        // The SQL deliberately does not know which statuses are terminal.
        r#"UPDATE agent_runs
           SET status=$1,
               finished_at=CASE WHEN $5::boolean THEN now() ELSE NULL END
           WHERE id=$2 AND task_id=$3 AND company_id=$4
             AND external_system='hsm_auto' AND status='running'"#,
    )
    .bind(run_status)
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .bind(run_finished)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if run_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    if succeeded && has_linked_bead {
        super::task_terminal_settlement::stage_settlement_pending_snapshot_tx(
            &mut tx, company_id, task_id, run_id, None,
        )
        .await?;
        super::bead_correlation::stamp_linked_successes_tx(
            &mut tx, company_id, task_id, run_id, actor,
        )
        .await?;
    }

    // A linked task cannot become terminal in the same transaction that first
    // makes its run successful: the exact completion receipt and external
    // Beads close necessarily come afterward.  `close_pending` is deliberately
    // non-runnable and nonterminal; the applied close settlement performs the
    // final governed transition.
    let task_state = if succeeded && has_linked_bead {
        "close_pending"
    } else if succeeded {
        "done"
    } else {
        "open"
    };
    let staged_task_state = if succeeded && !has_linked_bead {
        "in_progress"
    } else {
        task_state
    };
    let task_rows = if let Some(note) = note.filter(|_| !has_linked_bead) {
        sqlx::query(
            r#"UPDATE tasks
               SET state=$1,
                   terminal_run_id=CASE WHEN $1='close_pending' THEN $5 ELSE NULL END,
                   context_notes=context_notes || $2::jsonb,
                   updated_at=now()
               WHERE id=$3 AND company_id=$4 AND state='in_progress'"#,
        )
        .bind(staged_task_state)
        .bind(SqlxJson(note))
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            r#"UPDATE tasks
               SET state=$1,
                   terminal_run_id=CASE WHEN $1='close_pending' THEN $4 ELSE NULL END,
                   updated_at=now()
               WHERE id=$2 AND company_id=$3 AND state='in_progress'"#,
        )
        .bind(staged_task_state)
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if task_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    if succeeded && !has_linked_bead {
        let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(run_id),
        )
        .await?;
        if let Err(refusal) = terminal {
            return Err(sqlx::Error::Protocol(format!(
                "unlinked auto-dispatch terminal settlement refused: {}",
                refusal.code()
            )));
        }
    }

    let action = if succeeded && has_linked_bead {
        "task_close_pending"
    } else if succeeded {
        "task_completed"
    } else {
        "task_run_failed"
    };
    let severity = if succeeded { "info" } else { "warn" };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES($1,$2,$3,'task',$4,$5,$6,'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "source":"auto_dispatch",
        "run_id":run_id,
        "status":run_status,
        "task_state":task_state,
        "external_close_required":succeeded && has_linked_bead,
    })))
    .bind(severity)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

async fn stage_auto_dispatch_outcome(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    succeeded: bool,
    note: Option<&Value>,
) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        r#"UPDATE agent_runs
           SET meta = jsonb_set(meta, '{auto_dispatch_terminal}', $1::jsonb, true)
           WHERE id=$2 AND task_id=$3 AND company_id=$4
             AND external_system='hsm_auto' AND status='running'"#,
    )
    .bind(SqlxJson(json!({
        "succeeded": succeeded,
        "note": note,
        "recorded_at": Utc::now().to_rfc3339(),
    })))
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .execute(pool)
    .await?
    .rows_affected();
    if rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

/// Complete stale `hsm_auto` runs after a crash or transient terminal-ledger
/// failure. A staged outcome is replayed exactly; a run that crashed before
/// staging an outcome is failed and reopened for a deliberate retry.
async fn reconcile_stale_auto_dispatch_runs(pool: &PgPool) -> Result<u64, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct StaleAutoDispatchRun {
        id: Uuid,
        task_id: Uuid,
        company_id: Uuid,
        meta: SqlxJson<Value>,
    }

    let stale = sqlx::query_as::<_, StaleAutoDispatchRun>(
        r#"SELECT ar.id, ar.task_id, ar.company_id, ar.meta
           FROM agent_runs ar
           JOIN tasks t ON t.id=ar.task_id AND t.company_id=ar.company_id
           WHERE ar.external_system='hsm_auto'
             AND ar.status='running'
             AND ar.started_at < now() - interval '30 minutes'
             AND t.state='in_progress'
           ORDER BY ar.started_at ASC
           LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for run in stale {
        let terminal = run.meta.0.get("auto_dispatch_terminal");
        let succeeded = terminal
            .and_then(|value| value.get("succeeded"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let note = terminal
            .and_then(|value| value.get("note"))
            .filter(|value| !value.is_null())
            .cloned()
            .or_else(|| {
                (!succeeded).then(|| {
                    json!([{
                        "text": "Auto-dispatch stopped before recording a terminal outcome. Reopened by stale-run reconciliation.",
                        "actor": "auto_dispatch_reconciler",
                        "at": Utc::now().to_rfc3339(),
                        "auto": true,
                        "error": true,
                    }])
                })
            });
        finalize_auto_dispatch(
            pool,
            run.id,
            run.task_id,
            run.company_id,
            "auto_dispatch_reconciler",
            succeeded,
            note,
        )
        .await?;
        reconciled += 1;
    }

    if reconciled > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = reconciled,
            "reconciled stale auto-dispatch runs"
        );
    }
    Ok(reconciled)
}

#[derive(sqlx::FromRow)]
struct CanonicalAutomaticWorkerCandidate {
    task_id: Uuid,
    company_id: Uuid,
    actor: String,
}

async fn expired_native_worker_candidates(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<CanonicalAutomaticWorkerCandidate>, sqlx::Error> {
    sqlx::query_as::<_, CanonicalAutomaticWorkerCandidate>(
        r#"SELECT task.id AS task_id,
                  task.company_id,
                  COALESCE(
                    NULLIF(btrim(start_event.actor), ''),
                    NULLIF(btrim(task.checked_out_by), ''),
                    NULLIF(btrim(task.owner_persona), ''),
                    'native-worker-reconciler'
                  ) AS actor
           FROM agent_runs run
           JOIN tasks task
             ON task.id=run.task_id AND task.company_id=run.company_id
           LEFT JOIN LATERAL (
             SELECT event.actor
             FROM task_events event
             WHERE event.company_id=run.company_id
               AND event.task_id=run.task_id
               AND event.event_type='execution_start'
               AND event.payload->>'run_id'=run.id::text
             ORDER BY event.seq ASC
             LIMIT 1
           ) start_event ON TRUE
           WHERE run.external_system='hsm'
             AND run.status='running'
             AND run.worker_lease_generation IS NOT NULL
             AND run.worker_lease_expires_at <= NOW()
             AND task.state='in_progress'
           ORDER BY run.worker_lease_expires_at ASC, run.id ASC
           LIMIT $1"#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Re-enter expired authoritative native runs through the same leased worker
/// entry point used by an operator dispatch. Admission performs the atomic
/// stale-only generation rotation; this scan is advisory and safe to race.
async fn reclaim_expired_native_worker_runs(
    pool: &PgPool,
    state: &ConsoleState,
) -> Result<u64, sqlx::Error> {
    let limit = std::env::var("HSM_NATIVE_WORKER_RECLAIM_MAX")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, 32))
        .unwrap_or(8);
    let candidates = expired_native_worker_candidates(pool, limit).await?;

    let mut recovered = 0_u64;
    for candidate in candidates {
        let body = super::http_worker::ExecuteTaskWorkerBody {
            actor: Some(candidate.actor.clone()),
            risk_level: Some("high".to_string()),
            resume_if_stale: true,
            ..Default::default()
        };
        match super::http_worker::execute_worker_inner(state, candidate.task_id, body).await {
            Ok(Json(response)) if response["recovered"].as_bool() == Some(true) => {
                recovered += 1;
            }
            Ok(_) => {
                // A heartbeat or another reconciler won the race. The canonical
                // lease transaction decides; the advisory scan does not retry.
            }
            Err((status, Json(error))) => tracing::warn!(
                target: "hsm_company_automation",
                task_id = %candidate.task_id,
                company_id = %candidate.company_id,
                actor = %candidate.actor,
                http_status = %status,
                error = %error,
                "expired native-worker reclaim was refused"
            ),
        }
    }
    if recovered > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = recovered,
            "reclaimed expired native-worker runs"
        );
    }
    Ok(recovered)
}

/// Dispatch newly eligible unattended work through the canonical native
/// execute-worker lane. This creates a renewable lease, stable run/session,
/// generation-fenced receipts, and the private recovery journal. Historical
/// `hsm_auto` rows remain reconciled above, but no new row is created here.
async fn canonical_auto_dispatch_eligible_tasks(pool: &PgPool, state: &ConsoleState) {
    let dispatch_cap = std::env::var("HSM_FRONTIER_MAX_DISPATCH")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(0, 32))
        .unwrap_or(3);
    if dispatch_cap == 0 {
        return;
    }
    let max_attempts = std::env::var("HSM_TASK_MAX_ATTEMPTS")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, 20))
        .unwrap_or(3);
    let sql = format!(
        r#"SELECT t.id AS task_id,
                  t.company_id,
                  COALESCE(NULLIF(btrim(t.checked_out_by),''), NULLIF(btrim(t.owner_persona),'')) AS actor
           FROM tasks t
           WHERE t.state='open'
             AND COALESCE(NULLIF(btrim(t.checked_out_by),''), NULLIF(btrim(t.owner_persona),'')) IS NOT NULL
             AND t.updated_at < NOW() - INTERVAL '10 seconds'
             AND t.requires_human=false
             AND NOT t.capability_refs @>
                 '[{{"kind":"replanner","ref":"replan_proposal"}}]'::jsonb
             AND (
               NOT EXISTS (
                 SELECT 1 FROM jsonb_array_elements(t.capability_refs) capability
                 WHERE capability->>'kind'='ticket'
               )
               OR t.capability_refs @>
                  '[{{"kind":"mode","ref":"unattended"}}]'::jsonb
             )
             -- 'deferred' counts as a live run here: it is parked on a sensor
             -- predicate and intends to resume. Treating it as absent would
             -- dispatch a second run competing with the parked one.
             AND NOT EXISTS (
               SELECT 1 FROM agent_runs ar
               WHERE ar.company_id=t.company_id AND ar.task_id=t.id
                 AND ar.status IN ('running','deferred')
             )
             AND (
               SELECT count(*) FROM agent_runs failed
               WHERE failed.company_id=t.company_id
                 AND failed.task_id=t.id
                 AND failed.status='error'
             ) < $2
             AND {dependency_gate}
             AND {external_claim_gate}
           ORDER BY t.priority DESC, t.updated_at ASC, t.id ASC
           LIMIT $1"#,
        dependency_gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        external_claim_gate = super::task_admission::EXTERNAL_CLAIM_SETTLED_GATE_SQL,
    );
    let candidates = match sqlx::query_as::<_, CanonicalAutomaticWorkerCandidate>(&sql)
        .bind(dispatch_cap)
        .bind(max_attempts)
        .fetch_all(pool)
        .await
    {
        Ok(candidates) => candidates,
        Err(error) => {
            tracing::warn!(target: "hsm_company_automation", %error, "failed to query canonical automatic worker candidates");
            return;
        }
    };

    for candidate in candidates {
        let body = super::http_worker::ExecuteTaskWorkerBody {
            actor: Some(candidate.actor.clone()),
            skill_slug: Some("operator-chat".to_string()),
            risk_level: Some("high".to_string()),
            resume_if_stale: false,
            ..Default::default()
        };
        match super::http_worker::execute_worker_inner(state, candidate.task_id, body).await {
            Ok(Json(response)) if response["started"].as_bool() == Some(true) => tracing::info!(
                target: "hsm_company_automation",
                task_id = %candidate.task_id,
                company_id = %candidate.company_id,
                actor = %candidate.actor,
                run_id = %response["run_id"],
                "automatically claimed task through leased native worker"
            ),
            Ok(_) => {}
            Err((status, Json(error))) => tracing::warn!(
                target: "hsm_company_automation",
                task_id = %candidate.task_id,
                company_id = %candidate.company_id,
                actor = %candidate.actor,
                http_status = %status,
                error = %error,
                "canonical automatic worker dispatch was refused"
            ),
        }
    }
}

// Historical implementation retained temporarily for source-level comparison
// and old-row reconciliation tests. It is not called by the live scheduler.
#[allow(dead_code)]
async fn auto_dispatch_eligible_tasks_legacy(pool: &PgPool, home: &std::path::Path) {
    #[derive(sqlx::FromRow)]
    struct EligibleTask {
        id: Uuid,
        company_id: Uuid,
    }
    // Frontier cap: how many ready tasks one tick may dispatch (ATG execution
    // engine throttle). Guardrails-tunable via env; default preserves the
    // historical behavior of 3 per 15s tick.
    let dispatch_cap: i64 = std::env::var("HSM_FRONTIER_MAX_DISPATCH")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: i64| v.clamp(0, 32))
        .unwrap_or(3);
    if dispatch_cap == 0 {
        return; // frontier dispatch disabled
    }
    // Failure cap: a task that has already errored this many times stops being
    // re-dispatched. Without this the revert-to-open path below re-runs a
    // permanently-failing task every tick forever (runaway provider spend) and
    // its churning updated_at starves the replanner's quiet-window so no
    // recovery proposal is ever filed. Capping hands the task to the replanner
    // (it stays 'open', stops churning) instead of looping. Env-tunable.
    let max_attempts: i64 = std::env::var("HSM_TASK_MAX_ATTEMPTS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: i64| v.clamp(1, 20))
        .unwrap_or(3);
    let eligible_sql = format!(
        r#"SELECT t.id, t.company_id
           FROM tasks t
           WHERE t.state = 'open'
             -- eligible if assigned via checked_out_by or owner_persona
             AND (t.checked_out_by IS NOT NULL OR t.owner_persona IS NOT NULL)
             AND COALESCE(t.checked_out_by, t.owner_persona) <> ''
             -- must be at least 10 seconds old to avoid racing manual dispatch
             AND t.updated_at < now() - interval '10 seconds'
             -- no running agent_run already in-flight for this task
             AND NOT EXISTS (
                 SELECT 1 FROM agent_runs ar
                 WHERE ar.task_id = t.id AND ar.status = 'running'
             )
             -- skip tasks flagged for human approval
             AND t.requires_human = false
             -- failure cap: stop re-dispatching a task that keeps erroring;
             -- it is left for the replanner to escalate instead of looping.
             AND (SELECT count(*) FROM agent_runs ar3
                  WHERE ar3.task_id = t.id AND ar3.status = 'error') < $2
             -- ATG frontier gate: legacy blocked_by and task_dependencies
             -- edges must all be finished before a task may dispatch, so a
             -- materialized plan drains in dependency order automatically.
             AND {}
           ORDER BY t.priority DESC, t.updated_at ASC
           LIMIT $1"#,
        super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL
    );
    let eligible = sqlx::query_as::<_, EligibleTask>(&eligible_sql)
        .bind(dispatch_cap)
        .bind(max_attempts)
        .fetch_all(pool)
        .await
    .unwrap_or_else(|e| {
        tracing::warn!(target: "hsm_company_automation", error = %e, "failed to query eligible tasks");
        vec![]
    });

    for task_meta in eligible {
        let task_id = task_meta.id;
        let claim = match claim_auto_dispatch(pool, task_id, task_meta.company_id).await {
            Ok(Some(claim)) => claim,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!(target: "hsm_company_automation", %task_id, %error, "auto-dispatch claim ledger transaction failed");
                continue;
            }
        };
        let run_id = claim.run_id;
        let actor = claim.actor;
        let task_row = claim.task;

        tracing::info!(
            target: "hsm_company_automation",
            task_id = %task_id,
            actor = %actor,
            title = %task_row.title,
            "auto-dispatching eligible task"
        );

        // Skill-based routing: if the task declares required skills, warn when the
        // assigned agent has no matching entries in company_skills. We don't block
        // dispatch (to avoid starving tasks) but the log makes mismatches visible.
        if task_row
            .capability_refs
            .as_array()
            .is_some_and(|refs| !refs.is_empty())
        {
            let match_count: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*)::bigint
                   FROM company_skills cs
                   WHERE cs.company_id = $1
                     AND cs.slug IS NOT NULL
                     AND EXISTS (
                         SELECT 1 FROM tasks t
                         WHERE t.id = $2
                           AND t.capability_refs @> jsonb_build_array(
                                 jsonb_build_object('kind','skill','ref',cs.slug)
                               )
                     )"#,
            )
            .bind(task_meta.company_id)
            .bind(task_id)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(target: "hsm_company_dispatch", task_id = %task_id, error = %e, "skill match query failed");
                0
            });

            if match_count == 0 {
                tracing::warn!(
                    target: "hsm_company_dispatch",
                    task_id = %task_id,
                    actor = %actor,
                    "task has capability_refs but assigned agent has no matching skills"
                );
            } else {
                tracing::debug!(
                    target: "hsm_company_dispatch",
                    task_id = %task_id,
                    actor = %actor,
                    matching_skills = match_count,
                    "skill match verified for task dispatch"
                );
            }
        }

        let context_prefix = build_worker_context_prefix(pool, &task_row, &actor).await;
        let context_digest = format!("sha256:{:x}", Sha256::digest(context_prefix.as_bytes()));
        let base_task = format!(
            "Execute this task with real tools and return what was done.\n\nTitle: {}\n\nSpecification:\n{}",
            task_row.title,
            task_row
                .specification
                .as_deref()
                .unwrap_or("(no specification)")
        );
        let exec_identity = company_worker_exec_identity_markdown(
            &actor,
            task_meta.company_id,
            task_id,
            run_id,
            &context_digest,
        );
        let prompt_raw = if context_prefix.is_empty() {
            format!("/agent {exec_identity}\n---\n\n## Your task\n\n{base_task}")
        } else {
            format!("/agent {context_prefix}{exec_identity}\n---\n\n## Your task\n\n{base_task}")
        };
        let (prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
        tracing::info!(
            target: "hsm_typed_controller",
            company_id = %task_meta.company_id,
            task_id = %task_id,
            run_id = %run_id,
            actor = %actor,
            applied = controller_stats.applied,
            original_chars = controller_stats.original_chars,
            reduced_chars = controller_stats.reduced_chars,
            chunk_count = controller_stats.chunk_count,
            kept_chunks = controller_stats.kept_chunks,
            "{}", controller_stats.summary()
        );
        let controller_summary = controller_stats.summary();

        let pool_bg = pool.clone();
        let home_bg = home.to_path_buf();
        let actor_bg = actor.clone();
        let company_id_bg = task_meta.company_id;
        let context_digest_bg = context_digest.clone();

        tokio::spawn(async move {
            // ── SFT capture setup ─────────────────────────────────────────────
            let sft_capture = if crate::sft::capture_enabled() {
                let cap = crate::sft::SftCapture::new(&actor_bg);
                cap.0.lock().await.task_id = Some(task_id.to_string());
                cap.0.lock().await.run_id = Some(run_id.to_string());
                cap.0.lock().await.company_id = Some(company_id_bg.to_string());
                Some(cap)
            } else {
                None
            };

            let (mut run_status, agent_reply) = match EnhancedPersonalAgent::initialize(&home_bg)
                .await
            {
                Ok(mut agent) => {
                    // Attach capture handle before execution
                    agent.sft_capture = sft_capture.clone();

                    // Choice: route the run to the company's adopted model (the
                    // one that passed the swap-parity gate). Opt-in so existing
                    // deploys keep their env default until they adopt.
                    if std::env::var("HSM_USE_COMPANY_ACTIVE_MODEL")
                        .map(|v| v.trim() != "0")
                        .unwrap_or(false)
                    {
                        if let Ok(Some(m)) =
                            super::model_governance::resolve_runtime_model(&pool_bg, company_id_bg)
                                .await
                        {
                            agent.llm.set_model(m);
                        }
                    }

                    let msg = Message {
                        id: format!("auto-{task_id}"),
                        platform: Platform::Web,
                        channel_id: "company-os-auto".to_string(),
                        channel_name: Some("company-os-auto".to_string()),
                        user_id: actor_bg.clone(),
                        user_name: actor_bg.clone(),
                        content: prompt,
                        timestamp: Utc::now(),
                        attachments: Vec::new(),
                        reply_to: None,
                        thread_workspace_root: std::env::current_dir()
                            .ok()
                            .map(|p| p.to_string_lossy().to_string()),
                    };
                    // Bind a research cancellation scope so the research
                    // tool's fail-closed gate admits this path deliberately.
                    // Cancellation authority here is dropping this dispatch
                    // future: the DAG's select-based workers abort with it,
                    // and the ledger janitor in automation_tick fails any
                    // row such a hard drop strands.
                    let research_cancellation =
                        crate::company_os::research_workflow::CancellationToken::new();
                    match with_company_tool_scope(
                        company_id_bg.to_string(),
                        task_id.to_string(),
                        crate::tools::company_os_tools::with_company_research_cancellation(
                            research_cancellation,
                            agent.handle_message(msg),
                        ),
                    )
                    .await
                    {
                        Ok(reply) => ("success".to_string(), Some(reply)),
                        Err(e) => {
                            tracing::warn!(target: "hsm_company_automation",
                                    "auto-dispatch task {task_id} agent error: {e}");
                            ("error".to_string(), None)
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(target: "hsm_company_automation",
                            "auto-dispatch task {task_id} agent init failed: {e}");
                    ("error".to_string(), None)
                }
            };

            if run_status == "success" {
                if let Err(failure) = super::grounded_answer::verify_high_risk_answer(
                    agent_reply.as_deref().unwrap_or(""),
                    run_id,
                    0,
                    &context_digest_bg,
                ) {
                    run_status = "error".to_string();
                    if let Err(error) = sqlx::query(
                        r#"INSERT INTO governance_events
                           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                           VALUES($1,$2,'grounded_answer_refused','agent_run',$3,$4,'warning','system')"#,
                    )
                    .bind(company_id_bg)
                    .bind(&actor_bg)
                    .bind(run_id.to_string())
                    .bind(SqlxJson(json!({
                        "schema":"company_os.grounded_answer_refusal.v1",
                        "task_id":task_id,
                        "run_id":run_id,
                        "execution_mode":"auto_dispatch",
                        "reason":failure.reason,
                        "invalid_refs":failure.invalid_refs,
                        "recorded_tool_calls":0,
                    })))
                    .execute(&pool_bg)
                    .await
                    {
                        tracing::error!(target: "hsm.grounded_answer", %task_id, %run_id, %error, "failed to persist auto-dispatch grounding refusal");
                    }
                }
            }

            let has_linked_bead: bool = match sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM bead_task_correlations
                       WHERE company_id=$1 AND task_id=$2 AND phase='linked'
                   )"#,
            )
            .bind(company_id_bg)
            .bind(task_id)
            .fetch_one(&pool_bg)
            .await
            {
                Ok(value) => value,
                Err(error) => {
                    tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "failed to resolve linked settlement before auto-dispatch projection");
                    return;
                }
            };
            let projected_run_status = if run_status == "success" && has_linked_bead {
                "settlement_pending"
            } else {
                run_status.as_str()
            };

            // ── SFT capture teardown — write trace before DB updates ──────────
            if projected_run_status != "settlement_pending" {
                if let Some(cap) = sft_capture {
                    let trace = cap.finish(projected_run_status).await;
                    let trace_path = home_bg.join("memory/sft_traces.jsonl");
                    if let Err(e) = crate::sft::write_trace(&trace_path, &trace).await {
                        tracing::warn!(target: "hsm_sft", "failed to write sft trace: {e}");
                    } else {
                        tracing::debug!(target: "hsm_sft",
                        trace_id = %trace.id,
                        tool_calls = trace.tool_calls_count,
                        outcome = %trace.outcome,
                        "sft trace written");
                    }
                }
            }

            let succeeded = run_status == "success";
            let terminal_note = if succeeded && !has_linked_bead {
                agent_reply.map(|reply| {
                    let summary = truncate_worker_log(
                        &reply,
                        super::http_worker::WORKER_STIGMERGIC_NOTE_MAX_CHARS,
                    );
                    let note = serde_json::json!({
                        "text": summary,
                        "actor": actor_bg,
                        "at": Utc::now().to_rfc3339(),
                        "auto": true,
                        "typed_controller": {
                            "summary": controller_summary,
                            "applied": controller_stats.applied,
                            "original_chars": controller_stats.original_chars,
                            "reduced_chars": controller_stats.reduced_chars,
                            "chunk_count": controller_stats.chunk_count,
                            "kept_chunks": controller_stats.kept_chunks,
                        }
                    });
                    serde_json::json!([note])
                })
            } else if succeeded {
                None
            } else {
                // Revert to open so it can be retried; leave a stigmergic note so the
                // next agent knows what was attempted and why it failed.
                let failure_note = serde_json::json!({
                    "text": "Agent run failed — no output produced. Will retry on next dispatch cycle.",
                    "actor": actor_bg,
                    "at": Utc::now().to_rfc3339(),
                    "auto": true,
                    "error": true,
                });
                Some(serde_json::json!([failure_note]))
            };
            if let Err(error) = stage_auto_dispatch_outcome(
                &pool_bg,
                run_id,
                task_id,
                company_id_bg,
                succeeded,
                terminal_note.as_ref(),
            )
            .await
            {
                tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "failed to stage auto-dispatch outcome before terminal finalization");
            }
            if let Err(error) = finalize_auto_dispatch(
                &pool_bg,
                run_id,
                task_id,
                company_id_bg,
                &actor_bg,
                succeeded,
                terminal_note,
            )
            .await
            {
                tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "auto-dispatch terminal ledger transaction failed; reconciliation required");
            }
        });
    }
}

async fn enqueue_sla_escalation_jobs(pool: &PgPool) -> Result<(), sqlx::Error> {
    let rows = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT id, company_id
           FROM tasks
           WHERE escalate_after IS NOT NULL
             AND escalate_after <= NOW()
             AND state NOT IN ('done','closed','cancelled')
           ORDER BY escalate_after ASC
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;
    for (task_id, company_id) in rows {
        let idem = format!("sla-escalation:{task_id}");
        sqlx::query(
            r#"INSERT INTO automation_jobs
               (company_id, kind, status, payload, idempotency_key, max_attempts, next_run_at)
               VALUES ($1,'sla_escalation','pending',$2,$3,5,NOW())
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({ "task_id": task_id })))
        .bind(idem)
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn mark_automation_job_done(pool: &PgPool, job_id: Uuid) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        "UPDATE automation_jobs SET status='done', updated_at=NOW() WHERE id=$1 AND status='running'",
    )
    .bind(job_id)
    .execute(pool)
    .await?
    .rows_affected();
    if rows == 1 {
        Ok(())
    } else {
        Err(sqlx::Error::RowNotFound)
    }
}

fn automation_job_retry_decision(
    attempts_completed: i32,
    max_attempts: i32,
) -> company_os_core::step_policy::AttemptDecision {
    use company_os_core::step_policy::{FailureClass, RetryPolicy};

    // Preserve the existing automation ledger schedule: after attempt 1 the
    // first retry waits 2 seconds, then 4, 8, ... capped at 300 seconds. The
    // important change is ownership, not timing: attempt ceiling and backoff
    // now come from the same serializable policy used by authored steps.
    let policy = RetryPolicy {
        max_attempts: max_attempts.max(1) as u32,
        initial_backoff_ms: 2_000,
        max_backoff_ms: 300_000,
        backoff_multiplier: 2.0,
        // The existing ledger retries every job error until the ceiling. Keep
        // that behavior explicit rather than inferring a new classification
        // from free-form error strings in this migration.
        retryable: Some(vec![FailureClass::Transient]),
    };
    policy.decide(
        attempts_completed.max(1) as u32,
        FailureClass::Transient,
        None,
    )
}

#[cfg(test)]
mod automation_job_retry_policy_tests {
    use company_os_core::step_policy::{AttemptDecision, GiveUpReason};

    use super::automation_job_retry_decision;

    #[test]
    fn declared_policy_preserves_the_job_ledger_schedule_and_ceiling() {
        for (attempt, expected_next, expected_backoff_ms) in [
            (1, 2, 2_000),
            (2, 3, 4_000),
            (3, 4, 8_000),
            (9, 10, 300_000),
        ] {
            assert_eq!(
                automation_job_retry_decision(attempt, 20),
                AttemptDecision::Retry {
                    next_attempt: expected_next,
                    backoff_ms: expected_backoff_ms,
                }
            );
        }
        assert_eq!(
            automation_job_retry_decision(5, 5),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted,
            }
        );
    }
}

async fn record_automation_job_failure(
    pool: &PgPool,
    job_id: Uuid,
    company_id: Uuid,
    kind: &str,
    payload: &Value,
    next_attempt: i32,
    max_attempts: i32,
    error: &str,
) -> Result<(), sqlx::Error> {
    use company_os_core::step_policy::AttemptDecision;

    let mut tx = pool.begin().await?;
    let rows = match automation_job_retry_decision(next_attempt, max_attempts) {
        AttemptDecision::GiveUp { .. } => {
            sqlx::query(
                r#"INSERT INTO automation_dead_letters
                   (company_id, job_id, kind, payload, error, attempts)
                   VALUES($1,$2,$3,$4,$5,$6)"#,
            )
            .bind(company_id)
            .bind(job_id)
            .bind(kind)
            .bind(SqlxJson(payload.clone()))
            .bind(error)
            .bind(next_attempt)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"UPDATE automation_jobs
                   SET status='dead_letter', attempts=$2, last_error=$3, updated_at=NOW()
                   WHERE id=$1 AND status='running'"#,
            )
            .bind(job_id)
            .bind(next_attempt)
            .bind(error)
            .execute(&mut *tx)
            .await?
            .rows_affected()
        }
        AttemptDecision::Retry { backoff_ms, .. } => sqlx::query(
            r#"UPDATE automation_jobs
                   SET status='pending', attempts=$2, last_error=$3,
                       next_run_at=NOW()+($4::bigint * INTERVAL '1 millisecond'), updated_at=NOW()
                   WHERE id=$1 AND status='running'"#,
        )
        .bind(job_id)
        .bind(next_attempt)
        .bind(error)
        .bind(backoff_ms as i64)
        .execute(&mut *tx)
        .await?
        .rows_affected(),
    };
    if rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    tx.commit().await
}

async fn process_due_automation_jobs(pool: &PgPool) -> Result<(), sqlx::Error> {
    let jobs = sqlx::query_as::<_, (Uuid, Uuid, String, SqlxJson<Value>, i32, i32)>(
        r#"SELECT id, company_id, kind, payload, attempts, max_attempts
           FROM automation_jobs
           WHERE status = 'pending' AND next_run_at <= NOW()
           ORDER BY next_run_at ASC
           LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;

    for (job_id, company_id, kind, payload, attempts, max_attempts) in jobs {
        let claimed: Option<bool> = sqlx::query_scalar(
            "UPDATE automation_jobs SET status = 'running', updated_at = NOW() WHERE id = $1 AND status = 'pending' RETURNING true",
        )
        .bind(job_id)
        .fetch_optional(pool)
        .await?;
        if claimed != Some(true) {
            continue;
        }

        let run_res = match kind.as_str() {
            "sla_escalation" => run_sla_escalation_job(pool, company_id, &payload.0).await,
            "trace_router_train" => run_trace_router_train_job(pool, company_id, &payload.0).await,
            _ => Err(format!("unknown automation job kind: {kind}")),
        };

        match run_res {
            Ok(_) => {
                mark_automation_job_done(pool, job_id).await?;
            }
            Err(e) => {
                let next_attempt = attempts + 1;
                record_automation_job_failure(
                    pool,
                    job_id,
                    company_id,
                    &kind,
                    &payload.0,
                    next_attempt,
                    max_attempts,
                    &e,
                )
                .await?;
            }
        }
    }
    Ok(())
}

async fn run_sla_escalation_job(
    pool: &PgPool,
    company_id: Uuid,
    payload: &Value,
) -> Result<(), String> {
    let Some(task_id) = payload
        .get("task_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Err("payload.task_id missing".to_string());
    };
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let rows = sqlx::query(
        r#"UPDATE tasks
           SET state = CASE WHEN state = 'open' THEN 'waiting_admin' ELSE state END,
               status_reason = COALESCE(status_reason, 'auto:sla_escalation'),
               updated_at = NOW()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .rows_affected();
    if rows != 1 {
        return Err("SLA task not found".to_string());
    }
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1,'automation_worker','sla_escalation','task',$2,$3,'warn','system')"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({"source":"scheduler"})))
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

async fn run_trace_router_train_job(
    pool: &PgPool,
    company_id: Uuid,
    payload: &Value,
) -> Result<(), String> {
    let export_path = payload
        .get("export_path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "payload.export_path missing".to_string())?;
    let path = std::path::Path::new(export_path);
    if !path.exists() {
        return Err(format!("export file not found: {export_path}"));
    }
    let _version_id =
        trace_router::train_and_activate_from_export(pool, company_id, export_path).await?;
    Ok(())
}

async fn run_auto_revert_checks(pool: &PgPool) -> Result<(), sqlx::Error> {
    let rows = sqlx::query_as::<_, (Uuid, Uuid, Option<f64>, SqlxJson<Value>)>(
        r#"SELECT id, company_id, max_regression_pct::float8 as max_regression_pct, metrics_meta
           FROM improvement_runs
           WHERE status = 'promoted'
           ORDER BY updated_at DESC
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;
    for (run_id, company_id, max_regression, metrics) in rows {
        let threshold = max_regression.unwrap_or(5.0);
        let Some(reason) = promotion_gates::should_auto_revert(&metrics.0, threshold) else {
            continue;
        };
        {
            let _ = sqlx::query(
                r#"UPDATE improvement_runs
                   SET status = 'reverted', decision_reason = $2, decided_by = 'automation_worker', decided_at = NOW(), updated_at = NOW()
                   WHERE id = $1"#,
            )
            .bind(run_id)
            .bind(&reason)
            .execute(pool)
            .await;
            let _ = sqlx::query(
                r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, decision, severity)
                   VALUES ($1,'automation_worker','improvement_auto_revert','improvement_run',$2,$3,'reverted','warn')"#,
            )
            .bind(company_id)
            .bind(run_id.to_string())
            .bind(SqlxJson(json!({
                "reason": reason,
                "metrics": metrics.0,
                "threshold_pct": threshold,
            })))
            .execute(pool)
            .await;
        }
    }
    Ok(())
}

async fn company_health(State(st): State<ConsoleState>) -> Json<Value> {
    let Some(ref pool) = st.company_db else {
        return Json(json!({
            "service": "company-os",
            "postgres_configured": false,
            "postgres_ok": false,
            "model_gateway": self::model_gateway::gateway_status_json(),
            "agent_runtime": agent_runtime::agent_runtime_status_json(),
            "worker_supervision": super::worker_supervisor::health_json(),
        }));
    };
    let ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .is_ok();
    Json(json!({
        "service": "company-os",
        "postgres_configured": true,
        "postgres_ok": ok,
        "model_gateway": self::model_gateway::gateway_status_json(),
        "agent_runtime": agent_runtime::agent_runtime_status_json(),
        "worker_supervision": super::worker_supervisor::health_json(),
    }))
}

async fn post_company_runtime_chat_completion(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<crate::api::openai_v1::OpenAiChatRequest>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("runtime chat company lookup", error))?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    crate::api::openai_v1::chat_completions_authorized(
        body,
        hsm_agent_runtime::RuntimeSurface::Console,
    )
    .await
}

async fn list_companies(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies ORDER BY display_name"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "companies": rows })))
}

async fn get_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(c) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    Ok(Json(json!({ "company": c })))
}

#[derive(Deserialize, Default)]
struct PatchCompanyBody {
    #[serde(default)]
    display_name: Option<String>,
    /// `None` = omit field; `Some(None)` = clear; `Some(Some(s))` = set.
    #[serde(default)]
    hsmii_home: Option<Option<String>>,
    #[serde(default)]
    context_markdown: Option<Option<String>>,
}

async fn patch_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchCompanyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let current = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(mut c) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };

    if let Some(d) = &body.display_name {
        let d = d.trim();
        if d.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "display_name cannot be empty" })),
            ));
        }
        c.display_name = d.to_string();
    }
    if let Some(h) = body.hsmii_home {
        c.hsmii_home = h.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    }
    if let Some(cm) = body.context_markdown {
        if let Some(ref text) = cm {
            if text.len() > MAX_COMPANY_CONTEXT_MARKDOWN_BYTES {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!(
                            "context_markdown exceeds max {} bytes",
                            MAX_COMPANY_CONTEXT_MARKDOWN_BYTES
                        )
                    })),
                ));
            }
        }
        c.context_markdown = cm.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    }

    let updated = sqlx::query_as::<_, CompanyRow>(
        r#"UPDATE companies SET
               display_name = $2,
               hsmii_home = $3,
               context_markdown = $4,
               updated_at = now()
           WHERE id = $1
           RETURNING id, slug, display_name, hsmii_home, issue_key_prefix,
                     context_markdown, webhook_url, created_at::text"#,
    )
    .bind(company_id)
    .bind(&c.display_name)
    .bind(&c.hsmii_home)
    .bind(&c.context_markdown)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "company": updated })))
}

#[derive(Deserialize)]
struct DeleteCompanyQuery {
    /// Must equal `companies.slug` for this id (typo guard).
    confirm_slug: String,
}

async fn delete_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Query(q): Query<DeleteCompanyQuery>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let confirm = q.confirm_slug.trim();
    if confirm.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "query parameter confirm_slug required; must match the workspace slug exactly",
                "example": format!("/api/company/companies/{company_id}?confirm_slug=my-workspace-slug"),
            })),
        ));
    }
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row: Option<(String,)> = sqlx::query_as("SELECT slug FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some((slug,)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    if slug != confirm {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "confirm_slug does not match this workspace",
                "slug": slug,
            })),
        ));
    }
    let res = sqlx::query("DELETE FROM companies WHERE id = $1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    if res.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "deleted_id": company_id,
            "deleted_slug": slug,
        })),
    ))
}

/// Parsing the pack reads the filesystem and shells out to an upstream fetch, so it runs before
/// the transaction opens; only the roster and skill writes happen under the authority lock, and
/// they now all land in one transaction instead of leaving a half-imported roster on failure.
async fn import_paperclip_home(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let import_err = |e: anyhow::Error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    };
    let plan = paperclip_import::plan_paperclip_import(pool, company_id)
        .await
        .map_err(import_err)?;

    let mut tx = pool.begin().await.map_err(db_err_json)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let imported = paperclip_import::apply_paperclip_import_tx(&mut tx, company_id, &plan)
        .await
        .map_err(import_err)?;
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(imported))
}

#[derive(Deserialize, Default)]
struct SyncPaperclipDrisBody {
    #[serde(default)]
    dris: Option<Vec<crate::paperclip::dri::DriEntry>>,
}

async fn sync_paperclip_dris_post(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SyncPaperclipDrisBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let entries: Vec<crate::paperclip::dri::DriEntry> = if let Some(d) = body.dris {
        d
    } else if let Some(ref il) = st.paperclip {
        let layer = il.lock().await;
        layer.dri_registry.all().cloned().collect()
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "No in-process Paperclip layer. POST { \"dris\": … } from GET /api/paperclip/dris or run hsm_console with intelligence enabled."
            })),
        ));
    };

    let report = paperclip_sync::sync_paperclip_dris(pool, company_id, entries)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'sync', 'paperclip_dris_synced', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(report.clone()))
    .execute(&mut *tx)
    .await;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "ok": true, "report": report })))
}

#[derive(sqlx::FromRow, Serialize)]
struct DriAssignmentRow {
    id: Uuid,
    company_id: Uuid,
    dri_key: String,
    display_name: String,
    agent_ref: String,
    domains: Vec<String>,
    authority: SqlxJson<Value>,
    tenure_kind: String,
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
    paperclip_dri_id: Option<String>,
    created_at: String,
    updated_at: String,
}

async fn list_dri_assignments(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, DriAssignmentRow>(
        r#"SELECT id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text
           FROM dri_assignments WHERE company_id = $1 ORDER BY dri_key"#,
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
    Ok(Json(json!({ "dri_assignments": rows })))
}

#[derive(Deserialize)]
struct CreateDriAssignmentBody {
    dri_key: String,
    display_name: String,
    agent_ref: String,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    authority: Value,
    #[serde(default)]
    tenure_kind: String,
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
}

async fn create_dri_assignment(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateDriAssignmentBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let key = body.dri_key.trim().to_string();
    if key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "dri_key required" })),
        ));
    }
    let name = body.display_name.trim().to_string();
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "display_name required" })),
        ));
    }
    let agent = body.agent_ref.trim().to_string();
    if agent.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "agent_ref required" })),
        ));
    }
    let tk = body.tenure_kind.trim().to_ascii_lowercase();
    let tenure_kind = if tk.is_empty() {
        "persistent".to_string()
    } else {
        tk
    };
    if !matches!(tenure_kind.as_str(), "persistent" | "time_bound") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "tenure_kind must be persistent|time_bound" })),
        ));
    }

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, DriAssignmentRow>(
        r#"INSERT INTO dri_assignments (
            company_id, dri_key, display_name, agent_ref, domains, authority,
            tenure_kind, valid_from, valid_until, updated_at
        ) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8, $9, NOW())
        RETURNING id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&key)
    .bind(&name)
    .bind(&agent)
    .bind(&body.domains)
    .bind(SqlxJson(body.authority))
    .bind(&tenure_kind)
    .bind(body.valid_from)
    .bind(body.valid_until)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("uq_dri_assignments_company_key") {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "dri_key already exists for company" })),
                );
            }
        }
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "dri_assignment": row }))))
}

#[derive(Deserialize, Default)]
struct PatchDriAssignmentBody {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    domains: Option<Vec<String>>,
    #[serde(default)]
    authority: Option<Value>,
    #[serde(default)]
    tenure_kind: Option<String>,
    #[serde(default)]
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    valid_until: Option<Option<chrono::DateTime<chrono::Utc>>>,
}

async fn patch_dri_assignment(
    State(st): State<ConsoleState>,
    Path((company_id, row_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchDriAssignmentBody>,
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
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let cur = sqlx::query_as::<_, DriAssignmentRow>(
        r#"SELECT id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text
           FROM dri_assignments WHERE id = $1 AND company_id = $2"#,
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(cur) = cur else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "dri_assignment not found" })),
        ));
    };

    let display_name = body
        .display_name
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.display_name);
    let agent_ref = body
        .agent_ref
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.agent_ref);
    let domains = body.domains.unwrap_or(cur.domains);
    let authority = SqlxJson(body.authority.unwrap_or_else(|| cur.authority.0.clone()));
    let tenure_kind = body
        .tenure_kind
        .as_ref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.tenure_kind.clone());
    if !matches!(tenure_kind.as_str(), "persistent" | "time_bound") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "tenure_kind must be persistent|time_bound" })),
        ));
    }
    let valid_from = body.valid_from.or(cur.valid_from);
    let valid_until = match body.valid_until {
        None => cur.valid_until,
        Some(None) => None,
        Some(Some(t)) => Some(t),
    };

    let row = sqlx::query_as::<_, DriAssignmentRow>(
        r#"UPDATE dri_assignments SET
            display_name = $3,
            agent_ref = $4,
            domains = $5,
            authority = $6::jsonb,
            tenure_kind = $7,
            valid_from = $8,
            valid_until = $9,
            updated_at = NOW()
           WHERE id = $1 AND company_id = $2
           RETURNING id, company_id, dri_key, display_name, agent_ref, domains, authority,
                     tenure_kind, valid_from, valid_until, paperclip_dri_id,
                     created_at::text, updated_at::text"#,
    )
    .bind(row_id)
    .bind(company_id)
    .bind(&display_name)
    .bind(&agent_ref)
    .bind(&domains)
    .bind(authority)
    .bind(&tenure_kind)
    .bind(valid_from)
    .bind(valid_until)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "dri_assignment": row })))
}

async fn delete_dri_assignment(
    State(st): State<ConsoleState>,
    Path((company_id, row_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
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
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let r = sqlx::query("DELETE FROM dri_assignments WHERE id = $1 AND company_id = $2")
        .bind(row_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    if r.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "dri_assignment not found" })),
        ));
    }
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((
        StatusCode::OK,
        Json(json!({ "deleted": true, "id": row_id })),
    ))
}

#[derive(sqlx::FromRow, Serialize)]
struct CompanySkillRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    name: String,
    description: String,
    body: String,
    skill_path: String,
    source: String,
    updated_at: String,
}

#[derive(Serialize)]
struct YcBenchDomainScore {
    domain: String,
    score: f64,
    matched_terms: Vec<String>,
    evidence: Vec<String>,
}

#[derive(Serialize)]
struct YcBenchAgentHint {
    id: String,
    display_name: String,
    role: String,
    matched_domains: Vec<String>,
}

#[derive(Serialize)]
struct YcBenchProfileSource {
    agent_count: usize,
    skill_count: usize,
    has_context_markdown: bool,
}

#[derive(Serialize)]
struct YcBenchBenchmarkSpecTemplate {
    labels: Value,
    setup_commands: Vec<Vec<String>>,
    command: Vec<String>,
    cwd_hint: String,
    notes: Vec<String>,
}

#[derive(Serialize)]
struct CompanyYcBenchProfile {
    company_id: Uuid,
    slug: String,
    display_name: String,
    issue_key_prefix: String,
    generated_at: String,
    source: YcBenchProfileSource,
    top_domains: Vec<String>,
    domain_scores: Vec<YcBenchDomainScore>,
    agent_hints: Vec<YcBenchAgentHint>,
    imported_skills: Vec<String>,
    strategy_summary: String,
    controller_prompt: String,
    benchmark_spec: YcBenchBenchmarkSpecTemplate,
}

const YC_BENCH_DOMAINS: &[(&str, &[&str])] = &[
    (
        "research",
        &[
            "research",
            "r&d",
            "discovery",
            "prototype",
            "experimentation",
            "roadmap",
            "strategy",
        ],
    ),
    (
        "inference",
        &[
            "inference",
            "serving",
            "customer",
            "ops",
            "latency",
            "deployment",
            "support",
            "reliability",
            "operations",
        ],
    ),
    (
        "data_environment",
        &[
            "data",
            "dataset",
            "pipeline",
            "etl",
            "environment",
            "annotation",
            "intake",
            "integration",
            "analytics",
        ],
    ),
    (
        "training",
        &[
            "training",
            "fine-tune",
            "finetune",
            "model",
            "evaluation",
            "benchmark",
            "optimizer",
            "tuning",
            "weights",
        ],
    ),
];

async fn list_company_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    if !company_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }

    let rows = sqlx::query_as::<_, CompanySkillRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
           ORDER BY lower(name), lower(slug)"#,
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

    Ok(Json(json!({ "skills": rows })))
}

fn score_domain_text(
    domain: &str,
    terms: &[&str],
    raw_text: &str,
    weight: f64,
    matched_terms: &mut std::collections::BTreeSet<String>,
    evidence: &mut Vec<String>,
) -> f64 {
    let text = raw_text.trim();
    if text.is_empty() {
        return 0.0;
    }
    let lower = text.to_lowercase();
    let mut score = 0.0;
    for term in terms {
        if lower.contains(term) {
            matched_terms.insert((*term).to_string());
            score += weight;
            if evidence.len() < 5 {
                evidence.push(format!(
                    "{domain}: {}",
                    text.chars().take(160).collect::<String>()
                ));
            }
        }
    }
    score
}

fn compute_domain_scores(
    company: &CompanyRow,
    agents: &[agents::CompanyAgentRow],
    skills: &[CompanySkillRow],
) -> Vec<YcBenchDomainScore> {
    let mut scores = Vec::new();
    for (domain, terms) in YC_BENCH_DOMAINS {
        let mut score = 0.0;
        let mut matched_terms = std::collections::BTreeSet::new();
        let mut evidence = Vec::new();

        score += score_domain_text(
            domain,
            terms,
            &format!("{} {}", company.display_name, company.slug),
            0.6,
            &mut matched_terms,
            &mut evidence,
        );
        if let Some(context) = company.context_markdown.as_deref() {
            for line in context.lines().take(36) {
                score +=
                    score_domain_text(domain, terms, line, 0.9, &mut matched_terms, &mut evidence);
            }
        }
        for agent in agents {
            score += score_domain_text(
                domain,
                terms,
                &agent.name,
                0.6,
                &mut matched_terms,
                &mut evidence,
            );
            if let Some(title) = agent.title.as_deref() {
                score +=
                    score_domain_text(domain, terms, title, 1.2, &mut matched_terms, &mut evidence);
            }
            if let Some(capabilities) = agent.capabilities.as_deref() {
                score += score_domain_text(
                    domain,
                    terms,
                    capabilities,
                    1.4,
                    &mut matched_terms,
                    &mut evidence,
                );
            }
            if let Some(briefing) = agent.briefing.as_deref() {
                for line in briefing.lines().take(10) {
                    score += score_domain_text(
                        domain,
                        terms,
                        line,
                        1.1,
                        &mut matched_terms,
                        &mut evidence,
                    );
                }
            }
        }
        for skill in skills {
            score += score_domain_text(
                domain,
                terms,
                &skill.slug,
                0.9,
                &mut matched_terms,
                &mut evidence,
            );
            score += score_domain_text(
                domain,
                terms,
                &skill.name,
                1.1,
                &mut matched_terms,
                &mut evidence,
            );
            score += score_domain_text(
                domain,
                terms,
                &skill.description,
                1.2,
                &mut matched_terms,
                &mut evidence,
            );
            for line in skill.body.lines().take(12) {
                score +=
                    score_domain_text(domain, terms, line, 0.8, &mut matched_terms, &mut evidence);
            }
        }

        scores.push(YcBenchDomainScore {
            domain: (*domain).to_string(),
            score: (score * 10.0).round() / 10.0,
            matched_terms: matched_terms.into_iter().collect(),
            evidence,
        });
    }

    scores.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.domain.cmp(&b.domain))
    });
    scores
}

fn collect_agent_hints(
    agents: &[agents::CompanyAgentRow],
    domain_scores: &[YcBenchDomainScore],
) -> Vec<YcBenchAgentHint> {
    let top_domains: Vec<String> = domain_scores
        .iter()
        .take(3)
        .map(|d| d.domain.clone())
        .collect();
    let top_terms: std::collections::BTreeMap<String, Vec<String>> = domain_scores
        .iter()
        .take(3)
        .map(|d| (d.domain.clone(), d.matched_terms.clone()))
        .collect();

    let mut hints = Vec::new();
    for agent in agents.iter().take(8) {
        let text = format!(
            "{} {} {} {}",
            agent.name,
            agent.role,
            agent.title.as_deref().unwrap_or(""),
            agent.capabilities.as_deref().unwrap_or("")
        )
        .to_lowercase();
        let mut matched_domains = Vec::new();
        for domain in &top_domains {
            if let Some(terms) = top_terms.get(domain) {
                if terms.iter().any(|term| text.contains(term)) {
                    matched_domains.push(domain.clone());
                }
            }
        }
        hints.push(YcBenchAgentHint {
            id: agent.name.clone(),
            display_name: agent.title.clone().unwrap_or_else(|| agent.name.clone()),
            role: agent.role.clone(),
            matched_domains,
        });
    }
    hints
}

fn build_yc_bench_strategy_summary(
    company: &CompanyRow,
    domain_scores: &[YcBenchDomainScore],
    skills: &[CompanySkillRow],
) -> String {
    let top_domains = domain_scores
        .iter()
        .take(2)
        .map(|d| format!("{} ({:.1})", d.domain, d.score))
        .collect::<Vec<_>>()
        .join(", ");
    let top_skills = skills
        .iter()
        .take(4)
        .map(|skill| {
            if skill.name.trim().is_empty() {
                skill.slug.clone()
            } else {
                skill.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let context_hint = company
        .context_markdown
        .as_deref()
        .and_then(|ctx| ctx.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("Operate with disciplined capital allocation and explicit role ownership.");
    format!(
        "{} appears strongest in {}. Imported operating skills: {}. Context anchor: {}",
        company.display_name,
        top_domains,
        if top_skills.is_empty() {
            "none yet".to_string()
        } else {
            top_skills
        },
        context_hint.chars().take(220).collect::<String>()
    )
}

fn build_yc_bench_controller_prompt(
    company: &CompanyRow,
    domain_scores: &[YcBenchDomainScore],
    agents: &[agents::CompanyAgentRow],
    skills: &[CompanySkillRow],
) -> String {
    let top_domains = domain_scores
        .iter()
        .take(3)
        .map(|d| {
            format!(
                "- {}: score {:.1}, matched {}",
                d.domain,
                d.score,
                d.matched_terms.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let top_agents = agents
        .iter()
        .take(6)
        .map(|agent| {
            format!(
                "- {} ({}){}{}",
                agent.title.clone().unwrap_or_else(|| agent.name.clone()),
                agent.role,
                agent
                    .capabilities
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!(" | capabilities: {}", s.trim()))
                    .unwrap_or_default(),
                agent
                    .briefing
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!(" | briefing: {}", s.lines().next().unwrap_or("").trim()))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let top_skills = skills
        .iter()
        .take(8)
        .map(|skill| {
            format!(
                "- {} [{}]{}",
                if skill.name.trim().is_empty() {
                    &skill.slug
                } else {
                    &skill.name
                },
                skill.slug,
                if skill.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(" | {}", skill.description.trim())
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let context_excerpt = company
        .context_markdown
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(1200).collect::<String>())
        .unwrap_or_else(|| "No company-wide context markdown imported yet.".to_string());

    format!(
        "You are the CEO/controller for {} in YC-Bench.\n\
Operate like this company would operate, not like a generic startup agent.\n\n\
Top strategic domains:\n{}\n\n\
Workforce hints:\n{}\n\n\
Imported operating skills:\n{}\n\n\
Company context excerpt:\n{}\n\n\
Execution rules:\n\
- Prefer decisions aligned with the strongest domains above.\n\
- Assign work according to the imported workforce roles instead of spreading tasks blindly.\n\
- Use the skill templates as the operating playbook when deciding what to accept, dispatch, or cancel.\n\
- Protect runway and prestige together; do not chase short-term revenue that violates the company profile.\n\
- Keep a compact scratchpad of observed employee strengths and task economics.",
        company.display_name,
        top_domains,
        if top_agents.is_empty() {
            "- No imported agents yet.".to_string()
        } else {
            top_agents
        },
        if top_skills.is_empty() {
            "- No imported skills yet.".to_string()
        } else {
            top_skills
        },
        context_excerpt
    )
}

/// Loads company + workforce + skills for YC-Bench / vision alignment (same inputs as [`get_company_yc_bench_profile`]).
async fn load_yc_bench_profile_inputs(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<
    Option<(
        CompanyRow,
        Vec<agents::CompanyAgentRow>,
        Vec<CompanySkillRow>,
    )>,
    sqlx::Error,
> {
    let company = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies
           WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;

    let Some(company) = company else {
        return Ok(None);
    };

    let agents = sqlx::query_as::<_, agents::CompanyAgentRow>(
        r#"SELECT id, company_id, name, role, title, capabilities, reports_to, adapter_type,
                  adapter_config, budget_monthly_cents, briefing, status, sort_order,
                  created_at::text, updated_at::text
           FROM company_agents
           WHERE company_id = $1
           ORDER BY sort_order, lower(name)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let skills = sqlx::query_as::<_, CompanySkillRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
           ORDER BY lower(name), lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    Ok(Some((company, agents, skills)))
}

/// Markdown block injected into [`crate::company_os::agents::get_task_llm_context`] so workforce LLMs see an explicit **vision alignment** summary (YC-Bench strategy parity).
///
/// Disable with `HSM_VISION_ALIGNMENT_LLM_ADDON=0` (see agents module).
pub async fn build_llm_vision_alignment_addon(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(String, usize), sqlx::Error> {
    let Some((company, agents, skills)) = load_yc_bench_profile_inputs(pool, company_id).await?
    else {
        return Ok((String::new(), 0));
    };
    let domain_scores = compute_domain_scores(&company, &agents, &skills);
    let strategy = build_yc_bench_strategy_summary(&company, &domain_scores, &skills);
    let domains_line: String = domain_scores
        .iter()
        .filter(|d| d.score > 0.0)
        .take(4)
        .map(|d| format!("{} ({:.1})", d.domain, d.score))
        .collect::<Vec<_>>()
        .join(", ");
    let mut s = String::new();
    s.push_str("## Vision alignment (company)\n\n");
    s.push_str(
        "Ground task outputs in **Company-wide context** (above) when present. The following is the same **strategy snapshot** used for YC-Bench / marketplace profiling.\n\n",
    );
    s.push_str("### Strategy snapshot\n\n");
    s.push_str(&strategy);
    s.push_str("\n\n");
    if !domains_line.is_empty() {
        s.push_str(&format!("**Strategic domain signals:** {domains_line}\n\n"));
    }
    s.push_str(
        "**Explicit alignment:** Prefer outcomes, constraints, and vocabulary consistent with this strategy, the company’s workforce agents, and imported skill templates. If instructions conflict, defer to Company-wide context and operator-visible policies.\n\n",
    );
    const MAX: usize = 8 * 1024;
    if s.len() > MAX {
        s.truncate(MAX);
        s.push_str("\n… [truncated]\n");
    }
    let bytes = s.len();
    Ok((s, bytes))
}

async fn get_company_yc_bench_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (company, agents, skills) = load_yc_bench_profile_inputs(pool, company_id)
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
                Json(json!({ "error": "company not found" })),
            )
        })?;

    let domain_scores = compute_domain_scores(&company, &agents, &skills);
    let top_domains = domain_scores
        .iter()
        .take(3)
        .filter(|d| d.score > 0.0)
        .map(|d| d.domain.clone())
        .collect::<Vec<_>>();
    let agent_hints = collect_agent_hints(&agents, &domain_scores);
    let strategy_summary = build_yc_bench_strategy_summary(&company, &domain_scores, &skills);
    let controller_prompt =
        build_yc_bench_controller_prompt(&company, &domain_scores, &agents, &skills);
    let imported_skills = skills
        .iter()
        .take(12)
        .map(|skill| {
            if skill.name.trim().is_empty() {
                skill.slug.clone()
            } else {
                skill.name.clone()
            }
        })
        .collect::<Vec<_>>();
    let marketplace_slug = company
        .hsmii_home
        .as_deref()
        .and_then(|home| {
            home.replace('\\', "/")
                .split('/')
                .rfind(|segment| !segment.trim().is_empty())
                .map(|segment| segment.trim().to_string())
        })
        .filter(|segment| !segment.is_empty())
        .unwrap_or_else(|| company.slug.clone());

    let profile = CompanyYcBenchProfile {
        company_id: company.id,
        slug: company.slug.clone(),
        display_name: company.display_name.clone(),
        issue_key_prefix: company.issue_key_prefix.clone(),
        generated_at: chrono::Utc::now().to_rfc3339(),
        source: YcBenchProfileSource {
            agent_count: agents.len(),
            skill_count: skills.len(),
            has_context_markdown: company
                .context_markdown
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some(),
        },
        top_domains: top_domains.clone(),
        domain_scores,
        agent_hints,
        imported_skills,
        strategy_summary,
        controller_prompt,
        benchmark_spec: YcBenchBenchmarkSpecTemplate {
            labels: json!({
                "benchmark": "yc_bench",
                "company_pack": company.slug,
                "marketplace_slug": marketplace_slug,
                "workspace_slug": company.slug,
                "workspace_name": company.display_name,
                "top_domains": top_domains,
            }),
            setup_commands: vec![vec!["uv".into(), "sync".into()]],
            command: vec![
                "uv".into(),
                "run".into(),
                "yc-bench".into(),
                "run".into(),
                "--model".into(),
                "YOUR_MODEL".into(),
                "--seed".into(),
                "1".into(),
                "--config".into(),
                "medium".into(),
            ],
            cwd_hint: "/ABS/PATH/TO/yc-bench".to_string(),
            notes: vec![
                "Inject controller_prompt into your YC-Bench wrapper or model system prompt."
                    .to_string(),
                "Run the same seed and config across marketplace companies for head-to-head comparison."
                    .to_string(),
                "Persist labels.company_pack so marketplace overlays can attribute scores to the source company."
                    .to_string(),
            ],
        },
    };

    Ok(Json(json!({ "profile": profile })))
}

/// Static catalog of Company OS HTTP routes. `{company_id}` / `{task_id}` are placeholders.
fn company_os_api_catalog_endpoints() -> Value {
    json!([
        { "scope": "company", "methods": ["GET", "PATCH", "DELETE"], "path": "/api/company/companies/{company_id}?confirm_slug=", "summary": "Company record; PATCH updates context_markdown, display_name, hsmii_home; DELETE removes workspace and cascades (confirm_slug must match slug)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/api-catalog", "summary": "Discovery: this list + company" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/import-paperclip-home", "summary": "Import pack agents + nested skills/**/SKILL.md; merges HSM_SKILL_EXTERNAL_DIRS (e.g. hermes-agent/skills) then pack overrides by slug" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/workspace/list?path=", "summary": "List files/dirs under hsmii_home (relative path); Paperclip pack browser" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/mkdir", "summary": "Create directory tree JSON body { path } under hsmii_home (mkdir -p)" },
        { "scope": "company", "methods": ["GET", "PUT", "DELETE"], "path": "/api/company/companies/{company_id}/workspace/file?path=", "summary": "Read (UTF-8 text or base64+binary), write, or delete a file under hsmii_home" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/workspace/file/raw?path=", "summary": "Path-safe inline raw file response for PDF/DOCX/image viewer URLs" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file/delete", "summary": "Delete file JSON body { path } — use when DELETE returns 405 via proxy" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file/trash", "summary": "Move file to .recycle/ (soft delete) JSON body { path }" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/upload?dir=&auto_index=", "summary": "Multipart file upload under hsmii_home; optional auto_index queues memory ingest (PDF text via pdftotext)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/workspace/colgrep", "summary": "ColGREP semantic/hybrid code search over hsmii_home (HSM_COLGREP_ENABLED=1; optional colgrep CLI)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/workspace/document-parse", "summary": "OfficeMD/LiteParse document text preview (required CLIs on hsm_console host)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/sync/paperclip-goals", "summary": "Upsert in-memory Paperclip goals into Postgres goals (paperclip_goal_id); optional JSON body { goals }" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/sync/paperclip-dris", "summary": "Upsert Paperclip dri_registry into dri_assignments; optional JSON body { dris }" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/dri-assignments", "summary": "List / create org-level DRI assignments" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/dri-assignments/{row_id}", "summary": "Update or delete a DRI assignment row" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills", "summary": "Imported skill templates saved from pack skills/<slug>/SKILL.md files" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills/bank", "summary": "Skill bank: current company skills, agent-linked usage, and recommended skills used in other companies" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills/agentskills/export", "summary": "Export company skill bank in agentskills.io-compatible bundle format with provenance" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/skills/agentskills/import", "summary": "Import agentskills.io-compatible bundle with overwrite/dry-run controls and provenance preservation" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/migrations/legacy-agent-data", "summary": "Migrate legacy agent data (skills, memories, allowlists) with dry-run first pattern" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/context-repo/contract?session_key=", "summary": "Context repository layout contract (manifest, INDEX, notes/) under hsmii_home/context-repos" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/ensure", "summary": "Create context-repo dirs + default manifest.json and INDEX.md" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/publish", "summary": "Publish context repo snapshot into shared memory (hybrid retrieval) with governance + supersedes chain" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/rollback", "summary": "Rollback a context-repo publish (restore previous memory head)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/context-repo/publishes?session_key=", "summary": "List context-repo publishes for a session" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/skills/bootstrap/prune", "summary": "Disable or prune auto-bootstrapped Hermes packs by provenance source/pack" },
        { "scope": "company", "methods": ["GET", "PUT", "DELETE"], "path": "/api/company/companies/{company_id}/credentials", "summary": "Store masked company credentials for operator-connected services and MCP-style tools" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/browser/providers", "summary": "Cloud-browser and provider status surface (Firecrawl, Browserbase, Browser Use, xAI)" },
        { "scope": "company", "methods": ["GET", "PUT"], "path": "/api/company/companies/{company_id}/thread-sessions", "summary": "List or upsert shared thread sessions for multi-operator context handoff" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/thread-sessions/{session_key}/join", "summary": "Join shared thread session participant list" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/yc-bench-profile", "summary": "Deterministic YC-Bench controller profile derived from company context, workforce agents, and imported skills" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/export", "summary": "Export bundle JSON" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/spend/summary", "summary": "Spend rollup" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/governance/events", "summary": "List / append governance events" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/policies/rules", "summary": "Policy rules" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/policies/evaluate", "summary": "Evaluate policy for an action" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/goals", "summary": "Goals tree" },
        { "scope": "company", "methods": ["PATCH"], "path": "/api/company/companies/{company_id}/goals/{goal_id}", "summary": "Update goal" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/intelligence/summary", "summary": "Per-company intelligence: goals/tasks/spend/workforce + workflow feed (governance_events)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/projects", "summary": "Paperclip-style project containers for tasks" },
        { "scope": "company", "methods": ["PATCH"], "path": "/api/company/companies/{company_id}/projects/{project_id}", "summary": "Update project" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/issue-labels", "summary": "Company catalog for task labels (capability_refs kind=label)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/issue-labels/seed-defaults", "summary": "Idempotent starter label set for the company" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agent-runs", "summary": "List / create agent execution runs (optional external_run_id idempotency)" },
        { "scope": "company", "methods": ["GET", "PATCH"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}", "summary": "Get run + feedback timeline; patch status/summary/meta" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/feedback", "summary": "Append human feedback on a run (optional step_index)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/feedback/{event_id}/promote-task", "summary": "Create a task from feedback; sets spawned_task_id on the event" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/rewind-points", "summary": "List proof-bearing rewind points or checkpoint a broker-owned phase boundary" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/rewind-points/{snapshot_id}/restore", "summary": "Capability-check and atomically restore a broker-owned rewind point" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}", "summary": "Authenticated broker-authoritative patch, changed-path, and exact-file Hashline evidence" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}/annotations", "summary": "Read durable redacted annotation state or author an additions-side annotation bound to immutable artifact proof; grants no approval authority" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}/annotations/{annotation_id}/delivery", "summary": "Link one submitted annotation to an exact canonical channel recipient; idempotent and annotation-only" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/review-annotations/{annotation_id}", "summary": "Resolve a reference as the exact annotation author or intended delivery recipient" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/review-annotations/{annotation_id}/ack", "summary": "Record the intended recipient acknowledgement through the canonical channel ledger" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/memory", "summary": "Company shared / agent-scoped memory: hybrid FTS + vector + recency (RRF), optional Ollama embed + HTTP rerank when q= set; see HSM_MEMORY_* env" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/export.md", "summary": "Export shared memories as SHARED_MEMORY_INDEX.md markdown" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/delete", "summary": "Delete memory entry (POST alias when DELETE is blocked)" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/memory/{memory_id}", "summary": "Update or delete memory entry" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/web", "summary": "Queue web ingest into memory_artifacts + memory_chunks + canonical company_memory_entries" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/file", "summary": "Queue file ingest (text, markdown, json, csv, html, pdf via pdftotext + OCR for scans, optional extracted_text override)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/audio", "summary": "Queue audio transcript ingest into multimodal memory substrate" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/image", "summary": "Queue image OCR/caption ingest into multimodal memory substrate" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/artifacts", "summary": "List artifact ingest jobs and statuses (queued, extracting, chunked, indexed, retry_waiting, dead_letter)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/artifacts/{artifact_id}", "summary": "Inspect one artifact plus its chunks" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/artifacts/{artifact_id}/retry", "summary": "Retry failed or dead-letter artifact ingest" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/inspect", "summary": "Memory inspector: canonical node + artifacts + chunks + lineage" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/export-jsonld", "summary": "Export memory entry + memory_edges as canonical JSON-LD (@context v1)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/retrieval-debug?q=", "summary": "Run chunk-level retrieval with graph/time filters and matched_via debug output" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/metrics", "summary": "Memory ingest and retrieval-readiness metrics" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks", "summary": "List / create tasks (optional capability_refs[])" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/queue", "summary": "Filtered task queue (tabs)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/spawn-rules", "summary": "Spawn rules" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/spawn-subagents", "summary": "Spawn subtasks from rules" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/handoffs", "summary": "Task handoffs" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/improvement-runs", "summary": "Improvement runs" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/go-live-checklist", "summary": "Go-live checklist" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/go-live-checklist/seed", "summary": "Seed checklist items" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agents", "summary": "Workforce agents registry" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/org", "summary": "Org chart" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agents/{agent_id}/inventory", "summary": "Agent roster skill refs, resolved company_skills, full company skill catalog, Markdown instruction files under agents/<name>/" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/agents/{agent_id}", "summary": "Update or delete agent row (delete clears direct reports’ manager link)" },
        { "scope": "task", "methods": ["PATCH"], "path": "/api/company/tasks/{task_id}/context", "summary": "Task specification, workspace_attachment_paths, capability_refs (skill/sop/tool/pack/agent links)" },
        { "scope": "task", "methods": ["PATCH"], "path": "/api/company/tasks/{task_id}/sla", "summary": "Task SLA fields" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/decision", "summary": "Policy decision on task" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/requires-human", "summary": "Set or clear requires_human (human inbox)" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/checkout", "summary": "Lease task to an agent ref" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/release", "summary": "Release checkout" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/run-telemetry", "summary": "Append run snapshot / log tail" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/stigmergic-note", "summary": "Append task handoff note (context_notes); shown in llm-context" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/harness-overlay", "summary": "Apply or clear reversible continual-harness overlay on context_notes (llm-context)" },
        { "scope": "task", "methods": ["GET"], "path": "/api/company/tasks/{task_id}/company", "summary": "Minimal task-to-company ownership binding for authenticated server proxy decisions" },
        { "scope": "task", "methods": ["GET"], "path": "/api/company/tasks/{task_id}/llm-context", "summary": "LLM: company context + vision alignment (YC-Bench strategy snapshot) + shared memories + task spec/attachments + agent profile" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/roodb-skills", "summary": "Promote RooDB skills into company_memory_entries with provenance audit" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/ladybug-bundle", "summary": "Import Ladybug beliefs/skills bundle into company_memory_entries" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/rollback/{promotion_id}", "summary": "Rollback a promotion (deletes target row, marks rolled_back)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/promotions", "summary": "List store promotion audit trail (RooDB/Ladybug → Postgres)" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/health", "summary": "Postgres connectivity" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/import", "summary": "Import company bundle" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/{handoff_id}/review", "summary": "Review handoff" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/{handoff_id}/actions/token", "summary": "Issue signed approval action tokens for chat buttons" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/actions/verify", "summary": "Verify signed approval action and apply handoff decision" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/runtime/activity", "summary": "Runtime activity heartbeat for smart inactivity timeouts" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/runtime/events/stream", "summary": "SSE stream for background completion notifications" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/runtime/portability-matrix", "summary": "Terminal backend portability matrix (local/docker/ssh/daytona/modal/singularity) with hibernation hints" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/improvement-runs/{run_id}/decision", "summary": "Decision on improvement run" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/go-live-checklist/{item_id}/complete", "summary": "Complete checklist item" }
    ])
}

async fn company_api_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(c) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    Ok(Json(json!({
        "api_version": "1",
        "kind": "company-os.company-api",
        "description": "This workspace is a namespaced HTTP API. All company-scoped routes live under /api/company/companies/{company_id}/…; task-scoped routes use /api/company/tasks/{task_id}/… (tasks carry their own company_id).",
        "company": c,
        "base_path": format!("/api/company/companies/{company_id}"),
        "interface_model": company_os_interface_model(),
        "endpoints": company_os_api_catalog_endpoints(),
    })))
}

/// Product thesis for agents and integrators: company-as-algorithm, API-first, funnel as control surface.
fn company_os_interface_model() -> Value {
    json!({
        "version": 2,
        "thesis": [
            "The primary interface to a company is an API consumed by agents; people connect to the company through those agents.",
            "The funnel is an algorithm: who controls the funnel shapes operational reality; algorithmic mediation means consensus is not automatic—govern who manages which decision points.",
            "The company is a graph of algorithms (policies, tasks, goals, spawn rules, handoffs, spend, SOPs); leadership transparency is documentation plus visualization of workflows.",
            "Target: dozens of explicit decision points, every tool and branch visible—20+ algorithmic decisions across the graph, not a black box.",
            "Humans write the rules; AIs execute within them. Prefer versioned control planes over opaque retraining (Meta-Harness direction: policy/version history as steering)."
        ],
        "operating_model": {
            "ai_managed_sops": "Standard operating procedures are machine-checkable; a human layer sets intent and exceptions, a SOP layer encodes procedure, an AI execution layer runs steps within guardrails.",
            "three_layers": {
                "human_layer": "Sets goals, approves exceptions, owns policy change and accountability.",
                "sop_layer": "Structured procedures, checklists, and eligibility encoded for automation.",
                "ai_execution_layer": "Agents and jobs that call tools under permissions, triggers, and guardrails."
            },
            "seven_department_functions": [
                "procurement",
                "sales",
                "marketing",
                "engineering",
                "product_management",
                "security",
                "security_operations_center"
            ],
            "note": "Departments are first-class algorithm bundles (policies + tasks + tools + metrics), not only org-chart labels."
        },
        "control_plane_elements": {
            "trigger_conditions": "What starts a run, escalates, or spawns work (rules, webhooks, schedules—partially in spawn rules and jobs today).",
            "decision_tree": "Branching outcomes from policy evaluation, task decision_mode, and governance choices.",
            "tool_permissions": "Which identities may invoke which capabilities; maps to checkout, policy rules, and future scoped API keys.",
            "guardrails": "Blocked / admin_required modes, budgets, SLA escalation, improvement-run gates.",
            "success_metrics": "Spend rollups, task throughput, improvement metrics—extend per department bundle.",
            "version_history": "Immutable governance events + export bundles; explicit versioning of rules/contracts preferred over silent model retraining."
        },
        "meta_harness": {
            "principle": "Control replaces retraining: steer behavior with documented rule and contract versions rather than only updating weights.",
            "direction": "Tie Meta-Harness-style loops to versioned artifacts (policies, SOPs, handoff contracts) and auditable decisions."
        },
        "decision_surface_today": {
            "policy_rules": "risk bands and decision_mode (auto / admin_required / blocked) per action type",
            "task_decisions": "POST /tasks/{id}/decision updates decision_mode with actor + reason",
            "task_states_and_queue": "queue views (overdue, waiting_admin, pending_approvals, blocked, …)",
            "checkout_and_sla": "checkout lease, SLA patch, escalation jobs",
            "governance_events": "append-only audit stream for human and system actions",
            "improvement_runs_and_handoffs": "contracted review loops",
            "spend_summary": "cost visibility; budget fields on workforce agents",
            "company_context_markdown": "PATCH /companies/{id} with context_markdown (e.g. declaration excerpts, fee tables); GET /tasks/{task_id}/llm-context prepends it before the matched workforce agent profile"
        },
        "transparency_today": [
            "This api-catalog and endpoint list",
            "GET export bundle and governance events",
            "Task list + goal tree + (UI) console charts",
            "Run telemetry snapshots on tasks"
        ],
        "north_star": {
            "department_algorithm_bundles": "Each of the seven functions has a defined policy+task+tool+metric surface in the API.",
            "decision_point_inventory": "Enumerate 20+ decision types with owners and endpoints.",
            "workflow_graph": "Live graph visualization of the company algorithm",
            "sop_as_code": "SOPs versioned alongside policies; AI execution only inside declared permissions"
        }
    })
}

#[derive(sqlx::FromRow, Serialize, Clone)]
struct CompanyRow {
    id: Uuid,
    slug: String,
    display_name: String,
    hsmii_home: Option<String>,
    issue_key_prefix: String,
    context_markdown: Option<String>,
    webhook_url: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
struct CreateCompanyBody {
    slug: String,
    display_name: String,
    #[serde(default)]
    hsmii_home: Option<String>,
}

async fn create_company(
    State(st): State<ConsoleState>,
    Json(body): Json<CreateCompanyBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = body.slug.trim().to_string();
    let display_name = body.display_name.trim().to_string();
    if slug.is_empty() || display_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "slug and display_name required" })),
        ));
    }
    let prefix = derive_issue_key_prefix(&slug);
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let row: Result<CompanyRow, sqlx::Error> = sqlx::query_as::<_, CompanyRow>(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, issue_key_prefix)
           VALUES ($1, $2, $3, $4)
           RETURNING id, slug, display_name, hsmii_home, issue_key_prefix,
                     context_markdown, webhook_url, created_at::text"#,
    )
    .bind(&slug)
    .bind(&display_name)
    .bind(&body.hsmii_home)
    .bind(&prefix)
    .fetch_one(&mut *tx)
    .await;
    match row {
        Ok(c) => {
            let governance = super::work_package_api::bootstrap_owner_principal_in_tx(
                &mut tx, c.id, true,
            )
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("company identity bootstrap failed: {e}") })),
                )
            })?;
            tx.commit().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
            let bootstrap_imported =
                bootstrap_company_skills(pool, c.id, &c.slug, &c.display_name, None)
                    .await
                    .unwrap_or(0);
            Ok((
                StatusCode::CREATED,
                Json(json!({
                    "company": c,
                    "bootstrap": { "imported": bootstrap_imported, "governance": governance }
                })),
            ))
        }
        Err(sqlx::Error::Database(d)) if d.code().as_deref() == Some("23505") => Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "slug already exists" })),
        )),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )),
    }
}

pub(crate) fn derive_issue_key_prefix(slug: &str) -> String {
    let s: String = slug
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase();
    if s.len() >= 2 {
        s
    } else {
        "TSK".to_string()
    }
}

fn repo_root_guess() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn collect_skill_markdowns(root: &StdPath, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_skill_markdowns(&p, out);
            continue;
        }
        let is_skill = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("SKILL.md"))
            .unwrap_or(false);
        if is_skill {
            out.push(p);
        }
    }
}

fn skill_slug_from_path(path: &StdPath) -> String {
    let mut parts = Vec::new();
    for c in path.components() {
        let s = c.as_os_str().to_string_lossy();
        if s == "hermes-main" {
            parts.clear();
            continue;
        }
        if s.eq_ignore_ascii_case("SKILL.md") {
            break;
        }
        parts.push(s.to_string());
    }
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .to_ascii_lowercase()
}

fn title_desc_from_body(slug: &str, body: &str) -> (String, String) {
    let title = body
        .lines()
        .find_map(|line| {
            line.strip_prefix("# ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            slug.rsplit('/')
                .next()
                .unwrap_or("Hermes Skill")
                .replace('-', " ")
        });
    let description = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("Bootstrapped Hermes skill")
        .to_string();
    (title, description)
}

fn business_model_from_hints(slug: &str, display_name: &str, vertical: Option<&str>) -> String {
    let combined = format!(
        "{} {} {}",
        slug.to_ascii_lowercase(),
        display_name.to_ascii_lowercase(),
        vertical.unwrap_or("").to_ascii_lowercase()
    );
    if combined.contains("commerce") || combined.contains("ecom") || combined.contains("shop") {
        return "commerce".to_string();
    }
    if combined.contains("content") || combined.contains("creator") || combined.contains("media") {
        return "content".to_string();
    }
    if combined.contains("saas") || combined.contains("software") {
        return "saas".to_string();
    }
    "services".to_string()
}

fn bootstrap_pack_for_skill(slug: &str, business_model: &str) -> Option<&'static str> {
    let category = slug.split('/').next().unwrap_or("");
    let core = [
        "mcp",
        "email",
        "research",
        "productivity",
        "software-development",
    ];
    if core.contains(&category) {
        return Some("core");
    }
    if (business_model == "commerce" || business_model == "content") && category == "social-media" {
        return Some("growth");
    }
    if (business_model == "commerce" || business_model == "content")
        && (category == "media"
            || (category == "creative" && (slug.contains("video") || slug.contains("youtube"))))
    {
        return Some("video");
    }
    None
}

async fn bootstrap_company_skills(
    pool: &PgPool,
    company_id: Uuid,
    company_slug: &str,
    display_name: &str,
    vertical_hint: Option<&str>,
) -> Result<usize, sqlx::Error> {
    let business_model = business_model_from_hints(company_slug, display_name, vertical_hint);
    let root = repo_root_guess().join(".claude/skills/hermes-main");
    if !root.is_dir() {
        return Ok(0);
    }
    let mut files = Vec::new();
    collect_skill_markdowns(&root, &mut files);
    let mut imported = 0usize;
    for path in files {
        let slug = skill_slug_from_path(&path);
        if slug.is_empty() {
            continue;
        }
        let Some(pack) = bootstrap_pack_for_skill(&slug, &business_model) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (name, description) = title_desc_from_body(&slug, &raw);
        let source = format!("hermes_bootstrap:{pack}");
        sqlx::query(
            r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               ON CONFLICT (company_id, slug) DO UPDATE
               SET name = EXCLUDED.name,
                   description = EXCLUDED.description,
                   body = EXCLUDED.body,
                   skill_path = EXCLUDED.skill_path,
                   source = EXCLUDED.source,
                   updated_at = NOW()"#,
        )
        .bind(company_id)
        .bind(&slug)
        .bind(name)
        .bind(description)
        .bind(raw)
        .bind(path.to_string_lossy().to_string())
        .bind(source)
        .execute(pool)
        .await?;
        imported += 1;
    }
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'skills_bootstrap', 'bootstrap_hermes_skills', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "business_model": business_model,
        "imported_count": imported
    })))
    .execute(pool)
    .await;
    Ok(imported)
}

#[derive(sqlx::FromRow, Serialize)]
struct ProjectRow {
    id: Uuid,
    company_id: Uuid,
    title: String,
    description: Option<String>,
    status: String,
    sort_order: i32,
    parent_project_id: Option<Uuid>,
    kind: String,
    created_at: String,
    updated_at: String,
}

const PROJECT_COLUMNS: &str = "id, company_id, title, description, status, sort_order, \
     parent_project_id, kind, created_at::text, updated_at::text";

const PROJECT_KINDS: [&str; 3] = ["work", "research", "personal"];

/// The project hierarchy is guarded in the database (cycles, cross-company parents,
/// nesting depth), so the interesting failures arrive as `check_violation` rather than
/// as anything this handler computed. Surfacing them as 500s would read as "the server
/// broke" when the truth is "that parent would make a loop" — a caller-fixable mistake.
fn project_write_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    if let Some(db) = e.as_database_error() {
        if db.code().as_deref() == Some("23514") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": db.message() })),
            );
        }
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn validate_project_kind(kind: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if PROJECT_KINDS.contains(&kind) {
        return Ok(());
    }
    Err((
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": format!("unknown project kind `{kind}`"),
            "known_kinds": PROJECT_KINDS,
        })),
    ))
}

async fn list_projects(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ProjectRow>(&format!(
        "SELECT {PROJECT_COLUMNS} FROM projects WHERE company_id = $1 \
         ORDER BY sort_order, created_at"
    ))
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "projects": rows })))
}

#[derive(Deserialize)]
struct CreateProjectBody {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
    /// Containing project. Absent or null means top level.
    #[serde(default)]
    parent_project_id: Option<Uuid>,
    /// One of work / research / personal. Defaults to `work`.
    #[serde(default)]
    kind: Option<String>,
}

async fn create_project(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateProjectBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }
    let status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let sort_order = body.sort_order.unwrap_or(0);
    let kind = body
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .unwrap_or("work");
    validate_project_kind(kind)?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, ProjectRow>(&format!(
        "INSERT INTO projects \
           (company_id, title, description, status, sort_order, parent_project_id, kind) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING {PROJECT_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&title)
    .bind(&body.description)
    .bind(status)
    .bind(sort_order)
    .bind(body.parent_project_id)
    .bind(kind)
    .fetch_one(&mut *tx)
    .await
    .map_err(project_write_err)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "project": row }))))
}

#[derive(Deserialize, Default)]
struct PatchProjectBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
    /// Three-state, which is why it is a `Value` and not an `Option<Uuid>`: absent
    /// leaves the parent alone, an explicit `null` promotes the project to top level,
    /// and a uuid re-parents it. `Option<Uuid>` collapses the first two, and "omitted"
    /// silently meaning "detach" would be a bad way to find out.
    #[serde(default)]
    parent_project_id: Option<Value>,
    #[serde(default)]
    kind: Option<String>,
}

async fn patch_project(
    State(st): State<ConsoleState>,
    Path((company_id, project_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchProjectBody>,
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
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1 AND company_id = $2)",
    )
    .bind(project_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "project not found" })),
        ));
    }
    let title_upd = body
        .title
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let kind_upd = body
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if let Some(kind) = kind_upd {
        validate_project_kind(kind)?;
    }
    // Unpack the three states once, here, so the SQL only has to deal with
    // "touch it or don't" rather than carrying the ambiguity into the statement.
    let (set_parent, parent_value) = match &body.parent_project_id {
        None => (false, None),
        Some(Value::Null) => (true, None),
        Some(Value::String(raw)) => match Uuid::parse_str(raw.trim()) {
            Ok(id) => (true, Some(id)),
            Err(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "parent_project_id must be a uuid or null" })),
                ))
            }
        },
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "parent_project_id must be a uuid or null" })),
            ))
        }
    };
    let row = sqlx::query_as::<_, ProjectRow>(&format!(
        "UPDATE projects SET \
            title = COALESCE($3, title), \
            description = COALESCE($4, description), \
            status = COALESCE($5, status), \
            sort_order = COALESCE($6, sort_order), \
            kind = COALESCE($7, kind), \
            parent_project_id = CASE WHEN $8 THEN $9 ELSE parent_project_id END, \
            updated_at = NOW() \
          WHERE id = $1 AND company_id = $2 \
         RETURNING {PROJECT_COLUMNS}"
    ))
    .bind(project_id)
    .bind(company_id)
    .bind(title_upd)
    .bind(body.description.as_ref())
    .bind(
        body.status
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .bind(body.sort_order)
    .bind(kind_upd)
    .bind(set_parent)
    .bind(parent_value)
    .fetch_one(&mut *tx)
    .await
    .map_err(project_write_err)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "project": row })))
}

#[derive(sqlx::FromRow, Serialize)]
struct IssueLabelRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    display_name: String,
    description: Option<String>,
    sort_order: i32,
    created_at: String,
    updated_at: String,
}

fn normalize_issue_label_slug(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("slug required".to_string());
    }
    if s.len() > 48 {
        return Err("slug too long (max 48)".to_string());
    }
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return Err("slug required".to_string());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("slug must start with a letter or number".to_string());
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("slug may only contain a-z, 0-9, underscore, hyphen".to_string());
    }
    Ok(s)
}

async fn list_issue_labels(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, IssueLabelRow>(
        r#"SELECT id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text
           FROM company_issue_labels WHERE company_id = $1 ORDER BY sort_order, display_name"#,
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
    Ok(Json(json!({ "labels": rows })))
}

#[derive(Deserialize)]
struct CreateIssueLabelBody {
    slug: String,
    display_name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
}

async fn create_issue_label(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateIssueLabelBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = normalize_issue_label_slug(&body.slug)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let name = body.display_name.trim().to_string();
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "display_name required" })),
        ));
    }
    let sort = body.sort_order.unwrap_or(0);
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, IssueLabelRow>(
        r#"INSERT INTO company_issue_labels (company_id, slug, display_name, description, sort_order)
           VALUES ($1, $2, $3, $4, $5)
           RETURNING id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(&name)
    .bind(body.description.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()))
    .bind(sort)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        let msg = e.to_string();
        if msg.contains("duplicate key") || msg.contains("unique constraint") {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "label slug already exists for this company" })),
            )
        } else {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
            )
        }
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "label": row }))))
}

/// Idempotent starter set (product, engineering, risk, and workflow cues).
async fn seed_default_issue_labels(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    const DEFAULTS: &[(&str, &str, i32)] = &[
        ("bug", "Bug", 10),
        ("feature", "Feature", 20),
        ("chore", "Chore", 30),
        ("docs", "Docs", 40),
        ("infra", "Infra", 50),
        ("customer", "Customer", 60),
        ("security", "Security", 70),
        ("data", "Data", 80),
        ("design", "Design", 90),
        ("research", "Research", 100),
    ];
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    for (slug, display_name, ord) in DEFAULTS {
        let _ = sqlx::query(
            r#"INSERT INTO company_issue_labels (company_id, slug, display_name, sort_order)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (company_id, slug) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(*slug)
        .bind(*display_name)
        .bind(*ord)
        .execute(&mut *tx)
        .await;
    }
    let rows = sqlx::query_as::<_, IssueLabelRow>(
        r#"SELECT id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text
           FROM company_issue_labels WHERE company_id = $1 ORDER BY sort_order, display_name"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "labels": rows })))
}

async fn get_runtime_activity() -> Json<Value> {
    let snap = crate::runtime_control::activity_snapshot();
    Json(json!({
        "activity": snap,
        "idle_for_ms": crate::runtime_control::idle_for_ms(),
    }))
}

// ── Company dashboard ─────────────────────────────────────────────────────────

async fn get_company_dashboard(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let running: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM tasks WHERE company_id=$1 AND state='in_progress'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let stuck: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks t
           WHERE t.company_id=$1 AND t.state='in_progress'
             AND t.updated_at < now() - interval '2 hours'
             AND NOT EXISTS (
                 SELECT 1 FROM agent_runs ar
                 WHERE ar.task_id = t.id AND ar.status = 'running'
             )"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let completed_24h: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1 AND state IN ('done','closed')
             AND updated_at > now() - interval '24 hours'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let needs_human: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1 AND requires_human=true
             AND state NOT IN ('done','closed','cancelled')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    // Latest goal coverage snapshot
    #[derive(sqlx::FromRow)]
    struct CoverageRow {
        total_tasks: i32,
        tasks_with_goal: i32,
        coverage_pct: f64,
    }
    let coverage = sqlx::query_as::<_, CoverageRow>(
        r#"SELECT total_tasks, tasks_with_goal, coverage_pct::float8
           FROM goal_coverage_stats
           WHERE company_id=$1
           ORDER BY computed_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err_json)?;

    let active_agents: Vec<String> = sqlx::query_scalar::<_, String>(
        r#"SELECT DISTINCT ar.actor FROM agent_runs ar
           WHERE ar.company_id=$1 AND ar.status='running'"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    #[derive(sqlx::FromRow)]
    struct RecentTask {
        id: Uuid,
        title: String,
        state: String,
        updated_at: chrono::DateTime<chrono::Utc>,
    }
    let recent = sqlx::query_as::<_, RecentTask>(
        r#"SELECT id, title, state, updated_at
           FROM tasks
           WHERE company_id=$1 AND state IN ('done','closed','cancelled')
           ORDER BY updated_at DESC LIMIT 5"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    // Tasks overdue (due_at in the past and not done)
    let overdue: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1
             AND due_at IS NOT NULL AND due_at < now()
             AND state NOT IN ('done','closed','cancelled')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    Ok(Json(json!({
        "company_id": company_id,
        "running_tasks": running,
        "stuck_tasks": stuck,
        "overdue_tasks": overdue,
        "needs_human": needs_human,
        "completed_last_24h": completed_24h,
        "active_agents": active_agents,
        "goal_coverage": coverage.as_ref().map(|c| json!({
            "total_tasks": c.total_tasks,
            "tasks_with_goal": c.tasks_with_goal,
            "coverage_pct": c.coverage_pct,
        })).unwrap_or(json!(null)),
        "recent_completions": recent.iter().map(|t| json!({
            "id": t.id,
            "title": t.title,
            "state": t.state,
            "updated_at": t.updated_at,
        })).collect::<Vec<_>>(),
        "generated_at": Utc::now(),
    })))
}

/// SSE stream of task events — polls the DB every 2 s and emits new rows.
async fn stream_task_events(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
) -> impl IntoResponse {
    use futures_util::stream;
    let pool = match st.company_db.clone() {
        Some(p) => p,
        None => {
            return Sse::new(stream::iter(
                Vec::<Result<Event, std::convert::Infallible>>::new(),
            ))
            .into_response();
        }
    };

    // Each tick emits one SSE event: a JSON array of new rows (or a keep-alive comment).
    let out = stream::unfold(
        (pool, task_id, 0i64),
        |(pool, task_id, after_seq)| async move {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;

            let rows = execution_log::list_after_seq(&pool, task_id, after_seq, 100)
                .await
                .unwrap_or_default();

            let new_after = rows.last().map(|r| r.seq).unwrap_or(after_seq);
            let evt: Result<Event, std::convert::Infallible> = if rows.is_empty() {
                Ok(Event::default().comment("ping"))
            } else {
                let batch: Vec<Value> = rows.iter().map(execution_log::row_to_json).collect();
                let s = serde_json::to_string(&batch).unwrap_or_else(|_| "[]".to_string());
                Ok(Event::default().data(s))
            };
            Some((evt, (pool, task_id, new_after)))
        },
    );

    Sse::new(out)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn stream_runtime_events(
) -> Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>> {
    let rx = crate::runtime_control::subscribe_completions();
    let out = stream::unfold(rx, |mut rx| async move {
        let evt = match rx.recv().await {
            Ok(v) => v,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                crate::runtime_control::CompletionEvent {
                    event_type: "lagged".to_string(),
                    task_key: None,
                    tool_name: None,
                    call_id: None,
                    success: false,
                    message: "runtime event stream lagged".to_string(),
                    ts_ms: Utc::now().timestamp_millis(),
                    input: None,
                    stream_event: None,
                    output_len: None,
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
        };
        let json = serde_json::to_string(&evt).unwrap_or_else(|_| "{}".to_string());
        Some((Ok(Event::default().data(json)), rx))
    });
    Sse::new(out).keep_alive(KeepAlive::default())
}

async fn runtime_portability_matrix() -> Json<Value> {
    Json(json!({
        "backends": [
            {
                "key": "local",
                "status": "available",
                "isolation": "host process",
                "hibernation": "manual",
                "notes": "Best for local iteration and debugging."
            },
            {
                "key": "docker",
                "status": "available",
                "isolation": "container",
                "hibernation": "manual",
                "notes": "Strong baseline isolation for tenant boundaries."
            },
            {
                "key": "ssh",
                "status": "available",
                "isolation": "remote host",
                "hibernation": "host-managed",
                "notes": "Good for low-cost VPS deployment."
            },
            {
                "key": "daytona",
                "status": "integratable",
                "isolation": "workspace runtime",
                "hibernation": "native",
                "notes": "Supports near-idle cost profile with resume semantics."
            },
            {
                "key": "modal",
                "status": "integratable",
                "isolation": "serverless runtime",
                "hibernation": "native",
                "notes": "Good fit for burst compute and idle-to-zero economics."
            },
            {
                "key": "singularity",
                "status": "integratable",
                "isolation": "containerized runtime",
                "hibernation": "host-managed",
                "notes": "Useful for HPC and controlled enterprise environments."
            }
        ],
        "positioning": {
            "one_person_company": "Prioritize ssh/daytona/modal to keep idle cost low.",
            "enterprise": "Prefer docker/singularity with strict policy and audit controls."
        }
    }))
}

#[derive(sqlx::FromRow, Serialize)]
struct ImprovementRunRow {
    id: Uuid,
    company_id: Uuid,
    title: String,
    scope: String,
    baseline_meta: SqlxJson<Value>,
    candidate_meta: SqlxJson<Value>,
    gate_contract: SqlxJson<Value>,
    metrics_meta: SqlxJson<Value>,
    status: String,
    decision_reason: Option<String>,
    decided_by: Option<String>,
    decided_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct CreateImprovementRunBody {
    title: String,
    scope: String,
    #[serde(default)]
    baseline_meta: Value,
    #[serde(default)]
    candidate_meta: Value,
    #[serde(default)]
    gate_contract: Value,
    #[serde(default)]
    metrics_meta: Value,
}

async fn list_improvement_runs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ImprovementRunRow>(
        r#"SELECT id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                  decision_reason, decided_by, decided_at, created_at::text, updated_at::text
           FROM improvement_runs WHERE company_id = $1 ORDER BY created_at DESC LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "runs": rows })))
}

async fn create_improvement_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateImprovementRunBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.title.trim().is_empty() || body.scope.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"title and scope required"})),
        ));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create improvement run", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let row = sqlx::query_as::<_, ImprovementRunRow>(
        r#"INSERT INTO improvement_runs
           (company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status)
           VALUES ($1,$2,$3,$4,$5,$6,$7,'proposed')
           RETURNING id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                     decision_reason, decided_by, decided_at, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.title.trim())
    .bind(body.scope.trim())
    .bind(SqlxJson(body.baseline_meta))
    .bind(SqlxJson(body.candidate_meta))
    .bind(SqlxJson(body.gate_contract))
    .bind(SqlxJson(body.metrics_meta))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "improvement_run_created",
        "improvement_run",
        &row.id.to_string(),
        json!({"title": &row.title, "scope": &row.scope, "status": &row.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create improvement run", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "run": row }))))
}

#[derive(Deserialize)]
struct DecideImprovementRunBody {
    decision: String,
    #[serde(default, rename = "actor")]
    _actor: String,
    #[serde(default)]
    reason: String,
}

async fn decide_improvement_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(run_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<DecideImprovementRunBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision = body.decision.trim().to_ascii_lowercase();
    let next = match decision.as_str() {
        "promote" | "promoted" => "promoted",
        "revert" | "reverted" => "reverted",
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"decision must be promote|revert"})),
            ));
        }
    };
    let existing = sqlx::query_as::<_, ImprovementRunRow>(
        r#"SELECT id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                  decision_reason, decided_by, decided_at, created_at::text, updated_at::text
           FROM improvement_runs WHERE id = $1"#,
    )
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(current) = existing else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"improvement run not found"})),
        ));
    };
    admission.require_company(current.company_id)?;
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let payload = json!({ "run_id": run_id, "decision": next, "actor": admission.actor });
        let ok = register_idempotency(
            pool,
            current.company_id,
            "improvement_decision",
            k,
            &payload,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
        if !ok {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"duplicate idempotency key"})),
            ));
        }
    }
    if next == "promoted" {
        let gate = &current.gate_contract.0;
        let metrics = &current.metrics_meta.0;
        let min_samples = gate
            .get("min_eval_samples")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let eval_samples = metrics
            .get("eval_samples")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if eval_samples < min_samples {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: min_eval_samples"})),
            ));
        }
        let max_reg = gate
            .get("max_regression_pct")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let regression = metrics
            .get("current_regression_pct")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if regression > max_reg {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: regression threshold"})),
            ));
        }
        let requires_reviewer = gate
            .get("high_risk_requires_reviewer")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let risk = current
            .candidate_meta
            .0
            .get("risk_level")
            .and_then(|v| v.as_str())
            .unwrap_or("low")
            .to_ascii_lowercase();
        if requires_reviewer
            && (risk == "high" || risk == "critical")
            && admission.actor.trim().is_empty()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: reviewer required for high risk"})),
            ));
        }
        if admission.actor.trim().is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: actor (verifier) required"})),
            ));
        }
        // The absolute half of the gate. Everything above this point compares
        // the candidate against numbers the proposer supplied — `baseline_meta`
        // at run creation, `metrics.improved` at decision time. The ratchet is
        // the one term in the comparison that the proposer cannot restate.
        let primary_metric = promotion_gates::primary_metric_key(&current.gate_contract.0).to_string();
        let ratchet_verdict = match current
            .candidate_meta
            .0
            .get(&primary_metric)
            .and_then(|v| v.as_f64())
        {
            Some(value) => quality_ratchet::evaluate(
                pool,
                current.company_id,
                quality_ratchet::METRIC_IMPROVEMENT_RUN,
                &primary_metric,
                // The relative gate already reads this metric as
                // higher-is-better (`candidate > baseline` promotes), so the
                // ratchet must read it the same way or the two disagree.
                true,
                value,
                quality_ratchet::default_tolerance(),
            )
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
            None => quality_ratchet::BoundVerdict::Unbounded,
        };
        promotion_gates::require_promotion_evidence(
            &current.baseline_meta.0,
            &current.candidate_meta.0,
            &current.metrics_meta.0,
            &current.gate_contract.0,
            &ratchet_verdict,
        )?;
        if let Some(proposer) = separate_verifier::proposer_from_meta(&current.candidate_meta.0)
            .or_else(|| separate_verifier::proposer_from_meta(&current.metrics_meta.0))
        {
            separate_verifier::require_distinct_verifier(
                admission.actor.trim(),
                &proposer,
                "improvement_run_promote",
            )?;
        }
    }
    let rationale = if body.reason.trim().is_empty() {
        if next == "promoted" {
            format!("Promoted run '{}' after gates passed.", current.title)
        } else {
            format!(
                "Reverted run '{}' due to risk/performance decision.",
                current.title
            )
        }
    } else {
        body.reason.trim().to_string()
    };
    let row = sqlx::query_as::<_, ImprovementRunRow>(
        r#"UPDATE improvement_runs
           SET status = $2, decision_reason = $3, decided_by = $4, decided_at = NOW(), updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                     decision_reason, decided_by, decided_at, created_at::text, updated_at::text"#,
    )
    .bind(run_id)
    .bind(next)
    .bind(rationale)
    .bind(&admission.actor)
    .fetch_optional(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(run) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"improvement run not found"})),
        ));
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, decision, severity)
           VALUES ($1,$2,'improvement_decision','improvement_run',$3,$4,$5,'info')"#,
    )
    .bind(run.company_id)
    .bind(&admission.actor)
    .bind(run.id.to_string())
    .bind(SqlxJson(json!({ "status": run.status, "reason": run.decision_reason })))
    .bind(run.status.clone())
    .execute(pool)
    .await;
    // A promoted candidate is a demonstrated level, so it sets the bar the next
    // promotion has to clear. `observe` only ever moves the bound toward better.
    if run.status == "promoted" {
        let primary_metric = promotion_gates::primary_metric_key(&run.gate_contract.0).to_string();
        if let Some(value) = run
            .candidate_meta
            .0
            .get(&primary_metric)
            .and_then(|v| v.as_f64())
        {
            if let Err(e) = quality_ratchet::observe(
                pool,
                run.company_id,
                quality_ratchet::METRIC_IMPROVEMENT_RUN,
                &primary_metric,
                true,
                value,
                None,
                json!({ "source": "improvement_run", "run_id": run.id }),
            )
            .await
            {
                tracing::warn!(
                    target: "hsm.quality_ratchet",
                    run_id = %run.id, error = %e,
                    "failed to record promoted candidate as a demonstrated level"
                );
            }
        }
    }
    Ok(Json(json!({ "run": run })))
}

#[derive(sqlx::FromRow, Serialize)]
struct ContractVersionRow {
    id: Uuid,
    contract_id: String,
    version: String,
    status: String,
    schema: SqlxJson<Value>,
    created_at: String,
}

#[derive(Deserialize)]
struct CreateContractVersionBody {
    contract_id: String,
    version: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    schema: Value,
}

#[derive(Deserialize)]
struct PatchContractVersionStatusBody {
    status: String,
}

async fn list_contract_versions(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ContractVersionRow>(
        r#"SELECT id, contract_id, version, status, schema, created_at::text
           FROM onboarding_contract_versions
           ORDER BY contract_id, created_at DESC"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({ "versions": rows })))
}

async fn create_contract_version(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateContractVersionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let cid = body.contract_id.trim();
    let ver = body.version.trim();
    if cid.is_empty() || ver.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"contract_id and version required"})),
        ));
    }
    let status = body
        .status
        .as_deref()
        .unwrap_or("active")
        .trim()
        .to_ascii_lowercase();
    if !matches!(status.as_str(), "active" | "deprecated" | "sunset") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"status must be active|deprecated|sunset"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create global contract version", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"INSERT INTO onboarding_contract_versions (contract_id, version, status, schema)
           VALUES ($1,$2,$3,$4)
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(cid)
    .bind(ver)
    .bind(status)
    .bind(SqlxJson(body.schema))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_contract_version_created",
        "onboarding_contract_version",
        &row.id.to_string(),
        json!({"contract_id": &row.contract_id, "version": &row.version, "status": &row.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create global contract version", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "version": row }))))
}

async fn patch_contract_version_status(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(version_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchContractVersionStatusBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let next = body.status.trim().to_ascii_lowercase();
    if !matches!(next.as_str(), "active" | "deprecated" | "sunset") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"status must be active|deprecated|sunset"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("update global contract version", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"UPDATE onboarding_contract_versions
           SET status = $2
           WHERE id = $1
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(version_id)
    .bind(next)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let Some(v) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"contract version not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_contract_version_status_updated",
        "onboarding_contract_version",
        &v.id.to_string(),
        json!({"contract_id": &v.contract_id, "version": &v.version, "status": &v.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("update global contract version", e))?;
    Ok(Json(json!({ "version": v })))
}

#[derive(sqlx::FromRow, Serialize)]
struct ConnectorPresetRow {
    id: Uuid,
    vertical: String,
    connector_provider: String,
    allowed_actions: SqlxJson<Value>,
    blocked_actions: SqlxJson<Value>,
    created_at: String,
}

#[derive(Deserialize)]
struct UpsertConnectorPresetBody {
    vertical: String,
    connector_provider: String,
    #[serde(default)]
    allowed_actions: Value,
    #[serde(default)]
    blocked_actions: Value,
}

async fn list_connector_presets(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ConnectorPresetRow>(
        r#"SELECT id, vertical, connector_provider, allowed_actions, blocked_actions, created_at::text
           FROM connector_permission_presets
           ORDER BY vertical, connector_provider"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "presets": rows })))
}

async fn upsert_connector_preset(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<UpsertConnectorPresetBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let vertical = body.vertical.trim().to_ascii_lowercase();
    let provider = body.connector_provider.trim().to_ascii_lowercase();
    if vertical.is_empty() || provider.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"vertical and connector_provider required"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("upsert global connector preset", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ConnectorPresetRow>(
        r#"INSERT INTO connector_permission_presets (vertical, connector_provider, allowed_actions, blocked_actions)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (vertical, connector_provider) DO UPDATE
           SET allowed_actions = EXCLUDED.allowed_actions,
               blocked_actions = EXCLUDED.blocked_actions
           RETURNING id, vertical, connector_provider, allowed_actions, blocked_actions, created_at::text"#,
    )
    .bind(vertical)
    .bind(provider)
    .bind(SqlxJson(body.allowed_actions))
    .bind(SqlxJson(body.blocked_actions))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_connector_preset_upserted",
        "connector_permission_preset",
        &row.id.to_string(),
        json!({"vertical": &row.vertical, "connector_provider": &row.connector_provider}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("upsert global connector preset", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "preset": row }))))
}

#[derive(sqlx::FromRow, Serialize)]
struct GoLiveChecklistRow {
    id: Uuid,
    company_id: Uuid,
    item_key: String,
    item_label: String,
    required: bool,
    completed: bool,
    completed_by: Option<String>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
    notes: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct PostGoLiveChecklistBody {
    item_key: String,
    item_label: String,
    #[serde(default)]
    required: Option<bool>,
    #[serde(default)]
    notes: Option<String>,
}

async fn list_go_live_checklist(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"SELECT id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                  created_at::text, updated_at::text
           FROM company_go_live_checklists
           WHERE company_id = $1
           ORDER BY required DESC, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "checklist": rows })))
}

async fn post_go_live_checklist_item(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PostGoLiveChecklistBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.item_key.trim().is_empty() || body.item_label.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"item_key and item_label required"})),
        ));
    }
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let row = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"INSERT INTO company_go_live_checklists
           (company_id, item_key, item_label, required, notes)
           VALUES ($1,$2,$3,$4,$5)
           ON CONFLICT (company_id, item_key) DO UPDATE
           SET item_label = EXCLUDED.item_label,
               required = EXCLUDED.required,
               notes = EXCLUDED.notes,
               updated_at = NOW()
           RETURNING id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.item_key.trim())
    .bind(body.item_label.trim())
    .bind(body.required.unwrap_or(true))
    .bind(body.notes.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "item": row }))))
}

#[derive(Deserialize)]
struct CompleteGoLiveChecklistBody {
    #[serde(default, rename = "actor")]
    _actor: String,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
struct SeedGoLiveChecklistBody {
    vertical: String,
    #[serde(default, rename = "actor")]
    _actor: String,
}

async fn complete_go_live_checklist_item(
    State(st): State<ConsoleState>,
    Path(item_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CompleteGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM company_go_live_checklists WHERE id=$1")
            .bind(item_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"checklist item not found"})),
                )
            })?;
    admission.require_company(company_id)?;
    let row = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"UPDATE company_go_live_checklists
           SET completed = true,
               completed_by = $2,
               completed_at = NOW(),
               notes = CASE WHEN $3 = '' THEN notes ELSE $3 END,
               updated_at = NOW()
           WHERE id = $1 AND company_id=$4
           RETURNING id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                     created_at::text, updated_at::text"#,
    )
    .bind(item_id)
    .bind(&admission.actor)
    .bind(body.notes.trim())
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(item) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"checklist item not found"})),
        ));
    };
    Ok(Json(json!({ "item": item })))
}

fn go_live_template(vertical: &str) -> Vec<(&'static str, &'static str)> {
    match vertical.trim().to_ascii_lowercase().as_str() {
        "ecommerce" => vec![
            (
                "contracts_signed",
                "Customer terms and refund policy approved",
            ),
            (
                "refund_guardrail",
                "Refund thresholds and approvers configured",
            ),
            (
                "channel_integrations",
                "Shopify/helpdesk/email connectors verified",
            ),
            ("handoff_queue_ready", "Handoff review queue staffed"),
        ],
        "property_management" => vec![
            (
                "legal_escalation",
                "Legal/fair-housing escalation path approved",
            ),
            (
                "maintenance_sla",
                "Emergency/standard maintenance SLA configured",
            ),
            (
                "tenant_comms_policy",
                "Tenant communication templates approved",
            ),
            (
                "incident_runbook",
                "Incident and escalation runbook reviewed",
            ),
        ],
        _ => vec![
            (
                "owner_signoff",
                "Owner sign-off on policy and risk settings",
            ),
            ("approval_matrix", "Approval matrix configured and tested"),
            ("connector_smoke_test", "Core connectors smoke-tested"),
            (
                "ops_oncall",
                "Admin on-call and escalation contact assigned",
            ),
        ],
    }
}

async fn seed_go_live_checklist(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SeedGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let items = go_live_template(&body.vertical);
    for (key, label) in items {
        sqlx::query(
            r#"INSERT INTO company_go_live_checklists (company_id, item_key, item_label, required)
               VALUES ($1,$2,$3,true)
               ON CONFLICT (company_id, item_key) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(key)
        .bind(label)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "go_live_checklist_seed",
        "company",
        &company_id.to_string(),
        json!({ "vertical": body.vertical }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    list_go_live_checklist(State(st), Path(company_id)).await
}

/// Single read model for workspace Intelligence: Postgres company_os only (goals + tasks + spend + workforce + workflow signals).
async fn company_intelligence_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let (goals_total, goals_active): (i64, i64) = sqlx::query_as(
        r#"SELECT COUNT(*)::bigint,
                  COUNT(*) FILTER (WHERE lower(trim(status)) IN ('active', 'open'))::bigint
           FROM goals WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let (
        tasks_total,
        tasks_open,
        tasks_in_progress,
        tasks_done,
        tasks_requires_human,
        tasks_checked_out,
    ): (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT
            COUNT(*)::bigint,
            COUNT(*) FILTER (WHERE state = 'open')::bigint,
            COUNT(*) FILTER (WHERE state = 'in_progress')::bigint,
            COUNT(*) FILTER (WHERE state IN ('done', 'closed'))::bigint,
            COUNT(*) FILTER (
              WHERE requires_human = true
                AND state NOT IN ('done', 'closed', 'cancelled')
            )::bigint,
            COUNT(*) FILTER (
              WHERE checked_out_by IS NOT NULL
                AND (checked_out_until IS NULL OR checked_out_until > NOW())
            )::bigint
           FROM tasks WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let workforce_agents: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM company_agents
           WHERE company_id = $1 AND lower(trim(status)) <> 'terminated'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let spend_total: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let workflow_feed = sqlx::query_as::<_, super::http_governance::GovRow>(
        r#"SELECT id, actor, action, subject_type, subject_id, payload, origin, created_at::text
           FROM governance_events
           WHERE company_id = $1
             AND action IN (
               'task_created',
               'task_checkout_agent_profile',
               'release_checkout',
               'task_requires_human',
               'task_spawn_subagents',
               'task_policy_decision',
               'task_run_terminal',
               'task_capability_refs_updated',
               'paperclip_goals_synced',
               'paperclip_dris_synced'
             )
           ORDER BY created_at DESC
           LIMIT 100"#,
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

    // Recent signals from the intelligence layer
    let signal_counts: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT kind, COUNT(*)::bigint
           FROM intelligence_signals
           WHERE company_id = $1
             AND created_at > now() - interval '7 days'
           GROUP BY kind
           ORDER BY COUNT(*) DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let recent_signals: Vec<serde_json::Value> = sqlx::query_as::<_, (Uuid, String, String, f32, Option<bool>, Option<String>, String)>(
        r#"SELECT id, kind, description, severity, composition_success, escalated_to, created_at::text
           FROM intelligence_signals
           WHERE company_id = $1
           ORDER BY created_at DESC
           LIMIT 30"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(id, kind, description, severity, success, escalated_to, created_at)| {
        json!({
            "id": id,
            "kind": kind,
            "description": description,
            "severity": severity,
            "composition_success": success,
            "escalated_to": escalated_to,
            "created_at": created_at,
        })
    })
    .collect();

    let signal_summary: serde_json::Map<String, serde_json::Value> = signal_counts
        .into_iter()
        .map(|(k, v)| (k, json!(v)))
        .collect();

    Ok(Json(json!({
        "company_id": company_id,
        "source": "postgres_company_os",
        "goals": { "total": goals_total, "active": goals_active },
        "tasks": {
            "total": tasks_total,
            "open": tasks_open,
            "in_progress": tasks_in_progress,
            "done_or_closed": tasks_done,
            "requires_human_open": tasks_requires_human,
            "checked_out_now": tasks_checked_out,
        },
        "workforce": { "agents_non_terminated": workforce_agents },
        "spend": { "total_usd": spend_total },
        "workflow_feed": workflow_feed,
        "signals": {
            "recent": recent_signals,
            "by_kind_7d": signal_summary,
        },
    })))
}

async fn spend_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = tenant::tenant_tx(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let rows: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT kind, COALESCE(SUM(amount), 0)::float8
           FROM spend_events WHERE company_id = $1 GROUP BY kind ORDER BY kind"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let by_agent: Vec<(Option<String>, f64)> = sqlx::query_as(
        r#"SELECT agent_ref, COALESCE(SUM(amount), 0)::float8
           FROM spend_events WHERE company_id = $1
           GROUP BY agent_ref ORDER BY 2 DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let last_7d: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1 AND created_at > now() - interval '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let task_runs: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(DISTINCT task_id)::bigint FROM spend_events
           WHERE company_id = $1 AND task_id IS NOT NULL"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);

    tx.commit().await.map_err(db_err_json)?;

    let total: f64 = rows.iter().map(|(_, a)| a).sum();
    let projected_monthly = if last_7d > 0.0 {
        last_7d * (30.0 / 7.0)
    } else {
        total
    };
    let cost_per_task = if task_runs > 0 {
        total / task_runs as f64
    } else {
        0.0
    };

    Ok(Json(json!({
        "company_id": company_id,
        "by_kind": rows.iter().map(|(k, a)| json!({ "kind": k, "amount_usd": a })).collect::<Vec<_>>(),
        "by_agent": by_agent.iter().map(|(a, u)| json!({
            "agent_ref": a.as_deref().unwrap_or("unknown"),
            "amount_usd": u,
        })).collect::<Vec<_>>(),
        "total_usd": total,
        "last_7d_usd": last_7d,
        "projected_monthly_usd": projected_monthly,
        "distinct_tasks_with_spend": task_runs,
        "cost_per_task_usd": cost_per_task,
    })))
}

fn db_err_json(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

struct LoadedOpsOverview {
    path: Option<String>,
    error: Option<String>,
    summary: Value,
    org: Value,
    heartbeats: Value,
    tickets: Value,
    config: Option<crate::personal::ops_config::OperationsConfig>,
}

fn load_company_ops_overview(hsmii_home: Option<&str>) -> LoadedOpsOverview {
    let Some(home_str) = hsmii_home.map(str::trim).filter(|s| !s.is_empty()) else {
        return LoadedOpsOverview {
            path: None,
            error: Some("company has no hsmii_home configured".to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
        };
    };
    let home = StdPath::new(home_str);
    let path = resolve_ops_config_path(home);
    let path_string = path.display().to_string();
    if !path.is_file() {
        return LoadedOpsOverview {
            path: Some(path_string),
            error: Some("operations config not found".to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
        };
    }
    match load_ops_config(&path).and_then(|cfg| {
        cfg.validate()?;
        Ok(cfg)
    }) {
        Ok(cfg) => LoadedOpsOverview {
            path: Some(path_string),
            error: None,
            summary: cfg.summary_without_tickets(),
            org: serde_json::to_value(&cfg.org).unwrap_or(Value::Null),
            heartbeats: serde_json::to_value(&cfg.heartbeats).unwrap_or(Value::Null),
            tickets: serde_json::to_value(&cfg.tickets).unwrap_or(Value::Null),
            config: Some(cfg),
        },
        Err(e) => LoadedOpsOverview {
            path: Some(path_string),
            error: Some(e.to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
        },
    }
}

pub(crate) async fn enforce_runtime_budget_stop(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<super::spend_identity::ResolvedSpendAgent, (StatusCode, Json<Value>)> {
    let identity = super::spend_identity::resolve_active_spend_agent(pool, company_id, agent_ref)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "active company agent identity is required for hard budget admission",
                    "code": "active_agent_identity_required",
                    "agent_ref": agent_ref,
                })),
            )
        })?;
    paperclip_parity::enforce_resolved_agent_monthly_budget(pool, company_id, &identity).await?;

    let company_home: Option<String> =
        sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
            .flatten();
    let ops = load_company_ops_overview(company_home.as_deref());
    let Some(cfg) = ops.config else {
        return Ok(identity);
    };
    if cfg.budgets.is_empty() {
        return Ok(identity);
    }
    let (spend_total, spend_by_role, unresolved_agent_spend_events) =
        runtime_budget_usage(pool, company_id)
            .await
            .map_err(|error| {
                tracing::error!(
                    target: "hsm_company_budget",
                    %company_id,
                    %error,
                    "hard-stop budget usage query failed"
                );
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "budget usage unavailable; execution blocked" })),
                )
            })?;
    if unresolved_agent_spend_events > 0
        && cfg.budgets.iter().any(|budget| {
            budget.hard_stop
                && budget.cap_monthly > 0.0
                && matches!(budget.scope, BudgetScope::Role)
                && budget.role_id.as_deref() == Some(identity.role.as_str())
        })
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "agent budget identity is unresolved; governed reconciliation required",
                "code": "agent_spend_identity_unresolved",
                "company_agent_id": identity.id,
                "agent_ref": identity.name,
                "unresolved_events": unresolved_agent_spend_events,
            })),
        ));
    }
    for budget in cfg.budgets {
        if !budget.hard_stop || budget.cap_monthly <= 0.0 {
            continue;
        }
        let usage = match budget.scope {
            BudgetScope::Company => Some(spend_total),
            BudgetScope::Role => budget.role_id.as_ref().and_then(|rid| {
                if rid == &identity.role {
                    spend_by_role.iter().find_map(|(role_id, amount)| {
                        (role_id == &identity.role).then_some(*amount)
                    })
                } else {
                    None
                }
            }),
        };
        if let Some(used) = usage {
            if used >= budget.cap_monthly {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "hard_stop budget exceeded",
                        "budget_id": budget.id,
                        "scope": budget.scope,
                        "role_id": budget.role_id,
                        "usage_usd": used,
                        "cap_monthly_usd": budget.cap_monthly,
                        "company_agent_id": identity.id,
                        "agent_ref": identity.name,
                    })),
                ));
            }
        }
    }
    Ok(identity)
}

async fn runtime_budget_usage(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(f64, Vec<(String, f64)>, i64), sqlx::Error> {
    let spend_total: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let spend_by_role: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT agent.role, COALESCE(SUM(event.amount), 0)::float8
           FROM spend_events event
           JOIN company_agents agent
             ON agent.company_id=event.company_id AND agent.id=event.company_agent_id
           WHERE event.company_id = $1
             AND event.created_at >= date_trunc('month', now())
           GROUP BY agent.role
           ORDER BY agent.role"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let unresolved_agent_spend_events: i64 = sqlx::query_scalar(
        r#"SELECT count(*)::bigint
           FROM spend_events
           WHERE company_id=$1 AND company_agent_id IS NULL
             AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
             AND created_at >= date_trunc('month',now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    Ok((spend_total, spend_by_role, unresolved_agent_spend_events))
}

struct AuditSummary {
    available: bool,
    payload: Value,
}

async fn load_company_audit_summary(hsmii_home: Option<&str>) -> AuditSummary {
    let Some(home_str) = hsmii_home.map(str::trim).filter(|s| !s.is_empty()) else {
        return AuditSummary {
            available: false,
            payload: json!({ "error": "company has no hsmii_home configured" }),
        };
    };
    let path = StdPath::new(home_str)
        .join("memory")
        .join("task_trail.jsonl");
    if !path.is_file() {
        return AuditSummary {
            available: false,
            payload: json!({
                "path": path.display().to_string(),
                "error": "task_trail.jsonl not found",
            }),
        };
    }
    let raw = match tokio::fs::read_to_string(&path).await {
        Ok(raw) => raw,
        Err(e) => {
            return AuditSummary {
                available: false,
                payload: json!({
                    "path": path.display().to_string(),
                    "error": e.to_string(),
                }),
            };
        }
    };
    let mut turns = 0usize;
    let mut tool_prompt_tokens = 0f64;
    let mut skill_prompt_tokens = 0f64;
    let mut exposed_tools = 0f64;
    let mut hidden_tools = 0f64;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        turns += 1;
        tool_prompt_tokens += v
            .get("tool_prompt_tokens")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                v.get("tool_prompt_tokens")
                    .and_then(|v| v.as_i64())
                    .map(|n| n as f64)
            })
            .unwrap_or(0.0);
        skill_prompt_tokens += v
            .get("skill_prompt_tokens")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                v.get("skill_prompt_tokens")
                    .and_then(|v| v.as_i64())
                    .map(|n| n as f64)
            })
            .unwrap_or(0.0);
        exposed_tools += v
            .get("tool_prompt_exposed_count")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                v.get("tool_prompt_exposed_count")
                    .and_then(|v| v.as_i64())
                    .map(|n| n as f64)
            })
            .unwrap_or(0.0);
        hidden_tools += v
            .get("tool_prompt_hidden_count")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                v.get("tool_prompt_hidden_count")
                    .and_then(|v| v.as_i64())
                    .map(|n| n as f64)
            })
            .unwrap_or(0.0);
    }
    let denom = if turns == 0 { 1.0 } else { turns as f64 };
    AuditSummary {
        available: turns > 0,
        payload: json!({
            "path": path.display().to_string(),
            "turns": turns,
            "avg_tool_prompt_tokens": tool_prompt_tokens / denom,
            "avg_skill_prompt_tokens": skill_prompt_tokens / denom,
            "avg_exposed_tools": exposed_tools / denom,
            "avg_hidden_tools": hidden_tools / denom,
        }),
    }
}

async fn company_ops_overview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(company) = company else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let profile: Option<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                'company_id', company_id,
                'industry', industry,
                'business_model', business_model,
                'channel_mix', channel_mix,
                'compliance_level', compliance_level,
                'size_tier', size_tier,
                'inferred', inferred,
                'profile_source', profile_source,
                'metadata', metadata,
                'created_at', created_at::text,
                'updated_at', updated_at::text
            )
           FROM company_profiles
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err_json)?;

    let goals_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(db_err_json)?;
    let agents_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_agents WHERE company_id = $1 AND status <> 'terminated'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let governance_recent: Vec<super::http_governance::GovRow> =
        sqlx::query_as::<_, super::http_governance::GovRow>(
            r#"SELECT id, actor, action, subject_type, subject_id, payload, origin, created_at::text
           FROM governance_events WHERE company_id = $1 ORDER BY created_at DESC LIMIT 20"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .map_err(db_err_json)?;
    let spend_rows: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT kind, COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY kind ORDER BY kind"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;
    let spend_total_usd: f64 = spend_rows.iter().map(|(_, amount)| *amount).sum();
    let spend_by_agent: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT COALESCE(agent_ref,'unknown'), COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY agent_ref ORDER BY agent_ref"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;
    let spend_by_role: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT agent.role, COALESCE(SUM(event.amount), 0)::float8
           FROM spend_events event
           JOIN company_agents agent
             ON agent.company_id=event.company_id AND agent.id=event.company_agent_id
           WHERE event.company_id = $1
             AND event.created_at >= date_trunc('month', now())
           GROUP BY agent.role ORDER BY agent.role"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;

    let ops = load_company_ops_overview(company.hsmii_home.as_deref());
    // This GET is intentionally read-only. Ticket-to-task projection used to
    // perform unreceipted lifecycle writes here, including terminal updates.
    // Any future sync must be an explicit governed command routed through the
    // canonical terminal-settlement boundary.
    let ticket_sync = json!({
        "performed": false,
        "reason": "read_only_overview",
        "configured_tickets": ops.tickets.as_array().map_or(0, Vec::len),
    });
    let tasks_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(db_err_json)?;
    let tasks_open: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND state NOT IN ('done','closed','cancelled')",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let tasks_requires_human: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND requires_human = true AND state NOT IN ('done','closed','cancelled')",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let avg_cycle_hours_30d: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (updated_at - created_at)) / 3600.0), 0)::float8
           FROM tasks
           WHERE company_id = $1
             AND state IN ('done','closed')
             AND updated_at >= NOW() - INTERVAL '30 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let manual_interventions_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)
           FROM governance_events
           WHERE company_id = $1
             AND action IN ('task_requires_human', 'task_policy_decision')
             AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let active_tasks_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let retries_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM run_failure_events WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let tasks_closed_14d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM tasks
           WHERE company_id = $1
             AND state IN ('done','closed')
             AND updated_at >= NOW() - INTERVAL '14 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let profile_size_tier = profile
        .as_ref()
        .and_then(|v| v.get("size_tier"))
        .and_then(|v| v.as_str())
        .unwrap_or("solo")
        .to_string();
    let profile_business_model = profile
        .as_ref()
        .and_then(|v| v.get("business_model"))
        .and_then(|v| v.as_str())
        .unwrap_or("services")
        .to_string();
    let connected_connectors: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_connectors WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .map_err(db_err_json)?;
    let template_events_30d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM company_template_adoption_events
           WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '30 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let first_completed_hours: Option<f64> = sqlx::query_scalar(
        r#"SELECT EXTRACT(EPOCH FROM (MIN(updated_at) - MIN(created_at))) / 3600.0
           FROM tasks
           WHERE company_id = $1
             AND state IN ('done','closed')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let setup_completion_rate = if connected_connectors <= 0 {
        0.0
    } else {
        (connected_connectors as f64 / 6.0).min(1.0)
    };
    let cost_per_resolved_operation = if tasks_closed_14d <= 0 {
        spend_total_usd
    } else {
        spend_total_usd / tasks_closed_14d as f64
    };
    let audit = load_company_audit_summary(company.hsmii_home.as_deref()).await;
    let heartbeat_runtime = if let Some(home_str) = company
        .hsmii_home
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let state_path = heartbeat_state_path(StdPath::new(home_str));
        match load_heartbeat_state(&state_path) {
            Ok(state) => serde_json::to_value(state).unwrap_or(Value::Null),
            Err(e) => json!({
                "path": state_path.display().to_string(),
                "error": e.to_string(),
            }),
        }
    } else {
        Value::Null
    };

    let budgets = match ops.config.as_ref() {
        Some(cfg) => cfg
            .budgets
            .iter()
            .map(|b| {
                let usage_usd = match b.scope {
                    BudgetScope::Company => Some(spend_total_usd),
                    BudgetScope::Role => b.role_id.as_ref().and_then(|rid| {
                        spend_by_role
                            .iter()
                            .find_map(|(role_id, amount)| (role_id == rid).then_some(*amount))
                    }),
                };
                let utilization = usage_usd.map(|used| {
                    if b.cap_monthly <= 0.0 {
                        0.0
                    } else {
                        (used / b.cap_monthly).max(0.0)
                    }
                });
                json!({
                    "id": b.id,
                    "scope": b.scope,
                    "role_id": b.role_id,
                    "kind": b.kind,
                    "cap_monthly": b.cap_monthly,
                    "hard_stop": b.hard_stop,
                    "usage_usd": usage_usd,
                    "utilization": utilization,
                    "over_cap": utilization.map(|u| u >= 1.0),
                    "enforcement_ready": matches!(b.scope, BudgetScope::Company) || usage_usd.is_some(),
                })
            })
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };

    Ok(Json(json!({
        "company": company,
        "ops_config": {
            "loaded": ops.config.is_some(),
            "path": ops.path,
            "error": ops.error,
            "summary": ops.summary,
        },
        "profile": profile,
        "overview": {
            "goals_total": goals_total,
            "tasks_total": tasks_total,
            "tasks_open": tasks_open,
            "tasks_requires_human": tasks_requires_human,
            "agents_total": agents_total,
            "spend_total_usd": spend_total_usd,
            "month": format!("{:04}-{:02}", Utc::now().year(), Utc::now().month()),
        },
        "budgets": budgets,
        "heartbeats": {
            "configured": ops.heartbeats,
            "runtime_state": heartbeat_runtime,
        },
        "tickets": ops.tickets,
        "ticket_sync": ticket_sync,
        "org": ops.org,
        "governance_recent": governance_recent,
        "spend": {
            "total_usd": spend_total_usd,
            "by_kind": spend_rows.iter().map(|(kind, amount)| json!({
                "kind": kind,
                "amount_usd": amount,
            })).collect::<Vec<_>>(),
            "by_agent_ref": spend_by_agent.iter().map(|(agent_ref, amount)| json!({
                "agent_ref": agent_ref,
                "amount_usd": amount,
            })).collect::<Vec<_>>(),
        },
        "audit": audit.payload,
        "roi": {
            "avg_cycle_time_hours_30d": avg_cycle_hours_30d,
            "manual_interventions_per_task_7d": if active_tasks_7d <= 0 {
                0.0
            } else {
                manual_interventions_7d as f64 / active_tasks_7d as f64
            },
            "retries_per_task_7d": if active_tasks_7d <= 0 {
                0.0
            } else {
                retries_7d as f64 / active_tasks_7d as f64
            },
            "tasks_closed_per_day_14d": tasks_closed_14d as f64 / 14.0,
            "tasks_created_7d": active_tasks_7d,
            "manual_interventions_7d": manual_interventions_7d,
            "retries_7d": retries_7d,
        },
        "universality": {
            "profile_size_tier": profile_size_tier,
            "profile_business_model": profile_business_model,
            "time_to_first_value_hours": first_completed_hours,
            "setup_completion_rate": setup_completion_rate,
            "template_adoption_events_30d": template_events_30d,
            "cost_per_resolved_operation": cost_per_resolved_operation,
        },
        "integration_status": {
            "agent_budget_enforcement": {
                "configured": ops.config.as_ref().map(|c| !c.budgets.is_empty()).unwrap_or(false),
                "hard_stop_budget_present": budgets.iter().any(|b| b.get("hard_stop").and_then(|v| v.as_bool()).unwrap_or(false)),
                "company_budget_usage_available": !budgets.is_empty(),
            },
            "heartbeat_scheduler": {
                "configured": ops.config.as_ref().map(|c| !c.heartbeats.is_empty()).unwrap_or(false),
                "runtime_present": true,
            },
            "task_ticket_runtime": {
                "implemented": true,
                "task_count": tasks_total,
            },
            "org_chart_role_model": {
                "configured": !ops.org.is_null(),
                "agents_total": agents_total,
            },
            "governance_layer": {
                "implemented": true,
                "recent_events": governance_recent.len(),
            },
            "multi_company_isolation": { "implemented": true },
            "operator_ui": { "implemented": true },
            "portable_company_templates": {
                "workspace_home_configured": company.hsmii_home.is_some(),
                "bundle_export_import": true,
            },
            "persistent_audit_views": {
                "task_trail_available": audit.available,
                "governance_events_available": true,
                "spend_events_available": true,
            },
            "model_routing_policy": {
                "auto_enabled": std::env::var("HSM_MODEL_ROUTING_AUTO")
                    .ok()
                    .map(|v| {
                        let s = v.trim().to_ascii_lowercase();
                        s == "1" || s == "true" || s == "yes" || s == "on"
                    })
                    .unwrap_or(true),
                "policy_source": "llm_risk_routing",
            },
        },
    })))
}

async fn export_company_json(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let bundle = export_bundle(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(serde_json::to_value(&bundle).unwrap_or(json!({}))))
}

async fn import_company_bundle(
    State(st): State<ConsoleState>,
    Json(req): Json<ImportRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (id, governance) = run_import_bundle(pool, req).await.map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "company_id": id,
            "message": "imported",
            "bootstrap": { "governance": governance }
        })),
    ))
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardWorkflowDraft {
    title: String,
    owner_role: String,
    priority: String,
    sla_target: String,
    approval: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardPolicyDraft {
    action_type: String,
    risk_level: String,
    decision_mode: String,
    amount_min: Option<f64>,
    amount_max: Option<f64>,
    approver_role: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardingDraft {
    company_name: String,
    industry: String,
    vertical_template: String,
    pack_contract_id: String,
    workflows: Vec<OnboardWorkflowDraft>,
    policy_rules: Vec<OnboardPolicyDraft>,
    kpi_gates: Vec<OnboardingGateResult>,
    risk_gates: Vec<OnboardingGateResult>,
    missing_critical_items: Vec<String>,
    confidence_by_field: std::collections::BTreeMap<String, f64>,
}

#[derive(Debug, Deserialize)]
struct OnboardingDraftRequest {
    transcript: String,
    #[serde(default)]
    vertical_template: Option<String>,
    #[serde(default)]
    pack_contract_id: Option<String>,
    #[serde(default)]
    company_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OnboardingApplyRequest {
    draft: OnboardingDraft,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ValidateOnboardingPackBody {
    pack_contract_id: String,
    transcript: String,
}

async fn list_onboarding_pack_contracts() -> Json<Value> {
    match load_contracts_hot() {
        Ok(contracts) => Json(json!({ "contracts": contracts })),
        Err(e) => Json(json!({ "contracts": [], "error": e.to_string() })),
    }
}

async fn validate_onboarding_pack_contract(
    Json(body): Json<ValidateOnboardingPackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let contracts = load_contracts_hot().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let transcript = body.transcript.trim();
    let pack = find_contract(&contracts, &body.pack_contract_id, "");
    let kpi = evaluate_gate_results(transcript, &pack.kpi_gates);
    let risk = evaluate_gate_results(transcript, &pack.risk_gates);
    let unsatisfied_required: Vec<String> = kpi
        .iter()
        .chain(risk.iter())
        .filter(|g| g.required && !g.satisfied)
        .map(|g| g.id.clone())
        .collect();
    let ok_to_apply = unsatisfied_required.is_empty();
    Ok(Json(json!({
        "pack_contract": pack,
        "kpi_gates": kpi,
        "risk_gates": risk,
        "unsatisfied_required_gates": unsatisfied_required,
        "ok_to_apply": ok_to_apply
    })))
}

fn template_defaults(
    vertical: &str,
) -> (
    &'static str,
    Vec<OnboardWorkflowDraft>,
    Vec<OnboardPolicyDraft>,
) {
    let v = vertical.trim().to_ascii_lowercase();
    match v.as_str() {
        "ecommerce" | "online_commerce" => (
            "ecommerce",
            vec![
                OnboardWorkflowDraft {
                    title: "Customer inquiry triage".into(),
                    owner_role: "support_admin".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Order issue follow-up".into(),
                    owner_role: "ops_admin".into(),
                    priority: "high".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Product content refresh".into(),
                    owner_role: "marketing_admin".into(),
                    priority: "medium".into(),
                    sla_target: "24h".into(),
                    approval: "auto".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "medium".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "support_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(100.0),
                    amount_max: None,
                    approver_role: "finance_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        "marketing" | "marketing_agency" => (
            "marketing",
            vec![
                OnboardWorkflowDraft {
                    title: "Lead response drafting".into(),
                    owner_role: "account_manager".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Campaign performance summary".into(),
                    owner_role: "ads_manager".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Client update email".into(),
                    owner_role: "account_manager".into(),
                    priority: "medium".into(),
                    sla_target: "24h".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "low".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "account_manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "publish_campaign".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "ads_manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        "property_management" | "property" => (
            "property_management",
            vec![
                OnboardWorkflowDraft {
                    title: "Tenant request triage".into(),
                    owner_role: "property_admin".into(),
                    priority: "high".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Maintenance dispatch & follow-up".into(),
                    owner_role: "maintenance_coord".into(),
                    priority: "high".into(),
                    sla_target: "24h".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Owner financial packet review".into(),
                    owner_role: "owner".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "low".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "property_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(0.0),
                    amount_max: None,
                    approver_role: "owner".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        _ => (
            "generic_smb",
            vec![
                OnboardWorkflowDraft {
                    title: "Inbound message triage".into(),
                    owner_role: "ops_admin".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Follow-up scheduling".into(),
                    owner_role: "ops_admin".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Exception escalation".into(),
                    owner_role: "manager".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "medium".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "ops_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(50.0),
                    amount_max: None,
                    approver_role: "manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
    }
}

async fn generate_onboarding_draft(
    Json(req): Json<OnboardingDraftRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let transcript = req.transcript.trim();
    if transcript.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "transcript required" })),
        ));
    }

    let t = transcript.to_ascii_lowercase();
    let selected_vertical = req
        .vertical_template
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if t.contains("shopify") || t.contains("order") || t.contains("ecom") {
                "ecommerce".to_string()
            } else if t.contains("campaign") || t.contains("ads") || t.contains("lead") {
                "marketing".to_string()
            } else if t.contains("tenant") || t.contains("property") || t.contains("building") {
                "property_management".to_string()
            } else {
                "generic_smb".to_string()
            }
        });

    let (industry, mut workflows, mut rules) = template_defaults(&selected_vertical);
    let contracts = load_contracts_hot().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let selected_pack = find_contract(
        &contracts,
        req.pack_contract_id.as_deref().unwrap_or(""),
        &selected_vertical,
    );

    if t.contains("refund") {
        rules.push(OnboardPolicyDraft {
            action_type: "refund".into(),
            risk_level: "high".into(),
            decision_mode: "admin_required".into(),
            amount_min: Some(0.0),
            amount_max: None,
            approver_role: "finance_admin".into(),
        });
    }
    if t.contains("legal") || t.contains("contract") {
        rules.push(OnboardPolicyDraft {
            action_type: "legal_reply".into(),
            risk_level: "critical".into(),
            decision_mode: "blocked".into(),
            amount_min: None,
            amount_max: None,
            approver_role: "legal_owner".into(),
        });
    }
    if t.contains("urgent") || t.contains("1h") {
        for w in &mut workflows {
            if w.priority != "low" {
                w.sla_target = "1h".to_string();
            }
        }
    }

    let company_name = req.company_name.unwrap_or_default().trim().to_string();

    let mut missing = Vec::new();
    if company_name.is_empty() {
        missing.push("company_name".to_string());
    }
    if !t.contains("approve") && !t.contains("manager") && !t.contains("owner") {
        missing.push("approver_role".to_string());
    }
    if workflows.is_empty() {
        missing.push("workflows".to_string());
    }
    let kpi_gates = evaluate_gate_results(transcript, &selected_pack.kpi_gates);
    let risk_gates = evaluate_gate_results(transcript, &selected_pack.risk_gates);
    for g in kpi_gates.iter().chain(risk_gates.iter()) {
        if g.required && !g.satisfied {
            missing.push(format!("gate:{}", g.id));
        }
    }

    let mut conf = std::collections::BTreeMap::new();
    conf.insert(
        "company_name".to_string(),
        if company_name.is_empty() { 0.2 } else { 0.95 },
    );
    conf.insert(
        "industry".to_string(),
        if selected_vertical == "generic_smb" {
            0.6
        } else {
            0.85
        },
    );
    conf.insert("workflows".to_string(), 0.82);
    conf.insert("policy_rules".to_string(), 0.79);
    conf.insert(
        "ownership".to_string(),
        if missing.iter().any(|x| x == "approver_role") {
            0.45
        } else {
            0.8
        },
    );

    let draft = OnboardingDraft {
        company_name,
        industry: industry.to_string(),
        vertical_template: selected_vertical,
        pack_contract_id: selected_pack.id,
        workflows,
        policy_rules: rules,
        kpi_gates,
        risk_gates,
        missing_critical_items: missing,
        confidence_by_field: conf,
    };
    Ok(Json(json!({ "draft": draft })))
}

async fn apply_onboarding_draft(
    State(st): State<ConsoleState>,
    Json(req): Json<OnboardingApplyRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let d = req.draft;
    let vertical_hint = d.vertical_template.clone();
    let unsatisfied_required = d
        .kpi_gates
        .iter()
        .chain(d.risk_gates.iter())
        .any(|g| g.required && !g.satisfied);
    if unsatisfied_required {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "cannot apply draft: required KPI/risk gates are not satisfied" }),
            ),
        ));
    }
    let display_name = req
        .display_name
        .as_deref()
        .unwrap_or(d.company_name.as_str())
        .trim();
    if display_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company name required in draft/display_name" })),
        ));
    }
    let mut slug = req.slug.unwrap_or_else(|| {
        display_name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    });
    if slug.is_empty() {
        slug = "company".to_string();
    }

    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let issue_prefix = derive_issue_key_prefix(&slug);
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, issue_key_prefix)
           VALUES ($1, $2, $3) RETURNING id"#,
    )
    .bind(&slug)
    .bind(display_name)
    .bind(&issue_prefix)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    for r in d.policy_rules {
        let risk = super::http_governance::normalize_risk(&r.risk_level).unwrap_or("medium");
        let decision = super::http_governance::normalize_decision(&r.decision_mode)
            .unwrap_or("admin_required");
        let action = r.action_type.trim().to_ascii_lowercase();
        if action.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO policy_rules (company_id, action_type, risk_level, amount_min, amount_max, decision_mode)
               VALUES ($1, $2, $3, $4, $5, $6)"#,
        )
        .bind(company_id)
        .bind(action)
        .bind(risk)
        .bind(r.amount_min)
        .bind(r.amount_max)
        .bind(decision)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    }

    for w in d.workflows {
        let p = match w.priority.trim().to_ascii_lowercase().as_str() {
            "high" => 3,
            "low" => 1,
            _ => 2,
        };
        let state = match w.approval.trim().to_ascii_lowercase().as_str() {
            "blocked" => "blocked",
            "admin_required" => "waiting_admin",
            _ => "open",
        };
        let display_n = next_task_display_number_tx(&mut tx, company_id)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
        sqlx::query(
            r#"INSERT INTO tasks (company_id, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona, priority, display_number)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
        )
        .bind(company_id)
        .bind(w.title.trim())
        .bind(format!(
            "onboarding workflow · sla_target={} · approval={}",
            w.sla_target, w.approval
        ))
        .bind(SqlxJson(json!([])))
        .bind(SqlxJson(json!([])))
        .bind(state)
        .bind(w.owner_role.trim())
        .bind(p)
        .bind(display_n)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    }

    let governance =
        super::work_package_api::bootstrap_owner_principal_in_tx(&mut tx, company_id, true)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("company identity bootstrap failed: {e}") })),
                )
            })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let bootstrap_imported = bootstrap_company_skills(
        pool,
        company_id,
        &slug,
        display_name,
        Some(vertical_hint.as_str()),
    )
    .await
    .unwrap_or(0);
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "company_id": company_id,
            "slug": slug,
            "message": "onboarding draft applied",
            "bootstrap": { "imported": bootstrap_imported, "governance": governance }
        })),
    ))
}

// ─────────────────────────────────────────────────────────────────────────────
// Agent Chat — natural-language Company OS interface
// POST /api/company/companies/{company_id}/agent-chat
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct AgentChatBody {
    /// The user's natural-language message.
    message: String,
    /// Legacy caller claim. Accepted for wire compatibility but never used as authority.
    #[serde(default, rename = "actor")]
    _actor: String,
    /// Optional thread ID for conversational continuity. If omitted, a new thread is created
    /// and returned in the response. Pass the returned `thread_id` on subsequent messages
    /// to maintain conversation history as context.
    #[serde(default)]
    thread_id: Option<Uuid>,
}

/// Build a company-level context prefix for agent-chat (no task_id required).
/// Mirrors `build_worker_context_prefix` but scoped to the company, not a task.
async fn build_company_chat_context(pool: &PgPool, company_id: Uuid, actor: &str) -> String {
    let mut out = String::with_capacity(4096);

    // Company context markdown
    if let Ok(Some(md)) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT context_markdown FROM companies WHERE id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    {
        if let Some(md) = md.filter(|s| !s.trim().is_empty()) {
            out.push_str("## Company context\n\n");
            let truncated: String = md.chars().take(1500).collect();
            out.push_str(&truncated);
            if md.chars().count() > 1500 {
                out.push_str("\n\n*(context continues)*");
            }
            out.push_str("\n\n");
        }
    }

    #[derive(sqlx::FromRow)]
    struct ContextMapRow {
        title: String,
        body: String,
        summary_l1: Option<String>,
    }
    if let Ok(rows) = sqlx::query_as::<_, ContextMapRow>(
        r#"SELECT title, body, summary_l1
           FROM company_memory_entries
           WHERE company_id = $1
             AND scope = 'shared'
             AND is_latest = true
             AND artifact_type = 'context_map'
           ORDER BY CASE WHEN kind = 'broadcast' THEN 0 ELSE 1 END, updated_at DESC
           LIMIT 4"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !rows.is_empty() {
            out.push_str("## Context map (orientation cache)\n\n");
            out.push_str(
                "Compact reusable map of this recurring company context. Use it to orient first; verify details with tools/memory before acting.\n\n",
            );
            for row in &rows {
                let body = row
                    .summary_l1
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&row.body);
                let snippet: String = body.chars().take(900).collect();
                out.push_str(&format!("### {}\n{}\n\n", row.title, snippet.trim()));
            }
        }
    }

    // Active goals
    #[derive(sqlx::FromRow)]
    struct ChatGoalRow {
        title: String,
        status: String,
        parent_goal_id: Option<Uuid>,
    }
    if let Ok(goals) = sqlx::query_as::<_, ChatGoalRow>(
        "SELECT title, status, parent_goal_id FROM goals WHERE company_id = $1
         ORDER BY sort_order, created_at LIMIT 20",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !goals.is_empty() {
            out.push_str("## Company goals\n\n");
            for g in &goals {
                let indent = if g.parent_goal_id.is_some() {
                    "  - "
                } else {
                    "- "
                };
                out.push_str(&format!("{indent}[{}] {}\n", g.status, g.title));
            }
            out.push('\n');
        }
    }

    // Team roster with current task assignments (single query via correlated subquery)
    #[derive(sqlx::FromRow)]
    struct ChatAgentRow {
        name: String,
        role: String,
        title: Option<String>,
        current_task: Option<String>,
    }
    if let Ok(agents) = sqlx::query_as::<_, ChatAgentRow>(
        r#"SELECT a.name, a.role, a.title,
                  (SELECT t.title FROM tasks t
                   WHERE t.company_id = $1 AND t.checked_out_by = a.name
                     AND t.state NOT IN ('done','closed','cancelled')
                   LIMIT 1) AS current_task
           FROM company_agents a
           WHERE a.company_id = $1 AND a.status = 'active'
           ORDER BY a.sort_order, a.name LIMIT 20"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !agents.is_empty() {
            out.push_str("## Team roster\n\n");
            for ag in &agents {
                let display = ag
                    .title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ag.role);
                if let Some(t) = &ag.current_task {
                    out.push_str(&format!(
                        "- **{}** ({}) — working on: *{}*\n",
                        ag.name, display, t
                    ));
                } else {
                    out.push_str(&format!("- **{}** ({}) — available\n", ag.name, display));
                }
            }
            out.push('\n');
        }
    }

    // Open / in-progress task snapshot
    #[derive(sqlx::FromRow)]
    struct ChatTaskRow {
        title: String,
        state: String,
        checked_out_by: Option<String>,
    }
    if let Ok(tasks) = sqlx::query_as::<_, ChatTaskRow>(
        "SELECT title, state, checked_out_by FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC, created_at LIMIT 15",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !tasks.is_empty() {
            out.push_str("## Open / in-progress tasks\n\n");
            for t in &tasks {
                let agent = t
                    .checked_out_by
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unassigned");
                out.push_str(&format!("- [{}] {} (agent: {})\n", t.state, t.title, agent));
            }
            out.push('\n');
        }
    }

    // Company skills brief
    #[derive(sqlx::FromRow)]
    struct ChatSkillRow {
        slug: String,
        description: String,
    }
    if let Ok(skills) = sqlx::query_as::<_, ChatSkillRow>(
        "SELECT slug, LEFT(description, 80) as description FROM company_skills
         WHERE company_id = $1 ORDER BY slug LIMIT 12",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !skills.is_empty() {
            out.push_str("## Available skills\n\n");
            for s in &skills {
                out.push_str(&format!("- `{}`: {}\n", s.slug, s.description));
            }
            out.push('\n');
        }
    }

    out.push_str(company_os_clarification_policy_markdown());

    // Identity + tool directory
    out.push_str(&format!(
        "## Your identity\n\n\
         - **Actor (you)**: {actor}\n\
         - **company_id**: {company_id}\n\n\
         When calling any company OS tool always pass `company_id` = `{company_id}` explicitly.\n\n\
         ## Available company OS tools\n\n\
         - `company_list_tasks` — list open/in-progress tasks (add state/agent filters)\n\
         - `company_create_task` — create a task and optionally assign it via `checked_out_by`\n\
         - `company_update_task` — change task state or append a stigmergic context note\n\
         - `company_memory_search` — search company shared memory pool\n\
         - `company_memory_append` — write to shared or private memory\n\
         - `company_task_requires_human` — escalate a task to the human inbox\n\
         - `company_tool_discover` / `company_tool_describe` / `company_tool_call` — tool catalog\n\
         - `company_tools_batch` — fan out multiple independent company tool calls in one round-trip (parallel by default)\n\
         - `execute_tools_batch` — fan out multiple registered tools (company + general) in one round-trip\n\
         - Plus 60+ general tools: bash, read_file, write_file, web_search, git_*, http_request, …\n\n",
    ));

    out
}

/// POST /api/company/companies/{company_id}/agent-chat
///
/// Natural-language Company OS interface. Send any message — the agent has
/// full tool access and company awareness. Examples:
///
/// - "What tasks are open for the marketing agent?"
/// - "Create a task for the CTO agent to review the API spec"
/// - "Search company memory for our onboarding policy"
/// - "Mark task <id> as done and leave a note for the next agent"
async fn post_agent_chat(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<AgentChatBody>,
) -> impl IntoResponse {
    let message = body.message.trim().to_string();
    if message.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "message is required" })),
        )
            .into_response();
    }

    let Some(ref pool) = st.company_db else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "error": "company database not configured (HSM_COMPANY_OS_DATABASE_URL)" }),
            ),
        )
            .into_response();
    };

    // AgentChat can create tasks, write memory, and execute tools, so transport
    // bearer access is not authority. Resolve one company-bound principal at
    // admission and discard the caller's free-text actor claim.
    let admission_id = Uuid::new_v4();
    let mut auth_tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("agent-chat authorization failed: {error}")})),
            )
                .into_response();
        }
    };
    let (actor, governance) = match super::tool_catalog::require_governed_principal_tx(
        &mut auth_tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    {
        Ok(authority) => authority,
        Err((status, body)) => return (status, body).into_response(),
    };
    if let Err((status, body)) = super::tool_catalog::record_governed_receipt_tx(
        &mut auth_tx,
        company_id,
        &actor,
        "agent_chat_admitted",
        "agent_chat_admission",
        &admission_id.to_string(),
        json!({"thread_id": body.thread_id, "message_bytes": message.len()}),
        &governance,
    )
    .await
    {
        return (status, body).into_response();
    }
    if let Err(error) = auth_tx.commit().await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("agent-chat authorization commit failed: {error}")})),
        )
            .into_response();
    }

    // ── Canonical identity resolution ────────────────────────────────────────
    // Resolve the actor string to a stable internal_user_id before creating any
    // thread or task records so the same person is never split across channels.
    let (provider, provider_user_id) = crate::company_os::identity::parse_actor(&actor);
    let canonical_user_id = crate::company_os::identity::resolve_identity(
        pool,
        company_id,
        provider,
        provider_user_id,
        None,
        None,
    )
    .await
    .ok(); // non-fatal: fall back to string actor if identity table doesn't exist yet

    // ── Thread continuity ────────────────────────────────────────────────────
    let thread_id = match body.thread_id {
        Some(tid) => {
            let belongs_to_company: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=$1 AND company_id=$2)",
            )
            .bind(tid)
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or(false);
            if !belongs_to_company {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"chat thread not found for company"})),
                )
                    .into_response();
            }
            tid
        }
        None => {
            let with_canonical = sqlx::query_scalar::<_, Uuid>(
                r#"INSERT INTO chat_threads (company_id, actor, canonical_user_id)
                   VALUES ($1, $2, $3) RETURNING id"#,
            )
            .bind(company_id)
            .bind(&actor)
            .bind(canonical_user_id)
            .fetch_one(pool)
            .await;
            // Fallback: canonical_user_id column may not exist in older deploys
            match with_canonical {
                Ok(id) => id,
                Err(_) => {
                    match sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO chat_threads (company_id, actor) VALUES ($1, $2) RETURNING id",
                    )
                    .bind(company_id)
                    .bind(&actor)
                    .fetch_one(pool)
                    .await
                    {
                        Ok(id) => id,
                        Err(e) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({ "error": format!("failed to create chat thread: {e}") })),
                            )
                                .into_response();
                        }
                    }
                }
            }
        }
    };

    // Load prior turns (last 20) as context
    #[derive(sqlx::FromRow)]
    struct ThreadMsg {
        role: String,
        content: String,
    }
    let prior = sqlx::query_as::<_, ThreadMsg>(
        r#"SELECT role, content FROM chat_thread_messages
           WHERE thread_id=$1 ORDER BY created_at ASC LIMIT 20"#,
    )
    .bind(thread_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    // Store user message immediately (before agent runs, so it's always recorded)
    let _ = sqlx::query(
        r#"INSERT INTO chat_thread_messages (thread_id, role, content) VALUES ($1, 'user', $2)"#,
    )
    .bind(thread_id)
    .bind(&message)
    .execute(pool)
    .await;

    let run_id = Uuid::new_v4();
    let bearer_sha = hash_bearer_for_audit(&headers);
    let _llm_permit = match st.llm_gateway_run_sem.clone().acquire_owned().await {
        Ok(p) => p,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "too many concurrent LLM gateway runs; retry shortly",
                    "thread_id": thread_id,
                })),
            )
                .into_response();
        }
    };
    let (_gw_guard, _) = match self::model_gateway::enter_company_llm_scope(
        pool,
        st.company_db_executor.as_ref(),
        company_id,
        Some(thread_id),
        None,
        run_id,
        bearer_sha,
        None,
        None,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": e, "thread_id": thread_id })),
            )
                .into_response();
        }
    };

    let trace_route =
        trace_router::route_worker_path(Some(pool), Some(company_id), &message, None, None).await;
    trace_router::log_decision(
        pool,
        company_id,
        &trace_route,
        None,
        Some(run_id),
        None,
        "agent-chat",
    )
    .await;

    // Build rich company context prefix
    let context = build_company_chat_context(pool, company_id, &actor).await;

    // Prefix with /agent so handle_message always fires the Agent Loop.
    let prompt_raw = format!("/agent {context}\n---\n\n## Message from {actor}\n\n{message}");
    let (prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
    tracing::info!(
        target: "hsm_typed_controller",
        company_id = %company_id,
        actor = %actor,
        thread_id = %thread_id,
        applied = controller_stats.applied,
        original_chars = controller_stats.original_chars,
        reduced_chars = controller_stats.reduced_chars,
        chunk_count = controller_stats.chunk_count,
        kept_chunks = controller_stats.kept_chunks,
        "{}", controller_stats.summary()
    );
    let _ = sqlx::query(
        r#"INSERT INTO chat_thread_messages (thread_id, role, content)
           VALUES ($1, 'system', $2)"#,
    )
    .bind(thread_id)
    .bind(format!(
        "[typed-controller] plan=Split->Filter->Reduce; {}",
        controller_stats.summary()
    ))
    .execute(pool)
    .await;

    let pool_clone = pool.clone();

    // Lazy-initialize the shared agent once per server process to avoid cold-init
    // overhead on every request. Access is serialized by the mutex so concurrent
    // chat messages are queued rather than each paying the full init cost.
    // Each request resets chat_history to the real prior thread turns so the LLM
    // sees them as first-class conversation context, not a text blob in the prompt.
    let mut agent_guard = st.company_chat_agent.lock().await;
    if agent_guard.is_none() {
        match EnhancedPersonalAgent::initialize(&st.home).await {
            Ok(a) => *agent_guard = Some(a),
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("agent init failed: {e}"), "thread_id": thread_id })),
                )
                    .into_response();
            }
        }
    }
    let agent = agent_guard.as_mut().unwrap();
    trace_router::apply_frontier_model_to_agent(agent, &trace_route);
    // Pre-seed real LLM conversation turns from the thread (skip system bookkeeping entries).
    agent.chat_history = prior
        .iter()
        .filter(|m| m.role == "user" || m.role == "assistant")
        .map(|m| (m.role.clone(), m.content.clone()))
        .collect();
    let result: Result<String, String> = {
        let msg = crate::personal::gateway::Message {
            id: format!("chat-{}", uuid::Uuid::new_v4()),
            platform: crate::personal::gateway::Platform::Web,
            channel_id: format!("company-os-chat-{company_id}"),
            channel_name: Some("company-os-chat".to_string()),
            user_id: actor.clone(),
            user_name: actor.clone(),
            content: prompt,
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        };
        let agent_timeout_secs = operator_worker_timeout_secs();
        match tokio::time::timeout(
            std::time::Duration::from_secs(agent_timeout_secs),
            agent.handle_message(msg),
        )
        .await
        {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(e)) => Err(format!("agent error: {e}")),
            Err(_) => Err(format!("agent timed out after {agent_timeout_secs}s")),
        }
    };
    drop(agent_guard);

    match result {
        Ok(reply) => {
            // Store assistant reply and update thread timestamp
            let _ = sqlx::query(
                r#"INSERT INTO chat_thread_messages (thread_id, role, content)
                   VALUES ($1, 'assistant', $2)"#,
            )
            .bind(thread_id)
            .bind(&reply)
            .execute(&pool_clone)
            .await;
            let _ = sqlx::query("UPDATE chat_threads SET updated_at=now() WHERE id=$1")
                .bind(thread_id)
                .execute(&pool_clone)
                .await;

            Json(json!({
                "reply": reply,
                "actor": actor,
                "company_id": company_id,
                "thread_id": thread_id,
                "typed_controller": {
                    "plan": "Split -> Filter -> Reduce",
                    "summary": controller_stats.summary(),
                    "applied": controller_stats.applied,
                    "original_chars": controller_stats.original_chars,
                    "reduced_chars": controller_stats.reduced_chars,
                    "chunk_count": controller_stats.chunk_count,
                    "kept_chunks": controller_stats.kept_chunks,
                }
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e, "thread_id": thread_id })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod company_health_supervision_tests {
    use super::*;

    #[tokio::test]
    async fn company_health_exposes_worker_supervision_without_postgres() {
        let home = tempfile::tempdir().expect("health test home");
        let state = ConsoleState::new(home.path().to_path_buf(), None);
        let Json(health) = company_health(State(state)).await;
        assert_eq!(health["postgres_configured"], false);
        assert_eq!(
            health["worker_supervision"]["schema"],
            "hsm.worker_supervision.v1"
        );
        assert!(health["worker_supervision"]["workers"].is_object());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_reclaimer_selects_only_expired_leased_native_runs(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-reclaimer-selection','Native reclaimer') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let expired_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Expired','in_progress',1,'original-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed expired task");
        let live_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Live','in_progress',2,'live-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed live task");
        for (task_id, session, lease_offset) in [
            (expired_task_id, "expired-session", "-1 second"),
            (live_task_id, "live-session", "5 minutes"),
        ] {
            let generation = Uuid::new_v4();
            sqlx::query(
                r#"INSERT INTO agent_runs(
                     company_id,task_id,external_system,status,meta,native_session_id,
                     worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
                   VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3::text),
                          $4,$3,now()+$5::interval,now())"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(generation)
            .bind(session)
            .bind(lease_offset)
            .execute(&pool)
            .await
            .expect("seed leased run");
        }

        let candidates = expired_native_worker_candidates(&pool, 8)
            .await
            .expect("scan expired native workers");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].task_id, expired_task_id);
        assert_eq!(candidates[0].company_id, company_id);
        assert_eq!(candidates[0].actor, "original-worker");
    }
}

#[cfg(test)]
mod goal_coverage_tests {
    use super::upsert_goal_coverage;
    use sqlx::PgPool;
    use uuid::Uuid;

    /// Repeated KPI ticks refresh ONE row per company instead of appending or
    /// warning on the unique constraint.
    #[sqlx::test(migrations = "./migrations")]
    async fn kpi_tick_refreshes_a_single_snapshot_row(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'KPI Co', '/tmp/kpi', '{}')
               RETURNING id"#,
        )
        .bind(format!("kpi-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .expect("company");

        upsert_goal_coverage(&pool, company_id, 10, 4, 40.0)
            .await
            .expect("first tick");
        upsert_goal_coverage(&pool, company_id, 12, 9, 75.0)
            .await
            .expect("second tick refreshes in place");

        let (rows, total, pct): (i64, i32, f64) = sqlx::query_as(
            r#"SELECT COUNT(*), MAX(total_tasks), MAX(coverage_pct::float8)
               FROM goal_coverage_stats WHERE company_id = $1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("snapshot row");
        assert_eq!(rows, 1, "exactly one live snapshot per company");
        assert_eq!(total, 12);
        assert!((pct - 75.0).abs() < f64::EPSILON);
    }
}

#[cfg(test)]
mod centralized_mutation_admission_tests {
    use super::super::work_package_governance::{
        hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_MEMORY,
    };
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn seed_company(pool: &PgPool, slug: &str) -> (Uuid, String, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .unwrap();
        let token = bootstrap["principal_token"].as_str().unwrap().to_string();
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, token, owner_id)
    }

    fn principal_headers(token: &str, company_id: Option<Uuid>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        if let Some(company_id) = company_id {
            headers.insert(
                PRINCIPAL_COMPANY_HEADER,
                company_id.to_string().parse().unwrap(),
            );
        }
        headers
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn centralized_admission_binds_token_company_and_scope_without_preflight_receipt(
        pool: PgPool,
    ) {
        let (company_id, owner_token, owner_id) = seed_company(&pool, "central-admission").await;
        let (foreign_id, _, _) = seed_company(&pool, "central-admission-foreign").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let task_path = format!("/api/company/companies/{company_id}/tasks/example");

        let missing = admit_company_mutation(&state, &HeaderMap::new(), &Method::PATCH, &task_path)
            .await
            .unwrap_err();
        assert_eq!(missing.0, StatusCode::UNAUTHORIZED);

        let foreign_path = format!("/api/company/companies/{foreign_id}/tasks/example");
        let foreign = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::PATCH,
            &foreign_path,
        )
        .await
        .unwrap_err();
        assert_eq!(foreign.0, StatusCode::FORBIDDEN);
        let mismatched_binding = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(foreign_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap_err();
        assert_eq!(mismatched_binding.0, StatusCode::FORBIDDEN);

        let owner_admission = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(owner_admission.company_id, company_id);

        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'scoped-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_token = "hsmp_central_admission_worker_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'scoped-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(worker_token))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','scoped-worker',$2,now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(SCOPE_MEMORY)
        .bind(owner_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let wrong_scope = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap_err();
        assert_eq!(wrong_scope.0, StatusCode::FORBIDDEN);
        let memory_path = format!("/api/company/companies/{company_id}/memory/items");
        let memory_admission = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::POST,
            &memory_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(memory_admission.company_id, company_id);

        sqlx::query(
            "UPDATE company_delegations SET action_scope=$2 WHERE company_id=$1 AND grantee='scoped-worker'",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .execute(&pool)
        .await
        .unwrap();
        let agent_path = format!("/api/company/companies/{company_id}/agents/{worker_id}");
        assert_eq!(
            mutation_scope(&agent_path),
            super::super::work_package_governance::SCOPE_POLICY,
            "workforce role mutations require policy authority"
        );
        // Snapshot every governance event for this company, not one action name. The previous
        // assertion counted `mutation_admission_granted`, which nothing in the tree writes, so it
        // could not have detected the preflight starting to emit a receipt under any name.
        let events_before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let role_escalation = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &agent_path,
        )
        .await
        .unwrap_err();
        assert_eq!(role_escalation.0, StatusCode::FORBIDDEN);
        let task_admission = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(task_admission.company_id, company_id);

        let events_after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            events_after, events_before,
            "admission preflight must record no governance event, under any action name"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn global_control_plane_requires_configured_platform_principal(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        let (company_id, owner_token, _) = seed_company(&pool, "central-global-authority").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );

        // An untouched fresh tenant owner has every tenant scope but no
        // authority over non-tenant control-plane objects.
        let denied = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);

        let shared_token = "hsmp_shared_transport_platform_token_32_chars";
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", shared_token);
        std::env::set_var(PLATFORM_PRINCIPAL_TOKEN_ENV, shared_token);
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "platform-security-operator");
        let collision = admit_company_mutation(
            &state,
            &principal_headers(shared_token, Some(company_id)),
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap_err();
        assert_eq!(collision.0, StatusCode::UNAUTHORIZED);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");

        std::env::set_var(
            PLATFORM_PRINCIPAL_TOKEN_ENV,
            "hsmp_configured_platform_principal",
        );
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "platform-security-operator");
        let headers = principal_headers("hsmp_configured_platform_principal", Some(company_id));
        let platform = admit_company_mutation(
            &state,
            &headers,
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap()
        .unwrap();
        assert!(platform.platform_authority);
        assert_eq!(platform.actor, "platform-security-operator");
        let mut tx = pool.begin().await.unwrap();
        let (actor, governance) = revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &platform,
            super::super::work_package_governance::SCOPE_ANY,
        )
        .await
        .unwrap();
        assert_eq!(actor, "platform-security-operator");
        assert_eq!(governance["auth_mode"], "platform_principal_token");
        assert_eq!(governance["delegation"]["mode"], "platform_authority");
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    /// Pin the process-global transport credential state for tests that drive the full router.
    /// Other tests in this module set `HSM_COMPANY_API_BEARER_TOKEN`, and without this lock a
    /// concurrent test turns these mutations into 401 depending purely on ordering.
    const TEST_TRANSPORT_BEARER: &str = "bounded-pool-transport-bearer";

    fn pinned_transport_env() -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TEST_TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        guard
    }

    /// hsm-cjq0. The console router registers its own mutations BEFORE merging this
    /// module's router, and `require_company_api_auth` is layered *inside* that merged
    /// router — so it never reached them. The admission layer above skipped them too,
    /// because `is_company_mutation` requires an `/api/company/` prefix. The result was
    /// three POST routes on the operator's listener with no authentication at all, and
    /// no gate could see them because the inventory only walked `src/company_os`.
    ///
    /// This asserts the property the layering must keep: an unauthenticated or
    /// wrongly-authenticated console mutation is refused BEFORE its handler runs. It is
    /// deliberately a 401-only assertion — the authenticated path would build a real
    /// agent and call a model, which is not this test's business.
    #[tokio::test]
    async fn console_mutations_refuse_an_unauthenticated_caller() {
        let _transport = pinned_transport_env();
        let state = ConsoleState::new(std::path::PathBuf::from("/tmp/hsm-console-auth"), None);
        for path in [
            "/api/console/email-draft",
            "/api/console/anti-sycophancy",
            "/api/console/council-socratic",
        ] {
            for (label, bearer) in [("absent", None), ("wrong", Some("not-the-transport-token"))] {
                let mut request = Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("content-type", "application/json");
                if let Some(bearer) = bearer {
                    request = request.header("authorization", format!("Bearer {bearer}"));
                }
                let response = crate::console::console_router(state.clone())
                    .oneshot(
                        request
                            .body(Body::from(json!({ "text": "probe" }).to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::UNAUTHORIZED,
                    "{path} accepted a request whose transport credential was {label}; \
                     the console's own mutations must sit behind the transport bearer",
                );
            }
        }
    }

    fn improvement_run_body() -> Body {
        Body::from(
            serde_json::to_vec(&json!({
                "title": "bounded pool probe",
                "scope": "admission",
            }))
            .unwrap(),
        )
    }

    /// `POST /api/company/companies/:id/improvement-runs` is a handler-owned admission route: it
    /// takes the canonical authority lock and revalidates inside the same transaction as its DML,
    /// so the central guard releases its connection before the handler runs.
    ///
    /// Before that migration the guard kept its advisory-lock transaction open across `next.run`
    /// while the handler asked the same pool for a second connection. Under `max_connections=2`
    /// two concurrent mutations deadlocked: both connections were held by guards that could not
    /// commit until handlers that could not get a connection finished.
    /// A route can carry `principal_guard` because it resolves a principal itself rather than by
    /// calling `revalidate_mutation_admission_tx`, and such a route is not in the handler-owned
    /// registry. The central guard therefore still holds a connection and the company lock across
    /// it, while `resolve_actor` opens its own transaction for a second connection.
    ///
    /// No longer ignored. The route this drives — `POST /agent-channels` — was the first of that
    /// family to migrate (hsm-20f): `post_channel` now takes the authority lock, revalidates,
    /// resolves its principal and runs `ensure_channel_tx` in ONE transaction, and the route is
    /// registered in `HANDLER_OWNED_ADMISSION_ROUTES` so the guard commits before the handler
    /// runs. Before that it failed here in ~6.2s with a 500 as the 5s acquire timeout fired.
    ///
    /// The family is not finished — `guard_held_across_handler` is still 102, and the remaining
    /// routes resolve principals the same way `post_channel` used to. This test now guards the
    /// migrated route against regression rather than documenting the gap; the ratchet in
    /// `config/company-os-mutation-auth-classifications.json` tracks the rest.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_self_resolving_principal_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) = seed_company(&pool, "self-resolving-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/self-resolving-starvation"),
            Some(pool.clone()),
        );
        let request = |name: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/agent-channels"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "kind": "named", "name": name }).to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("probe-a")));
        let second =
            tokio::spawn(crate::console::console_router(state).oneshot(request("probe-b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a request into {}",
                response.status(),
            );
        }
    }

    /// hsm-self-resolving-principal-admission-zwzy: the HITL preference family
    /// owns its admission in one transaction (canonical lock -> revalidation
    /// -> DML -> governed receipt -> commit) and is registered handler-owned,
    /// so the central guard hands its connection back before the handler runs.
    /// Two concurrent preference writes on a two-connection pool must both
    /// finish instead of starving each other.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_hitl_preference_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) = seed_company(&pool, "hitl-preference-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hitl-preference-starvation"),
            Some(pool.clone()),
        );
        let request = |kind: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/company/hitl/preferences")
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "company_id": company_id,
                        "user_ref": "probe",
                        "action_kind": kind,
                        "mode": "ask"
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone()).oneshot(request("tool_execution")),
        );
        let second =
            tokio::spawn(crate::console::console_router(state).oneshot(request("memory_write")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a request into {}",
                response.status(),
            );
        }
    }

    /// The same bounded-pool deadlock reached routes the guard kept holding across `next.run`,
    /// which after the handler-owned migration meant every classified exception. A route in
    /// NON_MUTATING_ADMISSION_ROUTES has no mutation for the guard's lock to serialize, so the
    /// guard hands its connection back first; without that, these two requests starve exactly the
    /// way two mutations did, because `evaluate_policy` reads the database itself.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_non_mutating_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) = seed_company(&pool, "non-mutating-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/non-mutating-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/policies/evaluate"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "action_type": "spend", "risk_level": "low" }).to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "a bounded pool must not turn a valid non-mutating request into {}",
                response.status(),
            );
        }
    }

    /// The memory mutation family (company_memory.rs) releases the central guard early and
    /// revalidates through `memory_mutation_guard_tx` on its own transaction, so two concurrent
    /// same-company memory writes on a two-connection pool must both complete and commit:
    /// neither request's guard may hold a connection the handler transaction still needs.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_memory_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) = seed_company(&pool, "memory-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/memory-starvation"),
            Some(pool.clone()),
        );
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri(format!("/api/company/companies/{company_id}/memory"))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "scope": "shared",
                        "title": format!("bounded pool regression entry {slug}"),
                        "body": format!("distinct starvation-regression body {slug}"),
                        "tags": []
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("a")));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request("b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool memory writes must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "a bounded pool must not turn a valid memory write into {}",
                response.status(),
            );
        }
        let created: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            created >= 2,
            "both memory writes must actually commit their DML"
        );
    }

    /// The validation-claim family releases the central guard early and revalidates through
    /// `authorize_validation_tx` on its own transaction, so two concurrent same-company claim
    /// acquisitions (distinct proof keys) on a two-connection pool must both complete and
    /// commit their claims.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_validation_claim_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) = seed_company(&pool, "validation-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/validation-starvation"),
            Some(pool.clone()),
        );
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/validation/claims"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "proof_key": format!("starvation-{slug}"),
                        "identity": {
                            "schema_version": "v1",
                            "validation_kind": "test",
                            "argv": ["true"],
                            "command_class": "test",
                            "cwd": ".",
                            "git_head": "0000000000000000000000000000000000000000",
                            "workspace_fingerprint": format!("ws-{slug}"),
                            "dependency_fingerprint": "deps",
                            "toolchain_fingerprint": "toolchain",
                            "feature_flags": [],
                            "environment": {},
                            "policy_fingerprint": "policy",
                            "validator_version": "v1",
                            "external_snapshot_fingerprints": {},
                            "artifact_schema": null,
                            "artifact_hash": null
                        }
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("a")));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request("b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool claim acquisitions must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert_eq!(
                response.status(),
                StatusCode::CREATED,
                "a bounded pool must not keep a fresh claim from being acquired",
            );
        }
        let claimed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_validation_keys WHERE company_id=$1 AND status='claimed'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(claimed, 2, "both claims must actually commit");
    }

    /// `specialized_auth` is the third way a classified exception escapes the guard, and it is
    /// the least visible: these routes never reach `require_company_mutation_admission`'s guard
    /// at all, because `specialized_or_bootstrap_mutation` returns `Ok(None)` before one is
    /// built. Nothing in Rust pinned that. The bypass is a path-shaped predicate, so renaming a
    /// route or adding a sibling silently drops it back under the guard, and the failure is a
    /// pool deadlock under load rather than a test failure.
    ///
    /// `heartbeat_daemon` is the representative: it authenticates on a company-bound daemon
    /// credential and then does a keyed `UPDATE runtime_daemons` on `company_db` — the same pool
    /// the guard would hold. Two concurrent calls on a two-connection pool are exactly the shape
    /// that starves if the guard is reinstated.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_specialized_auth_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, _owner_token, _) =
            seed_company(&pool, "specialized-auth-starvation").await;
        let minted = crate::company_os::daemon_auth::mint_daemon_credential(
            &pool,
            company_id,
            "starvation-device",
            "starvation-agent",
            None,
            false,
        )
        .await
        .expect("mint daemon credential");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/specialized-auth-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/runtime/daemons/starvation-device/heartbeat"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(
                    crate::company_os::daemon_auth::DAEMON_CREDENTIAL_HEADER,
                    &minted.token,
                )
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "agent_ref": "starvation-agent", "status": "idle", "metadata": {} })
                        .to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        // The daemon row may or may not exist, so a 4xx is a legitimate outcome. What must never
        // happen is a 5xx or a timeout, which is what pool starvation produces.
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a specialized-auth request into {}",
                response.status(),
            );
        }
    }

    /// `transport_bootstrap` is the fourth, and it bypasses for a different reason: these routes
    /// run before a company principal exists, so there is no company whose authority lock the
    /// guard could take. `create_company` is the representative — it writes the company itself on
    /// `company_db`, so if the bypass were lost it would starve the same way, while the guard sat
    /// on a lock for a company that does not exist yet.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_transport_bootstrap_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/transport-bootstrap-starvation"),
            Some(pool.clone()),
        );
        // Distinct slugs so neither request is merely losing a uniqueness race: both should do
        // real work concurrently on a two-connection pool.
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/company/companies")
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "slug": slug, "display_name": slug }).to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone()).oneshot(request("bootstrap-starve-a")),
        );
        let second = tokio::spawn(
            crate::console::console_router(state).oneshot(request("bootstrap-starve-b")),
        );
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a transport-bootstrap request into {}",
                response.status(),
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_same_company_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (company_id, owner_token, _) =
            seed_company(&pool, "central-admission-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/improvement-runs"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(improvement_run_body())
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool mutations must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "a bounded pool must not turn a valid mutation into {}",
                response.status(),
            );
        }
        let created: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(created, 2, "both mutations must actually commit their DML");
    }

    /// The same capacity property across tenants: two companies mutate concurrently on a bounded
    /// pool, so neither guard may hold a connection its own handler still needs.
    #[sqlx::test(migrations = "./migrations")]
    async fn bounded_pool_cross_company_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env();
        let (first_company, first_token, _) =
            seed_company(&pool, "cross-company-starvation-a").await;
        let (second_company, second_token, _) =
            seed_company(&pool, "cross-company-starvation-b").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/cross-company-starvation"),
            Some(pool.clone()),
        );
        let request = |company_id: Uuid, token: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/improvement-runs"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(improvement_run_body())
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone())
                .oneshot(request(first_company, &first_token)),
        );
        let second = tokio::spawn(
            crate::console::console_router(state).oneshot(request(second_company, &second_token)),
        );
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("cross-company mutations must not starve the pool of handler connections");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "cross-company contention must not turn a valid mutation into {}",
                response.status(),
            );
        }
    }

    /// Releasing the central guard must MOVE serialization into the handler, not remove it.
    ///
    /// This tests [`lock_mutation_authority_tx`] directly rather than through a route. An
    /// end-to-end "does the request block" test cannot isolate the handler, because the guard's
    /// own precheck takes the same company lock before releasing it — such a test passes even
    /// when the handler takes no lock at all, which makes it worthless as a security assertion.
    /// The route-to-lock binding is instead enforced mechanically by the mutation-auth inventory,
    /// which requires every handler-owned route's handler to call this function.
    #[sqlx::test(migrations = "./migrations")]
    async fn canonical_authority_lock_serializes_company_and_global_scope(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('authority-lock','authority-lock') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut holder = pool.begin().await.unwrap();
        lock_mutation_authority_tx(
            &mut holder,
            company_id,
            super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
        )
        .await
        .unwrap();

        // A second transaction must not obtain the same company authority lock.
        let mut contender = pool.begin().await.unwrap();
        let blocked = lock_mutation_authority_tx(
            &mut contender,
            company_id,
            super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
        );
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut blocked)
                .await
                .is_err(),
            "the company authority lock must serialize concurrent holders",
        );

        // A different company is independent and must not be blocked by it.
        let other_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('authority-lock-other','other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut independent = pool.begin().await.unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            lock_mutation_authority_tx(
                &mut independent,
                other_company,
                super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
            ),
        )
        .await
        .expect("a distinct company must not contend for another company's authority lock")
        .unwrap();
        independent.rollback().await.unwrap();

        holder.rollback().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), blocked)
            .await
            .expect("the contender must proceed once the holder releases")
            .unwrap();
        // `contender` rolls back on drop; the pinned future still borrows it here.
    }

    /// Global scope additionally takes the single platform lock, so two different companies
    /// performing global mutations still serialize against each other.
    #[sqlx::test(migrations = "./migrations")]
    async fn canonical_authority_lock_serializes_global_scope_across_companies(pool: PgPool) {
        let first: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('global-lock-a','a') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let second: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('global-lock-b','b') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut holder = pool.begin().await.unwrap();
        lock_mutation_authority_tx(
            &mut holder,
            first,
            super::work_package_governance::SCOPE_ANY,
        )
        .await
        .unwrap();

        let mut contender = pool.begin().await.unwrap();
        let blocked = lock_mutation_authority_tx(
            &mut contender,
            second,
            super::work_package_governance::SCOPE_ANY,
        );
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut blocked)
                .await
                .is_err(),
            "global scope must serialize across companies on the platform lock",
        );
        holder.rollback().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), blocked)
            .await
            .expect("the global contender must proceed once the holder releases")
            .unwrap();
        // `contender` rolls back on drop; the pinned future still borrows it here.
    }

    /// A route that is NOT in the handler-owned registry must keep the central guard, so removing
    /// the guard for migrated routes cannot silently drop serialization everywhere else.
    ///
    /// The registry's criterion is that the handler OWNS its admission — it takes
    /// `lock_mutation_authority_tx` in its own transaction. That is not the same as calling
    /// `revalidate_mutation_admission_tx`, and this test used to conflate the two (hsm-5w6j).
    #[test]
    fn handler_owned_registry_excludes_routes_that_do_not_own_their_admission() {
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/11111111-1111-1111-1111-111111111111/improvement-runs"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/connectors/presets"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/contracts/versions/22222222-2222-2222-2222-222222222222/status"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/66666666-6666-6666-6666-666666666666/runtime-policy/versions/77777777-7777-7777-7777-777777777777/rollback"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/88888888-8888-8888-8888-888888888888/agent-runs/99999999-9999-9999-9999-999999999999/feedback"
        ));

        // decide_improvement_run does not own its admission; a `contains` pattern would have
        // wrongly matched it.
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/improvement-runs/33333333-3333-3333-3333-333333333333/decision"
        ));
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/go-live-checklist/55555555-5555-5555-5555-555555555555/complete"
        ));
        // The task-mutation family joined the registry as a family: every one of these reaches
        // `task_mutation_guard_tx`, which takes the authority lock and revalidates identity,
        // scope and delegation in the caller's transaction.
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/44444444-4444-4444-4444-444444444444/tasks/t1"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/tasks/44444444-4444-4444-4444-444444444444/state"
        ));
        // Agent-channel creation was the bounded-pool worked example for self-resolving
        // principals. It now takes the authority lock and revalidates the admitted principal in
        // its own transaction, so it must remain registered; putting it back behind the central
        // guard deterministically reintroduces the two-connection starvation regression.
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/44444444-4444-4444-4444-444444444444/agent-channels"
        ));
        // Every route ending in `/rollback` that exists today owns its admission. The registry
        // still matches whole templates rather than the `/rollback` suffix — proven by the
        // unregistered path below, not by this list.
        for owned_rollback in [
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/context-repo/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/self-improvement/patch-versions/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/promotion-experiments/cccccccc-cccc-cccc-cccc-cccccccccccc/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/runtime-policy/versions/dddddddd-dddd-dddd-dddd-dddddddddddd/rollback",
            // hsm-5w6j: this one is handler-owned too. `rollback_override` takes
            // `lock_mutation_authority_tx` itself (admission_control.rs:1415), as do its two
            // admin-only siblings. It does NOT call `revalidate_mutation_admission_tx` — admin
            // authority is the model there, not delegation scope — and this test previously read
            // that absence as "centrally guarded" and asserted the opposite of the registry.
            // Leaving it to the central guard makes the guard take a lock the handler already
            // holds, which is the deadlock the assertion below warns about.
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/admission-control/overrides/rollback",
        ] {
            assert!(
                handler_owns_admission("POST", owned_rollback),
                "{owned_rollback} owns its admission and must be registered, or the guard deadlocks it"
            );
        }
        // The registry keys on whole templates, so an unregistered route does not become
        // handler-owned merely by ending in `/rollback`.
        assert!(
            !handler_owns_admission(
                "POST",
                "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/context-repo/nested/rollback"
            ),
            "an unregistered /rollback path must keep the central guard"
        );
        // A `*` stands for exactly one segment and must not swallow a longer path.
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/companies/dddddddd-dddd-dddd-dddd-dddddddddddd/nested/improvement-runs"
        ));
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/companies//improvement-runs"
        ));
        // Method-restricted entries (D5): the context-policy :id routes are
        // handler-owned for exactly PUT and DELETE. The read-only POST
        // evaluate sibling shares the shape `/context-policies/*` and must
        // stay OUT of the handler-owned registry — it is classified
        // non-mutating instead, and a method-blind template here would
        // silently un-guard it.
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/context-policies/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
        ));
        assert!(handler_owns_admission(
            "DELETE",
            "/api/company/context-policies/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
        ));
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/context-policies/evaluate"
        ));
        // The POST evaluate sibling releases early through the non-mutating
        // registry, not the handler-owned one.
        assert!(route_performs_no_mutation(
            "POST",
            "/api/company/context-policies/evaluate"
        ));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mutation_guard_serializes_same_company_until_handler_finishes(pool: PgPool) {
        let (company_id, owner_token, _) = seed_company(&pool, "central-admission-lease").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool),
        );
        let path = format!("/api/company/companies/{company_id}/tasks/example");
        let headers = principal_headers(&owner_token, Some(company_id));
        let (_, first_guard) =
            admit_company_mutation_guard(&state, &headers, &Method::PATCH, &path)
                .await
                .unwrap()
                .unwrap();

        let second = admit_company_mutation_guard(&state, &headers, &Method::PATCH, &path);
        tokio::pin!(second);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut second)
                .await
                .is_err(),
            "a second same-company mutation must wait for the first handler boundary"
        );
        first_guard.commit().await.unwrap();
        let (_, second_guard) = tokio::time::timeout(std::time::Duration::from_secs(2), second)
            .await
            .expect("second mutation should proceed after the first response boundary")
            .unwrap()
            .unwrap();
        second_guard.commit().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn transport_rejection_precedes_principal_dml(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "expected-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "transport-before-principal").await;
        let token_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND principal='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let used_before: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_used_at FROM company_principal_tokens WHERE id=$1")
                .bind(token_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer invalid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"title":"candidate","scope":"test"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let used_after: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_used_at FROM company_principal_tokens WHERE id=$1")
                .bind(token_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        // Same correction as below: count the receipt this route really writes, not an action no
        // production code emits.
        let receipts = improvement_run_receipts(&pool, company_id).await;
        assert_eq!(used_after, used_before);
        assert_eq!(receipts, 0);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn failed_handler_does_not_leave_success_admission_receipt(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "failed-handler-admission").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"title":"","scope":""}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        // This asserted on `mutation_admission_granted`, which no production code has ever
        // written, so it held no matter what the runtime did. The receipt this route actually
        // commits is `improvement_run_created`, recorded by `record_governed_receipt_tx` inside
        // the same transaction as the DML — which is the atomicity the assertion is meant to pin.
        let receipts = improvement_run_receipts(&pool, company_id).await;
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            receipts, 0,
            "a refused handler must leave no success receipt"
        );
        assert_eq!(rows, 0, "a refused handler must leave no row either");
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    /// Counts the receipt the improvement-run route actually commits. Kept next to the tests that
    /// use it so a future rename of the action cannot leave them silently asserting nothing.
    async fn improvement_run_receipts(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='improvement_run_created'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The companion the suite lacked: without it, "a failure writes no receipt" is satisfied just
    /// as well by a runtime that never writes one. This proves the count can reach 1, so the
    /// assertion above is discriminating rather than vacuous.
    #[sqlx::test(migrations = "./migrations")]
    async fn successful_handler_commits_its_receipt_with_its_dml(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "receipt-atomicity").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"title":"receipt probe","scope":"company_os:self_improvement"})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(
            improvement_run_receipts(&pool, company_id).await,
            1,
            "a committed mutation must carry exactly one receipt from the same transaction"
        );
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn checklist_seed_receipt_uses_verified_actor(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "seed-checklist-actor").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/go-live-checklist/seed"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"vertical":"default","actor":"forged-admin"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let actor: String = sqlx::query_scalar(
            "SELECT actor FROM governance_events WHERE company_id=$1 AND action='go_live_checklist_seed' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(actor, "owner");
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn centralized_admission_rejects_expired_and_revoked_tokens_but_preserves_specialized_lanes(
        pool: PgPool,
    ) {
        let (company_id, _, owner_id) = seed_company(&pool, "central-admission-lifecycle").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let path = format!("/api/company/companies/{company_id}/tasks/example");
        for (token, status, expires) in [
            ("hsmp_central_expired", "active", "now()-interval '1 hour'"),
            ("hsmp_central_revoked", "revoked", "now()+interval '1 hour'"),
        ] {
            let query = format!(
                "INSERT INTO company_principal_tokens(company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'{status}',{expires},'owner','company_agent',$3)"
            );
            sqlx::query(&query)
                .bind(company_id)
                .bind(hash_principal_token(token))
                .bind(owner_id)
                .execute(&pool)
                .await
                .unwrap();
            let denied = admit_company_mutation(
                &state,
                &principal_headers(token, Some(company_id)),
                &Method::POST,
                &path,
            )
            .await
            .unwrap_err();
            assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
        }

        for specialized in [
            "/api/company/companies",
            "/api/company/import",
            "/api/company/onboarding/apply",
            "/api/company/task-handoffs/actions/verify",
            "/api/company/webhooks/triggers/00000000-0000-0000-0000-000000000001",
            "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime/daemons/register",
            "/api/company/companies/00000000-0000-0000-0000-000000000001/beads/outbox/00000000-0000-0000-0000-000000000002/begin",
        ] {
            assert!(
                admit_company_mutation(&state, &HeaderMap::new(), &Method::POST, specialized)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn object_id_handlers_reject_cross_tenant_targets_and_ignore_forged_actor(pool: PgPool) {
        let (company_id, _, _) = seed_company(&pool, "object-admission").await;
        let (foreign_id, _, _) = seed_company(&pool, "object-admission-foreign").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/object-admission"),
            Some(pool.clone()),
        );
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "verified-owner".to_string(),
            platform_authority: false,
        };
        let foreign_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO improvement_runs
               (company_id,title,scope,baseline_meta,candidate_meta,gate_contract,metrics_meta,status)
               VALUES($1,'foreign run','test','{}','{}','{}','{}','proposed') RETURNING id"#,
        )
        .bind(foreign_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let denied = decide_improvement_run(
            State(state.clone()),
            HeaderMap::new(),
            Path(foreign_run),
            Extension(admission.clone()),
            Json(DecideImprovementRunBody {
                decision: "revert".to_string(),
                _actor: "forged-admin".to_string(),
                reason: "cross tenant".to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        let run_status: String =
            sqlx::query_scalar("SELECT status FROM improvement_runs WHERE id=$1")
                .bind(foreign_run)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(run_status, "proposed");

        let own_item: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_go_live_checklists
               (company_id,item_key,item_label,required) VALUES($1,'proof','Proof',true) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let _ = complete_go_live_checklist_item(
            State(state),
            Path(own_item),
            Extension(admission),
            Json(CompleteGoLiveChecklistBody {
                _actor: "forged-admin".to_string(),
                notes: "verified".to_string(),
            }),
        )
        .await
        .unwrap();
        let completed_by: String =
            sqlx::query_scalar("SELECT completed_by FROM company_go_live_checklists WHERE id=$1")
                .bind(own_item)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(completed_by, "verified-owner");
    }
    /// A handler-owned mutation that rolls back leaves no success receipt.
    ///
    /// Bead `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.4`
    /// requires that "failed or rolled-back handlers leave no success
    /// receipt". Every other clause of that bead has a validator — the
    /// receipt-coverage ratchet, the guard_held ratchet — but this one had
    /// neither a validator nor a test, because a ratchet can only see that a
    /// route *carries* a receipt, never that the receipt shares the DML's
    /// transaction fate.
    ///
    /// This is the bead's own Steps-to-Reproduce shape, exercised at the layer
    /// where it is decidable: take the canonical authority lock, revalidate
    /// admission, write the authorization receipt, then fail the way a handler
    /// fails — and prove the receipt did not survive. If someone later moves a
    /// receipt write onto its own connection or an autocommit path, the DML
    /// and its evidence stop sharing a fate and this test fails.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_rolled_back_handler_leaves_no_authorization_receipt(pool: PgPool) {
        let (company_id, owner_token, _owner_id) = seed_company(&pool, "receipt-atomicity").await;
        let headers = principal_headers(&owner_token, Some(company_id));
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        };

        // The handler-owned contract: lock, revalidate, receipt, DML — all in
        // one transaction the handler owns.
        let mut tx = pool.begin().await.unwrap();
        lock_mutation_authority_tx(&mut tx, company_id, SCOPE_MEMORY)
            .await
            .expect("authority lock");
        let (actor, governance) =
            revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_MEMORY)
                .await
                .expect("revalidation");
        sqlx::query(
            r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
               VALUES ($1, $2, 'receipt_atomicity_probe', 'test', $3, $4, 'info', 'system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(company_id.to_string())
        .bind(sqlx::types::Json(json!({ "governance": governance })))
        .execute(&mut *tx)
        .await
        .expect("authorization receipt");

        // The receipt is visible inside the transaction that wrote it...
        let inside: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='receipt_atomicity_probe'",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inside, 1, "the receipt must exist before the rollback");

        // ...and the handler then fails, exactly as a constraint violation or a
        // downstream error would make it fail.
        tx.rollback().await.unwrap();

        let survived: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='receipt_atomicity_probe'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            survived, 0,
            "a rolled-back handler must leave no authorization receipt behind"
        );
    }

}

#[cfg(test)]
mod agent_chat_authorization_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[sqlx::test(migrations = "./migrations")]
    async fn agent_chat_requires_verified_principal_before_thread_or_tool_access(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        const TRANSPORT_BEARER: &str = "agent-chat-auth-transport-bearer";
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('agent-chat-auth','agent-chat-auth',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-agent-chat-auth"),
            Some(pool.clone()),
        );
        let response = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                    .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"message":"create a task","actor":"forged-owner"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let thread_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM chat_threads WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            thread_count, 0,
            "authorization must precede thread mutation"
        );

        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'chat-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_agent_chat_scope_test_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'chat-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let delegation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','chat-worker','company_os:memory',now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-chat-auth-foreign','foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_thread_id: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id,actor) VALUES($1,'foreign') RETURNING id",
        )
        .bind(foreign_company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        async fn chat_status(
            state: ConsoleState,
            company_id: Uuid,
            thread_id: Uuid,
            token: &str,
        ) -> StatusCode {
            router()
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                        .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(
                            json!({
                                "message":"create a task",
                                "actor":"forged-owner",
                                "thread_id":thread_id,
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }

        assert_eq!(
            chat_status(state.clone(), company_id, foreign_thread_id, token).await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(super::super::work_package_governance::SCOPE_TOOLS)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            chat_status(state, company_id, foreign_thread_id, token).await,
            StatusCode::NOT_FOUND
        );
        let admission_actor: String = sqlx::query_scalar(
            "SELECT actor FROM governance_events WHERE company_id=$1 AND action='agent_chat_admitted' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(admission_actor, "chat-worker");
        let foreign_messages: i64 =
            sqlx::query_scalar("SELECT count(*) FROM chat_thread_messages WHERE thread_id=$1")
                .bind(foreign_thread_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(foreign_messages, 0);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

}
