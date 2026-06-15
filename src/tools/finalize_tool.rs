use serde_json::{json, Value};

use super::{Tool, ToolOutput};

/// Terminal response marker for worker-style ReAct loops.
pub struct FinalizeResponseTool;

impl FinalizeResponseTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FinalizeResponseTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for FinalizeResponseTool {
    fn name(&self) -> &str {
        "finalize_response"
    }

    fn description(&self) -> &str {
        "Finish the current worker turn with the final user-facing answer. Use only after required evidence/tool work is complete."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string",
                    "description": "Final user-facing answer."
                },
                "answer": {
                    "type": "string",
                    "description": "Alias for message, accepted for compatibility with older harness prompts."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let message = params
            .get("message")
            .or_else(|| params.get("answer"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Done.");

        ToolOutput::success(message.to_string()).with_metadata(json!({
            "finalized": true,
            "schema": "company_os.finalize_response.v1"
        }))
    }
}
