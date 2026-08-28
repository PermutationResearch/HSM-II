//! Integrated Tool Executor
//!
//! Connects the tool system to all HSM-II subsystems:
//! - Social memory (records deliveries, updates reputation)
//! - Stigmergic traces (records tool executions in the field)

use std::sync::Arc;
use tracing::debug;

use crate::agent::AgentId;
use crate::social_memory::DataSensitivity;
use crate::TraceKind;

use super::{ToolCall, ToolCallResult, ToolRegistry};

/// Tool execution integrated with HSM-II systems
pub struct IntegratedToolExecutor {
    registry: ToolRegistry,
    agent_id: AgentId,
    /// Link to world for social memory, traces
    world: Option<Arc<tokio::sync::Mutex<crate::HyperStigmergicMorphogenesis>>>,
}

impl IntegratedToolExecutor {
    pub fn new(agent_id: AgentId) -> Self {
        Self {
            registry: ToolRegistry::with_default_tools(),
            agent_id,
            world: None,
        }
    }

    pub fn with_world(
        mut self,
        world: Arc<tokio::sync::Mutex<crate::HyperStigmergicMorphogenesis>>,
    ) -> Self {
        self.world = Some(world);
        self
    }

    /// Execute a tool with full HSM-II integration
    pub async fn execute(
        &mut self,
        call: ToolCall,
        task_key: &str,
        sensitivity: DataSensitivity,
    ) -> ToolCallResult {
        let started_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let deadline_secs: u64 = 300; // 5 min

        // 1. Record promise + starting trace in a single lock acquisition
        let promise_id = if let Some(world_arc) = &self.world {
            let mut world = world_arc.lock().await;
            let pid = world.record_agent_promise(
                self.agent_id,
                None,
                task_key,
                &format!("Execute tool {} for task {}", call.name, task_key),
                sensitivity.clone(),
                Some(started_at + deadline_secs),
            );
            world.record_agent_trace(
                self.agent_id,
                "local-agent",
                Some(task_key),
                TraceKind::QueryPlanned,
                &format!("Tool {} invoked", call.name),
                None,
                Some(0.5),
                sensitivity.clone(),
            );
            Some(pid)
        } else {
            None
        };

        // 2. Execute the tool with a timeout
        debug!("Executing tool: {} for task {}", call.name, task_key);
        let result = match tokio::time::timeout(
            std::time::Duration::from_secs(deadline_secs),
            self.registry.execute(call.clone()),
        )
        .await
        {
            Ok(r) => r,
            Err(_elapsed) => {
                tracing::warn!("Tool {} timed out after {}s", call.name, deadline_secs);
                ToolCallResult {
                    call: call.clone(),
                    output: super::ToolOutput::error(format!(
                        "Tool execution timed out after {}s",
                        deadline_secs
                    )),
                    duration_ms: deadline_secs * 1000,
                    timestamp: chrono::Utc::now(),
                }
            }
        };

        let completed_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // 3. Record delivery + completion trace in a single lock acquisition
        if let Some(world_arc) = &self.world {
            let mut world = world_arc.lock().await;

            if let Some(ref pid) = promise_id {
                let success = result.output.success;
                let quality = if success { 0.8 } else { 0.2 };
                let on_time = completed_at < started_at + deadline_secs;
                let safe = !result.output.result.contains("password")
                    && !result.output.result.contains("secret");

                world.resolve_agent_promise(
                    pid,
                    if success {
                        crate::social_memory::PromiseStatus::Kept
                    } else {
                        crate::social_memory::PromiseStatus::Broken
                    },
                    Some(self.agent_id),
                    Some(quality),
                    Some(on_time),
                    Some(safe),
                    &[],
                );
                world.record_agent_delivery(
                    self.agent_id,
                    &format!("tool:{}", call.name),
                    success,
                    quality,
                    on_time,
                    safe,
                    &[],
                );
            }

            let trace_kind = if result.output.success {
                TraceKind::DeliveryRecorded
            } else {
                TraceKind::Observation
            };
            world.record_agent_trace(
                self.agent_id,
                "local-agent",
                Some(task_key),
                trace_kind,
                &format!(
                    "Tool {} completed: success={}",
                    call.name, result.output.success
                ),
                Some(result.output.success),
                Some(if result.output.success { 0.9 } else { 0.3 }),
                sensitivity,
            );
        }

        result
    }

    /// Get tool registry for direct access
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// Get mutable registry
    pub fn registry_mut(&mut self) -> &mut ToolRegistry {
        &mut self.registry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_basic_execution() {
        let agent_id: AgentId = 1;
        let mut executor = IntegratedToolExecutor::new(agent_id);

        let call = ToolCall {
            name: "bash".to_string(),
            parameters: serde_json::json!({"command": "echo hello"}),
            call_id: "test-1".to_string(),
        };

        let result = executor
            .execute(call, "test-task", DataSensitivity::Internal)
            .await;
        assert!(result.output.success);
    }
}
