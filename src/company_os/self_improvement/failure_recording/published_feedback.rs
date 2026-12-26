use super::{env_flag, FailureInput, SqlxJson, Uuid};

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
