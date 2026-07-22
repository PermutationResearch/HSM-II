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

use crate::tools::Tool as RegistryTool;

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

#[cfg(test)]
mod tests {
    use hsm_agent_tools::Tools;
    use serde_json::json;

    use super::*;
    use crate::tools::api_tools::{Base64Tool, JsonParseTool};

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
        assert!(execution.success, "{}", execution.output);
        assert!(execution.output.contains('7'));

        // Failure surfaces as a failed execution with the tool's own error.
        let bad = ToolInput::function(&json!({ "json": "not json" })).unwrap();
        let failed = json_parse.execute(bad, context()).await;
        assert!(!failed.success);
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
        assert!(execution.success);
        assert_eq!(execution.output, "\"hi\"");
    }
}
