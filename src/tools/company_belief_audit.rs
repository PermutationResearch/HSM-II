//! Optional Company OS client of the standalone Belief Audit evidence log.

use reqwest::{Client, Url};
use serde_json::{json, Value};

use super::company_tool_http::{company_client, resolve_company_id_param, response_text_limited};
use super::{Tool, ToolOutput};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

fn service_endpoint(base: &str, company_id: &str, action: &str) -> Result<Url, String> {
    let mut url = Url::parse(base.trim())
        .map_err(|_| "BELIEF_AUDIT_URL must be an absolute HTTP(S) service URL".to_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "BELIEF_AUDIT_URL must use HTTP(S), with no credentials, query or fragment".into(),
        );
    }
    if company_id.trim().is_empty() || matches!(company_id, "." | "..") {
        return Err("company_id must be nonempty and cannot be a URL dot segment".into());
    }
    if !matches!(action, "import" | "read") {
        return Err("action must be import or read".into());
    }
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "BELIEF_AUDIT_URL cannot contain this path".to_owned())?;
        segments
            .pop_if_empty()
            .extend(["api", "company", "companies", company_id, "belief-audit"]);
        if action == "import" {
            segments.push("import");
        }
    }
    Ok(url)
}

fn service_token(direct: Option<String>, token_file: Option<String>) -> Result<String, String> {
    let value =
        match direct.filter(|value| !value.trim().is_empty()) {
            Some(value) => value,
            None => {
                let path = token_file.filter(|value| !value.trim().is_empty()).ok_or_else(|| {
                "set BELIEF_AUDIT_TOKEN or BELIEF_AUDIT_TOKEN_FILE for the standalone service"
                    .to_owned()
            })?;
                std::fs::read_to_string(path)
                    .map_err(|_| "cannot read BELIEF_AUDIT_TOKEN_FILE".to_owned())?
            }
        };
    let token = value.trim();
    if token.is_empty() || !token.is_ascii() || token.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return Err(
            "the Belief Audit service token must be one nonempty ASCII bearer token".into(),
        );
    }
    Ok(token.to_owned())
}

/// Import exported founder history or read its point-in-time demand beliefs.
#[derive(Debug)]
pub struct CompanyBeliefAuditTool {
    client: Client,
}

impl CompanyBeliefAuditTool {
    /// Construct the standalone-service client without Company OS credentials.
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyBeliefAuditTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyBeliefAuditTool {
    fn name(&self) -> &str {
        "company_belief_audit"
    }

    fn description(&self) -> &str {
        "Optional client of the standalone Belief Audit SQLite service configured by BELIEF_AUDIT_URL and its separate BELIEF_AUDIT_TOKEN or BELIEF_AUDIT_TOKEN_FILE. Import normalized history or read receipt-backed Known / Assumed / Contradicted beliefs about problem, urgency, budget owner, alternative and willingness to pay at an explicit as_of cutoff. Imports are operator-attested signals; praise or promises cannot establish commercial authority. Commercial receipts are imported through the standalone CLI, never this tool. No external provider sync. Company OS credentials are never sent. This optional runtime client limits responses to 4 MiB; use the standalone CLI for larger exports."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "action": {"type": "string", "enum": ["import", "read"]},
                "company_id": {"type": "string", "minLength": 1, "description": "Opaque company identifier matching the standalone server's company binding; defaults to the current Company OS scope."},
                "workflow_id": {"type": "string", "minLength": 1},
                "workflow_version": {"type": "string", "minLength": 1},
                "customer_id": {"type": "string", "minLength": 1},
                "as_of": {"type": "string", "format": "date-time", "description": "Required for read. RFC3339 cutoff for both business occurrence and ledger recording time."},
                "items": {
                    "type": "array",
                    "description": "Required for import. Preserve source identities and exact excerpts; do not invent observable events from complimentary language.",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "source_type": {"type": "string", "enum": ["sales_call", "email", "crm_note", "stripe", "support_ticket", "churn_note", "x_reply"]},
                            "source_id": {"type": "string", "minLength": 1},
                            "evidence_ref": {"type": "string", "minLength": 1},
                            "occurred_at": {"type": "string", "format": "date-time"},
                            "dimension": {"type": "string", "enum": ["problem", "urgency", "budget_owner", "alternative", "willingness_to_pay"]},
                            "claim": {"type": "string", "minLength": 1},
                            "excerpt": {"type": "string", "minLength": 1},
                            "signal": {"type": "string", "enum": ["statement", "compliment", "problem_observed", "dated_next_step", "second_call_booked", "budget_owner_introduced", "alternative_in_use", "explicit_rejection", "renewal_lapsed"]},
                            "stance": {"type": "string", "enum": ["supports", "opposes"]},
                            "supersedes_id": {"type": "string", "minLength": 1, "description": "Append a correction to this prior receipt while preserving its customer and workflow."}
                        },
                        "required": ["source_type", "source_id", "evidence_ref", "occurred_at", "dimension", "claim", "excerpt", "signal", "stance"]
                    }
                }
            },
            "required": ["action", "workflow_id", "workflow_version", "customer_id"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_belief_audit: missing company_id or Company OS scope",
            );
        };
        for key in ["workflow_id", "customer_id"] {
            if params[key]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .is_none()
            {
                return ToolOutput::error(format!("company_belief_audit: {key} is required"));
            }
        }
        let Some(workflow_version) = params["workflow_version"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
        else {
            return ToolOutput::error("company_belief_audit: workflow_version is required");
        };
        let Some(base) = std::env::var("BELIEF_AUDIT_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            return ToolOutput::error(
                "company_belief_audit: set BELIEF_AUDIT_URL to the standalone service",
            );
        };
        let action = params["action"].as_str().unwrap_or_default();
        let url = match service_endpoint(&base, &company_id, action) {
            Ok(url) => url,
            Err(error) => return ToolOutput::error(format!("company_belief_audit: {error}")),
        };
        let token = match service_token(
            std::env::var("BELIEF_AUDIT_TOKEN").ok(),
            std::env::var("BELIEF_AUDIT_TOKEN_FILE").ok(),
        ) {
            Ok(token) => token,
            Err(error) => return ToolOutput::error(format!("company_belief_audit: {error}")),
        };
        let request = match params["action"].as_str() {
            Some("import") => {
                let Some(items) = params["items"].as_array().filter(|items| !items.is_empty())
                else {
                    return ToolOutput::error("company_belief_audit: import requires items");
                };
                self.client.post(url).json(&json!({
                    "workflow_id": params["workflow_id"],
                    "workflow_version": workflow_version,
                    "customer_id": params["customer_id"],
                    "items": items
                }))
            }
            Some("read") => {
                let Some(as_of) = params["as_of"]
                    .as_str()
                    .filter(|value| chrono::DateTime::parse_from_rfc3339(value).is_ok())
                else {
                    return ToolOutput::error("company_belief_audit: read requires RFC3339 as_of");
                };
                self.client.get(url).query(&[
                    (
                        "workflow_id",
                        params["workflow_id"].as_str().unwrap_or_default(),
                    ),
                    ("workflow_version", workflow_version),
                    (
                        "customer_id",
                        params["customer_id"].as_str().unwrap_or_default(),
                    ),
                    ("as_of", as_of),
                ])
            }
            _ => return ToolOutput::error("company_belief_audit: action must be import or read"),
        };
        let response = match request.bearer_auth(token).send().await {
            Ok(response) => response,
            Err(error) => {
                return ToolOutput::error(format!("company_belief_audit request failed: {error}"));
            }
        };
        let status = response.status();
        let body = match response_text_limited(response, MAX_RESPONSE_BYTES).await {
            Ok(body) => body,
            Err(error) => return ToolOutput::error(format!("company_belief_audit: {error}")),
        };
        if status.is_success() {
            match serde_json::from_str::<Value>(&body) {
                Ok(receipt) => ToolOutput::success(body).with_metadata(receipt),
                Err(error) => ToolOutput::error(format!(
                    "company_belief_audit invalid JSON response: {error}"
                )),
            }
        } else {
            ToolOutput::error(format!(
                "company_belief_audit HTTP {}: {}",
                status.as_u16(),
                body.chars().take(2000).collect::<String>()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{service_endpoint, service_token};

    #[test]
    fn company_identifiers_are_encoded_as_one_opaque_path_segment() {
        let url =
            service_endpoint("http://127.0.0.1:8766/", "founder /north?x#1%20", "read").unwrap();
        assert_eq!(
            url.as_str(),
            "http://127.0.0.1:8766/api/company/companies/founder%20%2Fnorth%3Fx%231%2520/belief-audit"
        );
        let import = service_endpoint("http://localhost:8766", "founder", "import").unwrap();
        assert_eq!(
            import.path(),
            "/api/company/companies/founder/belief-audit/import"
        );
    }

    #[test]
    fn service_configuration_rejects_ambiguous_or_credential_bearing_urls() {
        for base in [
            "",
            "file:///tmp/ledger.sqlite3",
            "http://user:password@localhost:8766",
            "http://localhost:8766?company=other",
            "http://localhost:8766/#fragment",
        ] {
            assert!(service_endpoint(base, "founder", "read").is_err(), "{base}");
        }
        for company in ["", " ", ".", ".."] {
            assert!(service_endpoint("http://localhost:8766", company, "read").is_err());
        }
        assert!(service_endpoint("http://localhost:8766", "founder", "commercial-import").is_err());
    }

    #[test]
    fn only_explicit_standalone_credentials_are_accepted() {
        assert!(service_token(None, None).is_err());
        assert!(service_token(Some("two tokens".into()), None).is_err());
        assert!(service_token(None, Some("/missing/belief-audit-token".into())).is_err());
        assert_eq!(
            service_token(Some(" service-token\n".into()), None).unwrap(),
            "service-token"
        );
    }
}
