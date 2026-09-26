//! Bounded, supervised delivery of completed tools to idle AgentChat threads.
//! The journal owns results; NOTIFY only reduces the time to the next sweep.
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::agent_chat_continuation::{self, ContinuationAuthority};
use super::run_execution_events::{append_guarded_idempotent_tx, AppendRunEventBody};
use crate::console::ConsoleState;

const REFUSED: &str = "authored_agent_chat_continuation_refused";

fn automatic_result_refusal(status: &str, result: &Value) -> Option<&'static str> {
    if status != "success" {
        return Some("source_run_did_not_succeed");
    }
    match serde_json::from_value::<hsm_agent_tools::ToolExecution>(result.clone()) {
        Ok(execution) if !execution.requires_reconciliation() => None,
        _ => Some("tool_result_requires_reconciliation"),
    }
}

async fn refuse_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    run: Uuid,
    reason: &str,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3 AND origin='system')")
        .bind(company).bind(REFUSED).bind(run.to_string()).fetch_one(&mut **tx).await?;
    if !exists {
        super::system_receipts::insert_tx(
            tx,
            company,
            "agent_chat_completion",
            REFUSED,
            "agent_run",
            &run.to_string(),
            json!({"source_run_id":run,"reason":reason,
                "recovery":"explicit_authenticated_obtain"}),
            "warning",
        )
        .await?;
    }
    Ok(())
}

/// Competes with live provider delivery under the exact same parent run lock.
/// Queue publication and the alternate delivery claim commit atomically.
async fn prepare(
    pool: &PgPool,
    company: Uuid,
    run: Uuid,
) -> Result<Option<(Uuid, ContinuationAuthority)>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company).await?;
    // Take the company-wide mutation authority lock before any row lock, in
    // the same order HTTP mutation handlers use it (see agent_runs.rs), so
    // this sweep's row lock below cannot deadlock against a concurrent
    // handler that already holds the advisory lock and wants this row.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    .map_err(|(_, body)| sqlx::Error::Protocol(body.0.to_string()))?;
    // Operator chat has no task, so its canonical lock order starts here.
    let source: Option<(String, Value)> = sqlx::query_as(
        "SELECT status,meta FROM agent_runs WHERE company_id=$1 AND id=$2 AND external_system='operator-chat' AND task_id IS NULL FOR UPDATE",
    ).bind(company).bind(run).fetch_optional(&mut *tx).await?;
    let Some((status, meta)) = source else {
        return Ok(None);
    };
    if !matches!(status.as_str(), "success" | "error" | "cancelled") {
        return Ok(None);
    }
    let Some(thread) = meta
        .get("thread_id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
    else {
        return Ok(None);
    };
    let landings: Vec<(Uuid, Value, Option<String>)> = sqlx::query_as(
        "SELECT event.id,event.payload,event.tool_name FROM run_execution_events event
         WHERE event.company_id=$1 AND event.run_id=$2 AND event.event_type='tool_result_landed'
           AND NOT EXISTS(SELECT 1 FROM run_execution_events claim WHERE claim.company_id=$1 AND claim.run_id=$2
             AND claim.event_type='tool_result_delivery_claimed' AND claim.payload->>'landing_event_id'=event.id::text)
         ORDER BY event.event_seq LIMIT 64",
    ).bind(company).bind(run).fetch_all(&mut *tx).await?;
    for (landing, payload, tool) in landings {
        // Full exact output remains in the landing. A bounded preview plus its
        // authoritative reference prevents an oversized result stranding work.
        let rendered = payload["result"].to_string();
        let preview: String = rendered.chars().take(12_000).collect();
        let content = json!({"landing_event_id":landing,"source_run_id":run,
            "tool":tool,"result_preview":preview,"truncated":rendered.chars().count()>12_000})
        .to_string();
        let input = super::agent_chat_queue::enqueue_tx(
            &mut tx,
            company,
            thread,
            "agent_chat_completion",
            "tool",
            &content,
            &format!("detached-landing:{landing}"),
        )
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
        append_guarded_idempotent_tx(
            &mut tx,
            run,
            company,
            None,
            &AppendRunEventBody {
                event_type: "tool_result_delivery_claimed".into(),
                phase: Some("completed".into()),
                lane: Some("detached_tool".into()),
                backend: Some("company_os".into()),
                model: None,
                tool_name: tool,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(
                    json!({"idempotency_key":format!("detached-claim:{landing}"),
                "landing_event_id":landing,"delivery":"queued_input","input_id":input.input_id}),
                ),
            },
        )
        .await?;
        // Typed uncertainty must retain its reconciliation boundary when the
        // journal result becomes chat input. Never invite an automatic replay.
        if let Some(reason) = automatic_result_refusal(&status, &payload["result"]) {
            refuse_tx(&mut tx, company, run, reason).await?;
        }
    }
    if status != "success" {
        refuse_tx(&mut tx, company, run, "source_run_did_not_succeed").await?;
    }
    // A normal obtain may already have consumed the queued delivery.
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM run_execution_events claim JOIN agent_chat_inputs input
          ON input.company_id=claim.company_id AND input.id::text=claim.payload->>'input_id'
         WHERE claim.company_id=$1 AND claim.run_id=$2 AND claim.event_type='tool_result_delivery_claimed'
           AND claim.payload->>'delivery'='queued_input' AND input.state='pending')",
    ).bind(company).bind(run).fetch_one(&mut *tx).await?;
    if !pending {
        tx.commit().await?;
        return Ok(None);
    }
    // A refused source may still produce later landings. Publish those inputs
    // above, but leave their execution to an authenticated obtain.
    let refused: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action=$2
         AND subject_id=$3 AND origin='system')",
    )
    .bind(company)
    .bind(REFUSED)
    .bind(run.to_string())
    .fetch_one(&mut *tx)
    .await?;
    if refused {
        tx.commit().await?;
        return Ok(None);
    }
    // Preserve queue publication even if current authority has been revoked.
    sqlx::query("SAVEPOINT continuation_authority")
        .execute(&mut *tx)
        .await?;
    let authority =
        match agent_chat_continuation::revalidate_tx(&mut tx, company, run, thread).await {
            Ok(authority) => authority,
            Err(error) => {
                sqlx::query("ROLLBACK TO SAVEPOINT continuation_authority")
                    .execute(&mut *tx)
                    .await?;
                refuse_tx(&mut tx, company, run, &error.to_string()).await?;
                tx.commit().await?;
                return Ok(None);
            }
        };
    tx.commit().await?;
    Ok(Some((thread, authority)))
}

async fn tick(state: &ConsoleState) -> Result<(), sqlx::Error> {
    let Some(pool) = state.company_db.as_ref() else {
        return Ok(());
    };
    let discovery = state.company_db_reconciliation.as_ref().unwrap_or(pool);
    let orphan_companies: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT company_id FROM company_os_background_jobs
         WHERE state IN ('scheduled','running') AND owner_instance_id IS NOT NULL
           AND lease_expires_at <= clock_timestamp() LIMIT 16",
    )
    .fetch_all(discovery)
    .await?;
    for company in orphan_companies {
        // One company's reconcile failure must not abort the sweep for every
        // other tenant, nor block the AgentChat continuation processing
        // below: log and move on to the next company.
        if let Err(error) = super::background_jobs::reconcile_orphans(pool, company).await {
            tracing::warn!(%company, %error, "background job orphan reconciliation failed");
        }
    }
    let parents: Vec<(Uuid,Uuid)> = sqlx::query_as(
        "SELECT DISTINCT event.company_id,event.run_id FROM run_execution_events event
         JOIN agent_runs run ON run.company_id=event.company_id AND run.id=event.run_id
         WHERE event.event_type='tool_result_landed' AND run.external_system='operator-chat'
           AND run.task_id IS NULL AND run.status IN ('success','error','cancelled')
           AND (NOT EXISTS(SELECT 1 FROM run_execution_events claim WHERE claim.company_id=event.company_id
                 AND claim.run_id=event.run_id AND claim.event_type='tool_result_delivery_claimed'
                 AND claim.payload->>'landing_event_id'=event.id::text)
             OR (NOT EXISTS(SELECT 1 FROM governance_events refusal WHERE refusal.company_id=event.company_id
                 AND refusal.action=$1 AND refusal.subject_id=event.run_id::text AND refusal.origin='system')
               AND EXISTS(SELECT 1 FROM run_execution_events claim JOIN agent_chat_inputs input
                 ON input.company_id=claim.company_id AND input.id::text=claim.payload->>'input_id'
               WHERE claim.company_id=event.company_id AND claim.run_id=event.run_id
                 AND claim.event_type='tool_result_delivery_claimed' AND claim.payload->>'landing_event_id'=event.id::text
                 AND claim.payload->>'delivery'='queued_input' AND input.state='pending')))
         ORDER BY event.company_id,event.run_id LIMIT 16",
    ).bind(REFUSED).fetch_all(discovery).await?;
    for (company, source) in parents {
        // A persistently-erroring source must not starve every other run
        // behind it in this bounded, ordered discovery batch: log and skip
        // to the next one instead of aborting the whole tick.
        let prepared = match prepare(pool, company, source).await {
            Ok(prepared) => prepared,
            Err(error) => {
                tracing::warn!(%company, %source, %error, "AgentChat completion prepare failed");
                continue;
            }
        };
        if let Some((thread, authority)) = prepared {
            let response = super::http_companies::obtain_completed_tool_input(
                state, company, thread, authority,
            )
            .await;
            if !response.status().is_success()
                && response.status() != axum::http::StatusCode::CONFLICT
            {
                let mut tx =
                    company_os_core::database::begin_tenant_transaction(pool, company).await?;
                super::run_execution_events::ensure_append_allowed_tx(
                    &mut tx, source, company, None,
                )
                .await?;
                refuse_tx(
                    &mut tx,
                    company,
                    source,
                    &format!("continuation execution returned {}", response.status()),
                )
                .await?;
                tx.commit().await?;
            }
        }
    }
    Ok(())
}

pub fn start(state: ConsoleState) -> Option<tokio::task::JoinHandle<()>> {
    state.company_db.as_ref()?;
    const NAME: &str = super::work_wake::AGENT_CHAT.worker();
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let state = state.clone();
            async move {
                loop {
                    match tick(&state).await {
                        Ok(()) => super::worker_supervisor::heartbeat(NAME),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                NAME,
                                "agent_chat_completion_failed",
                            );
                            tracing::warn!(%error,"AgentChat completion sweep failed");
                        }
                    }
                    super::worker_supervisor::wait_for_work(
                        NAME,
                        std::time::Duration::from_secs(30),
                    )
                    .await;
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncertain_or_malformed_results_cannot_start_automatic_continuations() {
        let confirmed = serde_json::to_value(hsm_agent_tools::ToolExecution::text("done")).unwrap();
        assert_eq!(automatic_result_refusal("success", &confirmed), None);
        let uncertain =
            serde_json::to_value(hsm_agent_tools::ToolExecution::unknown("owner lost")).unwrap();
        assert_eq!(
            automatic_result_refusal("success", &uncertain),
            Some("tool_result_requires_reconciliation")
        );
        assert_eq!(
            automatic_result_refusal("success", &json!({})),
            Some("tool_result_requires_reconciliation")
        );
    }

    #[test]
    fn failed_and_cancelled_sources_require_authenticated_obtain() {
        let result = serde_json::to_value(hsm_agent_tools::ToolExecution::text("done")).unwrap();
        for status in ["error", "cancelled"] {
            assert_eq!(
                automatic_result_refusal(status, &result),
                Some("source_run_did_not_succeed")
            );
        }
    }
}
