//! Native AgentChat access to the governed embedded application HTTP boundary.
use super::company_tool_http::{
    apply_company_bearer, company_api_base, company_client, resolve_company_id_param,
    response_text_limited,
};
use super::{Tool, ToolOutput};
use base64::Engine;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    company_id: Option<String>,
    namespace: String,
    application_id: String,
    expected_version: Option<i64>,
    action: Option<Value>,
}

pub struct CompanyApplicationTool {
    client: Client,
    inspect: bool,
}
impl CompanyApplicationTool {
    pub fn inspect() -> Self {
        Self {
            client: company_client(),
            inspect: true,
        }
    }
    pub fn mutate() -> Self {
        Self {
            client: company_client(),
            inspect: false,
        }
    }
    async fn invoke(&self, params: Value) -> Result<Value, String> {
        let company =
            resolve_company_id_param(&params).ok_or("application requires company scope")?;
        let parsed: Params =
            serde_json::from_value(params).map_err(|_| "invalid application parameters")?;
        let _ = &parsed.company_id;
        for address in [&parsed.namespace, &parsed.application_id] {
            if address.is_empty()
                || address.len() > 128
                || !address
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
            {
                return Err("invalid application address".into());
            }
        }
        let requested_action = if self.inspect {
            json!({"action":"inspect"})
        } else {
            parsed.action.clone().ok_or("application action required")?
        };
        let fresh = super::application_authority::token(
            &parsed.namespace,
            &parsed.application_id,
            &requested_action,
        )
        .await?;
        let bytes = if let Some(token) = fresh {
            serde_json::to_vec(&token).map_err(|_| "invalid application host authority")?
        } else {
            let path = std::env::var("HSM_COMPANY_OS_APPLICATION_TOKEN_FILE")
                .map_err(|_| "application host authority is not configured")?;
            let file = std::fs::File::open(path)
                .map_err(|_| "application host authority is unavailable")?;
            let mut bytes = Vec::new();
            file.take(32 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "application host authority is unavailable")?;
            if bytes.len() > 32 * 1024 {
                return Err("application host authority exceeds limit".into());
            }
            bytes
        };
        let token: Value =
            serde_json::from_slice(&bytes).map_err(|_| "invalid application host authority")?;
        if token.get("companyId").and_then(Value::as_str) != Some(company.as_str()) {
            return Err("application authority belongs to another company".into());
        }
        if let Some(scope) = super::company_tool_http::scope_company_id() {
            if scope != company {
                return Err("application request leaves admitted company scope".into());
            }
        }
        if let Some(gateway) = crate::company_os::model_gateway::peek_active() {
            if gateway.company_id.to_string() != company
                || token.get("runId").and_then(Value::as_str)
                    != Some(gateway.run_id.to_string().as_str())
            {
                return Err("application authority does not match active run".into());
            }
        }
        let url = format!(
            "{}/api/company/companies/{company}/extensions/applications",
            company_api_base()
        );
        let request = if self.inspect {
            if parsed.action.is_some() || parsed.expected_version.is_some() {
                return Err("inspection accepts no action or mutation version".into());
            }
            self.client
                .get(url)
                .query(&[
                    ("namespace", &parsed.namespace),
                    ("applicationId", &parsed.application_id),
                ])
                .header(
                    "x-hsm-extension-capability-token",
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                )
        } else {
            let action = parsed.action.ok_or("application action is required")?;
            if !action.is_object()
                || action.get("action").and_then(Value::as_str) == Some("inspect")
            {
                return Err("use company_os_application_inspect to inspect".into());
            }
            let input = json!({"operation":"application","namespace":parsed.namespace,"applicationId":parsed.application_id,"expectedVersion":parsed.expected_version,"action":action});
            if serde_json::to_vec(&input)
                .map_err(|_| "invalid application input")?
                .len()
                > 192 * 1024
            {
                return Err("application input exceeds limit".into());
            }
            self.client
                .post(url)
                .json(&json!({"invocationId":uuid::Uuid::new_v4(),"token":token,"input":input}))
        };
        let response = apply_company_bearer(request)
            .send()
            .await
            .map_err(|_| "application request failed")?;
        let status = response.status();
        let text = response_text_limited(response, 512 * 1024).await?;
        if !status.is_success() {
            return Err(format!(
                "application HTTP {}: {}",
                status.as_u16(),
                text.chars().take(600).collect::<String>()
            ));
        }
        serde_json::from_str(&text).map_err(|_| "invalid application response".into())
    }
}
#[async_trait::async_trait]
impl Tool for CompanyApplicationTool {
    fn name(&self) -> &str {
        if self.inspect {
            "company_os_application_inspect"
        } else {
            "company_os_application"
        }
    }
    fn description(&self) -> &str {
        if self.inspect {
            "Inspect installed application code, screens, data and valueVersion before modifying it. Host supplies company/run-bound authority; never request token material from the user."
        } else {
            "Install, preview, call, extend or recover a persistent deterministic application. Inspect first; use returned valueVersion as expected_version. action is the kernel action object: install with program schema hsm.company_os.application.v1, functions and outcome checks; call with function/input; preview with program/checks and optional migration; checkpoint/restore with name; fork with target_application_id; rollback preserves current data, restore restores checkpoint code and data. JSON expressions use op literal/input/state/add/concat/object/array/if/equal/records/record_upsert/record_delete. Functions are {output:expression,next_state:optional expression}. records takes model; record_upsert takes model/record expression and returns updated entire state for next_state; record_delete takes model/id expression. Program models map names to {fields:{field:{kind:string|number|boolean|reference,required:boolean,references:optional model}}}; every record has string id. State is {records:{model:[records]}}. Program screens are [{id,title,kind:form|table|dashboard,model,fields:[names],submit_function:optional name,delete_function:optional name}]. A form requires submit_function. Install migration is an optional expression converting existing state; adding required fields requires migration. Preserve existing functions and state when extending; updates cannot replace initial_state. Outcome checks must cover every function. Actions schedule with schedule {id,function,input,next_due_ms,interval_ms?,enabled?}, tick, and event with event {event_id,function,input} support durable deterministic workflows and replay-safe delivery. trigger action with trigger {id,model,function} subscribes to ordinary-call record changes with input {model,before,after}; remove_trigger with id unsubscribes. Trigger functions publish atomically without recursive fan-out. Host application worker polls tick without inference. Ordinary calls execute without inference. External company effects remain governed tools, not arbitrary guest effects."
        }
    }
    fn parameters_schema(&self) -> Value {
        let mut properties = json!({"company_id":{"type":"string"},"namespace":{"type":"string","pattern":"^[A-Za-z0-9_.:-]+$"},"application_id":{"type":"string","pattern":"^[A-Za-z0-9_.:-]+$"}});
        let mut required = vec!["namespace", "application_id"];
        if !self.inspect {
            properties["expected_version"] = json!({"type":["integer","null"],"minimum":1});
            properties["action"] = json!({"type":"object"});
            required.push("action");
        }
        json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
    }
    fn annotations_for_call(&self, params: &Value) -> super::ToolAnnotations {
        let preview = params
            .get("action")
            .and_then(|action| action.get("action"))
            .and_then(Value::as_str)
            == Some("preview");
        super::ToolAnnotations::for_tool(
            if preview {
                "company_os_application_inspect"
            } else {
                self.name()
            },
            params,
        )
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        match self.invoke(params).await {
            Ok(value) => ToolOutput::success(value.to_string()).with_metadata(value),
            Err(error) => ToolOutput::error(error),
        }
    }
}
