//! Registered, bounded Plan execution through the existing admitted RLM bridge.
//! The outer tool and every effect independently enter ToolRegistry. A Plan is
//! orchestration, never a capability to evade a denied `write` or `edit`.

use std::sync::Arc;

use hsm_api_contract::{CompanyOp, CompanyOpReceipt, ExecutablePlanNode, WorkspaceEffectOperation};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::{
    executable_plan_runtime as runtime, executable_plan_store, execution_log, model_gateway,
    workspace_effect::{self, WorkspaceEffect, WorkspaceEffectReceipt},
};
use crate::tools::{Tool, ToolCall, ToolOutput};

pub(super) const NAME: &str = "execute_plan";

#[derive(Clone)]
pub(super) struct RegisteredPlanTool {
    pub pool: PgPool,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub capability: super::RlmBridgeCapability,
}

impl RegisteredPlanTool {
    async fn run(&self, params: Value) -> Result<runtime::ExecutablePlanRunResult, String> {
        let digest = params
            .get("plan_digest")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .ok_or("plan_digest must identify a registered Plan")?;
        let gateway =
            model_gateway::peek_active().ok_or("Plan execution requires an admitted gateway")?;
        if gateway.company_id != self.company_id
            || gateway.task_id != Some(self.task_id)
            || Some(gateway.run_id) != self.capability.run_id
        {
            return Err("Plan execution scope does not match its admitted bridge".into());
        }
        // No raw plan, approval value, root path, actor, or caller-selected run.
        if params.as_object().is_none_or(|object| {
            object.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "plan_digest" | "company_id" | "task_id" | "actor"
                )
            })
        }) {
            return Err(
                "execute_plan accepts only a registered digest and host-bound scope".into(),
            );
        }
        let plan = executable_plan_store::load_executable_plan(&self.pool, self.company_id, digest)
            .await?;
        validate_supported(&plan.root)?;
        let mut request =
            runtime::ExecutablePlanRunRequest::new(self.task_id, gateway.run_id, "rlm_repl");
        request.workspace_root = Some(self.capability.workspace_root.clone());
        let checkpoint = execution_log::latest_executable_plan_checkpoint(
            &self.pool,
            self.task_id,
            self.company_id,
            gateway.run_id,
            digest,
        )
        .await
        .map_err(|error| error.to_string())?;
        let result = match checkpoint {
            None => runtime::execute_executable_plan(&self.pool, &plan, &request, self).await,
            Some((_, checkpoint)) if checkpoint.status == "running" =>
                runtime::resume_executable_plan(&self.pool, &plan, request, self).await,
            Some(_) => return Err("Plan is already settled or suspended; no model-side replay or approval is permitted".into()),
        };
        result.map_err(|error| error.to_string())
    }
}

#[async_trait::async_trait]
impl Tool for RegisteredPlanTool {
    fn name(&self) -> &str {
        NAME
    }
    fn description(&self) -> &str {
        "Execute or recover a registered bounded Plan by digest. Supports pure steps and read/stat/write/patch; every effect uses its ordinary tool authorization."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"plan_digest": {"type": "string"}},
            "required": ["plan_digest"], "additionalProperties": false})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        match self.run(params).await {
            Ok(result) => {
                let success = result.status == runtime::PlanTerminalStatus::Succeeded;
                let metadata = match serde_json::to_value(&result) {
                    Ok(value) => value,
                    Err(error) => return ToolOutput::error(error.to_string()),
                };
                let output = if success {
                    ToolOutput::success("Plan completed")
                } else {
                    ToolOutput::error(format!("Plan settled as {:?}", result.status))
                };
                output.with_metadata(json!({"executable_plan": metadata}))
            }
            Err(error) => {
                super::record_bridge_refusal(
                    Some(&self.pool),
                    self.company_id,
                    self.task_id,
                    self.capability.run_id,
                    NAME,
                    &error,
                )
                .await;
                ToolOutput::error(error)
            }
        }
    }
}

fn validate_supported(node: &ExecutablePlanNode) -> Result<(), String> {
    match node {
        ExecutablePlanNode::Sequence { steps, .. } => steps.iter().try_for_each(validate_supported),
        ExecutablePlanNode::Parallel { branches, .. } => {
            branches.iter().try_for_each(validate_supported)
        }
        ExecutablePlanNode::ForEach { body, .. } => validate_supported(body),
        ExecutablePlanNode::Let { .. } => Ok(()),
        ExecutablePlanNode::WorkspaceEffect { operation, .. } => effect_call(operation).map(|_| ()),
        ExecutablePlanNode::Call { .. } => {
            Err("CompanyOp Plan execution requires a governed adapter and is not admitted".into())
        }
        ExecutablePlanNode::Suspend { .. } => {
            Err("Plan approval resumption is not exposed to the model bridge".into())
        }
        ExecutablePlanNode::ChildPlan { .. } => {
            Err("child Plans are not admitted by this initial bridge adapter".into())
        }
    }
}

fn effect_call(operation: &WorkspaceEffectOperation) -> Result<(&'static str, Value), String> {
    match operation {
        WorkspaceEffectOperation::Read { path } => Ok(("read", json!({"path": path}))),
        WorkspaceEffectOperation::Stat { path } => Ok(("file_info", json!({"path": path}))),
        WorkspaceEffectOperation::Write {
            path,
            content,
            expected_file_digest,
        } => {
            let mut params = json!({"path": path, "content": content});
            if let Some(digest) = expected_file_digest {
                params["expected_file_digest"] = json!(digest);
            }
            Ok(("write", params))
        }
        WorkspaceEffectOperation::Patch {
            path,
            old_string,
            new_string,
            expected_file_digest,
        } => Ok((
            "edit",
            json!({"path": path, "old_string": old_string, "new_string": new_string,
                "expected_file_digest": expected_file_digest}),
        )),
        _ => Err("this WorkspaceEffect has no admitted bridge tool mapping".into()),
    }
}

struct ExactWorkspaceEffectTool {
    name: &'static str,
    params: Value,
    effect: WorkspaceEffect,
    pool: PgPool,
    workspace_root: std::path::PathBuf,
}

#[async_trait::async_trait]
impl Tool for ExactWorkspaceEffectTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "Execute the exact host-bound Plan workspace effect."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        if params != self.params {
            return ToolOutput::error("Plan effect parameters changed after admission");
        }
        let receipt = workspace_effect::execute_workspace_effect(
            &self.pool,
            &self.workspace_root,
            &self.effect,
        )
        .await;
        let output = if receipt.is_confirmed_publish() {
            ToolOutput::success(receipt.model_message())
        } else {
            ToolOutput::error(receipt.model_message())
        };
        match serde_json::to_value(receipt) {
            Ok(receipt) => output.with_metadata(json!({"plan_effect_receipt": receipt})),
            Err(error) => ToolOutput::error(error.to_string()),
        }
    }
}

#[async_trait::async_trait]
impl runtime::ExecutablePlanEffectExecutor for RegisteredPlanTool {
    async fn execute_company_op(&self, _operation: CompanyOp) -> Result<CompanyOpReceipt, String> {
        Err("CompanyOp has no governed Plan bridge adapter".into())
    }
    async fn execute_workspace_effect(
        &self,
        effect: WorkspaceEffect,
    ) -> Result<WorkspaceEffectReceipt, String> {
        let (name, params) = effect_call(&effect.operation)?;
        if !super::rlm_tool_allowed(name, self.capability.worker_lane) {
            let reason = "Plan effect tool is outside the admitted bridge lane";
            super::record_bridge_refusal(
                Some(&self.pool),
                self.company_id,
                self.task_id,
                self.capability.run_id,
                name,
                reason,
            )
            .await;
            return Err(reason.into());
        }
        let mut registry = super::build_rlm_registry(
            Some(&self.pool),
            self.capability.principal.as_ref(),
            Some(super::capability_channel_scope(
                self.company_id,
                self.task_id,
                &self.capability,
            )),
        );
        let mut envelope =
            crate::harness::HarnessRunEnvelope::lead_thread(self.task_id.to_string());
        envelope.run.turn_id = self.capability.run_id.map(|id| id.to_string());
        envelope.run.correlation_id = self
            .capability
            .run_id
            .map(|id| format!("{}:{id}", self.company_id));
        envelope.principal = self
            .capability
            .principal
            .as_ref()
            .map(crate::tools::agent_channel_tool::AttestedAgentPrincipal::principal_ref);
        registry.set_harness_context(Some(envelope));
        registry.register(Arc::new(ExactWorkspaceEffectTool {
            name,
            params: params.clone(),
            effect: effect.clone(),
            pool: self.pool.clone(),
            workspace_root: self.capability.workspace_root.clone(),
        }));
        let result = registry
            .execute(ToolCall {
                name: name.into(),
                parameters: params,
                call_id: format!("plan-effect:{}", effect.effect_id),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        if let Some(receipt) = result
            .output
            .metadata
            .as_ref()
            .and_then(|value| value.get("plan_effect_receipt"))
        {
            return serde_json::from_value(receipt.clone()).map_err(|error| error.to_string());
        }
        let reason = result
            .output
            .error
            .unwrap_or_else(|| "Plan effect authorization returned no settled receipt".into());
        super::record_bridge_refusal(
            Some(&self.pool),
            self.company_id,
            self.task_id,
            self.capability.run_id,
            name,
            &reason,
        )
        .await;
        Err(reason)
    }
}
