use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::io::Read;
use std::path::PathBuf;
use uuid::Uuid;

use super::{
    store::{self, Admission, ApiError},
    BACKEND, KIND, SCHEMA, TOOL,
};
use crate::company_os::{http_ops::VerifiedMutationAdmission, no_db};
use crate::{
    console::ConsoleState,
    harness::macos_workspace_baseline::ExecutorPins,
    runtime_control::{self, CompletionEvent},
    tools::{ToolCall, ToolPermissionContext, ToolRegistry},
};

#[derive(Clone)]
struct Config {
    enabled: bool,
    pins: Option<ExecutorPins>,
    runtime_artifact_sha256: Option<String>,
}

impl Config {
    fn from_environment() -> Self {
        let enabled = std::env::var("HSM_MACOS_PACKAGE0_SELFTEST").ok().as_deref() == Some("1");
        let pins = std::env::var_os("HSM_MACOS_PACKAGE0_PYTHON_PATH")
            .zip(std::env::var("HSM_MACOS_PACKAGE0_PYTHON_SHA256").ok())
            .map(|(path, sha256)| ExecutorPins {
                python_path: PathBuf::from(path),
                python_sha256: sha256,
            });
        Self {
            enabled,
            pins,
            runtime_artifact_sha256: enabled.then(runtime_artifact_sha256).flatten(),
        }
    }
}

fn runtime_artifact_sha256() -> Option<String> {
    let mut file = std::fs::File::open(std::env::current_exe().ok()?).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 * 1024 {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(format!("sha256:{:x}", hasher.finalize()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub request_id: Uuid,
}

pub(crate) fn router() -> Router<ConsoleState> {
    configured_router(Config::from_environment())
}

fn configured_router(config: Config) -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/workspace-baseline-selftest",
            post(post_selftest),
        )
        .layer(Extension(config))
}

#[cfg(test)]
pub(super) fn test_router(enabled: bool) -> Router<ConsoleState> {
    configured_router(Config {
        enabled,
        pins: None,
        runtime_artifact_sha256: None,
    })
}

async fn refusal(
    state: &ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    status: StatusCode,
    code: &str,
) -> ApiError {
    let body = json!({"error":code,"reason_code":code});
    if status.is_client_error() {
        super::super::http_worker::record_dispatch_refusal(
            state,
            company_id,
            task_id,
            Some(actor.into()),
            hsm_agent_runtime::RuntimeSurface::Console,
            status,
            &body,
            None,
        )
        .await;
        super::super::http_worker::record_governance_refusal(
            state,
            company_id,
            actor,
            "company_mutation_refused",
            "workspace_baseline",
            task_id.to_string(),
            status,
            &body,
        )
        .await;
    }
    (status, Json(body))
}

async fn post_selftest(
    State(state): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Extension(config): Extension<Config>,
    body: Result<Json<Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    if admission.require_company(company_id).is_err() {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "workspace_baseline_company_mismatch",
        )
        .await);
    }
    let body = match body {
        Ok(Json(body)) if !body.request_id.is_nil() => body,
        _ => {
            return Err(refusal(
                &state,
                company_id,
                task_id,
                &admission.actor,
                StatusCode::BAD_REQUEST,
                "workspace_baseline_request_invalid",
            )
            .await)
        }
    };
    if !config.enabled {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "workspace_baseline_selftest_disabled",
        )
        .await);
    }
    if !cfg!(target_os = "macos") {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::SERVICE_UNAVAILABLE,
            "workspace_baseline_native_mac_required",
        )
        .await);
    }
    let Some(pins) = config.pins else {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::SERVICE_UNAVAILABLE,
            "workspace_baseline_configuration_missing",
        )
        .await);
    };
    if ToolPermissionContext::from_env().check(TOOL).is_err() {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "workspace_baseline_tool_policy_denied",
        )
        .await);
    }
    let Some(runtime_artifact_sha256) = config.runtime_artifact_sha256 else {
        return Err(refusal(
            &state,
            company_id,
            task_id,
            &admission.actor,
            StatusCode::SERVICE_UNAVAILABLE,
            "workspace_baseline_runtime_artifact_unavailable",
        )
        .await);
    };
    let admitted = match store::admit(
        pool,
        &headers,
        &admission,
        task_id,
        body.request_id,
        &runtime_artifact_sha256,
    )
    .await
    {
        Ok(Admission::Replay(value)) => return Ok(Json(value)),
        Ok(Admission::Execute(admitted)) => admitted,
        Err((status, Json(value))) => {
            let code = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("workspace_baseline_admission_failed");
            return Err(refusal(&state, company_id, task_id, &admission.actor, status, code).await);
        }
    };
    let scope = admitted.scope;
    let task_key = format!(
        "workspace-baseline:{}:{}",
        scope.run_id, scope.dispatch_generation
    );
    let mut events = runtime_control::subscribe_completions();
    let mut registry = match ToolRegistry::for_workspace_baseline_operator(
        scope,
        pins,
        ToolPermissionContext::allow_only([TOOL]),
    ) {
        Ok(registry) => registry,
        Err(_) => {
            store::settle(
                pool,
                &admitted,
                false,
                None,
                Some("fixed baseline registry unavailable"),
            )
            .await?;
            return Err(refusal(
                &state,
                company_id,
                task_id,
                &admission.actor,
                StatusCode::SERVICE_UNAVAILABLE,
                "workspace_baseline_registry_unavailable",
            )
            .await);
        }
    };
    let call = ToolCall {
        name: TOOL.into(),
        parameters: json!({}),
        call_id: scope.call_id.to_string(),
        idempotency_key: Some(body.request_id.to_string()),
        harness_run: None,
    };
    let principal = super::super::http_ops::verified_turn_context_from_governance(
        &admitted.actor,
        &admitted.governance,
        false,
        true,
    )
    .principal;
    let result = runtime_control::with_completion_task_key(
        task_key.clone(),
        crate::tools::company_os_tools::with_company_tool_scope(
            company_id.to_string(),
            task_id.to_string(),
            crate::tools::company_os_tools::with_company_tool_principal(
                Some(principal),
                registry.execute(call),
            ),
        ),
    )
    .await;
    let mut captured = Vec::new();
    let mut missing = false;
    loop {
        match events.try_recv() {
            Ok(event) if belongs(&event, &task_key, scope.call_id, company_id) => {
                captured.push(event)
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(_) => {
                missing = true;
                break;
            }
        }
    }
    let start = captured
        .iter()
        .find(|event| event.event_type == "tool_start");
    let complete = captured
        .iter()
        .find(|event| event.event_type == "tool_complete");
    let receipt = complete.and_then(|event| event.workspace_baseline.as_ref());
    let confirmed = receipt.is_some_and(|receipt| {
        receipt.matches_scope(
            company_id,
            task_id,
            scope.run_id,
            scope.dispatch_generation,
            scope.call_id,
        )
    });
    let success = result.output.success
        && start.is_some()
        && complete.is_some_and(|event| event.success)
        && confirmed
        && !missing;
    let receipt = if success {
        receipt.and_then(|receipt| serde_json::to_value(receipt).ok())
    } else {
        None
    };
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
        if success { receipt.clone() } else { None },
        (!success).then_some("fixed baseline execution or required receipt failed"),
    )
    .await?;
    if let Some(error) = persist_error {
        return Err(error);
    }
    Ok(Json(
        json!({"schema":SCHEMA,"backend":BACKEND,"diagnostic_kind":KIND,
        "company_id":company_id,"task_id":task_id,"run_id":scope.run_id,
        "dispatch_generation":scope.dispatch_generation,"call_id":scope.call_id,
        "status":if success {"success"} else {"error"},"ok":success,
        "workspace_baseline":receipt,"runtime_artifact_sha256":admitted.runtime_artifact_sha256,
        "general_runtime_enabled":false,"replayed":false}),
    ))
}

pub(super) fn belongs(
    event: &CompletionEvent,
    task_key: &str,
    call_id: Uuid,
    company_id: Uuid,
) -> bool {
    event.task_key.as_deref() == Some(task_key)
        && event.call_id.as_deref() == Some(call_id.to_string().as_str())
        && event.company_id == Some(company_id)
        && event.tool_name.as_deref() == Some(TOOL)
        && matches!(event.event_type.as_str(), "tool_start" | "tool_complete")
}
