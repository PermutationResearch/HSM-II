use super::*;

pub struct FailureInput<'a> {
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub company_agent_id: Option<Uuid>,
    pub status: &'a str,
    pub summary: Option<&'a str>,
    pub meta: Option<&'a Value>,
    pub source: &'a str,
}

pub async fn record_failure_event(
    pool: &PgPool,
    company_id: Uuid,
    input: FailureInput<'_>,
) -> Result<Option<Uuid>, sqlx::Error> {
    use crate::control_loop_metrics::{Phase, PhaseOutcome, PhaseTimer};
    let timer = PhaseTimer::start(Phase::Repair);
    let result = record_failure_event_inner(pool, company_id, input).await;
    match &result {
        Ok(Some(_)) => timer.finish(PhaseOutcome::Ok),
        Err(_) => timer.finish(PhaseOutcome::Failed),
        // Telemetry disabled or the terminal status did not classify as a
        // failure: no repair artifact exists, so emitting would be dishonest.
        Ok(None) => {}
    }
    result
}

async fn record_failure_event_inner(
    pool: &PgPool,
    company_id: Uuid,
    input: FailureInput<'_>,
) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let recorded = record_failure_event_tx(&mut tx, company_id, input).await?;
    tx.commit().await?;
    Ok(recorded)
}

async fn record_failure_event_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    input: FailureInput<'_>,
) -> Result<Option<Uuid>, sqlx::Error> {
    if !env_flag("HSM_SELF_IMPROVEMENT_TELEMETRY", true) {
        return Ok(None);
    }
    let Some(run_id) = input.run_id else {
        return Ok(None);
    };
    // Desktop settlement may carry only a placeholder. Only the last turn
    // can explain the terminal outcome. Never borrow a recovered failure.
    let mut diagnosis = None;
    if input.status == "error"
        && input
            .meta
            .and_then(|m| m.pointer("/failure/code"))
            .and_then(Value::as_str)
            == Some("host_reason_unreported")
    {
        let last: Option<(String, Option<String>)> = sqlx::query_as(
            r#"SELECT event_type, payload->>'error' FROM run_execution_events
               WHERE company_id=$1 AND run_id=$2
                 AND event_type IN ('runtime_turn_failed','runtime_turn_completed','runtime_turn_cancelled')
               ORDER BY event_seq DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((kind, Some(message))) = last {
            if kind == "runtime_turn_failed" {
                if let Some((_, code)) = company_os_run_diagnostics::receipt_failure(&message) {
                    diagnosis = Some(json!({"failure": {"code": code}}));
                }
            }
        }
    }
    let Some((failure_class, confidence, evidence)) = classify_failure(
        input.status,
        input.summary,
        diagnosis.as_ref().or(input.meta),
    ) else {
        return Ok(None);
    };
    if input.source != "run_terminal" {
        return Err(sqlx::Error::Protocol(
            "ordinary failure recording requires the run_terminal source".into(),
        ));
    }
    let id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT company_runtime_record_terminal_run_failure(
               $1,$2,$3,$4,$5,$6,$7
           )"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(input.task_id)
    .bind(input.company_agent_id)
    .bind(failure_class)
    .bind(confidence)
    .bind(SqlxJson(evidence))
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Record the blocker-derived failure that becomes visible only when an exact
/// task-bound run is published. The database function revalidates the
/// terminal run and persisted blocker and owns the INSERT, so executor and
/// reconciler lanes never receive raw failure-ledger mutation authority.
pub(crate) async fn record_published_feedback_failure_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    input: FailureInput<'_>,
) -> Result<Option<Uuid>, sqlx::Error> {
    if !env_flag("HSM_SELF_IMPROVEMENT_TELEMETRY", true) {
        return Ok(None);
    }
    let Some((failure_class, confidence, evidence)) =
        company_os_run_diagnostics::classify_blocker(input.summary, input.meta)
    else {
        return Ok(None);
    };
    let Some(run_id) = input.run_id else {
        return Err(sqlx::Error::Protocol(
            "published feedback failure requires a run id".into(),
        ));
    };
    let Some(task_id) = input.task_id else {
        return Err(sqlx::Error::Protocol(
            "published feedback failure requires a task id".into(),
        ));
    };
    let id: Uuid = sqlx::query_scalar(
        r#"SELECT company_record_published_feedback_failure(
               $1,$2,$3,$4,$5,$6,$7
           )"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .bind(input.company_agent_id)
    .bind(failure_class)
    .bind(confidence)
    .bind(SqlxJson(evidence))
    .fetch_one(&mut **tx)
    .await?;
    Ok(Some(id))
}
