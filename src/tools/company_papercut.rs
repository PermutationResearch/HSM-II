//! Agent-facing capture tool for Company OS operational papercuts.

use reqwest::Client;
use serde_json::{json, Value};

use super::company_tool_http::{
    apply_company_bearer, company_api_base, company_memory_http_client, resolve_company_id_param,
    resolve_from_llm_context, resolve_task_id, response_text_limited,
};
use super::{Tool, ToolOutput};

const TOOL_PAPERCUT: &str = "company_papercut";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Append company-scoped operational friction (`POST …/papercuts`).
pub struct CompanyPapercutTool {
    client: Client,
}

impl CompanyPapercutTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyPapercutTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyPapercutTool {
    fn name(&self) -> &str {
        TOOL_PAPERCUT
    }

    fn description(&self) -> &str {
        "Record a dead-end, broken tool, flaky command, or recurring operational friction in the authenticated Company OS papercut ledger without interrupting the current task. \
         Papercuts are append-only operational evidence, not company memory. Duplicate open observations retain an occurrence and increment one aggregate. \
         Provide company_id or task_id to resolve company scope; run, task, step, and tool-call links are optional. Never include credentials or secrets."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID; resolved from task_id when omitted." },
                "summary": { "type": "string", "description": "Short description of the friction (1-500 characters)." },
                "context": { "type": "string", "description": "Optional evidence or workaround (maximum 2000 characters). Never include secrets." },
                "category": { "type": "string", "enum": ["dead-end", "broken-tool", "flaky-command", "friction", "other"], "default": "friction" },
                "severity": { "type": "string", "enum": ["info", "low", "medium", "high", "critical"], "default": "medium" },
                "run_id": { "type": "string", "description": "Optional Company OS agent run UUID." },
                "task_id": { "type": "string", "description": "Optional linked task UUID; also resolves company scope." },
                "step_index": { "type": "integer", "description": "Optional run step index; requires run_id." },
                "step_external_id": { "type": "string", "description": "Optional provider-neutral step identity; requires run_id." },
                "tool_call_id": { "type": "string", "description": "Optional tool invocation identity." },
                "tool_name": { "type": "string", "description": "Optional tool or command name included in duplicate fingerprinting." }
            },
            "required": ["summary"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let mut company_id = resolve_company_id_param(&params);
        let task_id = resolve_task_id(&params);
        if company_id.is_none() {
            let Some(ref task_id) = task_id else {
                return ToolOutput::error(
                    "company_papercut: set company_id or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, task_id).await {
                Ok((resolved_company_id, _)) => company_id = Some(resolved_company_id),
                Err(error) => return ToolOutput::error(error),
            }
        }
        let Some(company_id) = company_id else {
            return ToolOutput::error("company_papercut: missing company_id");
        };
        let Some(summary) = params
            .get("summary")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return ToolOutput::error("company_papercut: summary required");
        };

        let mut post_body = json!({ "summary": summary });
        for key in [
            "context",
            "category",
            "severity",
            "run_id",
            "step_external_id",
            "tool_call_id",
            "tool_name",
        ] {
            if let Some(value) = params
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                post_body[key] = json!(value);
            }
        }
        if let Some(task_id) = task_id {
            post_body["task_id"] = json!(task_id);
        }
        if let Some(step_index) = params.get("step_index").and_then(Value::as_i64) {
            post_body["step_index"] = json!(step_index);
        }

        let url = format!("{base}/api/company/companies/{company_id}/papercuts");
        let request = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&post_body),
        );
        match request.send().await {
            Ok(response) => {
                let status = response.status();
                let text = response_text_limited(response, MAX_RESPONSE_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(format!("papercut recorded ({})", status.as_u16()))
                        .with_metadata(json!({ "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_papercut HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(error) => ToolOutput::error(format!("company_papercut request failed: {error}")),
        }
    }
}
