//! Server-attested external adapter dispatch for execute-worker.

use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::{ExecuteTaskRow, ExecuteTaskWorkerBody};

type WorkerHttpError = (StatusCode, Json<Value>);
pub(super) async fn try_dispatch(
    pool: &PgPool,
    task_id: Uuid,
    task: &ExecuteTaskRow,
    body: &ExecuteTaskWorkerBody,
    request_actor: &str,
    skill_slug: &str,
) -> Result<Option<Json<Value>>, WorkerHttpError> {
    // Only the persisted task assignment may select an external company agent.
    // Request actor is retained below as non-authoritative context.
    let agent_run_profile = super::super::agents::resolve_run_profile_for_task(
        pool,
        task.company_id,
        task.checked_out_by.as_deref().unwrap_or(""),
        task.owner_persona.as_deref(),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    if !agent_run_profile
        .adapter_type
        .as_deref()
        .is_some_and(|adapter| adapter.trim().eq_ignore_ascii_case("external"))
    {
        return Ok(None);
    }

    let company_agent_id = agent_run_profile.agent_id.ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "external execution requires a server-resolved active company agent"
            })),
        )
    })?;
    let matched_agent_name = agent_run_profile
        .matched_agent_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "external execution requires a server-resolved active company agent"
                })),
            )
        })?;
    let budget_identity = super::super::http_api::enforce_runtime_budget_stop(
        pool,
        task.company_id,
        &matched_agent_name,
    )
    .await?;
    if budget_identity.id != company_agent_id {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "external agent identity changed during budget admission",
                "expected_company_agent_id": company_agent_id,
                "resolved_company_agent_id": budget_identity.id,
            })),
        ));
    }

    let external_adapter_config = agent_run_profile.adapter_config.clone();
    let role_instruction_contract = external_adapter_config
        .get("role_instruction_contract")
        .cloned()
        .unwrap_or(Value::Null);
    let desired_skills = external_adapter_config
        .get("skills")
        .or_else(|| {
            external_adapter_config
                .get("paperclip")
                .and_then(|paperclip| paperclip.get("skills"))
        })
        .cloned()
        .unwrap_or_else(|| json!([]));
    let local_writeback_auth = json!({
        "required": true,
        "scope": "company_agent",
        "company_id": task.company_id,
        "company_agent_id": company_agent_id,
        "token_source": "company_tenant_jwt_keys"
    });
    let base_prompt = body.prompt.clone().unwrap_or_else(|| {
        format!(
            "Execute this task through the external runner.\n\nTitle: {}\n\nSpecification:\n{}",
            task.title,
            task.specification
                .as_deref()
                .unwrap_or("(no specification)")
        )
    });
    let base_prompt = if external_adapter_config
        .get("runtime")
        .and_then(Value::as_str)
        == Some("pi_durable")
    {
        format!(
            "{}\n\n{base_prompt}",
            agent_run_profile.system_context_addon
        )
    } else {
        base_prompt
    };
    let wake = super::super::external_adapter::ExternalWakeBody {
        task_id: Some(task_id),
        company_agent_id: Some(company_agent_id),
        external_run_id: None,
        adapter_config: Some(external_adapter_config),
        actor: Some(matched_agent_name.clone()),
        prompt: Some(base_prompt),
        context: Some(json!({
            "source": "execute-worker",
            "skill_slug": skill_slug,
            "task_title": task.title,
            "task_specification": task.specification,
            "checked_out_by": task.checked_out_by,
            "owner_persona": task.owner_persona,
            "request_actor_context": request_actor,
            "agent_run_profile": {
                "resolved": agent_run_profile.resolved,
                "agent_id": agent_run_profile.agent_id,
                "matched_as": agent_run_profile.matched_as,
                "matched_agent_name": matched_agent_name,
                "adapter_type": agent_run_profile.adapter_type,
            },
        })),
        instructions_bundle: Some(json!({
            "schema": "hsm.company_os.external_runner.instructions.v1",
            "role_instruction_contract": role_instruction_contract,
            "system_context_addon": agent_run_profile.system_context_addon,
            "local_writeback_auth": local_writeback_auth,
        })),
        skills: Some(desired_skills),
    };
    let response =
        super::super::external_adapter::dispatch_external_wake(pool, task.company_id, wake)
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("external adapter dispatch failed: {error}") })),
                )
            })?;
    Ok(Some(Json(json!({
        "status": "running",
        "execution_mode": "external_adapter",
        "external_adapter": response,
    }))))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_worker_wake_uses_server_resolved_company_agent_identity() {
        let implementation = include_str!("external_dispatch.rs")
            .split_once("#[cfg(test)]")
            .unwrap()
            .0;
        assert!(implementation.contains("task.checked_out_by.as_deref().unwrap_or(\"\")"));
        assert!(implementation.contains("let company_agent_id = agent_run_profile.agent_id"));
        assert!(implementation.contains("agent_run_profile\n        .matched_agent_name"));
        assert!(implementation.contains("company_agent_id: Some(company_agent_id)"));
        assert!(implementation.contains("actor: Some(matched_agent_name.clone())"));
        assert!(implementation.contains("\"request_actor_context\": request_actor"));
        assert!(implementation.contains("&matched_agent_name"));
        assert!(implementation.contains("StatusCode::BAD_GATEWAY"));
        assert!(!implementation.contains("actor: Some(request_actor"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn external_worker_dispatch_uses_persisted_assignment_identity(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('external-worker-dispatch','External worker dispatch') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)")
            .bind(company_id).execute(&pool).await.expect("explicit bounded dispatch capacity");
        let company_agent_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_agents(
                   company_id,name,role,status,adapter_type,adapter_config
               ) VALUES($1,'assigned-external-worker','worker','active','external','{"mode":"noop"}')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed external company agent");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id,title,state,priority,display_number,checked_out_by
               ) VALUES($1,'External assigned task','open',0,1,'assigned-external-worker')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed assigned task");
        let task = ExecuteTaskRow {
            title: "External assigned task".to_string(),
            specification: Some("Prove server-derived identity".to_string()),
            checked_out_by: Some("assigned-external-worker".to_string()),
            owner_persona: None,
            company_id,
            goal_ancestry: json!([]),
            context_notes: json!([]),
            capability_refs: json!([]),
            primary_goal_id: None,
            parent_task_id: None,
            requires_human: false,
        };
        let body = ExecuteTaskWorkerBody {
            actor: Some("forged-request-actor".to_string()),
            ..ExecuteTaskWorkerBody::default()
        };

        let response = try_dispatch(
            &pool,
            task_id,
            &task,
            &body,
            "forged-request-actor",
            "operator-chat",
        )
        .await
        .expect("external dispatch succeeds")
        .expect("external profile selects external lane");
        assert_eq!(response.0["execution_mode"], "external_adapter");

        let persisted: (Option<Uuid>, Option<String>, Option<String>) = sqlx::query_as(
            r#"SELECT company_agent_id,
                      meta #>> '{external_adapter,actor}',
                      meta #>> '{external_adapter,context,request_actor_context}'
               FROM agent_runs
               WHERE company_id=$1 AND task_id=$2 AND external_system='external_adapter'"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load external run");
        assert_eq!(persisted.0, Some(company_agent_id));
        assert_eq!(persisted.1.as_deref(), Some("assigned-external-worker"));
        assert_eq!(persisted.2.as_deref(), Some("forged-request-actor"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn external_worker_dispatch_refuses_ambiguous_case_folded_assignment(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('external-worker-ambiguous','External worker ambiguous') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)")
            .bind(company_id).execute(&pool).await.expect("explicit bounded dispatch capacity");
        sqlx::query(
            r#"INSERT INTO company_agents(company_id,name,status,adapter_type,adapter_config)
               VALUES($1,'Worker','active','external','{"mode":"noop"}'),
                     ($1,'worker','active','external','{"mode":"noop"}')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed ambiguous external agents");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Ambiguous external','open',1,'WORKER') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed ambiguous assignment");
        let task = ExecuteTaskRow {
            title: "Ambiguous external".to_string(),
            specification: None,
            checked_out_by: Some("WORKER".to_string()),
            owner_persona: None,
            company_id,
            goal_ancestry: json!([]),
            context_notes: json!([]),
            capability_refs: json!([]),
            primary_goal_id: None,
            parent_task_id: None,
            requires_human: false,
        };

        let dispatched = try_dispatch(
            &pool,
            task_id,
            &task,
            &ExecuteTaskWorkerBody::default(),
            "request-actor",
            "operator-chat",
        )
        .await
        .expect("ambiguous assignment is handled");
        assert!(
            dispatched.is_none(),
            "ambiguous assignment cannot select an external lane"
        );
        let runs: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count external runs");
        assert_eq!(runs, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn external_worker_does_not_fall_back_from_ambiguous_checkout_to_owner(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('external-worker-no-fallback','External worker no fallback') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)")
            .bind(company_id).execute(&pool).await.expect("explicit bounded dispatch capacity");
        sqlx::query(
            r#"INSERT INTO company_agents(company_id,name,status,adapter_type,adapter_config)
               VALUES($1,'Worker','active','external','{"mode":"noop"}'),
                     ($1,'worker','active','external','{"mode":"noop"}'),
                     ($1,'owner-external','active','external','{"mode":"noop"}')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed external agents");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by,owner_persona) VALUES($1,'No fallback','open',1,'WORKER','owner-external') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed conflicting assignment");
        let task = ExecuteTaskRow {
            title: "No fallback".to_string(),
            specification: None,
            checked_out_by: Some("WORKER".to_string()),
            owner_persona: Some("owner-external".to_string()),
            company_id,
            goal_ancestry: json!([]),
            context_notes: json!([]),
            capability_refs: json!([]),
            primary_goal_id: None,
            parent_task_id: None,
            requires_human: false,
        };

        let dispatched = try_dispatch(
            &pool,
            task_id,
            &task,
            &ExecuteTaskWorkerBody::default(),
            "request-actor",
            "operator-chat",
        )
        .await
        .expect("ambiguous checkout is handled");
        assert!(dispatched.is_none());
        let runs: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count runs");
        assert_eq!(runs, 0);
    }
}
