//! Model-visible tools over the agent-instance routes
//! (`company_os::agent_instance`). Each is an HTTP client of its route,
//! authenticated as the running agent's principal; the server owns addressing,
//! approvals, wakes and receipts. Sender identity is never a tool argument.

use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};

use super::company_tool_http::{
    apply_company_api_auth_values, company_api_base, company_client, resolve_company_id_param,
    resolve_company_principal, response_text_limited, scoped_company_bearer,
};
use super::{Tool, ToolOutput};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub const SEND_TOOL: &str = "company_instance_send";
pub const ALARM_TOOL: &str = "company_instance_alarm";
pub const EVENTS_TOOL: &str = "company_instance_events";
pub const JOURNAL_TOOL: &str = "company_instance_journal";

async fn call(
    client: &Client,
    tool: &str,
    method: Method,
    path: String,
    body: Option<Value>,
    query: &[(&str, String)],
) -> ToolOutput {
    let Some(principal) = resolve_company_principal(|key| std::env::var(key).ok()) else {
        return ToolOutput::error(format!(
            "{tool} requires HSM_COMPANY_PRINCIPAL_TOKEN or HSM_PRINCIPAL_TOKEN; anonymous identity is refused"
        ));
    };
    let mut request = client.request(method, format!("{}{path}", company_api_base()));
    if !query.is_empty() {
        request = request.query(query);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let bearer = scoped_company_bearer(|key| std::env::var(key).ok());
    let request = apply_company_api_auth_values(request, bearer.as_deref(), Some(&principal));
    match request.send().await {
        Ok(response) => {
            let status = response.status();
            let text = response_text_limited(response, MAX_RESPONSE_BYTES)
                .await
                .unwrap_or_default();
            // An email that awaits a person is an expected outcome, not a
            // failure: the model should report it and stop, not retry.
            if status.is_success() || status == StatusCode::PRECONDITION_REQUIRED {
                ToolOutput::success(text)
            } else {
                ToolOutput::error(format!("{tool} HTTP {}: {text}", status.as_u16()))
            }
        }
        Err(error) => ToolOutput::error(format!("{tool} request failed: {error}")),
    }
}

fn company_id(tool: &str, params: &Value) -> Result<String, ToolOutput> {
    resolve_company_id_param(params).ok_or_else(|| {
        ToolOutput::error(format!(
            "{tool}: company_id required (param or HSM_COMPANY_ID)"
        ))
    })
}

fn required_str<'a>(tool: &str, params: &'a Value, key: &str) -> Result<&'a str, ToolOutput> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolOutput::error(format!("{tool}: {key} required")))
}

macro_rules! instance_tool {
    ($name:ident) => {
        pub struct $name {
            client: Client,
        }

        impl $name {
            pub fn new() -> Self {
                Self {
                    client: company_client(),
                }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

instance_tool!(CompanyInstanceSendTool);
instance_tool!(CompanyInstanceAlarmTool);
instance_tool!(CompanyInstanceEventsTool);
instance_tool!(CompanyInstanceJournalTool);

#[async_trait::async_trait]
impl Tool for CompanyInstanceSendTool {
    fn name(&self) -> &str {
        SEND_TOOL
    }

    fn description(&self) -> &str {
        "Send a message to an address. `instance:<agent>` (or `agent:<agent>`, `run:<run id>`) \
         delivers into your direct channel with that agent and wakes it. `mcp:<principal>` \
         delivers to an outside harness's direct channel. `email:<address>` sends to a known \
         company contact only after a person approves: the first call returns \
         approval_required; repeat the identical call after approval and the email is queued \
         for the mail worker (Company OS never transmits it itself). Email needs a subject."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "to": { "type": "string", "description": "instance:<name> | agent:<name> | run:<uuid> | mcp:<principal> | email:<address>" },
                "body": { "type": "string", "description": "message text (email: the email body)" },
                "subject": { "type": "string", "description": "email only: one-line subject" },
                "idempotency_key": { "type": "string", "description": "optional dedupe key; reuse it when retrying the same message" }
            },
            "required": ["to", "body"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company_id(SEND_TOOL, &params) {
            Ok(id) => id,
            Err(error) => return error,
        };
        let (to, body) = match (
            required_str(SEND_TOOL, &params, "to"),
            required_str(SEND_TOOL, &params, "body"),
        ) {
            (Ok(to), Ok(body)) => (to, body),
            (Err(error), _) | (_, Err(error)) => return error,
        };
        let idempotency_key = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let payload = json!({
            "to": to,
            "body": body,
            "subject": params.get("subject").and_then(Value::as_str),
            "idempotency_key": idempotency_key,
        });
        call(
            &self.client,
            SEND_TOOL,
            Method::POST,
            format!("/api/company/companies/{company_id}/instance/send"),
            Some(payload),
            &[],
        )
        .await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyInstanceAlarmTool {
    fn name(&self) -> &str {
        ALARM_TOOL
    }

    fn description(&self) -> &str {
        "Set your own alarm: you will be woken (a task you own is created) at `at` (RFC 3339) \
         or after `delay_secs` (up to 30 days), with `reason` as the note to your future self."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "reason": { "type": "string" },
                "at": { "type": "string", "format": "date-time" },
                "delay_secs": { "type": "integer", "minimum": 0, "maximum": 2592000 },
                "idempotency_key": { "type": "string" }
            },
            "required": ["reason"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company_id(ALARM_TOOL, &params) {
            Ok(id) => id,
            Err(error) => return error,
        };
        let reason = match required_str(ALARM_TOOL, &params, "reason") {
            Ok(reason) => reason,
            Err(error) => return error,
        };
        let payload = json!({
            "reason": reason,
            "at": params.get("at").and_then(Value::as_str),
            "delay_secs": params.get("delay_secs").and_then(Value::as_i64),
            "idempotency_key": params.get("idempotency_key").and_then(Value::as_str),
        });
        call(
            &self.client,
            ALARM_TOOL,
            Method::POST,
            format!("/api/company/companies/{company_id}/instance/alarm"),
            Some(payload),
            &[],
        )
        .await
    }
}

fn view_schema(what: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "company_id": { "type": "string" },
            "agent": { "type": "string", "description": format!("agent name or id whose {what} to read") },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "before": { "type": "string", "format": "date-time", "description": "page: the next_before of the previous page" }
        },
        "required": ["agent"]
    })
}

async fn view(client: &Client, tool: &str, view: &str, params: &Value) -> ToolOutput {
    let company_id = match company_id(tool, params) {
        Ok(id) => id,
        Err(error) => return error,
    };
    let agent = match required_str(tool, params, "agent") {
        Ok(agent) => agent,
        Err(error) => return error,
    };
    let mut query = Vec::new();
    if let Some(limit) = params.get("limit").and_then(Value::as_i64) {
        query.push(("limit", limit.to_string()));
    }
    if let Some(before) = params.get("before").and_then(Value::as_str) {
        query.push(("before", before.to_string()));
    }
    let agent = urlencoding::encode(agent);
    call(
        client,
        tool,
        Method::GET,
        format!("/api/company/companies/{company_id}/instance/agents/{agent}/{view}"),
        None,
        &query,
    )
    .await
}

#[async_trait::async_trait]
impl Tool for CompanyInstanceEventsTool {
    fn name(&self) -> &str {
        EVENTS_TOOL
    }

    fn description(&self) -> &str {
        "List what reached an agent, newest first: direct messages from others (ids and \
         channels; read bodies with agent mail) and the wakes recorded for it."
    }

    fn parameters_schema(&self) -> Value {
        view_schema("events")
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        view(&self.client, EVENTS_TOOL, "events", &params).await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyInstanceJournalTool {
    fn name(&self) -> &str {
        JOURNAL_TOOL
    }

    fn description(&self) -> &str {
        "List what an agent did, newest first: its runs and their execution events, the \
         messages it sent, and the email it asked to send with each one's status."
    }

    fn parameters_schema(&self) -> Value {
        view_schema("journal")
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        view(&self.client, JOURNAL_TOOL, "journal", &params).await
    }
}
