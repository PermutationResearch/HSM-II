//! Read views over the ledgers an instance already writes.
//!
//! - **events**: what reached the agent — direct-channel messages from others
//!   and the wakes recorded for it.
//! - **journal**: what the agent did — its runs, their execution events,
//!   messages it sent, and email it asked to send.
//!
//! Both are projections, not new state. Message bodies are deliberately not
//! included: a body is read through the channel API, so moderation and
//! delayed delivery keep governing it.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

pub(crate) const DEFAULT_LIMIT: i64 = 50;
pub(crate) const MAX_LIMIT: i64 = 200;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct ViewRow {
    pub(crate) at: DateTime<Utc>,
    pub(crate) kind: String,
    pub(crate) id: String,
    pub(crate) actor: String,
    pub(crate) detail: SqlxJson<Value>,
}

pub(crate) async fn events_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
    agent_name: &str,
    before: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ViewRow>, sqlx::Error> {
    sqlx::query_as(
        r#"(SELECT m.created_at AS at, 'message'::text AS kind, m.id::text AS id,
                   m.sender AS actor,
                   jsonb_build_object('channel_id', m.channel_id, 'sequence', m.sequence,
                                      'reply_to_message_id', m.reply_to_message_id) AS detail
            FROM agent_channel_messages m
            JOIN agent_channels c
              ON c.company_id=m.company_id AND c.id=m.channel_id AND c.kind='direct'
            JOIN agent_channel_members mem
              ON mem.company_id=c.company_id AND mem.channel_id=c.id AND mem.principal=$2
            WHERE m.company_id=$1 AND m.sender<>$2
              AND m.deliver_at<=clock_timestamp() AND m.created_at<$4)
           UNION ALL
           (SELECT w.created_at, 'wake', w.id::text, w.created_by,
                   jsonb_build_object('source', w.source, 'source_ref', w.source_ref,
                                      'reason', w.reason, 'wake_at', w.wake_at,
                                      'status', w.status, 'task_id', w.fired_task_id)
            FROM company_agent_wakes w
            WHERE w.company_id=$1 AND w.company_agent_id=$3 AND w.created_at<$4)
           ORDER BY at DESC, id DESC
           LIMIT $5"#,
    )
    .bind(company_id)
    .bind(agent_name)
    .bind(agent_id)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub(crate) async fn journal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
    agent_name: &str,
    before: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ViewRow>, sqlx::Error> {
    sqlx::query_as(
        r#"(SELECT r.started_at AS at, 'run'::text AS kind, r.id::text AS id, $2::text AS actor,
                   jsonb_build_object('status', r.status, 'task_id', r.task_id,
                                      'finished_at', r.finished_at) AS detail
            FROM agent_runs r
            WHERE r.company_id=$1 AND r.company_agent_id=$3 AND r.started_at<$4)
           UNION ALL
           (SELECT e.ts, 'run_event', e.id::text, $2::text,
                   jsonb_build_object('run_id', e.run_id, 'event_seq', e.event_seq,
                                      'event_type', e.event_type, 'phase', e.phase,
                                      'tool_name', e.tool_name, 'error_code', e.error_code,
                                      'duration_ms', e.duration_ms)
            FROM run_execution_events e
            JOIN agent_runs r ON r.company_id=e.company_id AND r.id=e.run_id
            WHERE e.company_id=$1 AND r.company_agent_id=$3 AND e.ts<$4)
           UNION ALL
           (SELECT m.created_at, 'message_sent', m.id::text, m.sender,
                   jsonb_build_object('channel_id', m.channel_id, 'sequence', m.sequence)
            FROM agent_channel_messages m
            WHERE m.company_id=$1 AND m.sender=$2 AND m.created_at<$4)
           UNION ALL
           (SELECT o.created_at, 'email', o.id::text, o.requested_by,
                   jsonb_build_object('to', o.to_address, 'subject', o.subject,
                                      'status', o.status, 'sent_at', o.sent_at)
            FROM company_outbound_email o
            WHERE o.company_id=$1 AND o.requested_by=$2 AND o.created_at<$4)
           ORDER BY at DESC, id DESC
           LIMIT $5"#,
    )
    .bind(company_id)
    .bind(agent_name)
    .bind(agent_id)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub(crate) fn clamp_limit(limit: Option<i64>) -> i64 {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}
