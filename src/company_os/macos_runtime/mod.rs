//! Selected Mac runtime preparation never authorizes general command execution.

mod driver;
mod http;

pub(crate) use driver::{execute as driver_execute, DriverPins};
pub(crate) use http::router;

use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

pub(crate) const TOOL: &str = "company_macos_runtime_integration_selftest";
pub(crate) const SCHEMA: &str = "hsm.company_os.macos_runtime_integration_selftest.v1";
pub(crate) const BACKEND: &str = "hsm_operator_macos_runtime_integration_v1";
pub(crate) const KIND: &str = "macos_runtime_fixed_integration_v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeSelection {
    Docker,
    MacosPilot,
    Invalid,
}

impl RuntimeSelection {
    pub(crate) fn from_environment() -> Self {
        Self::parse(
            std::env::var("HSM_COMPANY_WORKSPACE_RUNTIME")
                .ok()
                .as_deref(),
        )
    }

    fn parse(value: Option<&str>) -> Self {
        match value {
            None | Some("docker") => Self::Docker,
            Some("macos_pilot") => Self::MacosPilot,
            Some(_) => Self::Invalid,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::MacosPilot => "macos_pilot",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Clone)]
pub(crate) struct OperatorContext {
    pub pool: PgPool,
    pub scope: crate::harness::macos_workspace_baseline::BaselineScope,
    pub actor: String,
}

tokio::task_local! {
    static SELECTION: RuntimeSelection;
    static OPERATOR: OperatorContext;
    static CALL_ID: String;
}

pub(crate) async fn with_selection<F: std::future::Future>(
    selection: RuntimeSelection,
    call_id: String,
    future: F,
) -> F::Output {
    SELECTION
        .scope(selection, CALL_ID.scope(call_id, future))
        .await
}

pub(crate) async fn with_operator<F: std::future::Future>(
    context: OperatorContext,
    future: F,
) -> F::Output {
    OPERATOR.scope(context, future).await
}

/// Called before every Bash branch, including argv, Docker staging and unsafe-host opt-outs.
pub(crate) async fn shell_refusal() -> Option<&'static str> {
    let selection = SELECTION
        .try_with(|selection| *selection)
        .unwrap_or_else(|_| RuntimeSelection::from_environment());
    let reason = match selection {
        RuntimeSelection::Docker => return None,
        RuntimeSelection::MacosPilot => "macos_runtime_execution_disabled",
        RuntimeSelection::Invalid => "workspace_runtime_configuration_invalid",
    };
    let operator = OPERATOR.try_with(Clone::clone).ok();
    let gateway = super::model_gateway::peek_active();
    let lease = super::worker_environment_lease::current_context();
    let identity = operator
        .map(|context| {
            (
                context.pool,
                context.scope.company_id,
                context.scope.task_id,
                context.scope.run_id,
                Some(context.scope.dispatch_generation),
                Some(context.actor),
            )
        })
        .or_else(|| {
            lease.map(|context| {
                (
                    context.pool,
                    context.owner.company_id,
                    context.owner.task_id,
                    context.owner.run_id,
                    Some(context.owner.dispatch_generation),
                    None,
                )
            })
        })
        .or_else(|| {
            gateway.and_then(|context| {
                context.task_id.map(|task| {
                    (
                        context.pool,
                        context.company_id,
                        task,
                        context.run_id,
                        None,
                        None,
                    )
                })
            })
        });
    if let Some((pool, company, task, run, generation, actor)) = identity {
        super::http_worker::record_dispatch_refusal_with_pool(&pool, company, task, actor,
            hsm_agent_runtime::RuntimeSurface::Console, StatusCode::FORBIDDEN,
            &json!({"error":reason,"reason_code":reason,"run_id":run,"dispatch_generation":generation,
                "call_id":CALL_ID.try_with(Clone::clone).ok(),
                "runtimeIntegration":"blocked","activationAvailable":false}), None).await;
    }
    Some(reason)
}
