//! Server-verified approval waiting with a cumulative 24-hour pause ceiling.
use super::*;
use sqlx::Row;
const CAP_MS: i64 = 86_400_000;
#[derive(PartialEq)]
pub(crate) enum Decision {
    Pending,
    Approved,
    Refused,
}

pub(crate) async fn decision_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    run: Uuid,
    task: Option<Uuid>,
    actor: &str,
    pause: &Value,
) -> Result<Decision, sqlx::Error> {
    let canonical: Option<String> = sqlx::query_scalar("SELECT a.name FROM agent_runs r JOIN company_agents a ON a.company_id=r.company_id AND a.id=r.company_agent_id WHERE r.company_id=$1 AND r.id=$2 AND a.status='active'")
        .bind(company).bind(run).fetch_optional(&mut **tx).await?;
    if canonical.as_deref() != Some(actor) {
        return Ok(Decision::Refused);
    }
    let cancelled: bool = sqlx::query_scalar("SELECT cancel_requested_at IS NOT NULL OR status <> 'running' FROM agent_runs WHERE company_id=$1 AND id=$2")
        .bind(company).bind(run).fetch_one(&mut **tx).await?;
    if cancelled {
        return Ok(Decision::Refused);
    }
    let now = Utc::now().timestamp_millis();
    let Some(ids) = pause["ids"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= 16)
    else {
        return Ok(Decision::Refused);
    };
    if now >= pause["deadline_ms"].as_i64().unwrap_or(0) {
        return Ok(Decision::Refused);
    }
    let mut pending = false;
    for id in ids {
        let Some(id) = id.as_str().and_then(|id| Uuid::parse_str(id).ok()) else {
            return Ok(Decision::Refused);
        };
        let row=sqlx::query("SELECT action_type,status,requested_by,request_payload,expires_at FROM company_approval_requests WHERE company_id=$1 AND id=$2 AND action_type IN ('tool_call','native_action') FOR SHARE")
            .bind(company).bind(id).fetch_optional(&mut **tx).await?;
        let Some(row) = row else {
            return Ok(Decision::Refused);
        };
        let payload: Value = row.get("request_payload");
        let expiry: Option<DateTime<Utc>> = row.get("expires_at");
        let requested_by: Option<String> = row.get("requested_by");
        let native = row.get::<String, _>("action_type") == "native_action";
        if requested_by.as_deref() != Some(actor)
            || (native
                && (payload["principal"] != json!(actor)
                    || payload["company_id"] != json!(company)))
            || payload["run_id"] != json!(run)
            || payload["task_id"] != json!(task)
            || expiry
                .map(|time| time.timestamp_millis() <= now)
                .unwrap_or(true)
        {
            return Ok(Decision::Refused);
        }
        match row.get::<String, _>("status").as_str() {
            "pending" => pending = true,
            "approved" | "consumed" => {}
            _ => return Ok(Decision::Refused),
        }
    }
    Ok(if pending {
        Decision::Pending
    } else {
        Decision::Approved
    })
}

pub(super) async fn register(
    pool: &PgPool,
    run: &ExternalRunRow,
    response: &Value,
) -> Result<(), ExternalDispatchError> {
    let ids = response["approval_request_ids"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= 16)
        .ok_or_else(|| {
            ExternalDispatchError::Conflict("Pi approval wait requires bounded request IDs".into())
        })?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, run.company_id)
        .await
        .map_err(|e| dispatch_database_error(e, "begin approval pause"))?;
    let row = sqlx::query("SELECT meta,started_at FROM agent_runs WHERE company_id=$1 AND id=$2 AND status='running' FOR UPDATE")
        .bind(run.company_id).bind(run.id).fetch_one(&mut *tx).await
        .map_err(|e|dispatch_database_error(e,"lock approval pause"))?;
    let mut meta: Value = row.get("meta");
    let started: DateTime<Utc> = row.get("started_at");
    if meta.get("pi_approval_pause").is_some() {
        return Ok(());
    }
    let now = Utc::now().timestamp_millis();
    let completed = meta["pi_paused_ms"].as_i64().unwrap_or(0).clamp(0, CAP_MS);
    let active_ms = now
        .saturating_sub(started.timestamp_millis())
        .saturating_sub(completed);
    let max_ms = meta
        .pointer("/external_adapter/wake_plan/bridged_max_ms")
        .and_then(Value::as_i64)
        .unwrap_or(840_000)
        .min(840_000);
    if active_ms >= max_ms {
        return Err(ExternalDispatchError::Conflict(
            "Pi execution budget expired before approval wait".into(),
        ));
    }
    let actor: String = sqlx::query_scalar(
        "SELECT name FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active'",
    )
    .bind(run.company_id)
    .bind(run.company_agent_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| dispatch_database_error(e, "approval bot principal"))?;
    let mut deadline = now.saturating_add(CAP_MS - completed);
    for id in ids {
        let id = id
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| ExternalDispatchError::Conflict("Pi approval ID invalid".into()))?;
        let expiry: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT expires_at FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(run.company_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| dispatch_database_error(e, "approval expiry"))?
        .flatten();
        deadline = deadline.min(expiry.map(|time| time.timestamp_millis()).unwrap_or(0));
    }
    let pause = json!({"ids":ids,"started_ms":now,"deadline_ms":deadline,"actor":actor});
    if decision_tx(&mut tx, run.company_id, run.id, run.task_id, &actor, &pause)
        .await
        .map_err(|e| dispatch_database_error(e, "verify approval wait"))?
        == Decision::Refused
    {
        return Err(ExternalDispatchError::Conflict(
            "Pi approval is not bound to this live run".into(),
        ));
    }
    meta["pi_approval_pause"] = pause;
    sqlx::query("UPDATE agent_runs SET meta=$3 WHERE company_id=$1 AND id=$2")
        .bind(run.company_id)
        .bind(run.id)
        .bind(meta)
        .execute(&mut *tx)
        .await
        .map_err(|e| dispatch_database_error(e, "record approval wait"))?;
    tx.commit()
        .await
        .map_err(|e| dispatch_database_error(e, "commit approval wait"))?;
    Ok(())
}

pub(super) async fn handle(
    pool: &PgPool,
    run: &ExternalRunRow,
    cfg: &ExternalAdapterConfig,
) -> Result<bool, ExternalDispatchError> {
    let Some(pause) = run.meta.0.get("pi_approval_pause") else {
        return Ok(false);
    };
    let actor = pause["actor"].as_str().unwrap_or("");
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, run.company_id)
        .await
        .map_err(|e| dispatch_database_error(e, "begin approval check"))?;
    let decision = decision_tx(&mut tx, run.company_id, run.id, run.task_id, actor, pause)
        .await
        .map_err(|e| dispatch_database_error(e, "verify pending approval"))?;
    tx.commit()
        .await
        .map_err(|e| dispatch_database_error(e, "commit approval check"))?;
    match decision {
        Decision::Pending => {}
        Decision::Refused => {
            apply_runner_event(
                pool,
                run.company_id,
                run.id,
                "complete",
                RunnerEventBody {
                    runner_id: Some("pi-durable".into()),
                    status: Some("error".into()),
                    error: Some(
                        "Approval rejected, expired or no longer bound to this run.".into(),
                    ),
                    ..RunnerEventBody::default()
                },
            )
            .await
            .map_err(|e| {
                ExternalDispatchError::Conflict(format!("approval refusal settlement: {e:?}"))
            })?;
        }
        Decision::Approved => {
            retry_missing_submission(pool, run.company_id, run, cfg, true).await?;
            let now = Utc::now().timestamp_millis();
            let elapsed = (now - pause["started_ms"].as_i64().unwrap_or(now)).clamp(0, CAP_MS);
            let previous = run.meta.0["pi_paused_ms"].as_i64().unwrap_or(0);
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, run.company_id)
                .await
                .map_err(|e| dispatch_database_error(e, "begin pause completion"))?;
            sqlx::query("UPDATE agent_runs SET meta=(meta-'pi_approval_pause') || jsonb_build_object('pi_paused_ms',$3::bigint) WHERE company_id=$1 AND id=$2 AND meta->'pi_approval_pause'=$4")
                .bind(run.company_id).bind(run.id).bind((previous+elapsed).clamp(0,CAP_MS)).bind(pause).execute(&mut *tx).await.map_err(|e|dispatch_database_error(e,"finish approval pause"))?;
            tx.commit()
                .await
                .map_err(|e| dispatch_database_error(e, "commit pause completion"))?;
        }
    }
    Ok(true)
}
