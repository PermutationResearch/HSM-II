//! Goal-graph tools: the agent's plan becomes ledger state.
//!
//! `company_plan_materialize` is the ATG decomposition lane: the model does
//! the thinking (atoms, edges, owners), this tool persists it as a goal +
//! tasks + dependency edges via the Company OS API and returns the ready
//! frontier. The frontier dispatcher then executes it in dependency order —
//! no chat scroll required to know what the company is trying to do.

use reqwest::Client;
use serde_json::{json, Value};

use super::{Tool, ToolOutput};
use crate::tools::company_os_tools::resolve_company_id_param;

const TOOL_PLAN_MATERIALIZE: &str = "company_plan_materialize";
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

fn resolve_auth_tokens(
    params: &Value,
    env: impl Fn(&str) -> Option<String>,
) -> (Option<String>, Option<String>) {
    let bearer = [
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_API_TOKEN",
        // Backward compatibility for older local runners.
        "HSM_COMPANY_API_BEARER",
    ]
    .into_iter()
    .find_map(|key| nonempty(env(key)));
    let principal = params
        .get("principal_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .and_then(|value| nonempty(Some(value)))
        .or_else(|| nonempty(env("HSM_COMPANY_PRINCIPAL_TOKEN")))
        .or_else(|| nonempty(env("HSM_PRINCIPAL_TOKEN")));
    (bearer, principal)
}

fn apply_auth(mut req: reqwest::RequestBuilder, params: &Value) -> reqwest::RequestBuilder {
    let (bearer, principal) = resolve_auth_tokens(params, |key| std::env::var(key).ok());
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    if let Some(token) = principal {
        req = req.header("x-hsm-principal-token", token);
    }
    req
}

pub struct CompanyPlanMaterializeTool {
    client: Client,
}

impl CompanyPlanMaterializeTool {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(45))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client"),
        }
    }
}

impl Default for CompanyPlanMaterializeTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyPlanMaterializeTool {
    fn name(&self) -> &str {
        TOOL_PLAN_MATERIALIZE
    }

    fn description(&self) -> &str {
        "Persist a decomposed plan as durable company work: a goal plus atomic tasks with dependency edges. \
         Use this INSTEAD of writing a plan as prose whenever a request needs more than one step — each atom \
         becomes a ledger task, edges control execution order, and the frontier dispatcher runs ready atoms \
         automatically. Args: goal_title, atoms:[{key,title,specification?,owner?,depends_on?:[keys],requires_human?}]."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or set HSM_COMPANY_ID)." },
                "goal_title": { "type": "string", "description": "The high-level objective this plan delivers." },
                "goal_description": { "type": "string" },
                "principal_token": {
                    "type": "string",
                    "description": "Governance principal token for scoped delegation. Prefer HSM_COMPANY_PRINCIPAL_TOKEN in unattended runtimes."
                },
                "atoms": {
                    "type": "array",
                    "description": "Atomic tasks. Keep each independently executable; express ordering ONLY via depends_on.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "key": { "type": "string", "description": "Stable key referenced by depends_on." },
                            "title": { "type": "string" },
                            "specification": { "type": "string", "description": "Acceptance criteria / how to verify done." },
                            "owner": { "type": "string", "description": "Agent persona to execute this atom (enables auto-dispatch)." },
                            "depends_on": { "type": "array", "items": { "type": "string" } },
                            "requires_human": { "type": "boolean", "description": "True for approval gates — routed to the human inbox, never auto-dispatched." }
                        },
                        "required": ["key", "title"]
                    }
                }
            },
            "required": ["goal_title", "atoms"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_plan_materialize: missing company_id (param or HSM_COMPANY_ID)",
            );
        };
        let goal_title = params
            .get("goal_title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let atoms = params.get("atoms").cloned().unwrap_or(Value::Null);
        if goal_title.is_empty() || !atoms.is_array() {
            return ToolOutput::error(
                "company_plan_materialize: goal_title and atoms[] are required",
            );
        }
        let base = api_base();
        let url = format!("{base}/api/company/companies/{company_id}/plan/materialize");
        let body = json!({
            "goal_title": goal_title,
            "goal_description": params.get("goal_description"),
            "atoms": atoms,
        });
        let req = apply_auth(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&body),
            &params,
        );
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let mut text = resp.text().await.unwrap_or_default();
                // MAX_BODY_BYTES is a byte bound; truncate by bytes (UTF-8-safe) rather than
                // by `chars()`, which would let multi-byte responses keep up to ~4x the budget.
                crate::text_boundary::truncate(&mut text, MAX_BODY_BYTES);
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_plan_materialize failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                let parsed: Value = serde_json::from_str(&text).unwrap_or(json!({ "raw": text }));
                let summary = format!(
                    "company_plan_materialize completed: goal {} with {} atoms; ready frontier: {}",
                    parsed.get("goal_id").and_then(Value::as_str).unwrap_or("?"),
                    parsed
                        .get("tasks")
                        .and_then(Value::as_array)
                        .map(|t| t.len())
                        .unwrap_or(0),
                    parsed
                        .get("ready_frontier")
                        .map(|f| f.to_string())
                        .unwrap_or_default(),
                );
                ToolOutput::success(summary).with_metadata(parsed)
            }
            Err(e) => ToolOutput::error(format!("company_plan_materialize request failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_materialize_auth_uses_canonical_bearer_and_threads_principal() {
        let params = json!({ "principal_token": "principal-param" });
        let (bearer, principal) = resolve_auth_tokens(&params, |key| match key {
            "HSM_COMPANY_API_BEARER_TOKEN" => Some("canonical-bearer".to_string()),
            "HSM_COMPANY_API_TOKEN" => Some("fallback-bearer".to_string()),
            "HSM_COMPANY_PRINCIPAL_TOKEN" => Some("principal-env".to_string()),
            _ => None,
        });

        assert_eq!(bearer.as_deref(), Some("canonical-bearer"));
        assert_eq!(principal.as_deref(), Some("principal-param"));
        assert!(
            CompanyPlanMaterializeTool::new().parameters_schema()["properties"]
                .get("principal_token")
                .is_some()
        );
    }
}
