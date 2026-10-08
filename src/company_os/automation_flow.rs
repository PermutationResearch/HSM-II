//! Server-authoritative automation flow projection.
//!
//! One row per inbound automation receipt — a trigger delivery (schedule, poll,
//! webhook, manual) or a governed gateway inbound message — joined to what came
//! of it: the task it admitted, that task's latest run, and the outbound
//! messages queued for it, with a derived stage and the operator's next action.
//!
//! This module owns no mutation and creates no queue. It reads the existing
//! ledgers (`company_trigger_delivery_log`, `company_gateway_events`, `tasks`,
//! `agent_runs`, `company_gateway_outbox`) in one PostgreSQL statement, so every
//! section of a flow is observed under one MVCC snapshot. Run terminality comes
//! only from [`RunStatus::is_finished`](super::run_status::RunStatus::is_finished).
//!
//! Attribution windows: a trigger delivery creates its own task, so every run
//! and outbound row on that task after the receipt belongs to it. A gateway
//! thread reuses one task across messages, so a gateway receipt owns the runs
//! and outbound rows between it and the next inbound message on the same task.
//! A trigger `notified` receipt owns exactly the outbox row its notice queued.

use std::collections::BTreeMap;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::run_status::RunStatus;
use super::work_package_governance::redact_secret_text;
use super::{db_err, no_db, verify_company};

pub const AUTOMATION_FLOW_SCHEMA: &str = "hsm.company_os.automation_flow.v1";
const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;
/// Outbound rows listed per flow; `outbound_total` carries the full count.
const OUTBOUND_PAGE: i64 = 5;
const MAX_TEXT_CHARS: usize = 500;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/automation/flows",
        get(get_automation_flows),
    )
}

/// Where a flow is now. Ordered roughly by how soon an operator must act.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FlowStage {
    /// The trigger delivery itself errored; nothing was admitted.
    ReceiptFailed,
    /// A queued outbound message failed at the gateway worker.
    DeliveryFailed,
    /// A run on the admitted task ended in error or was cancelled.
    RunFailed,
    /// The receipt names a task that no longer exists.
    TaskMissing,
    /// An outbound notice waits on a human approval.
    AwaitingApproval,
    /// The latest run handed off to an operator (`waiting`).
    AwaitingOperator,
    /// The task was admitted and is open, but no run has started.
    AwaitingRun,
    /// A notice says it was queued, but its outbox row cannot be found.
    DeliveryUntracked,
    /// The latest run is live (or parked, or owes settlement).
    Running,
    /// Outbound is queued or claimed and not yet delivered.
    DeliveryPending,
    /// The gateway worker confirmed delivery.
    Delivered,
    /// Work finished and nothing was owed outbound.
    Completed,
    /// A human rejected the outbound notice; nothing was sent.
    DeliveryRejected,
    /// A quiet proactive check: nothing to do, by design.
    Quiet,
    /// Interval/dedupe/inactive skip: nothing to do, by design.
    Skipped,
}

impl FlowStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReceiptFailed => "receipt_failed",
            Self::DeliveryFailed => "delivery_failed",
            Self::RunFailed => "run_failed",
            Self::TaskMissing => "task_missing",
            Self::AwaitingApproval => "awaiting_approval",
            Self::AwaitingOperator => "awaiting_operator",
            Self::AwaitingRun => "awaiting_run",
            Self::DeliveryUntracked => "delivery_untracked",
            Self::Running => "running",
            Self::DeliveryPending => "delivery_pending",
            Self::Delivered => "delivered",
            Self::Completed => "completed",
            Self::DeliveryRejected => "delivery_rejected",
            Self::Quiet => "quiet",
            Self::Skipped => "skipped",
        }
    }

    /// Whether an operator has something to do for this flow now.
    pub(crate) fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::ReceiptFailed
                | Self::DeliveryFailed
                | Self::RunFailed
                | Self::TaskMissing
                | Self::AwaitingApproval
                | Self::AwaitingOperator
                | Self::AwaitingRun
                | Self::DeliveryUntracked
        )
    }

    /// The operator's next action, or `None` when the flow needs nothing.
    fn next_action(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::ReceiptFailed => (
                "fix_trigger",
                "Read the trigger error, fix the subscription, then deliver it manually.",
            ),
            Self::DeliveryFailed => (
                "inspect_outbox",
                "Read the outbox error and resend once the connector is healthy.",
            ),
            Self::RunFailed => (
                "review_run",
                "Open the failed run's story and decide whether to retry the task.",
            ),
            Self::TaskMissing => (
                "inspect_task",
                "The admitted task no longer exists; check the task ledger.",
            ),
            Self::AwaitingApproval => (
                "decide_approval",
                "Approve or reject the pending outbound message.",
            ),
            Self::AwaitingOperator => (
                "answer_run",
                "The run handed off to an operator; review it and respond.",
            ),
            Self::AwaitingRun => (
                "start_run",
                "Assign or check out the task so a worker runs it.",
            ),
            Self::DeliveryUntracked => (
                "inspect_outbox",
                "The notice reports a queued message the outbox no longer holds.",
            ),
            Self::Running => ("watch_run", "A worker is on it; follow the run story."),
            Self::DeliveryPending => (
                "watch_delivery",
                "Waiting for the gateway worker to claim and deliver the message.",
            ),
            Self::Delivered
            | Self::Completed
            | Self::DeliveryRejected
            | Self::Quiet
            | Self::Skipped => return None,
        })
    }
}

/// Outbox status of the most recent outbound row a flow owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutboundState {
    Pending,
    Delivered,
    Failed,
}

impl OutboundState {
    fn parse(status: &str) -> Option<Self> {
        match status {
            "queued" | "claimed" => Some(Self::Pending),
            "delivered" => Some(Self::Delivered),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The facts a stage is derived from, already read from the ledgers.
#[derive(Clone, Debug)]
pub(crate) struct FlowFacts<'a> {
    /// `company_trigger_delivery_log.outcome`, or `admitted` for gateway receipts.
    pub receipt_outcome: &'a str,
    /// `notice.status` on a trigger `notified` receipt.
    pub notice_status: Option<&'a str>,
    /// The receipt names a task.
    pub task_expected: bool,
    /// The named task's `state`, when the task exists.
    pub task_state: Option<&'a str>,
    /// `agent_runs.status` of the latest run in the flow's window.
    pub latest_run_status: Option<&'a str>,
    /// Outbox status of the latest outbound row in the flow's window.
    pub latest_outbound: Option<OutboundState>,
}

fn task_is_closed(state: &str) -> bool {
    matches!(state, "done" | "closed" | "cancelled" | "canceled")
}

/// Pure stage derivation. Outbound failure outranks run state: a message the
/// operator believes was sent is the most misleading thing this flow can hide.
pub(crate) fn derive_stage(facts: &FlowFacts<'_>) -> FlowStage {
    match facts.receipt_outcome {
        "error" => return FlowStage::ReceiptFailed,
        "skipped" => return FlowStage::Skipped,
        "quiet" => return FlowStage::Quiet,
        "notified" => {
            return match facts.notice_status {
                Some("approval_required") => FlowStage::AwaitingApproval,
                Some("approval_rejected") => FlowStage::DeliveryRejected,
                _ => match facts.latest_outbound {
                    Some(OutboundState::Delivered) => FlowStage::Delivered,
                    Some(OutboundState::Failed) => FlowStage::DeliveryFailed,
                    Some(OutboundState::Pending) => FlowStage::DeliveryPending,
                    None => FlowStage::DeliveryUntracked,
                },
            }
        }
        _ => {}
    }
    if !facts.task_expected {
        // A successful delivery whose action owns no task (a script run).
        return FlowStage::Completed;
    }
    let Some(task_state) = facts.task_state else {
        return FlowStage::TaskMissing;
    };
    if facts.latest_outbound == Some(OutboundState::Failed) {
        return FlowStage::DeliveryFailed;
    }
    let Some(run_status) = facts.latest_run_status else {
        return if task_is_closed(task_state) {
            FlowStage::Completed
        } else {
            FlowStage::AwaitingRun
        };
    };
    // `agent_runs_status_chk` admits only parseable values; an unknown one is
    // treated as live rather than reported as an outcome it may not be.
    match RunStatus::parse(run_status) {
        Some(RunStatus::Waiting) => FlowStage::AwaitingOperator,
        Some(RunStatus::Error | RunStatus::Cancelled) => FlowStage::RunFailed,
        Some(RunStatus::Success) => match facts.latest_outbound {
            Some(OutboundState::Pending) => FlowStage::DeliveryPending,
            Some(OutboundState::Delivered) => FlowStage::Delivered,
            Some(OutboundState::Failed) => FlowStage::DeliveryFailed,
            None => FlowStage::Completed,
        },
        Some(status) if status.is_finished() => FlowStage::Completed,
        _ => FlowStage::Running,
    }
}

#[derive(Debug, Deserialize)]
struct FlowQuery {
    #[serde(default)]
    limit: Option<i64>,
    /// `all` (default), `trigger`, or `gateway`.
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    subscription_id: Option<Uuid>,
    #[serde(default)]
    task_id: Option<Uuid>,
    /// Only flows whose stage needs an operator.
    #[serde(default)]
    attention: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct FlowRow {
    source_kind: String,
    receipt_id: Uuid,
    received_at: DateTime<Utc>,
    window_end: Option<DateTime<Utc>>,
    subscription_id: Option<Uuid>,
    trigger_kind: Option<String>,
    action_type: Option<String>,
    connector_key: Option<String>,
    outcome: String,
    detail: SqlxJson<Value>,
    task_id: Option<Uuid>,
    platform: Option<String>,
    external_message_id: Option<String>,
    task: Option<SqlxJson<Value>>,
    run_total: i64,
    latest_run: Option<SqlxJson<Value>>,
    outbound: SqlxJson<Value>,
    outbound_total: i64,
}

#[derive(Debug, Deserialize)]
struct RunCell {
    id: Uuid,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    summary: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OutboundCell {
    id: Uuid,
    status: String,
    platform: String,
    created_at: DateTime<Utc>,
    delivered_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TaskCell {
    id: Uuid,
    title: String,
    state: String,
    display_number: Option<i64>,
}

fn bounded_text(value: &str) -> String {
    let redacted = redact_secret_text(value);
    if redacted.chars().count() <= MAX_TEXT_CHARS {
        return redacted;
    }
    let mut cut: String = redacted.chars().take(MAX_TEXT_CHARS).collect();
    cut.push('…');
    cut
}

fn detail_text(detail: &Value, key: &str) -> Option<String> {
    detail.get(key).and_then(Value::as_str).map(bounded_text)
}

const UUID_PATTERN: &str =
    "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";

async fn get_automation_flows(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<FlowQuery>,
) -> Result<Json<Value>, ApiError> {
    // The runtime pool, not the read-only one: the trigger ledgers predate the
    // read-only role's per-table grants.
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    let source = query.source.as_deref().unwrap_or("all");
    if !matches!(source, "all" | "trigger" | "gateway") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "source must be all|trigger|gateway" })),
        ));
    }
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("automation flows", e))?;
    let rows = load_flow_rows(&mut tx, company_id, source, &query, limit).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("automation flows", e))?;

    let page_full = rows.len() as i64 >= limit;
    let mut stage_counts: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut flows = Vec::with_capacity(rows.len());
    for row in rows {
        let (stage, flow) = build_flow(company_id, row);
        if query.attention == Some(true) && !stage.needs_attention() {
            continue;
        }
        *stage_counts.entry(stage.as_str()).or_default() += 1;
        flows.push(flow);
    }
    Ok(Json(json!({
        "schema": AUTOMATION_FLOW_SCHEMA,
        "company_id": company_id,
        "flows": flows,
        "stage_counts": stage_counts,
        "page_full": page_full,
    })))
}

async fn load_flow_rows(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    source: &str,
    query: &FlowQuery,
    limit: i64,
) -> Result<Vec<FlowRow>, ApiError> {
    // One statement is intentional: under READ COMMITTED every CTE and scalar
    // subquery below shares one MVCC snapshot. The trigger ledgers carry no
    // row-level security, so every read filters on company_id explicitly.
    let sql = format!(
        r#"
WITH trigger_receipts AS (
    SELECT 'trigger'::text AS source_kind, log.id AS receipt_id,
           log.created_at AS received_at, NULL::timestamptz AS window_end,
           log.subscription_id, sub.trigger_kind, sub.action_type, sub.connector_key,
           log.outcome, log.detail,
           CASE WHEN log.detail->>'task_id' ~ '{UUID_PATTERN}'
                THEN (log.detail->>'task_id')::uuid END AS task_id,
           CASE WHEN log.detail#>>'{{notice,gateway,outbox_id}}' ~ '{UUID_PATTERN}'
                THEN (log.detail#>>'{{notice,gateway,outbox_id}}')::uuid END AS notice_outbox_id,
           NULL::text AS platform, NULL::text AS external_message_id
      FROM company_trigger_delivery_log log
      JOIN company_trigger_subscriptions sub
        ON sub.id = log.subscription_id AND sub.company_id = log.company_id
     WHERE log.company_id = $1
       AND $2 IN ('all', 'trigger')
       AND ($3::uuid IS NULL OR log.subscription_id = $3)
       AND ($4::uuid IS NULL OR log.detail->>'task_id' = $4::text)
     ORDER BY log.created_at DESC, log.id DESC
     LIMIT $5
),
gateway_receipts AS (
    SELECT 'gateway'::text, ev.id, ev.created_at,
           (SELECT min(later.created_at)
              FROM company_gateway_events later
             WHERE later.company_id = ev.company_id AND later.task_id = ev.task_id
               AND later.direction = 'inbound'
               AND (later.created_at, later.id) > (ev.created_at, ev.id)),
           NULL::uuid, NULL::text, NULL::text, NULL::text,
           'admitted'::text,
           jsonb_build_object('governance_receipt_id', ev.receipt_id,
                              'policy_decision', ev.policy_decision),
           ev.task_id, NULL::uuid, ev.platform, ev.external_message_id
      FROM company_gateway_events ev
     WHERE ev.company_id = $1
       AND ev.direction = 'inbound'
       AND $2 IN ('all', 'gateway')
       AND $3::uuid IS NULL
       AND ($4::uuid IS NULL OR ev.task_id = $4)
     ORDER BY ev.created_at DESC, ev.id DESC
     LIMIT $5
),
page AS (
    SELECT * FROM (
        SELECT * FROM trigger_receipts
        UNION ALL
        SELECT * FROM gateway_receipts
    ) receipts
    ORDER BY received_at DESC, receipt_id DESC
    LIMIT $5
),
windowed AS (
    SELECT page.*,
           -- A notice owns its one outbox row; anything else owns the task's
           -- outbound inside its attribution window.
           (SELECT array_agg(o.id ORDER BY o.created_at DESC, o.id DESC)
              FROM company_gateway_outbox o
             WHERE o.company_id = $1
               AND CASE WHEN page.notice_outbox_id IS NOT NULL
                        THEN o.id = page.notice_outbox_id
                        ELSE page.outcome NOT IN ('notified', 'error', 'skipped', 'quiet')
                             AND o.task_id = page.task_id
                             AND (page.source_kind = 'trigger'
                                  OR o.created_at >= page.received_at)
                             AND o.created_at < COALESCE(page.window_end, 'infinity')
                   END) AS outbound_ids
      FROM page
)
SELECT w.source_kind, w.receipt_id, w.received_at, w.window_end, w.subscription_id,
       w.trigger_kind, w.action_type, w.connector_key, w.outcome, w.detail, w.task_id,
       w.platform, w.external_message_id,
       (SELECT jsonb_build_object('id', t.id, 'title', t.title, 'state', t.state,
                                  'display_number', t.display_number)
          FROM tasks t WHERE t.company_id = $1 AND t.id = w.task_id) AS task,
       (SELECT count(*) FROM agent_runs r
         WHERE r.company_id = $1 AND r.task_id = w.task_id
           AND w.outcome NOT IN ('notified', 'error', 'skipped', 'quiet')
           AND (w.source_kind = 'trigger' OR r.started_at >= w.received_at)
           AND r.started_at < COALESCE(w.window_end, 'infinity')) AS run_total,
       (SELECT jsonb_build_object('id', r.id, 'status', r.status,
                                  'started_at', r.started_at, 'finished_at', r.finished_at,
                                  'summary', r.summary)
          FROM agent_runs r
         WHERE r.company_id = $1 AND r.task_id = w.task_id
           AND w.outcome NOT IN ('notified', 'error', 'skipped', 'quiet')
           AND (w.source_kind = 'trigger' OR r.started_at >= w.received_at)
           AND r.started_at < COALESCE(w.window_end, 'infinity')
         ORDER BY r.started_at DESC, r.id DESC LIMIT 1) AS latest_run,
       COALESCE((SELECT jsonb_agg(jsonb_build_object(
                     'id', o.id, 'status', o.status, 'platform', o.platform,
                     'created_at', o.created_at, 'delivered_at', o.delivered_at,
                     'last_error', o.last_error)
                     ORDER BY o.created_at DESC, o.id DESC)
                   FROM company_gateway_outbox o
                  WHERE o.company_id = $1
                    AND o.id = ANY(w.outbound_ids[1:{OUTBOUND_PAGE}])), '[]'::jsonb) AS outbound,
       COALESCE(cardinality(w.outbound_ids), 0)::bigint AS outbound_total
  FROM windowed w
 ORDER BY w.received_at DESC, w.receipt_id DESC
"#
    );
    sqlx::query_as::<_, FlowRow>(&sql)
        .bind(company_id)
        .bind(source)
        .bind(query.subscription_id)
        .bind(query.task_id)
        .bind(limit)
        .fetch_all(&mut **tx)
        .await
        .map_err(|e| db_err("automation flows", e))
}

fn build_flow(company_id: Uuid, row: FlowRow) -> (FlowStage, Value) {
    let detail = row.detail.0;
    let task: Option<TaskCell> = row
        .task
        .and_then(|cell| serde_json::from_value(cell.0).ok());
    let latest_run: Option<RunCell> = row
        .latest_run
        .and_then(|cell| serde_json::from_value(cell.0).ok());
    let outbound: Vec<OutboundCell> = serde_json::from_value(row.outbound.0).unwrap_or_default();
    let notice_status = detail
        .pointer("/notice/status")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let stage = derive_stage(&FlowFacts {
        receipt_outcome: &row.outcome,
        notice_status: notice_status.as_deref(),
        task_expected: row.task_id.is_some(),
        task_state: task.as_ref().map(|task| task.state.as_str()),
        latest_run_status: latest_run.as_ref().map(|run| run.status.as_str()),
        latest_outbound: outbound
            .first()
            .and_then(|row| OutboundState::parse(&row.status)),
    });

    let flow_id = format!("{}:{}", row.source_kind, row.receipt_id);
    let source = if row.source_kind == "trigger" {
        json!({
            "kind": "trigger",
            "receipt_id": row.receipt_id,
            "received_at": row.received_at,
            "subscription_id": row.subscription_id,
            "trigger_kind": row.trigger_kind,
            "action_type": row.action_type,
            "connector_key": row.connector_key,
            "outcome": row.outcome,
            "delivery_key": detail_text(&detail, "delivery_key"),
            "reason": detail_text(&detail, "reason"),
            "code": detail_text(&detail, "code"),
            "error": detail_text(&detail, "error"),
        })
    } else {
        json!({
            "kind": "gateway",
            "receipt_id": row.receipt_id,
            "received_at": row.received_at,
            "platform": row.platform,
            "external_message_id": row.external_message_id.as_deref().map(bounded_text),
            "outcome": row.outcome,
            "governance_receipt_id": detail.get("governance_receipt_id"),
            "window_end": row.window_end,
        })
    };
    let notice = detail.get("notice").map(|notice| {
        json!({
            "status": notice.get("status"),
            "platform": notice.get("platform"),
            "target_id": notice.get("target_id"),
            "approval_request_id": notice.pointer("/gateway/approval_request_id"),
            "outbox_id": notice.pointer("/gateway/outbox_id"),
        })
    });
    let admission = json!({
        "decision": match row.outcome.as_str() {
            "success" | "admitted" if row.task_id.is_some() => "task_admitted",
            "success" => "no_task_action",
            "notified" => "notice_only",
            "error" => "refused",
            other => other,
        },
        "task_id": row.task_id,
        "task": task.as_ref().map(|task| json!({
            "id": task.id,
            "title": bounded_text(&task.title),
            "state": task.state,
            "display_number": task.display_number,
        })),
    });
    let run = json!({
        "total": row.run_total,
        "latest": latest_run.as_ref().map(|run| {
            let parsed = RunStatus::parse(&run.status);
            json!({
                "id": run.id,
                "status": run.status,
                "finished": parsed.is_some_and(RunStatus::is_finished),
                "started_at": run.started_at,
                "finished_at": run.finished_at,
                "summary": run.summary.as_deref().map(bounded_text),
                "story_href": format!(
                    "/api/company/companies/{company_id}/agent-runs/{}/story",
                    run.id
                ),
            })
        }),
    });
    let delivery = json!({
        "total": row.outbound_total,
        "notice": notice,
        "outbound": outbound.iter().map(|row| json!({
            "id": row.id,
            "status": row.status,
            "platform": row.platform,
            "created_at": row.created_at,
            "delivered_at": row.delivered_at,
            "last_error": row.last_error.as_deref().map(bounded_text),
        })).collect::<Vec<_>>(),
    });
    let next_action = stage.next_action().map(|(kind, label)| {
        let subject = match kind {
            "fix_trigger" => json!({ "subscription_id": row.subscription_id }),
            "review_run" | "answer_run" | "watch_run" => {
                json!({ "run_id": latest_run.as_ref().map(|run| run.id) })
            }
            "decide_approval" => {
                json!({ "approval_request_id": detail.pointer("/notice/gateway/approval_request_id") })
            }
            "inspect_outbox" | "watch_delivery" => {
                json!({ "outbox_id": outbound.first().map(|row| row.id) })
            }
            _ => json!({ "task_id": row.task_id }),
        };
        json!({ "kind": kind, "label": label, "subject": subject })
    });
    let flow = json!({
        "flow_id": flow_id,
        "stage": stage.as_str(),
        "needs_attention": stage.needs_attention(),
        "next_action": next_action,
        "source": source,
        "admission": admission,
        "run": run,
        "delivery": delivery,
    });
    (stage, flow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(outcome: &str) -> FlowFacts<'_> {
        FlowFacts {
            receipt_outcome: outcome,
            notice_status: None,
            task_expected: true,
            task_state: Some("open"),
            latest_run_status: None,
            latest_outbound: None,
        }
    }

    #[test]
    fn receipt_outcomes_without_admission_never_look_at_the_task() {
        for (outcome, stage) in [
            ("error", FlowStage::ReceiptFailed),
            ("skipped", FlowStage::Skipped),
            ("quiet", FlowStage::Quiet),
        ] {
            let mut input = facts(outcome);
            input.latest_run_status = Some("success");
            assert_eq!(derive_stage(&input), stage, "outcome {outcome}");
        }
    }

    #[test]
    fn notified_receipts_follow_approval_then_outbox() {
        let mut input = facts("notified");
        input.notice_status = Some("approval_required");
        assert_eq!(derive_stage(&input), FlowStage::AwaitingApproval);
        input.notice_status = Some("approval_rejected");
        assert_eq!(derive_stage(&input), FlowStage::DeliveryRejected);
        input.notice_status = Some("queued");
        assert_eq!(
            derive_stage(&input),
            FlowStage::DeliveryUntracked,
            "a queued notice with no outbox row must not read as pending"
        );
        input.latest_outbound = Some(OutboundState::Pending);
        assert_eq!(derive_stage(&input), FlowStage::DeliveryPending);
        input.latest_outbound = Some(OutboundState::Failed);
        assert_eq!(derive_stage(&input), FlowStage::DeliveryFailed);
        input.latest_outbound = Some(OutboundState::Delivered);
        assert_eq!(derive_stage(&input), FlowStage::Delivered);
    }

    #[test]
    fn admitted_task_moves_through_run_states() {
        let mut input = facts("success");
        assert_eq!(derive_stage(&input), FlowStage::AwaitingRun);
        input.task_state = Some("done");
        assert_eq!(derive_stage(&input), FlowStage::Completed);
        input.task_state = Some("open");
        for (status, stage) in [
            ("running", FlowStage::Running),
            ("deferred", FlowStage::Running),
            ("settlement_pending", FlowStage::Running),
            ("waiting", FlowStage::AwaitingOperator),
            ("error", FlowStage::RunFailed),
            ("cancelled", FlowStage::RunFailed),
            ("success", FlowStage::Completed),
        ] {
            input.latest_run_status = Some(status);
            assert_eq!(derive_stage(&input), stage, "run status {status}");
        }
    }

    #[test]
    fn successful_run_reports_its_outbound_delivery() {
        let mut input = facts("admitted");
        input.latest_run_status = Some("success");
        input.latest_outbound = Some(OutboundState::Pending);
        assert_eq!(derive_stage(&input), FlowStage::DeliveryPending);
        input.latest_outbound = Some(OutboundState::Delivered);
        assert_eq!(derive_stage(&input), FlowStage::Delivered);
    }

    #[test]
    fn failed_outbound_outranks_a_live_run() {
        let mut input = facts("admitted");
        input.latest_run_status = Some("running");
        input.latest_outbound = Some(OutboundState::Failed);
        assert_eq!(derive_stage(&input), FlowStage::DeliveryFailed);
    }

    #[test]
    fn missing_task_and_taskless_success_are_distinct() {
        let mut input = facts("success");
        input.task_state = None;
        assert_eq!(derive_stage(&input), FlowStage::TaskMissing);
        input.task_expected = false;
        assert_eq!(
            derive_stage(&input),
            FlowStage::Completed,
            "a script-run delivery owns no task"
        );
    }

    #[test]
    fn every_attention_stage_has_a_next_action() {
        let stages = [
            FlowStage::ReceiptFailed,
            FlowStage::DeliveryFailed,
            FlowStage::RunFailed,
            FlowStage::TaskMissing,
            FlowStage::AwaitingApproval,
            FlowStage::AwaitingOperator,
            FlowStage::AwaitingRun,
            FlowStage::DeliveryUntracked,
            FlowStage::Running,
            FlowStage::DeliveryPending,
            FlowStage::Delivered,
            FlowStage::Completed,
            FlowStage::DeliveryRejected,
            FlowStage::Quiet,
            FlowStage::Skipped,
        ];
        for stage in stages {
            if stage.needs_attention() {
                assert!(
                    stage.next_action().is_some(),
                    "{} needs attention but names no action",
                    stage.as_str()
                );
            }
        }
    }

    #[test]
    fn bounded_text_redacts_and_truncates() {
        let long = "x".repeat(MAX_TEXT_CHARS + 10);
        let out = bounded_text(&long);
        assert_eq!(out.chars().count(), MAX_TEXT_CHARS + 1);
        assert!(out.ends_with('…'));
    }
}

#[cfg(test)]
mod db_tests;
