//! Facade exposing existing registry tools through the `hsm-agent-tools`
//! trait (nanocodex adoption Phase 4, monolith half).
//!
//! A [`RegistryToolFacade`] wraps one existing [`crate::tools::Tool`]
//! WITHOUT changing its behaviour: the manual `parameters_schema()` passes
//! through byte-identical (schema-equivalence is pinned by test), and
//! execution delegates to the tool's own `execute`. Capability checks are
//! not weakened because nothing here bypasses them — a wrapped tool runs
//! exactly the code it always ran, and tools that require a company scope
//! still refuse outside one.
//!
//! This is the migration seam: new tools are written with `#[tool]` against
//! the crate trait; old tools are wrapped, not rewritten. Both kinds sit in
//! one `hsm_agent_tools::Tools` registry.

use std::sync::Arc;

use async_trait::async_trait;
use hsm_agent_tools::{Tool as AgentTool, ToolContext, ToolDefinition, ToolExecution, ToolInput};

use crate::tools::{Tool as RegistryTool, ToolCall, ToolDescriptor, ToolRegistry};

/// One existing registry tool, exposed through the crate trait.
pub struct RegistryToolFacade {
    inner: Arc<dyn RegistryTool>,
}

impl RegistryToolFacade {
    pub fn new(inner: Arc<dyn RegistryTool>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl AgentTool for RegistryToolFacade {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn definition(&self) -> ToolDefinition {
        // The manual schema is authoritative and passes through unchanged.
        ToolDefinition::function(
            self.inner.name(),
            self.inner.description(),
            self.inner.parameters_schema(),
        )
    }

    async fn execute(&self, input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
        let params = match input.decode_json::<serde_json::Value>() {
            Ok(params) => params,
            Err(error) => return ToolExecution::error(error.to_string()),
        };
        let output = self.inner.execute(params).await;
        if output.success {
            ToolExecution::text(output.result)
        } else {
            ToolExecution::error(
                output
                    .error
                    .unwrap_or_else(|| "tool reported failure without an error message".to_owned()),
            )
        }
    }
}

/// One model-visible descriptor backed by the complete legacy registry
/// execution boundary.
///
/// Unlike [`RegistryToolFacade`], this adapter never calls an individual
/// legacy tool directly. Every call enters [`ToolRegistry::execute`], retaining
/// its policy, principal, approval, checkpoint, retry, spill, and telemetry
/// behavior while the provider loop uses the typed `hsm-agent-tools` surface.
pub struct RegistryBackedToolFacade {
    registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
    descriptor: ToolDescriptor,
    company_gateway: Option<crate::company_os::model_gateway::ActiveLlmGateway>,
    application_authority: Option<super::application_authority::ApplicationAuthority>,
    workspace_root: Option<std::path::PathBuf>,
}

impl RegistryBackedToolFacade {
    /// Resolve and snapshot one model-visible descriptor from the governed
    /// registry. Execution still resolves the tool by name inside the registry,
    /// so removing or denying a tool after construction fails closed.
    pub async fn from_registry(
        registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
        name: &str,
    ) -> Result<Self, String> {
        let descriptor = {
            let registry = registry.lock().await;
            registry
                .get(name)
                .ok_or_else(|| format!("registry tool `{name}` is not model-visible"))?
                .descriptor()
        };
        Ok(Self {
            registry,
            descriptor,
            company_gateway: None,
            application_authority: None,
            workspace_root: None,
        })
    }

    pub(crate) fn with_application_authority(
        mut self,
        authority: Option<super::application_authority::ApplicationAuthority>,
    ) -> Self {
        self.application_authority = authority;
        self
    }

    /// Confine the tool's filesystem paths to `root` for every call. Like the
    /// gateway, the scope is re-entered per call because agent drivers execute
    /// tools on spawned tasks that task-locals do not follow.
    #[must_use]
    pub fn with_workspace_root(mut self, root: std::path::PathBuf) -> Self {
        self.workspace_root = Some(root);
        self
    }

    /// Re-enter the immutable Company gateway around registry execution.
    /// Agent drivers run on a spawned Tokio task, so the route's task-local
    /// scope does not otherwise reach tool-budget and Company attribution
    /// checks inside [`ToolRegistry::execute`].
    #[must_use]
    pub fn with_company_gateway(
        mut self,
        gateway: crate::company_os::model_gateway::ActiveLlmGateway,
    ) -> Self {
        self.company_gateway = Some(gateway);
        self
    }

    fn execution_from_output(output: crate::tools::ToolOutput) -> ToolExecution {
        let policy = output
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("tool_policy"))
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok());
        let mut execution = if output.success {
            ToolExecution::text(output.result)
        } else {
            let error = output
                .error
                .unwrap_or_else(|| "tool reported failure without an error message".to_owned());
            if output.result.trim().is_empty() {
                ToolExecution::error(error)
            } else {
                ToolExecution::error(format!("{error}\n\nDetails: {}", output.result))
            }
        };
        if let Some(policy) = policy {
            execution = execution.with_tool_policy(policy);
        }
        execution
    }
}

#[async_trait]
impl AgentTool for RegistryBackedToolFacade {
    fn name(&self) -> &str {
        &self.descriptor.name
    }

    fn definition(&self) -> ToolDefinition {
        let mut definition = ToolDefinition::function(
            self.descriptor.name.clone(),
            self.descriptor.description.clone(),
            self.descriptor.input_schema.clone(),
        );
        if let Some(schema) = self.descriptor.output_schema.clone() {
            definition = definition.with_output_schema(schema);
        }
        // Host-only: the legacy annotation's microcompaction declaration
        // rides along without touching the serialized (wire) definition.
        if let Some(compaction) = self.descriptor.annotations.tool_compaction() {
            definition = definition.with_compaction(compaction);
        }
        definition
    }

    async fn execute(&self, input: ToolInput, context: ToolContext<'_>) -> ToolExecution {
        let parameters = match input.decode_json::<serde_json::Value>() {
            Ok(parameters) => parameters,
            Err(error) => return ToolExecution::error(error.to_string()),
        };
        let call = ToolCall {
            name: self.descriptor.name.clone(),
            parameters,
            call_id: context.call_id.to_owned(),
            harness_run: None,
            idempotency_key: None,
        };
        // A background tool may legitimately re-enter the same registry.
        // Snapshot its governed execution state, then release the mutex before
        // awaiting the call.
        let mut execution_registry = {
            let registry = self.registry.lock().await;
            registry.fork_for_execution()
        };
        let run = async {
            if let Some(gateway) = self.company_gateway.clone() {
                crate::company_os::model_gateway::with_company_llm_scope(gateway, async {
                    execution_registry.execute(call).await
                })
                .await
            } else {
                execution_registry.execute(call).await
            }
        };
        let run =
            super::application_authority::with_authority(self.application_authority.clone(), run);
        let result = match self.workspace_root.clone() {
            Some(root) => crate::harness::with_tool_workspace_root(root, run).await,
            None => run.await,
        };
        Self::execution_from_output(result.output)
    }
}

#[cfg(test)]
mod tests {
    use hsm_agent_tools::Tools;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::tools::api_tools::{Base64Tool, JsonParseTool};
    use crate::tools::{ToolOutput, ToolPermissionContext, ToolRegistry};

    fn facade(tool: impl RegistryTool + 'static) -> RegistryToolFacade {
        RegistryToolFacade::new(Arc::new(tool))
    }

    fn context<'a>() -> ToolContext<'a> {
        ToolContext {
            session_id: "s",
            call_id: "c",
        }
    }

    #[test]
    fn facade_schemas_are_byte_identical_to_the_manual_schemas() {
        for (wrapped, manual) in [
            (facade(JsonParseTool), JsonParseTool.parameters_schema()),
            (facade(Base64Tool), Base64Tool.parameters_schema()),
        ] {
            let definition = wrapped.definition();
            assert_eq!(definition.parameters, manual);
            assert_eq!(definition.name, wrapped.name());
        }
    }

    #[tokio::test]
    async fn wrapped_tools_execute_with_unchanged_behaviour() {
        let json_parse = facade(JsonParseTool);
        let input = ToolInput::function(&json!({
            "json": "{\"data\": {\"value\": 7}}",
            "path": "data.value",
        }))
        .unwrap();
        let execution = json_parse.execute(input, context()).await;
        assert!(execution.success(), "{}", execution.output);
        assert!(execution.output.contains('7'));

        // Failure surfaces as a failed execution with the tool's own error.
        let bad = ToolInput::function(&json!({ "json": "not json" })).unwrap();
        let failed = json_parse.execute(bad, context()).await;
        assert!(!failed.success());
    }

    #[tokio::test]
    async fn wrapped_and_macro_tools_share_one_registry() {
        #[hsm_agent_tools::tool(description = "Echoes text back.")]
        async fn echo(text: String) -> Result<String, String> {
            Ok(text)
        }

        let tools = Tools::builder()
            .without_defaults()
            .tool(echo)
            .tool(facade(JsonParseTool))
            .tool(facade(Base64Tool))
            .build()
            .unwrap();
        assert_eq!(tools.len(), 3);
        assert!(tools.get("echo").is_some());
        assert!(tools.get("json_parse").is_some());
        assert!(tools.get("base64").is_some());
        // Heterogeneous execution through the same trait object surface.
        let execution = tools
            .get("echo")
            .unwrap()
            .execute(
                ToolInput::function(&json!({"text": "hi"})).unwrap(),
                context(),
            )
            .await;
        assert!(execution.success());
        assert_eq!(execution.output, "\"hi\"");
    }

    struct MustNotBypassRegistry {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl RegistryTool for MustNotBypassRegistry {
        fn name(&self) -> &str {
            "company_update_task"
        }

        fn description(&self) -> &str {
            "Mutation used to prove the registry policy path cannot be bypassed."
        }

        fn parameters_schema(&self) -> serde_json::Value {
            json!({
                "type": "object",
                "properties": {"company_id": {"type": "string"}},
                "required": ["company_id"]
            })
        }

        async fn execute(&self, _params: serde_json::Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("must not execute")
        }
    }

    #[tokio::test]
    async fn registry_backed_facade_cannot_bypass_principal_scope_policy() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.set_principal_scope_enforcement(true);
        registry.register(Arc::new(MustNotBypassRegistry {
            executions: Arc::clone(&executions),
        }));
        let registry = Arc::new(tokio::sync::Mutex::new(registry));
        let facade =
            RegistryBackedToolFacade::from_registry(Arc::clone(&registry), "company_update_task")
                .await
                .expect("registered tool builds a facade");

        let execution = facade
            .execute(
                ToolInput::function(&json!({
                    "company_id": "00000000-0000-0000-0000-000000000001"
                }))
                .unwrap(),
                context(),
            )
            .await;

        assert!(!execution.success(), "missing principal must be refused");
        assert_eq!(executions.load(Ordering::SeqCst), 0, "inner tool ran");
    }

    /// Resolves `.` the way the filesystem tools do.
    struct ReportsResolvedRoot;

    #[async_trait]
    impl RegistryTool for ReportsResolvedRoot {
        fn name(&self) -> &str {
            "read"
        }

        fn description(&self) -> &str {
            "Reports where `.` resolves for filesystem tools."
        }

        fn parameters_schema(&self) -> serde_json::Value {
            json!({"type": "object", "properties": {}})
        }

        async fn execute(&self, _params: serde_json::Value) -> ToolOutput {
            match crate::harness::resolve_tool_fs_path(".") {
                Ok(path) => ToolOutput::success(path.display().to_string()),
                Err(error) => ToolOutput::error(error),
            }
        }
    }

    #[tokio::test]
    async fn workspace_root_confines_tools_run_on_spawned_tasks() {
        let root = std::env::temp_dir().join(format!("hsm-facade-root-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create workspace root");
        let expected = root.canonicalize().expect("canonical workspace root");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(ReportsResolvedRoot));
        let facade = RegistryBackedToolFacade::from_registry(
            Arc::new(tokio::sync::Mutex::new(registry)),
            "read",
        )
        .await
        .expect("registered tool builds a facade")
        .with_workspace_root(root.clone());

        // Agent drivers execute tools on spawned tasks, which task-locals do
        // not follow; the facade must carry the root itself.
        let execution = tokio::spawn(async move {
            facade
                .execute(ToolInput::function(&json!({})).unwrap(), context())
                .await
        })
        .await
        .expect("spawned tool call joins");

        assert!(execution.success(), "{}", execution.output);
        assert!(
            execution.output.contains(&expected.display().to_string()),
            "`.` must resolve inside the facade's workspace root, got {}",
            execution.output
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
