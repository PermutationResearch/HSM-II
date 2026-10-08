//! Ledger-backed tests for the automation flow projection. They drive the
//! real trigger tick and notice paths, then read the flow through the HTTP
//! handler.

use axum::extract::{Path, Query, State};
use chrono::Utc;
use company_os_core::trigger_check::{
    decide, fingerprint_ids, CheckState, ProbeResult, TriggerCheckSpec,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::{get_automation_flows, FlowQuery};
use crate::company_os::operator_notice::deliver_check_notice;
use crate::company_os::trigger_check::CheckEvaluation;
use crate::company_os::trigger_delivery::trigger_subscription_tick;
use crate::console::ConsoleState;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_create_task_sub(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_trigger_subscriptions
           (company_id, connector_key, provider_key, event_type, trigger_kind,
            filter_spec, action_type, action_payload, status, created_by)
           VALUES ($1, 'test', 'test', 'poll', 'poll', '{"interval_sec":30}'::jsonb,
                   'create_task', '{"title":"Nightly triage"}'::jsonb, 'active', 'test')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed create_task subscription")
}

async fn insert_run(pool: &PgPool, company_id: Uuid, task_id: Uuid, status: &str, age_secs: i64) {
    sqlx::query(
        r#"INSERT INTO agent_runs (company_id, task_id, status, started_at, finished_at)
           VALUES ($1, $2, $3, now() - make_interval(secs => $4::double precision),
                   CASE WHEN $3 IN ('success','error','cancelled','waiting') THEN now() END)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(status)
    .bind(age_secs as f64)
    .execute(pool)
    .await
    .expect("insert run");
}

async fn flows(pool: &PgPool, company_id: Uuid, query: Value) -> Value {
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let query: FlowQuery = serde_json::from_value(query).expect("query");
    let axum::Json(body) = get_automation_flows(State(state), Path(company_id), Query(query))
        .await
        .expect("automation flows");
    body
}

fn only_flow(body: &Value) -> &Value {
    let flows = body["flows"].as_array().expect("flows array");
    assert_eq!(flows.len(), 1, "expected exactly one flow: {body:#}");
    &flows[0]
}

#[sqlx::test(migrations = "./migrations")]
async fn trigger_receipt_traces_through_admission_and_run_outcome(pool: PgPool) {
    let company_id = seed_company(&pool, "automation-flow-trigger").await;
    let other_company = seed_company(&pool, "automation-flow-other").await;
    let sub = seed_create_task_sub(&pool, company_id).await;
    seed_create_task_sub(&pool, other_company).await;

    trigger_subscription_tick(&pool).await.expect("tick");

    let body = flows(&pool, company_id, json!({})).await;
    let flow = only_flow(&body);
    assert_eq!(flow["source"]["kind"], "trigger");
    assert_eq!(flow["source"]["subscription_id"], json!(sub));
    assert_eq!(flow["admission"]["decision"], "task_admitted");
    assert_eq!(flow["admission"]["task"]["title"], "Nightly triage");
    assert_eq!(
        flow["stage"], "awaiting_run",
        "an admitted task with no run waits on a worker"
    );
    assert_eq!(flow["next_action"]["kind"], "start_run");
    let task_id: Uuid =
        serde_json::from_value(flow["admission"]["task_id"].clone()).expect("task id");

    insert_run(&pool, company_id, task_id, "error", 60).await;
    let body = flows(&pool, company_id, json!({})).await;
    let flow = only_flow(&body);
    assert_eq!(flow["stage"], "run_failed");
    assert_eq!(flow["run"]["latest"]["finished"], true);
    assert_eq!(flow["next_action"]["kind"], "review_run");

    insert_run(&pool, company_id, task_id, "success", 0).await;
    let body = flows(&pool, company_id, json!({})).await;
    let flow = only_flow(&body);
    assert_eq!(flow["run"]["total"], 2);
    assert_eq!(
        flow["stage"], "completed",
        "the latest run decides the stage, and nothing was owed outbound"
    );
    assert_eq!(flow["next_action"], Value::Null);
    assert_eq!(body["stage_counts"]["completed"], 1);

    let other = flows(&pool, other_company, json!({})).await;
    assert_eq!(
        other["flows"].as_array().map(Vec::len),
        Some(1),
        "each company sees only its own receipts"
    );
    assert_ne!(
        other["flows"][0]["source"]["receipt_id"],
        flow["source"]["receipt_id"]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn trigger_errors_surface_as_receipt_failures(pool: PgPool) {
    let company_id = seed_company(&pool, "automation-flow-error").await;
    let sub = seed_create_task_sub(&pool, company_id).await;
    sqlx::query(
        r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
           VALUES ($1, $2, 'error', '{"error":"connector timed out","code":"trigger_receipt_failed"}')"#,
    )
    .bind(company_id)
    .bind(sub)
    .execute(&pool)
    .await
    .expect("error row");

    let body = flows(&pool, company_id, json!({ "attention": true })).await;
    let flow = only_flow(&body);
    assert_eq!(flow["stage"], "receipt_failed");
    assert_eq!(flow["admission"]["decision"], "refused");
    assert_eq!(flow["source"]["error"], "connector timed out");
    assert_eq!(flow["next_action"]["kind"], "fix_trigger");
    assert_eq!(
        flow["next_action"]["subject"]["subscription_id"],
        json!(sub)
    );
}

struct NoticeFixture {
    company_id: Uuid,
    subscription_id: Uuid,
    target_id: Uuid,
}

async fn seed_notice(pool: &PgPool) -> NoticeFixture {
    let company_id = seed_company(pool, "automation-flow-notice").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks (company_id, title, specification, display_number) VALUES ($1, 'Ops', 'ops thread', 1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("task");
    let thread_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_gateway_threads
               (company_id, platform, external_workspace_id, external_thread_id, task_id)
           VALUES ($1, 'slack', 'T-1', 'C-ops', $2) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("thread");
    sqlx::query(
        r#"INSERT INTO company_connectors (company_id, connector_key, label, provider_key, policy, status)
           VALUES ($1, 'slack-ops', 'Slack ops', 'slack', '{"outbound_enabled":true}'::jsonb, 'connected')"#,
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("connector");
    let target_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_operator_notice_targets (company_id, thread_id, label, registered_by)
           VALUES ($1, $2, 'Ops channel', 'owner') RETURNING id"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .fetch_one(pool)
    .await
    .expect("target");
    let subscription_id = seed_create_task_sub(pool, company_id).await;
    NoticeFixture {
        company_id,
        subscription_id,
        target_id,
    }
}

fn notify_eval(target_id: Uuid) -> CheckEvaluation {
    let spec = TriggerCheckSpec::parse(&json!({
        "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
        "probe": { "kind": "ledger_count", "query": "approvals_pending", "args": { "older_than_hours": 4 } },
        "escalate_when": { "op": "gt", "value": 0 },
        "notify": { "target_id": target_id }
    }))
    .expect("spec");
    let probe = ProbeResult {
        count: 2,
        fingerprint: fingerprint_ids(["a", "b"]),
    };
    let checked_at = Utc::now();
    let decision = decide(
        &spec,
        Ok(&probe),
        &CheckState::default(),
        checked_at.timestamp(),
    );
    CheckEvaluation {
        spec,
        probe: Some(probe),
        decision,
        checked_at,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn notice_receipt_follows_its_outbox_row_to_delivery(pool: PgPool) {
    let fx = seed_notice(&pool).await;
    let notice = deliver_check_notice(
        &pool,
        fx.company_id,
        fx.subscription_id,
        "Approvals are piling up",
        &notify_eval(fx.target_id),
    )
    .await
    .expect("notice queued");
    let outbox_id: Uuid =
        serde_json::from_value(notice["gateway"]["outbox_id"].clone()).expect("outbox id");

    let body = flows(&pool, fx.company_id, json!({ "source": "trigger" })).await;
    let flow = only_flow(&body);
    assert_eq!(flow["admission"]["decision"], "notice_only");
    assert_eq!(flow["stage"], "delivery_pending");
    assert_eq!(flow["delivery"]["total"], 1);
    assert_eq!(flow["delivery"]["outbound"][0]["id"], json!(outbox_id));
    assert_eq!(flow["delivery"]["outbound"][0]["platform"], "slack");

    sqlx::query(
        r#"UPDATE company_gateway_outbox
           SET status = 'failed', claimed_by = 'slack-worker', claim_token = gen_random_uuid(),
               claimed_at = now(), claim_expires_at = now() + interval '5 minutes',
               last_error = 'channel_not_found'
           WHERE id = $1"#,
    )
    .bind(outbox_id)
    .execute(&pool)
    .await
    .expect("fail outbox row");
    let body = flows(&pool, fx.company_id, json!({ "attention": true })).await;
    let flow = only_flow(&body);
    assert_eq!(flow["stage"], "delivery_failed");
    assert_eq!(
        flow["delivery"]["outbound"][0]["last_error"],
        "channel_not_found"
    );
    assert_eq!(flow["next_action"]["kind"], "inspect_outbox");
    assert_eq!(
        flow["next_action"]["subject"]["outbox_id"],
        json!(outbox_id)
    );
}

async fn insert_inbound(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    task_id: Uuid,
    message_id: &str,
    age_secs: i64,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_gateway_events
               (company_id, thread_id, task_id, direction, event_type, platform,
                external_message_id, idempotency_key, actor, created_at)
           VALUES ($1, $2, $3, 'inbound', 'message_received', 'discord', $4, $5, 'user-1',
                   now() - make_interval(secs => $6::double precision))
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(message_id)
    .bind(format!("test:{message_id}"))
    .bind(age_secs as f64)
    .fetch_one(pool)
    .await
    .expect("inbound event")
}

#[sqlx::test(migrations = "./migrations")]
async fn gateway_receipt_owns_only_work_before_the_next_message(pool: PgPool) {
    let company_id = seed_company(&pool, "automation-flow-gateway").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks (company_id, title, specification, display_number) VALUES ($1, 'Discord conversation', 'thread', 1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("task");
    let thread_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_gateway_threads
               (company_id, platform, external_workspace_id, external_thread_id, task_id)
           VALUES ($1, 'discord', 'G-1', 'chan-1', $2) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("thread");
    let connector_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_connectors (company_id, connector_key, label, provider_key, policy, status)
           VALUES ($1, 'discord', 'Discord', 'discord', '{"outbound_enabled":true}'::jsonb, 'connected') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("connector");

    let first = insert_inbound(&pool, company_id, thread_id, task_id, "m-1", 600).await;
    // The reply to the first message: a successful run and a delivered message.
    insert_run(&pool, company_id, task_id, "success", 500).await;
    sqlx::query(
        r#"INSERT INTO company_gateway_outbox
               (company_id, thread_id, task_id, connector_id, platform, external_workspace_id,
                external_thread_id, body, idempotency_key, status, claimed_by, claim_token,
                claimed_at, claim_expires_at, delivered_at, created_at)
           VALUES ($1, $2, $3, $4, 'discord', 'G-1', 'chan-1', 'On it.', 'reply-1', 'delivered',
                   'discord-worker', gen_random_uuid(), now(), now() + interval '5 minutes', now(),
                   now() - interval '400 seconds')"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(connector_id)
    .execute(&pool)
    .await
    .expect("outbox row");
    let second = insert_inbound(&pool, company_id, thread_id, task_id, "m-2", 60).await;

    let body = flows(&pool, company_id, json!({ "source": "gateway" })).await;
    let flows = body["flows"].as_array().expect("flows");
    assert_eq!(flows.len(), 2, "{body:#}");
    let by_receipt = |id: Uuid| {
        flows
            .iter()
            .find(|flow| flow["source"]["receipt_id"] == json!(id))
            .expect("flow for receipt")
    };
    let first_flow = by_receipt(first);
    assert_eq!(first_flow["stage"], "delivered");
    assert_eq!(first_flow["run"]["total"], 1);
    assert_eq!(first_flow["delivery"]["total"], 1);
    let second_flow = by_receipt(second);
    assert_eq!(
        second_flow["stage"], "awaiting_run",
        "the earlier reply belongs to the earlier message, not this one"
    );
    assert_eq!(second_flow["run"]["total"], 0);
    assert_eq!(second_flow["delivery"]["total"], 0);
}
