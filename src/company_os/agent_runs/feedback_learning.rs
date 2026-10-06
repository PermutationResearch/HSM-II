use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::self_improvement;

#[derive(sqlx::FromRow)]
struct PublishedFeedbackContext {
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    summary: Option<String>,
    meta: sqlx::types::Json<serde_json::Value>,
    feedback_body: String,
}

/// Read (without consuming or marking) the earliest persisted blocker once the
/// authoritative run is public, and use it only as the failure-summary
/// fallback when the run itself has no summary; the run's own summary is
/// preferred when present. The task/run lock ordering in the feedback route
/// and terminal settlement makes the pending embargo race-free; failure-event
/// idempotency makes exact settlement replay harmless even though this query
/// re-reads the same blocker on every call.
pub(crate) async fn derive_for_published_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    let context: Option<PublishedFeedbackContext> = sqlx::query_as(
        r#"SELECT run.task_id,run.company_agent_id,run.summary,run.meta,
                  feedback.body AS feedback_body
           FROM agent_runs run
           JOIN LATERAL (
               SELECT body
               FROM run_feedback_events
               WHERE company_id=run.company_id AND run_id=run.id AND kind='blocker'
               ORDER BY created_at,id
               LIMIT 1
           ) feedback ON true
           WHERE run.company_id=$1 AND run.id=$2
             AND run.status <> 'settlement_pending'
           FOR UPDATE OF run"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(context) = context else {
        return Ok(());
    };
    let fallback = format!("blocker feedback: {}", context.feedback_body);
    self_improvement::record_published_feedback_failure_tx(
        tx,
        company_id,
        self_improvement::FailureInput {
            run_id: Some(run_id),
            task_id: context.task_id,
            company_agent_id: context.company_agent_id,
            // A blocker is an explicit human failure verdict even when the
            // governed execution itself published successfully.
            status: "error",
            summary: Some(context.summary.as_deref().unwrap_or(&fallback)),
            meta: Some(&context.meta.0),
            source: "feedback_blocker",
        },
    )
    .await?;
    Ok(())
}
