//! Database adapter for the pure, checkpoint-independent event fold.

use super::*;

/// Return a derived cursor. No checkpoint row is read or trusted.
pub async fn replay_executable_plan(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    task_id: Uuid,
    run_id: Uuid,
) -> Result<Option<ExecutablePlanCheckpointV1>, PlanRuntimeError> {
    let rows = sqlx::query_as::<_, execution_log::ExecutionEventRow>(
        // Old suspension rows omitted run/plan identity. They cannot be
        // attributed from a checkpoint, but silently filtering one out would
        // misclassify a possibly suspended run as running. Include ambiguous
        // rows within this run's admitted lifetime so the pure fold refuses
        // recovery. A suspension outside that lifetime belongs to another run.
        "WITH scoped AS (
           SELECT id, seq, event_type, actor, payload, created_at FROM task_events
           WHERE company_id=$1 AND task_id=$2
             AND payload->>'runId'=$3 AND payload->>'planDigest'=$4
             AND event_type = ANY($5::text[])
         ), bounds AS (
           SELECT min(seq) FILTER (WHERE event_type='executable_plan_effect_started'
                     AND payload->>'kind'='runtime') AS started,
                  min(seq) FILTER (WHERE event_type='executable_plan_terminal') AS terminal
           FROM scoped
         )
         SELECT * FROM scoped
         UNION ALL
         SELECT e.id, e.seq, e.event_type, e.actor, e.payload, e.created_at
         FROM task_events e CROSS JOIN bounds b
         WHERE e.company_id=$1 AND e.task_id=$2
           AND e.event_type='executable_plan_suspended'
           AND (e.payload->>'runId' IS NULL OR e.payload->>'planDigest' IS NULL)
           AND e.seq > b.started AND (b.terminal IS NULL OR e.seq < b.terminal)
         ORDER BY seq ASC",
    )
    .bind(plan.company_id)
    .bind(task_id)
    .bind(run_id.to_string())
    .bind(&plan.plan_digest)
    .bind(&[
        execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT,
        EXECUTABLE_PLAN_STEP_RESULT_EVENT,
        EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT,
        EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT,
        EXECUTABLE_PLAN_SUSPENDED_EVENT,
        EXECUTABLE_PLAN_TERMINAL_EVENT,
    ])
    .fetch_all(pool)
    .await?;
    let events = rows
        .into_iter()
        .map(|row| {
            Ok(hsm_api_contract::PlanReplayEvent {
                id: row.id,
                seq: u64::try_from(row.seq).map_err(|_| {
                    PlanRuntimeError::Contract("plan event sequence must be positive".into())
                })?,
                event_type: row.event_type,
                payload: row.payload.0,
            })
        })
        .collect::<Result<Vec<_>, PlanRuntimeError>>()?;
    let Some(state) = hsm_api_contract::replay_plan_events(plan, task_id, run_id, &events)
        .map_err(PlanRuntimeError::Contract)?
    else {
        return Ok(None);
    };
    let suspension_string = |key: &str| {
        state
            .suspension
            .as_ref()
            .and_then(|s| s[key].as_str())
            .map(str::to_owned)
    };
    let cursor = ExecutablePlanCheckpointV1 {
        schema: execution_log::EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
        plan_digest: plan.plan_digest.clone(),
        input_digest: plan.input_digest.clone(),
        task_id,
        run_id,
        completed_node_ids: state.completed_outputs.keys().cloned().collect(),
        next_node_id: suspension_string("nodeId"),
        next_invocation_key: suspension_string("invocationKey"),
        approval_key: suspension_string("approvalKey"),
        suspend_prompt: suspension_string("prompt"),
        status: state.status,
        bindings: state.bindings,
        completed_node_outputs: state.completed_outputs,
        checkpoint_digest: String::new(),
    }
    .seal()
    .map_err(PlanRuntimeError::Contract)?;
    Ok(Some(cursor))
}
