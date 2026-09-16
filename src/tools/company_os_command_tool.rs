//! Worker-lane entry to the typed operational command plane.
//!
//! A sandboxed worker never runs `scripts/company-os*` itself. It asks the
//! Company OS host to dispatch a registry operation
//! (`POST …/commands/dispatch`); the host admits the worker's principal,
//! resolves the operation, runs it through the command ledger, and returns
//! the receipt. The worker sees the same receipt every other surface sees.

use reqwest::Client;
use serde_json::{json, Value};

use super::company_tool_http::{
    apply_company_bearer, company_api_base, company_memory_http_client, resolve_company_id_param,
    resolve_from_llm_context, resolve_task_id, response_text_limited,
};
use super::{Tool, ToolOutput};

pub(crate) const TOOL_COMPANY_OS_COMMAND: &str = "company_os_command";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ARGS: usize = 64;

pub struct CompanyOsCommandTool {
    client: Client,
}

impl CompanyOsCommandTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyOsCommandTool {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the dispatch body from tool parameters. Pure so the contract is
/// testable without a host: the surface label is fixed to `worker`, and only
/// references travel (the host's ledger decides whether an approval admits).
pub(crate) fn build_dispatch_body(params: &Value, task_id: Option<&str>) -> Result<Value, String> {
    let operation = params
        .get("operation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{TOOL_COMPANY_OS_COMMAND}: operation required"))?;
    let args: Vec<String> = match params.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{TOOL_COMPANY_OS_COMMAND}: args must be strings"))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(format!("{TOOL_COMPANY_OS_COMMAND}: args must be an array")),
    };
    if args.len() > MAX_ARGS {
        return Err(format!(
            "{TOOL_COMPANY_OS_COMMAND}: at most {MAX_ARGS} args are accepted"
        ));
    }
    let mut body = json!({
        "operation": operation,
        "args": args,
        "surface": "worker",
    });
    for key in ["idempotency_key", "approval_id", "run_id"] {
        if let Some(value) = params
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            body[key] = json!(value);
        }
    }
    if let Some(task_id) = task_id.map(str::trim).filter(|value| !value.is_empty()) {
        body["task_id"] = json!(task_id);
    }
    Ok(body)
}

#[async_trait::async_trait]
impl Tool for CompanyOsCommandTool {
    fn name(&self) -> &str {
        TOOL_COMPANY_OS_COMMAND
    }

    fn description(&self) -> &str {
        "Dispatch one governed Company OS registry operation (for example company_os.pack.validate) through the host command plane. \
         The host admits your principal, resolves the operation from the command registry, enforces its timeout, retry, idempotency, and approval policy, \
         runs the typed implementation, and returns the immutable command receipt. Never run scripts/company-os* directly. \
         Keyed operations need idempotency_key; approval-gated operations need approval_id referencing an approved request bound to this exact input."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID; resolved from task_id when omitted." },
                "operation": { "type": "string", "description": "Semantic operation id from the command registry, e.g. company_os.pack.validate." },
                "args": { "type": "array", "items": { "type": "string" }, "description": "Arguments for the operation (paths, flags). Max 64." },
                "idempotency_key": { "type": "string", "description": "Caller-stable key; required for keyed operations." },
                "approval_id": { "type": "string", "description": "Approved company_approval_requests UUID bound to this exact command input; required for approval-gated operations." },
                "task_id": { "type": "string", "description": "Linked task UUID; also resolves company scope." },
                "run_id": { "type": "string", "description": "Agent run UUID recorded on the receipt." }
            },
            "required": ["operation"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let mut company_id = resolve_company_id_param(&params);
        let task_id = resolve_task_id(&params);
        if company_id.is_none() {
            let Some(ref task_id) = task_id else {
                return ToolOutput::error(format!(
                    "{TOOL_COMPANY_OS_COMMAND}: set company_id or task_id / HSM_COMPANY_TASK_ID"
                ));
            };
            match resolve_from_llm_context(&self.client, &base, task_id).await {
                Ok((resolved_company_id, _)) => company_id = Some(resolved_company_id),
                Err(error) => return ToolOutput::error(error),
            }
        }
        let Some(company_id) = company_id else {
            return ToolOutput::error(format!("{TOOL_COMPANY_OS_COMMAND}: missing company_id"));
        };
        let body = match build_dispatch_body(&params, task_id.as_deref()) {
            Ok(body) => body,
            Err(error) => return ToolOutput::error(error),
        };

        let url = format!("{base}/api/company/companies/{company_id}/commands/dispatch");
        let request = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&body),
        );
        match request.send().await {
            Ok(response) => {
                let status = response.status();
                let text = response_text_limited(response, MAX_RESPONSE_BYTES)
                    .await
                    .unwrap_or_default();
                let metadata = json!({
                    "schema": "company_os.command_tool_result.v1",
                    "url": url,
                    "http_status": status.as_u16(),
                    "operation": body["operation"],
                });
                if status.is_success() {
                    ToolOutput::success(text).with_metadata(metadata)
                } else {
                    // 409 is a receipted refusal or reconciliation outcome; the
                    // body carries the receipt so the agent sees the reason.
                    ToolOutput::error(format!(
                        "{TOOL_COMPANY_OS_COMMAND} HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(2000).collect::<String>()
                    ))
                    .with_metadata(metadata)
                }
            }
            Err(error) => ToolOutput::error(format!(
                "{TOOL_COMPANY_OS_COMMAND}: dispatch request failed: {error}"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_body_carries_only_references_and_a_fixed_worker_surface() {
        let body = build_dispatch_body(
            &json!({
                "operation": " company_os.pack.validate ",
                "args": ["packs/example"],
                "idempotency_key": "k-1",
                "approval_id": "5b1e3a7c-1111-4222-8333-444455556666",
                "run_id": "",
                "surface": "root"
            }),
            Some("7c0d1e2f-aaaa-4bbb-8ccc-ddddeeeeffff"),
        )
        .expect("body");
        assert_eq!(body["operation"], "company_os.pack.validate");
        assert_eq!(body["args"], json!(["packs/example"]));
        assert_eq!(
            body["surface"], "worker",
            "callers cannot relabel the surface"
        );
        assert_eq!(body["idempotency_key"], "k-1");
        assert_eq!(body["approval_id"], "5b1e3a7c-1111-4222-8333-444455556666");
        assert!(body.get("run_id").is_none(), "empty references are dropped");
        assert_eq!(body["task_id"], "7c0d1e2f-aaaa-4bbb-8ccc-ddddeeeeffff");
    }

    #[test]
    fn dispatch_body_rejects_missing_operation_and_non_string_args() {
        assert!(build_dispatch_body(&json!({"args": []}), None).is_err());
        assert!(build_dispatch_body(&json!({"operation": "x", "args": [1]}), None).is_err());
        assert!(build_dispatch_body(&json!({"operation": "x", "args": "no"}), None).is_err());
        let too_many: Vec<String> = vec!["a".into(); 65];
        assert!(build_dispatch_body(&json!({"operation": "x", "args": too_many}), None).is_err());
    }
}
