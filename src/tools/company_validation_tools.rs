//! Company OS validation-broker tools (runtime program Phase A, Task 4).
//!
//! Thin governed clients over the validation-claim HTTP surface. Every call
//! re-enters the Company OS API, so principal authentication, the
//! `company_os:validation` delegation scope, and governance receipts are
//! enforced server-side — a worker cannot bypass policy by calling these tools.

use reqwest::Client;
use serde_json::{json, Value};

use super::{Tool, ToolOutput};
use crate::tools::company_os_tools::resolve_company_id_param;
use crate::tools::company_tool_http::response_text_limited;

pub const TOOL_VALIDATION_CLAIM: &str = "company_validation_claim";
pub const TOOL_VALIDATION_HEARTBEAT: &str = "company_validation_heartbeat";
pub const TOOL_VALIDATION_COMPLETE: &str = "company_validation_complete";
pub const TOOL_VALIDATION_FAIL: &str = "company_validation_fail";
pub const TOOL_VALIDATION_CLAIMS_LIST: &str = "company_validation_claims_list";

const MAX_BODY_BYTES: usize = 1024 * 1024;

fn api_base() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .or_else(|_| std::env::var("HSM_API_URL"))
        .or_else(|_| std::env::var("HSM_HYPERGRAPH_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn nonempty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn apply_auth(mut req: reqwest::RequestBuilder, params: &Value) -> reqwest::RequestBuilder {
    let bearer = [
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_API_TOKEN",
        "HSM_COMPANY_API_BEARER",
    ]
    .into_iter()
    .find_map(|key| nonempty(std::env::var(key).ok()));
    let principal = params
        .get("principal_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .and_then(|value| nonempty(Some(value)))
        .or_else(|| nonempty(std::env::var("HSM_COMPANY_PRINCIPAL_TOKEN").ok()))
        .or_else(|| nonempty(std::env::var("HSM_PRINCIPAL_TOKEN").ok()));
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    if let Some(token) = principal {
        req = req.header("x-hsm-principal-token", token);
    }
    req
}

fn http_client() -> Client {
    Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

/// Send one governed validation request and shape the tool output. Never
/// includes request environment values in the summary text.
async fn governed_call(
    client: &Client,
    tool_name: &str,
    method_post: bool,
    url: &str,
    body: Option<&Value>,
    params: &Value,
) -> ToolOutput {
    let req = if method_post {
        let mut req = client.post(url).header("Content-Type", "application/json");
        if let Some(body) = body {
            req = req.json(body);
        }
        req
    } else {
        client.get(url)
    };
    match apply_auth(req, params).send().await {
        Ok(resp) => {
            let status = resp.status();
            let text = match response_text_limited(resp, MAX_BODY_BYTES).await {
                Ok(text) => text,
                Err(error) => {
                    return ToolOutput::error(format!("{tool_name} response read failed: {error}"));
                }
            };
            let parsed: Value = serde_json::from_str(&text).unwrap_or(json!({ "raw": text }));
            // 409 Busy is a meaningful coordination outcome, not a hard error.
            if status.as_u16() == 409 {
                return ToolOutput::success(format!(
                    "{tool_name}: busy — another principal holds this validation claim"
                ))
                .with_metadata(parsed);
            }
            if !status.is_success() {
                return ToolOutput::error(format!(
                    "{tool_name} failed HTTP {}: {}",
                    status.as_u16(),
                    text.chars().take(600).collect::<String>()
                ));
            }
            let outcome = parsed
                .get("outcome")
                .and_then(Value::as_str)
                .unwrap_or("ok");
            ToolOutput::success(format!("{tool_name}: {outcome}")).with_metadata(parsed)
        }
        Err(error) => ToolOutput::error(format!("{tool_name} request failed: {error}")),
    }
}

fn claims_url(company_id: &str, suffix: &str) -> String {
    format!(
        "{}/api/company/companies/{company_id}/validation/claims{suffix}",
        api_base()
    )
}

fn principal_schema_prop() -> Value {
    json!({
        "type": "string",
        "description": "Governance principal token. Prefer HSM_COMPANY_PRINCIPAL_TOKEN in unattended runtimes."
    })
}

pub struct CompanyValidationClaimTool {
    client: Client,
}

pub struct CompanyValidationHeartbeatTool {
    client: Client,
}

pub struct CompanyValidationCompleteTool {
    client: Client,
}

pub struct CompanyValidationFailTool {
    client: Client,
}

pub struct CompanyValidationClaimsListTool {
    client: Client,
}

macro_rules! default_ctor {
    ($ty:ident) => {
        impl $ty {
            pub fn new() -> Self {
                Self {
                    client: http_client(),
                }
            }
        }
        impl Default for $ty {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

default_ctor!(CompanyValidationClaimTool);
default_ctor!(CompanyValidationHeartbeatTool);
default_ctor!(CompanyValidationCompleteTool);
default_ctor!(CompanyValidationFailTool);
default_ctor!(CompanyValidationClaimsListTool);

#[async_trait::async_trait]
impl Tool for CompanyValidationClaimTool {
    fn name(&self) -> &str {
        TOOL_VALIDATION_CLAIM
    }

    fn description(&self) -> &str {
        "Acquire a company-scoped validation claim (or reuse exact prior proof) before running an \
         expensive validation. Returns outcome `acquired` (do the work, then complete/fail), \
         `reused` (exact passed proof exists — skip the run), or `busy` (another worker holds it). \
         Args: proof_key, identity (canonical validation-request identity object)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "proof_key": { "type": "string", "description": "Stable coordination key, e.g. `cargo-test-lib`." },
                "identity": {
                    "type": "object",
                    "description": "ValidationRequestIdentity: schema_version, validation_kind, argv, command_class, cwd, git_head, workspace/dependency/toolchain/policy fingerprints, feature_flags, environment, validator_version, external_snapshot_fingerprints, artifact_schema?, artifact_hash?."
                },
                "task_id": { "type": "string" },
                "run_id": { "type": "string" },
                "region_id": { "type": "string" },
                "lease_seconds": { "type": "integer" },
                "principal_token": principal_schema_prop()
            },
            "required": ["proof_key", "identity"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(format!(
                "{TOOL_VALIDATION_CLAIM}: missing company_id (param or HSM_COMPANY_ID)"
            ));
        };
        let body = json!({
            "proof_key": params.get("proof_key"),
            "identity": params.get("identity"),
            "task_id": params.get("task_id"),
            "run_id": params.get("run_id"),
            "region_id": params.get("region_id"),
            "lease_seconds": params.get("lease_seconds"),
        });
        governed_call(
            &self.client,
            TOOL_VALIDATION_CLAIM,
            true,
            &claims_url(&company_id, ""),
            Some(&body),
            &params,
        )
        .await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyValidationHeartbeatTool {
    fn name(&self) -> &str {
        TOOL_VALIDATION_HEARTBEAT
    }

    fn description(&self) -> &str {
        "Extend the lease on a held validation claim. Args: proof_key, claim_generation."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "proof_key": { "type": "string" },
                "claim_generation": { "type": "integer" },
                "lease_seconds": { "type": "integer" },
                "principal_token": principal_schema_prop()
            },
            "required": ["proof_key", "claim_generation"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(format!(
                "{TOOL_VALIDATION_HEARTBEAT}: missing company_id (param or HSM_COMPANY_ID)"
            ));
        };
        let body = json!({
            "proof_key": params.get("proof_key"),
            "claim_generation": params.get("claim_generation"),
            "lease_seconds": params.get("lease_seconds"),
        });
        governed_call(
            &self.client,
            TOOL_VALIDATION_HEARTBEAT,
            true,
            &claims_url(&company_id, "/heartbeat"),
            Some(&body),
            &params,
        )
        .await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyValidationCompleteTool {
    fn name(&self) -> &str {
        TOOL_VALIDATION_COMPLETE
    }

    fn description(&self) -> &str {
        "Complete a held validation claim after the validation PASSED: publishes append-only \
         reusable proof and releases the key. Args: proof_key, claim_generation, attempt_id, \
         input_fingerprint, command/environment/policy fingerprints, validator_version, \
         output_digest, artifacts (non-empty array)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "proof_key": { "type": "string" },
                "claim_generation": { "type": "integer" },
                "attempt_id": { "type": "string" },
                "input_fingerprint": { "type": "string" },
                "command_fingerprint": { "type": "string" },
                "environment_fingerprint": { "type": "string" },
                "policy_fingerprint": { "type": "string" },
                "validator_version": { "type": "string" },
                "output_digest": { "type": "string" },
                "artifacts": { "type": "array", "items": { "type": "string" } },
                "reusable": { "type": "boolean" },
                "reusable_until": { "type": "string", "description": "RFC 3339 expiry for proof reuse." },
                "principal_token": principal_schema_prop()
            },
            "required": [
                "proof_key", "claim_generation", "attempt_id", "input_fingerprint",
                "command_fingerprint", "environment_fingerprint", "policy_fingerprint",
                "validator_version", "output_digest", "artifacts"
            ]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(format!(
                "{TOOL_VALIDATION_COMPLETE}: missing company_id (param or HSM_COMPANY_ID)"
            ));
        };
        let body = json!({
            "proof_key": params.get("proof_key"),
            "claim_generation": params.get("claim_generation"),
            "attempt_id": params.get("attempt_id"),
            "input_fingerprint": params.get("input_fingerprint"),
            "command_fingerprint": params.get("command_fingerprint"),
            "environment_fingerprint": params.get("environment_fingerprint"),
            "policy_fingerprint": params.get("policy_fingerprint"),
            "validator_version": params.get("validator_version"),
            "output_digest": params.get("output_digest"),
            "artifacts": params.get("artifacts"),
            "reusable": params.get("reusable"),
            "reusable_until": params.get("reusable_until"),
        });
        governed_call(
            &self.client,
            TOOL_VALIDATION_COMPLETE,
            true,
            &claims_url(&company_id, "/complete"),
            Some(&body),
            &params,
        )
        .await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyValidationFailTool {
    fn name(&self) -> &str {
        TOOL_VALIDATION_FAIL
    }

    fn description(&self) -> &str {
        "Terminate a held validation claim WITHOUT proof (failed/cancelled/timed_out) and release \
         the key so another worker can retry. Args: proof_key, claim_generation, attempt_id, \
         terminal_state, failure_class?, exit_code?."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "proof_key": { "type": "string" },
                "claim_generation": { "type": "integer" },
                "attempt_id": { "type": "string" },
                "terminal_state": { "type": "string", "enum": ["failed", "cancelled", "timed_out"] },
                "failure_class": { "type": "string" },
                "exit_code": { "type": "integer" },
                "principal_token": principal_schema_prop()
            },
            "required": ["proof_key", "claim_generation", "attempt_id", "terminal_state"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(format!(
                "{TOOL_VALIDATION_FAIL}: missing company_id (param or HSM_COMPANY_ID)"
            ));
        };
        let body = json!({
            "proof_key": params.get("proof_key"),
            "claim_generation": params.get("claim_generation"),
            "attempt_id": params.get("attempt_id"),
            "terminal_state": params.get("terminal_state"),
            "failure_class": params.get("failure_class"),
            "exit_code": params.get("exit_code"),
        });
        governed_call(
            &self.client,
            TOOL_VALIDATION_FAIL,
            true,
            &claims_url(&company_id, "/fail"),
            Some(&body),
            &params,
        )
        .await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyValidationClaimsListTool {
    fn name(&self) -> &str {
        TOOL_VALIDATION_CLAIMS_LIST
    }

    fn description(&self) -> &str {
        "List the company's validation coordination keys (status, holder, generation, lease). \
         Read-only observability for claim coordination."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "principal_token": principal_schema_prop()
            },
            "required": []
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(format!(
                "{TOOL_VALIDATION_CLAIMS_LIST}: missing company_id (param or HSM_COMPANY_ID)"
            ));
        };
        governed_call(
            &self.client,
            TOOL_VALIDATION_CLAIMS_LIST,
            false,
            &claims_url(&company_id, ""),
            None,
            &params,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolAnnotations;

    #[test]
    fn mutating_validation_tools_classify_as_database_mutation() {
        for name in [
            TOOL_VALIDATION_CLAIM,
            TOOL_VALIDATION_HEARTBEAT,
            TOOL_VALIDATION_COMPLETE,
            TOOL_VALIDATION_FAIL,
        ] {
            let annotations = ToolAnnotations::for_tool(name, &json!({}));
            assert_eq!(
                annotations.effect.as_deref(),
                Some("database_mutation"),
                "{name} must carry the database-mutation ToolRegistry classification"
            );
        }
    }

    #[test]
    fn claims_list_tool_is_read_only() {
        let annotations = ToolAnnotations::for_tool(TOOL_VALIDATION_CLAIMS_LIST, &json!({}));
        assert_eq!(annotations.effect.as_deref(), Some("read_only"));
    }

    #[test]
    fn tool_descriptors_never_ask_for_raw_secrets() {
        // Principal tokens are referenced via env/param name only; no schema
        // property may solicit an API key or password.
        for schema in [
            CompanyValidationClaimTool::new().parameters_schema(),
            CompanyValidationHeartbeatTool::new().parameters_schema(),
            CompanyValidationCompleteTool::new().parameters_schema(),
            CompanyValidationFailTool::new().parameters_schema(),
            CompanyValidationClaimsListTool::new().parameters_schema(),
        ] {
            let serialized = schema.to_string().to_ascii_lowercase();
            assert!(!serialized.contains("api_key"));
            assert!(!serialized.contains("password"));
        }
    }
}
