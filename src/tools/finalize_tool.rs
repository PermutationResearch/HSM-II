use serde_json::{json, Value};

use super::{Tool, ToolOutput};

/// `outcome` value for an agent that ran to the end but could not do the work.
pub const OUTCOME_BLOCKED: &str = "blocked";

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
        "Finish the current worker turn with the final user-facing answer. Set outcome to \"completed\" only when the requested work is done; set it to \"blocked\" when information, access or a tool you need is missing."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string",
                    "description": "Final user-facing answer."
                },
                "outcome": {
                    "type": "string",
                    "enum": ["completed", OUTCOME_BLOCKED],
                    "description": "completed: the requested work is done. blocked: it is not, and message says what is missing; the task goes to a person."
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
        let outcome = match params.get("outcome").and_then(Value::as_str) {
            Some(OUTCOME_BLOCKED) => OUTCOME_BLOCKED,
            _ => "completed",
        };

        ToolOutput::success(message.to_string()).with_metadata(json!({
            "finalized": true,
            "outcome": outcome,
            "schema": "company_os.finalize_response.v1"
        }))
    }
}
