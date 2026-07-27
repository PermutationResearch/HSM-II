use axum::extract::{Path, State};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::receipts;
use crate::company_os::run_execution_events::{self, AppendRunEventBody};
use crate::console::ConsoleState;

async fn append_event(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    event_type: &str,
    phase: &str,
    payload: serde_json::Value,
) {
    run_execution_events::append(
        pool,
        run_id,
        company_id,
        Some(task_id),
        &AppendRunEventBody {
            event_type: event_type.into(),
            phase: Some(phase.into()),
            lane: None,
            backend: None,
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(payload),
        },
    )
    .await
    .expect("append execution event");
}

#[sqlx::test(migrations = "./migrations")]
async fn unified_receipts_mask_every_pending_run_payload(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-pending-mask','Receipt pending mask') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Pending receipt task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed task");
    let pending_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed pending run");
    append_event(
        &pool,
        company_id,
        pending_run_id,
        task_id,
        "external_adapter_runner_completed",
        "complete",
        json!({"summary":"TERMINAL_SECRET","message":"TERMINAL_SECRET"}),
    )
    .await;
    append_event(
        &pool,
        company_id,
        pending_run_id,
        task_id,
        "tool_result",
        "tool",
        json!({"result":"NONTERMINAL_SECRET"}),
    )
    .await;
    let ordinary_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,meta) VALUES($1,$2,'running','{"task_lifecycle_authority":"none","result_classification":"observational_nonterminal"}'::jsonb) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed ordinary run");
    append_event(
        &pool,
        company_id,
        ordinary_run_id,
        task_id,
        "tool_result",
        "tool",
        json!({"result":"VISIBLE_CONTROL"}),
    )
    .await;
    sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
        .bind(pending_run_id)
        .execute(&pool)
        .await
        .expect("stage pending run");

    let state = ConsoleState::new("/tmp/hsm-unified-receipts".into(), Some(pool));
    let response = receipts(State(state), Path(company_id))
        .await
        .expect("load unified receipts")
        .0;
    let items = response["receipts"].as_array().expect("receipt array");
    let pending = items
        .iter()
        .filter(|item| item["subject_id"] == pending_run_id.to_string())
        .collect::<Vec<_>>();
    assert_eq!(pending.len(), 2);
    for item in &pending {
        assert_eq!(
            item["payload"],
            json!({
                "external_close_required": true,
                "result_withheld_until_settlement": true,
            })
        );
        let encoded = item.to_string();
        assert!(!encoded.contains("TERMINAL_SECRET"));
        assert!(!encoded.contains("NONTERMINAL_SECRET"));
    }
    let terminal = pending
        .iter()
        .find(|item| item["kind"] == "execution_settlement_pending")
        .expect("masked terminal event");
    assert_eq!(terminal["phase"], "settlement_pending");
    let nonterminal = pending
        .iter()
        .find(|item| item["kind"] == "tool_result")
        .expect("masked nonterminal event");
    assert_eq!(nonterminal["phase"], "tool");

    let ordinary = items
        .iter()
        .find(|item| item["subject_id"] == ordinary_run_id.to_string())
        .expect("ordinary run receipt");
    assert_eq!(ordinary["payload"]["result"], "VISIBLE_CONTROL");
}
