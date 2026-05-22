//! Poll/schedule trigger delivery: creates tasks from `action_type = create_task` subscriptions.
//!
//! `filter_spec.interval_sec` — seconds between runs (default 300, minimum 30).
//! `action_payload` — `{ "title", "specification"?, "owner_persona"?, "checked_out_by"?, "priority"? }`.

use chrono::Utc;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::next_task_display_number_tx;

#[derive(sqlx::FromRow)]
struct TriggerSubRow {
    id: Uuid,
    company_id: Uuid,
    trigger_kind: String,
    action_type: String,
    action_payload: SqlxJson<Value>,
    filter_spec: SqlxJson<Value>,
    last_delivered_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn log_delivery(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    outcome: &str,
    detail: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(company_id)
    .bind(subscription_id)
    .bind(outcome)
    .bind(SqlxJson(detail))
    .execute(pool)
    .await;
}

async fn emit_governance_trigger(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    action: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'trigger_worker', $2, 'trigger_subscription', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(subscription_id.to_string())
    .bind(SqlxJson(payload))
    .execute(pool)
    .await;
}

pub async fn trigger_subscription_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let subs = sqlx::query_as::<_, TriggerSubRow>(
        r#"SELECT id, company_id, trigger_kind, action_type, action_payload, filter_spec, last_delivered_at
           FROM company_trigger_subscriptions
           WHERE status = 'active'
             AND trigger_kind IN ('poll', 'schedule')
           ORDER BY updated_at ASC
           LIMIT 25"#,
    )
    .fetch_all(pool)
    .await?;

    for s in subs {
        let interval_sec = s
            .filter_spec
            .0
            .get("interval_sec")
            .and_then(|v| v.as_u64())
            .unwrap_or(300)
            .max(30);
        if let Some(last) = s.last_delivered_at {
            if last + chrono::Duration::seconds(interval_sec as i64) > Utc::now() {
                continue;
            }
        }

        if s.action_type.trim().to_ascii_lowercase() != "create_task" {
            log_delivery(
                pool,
                s.company_id,
                s.id,
                "skipped",
                json!({ "reason": "unsupported_action_type", "action_type": s.action_type }),
            )
            .await;
            continue;
        }

        let title = s
            .action_payload
            .0
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Trigger task")
            .trim()
            .to_string();
        if title.is_empty() {
            log_delivery(
                pool,
                s.company_id,
                s.id,
                "skipped",
                json!({ "reason": "empty_title" }),
            )
            .await;
            continue;
        }
        let spec = s
            .action_payload
            .0
            .get("specification")
            .and_then(|v| v.as_str())
            .unwrap_or("Automated task from connector trigger subscription.")
            .to_string();
        let owner = s
            .action_payload
            .0
            .get("owner_persona")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string);
        let checked = s
            .action_payload
            .0
            .get("checked_out_by")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string);
        let priority = s
            .action_payload
            .0
            .get("priority")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .clamp(-1000, 1000) as i32;

        let mut tx: Transaction<'_, Postgres> = pool.begin().await?;
        let display_n = next_task_display_number_tx(&mut tx, s.company_id).await?;

        let insert_res: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
                  specification, workspace_attachment_paths, capability_refs,
                  owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
                  blocked_by_task_id, due_at, display_number, priority)
               VALUES ($1, NULL, NULL, $2::jsonb, $3, $4, '[]'::jsonb, '[]'::jsonb, $5, $6, NULL, NULL, NULL, NULL, $7, $8)
               RETURNING id"#,
        )
        .bind(s.company_id)
        .bind(json!([]))
        .bind(&title)
        .bind(&spec)
        .bind(&owner)
        .bind(&checked)
        .bind(display_n)
        .bind(priority)
        .fetch_one(&mut *tx)
        .await;

        match insert_res {
            Ok(task_id) => {
                tx.commit().await?;
                sqlx::query(
                    r#"UPDATE company_trigger_subscriptions
                       SET last_delivered_at = now(), last_error = NULL, updated_at = now()
                       WHERE id = $1"#,
                )
                .bind(s.id)
                .execute(pool)
                .await?;
                log_delivery(
                    pool,
                    s.company_id,
                    s.id,
                    "success",
                    json!({
                        "task_id": task_id,
                        "title": title,
                        "trigger_kind": s.trigger_kind,
                    }),
                )
                .await;
                emit_governance_trigger(
                    pool,
                    s.company_id,
                    s.id,
                    "trigger_delivered",
                    json!({ "task_id": task_id, "title": title }),
                )
                .await;
                tracing::info!(
                    target: "hsm_trigger_delivery",
                    subscription_id = %s.id,
                    company_id = %s.company_id,
                    task_id = %task_id,
                    "delivered trigger → task"
                );
            }
            Err(e) => {
                let _ = tx.rollback().await;
                let msg = e.to_string();
                sqlx::query(
                    r#"UPDATE company_trigger_subscriptions
                       SET last_error = $2, updated_at = now()
                       WHERE id = $1"#,
                )
                .bind(s.id)
                .bind(&msg)
                .execute(pool)
                .await?;
                log_delivery(pool, s.company_id, s.id, "error", json!({ "error": msg })).await;
                emit_governance_trigger(
                    pool,
                    s.company_id,
                    s.id,
                    "trigger_delivery_failed",
                    json!({ "error": msg }),
                )
                .await;
                tracing::warn!(
                    target: "hsm_trigger_delivery",
                    subscription_id = %s.id,
                    error = %msg,
                    "trigger delivery failed"
                );
            }
        }
    }

    Ok(())
}
