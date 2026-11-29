//! Private fixed diagnostic; absent from model tool registration.

use super::{Tool, ToolAnnotations, ToolOutput};
use crate::company_os::macos_runtime::{self, DriverPins};
use crate::harness::macos_workspace_baseline::BaselineScope;
use serde_json::{json, Value};

pub(crate) struct MacosRuntimeIntegrationTool {
    scope: BaselineScope,
    pins: DriverPins,
    principal: String,
    bearer: String,
}

impl MacosRuntimeIntegrationTool {
    pub(crate) fn new(
        scope: BaselineScope,
        pins: DriverPins,
        principal: String,
        bearer: String,
    ) -> Self {
        Self {
            scope,
            pins,
            principal,
            bearer,
        }
    }
}

#[async_trait::async_trait]
impl Tool for MacosRuntimeIntegrationTool {
    fn name(&self) -> &str {
        macos_runtime::TOOL
    }
    fn description(&self) -> &str {
        "Run the fixed operator Mac runtime integration diagnostic while general execution stays disabled"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations {
            safety: Some("privileged".into()),
            effect: Some("code_execution".into()),
            permissions: vec!["subprocess:execute".into()],
            approval: Some("runtime_policy".into()),
            compaction: Some("pinned".into()),
        }
    }
    async fn execute(&self, parameters: Value) -> ToolOutput {
        if !parameters.as_object().is_some_and(|row| {
            row.is_empty()
                || (row.len() == 2
                    && row.get("company_id") == Some(&json!(self.scope.company_id))
                    && row.get("task_id") == Some(&json!(self.scope.task_id)))
        }) {
            return ToolOutput::error(
                "fixed Mac runtime diagnostic accepts no execution parameters",
            );
        }
        match macos_runtime::driver_execute(&self.pins, self.scope, &self.principal, &self.bearer)
            .await
        {
            Ok(receipt) => {
                let output = if receipt["passed"] == true {
                    ToolOutput::success("fixed Mac runtime integration diagnostic passed")
                } else {
                    ToolOutput::error("fixed Mac runtime integration diagnostic failed")
                };
                output.with_metadata(json!({"macos_runtime_integration_driver":receipt}))
            }
            Err(reason) => ToolOutput::error(reason),
        }
    }
}
