//! Living-world tools: how a model grows the company's application.
//!
//! The four verbs of the loop — inspect what exists, propose (define) a
//! function, call it, repair it from a recorded failure — plus a history read.
//! Every call re-enters the Company OS API, so principal authentication, the
//! `company_os:tools` scope, the kernel checks and governed receipts are all
//! enforced server-side. No tool here can accept a definition: people decide.

use reqwest::Client;
use serde_json::{json, Value};

use super::{Tool, ToolOutput};
use crate::tools::company_os_tools::resolve_company_id_param;
use crate::tools::company_tool_http::response_text_limited;

pub const TOOL_WORLD_INSPECT: &str = "company_world_inspect";
pub const TOOL_WORLD_HISTORY: &str = "company_world_history";
pub const TOOL_WORLD_PROPOSE: &str = "company_world_propose";
pub const TOOL_WORLD_REPAIR: &str = "company_world_repair";
pub const TOOL_WORLD_CALL: &str = "company_world_call";

const MAX_BODY_BYTES: usize = 1024 * 1024;
/// Most characters of a response the model sees in the result text.
const MAX_RESULT_CHARS: usize = 12_000;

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
    let bearer = ["HSM_COMPANY_API_BEARER_TOKEN", "HSM_COMPANY_API_TOKEN"]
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

fn world_url(company_id: &str, suffix: &str) -> String {
    format!(
        "{}/api/company/companies/{company_id}/world{suffix}",
        api_base()
    )
}

/// Percent-encodes a query or path value (definition names may end in `?`).
fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn clip(text: String) -> String {
    if text.chars().count() <= MAX_RESULT_CHARS {
        return text;
    }
    let mut clipped: String = text.chars().take(MAX_RESULT_CHARS).collect();
    clipped.push_str("\n… (truncated; full response in metadata)");
    clipped
}

enum Method {
    Get,
    Post(Value),
}

async fn request(
    client: &Client,
    method: Method,
    url: &str,
    params: &Value,
) -> Result<(u16, Value), String> {
    let req = match method {
        Method::Get => client.get(url),
        Method::Post(body) => client
            .post(url)
            .header("Content-Type", "application/json")
            .json(&body),
    };
    let resp = apply_auth(req, params)
        .send()
        .await
        .map_err(|error| format!("request failed: {error}"))?;
    let status = resp.status().as_u16();
    let text = response_text_limited(resp, MAX_BODY_BYTES)
        .await
        .map_err(|error| format!("response read failed: {error}"))?;
    let parsed = serde_json::from_str(&text).unwrap_or(json!({ "raw": text }));
    Ok((status, parsed))
}

/// Shapes a response for the model: the summary line plus the JSON body.
/// Kernel check failures (422/409 with a check report) are useful answers,
/// not tool errors: the model fixes the definition and tries again.
fn shape(
    tool: &str,
    outcome: Result<(u16, Value), String>,
    summary: impl FnOnce(&Value) -> String,
) -> ToolOutput {
    match outcome {
        Err(error) => ToolOutput::error(format!("{tool}: {error}")),
        Ok((status, body)) if (200..300).contains(&status) => {
            let text = format!(
                "{}\n{}",
                summary(&body),
                serde_json::to_string_pretty(&body).unwrap_or_default()
            );
            ToolOutput::success(clip(text)).with_metadata(body)
        }
        Ok((status, body)) if body.get("check_report").is_some() => {
            let text = format!(
                "{tool}: HTTP {status}: {}\n{}",
                body.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("checks failed"),
                serde_json::to_string_pretty(&body["check_report"]).unwrap_or_default()
            );
            ToolOutput::success(clip(text)).with_metadata(body)
        }
        Ok((status, body)) => ToolOutput::error(format!(
            "{tool} failed HTTP {status}: {}",
            serde_json::to_string(&body)
                .unwrap_or_default()
                .chars()
                .take(800)
                .collect::<String>()
        )),
    }
}

fn company(params: &Value, tool: &str) -> Result<String, ToolOutput> {
    resolve_company_id_param(params).ok_or_else(|| {
        ToolOutput::error(format!(
            "{tool}: missing company_id (param or HSM_COMPANY_ID)"
        ))
    })
}

fn principal_schema_prop() -> Value {
    json!({
        "type": "string",
        "description": "Governance principal token. Prefer HSM_COMPANY_PRINCIPAL_TOKEN in unattended runtimes."
    })
}

fn examples_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "description": "Worked examples; they are the definition's tests. Each: {\"args\": [...], \"expect\": value} or {\"args\": [...], \"expect_error\": \"text\"}; optional \"state\" (sandbox state before), \"expect_writes\" ([{key, value|null}]), \"now_ms\".",
        "items": { "type": "object" }
    })
}

fn check_summary(tool: &str, body: &Value) -> String {
    let report = &body["check_report"];
    let name = report["name"].as_str().unwrap_or("?");
    if body["duplicate"].as_bool() == Some(true) {
        return format!(
            "{tool}: an identical proposal of {name} already exists; nothing new was recorded."
        );
    }
    if report["ok"].as_bool() == Some(true) {
        format!(
            "{tool}: {name} passed its checks ({} effect) and awaits a person's decision on the World page.",
            report["effect"].as_str().unwrap_or("?")
        )
    } else {
        let issues: Vec<String> = report["issues"]
            .as_array()
            .map(|issues| {
                issues
                    .iter()
                    .filter_map(|i| i["message"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        format!(
            "{tool}: {name} failed its checks — fix and propose again:\n- {}",
            issues.join("\n- ")
        )
    }
}

macro_rules! world_tool {
    ($ty:ident) => {
        pub struct $ty {
            client: Client,
        }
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

world_tool!(CompanyWorldInspectTool);
world_tool!(CompanyWorldHistoryTool);
world_tool!(CompanyWorldProposeTool);
world_tool!(CompanyWorldRepairTool);
world_tool!(CompanyWorldCallTool);

#[async_trait::async_trait]
impl Tool for CompanyWorldInspectTool {
    fn name(&self) -> &str {
        TOOL_WORLD_INSPECT
    }

    fn description(&self) -> &str {
        "Read the company's living world: every accepted definition (name, doc, params, effect, \
         source, examples, what it calls and what calls it), proposals awaiting review, and world \
         state size. Set include_guide=true to also get the language reference and builtin list — \
         read it before proposing your first definition. Optionally list state entries with \
         state_prefix."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "include_guide": { "type": "boolean", "description": "Include the language guide and builtins." },
                "state_prefix": { "type": "string", "description": "Also list world state entries whose key starts with this prefix (\"\" for all)." },
                "principal_token": principal_schema_prop()
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company(&params, TOOL_WORLD_INSPECT) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let world = match request(
            &self.client,
            Method::Get,
            &world_url(&company_id, ""),
            &params,
        )
        .await
        {
            Ok((status, body)) if (200..300).contains(&status) => body,
            other => return shape(TOOL_WORLD_INSPECT, other, |_| String::new()),
        };
        let mut combined = json!({ "world": world });
        if params["include_guide"].as_bool() == Some(true) {
            match request(
                &self.client,
                Method::Get,
                &world_url(&company_id, "/guide"),
                &params,
            )
            .await
            {
                Ok((status, body)) if (200..300).contains(&status) => combined["guide"] = body,
                other => return shape(TOOL_WORLD_INSPECT, other, |_| String::new()),
            }
        }
        if let Some(prefix) = params["state_prefix"].as_str() {
            let url = world_url(&company_id, &format!("/state?prefix={}", encode(prefix)));
            match request(&self.client, Method::Get, &url, &params).await {
                Ok((status, body)) if (200..300).contains(&status) => combined["state"] = body,
                other => return shape(TOOL_WORLD_INSPECT, other, |_| String::new()),
            }
        }
        shape(TOOL_WORLD_INSPECT, Ok((200, combined)), |body| {
            let count = body["world"]["definitions"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0);
            format!(
                "{TOOL_WORLD_INSPECT}: {count} accepted definition(s), {} awaiting review.",
                body["world"]["pending_review"].as_i64().unwrap_or(0)
            )
        })
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWorldHistoryTool {
    fn name(&self) -> &str {
        TOOL_WORLD_HISTORY
    }

    fn description(&self) -> &str {
        "Read the history of one world definition: every proposed version with its status and check \
         report, and recent ledger events (calls, failures with their error and arguments, \
         decisions, rollbacks). Use it before repairing a definition."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "name": { "type": "string", "description": "Definition name." },
                "repair_episode_id": { "type": "string", "format":"uuid", "description":"Exact repair episode; read retained arguments, state, dependency sources and clock instead of recent-event history." },
                "limit": { "type": "integer", "description": "Most events to return (default 20)." },
                "principal_token": principal_schema_prop()
            },
            "anyOf": [{"required": ["name"]}, {"required": ["repair_episode_id"]}]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company(&params, TOOL_WORLD_HISTORY) {
            Ok(id) => id,
            Err(output) => return output,
        };
        if let Some(episode) = params["repair_episode_id"].as_str() {
            if uuid::Uuid::parse_str(episode).is_err() {
                return ToolOutput::error(format!(
                    "{TOOL_WORLD_HISTORY}: repair_episode_id must be a UUID"
                ));
            }
            return shape(
                TOOL_WORLD_HISTORY,
                request(
                    &self.client,
                    Method::Get,
                    &world_url(&company_id, &format!("/repairs/{episode}/context")),
                    &params,
                )
                .await,
                |_| {
                    "Retained repair context; use exact args, state, now_ms and pinned sources in the regression.".into()
                },
            );
        }
        let Some(name) = params["name"].as_str().filter(|n| !n.trim().is_empty()) else {
            return ToolOutput::error(format!("{TOOL_WORLD_HISTORY}: name is required"));
        };
        let limit = params["limit"].as_i64().unwrap_or(20).clamp(1, 200);
        let versions_url = world_url(
            &company_id,
            &format!("/definitions?name={}&limit=50", encode(name)),
        );
        let versions = match request(&self.client, Method::Get, &versions_url, &params).await {
            Ok((status, body)) if (200..300).contains(&status) => body,
            other => return shape(TOOL_WORLD_HISTORY, other, |_| String::new()),
        };
        let events_url = world_url(
            &company_id,
            &format!("/events?name={}&limit={limit}", encode(name)),
        );
        let events = match request(&self.client, Method::Get, &events_url, &params).await {
            Ok((status, body)) if (200..300).contains(&status) => body,
            other => return shape(TOOL_WORLD_HISTORY, other, |_| String::new()),
        };
        let combined = json!({ "versions": versions["versions"], "events": events["events"] });
        shape(TOOL_WORLD_HISTORY, Ok((200, combined)), |body| {
            format!(
                "{TOOL_WORLD_HISTORY}: {name}: {} version(s), {} recent event(s).",
                body["versions"].as_array().map(Vec::len).unwrap_or(0),
                body["events"].as_array().map(Vec::len).unwrap_or(0)
            )
        })
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWorldProposeTool {
    fn name(&self) -> &str {
        TOOL_WORLD_PROPOSE
    }

    fn description(&self) -> &str {
        "Propose one definition for the company's living world: `(defn name \"doc\" [params] body)` \
         in the world's small Lisp, with at least one example. The kernel checks it (names, examples, \
         and the examples of every definition that depends on it) and records it for a person to \
         accept or reject; you cannot accept it yourself. If it fails, the result lists the issues — \
         fix them and propose again. Define helpers before the functions that call them. Use \
         company_world_inspect with include_guide=true for the language reference."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "source": { "type": "string", "description": "Exactly one (defn name \"doc\" [params] body...) form." },
                "examples": examples_schema(),
                "intent": { "type": "string", "description": "The person's request, in their words, that this definition serves." },
                "principal_token": principal_schema_prop()
            },
            "required": ["source", "examples"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company(&params, TOOL_WORLD_PROPOSE) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let body = json!({
            "source": params["source"].as_str().unwrap_or_default(),
            "examples": params.get("examples").cloned().unwrap_or(json!([])),
            "intent": params.get("intent").and_then(Value::as_str),
        });
        let outcome = request(
            &self.client,
            Method::Post(body),
            &world_url(&company_id, "/definitions"),
            &params,
        )
        .await;
        shape(TOOL_WORLD_PROPOSE, outcome, |body| {
            check_summary(TOOL_WORLD_PROPOSE, body)
        })
    }
}

/// Finds a recorded failure for `name` and returns (version_id, error, args).
fn find_failure(events: &Value, event_id: &str) -> Option<(Option<String>, Value, Option<Value>)> {
    events["events"].as_array()?.iter().find_map(|event| {
        if event["id"].as_str() != Some(event_id) || event["kind"].as_str() != Some("call_failed") {
            return None;
        }
        Some((
            event["version_id"].as_str().map(str::to_string),
            event["payload"]["error"].clone(),
            event["payload"].get("args").cloned(),
        ))
    })
}

/// Resolve only the exact occurrence, never another event's reproduction.
fn retained_failure(
    contexts: &Value,
    event_id: &str,
) -> Option<(Option<String>, Value, Option<Value>)> {
    let occurrence = contexts["contexts"]
        .as_array()?
        .iter()
        .find(|row| row["source_event_id"].as_str() == Some(event_id))?;
    let context = &occurrence["context"];
    let version = context["failed_version_id"].as_str().map(str::to_owned);
    Some((
        version,
        context["error"].clone(),
        context.get("args").cloned(),
    ))
}

/// A repair must carry an example that reproduces the recorded failure.
fn examples_reproduce(examples: &Value, failing_args: &Option<Value>) -> bool {
    let Some(failing_args) = failing_args else {
        return true;
    };
    examples.as_array().is_some_and(|examples| {
        examples
            .iter()
            .any(|example| &example["args"] == failing_args)
    })
}

#[async_trait::async_trait]
impl Tool for CompanyWorldRepairTool {
    fn name(&self) -> &str {
        TOOL_WORLD_REPAIR
    }

    fn description(&self) -> &str {
        "Repair a world definition from a recorded failure. Give the failed call's event id \
         (from company_world_history or a failed company_world_call) and a corrected definition \
         with the same name. One example must use the failing call's exact args and state the \
         correct result, so the failure becomes a test. The proposal is linked to the failure and \
         goes to a person for review like any other."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "failed_event_id": { "type": "string", "description": "The call_failed event to repair." },
                "repair_episode_id": { "type": "string", "format":"uuid", "description":"Exact admitted repair episode; retrieves durable reproduction beyond the recent-event window." },
                "source": { "type": "string", "description": "The corrected (defn ...) form, same name." },
                "examples": examples_schema(),
                "intent": { "type": "string", "description": "What was wrong, in plain words." },
                "principal_token": principal_schema_prop()
            },
            "required": ["failed_event_id", "source", "examples"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company(&params, TOOL_WORLD_REPAIR) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let Some(event_id) = params["failed_event_id"].as_str().filter(|v| !v.is_empty()) else {
            return ToolOutput::error(format!("{TOOL_WORLD_REPAIR}: failed_event_id is required"));
        };
        let retained = if let Some(episode) = params["repair_episode_id"].as_str() {
            if uuid::Uuid::parse_str(episode).is_err() {
                return ToolOutput::error(format!(
                    "{TOOL_WORLD_REPAIR}: repair_episode_id must be a UUID"
                ));
            }
            match request(
                &self.client,
                Method::Get,
                &world_url(&company_id, &format!("/repairs/{episode}/context")),
                &params,
            )
            .await
            {
                Ok((status, body)) if (200..300).contains(&status) => Some(body),
                other => return shape(TOOL_WORLD_REPAIR, other, |_| String::new()),
            }
        } else {
            None
        };
        let failure = if let Some(contexts) = &retained {
            retained_failure(contexts, event_id)
        } else {
            let events = match request(
                &self.client,
                Method::Get,
                &world_url(&company_id, "/events?limit=500"),
                &params,
            )
            .await
            {
                Ok((status, body)) if (200..300).contains(&status) => body,
                other => return shape(TOOL_WORLD_REPAIR, other, |_| String::new()),
            };
            find_failure(&events, event_id)
        };
        let Some((version_id, error, args)) = failure else {
            return ToolOutput::error(format!("{TOOL_WORLD_REPAIR}: failure {event_id} unavailable; supply repair_episode_id to read retained context"));
        };
        let examples = params.get("examples").cloned().unwrap_or(json!([]));
        if !examples_reproduce(&examples, &args) {
            return ToolOutput::error(format!(
                "{TOOL_WORLD_REPAIR}: add an example whose \"args\" are exactly the failing call's args {} \
                 and whose \"expect\" is the correct result",
                args.unwrap_or(Value::Null)
            ));
        }
        let body = json!({
            "source": params["source"].as_str().unwrap_or_default(),
            "examples": examples,
            "intent": params.get("intent").and_then(Value::as_str),
            "repairs_version_id": version_id,
            "repair_of_error": {"event_id": event_id, "error": error, "args": args},
        });
        let outcome = request(
            &self.client,
            Method::Post(body),
            &world_url(&company_id, "/definitions"),
            &params,
        )
        .await;
        shape(TOOL_WORLD_REPAIR, outcome, |body| {
            check_summary(TOOL_WORLD_REPAIR, body)
        })
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWorldCallTool {
    fn name(&self) -> &str {
        TOOL_WORLD_CALL
    }

    fn description(&self) -> &str {
        "Call an accepted world definition with JSON args, or evaluate a read-only expression over \
         the accepted definitions and world state (e.g. `(invoice-total (state-get \"invoices/42\"))`). \
         Runs with no model in the loop. A definition that writes world state commits its writes; \
         a failure commits nothing and is recorded with its error so it can be repaired."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "name": { "type": "string", "description": "Definition to call." },
                "args": { "type": "array", "description": "Positional JSON arguments.", "items": {} },
                "expression": { "type": "string", "description": "Instead of name/args: one read-only expression." },
                "dry_run": { "type": "boolean", "description": "Simulate without committing state writes or consuming approval/grant budgets." },
                "principal_token": principal_schema_prop()
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match company(&params, TOOL_WORLD_CALL) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let mut body = json!({});
        if let Some(name) = params["name"].as_str() {
            body["name"] = json!(name);
            body["args"] = params.get("args").cloned().unwrap_or(json!([]));
        }
        if let Some(expression) = params["expression"].as_str() {
            body["expression"] = json!(expression);
        }
        if let Some(dry_run) = params["dry_run"].as_bool() {
            body["dry_run"] = json!(dry_run);
        }
        let outcome = request(
            &self.client,
            Method::Post(body),
            &world_url(&company_id, "/calls"),
            &params,
        )
        .await;
        shape(TOOL_WORLD_CALL, outcome, |body| {
            let outcome = &body["outcome"];
            if body["dry_run"].as_bool() == Some(true) {
                return format!(
                    "{TOOL_WORLD_CALL}: simulated {}: {}. No state writes committed.",
                    body["name"].as_str().unwrap_or("?"),
                    outcome
                );
            }
            if outcome["ok"].as_bool() == Some(true) {
                format!(
                    "{TOOL_WORLD_CALL}: {} returned {} ({} state write(s)).",
                    body["name"].as_str().unwrap_or("?"),
                    outcome["value"],
                    outcome["writes"].as_array().map(Vec::len).unwrap_or(0)
                )
            } else {
                format!(
                    "{TOOL_WORLD_CALL}: {} failed: {} — event {} records it; use company_world_repair to fix it.",
                    body["name"].as_str().unwrap_or("?"),
                    outcome["error"]["message"].as_str().unwrap_or("error"),
                    body["event_id"].as_str().unwrap_or("?")
                )
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_predicate_marks_are_encoded() {
        assert_eq!(encode("overdue?"), "overdue%3F");
        assert_eq!(encode("record-sale!"), "record-sale%21");
        assert_eq!(encode("sales/"), "sales%2F");
    }

    #[test]
    fn a_repair_needs_an_example_with_the_failing_args() {
        let failing = Some(json!([0]));
        assert!(examples_reproduce(
            &json!([{"args": [0], "expect": 0}]),
            &failing
        ));
        assert!(!examples_reproduce(
            &json!([{"args": [1], "expect": 1}]),
            &failing
        ));
        assert!(
            examples_reproduce(&json!([]), &None),
            "no recorded args: nothing to reproduce"
        );
    }

    #[test]
    fn failures_are_found_by_event_id_and_kind() {
        let events = json!({"events": [
            {"id": "a", "kind": "called", "payload": {}},
            {"id": "b", "kind": "call_failed", "version_id": "v1",
             "payload": {"error": {"message": "boom"}, "args": [2]}}
        ]});
        let (version, error, args) = find_failure(&events, "b").expect("found");
        assert_eq!(version.as_deref(), Some("v1"));
        assert_eq!(error["message"], "boom");
        assert_eq!(args, Some(json!([2])));
        assert!(
            find_failure(&events, "a").is_none(),
            "a successful call is not a failure"
        );
    }

    #[test]
    fn check_failures_reach_the_model_as_answers_not_errors() {
        let body = json!({"error": "unreadable", "check_report": {"ok": false, "issues": [{"message": "parse"}]}});
        let out = shape(TOOL_WORLD_PROPOSE, Ok((422, body)), |_| String::new());
        assert!(out.success);
        assert!(out.result.contains("parse"));
        let denied = shape(
            TOOL_WORLD_PROPOSE,
            Ok((403, json!({"error": "no"}))),
            |_| String::new(),
        );
        assert!(!denied.success);
    }
}
