use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use crate::company_os::{db_err, execution_log, http_ops, run_status::RunStatus};
use crate::harness::macos_workspace_baseline::BaselineScope;

use super::{BACKEND, KIND, SCHEMA};

pub(crate) type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Copy)]
pub(crate) enum Recipe {
    Baseline,
    MacRuntimeIntegration,
}

impl Recipe {
    fn values(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::Baseline => (
                SCHEMA,
                BACKEND,
                KIND,
                "workspace_baseline",
                "workspace_baseline",
            ),
            Self::MacRuntimeIntegration => (
                crate::company_os::macos_runtime::SCHEMA,
                crate::company_os::macos_runtime::BACKEND,
                crate::company_os::macos_runtime::KIND,
                "macos_runtime_integration",
                "macos_runtime_integration",
            ),
        }
    }
}

pub(crate) struct Admitted {
    recipe: Recipe,
    pub scope: BaselineScope,
    pub actor: String,
    pub governance: Value,
    pub runtime_artifact_sha256: String,
}

pub(crate) enum Admission {
    Execute(Admitted),
    Replay(Value),
}

fn refusal(status: StatusCode, code: &str) -> ApiError {
    (status, Json(json!({"error": code, "reason_code": code})))
}

pub(crate) async fn admit(
    pool: &PgPool,
    headers: &HeaderMap,
    admission: &http_ops::VerifiedMutationAdmission,
    task_id: Uuid,
    request_id: Uuid,
    runtime_artifact_sha256: &str,
) -> Result<Admission, ApiError> {
    admit_recipe(
        pool,
        headers,
        admission,
        task_id,
        request_id,
        runtime_artifact_sha256,
        Recipe::Baseline,
    )
    .await
}

pub(crate) async fn admit_recipe(
    pool: &PgPool,
    headers: &HeaderMap,
    admission: &http_ops::VerifiedMutationAdmission,
    task_id: Uuid,
    request_id: Uuid,
    runtime_artifact_sha256: &str,
    recipe: Recipe,
) -> Result<Admission, ApiError> {
    let (schema, backend, kind, prefix, receipt_key) = recipe.values();
    let company_id = admission.company_id;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("begin workspace baseline admission", e))?;
    http_ops::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let envelope = http_ops::revalidate_mutation_admission_envelope_tx(
        &mut tx,
        headers,
        admission,
        super::super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let token_id = envelope
        .governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| {
            refusal(
                StatusCode::UNAUTHORIZED,
                "workspace_baseline_human_owner_required",
            )
        })?;
    if admission.platform_authority
        || !http_ops::principal_holds_owner_authority_tx(
            &mut tx,
            company_id,
            token_id,
            &envelope.actor,
        )
        .await
        .map_err(|e| db_err("baseline owner authority", e))?
    {
        return Err(refusal(
            StatusCode::FORBIDDEN,
            "workspace_baseline_human_owner_required",
        ));
    }
    let owned: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| db_err("lock workspace baseline task", e))?;
    if owned != Some(task_id) {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            "workspace_baseline_task_not_found",
        ));
    }
    let external_id = format!("{}:{task_id}:{request_id}", prefix.replace('_', "-"));
    let existing: Option<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id,status,meta FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm' AND external_run_id=$3",
    ).bind(company_id).bind(task_id).bind(&external_id).fetch_optional(&mut *tx).await
        .map_err(|e| db_err("read workspace baseline retry", e))?;
    if let Some((run_id, status, meta)) = existing {
        // Generic observational runs accept caller metadata. Only the protected
        // fixed-recipe admission event establishes that this nonce ran here.
        let protected_admission: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type=$3 AND payload->>'run_id'=$4 AND payload->>'dispatch_generation'=$5 AND payload->>'call_id'=$6)",
        ).bind(company_id).bind(task_id).bind(format!("{prefix}_admitted"))
            .bind(run_id.to_string()).bind(meta.0.get("dispatch_generation").and_then(Value::as_str))
            .bind(meta.0.get("call_id").and_then(Value::as_str)).fetch_one(&mut *tx).await
            .map_err(|e| db_err("verify fixed diagnostic admission provenance", e))?;
        if meta.0.get("execution_backend").and_then(Value::as_str) != Some(backend)
            || meta.0.get("operator").and_then(Value::as_str) != Some(envelope.actor.as_str())
            || !protected_admission
        {
            return Err(refusal(
                StatusCode::CONFLICT,
                "workspace_baseline_idempotency_conflict",
            ));
        }
        tx.commit()
            .await
            .map_err(|e| db_err("commit workspace baseline replay", e))?;
        let mut replay = json!({
            "schema":schema,"backend":backend,"diagnostic_kind":kind,"company_id":company_id,
            "task_id":task_id,"run_id":run_id,"status":status,"replayed":true,
            "dispatch_generation":meta.0.get("dispatch_generation"),"call_id":meta.0.get("call_id"),
            (receipt_key):meta.0.get(receipt_key),"general_runtime_enabled":false,
            "runtime_artifact_sha256":meta.0.get("runtime_artifact_sha256"),"ok":status==RunStatus::Success.as_str(),
        });
        if matches!(recipe, Recipe::MacRuntimeIntegration) {
            replay["runtimeIntegration"] = json!("blocked");
            replay["activationAvailable"] = json!(false);
        }
        return Ok(Admission::Replay(replay));
    }
    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| db_err("read workspace baseline active runs", e))?;
    if statuses.iter().any(|status| {
        RunStatus::parse_agent_run(status)
            .map(|status| !status.is_finished())
            .unwrap_or(true)
    }) {
        return Err(refusal(
            StatusCode::CONFLICT,
            "workspace_baseline_task_has_active_run",
        ));
    }
    let requires_human: bool =
        sqlx::query_scalar("SELECT requires_human FROM tasks WHERE id=$1 AND company_id=$2")
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("read workspace baseline task approval", e))?;
    if requires_human {
        return Err(refusal(
            StatusCode::FORBIDDEN,
            "workspace_baseline_task_requires_approval",
        ));
    }
    let scope = BaselineScope {
        company_id,
        task_id,
        run_id: Uuid::new_v4(),
        call_id: Uuid::new_v4(),
        dispatch_generation: Uuid::new_v4(),
    };
    let meta = json!({"schema":schema,"execution_backend":backend,"diagnostic_kind":kind,
        "request_id":request_id,"operator":envelope.actor,"dispatch_generation":scope.dispatch_generation,
        "call_id":scope.call_id,"runtime_artifact_sha256":runtime_artifact_sha256,"general_runtime_enabled":false});
    sqlx::query(
        "INSERT INTO agent_runs(id,company_id,task_id,external_system,external_run_id,status,meta,native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at) VALUES($1,$2,$3,'hsm',$4,$5,$6,$7,$8,now()+interval '5 minutes',now())",
    ).bind(scope.run_id).bind(company_id).bind(task_id).bind(external_id)
        .bind(RunStatus::Running.as_str()).bind(SqlxJson(meta)).bind(format!("{}:{}", prefix.replace('_', "-"), scope.run_id))
        .bind(scope.dispatch_generation).execute(&mut *tx).await
        .map_err(|e| db_err("create workspace baseline run", e))?;
    execution_log::append_tx(&mut tx, task_id, company_id, &format!("{prefix}_admitted"), &envelope.actor,
        json!({"schema":schema,"company_id":company_id,"task_id":task_id,"run_id":scope.run_id,"dispatch_generation":scope.dispatch_generation,
            "call_id":scope.call_id,"request_id":request_id,"diagnostic_kind":kind,"backend":backend,
            "governance":envelope.governance,"runtime_artifact_sha256":runtime_artifact_sha256,"general_runtime_enabled":false}))
        .await.map_err(|e| db_err("receipt workspace baseline admission", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("commit workspace baseline admission", e))?;
    Ok(Admission::Execute(Admitted {
        recipe,
        scope,
        actor: envelope.actor,
        governance: envelope.governance,
        runtime_artifact_sha256: runtime_artifact_sha256.to_owned(),
    }))
}

pub(crate) async fn persist_event(
    pool: &PgPool,
    admitted: &Admitted,
    event: crate::runtime_control::CompletionEvent,
) -> Result<(), ApiError> {
    let scope = admitted.scope;
    let (_, backend, _, prefix, _) = admitted.recipe.values();
    let event_type = match event.event_type.as_str() {
        "tool_start" => format!("{prefix}_tool_start"),
        "tool_complete" => format!("{prefix}_tool_complete"),
        _ => {
            return Err(refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "workspace_baseline_event_invalid",
            ))
        }
    };
    let mut value =
        serde_json::to_value(event).map_err(|e| db_err("serialize workspace baseline event", e))?;
    let object = value.as_object_mut().ok_or_else(|| {
        refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            "workspace_baseline_event_invalid",
        )
    })?;
    object.insert("run_id".into(), json!(scope.run_id));
    object.insert("company_id".into(), json!(scope.company_id));
    object.insert("task_id".into(), json!(scope.task_id));
    object.insert(
        "dispatch_generation".into(),
        json!(scope.dispatch_generation),
    );
    object.insert("execution_backend".into(), json!(backend));
    object.insert(
        "runtime_artifact_sha256".into(),
        json!(admitted.runtime_artifact_sha256),
    );
    execution_log::append_for_running_dispatch(
        pool,
        scope.run_id,
        scope.task_id,
        scope.company_id,
        scope.dispatch_generation,
        &event_type,
        &admitted.actor,
        value,
    )
    .await
    .map_err(|e| db_err("persist workspace baseline tool event", e))?;
    Ok(())
}

pub(crate) async fn settle(
    pool: &PgPool,
    admitted: &Admitted,
    success: bool,
    receipt: Option<Value>,
    failure: Option<&str>,
) -> Result<(), ApiError> {
    let scope = admitted.scope;
    let (schema, backend, _, prefix, receipt_key) = admitted.recipe.values();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, scope.company_id)
        .await
        .map_err(|e| db_err("begin workspace baseline settlement", e))?;
    execution_log::lock_dispatch_task_before_run_tx(&mut tx, scope.task_id, scope.company_id)
        .await
        .map_err(|e| db_err("lock workspace baseline settlement task", e))?;
    let row: Option<Uuid> =
        sqlx::query_scalar(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL)
            .bind(scope.run_id)
            .bind(scope.task_id)
            .bind(scope.company_id)
            .bind(scope.dispatch_generation.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| db_err("fence workspace baseline settlement", e))?;
    if row != Some(scope.run_id) {
        return Err(refusal(
            StatusCode::CONFLICT,
            "workspace_baseline_stale_dispatch",
        ));
    }
    let status = if success {
        RunStatus::Success
    } else {
        RunStatus::Error
    };
    let meta = json!({(receipt_key):receipt,(if matches!(admitted.recipe, Recipe::Baseline) { "baseline_failure" } else { "integration_failure" }):failure,
        "runtime_artifact_sha256":admitted.runtime_artifact_sha256,
        "general_runtime_enabled":false});
    let terminal = json!({"schema":schema,"company_id":scope.company_id,"task_id":scope.task_id,
        "run_id":scope.run_id,"dispatch_generation":scope.dispatch_generation,
        "call_id":scope.call_id,"status":status.as_str(),"success":success,"backend":backend,
        "runtime_artifact_sha256":admitted.runtime_artifact_sha256,"general_runtime_enabled":false});
    super::super::run_execution_events::append_guarded_tx(
        &mut tx,
        scope.run_id,
        scope.company_id,
        Some(scope.task_id),
        &super::super::run_execution_events::AppendRunEventBody {
            event_type: "execution_complete".into(),
            phase: Some(status.as_str().into()),
            lane: Some(format!("operator_{prefix}")),
            backend: Some(backend.into()),
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: (!success).then(|| format!("{prefix}_failed")),
            fallback_reason: None,
            payload: Some(terminal.clone()),
        },
    )
    .await
    .map_err(|e| db_err("receipt workspace baseline run terminal", e))?;
    sqlx::query("UPDATE agent_runs SET status=$4,finished_at=CASE WHEN $5 THEN now() ELSE NULL END,summary=$6,meta=meta||$7 WHERE id=$1 AND company_id=$2 AND task_id=$3")
        .bind(scope.run_id).bind(scope.company_id).bind(scope.task_id).bind(status.as_str())
        .bind(status.is_finished()).bind(match (admitted.recipe, success) {
            (Recipe::Baseline, true) => "fixed Mac baseline passed",
            (Recipe::Baseline, false) => "fixed Mac baseline failed",
            (Recipe::MacRuntimeIntegration, true) => "fixed Mac runtime integration passed",
            (Recipe::MacRuntimeIntegration, false) => "fixed Mac runtime integration failed",
        })
        .bind(SqlxJson(meta)).execute(&mut *tx).await.map_err(|e| db_err("settle workspace baseline run", e))?;
    execution_log::append_tx(
        &mut tx,
        scope.task_id,
        scope.company_id,
        &format!("{prefix}_terminal"),
        &admitted.actor,
        terminal,
    )
    .await
    .map_err(|e| db_err("receipt workspace baseline terminal", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("commit workspace baseline settlement", e))
}
