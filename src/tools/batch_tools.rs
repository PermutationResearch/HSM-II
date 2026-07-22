//! Pi-codemode-style batch tool dispatch (one LLM turn → many tool executions).

use serde_json::{json, Value};

use super::Tool;

/// Meta-tool name: fan out to any registered tool via [`super::ToolRegistry::execute_tools_batch_from_params`].
pub const EXECUTE_TOOLS_BATCH: &str = "execute_tools_batch";

/// Tools that cannot be nested inside a batch (recursive meta-tools + terminal).
pub const BATCH_NESTING_DENY: &[&str] = &[
    EXECUTE_TOOLS_BATCH,
    "company_tools_batch",
    "finalize_response",
];

/// Schema-only registration; runtime dispatches through the agent loop + registry.
pub struct ExecuteToolsBatchTool;

impl ExecuteToolsBatchTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ExecuteToolsBatchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for ExecuteToolsBatchTool {
    fn name(&self) -> &str {
        EXECUTE_TOOLS_BATCH
    }

    fn description(&self) -> &str {
        "Execute multiple independent tool calls in one agent round (pi-codemode-style). \
         Use when you already know the full fan-out and results are not interdependent. \
         Default mode=parallel runs calls concurrently; mode=sequential runs in order and \
         stops on first failure. Cannot nest batch meta-tools or finalize_response. \
         Each call may provide an idempotency_key independent from its display id. Returns \
         JSON array of {id, tool, ok, result} objects. Prefer this over emitting \
         many separate tool JSON lines to save latency."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "calls": {
                    "type": "array",
                    "description": "Tool calls to run (2–20).",
                    "minItems": 2,
                    "maxItems": 20,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "Optional label in the output (defaults to tool[index])."
                            },
                            "idempotency_key": {
                                "type": "string",
                                "description": "Optional stable idempotency key, independent from the display id and canonical call identity."
                            },
                            "tool": {
                                "type": "string",
                                "description": "Registered tool name (e.g. read, grep, company_memory_search)."
                            },
                            "params": {
                                "type": "object",
                                "description": "Tool parameters object."
                            }
                        },
                        "required": ["tool", "params"],
                        "additionalProperties": false
                    }
                },
                "mode": {
                    "type": "string",
                    "enum": ["parallel", "sequential"],
                    "description": "parallel (default): concurrent execution. sequential: stop on first error."
                }
            },
            "required": ["calls"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, _params: Value) -> super::ToolOutput {
        super::ToolOutput::error(
            "execute_tools_batch is dispatched by the agent runtime; emit it as a normal tool call JSON.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_schema_exposes_independent_idempotency_key() {
        let tool = ExecuteToolsBatchTool::new();
        let schema = tool.parameters_schema();
        let item = &schema["properties"]["calls"]["items"];

        assert_eq!(item["properties"]["idempotency_key"]["type"], "string");
        assert!(item["properties"]["idempotency_key"]["description"]
            .as_str()
            .unwrap_or_default()
            .contains("independent"));
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(schema["additionalProperties"], false);
    }
}
