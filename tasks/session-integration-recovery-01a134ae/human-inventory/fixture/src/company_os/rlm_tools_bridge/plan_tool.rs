//! Registered, bounded Plan execution through the existing admitted RLM bridge.
//! The outer tool and every effect independently enter ToolRegistry. A Plan is
//! orchestration, never a capability to evade a denied `write` or `edit`.

use std::sync::Arc;

use hsm_api_contract::{
    CompanyOp, CompanyOpReceipt, ExecutablePlanNode, ExecutablePlanV1, WorkspaceEffectOperation,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::{
    executable_plan_runtime as runtime, executable_plan_store, model_gateway, workbench_store,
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
        let digest = match (
            params.get("plan_digest").and_then(Value::as_str),
            params.get("helper_name").and_then(Value::as_str),
        ) {
            (Some(digest), None) if !digest.is_empty() && digest.len() <= 128 => digest.to_owned(),
            (None, Some(name)) => {
                let version = params
                    .get("helper_version")
                    .map(|value| {
                        value
                            .as_i64()
                            .filter(|version| *version > 0)
                            .ok_or("helper_version must be a positive integer")
                    })
                    .transpose()?;
                workbench_store::load_helper(&self.pool, self.company_id, name, version)
                    .await?
                    .plan_digest
            }
            _ => return Err("provide exactly one of plan_digest or helper_name".into()),
        };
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
                    "plan_digest"
                        | "helper_name"
                        | "helper_version"
                        | "company_id"
                        | "task_id"
                        | "actor"
                )
            })
        }) {
            return Err(
                "execute_plan accepts only a registered digest and host-bound scope".into(),
            );
        }
        let plan =
            executable_plan_store::load_executable_plan(&self.pool, self.company_id, &digest)
                .await?;
        if plan.task_id.is_some_and(|task_id| task_id != self.task_id) {
            return Err("task-scoped plans cannot be invoked through the shared workbench".into());
        }
        validate_registered_plan_graph(&self.pool, self.company_id, self.task_id, &plan, false)
            .await?;
        let mut request =
            runtime::ExecutablePlanRunRequest::new(self.task_id, gateway.run_id, "rlm_repl");
        request.workspace_root = Some(self.capability.workspace_root.clone());
        let checkpoint =
            runtime::replay_executable_plan(&self.pool, &plan, self.task_id, gateway.run_id)
                .await
                .map_err(|error| error.to_string())?;
        let result = match checkpoint {
            None => runtime::execute_executable_plan(&self.pool, &plan, &request, self).await,
            Some(checkpoint) if checkpoint.status == "running" =>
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
        "Execute or recover a registered bounded Plan by digest or named company helper. Supports pure steps and read/stat/write/patch; every effect uses its ordinary tool authorization."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {
            "plan_digest": {"type": "string"},
            "helper_name": {"type": "string"},
            "helper_version": {"type": "integer", "minimum": 1}
        }, "oneOf": [
            {"required": ["plan_digest"]},
            {"required": ["helper_name"]}
        ], "additionalProperties": false})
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

/// Save and discover immutable company helpers backed by validated plans.
#[derive(Clone)]
pub(super) struct CompanyWorkbenchTool {
    pub pool: PgPool,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub capability: super::RlmBridgeCapability,
}

impl CompanyWorkbenchTool {
    async fn run(&self, params: Value) -> Result<Value, String> {
        let gateway =
            model_gateway::peek_active().ok_or("Workbench access requires an admitted gateway")?;
        if gateway.company_id != self.company_id
            || gateway.task_id != Some(self.task_id)
            || Some(gateway.run_id) != self.capability.run_id
        {
            return Err("Workbench scope does not match its admitted bridge".into());
        }
        let action = params
            .get("action")
            .and_then(Value::as_str)
            .ok_or("action must be list or save")?;
        match action {
            "list" => {
                if params.as_object().is_none_or(|object| {
                    object.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            "action" | "limit" | "company_id" | "task_id" | "actor"
                        )
                    })
                }) {
                    return Err("list accepts only action, limit, and host-bound scope".into());
                }
                let limit = params
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(50)
                    .clamp(1, 100);
                let helpers =
                    workbench_store::list_helpers(&self.pool, self.company_id, limit).await?;
                serde_json::to_value(helpers).map_err(|error| error.to_string())
            }
            "save" => {
                if self.capability.worker_lane != super::super::worker_lane::WorkerLane::Full {
                    return Err("saving workbench helpers requires the full worker lane".into());
                }
                if params.as_object().is_none_or(|object| {
                    object.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            "action"
                                | "name"
                                | "description"
                                | "plan"
                                | "company_id"
                                | "task_id"
                                | "actor"
                        )
                    })
                }) {
                    return Err("save accepts only action, name, description, and plan".into());
                }
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("name is required")?;
                let description = params
                    .get("description")
                    .and_then(Value::as_str)
                    .ok_or("description is required")?;
                workbench_store::validate_helper_metadata(name, description)?;
                let plan_value = params.get("plan").cloned().ok_or("plan is required")?;
                let plan: ExecutablePlanV1 = serde_json::from_value(plan_value)
                    .map_err(|error| format!("workbench plan is invalid: {error}"))?;
                let plan_bytes = serde_json::to_vec(&plan)
                    .map_err(|error| format!("workbench plan serialization failed: {error}"))?;
                if plan_bytes.len() > 1_048_576 {
                    return Err("workbench plan exceeds the 1 MiB size limit".into());
                }
                plan.validate()
                    .map_err(|error| format!("workbench plan validation failed: {error}"))?;
                if plan.company_id != self.company_id || plan.task_id.is_some() {
                    return Err(
                        "shared helpers must belong to this company and have no task_id".into(),
                    );
                }
                validate_registered_plan_graph(
                    &self.pool,
                    self.company_id,
                    self.task_id,
                    &plan,
                    true,
                )
                .await?;
                let actor = self
                    .capability
                    .principal
                    .as_ref()
                    .map(|principal| principal.principal_ref().principal.clone())
                    .filter(|principal| !principal.trim().is_empty())
                    .unwrap_or_else(|| "agent:rlm_repl".into());
                let plan_registration =
                    executable_plan_store::register_executable_plan(&self.pool, &plan, &actor)
                        .await?;
                let helper = workbench_store::register_helper_version(
                    &self.pool,
                    self.company_id,
                    name,
                    description,
                    &plan_registration.plan_digest,
                    &actor,
                )
                .await?;
                serde_json::to_value(helper).map_err(|error| error.to_string())
            }
            _ => Err("action must be list or save".into()),
        }
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWorkbenchTool {
    fn name(&self) -> &str {
        "company_workbench"
    }

    fn description(&self) -> &str {
        "List or save named, immutable company helpers. Helpers are validated ExecutablePlans and run through execute_plan under the current task's tool authority."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "save"]},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "plan": {"type": "object"}
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match self.run(params).await {
            Ok(value) => ToolOutput::success("Workbench request completed")
                .with_metadata(json!({"workbench": value})),
            Err(error) => ToolOutput::error(error),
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
        ExecutablePlanNode::ChildPlan { .. } => Ok(()),
    }
}

async fn validate_registered_plan_graph(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    plan: &ExecutablePlanV1,
    shared_only: bool,
) -> Result<(), String> {
    const MAX_GRAPH_PLANS: usize = 256;
    let mut pending = vec![(
        plan.plan_digest.clone(),
        Some(plan.clone()),
        0usize,
        std::collections::BTreeSet::new(),
    )];
    let mut checked = std::collections::BTreeSet::new();
    while let Some((digest, stored, depth, ancestors)) = pending.pop() {
        if depth > runtime::MAX_RUNTIME_CHILD_DEPTH {
            return Err("workbench helper graph exceeds the nested-plan depth limit".into());
        }
        if ancestors.contains(&digest) {
            return Err("workbench helper graph contains a child-plan cycle".into());
        }
        if !checked.insert(digest.clone()) {
            continue;
        }
        if checked.len() > MAX_GRAPH_PLANS {
            return Err("workbench helper graph exceeds its plan-count limit".into());
        }
        let current = match stored {
            Some(plan) => plan,
            None => executable_plan_store::load_executable_plan(pool, company_id, &digest)
                .await
                .map_err(|error| format!("workbench child plan {digest}: {error}"))?,
        };
        if current.plan_digest != digest {
            return Err(
                "workbench child-plan identity does not match its registered digest".into(),
            );
        }
        let mut child_ancestors = ancestors;
        child_ancestors.insert(digest);
        current
            .validate()
            .map_err(|error| format!("workbench plan validation failed: {error}"))?;
        if current.company_id != company_id
            || current
                .task_id
                .is_some_and(|bound_task| bound_task != task_id)
            || (shared_only && current.task_id.is_some())
        {
            return Err("workbench plan graph crosses its company or task scope".into());
        }
        validate_supported(&current.root)?;
        let mut child_digests = Vec::new();
        collect_child_plan_digests(&current.root, &mut child_digests);
        for child_digest in child_digests {
            pending.push((child_digest, None, depth + 1, child_ancestors.clone()));
        }
    }
    Ok(())
}

fn collect_child_plan_digests(node: &ExecutablePlanNode, output: &mut Vec<String>) {
    match node {
        ExecutablePlanNode::Sequence { steps, .. } => {
            for step in steps {
                collect_child_plan_digests(step, output);
            }
        }
        ExecutablePlanNode::Parallel { branches, .. } => {
            for branch in branches {
                collect_child_plan_digests(branch, output);
            }
        }
        ExecutablePlanNode::ForEach { body, .. } => collect_child_plan_digests(body, output),
        ExecutablePlanNode::ChildPlan { plan_digest, .. } => output.push(plan_digest.clone()),
        ExecutablePlanNode::Let { .. }
        | ExecutablePlanNode::Call { .. }
        | ExecutablePlanNode::WorkspaceEffect { .. }
        | ExecutablePlanNode::Suspend { .. } => {}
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
        // This registry executes one exact, host-bound leaf. Register it once:
        // the default catalog already contains read/write/edit/file_info.
        let mut registry = super::build_scoped_rlm_registry(
            Some(&self.pool),
            self.capability.principal.as_ref(),
            Some(super::capability_channel_scope(
                self.company_id,
                self.task_id,
                &self.capability,
            )),
        );
        #[cfg(test)]
        super::configure_test_mutation_evidence(&mut registry, &self.capability.workspace_root);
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

    async fn resolve_child_plan(
        &self,
        company_id: Uuid,
        plan_digest: &str,
    ) -> Result<ExecutablePlanV1, String> {
        if company_id != self.company_id {
            return Err("child Plan belongs to a different company".into());
        }
        let plan = executable_plan_store::load_executable_plan(&self.pool, company_id, plan_digest)
            .await?;
        validate_registered_plan_graph(&self.pool, self.company_id, self.task_id, &plan, false)
            .await?;
        Ok(plan)
    }
}
