use super::{driver, DriverPins, OperatorContext, RuntimeSelection, BACKEND, KIND, SCHEMA, TOOL};
use crate::company_os::{
    http_ops::VerifiedMutationAdmission,
    workspace_baseline::store::{self, Admission, ApiError, Recipe},
};
use crate::{
    console::ConsoleState,
    runtime_control::{self, CompletionEvent},
    tools::{ToolCall, ToolRegistry},
};
use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Clone)]
struct Config {
    enabled: bool,
    selection: RuntimeSelection,
    pins: Option<DriverPins>,
    bearer: Option<String>,
    runtime_artifact_sha256: Option<String>,
}

impl Config {
    fn from_environment() -> Self {
        let enabled = std::env::var("HSM_MACOS_RUNTIME_INTEGRATION_SELFTEST")
            .ok()
            .as_deref()
            == Some("1");
        Self {
            enabled,
            selection: RuntimeSelection::from_environment(),
            pins: DriverPins::from_environment(),
            bearer: std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
                .ok()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    std::env::var("HSM_COMPANY_API_TOKEN")
                        .ok()
                        .filter(|value| !value.is_empty())
                }),
            runtime_artifact_sha256: enabled
                .then(|| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|path| driver::file_digest(&path).ok())
                })
                .flatten(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    request_id: Uuid,
}

pub(crate) fn router() -> Router<ConsoleState> {
    configured_router(Config::from_environment())
}

fn configured_router(config: Config) -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/macos-runtime-integration-selftest",
            post(post_selftest),
        )
        .layer(Extension(config))
}

async fn refusal(
    state: &ConsoleState,
    company: Uuid,
    task: Uuid,
    actor: &str,
    status: StatusCode,
    reason: &str,
) -> ApiError {
    let body = json!({"error":reason,"reason_code":reason});
    // Every explicit admission refusal, including unavailable startup material,
    // is evidence even when its HTTP status is 503. Receipt failure stays best-effort.
    crate::company_os::http_worker::record_dispatch_refusal(
        state,
        company,
        task,
        Some(actor.into()),
        hsm_agent_runtime::RuntimeSurface::Console,
        status,
        &body,
        None,
    )
    .await;
    (status, Json(body))
}

async fn post_selftest(
    State(state): State<ConsoleState>,
    Path((company, task)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Extension(config): Extension<Config>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let pool = state
        .company_db
        .as_ref()
        .ok_or_else(crate::company_os::no_db)?;
    if admission.require_company(company).is_err() {
        return Err(refusal(
            &state,
            admission.company_id,
            task,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "macos_runtime_company_mismatch",
        )
        .await);
    }
    let body = match request {
        Ok(Json(body)) if !body.request_id.is_nil() => body,
        _ => {
            return Err(refusal(
                &state,
                company,
                task,
                &admission.actor,
                StatusCode::BAD_REQUEST,
                "macos_runtime_request_invalid",
            )
            .await)
        }
    };
    let reason = if !config.enabled {
        Some((StatusCode::FORBIDDEN, "macos_runtime_selftest_disabled"))
    } else if config.selection != RuntimeSelection::MacosPilot {
        Some((StatusCode::FORBIDDEN, "macos_runtime_selection_required"))
    } else if !cfg!(target_os = "macos") {
        Some((
            StatusCode::SERVICE_UNAVAILABLE,
            "macos_runtime_native_mac_required",
        ))
    } else {
        None
    };
    if let Some((status, reason)) = reason {
        return Err(refusal(&state, company, task, &admission.actor, status, reason).await);
    }
    let (Some(pins), Some(bearer), Some(runtime_artifact)) =
        (config.pins, config.bearer, config.runtime_artifact_sha256)
    else {
        return Err(refusal(
            &state,
            company,
            task,
            &admission.actor,
            StatusCode::SERVICE_UNAVAILABLE,
            "macos_runtime_configuration_missing",
        )
        .await);
    };
    match pins.bound_company() {
        Ok(bound) if bound == company => (),
        Ok(_) => {
            return Err(refusal(
                &state,
                company,
                task,
                &admission.actor,
                StatusCode::FORBIDDEN,
                "macos_runtime_host_company_mismatch",
            )
            .await)
        }
        Err(reason) => {
            return Err(refusal(
                &state,
                company,
                task,
                &admission.actor,
                StatusCode::SERVICE_UNAVAILABLE,
                reason,
            )
            .await)
        }
    }
    let principal = headers
        .get("x-hsm-principal-token")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty());
    let Some(principal) = principal else {
        return Err(refusal(
            &state,
            company,
            task,
            &admission.actor,
            StatusCode::UNAUTHORIZED,
            "macos_runtime_operator_credential_required",
        )
        .await);
    };
    let principal = principal.to_owned();
    let admitted = match store::admit_recipe(
        pool,
        &headers,
        &admission,
        task,
        body.request_id,
        &runtime_artifact,
        Recipe::MacRuntimeIntegration,
    )
    .await
    {
        Ok(Admission::Replay(value)) => return Ok(Json(value)),
        Ok(Admission::Execute(value)) => value,
        Err((status, Json(value))) => {
            let reason = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("macos_runtime_admission_failed")
                .replace("workspace_baseline", "macos_runtime_integration");
            return Err(refusal(&state, company, task, &admission.actor, status, &reason).await);
        }
    };
    // Admission commits before the controller calls normal same-company policy APIs.
    let scope = admitted.scope;
    let probe_call_id = Uuid::new_v4();
    let command_call_id = Uuid::new_v4();
    let mut registry = match ToolRegistry::for_macos_runtime_integration_operator(
        scope,
        probe_call_id,
        command_call_id,
        pins,
        principal,
        bearer,
    ) {
        Ok(registry) => registry,
        Err(_) => {
            store::settle(
                pool,
                &admitted,
                false,
                None,
                Some("fixed runtime registry unavailable"),
            )
            .await?;
            return Err(refusal(
                &state,
                company,
                task,
                &admitted.actor,
                StatusCode::SERVICE_UNAVAILABLE,
                "macos_runtime_registry_unavailable",
            )
            .await);
        }
    };
    let principal = crate::company_os::http_ops::verified_turn_context_from_governance(
        &admitted.actor,
        &admitted.governance,
        false,
        true,
    )
    .principal;
    let task_key = format!(
        "macos-runtime-integration:{}:{}",
        scope.run_id, scope.dispatch_generation
    );
    let mut stream = runtime_control::subscribe_completions();
    let operation = async {
        let driver = registry
            .execute(ToolCall {
                name: TOOL.into(),
                parameters: json!({}),
                call_id: scope.call_id.to_string(),
                idempotency_key: Some(body.request_id.to_string()),
                harness_run: None,
            })
            .await;
        let probe = registry
            .execute(ToolCall {
                name: "bash".into(),
                parameters: json!({"argv":["/usr/bin/true"]}),
                call_id: probe_call_id.to_string(),
                idempotency_key: None,
                harness_run: None,
            })
            .await;
        let command_probe = registry
            .execute(ToolCall {
                name: "bash".into(),
                parameters: json!({"command":"/usr/bin/true"}),
                call_id: command_call_id.to_string(),
                idempotency_key: None,
                harness_run: None,
            })
            .await;
        (driver, probe, command_probe)
    };
    let (driver, probe, command_probe) = super::with_operator(
        OperatorContext {
            pool: pool.clone(),
            scope,
            actor: admitted.actor.clone(),
        },
        runtime_control::with_completion_task_key(
            task_key.clone(),
            crate::tools::company_os_tools::with_company_tool_scope(
                company.to_string(),
                task.to_string(),
                crate::tools::company_os_tools::with_company_tool_principal(
                    Some(principal),
                    operation,
                ),
            ),
        ),
    )
    .await;
    let mut captured = Vec::new();
    let mut missing = false;
    loop {
        match stream.try_recv() {
            Ok(event)
                if belongs(
                    &event,
                    &task_key,
                    scope.call_id,
                    probe_call_id,
                    command_call_id,
                    company,
                ) =>
            {
                captured.push(event)
            }
            Ok(_) => (),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(_) => {
                missing = true;
                break;
            }
        }
    }
    let event_present = |name: &str, id: Uuid, kind: &str| {
        captured.iter().any(|event| {
            event.tool_name.as_deref() == Some(name)
                && event.call_id.as_deref() == Some(id.to_string().as_str())
                && event.event_type == kind
        })
    };
    let completion_matches = |name: &str, id: Uuid, success: bool| {
        captured.iter().any(|event| {
            event.tool_name.as_deref() == Some(name)
                && event.call_id.as_deref() == Some(id.to_string().as_str())
                && event.event_type == "tool_complete"
                && event.success == success
        })
    };
    let probe_completed = event_present("bash", probe_call_id, "tool_start")
        && completion_matches("bash", probe_call_id, false)
        && event_present("bash", command_call_id, "tool_start")
        && completion_matches("bash", command_call_id, false);
    let mut receipt_tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company)
            .await
            .map_err(|error| crate::company_os::db_err("Mac runtime refusal read", error))?;
    let refusal_count: i64 = sqlx::query_scalar("SELECT count(DISTINCT payload->'detail'->>'call_id') FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->>'reason'='macos_runtime_execution_disabled' AND payload->'detail'->>'run_id'=$3 AND payload->'detail'->>'call_id' IN ($4,$5)")
        .bind(company).bind(task).bind(scope.run_id.to_string()).bind(probe_call_id.to_string()).bind(command_call_id.to_string()).fetch_one(&mut *receipt_tx).await
        .map_err(|error| crate::company_os::db_err("Mac runtime canonical refusal receipt", error))?;
    receipt_tx
        .rollback()
        .await
        .map_err(|error| crate::company_os::db_err("close Mac runtime refusal read", error))?;
    let refused = refusal_count == 2;
    let driver_receipt = driver
        .output
        .metadata
        .as_ref()
        .and_then(|value| value.get("macos_runtime_integration_driver"))
        .cloned();
    let success = driver.output.success
        && driver_receipt
            .as_ref()
            .is_some_and(|value| value["passed"] == true)
        && !probe.output.success
        && probe
            .output
            .metadata
            .as_ref()
            .is_some_and(|value| value["reason_code"] == "macos_runtime_execution_disabled")
        && !command_probe.output.success
        && command_probe
            .output
            .metadata
            .as_ref()
            .is_some_and(|value| value["reason_code"] == "macos_runtime_execution_disabled")
        && refused
        && probe_completed
        && event_present(TOOL, scope.call_id, "tool_start")
        && completion_matches(TOOL, scope.call_id, true)
        && !missing;
    let proof = json!({"driver":driver_receipt,"bash_refusal":{"call_id":probe_call_id,"command_call_id":command_call_id,"forms_checked":["argv","command"],
        "reason_code":"macos_runtime_execution_disabled","completion_receipted":probe_completed && refused}});
    let mut persist_error = None;
    for event in captured {
        if let Err(error) = store::persist_event(pool, &admitted, event).await {
            persist_error = Some(error);
            break;
        }
    }
    let success = success && persist_error.is_none();
    store::settle(
        pool,
        &admitted,
        success,
        Some(proof.clone()),
        (!success).then_some("fixed runtime integration evidence failed"),
    )
    .await?;
    if let Some(error) = persist_error {
        return Err(error);
    }
    Ok(Json(
        json!({"schema":SCHEMA,"backend":BACKEND,"diagnostic_kind":KIND,"company_id":company,"task_id":task,
        "run_id":scope.run_id,"dispatch_generation":scope.dispatch_generation,"call_id":scope.call_id,
        "status":if success {"success"} else {"error"},"ok":success,"macos_runtime_integration":proof,
        "runtime_artifact_sha256":runtime_artifact,"general_runtime_enabled":false,
        "runtimeIntegration":"blocked","activationAvailable":false,"replayed":false}),
    ))
}

fn belongs(
    event: &CompletionEvent,
    task_key: &str,
    call: Uuid,
    probe: Uuid,
    command: Uuid,
    company: Uuid,
) -> bool {
    event.task_key.as_deref() == Some(task_key)
        && event.company_id == Some(company)
        && ((event.tool_name.as_deref() == Some(TOOL)
            && event.call_id.as_deref() == Some(call.to_string().as_str()))
            || (event.tool_name.as_deref() == Some("bash")
                && (event.call_id.as_deref() == Some(probe.to_string().as_str())
                    || event.call_id.as_deref() == Some(command.to_string().as_str()))))
        && matches!(event.event_type.as_str(), "tool_start" | "tool_complete")
}
