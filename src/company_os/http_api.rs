use super::http_worker::{
    build_worker_context_prefix, company_os_clarification_policy_markdown,
    company_worker_exec_identity_markdown, truncate_worker_log, ExecuteTaskRow,
};
use super::*;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(trigger_delivery::public_webhook_router())
        .merge(agent_channel::router())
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
        .merge(super::goal_graph::router())
        .merge(super::model_governance::router())
        .merge(dead_star::router())
        .merge(agents::router())
        .merge(agent_runs::router())
        .merge(run_execution_events::router())
        .merge(vcs_rewind::router())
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

async fn require_company_api_auth(request: Request, next: Next) -> Result<Response, StatusCode> {
    let insecure_bypass = std::env::var("HSM_COMPANY_API_ALLOW_NO_AUTH")
        .ok()
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            s == "1" || s == "true" || s == "yes" || s == "on"
        })
        .unwrap_or(false);
    let Some(expected) = std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("HSM_COMPANY_API_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    else {
        if insecure_bypass {
            return Ok(next.run(request).await);
        }
        return Err(StatusCode::UNAUTHORIZED);
    };
    if request.uri().path() == "/api/company/health"
        || request
            .uri()
            .path()
            .starts_with("/api/company/webhooks/triggers/")
    {
        return Ok(next.run(request).await);
    }
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !constant_time_eq_bytes(token.as_bytes(), expected.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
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

pub fn start_automation_worker(pool: PgPool, home: std::path::PathBuf) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = automation_tick(&pool, &home).await {
                tracing::warn!(target: "hsm_company_automation", "automation tick failed: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        }
    });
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

async fn automation_tick(pool: &PgPool, home: &std::path::Path) -> Result<(), sqlx::Error> {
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
    if let Err(e) = recover_stale_in_progress_tasks(pool).await {
        tracing::warn!(target: "hsm_company_automation", "stale task recovery failed: {e}");
    }
    auto_dispatch_eligible_tasks(pool, home).await;
    if let Err(e) = auto_complete_finished_goals(pool).await {
        tracing::warn!(target: "hsm_company_automation", "goal auto-completion failed: {e}");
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
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs ar
                     WHERE ar.task_id = t.id AND ar.status = 'running'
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
mod background_scheduler_regression_tests {
    use super::*;

    async fn seed_scheduler_task(pool: &PgPool, slug: &str, state: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number,updated_at)
               VALUES($1,'Scheduler task',$2,'operator',1,now()-interval '1 minute')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(state)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn auto_dispatch_claim_rolls_back_when_its_receipt_fails(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-claim-receipt-failure", "open").await;
        sqlx::query(
            r#"CREATE FUNCTION fail_dispatch_claim_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'task_auto_dispatched' THEN
                   RAISE EXCEPTION 'dispatch receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
        )
        .execute(&pool)
        .await
        .expect("install failure function");
        sqlx::query(
            r#"CREATE TRIGGER fail_dispatch_claim_receipt
               BEFORE INSERT ON governance_events
               FOR EACH ROW EXECUTE FUNCTION fail_dispatch_claim_receipt()"#,
        )
        .execute(&pool)
        .await
        .expect("install failure trigger");

        let result = claim_auto_dispatch(&pool, task_id, company_id, "operator").await;
        assert!(
            result.is_err(),
            "receipt failure must fail the dispatch claim"
        );
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task state");
        let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE task_id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("run count");
        assert_eq!(state, "open");
        assert_eq!(runs, 0, "run creation must roll back with the receipt");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn auto_dispatch_claim_rechecks_dependency_and_human_gates(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-admission-gates", "open").await;
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'predecessor','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed predecessor");
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .expect("seed dependency");

        let blocked = claim_auto_dispatch(&pool, task_id, company_id, "operator")
            .await
            .expect("blocked claim query");
        assert_eq!(blocked, None);
        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(predecessor)
            .execute(&pool)
            .await
            .expect("finish predecessor");
        sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("raise human gate");
        let human = claim_auto_dispatch(&pool, task_id, company_id, "operator")
            .await
            .expect("human-gated claim query");
        assert_eq!(human, None);

        sqlx::query("UPDATE tasks SET requires_human=false WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("clear human gate for test");
        let admitted = claim_auto_dispatch(&pool, task_id, company_id, "operator")
            .await
            .expect("ready claim query");
        assert!(admitted.is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn auto_dispatch_terminal_transition_rolls_back_when_receipt_fails(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-terminal-receipt-failure", "in_progress").await;
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed run");
        sqlx::query(
            r#"CREATE FUNCTION fail_dispatch_terminal_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'task_completed' THEN
                   RAISE EXCEPTION 'terminal receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
        )
        .execute(&pool)
        .await
        .expect("install failure function");
        sqlx::query(
            r#"CREATE TRIGGER fail_dispatch_terminal_receipt
               BEFORE INSERT ON governance_events
               FOR EACH ROW EXECUTE FUNCTION fail_dispatch_terminal_receipt()"#,
        )
        .execute(&pool)
        .await
        .expect("install failure trigger");

        let result =
            finalize_auto_dispatch(&pool, run_id, task_id, company_id, "operator", true, None)
                .await;
        assert!(result.is_err(), "receipt failure must fail finalization");
        let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("run status");
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task state");
        assert_eq!(run_status, "running");
        assert_eq!(task_state, "in_progress");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cancelled_auto_dispatch_cannot_settle_a_task_after_native_takeover(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-cancelled-by-native", "in_progress").await;
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','cancelled') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed cancelled auto-dispatch");

        let result =
            finalize_auto_dispatch(&pool, run_id, task_id, company_id, "operator", true, None)
                .await;
        assert!(result.is_err(), "cancelled auto-dispatch must not settle");
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load task state");
        assert_eq!(task_state, "in_progress");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stale_auto_dispatch_replays_its_staged_terminal_outcome(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-stale-staged-outcome", "in_progress").await;
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at)
               VALUES($1,$2,'hsm_auto','running',now()-interval '31 minutes') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed stale run");
        let note = json!([{"text":"completed before receipt retry"}]);
        stage_auto_dispatch_outcome(&pool, run_id, task_id, company_id, true, Some(&note))
            .await
            .expect("stage terminal outcome");

        let reconciled = reconcile_stale_auto_dispatch_runs(&pool)
            .await
            .expect("reconcile staged run");
        assert_eq!(reconciled, 1);
        let (run_status, task_state, context_notes): (String, String, SqlxJson<Value>) =
            sqlx::query_as(
                r#"SELECT ar.status,t.state,t.context_notes
                   FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id
                   WHERE ar.id=$1"#,
            )
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("load reconciled state");
        assert_eq!(run_status, "success");
        assert_eq!(task_state, "done");
        assert_eq!(context_notes.0, note);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stale_auto_dispatch_without_an_outcome_is_failed_and_reopened(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-stale-missing-outcome", "in_progress").await;
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at)
               VALUES($1,$2,'hsm_auto','running',now()-interval '31 minutes') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed stale run");

        let reconciled = reconcile_stale_auto_dispatch_runs(&pool)
            .await
            .expect("reconcile unstaged run");
        assert_eq!(reconciled, 1);
        let (run_status, task_state): (String, String) = sqlx::query_as(
            r#"SELECT ar.status,t.state
               FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id
               WHERE ar.id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load recovered state");
        assert_eq!(run_status, "error");
        assert_eq!(task_state, "open");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn sla_enqueue_database_failure_is_not_reported_as_success(pool: PgPool) {
        let (_company_id, task_id) =
            seed_scheduler_task(&pool, "sla-enqueue-storage-failure", "open").await;
        sqlx::query("UPDATE tasks SET escalate_after=now()-interval '1 minute' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("make task due");
        sqlx::query("DROP TABLE automation_jobs CASCADE")
            .execute(&pool)
            .await
            .expect("break queue storage");

        let result = enqueue_sla_escalation_jobs(&pool).await;
        assert!(result.is_err(), "enqueue failure must propagate");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn automation_done_bookkeeping_database_failure_is_explicit(pool: PgPool) {
        sqlx::query("DROP TABLE automation_jobs CASCADE")
            .execute(&pool)
            .await
            .expect("break job storage");

        let result = mark_automation_job_done(&pool, Uuid::new_v4()).await;
        assert!(result.is_err(), "done bookkeeping failure must propagate");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn dead_letter_insert_failure_does_not_partially_update_job(pool: PgPool) {
        let (company_id, _task_id) =
            seed_scheduler_task(&pool, "dead-letter-atomicity", "open").await;
        let job_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO automation_jobs(company_id,kind,status,payload,idempotency_key,max_attempts,attempts,next_run_at)
               VALUES($1,'sla_escalation','running','{}','dead-letter-atomicity',1,0,now())
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed job");
        sqlx::query("DROP TABLE automation_dead_letters")
            .execute(&pool)
            .await
            .expect("break dead-letter storage");

        let result = record_automation_job_failure(
            &pool,
            job_id,
            company_id,
            "sla_escalation",
            &json!({}),
            1,
            1,
            "job failed",
        )
        .await;
        assert!(result.is_err(), "dead-letter failure must propagate");
        let status: String = sqlx::query_scalar("SELECT status FROM automation_jobs WHERE id=$1")
            .bind(job_id)
            .fetch_one(&pool)
            .await
            .expect("job status");
        assert_eq!(
            status, "running",
            "failed transaction must not partially update the job"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn hard_stop_budget_database_failure_is_not_treated_as_zero_usage(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('budget-db-failure','Budget DB Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,budget_monthly_cents) VALUES($1,'budget-agent','worker',100)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed agent hard stop");
        sqlx::query("DROP TABLE spend_events CASCADE")
            .execute(&pool)
            .await
            .expect("break budget usage storage");

        let result = runtime_budget_usage(&pool, company_id).await;
        assert!(
            result.is_err(),
            "hard-stop budget usage must fail closed when storage is unavailable"
        );
        let agent_budget =
            paperclip_parity::enforce_agent_monthly_budget(&pool, company_id, "budget-agent").await;
        assert!(
            agent_budget.is_err(),
            "agent hard-stop budget must also fail closed when storage is unavailable"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn runtime_monthly_budget_excludes_prior_month_spend(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('budget-month-window','Budget Month Window') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO spend_events(company_id,agent_ref,kind,amount,created_at)
               VALUES($1,'budget-agent','llm',100, date_trunc('month',now())-interval '1 day'),
                     ($1,'budget-agent','llm',3, now())"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed cross-month spend");

        let (company_total, by_agent) = runtime_budget_usage(&pool, company_id)
            .await
            .expect("load monthly usage");
        assert_eq!(company_total, 3.0);
        assert_eq!(by_agent, vec![("budget-agent".to_string(), 3.0)]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ops_overview_uses_current_month_spend(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ops-month-window','Ops Month Window') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO spend_events(company_id,agent_ref,kind,amount,created_at)
               VALUES($1,'ops-agent','llm',100,date_trunc('month',now())-interval '1 day'),
                     ($1,'ops-agent','llm',3,now())"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed cross-month spend");

        let Json(body) = company_ops_overview(
            State(ConsoleState::new(std::env::temp_dir(), Some(pool.clone()))),
            Path(company_id),
        )
        .await
        .expect("load ops overview");
        assert_eq!(body["overview"]["spend_total_usd"], json!(3.0));
        assert_eq!(body["spend"]["total_usd"], json!(3.0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ops_overview_database_failure_is_not_reported_as_zero(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ops-db-failure','Ops DB Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("DROP TABLE goals CASCADE")
            .execute(&pool)
            .await
            .expect("break overview storage");

        let result = company_ops_overview(
            State(ConsoleState::new(std::env::temp_dir(), Some(pool))),
            Path(company_id),
        )
        .await;
        assert!(
            matches!(result, Err((StatusCode::INTERNAL_SERVER_ERROR, _))),
            "dashboard storage failure must return 500 instead of false zero metrics"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stale_task_recovery_database_failure_is_not_reported_as_zero(pool: PgPool) {
        sqlx::query("DROP TABLE tasks CASCADE")
            .execute(&pool)
            .await
            .expect("break stale-task recovery query");

        let result = recover_stale_in_progress_tasks(&pool).await;
        assert!(result.is_err(), "recovery query failure must propagate");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn goal_coverage_query_failure_does_not_write_a_false_zero_snapshot(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('coverage-db-failure','Coverage Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("ALTER TABLE tasks DROP COLUMN primary_goal_id CASCADE")
            .execute(&pool)
            .await
            .expect("break coverage query");

        compute_goal_coverage(&pool)
            .await
            .expect("one broken company must not abort the coverage sweep");
        let snapshots: i64 =
            sqlx::query_scalar("SELECT count(*) FROM goal_coverage_stats WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("count snapshots");
        assert_eq!(
            snapshots, 0,
            "query errors must not manufacture zero coverage"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn goal_completion_rolls_back_when_its_governance_receipt_fails(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('goal-receipt-failure','Goal Receipt Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let goal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO goals(company_id,title) VALUES($1,'Atomic completion') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed goal");
        sqlx::query(
            "INSERT INTO tasks(company_id,primary_goal_id,title,state,display_number) VALUES($1,$2,'Done task','done',1)",
        )
        .bind(company_id)
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("seed task");
        sqlx::query(
            r#"CREATE FUNCTION fail_goal_completion_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'goal_auto_completed' THEN
                   RAISE EXCEPTION 'receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
        )
        .execute(&pool)
        .await
        .expect("install failure function");
        sqlx::query(
            r#"CREATE TRIGGER fail_goal_completion_receipt
               BEFORE INSERT ON governance_events
               FOR EACH ROW EXECUTE FUNCTION fail_goal_completion_receipt()"#,
        )
        .execute(&pool)
        .await
        .expect("install failure trigger");

        let result = auto_complete_finished_goals(&pool).await;
        assert!(
            result.is_err(),
            "receipt failure must fail the atomic completion"
        );
        let status: String = sqlx::query_scalar("SELECT status FROM goals WHERE id=$1")
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("load goal");
        assert_eq!(
            status, "active",
            "goal update must roll back with its receipt"
        );
    }
}

/// Auto-dispatch tasks that have an assigned agent (checked_out_by set) but are still
/// in state='open' and have not been picked up by a recent agent run.
/// Limits to 3 tasks per tick across all companies to avoid thundering herd.
async fn claim_auto_dispatch(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let sql = format!(
        r#"WITH claimed AS (
               UPDATE tasks AS t SET state='in_progress', updated_at=now()
               WHERE t.id=$1 AND t.company_id=$2 AND t.state='open'
                 AND t.requires_human=false
                 AND {dependency_gate}
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs running
                     WHERE running.company_id=t.company_id
                       AND running.task_id=t.id
                       AND running.status='running'
                 )
               RETURNING id, company_id
           ), created_run AS (
               INSERT INTO agent_runs(company_id, task_id, external_system, status)
               SELECT company_id, id, 'hsm_auto', 'running' FROM claimed
               RETURNING id, company_id, task_id
           )
           INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           SELECT company_id, $3, 'task_auto_dispatched', 'task', task_id::text,
                  jsonb_build_object('source','auto_dispatch','run_id',id), 'info', 'system'
           FROM created_run
           RETURNING (payload->>'run_id')::uuid"#,
        dependency_gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
    );
    sqlx::query_scalar(&sql)
        .bind(task_id)
        .bind(company_id)
        .bind(actor)
        .fetch_optional(pool)
        .await
}

async fn finalize_auto_dispatch(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    succeeded: bool,
    note: Option<Value>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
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
    let run_status = if succeeded { "success" } else { "error" };
    let run_rows = sqlx::query(
        r#"UPDATE agent_runs SET status=$1, finished_at=now()
           WHERE id=$2 AND task_id=$3 AND company_id=$4
             AND external_system='hsm_auto' AND status='running'"#,
    )
    .bind(run_status)
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if run_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }

    let task_state = if succeeded { "done" } else { "open" };
    let task_rows = if let Some(note) = note {
        sqlx::query(
            r#"UPDATE tasks
               SET state=$1, context_notes=context_notes || $2::jsonb, updated_at=now()
               WHERE id=$3 AND company_id=$4 AND state='in_progress'"#,
        )
        .bind(task_state)
        .bind(SqlxJson(note))
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            r#"UPDATE tasks SET state=$1, updated_at=now()
               WHERE id=$2 AND company_id=$3 AND state='in_progress'"#,
        )
        .bind(task_state)
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if task_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }

    let action = if succeeded {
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
    .bind(SqlxJson(
        json!({"source":"auto_dispatch","run_id":run_id,"status":run_status}),
    ))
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

async fn auto_dispatch_eligible_tasks(pool: &PgPool, home: &std::path::Path) {
    #[derive(sqlx::FromRow)]
    struct EligibleTask {
        id: Uuid,
        company_id: Uuid,
        title: String,
        checked_out_by: String,
        /// True when the task declares required skills via capability_refs.
        has_capability_refs: bool,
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
        r#"SELECT t.id, t.company_id, t.title,
                  COALESCE(t.checked_out_by, t.owner_persona) AS checked_out_by,
                  (t.capability_refs IS NOT NULL
                   AND jsonb_typeof(t.capability_refs) = 'array'
                   AND jsonb_array_length(t.capability_refs) > 0) AS has_capability_refs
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
        let actor = task_meta.checked_out_by.clone();

        // Load the execution context before claiming so a read failure cannot
        // leave a running ledger entry with no worker launch.
        let task_row = sqlx::query_as::<_, ExecuteTaskRow>(
            r#"SELECT title, specification, checked_out_by, owner_persona,
                      company_id, goal_ancestry, context_notes, capability_refs,
                      primary_goal_id, parent_task_id
               FROM tasks WHERE id = $1 AND company_id = $2"#,
        )
        .bind(task_id)
        .bind(task_meta.company_id)
        .fetch_optional(pool)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(target: "hsm_company_automation", task_id = %task_id, error = %e, "failed to load task row");
            None
        });
        let Some(task_row) = task_row else { continue };

        let run_id = match claim_auto_dispatch(pool, task_id, task_meta.company_id, &actor).await {
            Ok(Some(run_id)) => run_id,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!(target: "hsm_company_automation", %task_id, %error, "auto-dispatch claim ledger transaction failed");
                continue;
            }
        };

        tracing::info!(
            target: "hsm_company_automation",
            task_id = %task_id,
            actor = %actor,
            title = %task_meta.title,
            "auto-dispatching eligible task"
        );

        // Skill-based routing: if the task declares required skills, warn when the
        // assigned agent has no matching entries in company_skills. We don't block
        // dispatch (to avoid starving tasks) but the log makes mismatches visible.
        if task_meta.has_capability_refs {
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
        let base_task = format!(
            "Execute this task with real tools and return what was done.\n\nTitle: {}\n\nSpecification:\n{}",
            task_row.title,
            task_row.specification.as_deref().unwrap_or("(no specification)")
        );
        let exec_identity =
            company_worker_exec_identity_markdown(&actor, task_meta.company_id, task_id, run_id);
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

            let (run_status, agent_reply) = match EnhancedPersonalAgent::initialize(&home_bg).await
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
                    match with_company_tool_scope(
                        company_id_bg.to_string(),
                        task_id.to_string(),
                        agent.handle_message(msg),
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

            // ── SFT capture teardown — write trace before DB updates ──────────
            if let Some(cap) = sft_capture {
                let trace = cap.finish(&run_status).await;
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

            let succeeded = run_status == "success";
            let terminal_note = if succeeded {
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
    let mut tx = pool.begin().await?;
    let rows = if next_attempt >= max_attempts {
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
    } else {
        let backoff_sec = (2_i64).pow(next_attempt as u32).min(300);
        sqlx::query(
            r#"UPDATE automation_jobs
               SET status='pending', attempts=$2, last_error=$3,
                   next_run_at=NOW()+($4::bigint * INTERVAL '1 second'), updated_at=NOW()
               WHERE id=$1 AND status='running'"#,
        )
        .bind(job_id)
        .bind(next_attempt)
        .bind(error)
        .bind(backoff_sec)
        .execute(&mut *tx)
        .await?
        .rows_affected()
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
    Json(body): Json<PatchCompanyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let current = sqlx::query_as::<_, CompanyRow>(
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
    .fetch_one(pool)
    .await
    .map_err(|e| {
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
    let row: Option<(String,)> = sqlx::query_as("SELECT slug FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(pool)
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
        .execute(pool)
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
    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "deleted_id": company_id,
            "deleted_slug": slug,
        })),
    ))
}

async fn import_paperclip_home(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    paperclip_import::import_paperclip_pack(pool, company_id)
        .await
        .map(Json)
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
        })
}

#[derive(Deserialize, Default)]
struct SyncPaperclipDrisBody {
    #[serde(default)]
    dris: Option<Vec<crate::paperclip::dri::DriEntry>>,
}

async fn sync_paperclip_dris_post(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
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

    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'sync', 'paperclip_dris_synced', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(report.clone()))
    .execute(pool)
    .await;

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
    .fetch_one(pool)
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
    Json(body): Json<PatchDriAssignmentBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let cur = sqlx::query_as::<_, DriAssignmentRow>(
        r#"SELECT id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text
           FROM dri_assignments WHERE id = $1 AND company_id = $2"#,
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_optional(pool)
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
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({ "dri_assignment": row })))
}

async fn delete_dri_assignment(
    State(st): State<ConsoleState>,
    Path((company_id, row_id)): Path<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let r = sqlx::query("DELETE FROM dri_assignments WHERE id = $1 AND company_id = $2")
        .bind(row_id)
        .bind(company_id)
        .execute(pool)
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
    .fetch_one(pool)
    .await;
    match row {
        Ok(c) => {
            let bootstrap_imported =
                bootstrap_company_skills(pool, c.id, &c.slug, &c.display_name, None)
                    .await
                    .unwrap_or(0);
            // Fail-soft: a governance bootstrap error must not fail company
            // creation — the manual first-token path still works as recovery.
            let governance = super::work_package_api::bootstrap_owner_principal(pool, c.id, true)
                .await
                .unwrap_or_else(|e| json!({ "seeded": false, "error": e.to_string() }));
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
    created_at: String,
    updated_at: String,
}

async fn list_projects(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ProjectRow>(
        r#"SELECT id, company_id, title, description, status, sort_order, created_at::text, updated_at::text
           FROM projects WHERE company_id = $1 ORDER BY sort_order, created_at"#,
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
}

async fn create_project(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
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
    let row = sqlx::query_as::<_, ProjectRow>(
        r#"INSERT INTO projects (company_id, title, description, status, sort_order)
           VALUES ($1, $2, $3, $4, $5)
           RETURNING id, company_id, title, description, status, sort_order, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&title)
    .bind(&body.description)
    .bind(status)
    .bind(sort_order)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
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
}

async fn patch_project(
    State(st): State<ConsoleState>,
    Path((company_id, project_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<PatchProjectBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1 AND company_id = $2)",
    )
    .bind(project_id)
    .bind(company_id)
    .fetch_one(pool)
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
    let row = sqlx::query_as::<_, ProjectRow>(
        r#"UPDATE projects SET
            title = COALESCE($3, title),
            description = COALESCE($4, description),
            status = COALESCE($5, status),
            sort_order = COALESCE($6, sort_order),
            updated_at = NOW()
           WHERE id = $1 AND company_id = $2
           RETURNING id, company_id, title, description, status, sort_order, created_at::text, updated_at::text"#,
    )
    .bind(project_id)
    .bind(company_id)
    .bind(title_upd)
    .bind(body.description.as_ref())
    .bind(body.status.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()))
    .bind(body.sort_order)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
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
    .fetch_one(pool)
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
    Ok((StatusCode::CREATED, Json(json!({ "label": row }))))
}

/// Idempotent starter set (product, engineering, risk, and workflow cues).
async fn seed_default_issue_labels(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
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
        .execute(pool)
        .await;
    }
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
            .into_response()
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
    Path(company_id): Path<Uuid>,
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
    .fetch_one(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok((StatusCode::CREATED, Json(json!({ "run": row }))))
}

#[derive(Deserialize)]
struct DecideImprovementRunBody {
    decision: String,
    actor: String,
    #[serde(default)]
    reason: String,
}

async fn decide_improvement_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(run_id): Path<Uuid>,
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
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let payload = json!({ "run_id": run_id, "decision": next, "actor": body.actor.trim() });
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
            && body.actor.trim().is_empty()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: reviewer required for high risk"})),
            ));
        }
        if body.actor.trim().is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: actor (verifier) required"})),
            ));
        }
        promotion_gates::require_promotion_evidence(
            &current.baseline_meta.0,
            &current.candidate_meta.0,
            &current.metrics_meta.0,
            &current.gate_contract.0,
        )?;
        if let Some(proposer) = separate_verifier::proposer_from_meta(&current.candidate_meta.0)
            .or_else(|| separate_verifier::proposer_from_meta(&current.metrics_meta.0))
        {
            separate_verifier::require_distinct_verifier(
                body.actor.trim(),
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
    .bind(body.actor.trim())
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
    .bind(body.actor.trim())
    .bind(run.id.to_string())
    .bind(SqlxJson(json!({ "status": run.status, "reason": run.decision_reason })))
    .bind(run.status.clone())
    .execute(pool)
    .await;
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
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"INSERT INTO onboarding_contract_versions (contract_id, version, status, schema)
           VALUES ($1,$2,$3,$4)
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(cid)
    .bind(ver)
    .bind(status)
    .bind(SqlxJson(body.schema))
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "version": row }))))
}

async fn patch_contract_version_status(
    State(st): State<ConsoleState>,
    Path(version_id): Path<Uuid>,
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
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"UPDATE onboarding_contract_versions
           SET status = $2
           WHERE id = $1
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(version_id)
    .bind(next)
    .fetch_optional(pool)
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
    .fetch_one(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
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
    .fetch_one(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok((StatusCode::CREATED, Json(json!({ "item": row }))))
}

#[derive(Deserialize)]
struct CompleteGoLiveChecklistBody {
    actor: String,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
struct SeedGoLiveChecklistBody {
    vertical: String,
    #[serde(default)]
    actor: String,
}

async fn complete_go_live_checklist_item(
    State(st): State<ConsoleState>,
    Path(item_id): Path<Uuid>,
    Json(body): Json<CompleteGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"UPDATE company_go_live_checklists
           SET completed = true,
               completed_by = $2,
               completed_at = NOW(),
               notes = CASE WHEN $3 = '' THEN notes ELSE $3 END,
               updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                     created_at::text, updated_at::text"#,
    )
    .bind(item_id)
    .bind(body.actor.trim())
    .bind(body.notes.trim())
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
    Path(company_id): Path<Uuid>,
    Json(body): Json<SeedGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let items = go_live_template(&body.vertical);
    for (key, label) in items {
        let _ = sqlx::query(
            r#"INSERT INTO company_go_live_checklists (company_id, item_key, item_label, required)
               VALUES ($1,$2,$3,true)
               ON CONFLICT (company_id, item_key) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(key)
        .bind(label)
        .execute(pool)
        .await;
    }
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1,$2,'go_live_checklist_seed','company',$3,$4,'info')"#,
    )
    .bind(company_id)
    .bind(if body.actor.trim().is_empty() { "admin_ui" } else { body.actor.trim() })
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({ "vertical": body.vertical })))
    .execute(pool)
    .await;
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
) -> Result<(), (StatusCode, Json<Value>)> {
    paperclip_parity::enforce_agent_monthly_budget(pool, company_id, agent_ref).await?;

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
        return Ok(());
    };
    if cfg.budgets.is_empty() {
        return Ok(());
    }
    let (spend_total, spend_by_agent) =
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
    for budget in cfg.budgets {
        if !budget.hard_stop || budget.cap_monthly <= 0.0 {
            continue;
        }
        let usage = match budget.scope {
            BudgetScope::Company => Some(spend_total),
            BudgetScope::Role => budget.role_id.as_ref().and_then(|rid| {
                if rid == agent_ref {
                    spend_by_agent
                        .iter()
                        .find_map(|(ref_name, amount)| (ref_name == agent_ref).then_some(*amount))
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
                        "agent_ref": agent_ref,
                    })),
                ));
            }
        }
    }
    Ok(())
}

async fn runtime_budget_usage(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(f64, Vec<(String, f64)>), sqlx::Error> {
    let spend_total: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let spend_by_agent: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT agent_ref, COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY agent_ref"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok((spend_total, spend_by_agent))
}

async fn mirror_ops_tickets_to_tasks(
    pool: &PgPool,
    company_id: Uuid,
    tickets: &[Ticket],
) -> Result<Value, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut created = 0usize;
    let mut updated = 0usize;
    for ticket in tickets {
        let ticket_id = ticket.id.trim();
        let title = ticket.title.trim();
        if ticket_id.is_empty() || title.is_empty() {
            continue;
        }
        let capability = json!([{ "kind": "ticket", "ref": ticket_id }]);
        let spec = format!(
            "operations ticket mirror\nrequester_role={}\nstate={}\nbudget_ticket_usd={}\ndelegated_to={}",
            ticket.requester_role,
            ticket.state,
            ticket
                .budget_ticket_usd
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into()),
            ticket.delegated_to.clone().unwrap_or_default()
        );
        let desired_state = match ticket.state.trim().to_ascii_lowercase().as_str() {
            "done" | "closed" | "cancelled" => "done",
            "blocked" => "blocked",
            "waiting_admin" | "admin_required" => "waiting_admin",
            "in_progress" => "in_progress",
            _ => "open",
        };
        let existing: Option<(Uuid, String)> = sqlx::query_as(
            r#"SELECT id, state
               FROM tasks
               WHERE company_id = $1
                 AND capability_refs @> $2::jsonb
               ORDER BY created_at DESC
               LIMIT 1"#,
        )
        .bind(company_id)
        .bind(SqlxJson(capability.clone()))
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((task_id, current_state)) = existing {
            let next_state = if matches!(current_state.as_str(), "done" | "closed" | "cancelled") {
                current_state
            } else {
                desired_state.to_string()
            };
            sqlx::query(
                r#"UPDATE tasks
                   SET title = $2,
                       specification = $3,
                       owner_persona = $4,
                       capability_refs = $5,
                       state = $6,
                       updated_at = NOW()
                   WHERE id = $1"#,
            )
            .bind(task_id)
            .bind(title)
            .bind(&spec)
            .bind(ticket.owner_role.trim())
            .bind(SqlxJson(capability))
            .bind(next_state)
            .execute(&mut *tx)
            .await?;
            updated += 1;
        } else {
            let display_n = next_task_display_number_tx(&mut tx, company_id).await?;
            sqlx::query(
                r#"INSERT INTO tasks
                   (company_id, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona, priority, display_number)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, 2, $8)"#,
            )
            .bind(company_id)
            .bind(title)
            .bind(&spec)
            .bind(SqlxJson(json!([])))
            .bind(SqlxJson(capability))
            .bind(desired_state)
            .bind(ticket.owner_role.trim())
            .bind(display_n)
            .execute(&mut *tx)
            .await?;
            created += 1;
        }
    }
    tx.commit().await?;
    Ok(json!({
        "configured_tickets": tickets.len(),
        "created": created,
        "updated": updated,
    }))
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
            }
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
        r#"SELECT agent_ref, COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY agent_ref ORDER BY agent_ref"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;

    let ops = load_company_ops_overview(company.hsmii_home.as_deref());
    let ticket_sync = if let Some(cfg) = ops.config.as_ref() {
        mirror_ops_tickets_to_tasks(pool, company_id, &cfg.tickets)
            .await
            .map_err(db_err_json)?
    } else {
        json!({ "skipped": true, "reason": "operations config unavailable" })
    };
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
                        spend_by_agent
                            .iter()
                            .find_map(|(agent_ref, amount)| (agent_ref == rid).then_some(*amount))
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
    let id = run_import_bundle(pool, req).await.map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "company_id": id, "message": "imported" })),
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
    // Fail-soft: onboarding drafts may already seed an owner/admin roster —
    // the bootstrap skips itself in that case and never blocks onboarding.
    let governance = super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
        .await
        .unwrap_or_else(|e| json!({ "seeded": false, "error": e.to_string() }));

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
    /// Agent or operator identity (used for tool audit + stigmergic notes).
    #[serde(default)]
    actor: String,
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

    let actor_raw = if body.actor.trim().is_empty() {
        std::env::var("HSM_COMPANY_TASK_ACTOR").unwrap_or_else(|_| "operator".to_string())
    } else {
        body.actor.trim().to_string()
    };

    let Some(ref pool) = st.company_db else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "error": "company database not configured (HSM_COMPANY_OS_DATABASE_URL)" }),
            ),
        )
            .into_response();
    };

    // ── Canonical identity resolution ────────────────────────────────────────
    // Resolve the actor string to a stable internal_user_id before creating any
    // thread or task records so the same person is never split across channels.
    let (provider, provider_user_id) = crate::company_os::identity::parse_actor(&actor_raw);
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

    let actor = actor_raw.clone();

    // ── Thread continuity ────────────────────────────────────────────────────
    let thread_id = match body.thread_id {
        Some(tid) => tid,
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
        company_id,
        Some(thread_id),
        None,
        run_id,
        bearer_sha,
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
