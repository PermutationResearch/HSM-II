//! Persist declarative step-policy events (bead `hsm-airflow-primitives-nwy.5`).
//!
//! The event *shapes* live in [`company_os_core::step_policy`]; this writes them
//! to `run_execution_events` so an operator surface can show "attempt 2 of 3"
//! and tell a skipped step from a failed one.

use company_os_core::step_policy::StepEvent;
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::run_execution_events::{AppendRunEventBody, append_guarded_tx};

/// `event_type` for every step-policy row.
pub const STEP_EVENT_TYPE: &str = "step_policy";

/// Append one step event.
///
/// The whole event is stored as the payload, so the attempt's address and its
/// `max_attempts` travel with the row rather than being reconstructed from a
/// policy that may since have changed.
pub async fn append_step_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    event: &StepEvent,
) -> Result<(), sqlx::Error> {
    let mut payload = serde_json::to_value(event).unwrap_or_else(|_| json!({}));
    if let (Some(map), Some(attempt)) = (payload.as_object_mut(), event.attempt_ref()) {
        // Denormalised so an operator query can filter and order by attempt
        // without parsing the payload.
        map.insert("attempt_address".into(), json!(attempt.address()));
        map.insert("attempt_label".into(), json!(attempt.label()));
    }
    append_guarded_tx(
        tx,
        run_id,
        company_id,
        task_id,
        &AppendRunEventBody {
            event_type: STEP_EVENT_TYPE.to_string(),
            phase: Some(event.phase().to_string()),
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
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
