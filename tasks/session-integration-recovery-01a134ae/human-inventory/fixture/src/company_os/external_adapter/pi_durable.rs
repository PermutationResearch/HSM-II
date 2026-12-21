//! Backend-owned Pi Durable admission and result reconciliation. The desktop
//! receives task/run projections only; operator credentials remain in vault.

use super::*;
pub(super) mod approval_pause;

pub(super) fn enabled(cfg: &ExternalAdapterConfig) -> bool {
    cfg.runtime.as_deref() == Some("pi_durable")
}

/// Allow both online authority checks and the first background poll. Signed
/// grants last 15 minutes; reserve one minute for canonical settlement.
pub(super) fn configure(cfg: &mut ExternalAdapterConfig) {
    if enabled(cfg) {
        cfg.bridged_max_ms = Some(cfg.bridged_max_ms.unwrap_or(840_000).min(840_000));
        cfg.claim_grace_ms = Some(cfg.claim_grace_ms.unwrap_or(60_000).max(60_000));
        cfg.timeout_ms = Some(cfg.timeout_ms.unwrap_or(60_000).max(35_000));
    }
}

pub(super) async fn bind_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run: &ExternalRunRow,
    cfg: &ExternalAdapterConfig,
    body: &mut ExternalWakeBody,
) -> Result<(), ExternalDispatchError> {
    if !enabled(cfg) {
        return Ok(());
    }
    if cfg.mode != ExternalAdapterMode::Bridged || cfg.method != "POST" {
        return Err(ExternalDispatchError::InvalidRequest(
            "Pi Durable requires bridged POST execution".into(),
        ));
    }
    let agent_id = run.company_agent_id.ok_or_else(|| {
        ExternalDispatchError::InvalidRequest("Pi Durable requires a company agent".into())
    })?;
    if run.task_id.is_none() {
        return Err(ExternalDispatchError::InvalidRequest(
            "Pi Durable requires an assigned task".into(),
        ));
    }
    let provider = cfg
        .provider
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ExternalDispatchError::InvalidRequest("Pi Durable provider required".into())
        })?;
    let model = cfg
        .model
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ExternalDispatchError::InvalidRequest("Pi Durable model required".into()))?;
    if cfg.workspace_roots.is_empty()
        || cfg
            .workspace_roots
            .iter()
            .any(|root| !root.starts_with('/') || root.contains('\0'))
    {
        return Err(ExternalDispatchError::InvalidRequest(
            "Pi Durable requires exact absolute workspace roots".into(),
        ));
    }
    let (actor, role): (String, String) = sqlx::query_as(
        "SELECT name,role FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active' FOR SHARE",
    ).bind(company_id).bind(agent_id).fetch_one(&mut **tx).await
        .map_err(|error| dispatch_database_error(error, "bind Pi agent identity"))?;
    let (checkout, owner): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT checked_out_by,owner_persona FROM tasks WHERE company_id=$1 AND id=$2 FOR SHARE",
    )
    .bind(company_id)
    .bind(run.task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| dispatch_database_error(error, "resolve Pi task assignment"))?;
    let assignment = checkout
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            owner
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .ok_or_else(|| {
            ExternalDispatchError::Conflict("Pi task has no assigned company agent".into())
        })?;
    let assigned: bool = if let Ok(id) = Uuid::parse_str(assignment) {
        id == agent_id
    } else {
        sqlx::query_scalar("SELECT count(*)=1 AND bool_and(id=$3) FROM company_agents WHERE company_id=$1 AND lower(name)=lower($2) AND status='active'")
            .bind(company_id).bind(assignment).bind(agent_id).fetch_one(&mut **tx).await
            .map_err(|error| dispatch_database_error(error, "validate Pi named assignment"))?
    };
    if !assigned {
        return Err(ExternalDispatchError::Conflict(
            "Pi runtime identity differs from the task's stored assignment".into(),
        ));
    }
    sqlx::query("UPDATE agent_runs SET meta=meta || $3::jsonb WHERE company_id=$1 AND id=$2")
        .bind(company_id).bind(run.id)
        .bind(SqlxJson(json!({"provider":provider,"model":model,"requested_workspace_roots":cfg.workspace_roots,"runtime":"pi_durable"})))
        .execute(&mut **tx).await
        .map_err(|error| dispatch_database_error(error, "bind Pi model"))?;
    let grant = super::super::agent_runs::issue_external_pi_capability_tx(
        tx, company_id, run.id, &actor, &role,
    )
    .await
    .map_err(|(_, error)| ExternalDispatchError::InvalidRequest(error.0.to_string()))?;
    let bundle = body.instructions_bundle.get_or_insert_with(|| json!({}));
    let object = bundle.as_object_mut().ok_or_else(|| {
        ExternalDispatchError::InvalidRequest("Pi instructions bundle must be an object".into())
    })?;
    // Only verified approval-pause continuation may install this private flag.
    object.remove("approval_continuation");
    object.insert("run_binding".into(), json!({
        "company_id":company_id,"run_id":run.id,"payload":grant.payload,"signature":grant.signature,
    }));
    Ok(())
}

/// Polling survives Company OS and Worker restarts. Terminal results pass the
/// same task ownership, cancellation, receipt and settlement checks as callbacks.
pub(super) async fn reconcile(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<bool, ExternalDispatchError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| dispatch_database_error(error, "begin Pi poll"))?;
    let run = fetch_external_run_tx(&mut tx, company_id, run_id)
        .await
        .map_err(|error| dispatch_database_error(error, "load Pi poll run"))?;
    tx.commit()
        .await
        .map_err(|error| dispatch_database_error(error, "finish Pi poll lookup"))?;
    let Some(run) = run else {
        return Ok(false);
    };
    let Some(raw_config) = run.meta.0.pointer("/external_adapter/adapter_config") else {
        return Ok(false);
    };
    let mut cfg = parse_config(raw_config).map_err(|_| {
        ExternalDispatchError::InvalidRequest("invalid persisted Pi configuration".into())
    })?;
    configure(&mut cfg);
    if !enabled(&cfg) || run.status != "running" {
        return Ok(false);
    }
    if approval_pause::handle(pool, &run, &cfg).await? {
        return Ok(false);
    }
    let agent_id = run
        .company_agent_id
        .ok_or_else(|| ExternalDispatchError::Conflict("Pi poll has no company agent".into()))?;
    let url = cfg
        .url
        .as_deref()
        .ok_or_else(|| ExternalDispatchError::InvalidRequest("Pi wake URL missing".into()))?;
    let mut status_url = reqwest::Url::parse(url)
        .map_err(|_| ExternalDispatchError::InvalidRequest("invalid Pi wake URL".into()))?;
    status_url.set_path(&format!(
        "/bots/{company_id}/{agent_id}/run-status/{run_id}"
    ));
    status_url.set_query(None);
    status_url.set_fragment(None);
    let mut poll_cfg = cfg.clone();
    poll_cfg.url = Some(status_url.to_string());
    poll_cfg.method = "GET".into();
    poll_cfg.payload_template = json!({});
    // Body credentials cannot be sent by GET. Runtime agent credentials must
    // live in Worker protected configuration; transport auth is a vault header.
    poll_cfg.credential_bindings.retain(|binding| {
        matches!(
            &binding.target,
            super::super::credential_bindings::CredentialBindingTarget::Header { .. }
        )
    });
    let plan = build_wake_plan_from_config(&poll_cfg);
    let delivery = match maybe_send_wake(
        pool,
        company_id,
        &poll_cfg,
        &plan,
        &run,
        &ExternalWakeBody::default(),
    )
    .await
    {
        Ok(delivery) => delivery,
        Err(WakeSendError::NotFound(_)) => {
            retry_missing_submission(pool, company_id, &run, &cfg, false).await?;
            return Ok(false);
        }
        Err(error) => return Err(ExternalDispatchError::Conflict(error.message().into())),
    };
    let response = delivery.as_ref().and_then(|value| value.get("pi_result"));
    let Some(response) = response else {
        return Ok(false);
    };
    if response.get("requestId").and_then(Value::as_str) != Some(run_id.to_string().as_str()) {
        return Err(ExternalDispatchError::Conflict(
            "Pi result request identity mismatch".into(),
        ));
    }
    let (status, summary, error) = match response.get("status").and_then(Value::as_str) {
        Some("waiting_for_approval") => {
            if let Err(error) = approval_pause::register(pool, &run, response).await {
                apply_runner_event(
                    pool,
                    company_id,
                    run_id,
                    "complete",
                    RunnerEventBody {
                        runner_id: Some("pi-durable".into()),
                        status: Some("error".into()),
                        error: Some(format!("Pi approval wait refused: {error:?}")),
                        ..RunnerEventBody::default()
                    },
                )
                .await
                .map_err(|e| {
                    ExternalDispatchError::Conflict(format!("Pi invalid pause settlement: {e:?}"))
                })?;
            }
            return Ok(false);
        }
        Some("answered") => (
            "success",
            Some(
                response
                    .get("answer")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ExternalDispatchError::Conflict("Pi answered result has no text".into())
                    })?
                    .to_owned(),
            ),
            None,
        ),
        Some("unanswered") => (
            "error",
            None,
            response
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        Some("queued" | "running" | "steered" | "waiting_for_memory") => {
            apply_runner_event(
                pool,
                company_id,
                run_id,
                "progress",
                RunnerEventBody {
                    runner_id: Some("pi-durable".into()),
                    message: Some("Pi Durable is executing the admitted turn.".into()),
                    payload: Some(json!({"runtime":"pi_durable","request_id":run_id})),
                    ..RunnerEventBody::default()
                },
            )
            .await
            .map_err(|error| {
                ExternalDispatchError::Conflict(format!("Pi progress refused: {error:?}"))
            })?;
            return Ok(false);
        }
        _ => {
            return Err(ExternalDispatchError::Conflict(
                "Pi returned an unknown run status".into(),
            ))
        }
    };
    apply_runner_event(
        pool,
        company_id,
        run_id,
        "complete",
        RunnerEventBody {
            runner_id: Some("pi-durable".into()),
            status: Some(status.into()),
            summary,
            error,
            payload: Some(json!({"runtime":"pi_durable","request_id":run_id})),
            ..RunnerEventBody::default()
        },
    )
    .await
    .map_err(|error| {
        ExternalDispatchError::Conflict(format!("Pi completion refused: {error:?}"))
    })?;
    Ok(true)
}

/// A Worker-confirmed missing submission is safe to redeliver under the same
/// run id. Pi deduplicates that id even if the first response was lost.
async fn retry_missing_submission(
    pool: &PgPool,
    company_id: Uuid,
    previous: &ExternalRunRow,
    cfg: &ExternalAdapterConfig,
    approval_continuation: bool,
) -> Result<(), ExternalDispatchError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| dispatch_database_error(error, "begin Pi redelivery"))?;
    let locked = lock_external_task_for_run_tx(&mut tx, company_id, previous.id)
        .await
        .map_err(|error| {
            ExternalDispatchError::Conflict(format!("Pi redelivery task refused: {error:?}"))
        })?;
    if locked.is_none() {
        return Err(ExternalDispatchError::Conflict(
            "Pi task is no longer available".into(),
        ));
    }
    let run = fetch_external_run_tx(&mut tx, company_id, previous.id)
        .await
        .map_err(|error| dispatch_database_error(error, "load Pi redelivery run"))?
        .ok_or_else(|| ExternalDispatchError::Conflict("Pi run is no longer available".into()))?;
    if run.status != "running"
        || run_cancel_requested_tx(&mut tx, company_id, run.id)
            .await
            .map_err(|error| dispatch_database_error(error, "check Pi redelivery cancellation"))?
    {
        return Err(ExternalDispatchError::Conflict(
            "Pi redelivery requires a live uncancelled run".into(),
        ));
    }
    let data =
        run.meta.0.get("external_adapter").ok_or_else(|| {
            ExternalDispatchError::Conflict("Pi redelivery metadata missing".into())
        })?;
    let mut body = ExternalWakeBody {
        task_id: run.task_id,
        company_agent_id: run.company_agent_id,
        external_run_id: run.external_run_id.clone(),
        adapter_config: Some(serde_json::to_value(cfg).map_err(|_| {
            ExternalDispatchError::Internal("Pi redelivery config serialization failed")
        })?),
        actor: data.get("actor").and_then(Value::as_str).map(str::to_owned),
        prompt: data
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::to_owned),
        context: data.get("context").cloned(),
        instructions_bundle: data
            .get("instructions_bundle")
            .filter(|value| value.is_object())
            .cloned(),
        skills: data.get("skills").cloned(),
    };
    let actor: String = sqlx::query_scalar(
        "SELECT name FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(run.company_agent_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| dispatch_database_error(e, "Pi continuation principal"))?;
    if let Some(suspension) =
        super::super::agent_oversight::principal_suspension_tx(&mut tx, company_id, &actor)
            .await
            .map_err(|e| dispatch_database_error(e, "Pi continuation oversight"))?
    {
        return Err(ExternalDispatchError::Conflict(format!(
            "Pi continuation suspended: {:?}",
            suspension.refusal()
        )));
    }
    if approval_continuation {
        let pause = run.meta.0.get("pi_approval_pause").ok_or_else(|| {
            ExternalDispatchError::Conflict("Pi continuation has no verified pause".into())
        })?;
        if approval_pause::decision_tx(&mut tx, company_id, run.id, run.task_id, &actor, pause)
            .await
            .map_err(|e| dispatch_database_error(e, "Pi continuation approval"))?
            != approval_pause::Decision::Approved
        {
            return Err(ExternalDispatchError::Conflict(
                "Pi continuation requires live approval".into(),
            ));
        }
    }
    bind_tx(&mut tx, company_id, &run, cfg, &mut body).await?;
    if approval_continuation {
        body.instructions_bundle.as_mut().unwrap()["approval_continuation"] = json!(true);
    }
    tx.commit()
        .await
        .map_err(|error| dispatch_database_error(error, "commit Pi redelivery grant"))?;
    let plan = build_wake_plan_from_config(cfg);
    maybe_send_wake(pool, company_id, cfg, &plan, &run, &body)
        .await
        .map_err(|error| ExternalDispatchError::Conflict(error.message().into()))?;
    apply_runner_event(
        pool,
        company_id,
        run.id,
        "progress",
        RunnerEventBody {
            runner_id: Some("pi-durable".into()),
            message: Some("Pi Durable recovered the admitted turn.".into()),
            payload: Some(json!({"runtime":"pi_durable","request_id":run.id,"redelivered":true})),
            ..RunnerEventBody::default()
        },
    )
    .await
    .map_err(|error| {
        ExternalDispatchError::Conflict(format!("Pi recovery receipt refused: {error:?}"))
    })?;
    Ok(())
}

/// Run after the admission transaction has returned/rolled back. Receipt failure
/// cannot turn a refused dispatch into a different result.
pub(super) async fn record_dispatch_refusal(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Option<Uuid>,
    error: &ExternalDispatchError,
) {
    let reason = match error {
        ExternalDispatchError::InvalidRequest(_) => "pi_durable_configuration_invalid",
        ExternalDispatchError::Conflict(_) => "pi_durable_admission_refused",
        ExternalDispatchError::AdmissionRefused(_, reason) => reason.as_str(),
        _ => return,
    };
    let payload =
        json!({"reason":reason,"http_status":error.status_code().as_u16(),"runtime":"pi_durable"});
    let result: Result<(),sqlx::Error> = async {
        let mut tx=company_os_core::database::begin_tenant_transaction(pool,company_id).await?;
        // Only a task proven to belong to this company can anchor the receipt.
        // The key lock keeps that anchor alive through the event commit.
        let anchor: Option<Uuid>=sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR KEY SHARE")
            .bind(company_id).bind(task_id).fetch_optional(&mut *tx).await?;
        if let Some(task_id)=anchor {
            super::super::execution_log::append_tx(&mut tx,task_id,company_id,"dispatch_refused","external-adapter-admission",payload).await?;
        } else {
            sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'external-adapter-admission','external_adapter_wake_refused','company',$2,$3,'warning','system')")
                .bind(company_id).bind(company_id.to_string()).bind(SqlxJson(payload)).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }.await;
    if let Err(error) = result {
        tracing::warn!(%company_id,?task_id,%error,"Pi admission refusal receipt append failed");
    }
}
