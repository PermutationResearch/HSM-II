//! Fixed operator diagnostic; deliberately absent from model tool registration.

use serde_json::{json, Value};

use crate::harness::macos_workspace_baseline::{self, BaselineScope, ExecutorPins};

use super::{Tool, ToolAnnotations, ToolOutput};

pub(crate) const TOOL_NAME: &str = "company_workspace_baseline_selftest";

pub(crate) struct WorkspaceBaselineTool {
    scope: BaselineScope,
    pins: ExecutorPins,
}

impl WorkspaceBaselineTool {
    pub(crate) fn new(scope: BaselineScope, pins: ExecutorPins) -> Self {
        Self { scope, pins }
    }
}

#[async_trait::async_trait]
impl Tool for WorkspaceBaselineTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn description(&self) -> &str {
        "Execute the fixed operator-approved Mac workspace baseline diagnostic"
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
        // Company tools receive these two defaults from the registry after
        // caller-parameter validation. They cannot select this recipe's scope.
        let valid = parameters.as_object().is_some_and(|object| {
            object.is_empty()
                || (object.len() == 2
                    && object.get("company_id") == Some(&json!(self.scope.company_id))
                    && object.get("task_id") == Some(&json!(self.scope.task_id)))
        });
        if !valid {
            return ToolOutput::error("fixed baseline accepts no execution parameters");
        }
        match macos_workspace_baseline::execute(self.scope, self.pins.clone()).await {
            Ok(receipt) => ToolOutput::success("fixed Mac workspace baseline completed")
                .with_metadata(json!({"workspace_baseline": receipt})),
            Err(error) => ToolOutput::error(error),
        }
    }
}
