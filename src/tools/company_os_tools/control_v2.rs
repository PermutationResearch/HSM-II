use super::*;
use company_os_api::control_plane::{
    ControlQuery, ControlQueryResult, QueryEnvelope, QueryResultEnvelope, CONTROL_PROTOCOL_SCHEMA,
};
use uuid::Uuid;

const TOOL_OPERATING_CONTEXT: &str = "company_operating_context";

/// Typed model-facing consumer of the live Company OS control-plane context.
pub struct CompanyOperatingContextTool {
    client: Client,
}

impl CompanyOperatingContextTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyOperatingContextTool {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn validate_scope_parameters(params: &Value) -> Result<(), String> {
    let fields = params
        .as_object()
        .ok_or_else(|| "parameters must be a JSON object".to_string())?;
    if let Some(field) = fields
        .keys()
        .find(|field| field.as_str() != "company_id" && field.as_str() != "task_id")
    {
        return Err(format!("unknown parameter: {field}"));
    }
    Ok(())
}

fn validate_response_binding(
    result: &QueryResultEnvelope,
    request_id: Uuid,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<(), String> {
    if result.request_id != request_id {
        return Err("response request_id does not match the issued query".into());
    }
    if result.company_id != company_id {
        return Err("response company_id does not match the issued query".into());
    }
    match &result.result {
        ControlQueryResult::OperatingContext(context) if context.work_id == work_id => Ok(()),
        ControlQueryResult::OperatingContext(_) => {
            Err("response work_id does not match the issued query".into())
        }
        _ => Err("response result type does not match get_operating_context".into()),
    }
}

#[async_trait::async_trait]
impl Tool for CompanyOperatingContextTool {
    fn name(&self) -> &str {
        TOOL_OPERATING_CONTEXT
    }

    fn description(&self) -> &str {
        "Read server-attested operating context and currently legal action offers for one Company OS task through company_os.control.v2. Use this before claiming lifecycle or external-settlement state. The server binds identity, authority versions, run identity, and offer expiry; this tool never accepts SQL, br commands, or principal credentials."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{
                    "type":"string",
                    "format":"uuid",
                    "description":"Company UUID (or set HSM_COMPANY_ID)."
                },
                "task_id":{
                    "type":"string",
                    "format":"uuid",
                    "description":"Company OS task UUID (or use the bound task scope)."
                }
            },
            "required":[],
            "additionalProperties":false
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        if let Err(error) = validate_scope_parameters(&params) {
            return ToolOutput::error(format!("company_operating_context: {error}"));
        }
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_operating_context: company_id required (param or HSM_COMPANY_ID)",
            );
        };
        let Some(task_id) = resolve_task_id(&params) else {
            return ToolOutput::error(
                "company_operating_context: task_id required (param or bound task scope)",
            );
        };
        let company_id = match Uuid::parse_str(&company_id) {
            Ok(value) => value,
            Err(_) => return ToolOutput::error("company_operating_context: invalid company_id"),
        };
        let task_id = match Uuid::parse_str(&task_id) {
            Ok(value) => value,
            Err(_) => return ToolOutput::error("company_operating_context: invalid task_id"),
        };
        let envelope = QueryEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            company_id,
            query: ControlQuery::GetOperatingContext { work_id: task_id },
        };
        let url = format!("{}/api/company/control/v2/query", company_api_base());
        let request = apply_company_bearer(
            self.client
                .post(url)
                .header("Content-Type", "application/json")
                .json(&envelope),
        );
        match request.send().await {
            Ok(response) => {
                let status = response.status();
                let text = response_text_limited(response, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_operating_context HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                let result: QueryResultEnvelope = match serde_json::from_str(&text) {
                    Ok(result) => result,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_operating_context returned invalid JSON: {error}"
                        ));
                    }
                };
                if let Err(error) = result.validate() {
                    return ToolOutput::error(format!(
                        "company_operating_context returned an invalid control.v2 result: {error:?}"
                    ));
                }
                if let Err(error) = validate_response_binding(
                    &result,
                    envelope.request_id,
                    envelope.company_id,
                    task_id,
                ) {
                    return ToolOutput::error(format!(
                        "company_operating_context returned a mismatched control.v2 result: {error}"
                    ));
                }
                match serde_json::to_string(&result) {
                    Ok(body) => ToolOutput::success(body).with_metadata(json!({
                        "schema":CONTROL_PROTOCOL_SCHEMA,
                        "company_id":company_id,
                        "task_id":task_id,
                        "request_id":result.request_id,
                    })),
                    Err(error) => ToolOutput::error(format!(
                        "company_operating_context could not serialize its typed result: {error}"
                    )),
                }
            }
            Err(error) => {
                ToolOutput::error(format!("company_operating_context request failed: {error}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_exposes_only_server_scoped_context_identifiers() {
        let tool = CompanyOperatingContextTool::new();
        assert_eq!(tool.name(), TOOL_OPERATING_CONTEXT);
        let schema = tool.parameters_schema();
        assert_eq!(schema["additionalProperties"], false);
        let properties = schema["properties"].as_object().unwrap();
        assert_eq!(properties.len(), 2);
        assert!(properties.contains_key("company_id"));
        assert!(properties.contains_key("task_id"));
        for forbidden in ["principal_token", "sql", "br_command", "offer_token"] {
            assert!(!properties.contains_key(forbidden));
        }
        assert!(tool.description().contains(CONTROL_PROTOCOL_SCHEMA));
    }

    #[tokio::test]
    async fn execution_rejects_unknown_fields_before_transport() {
        let tool = CompanyOperatingContextTool::new();
        for forbidden in ["principal_token", "sql", "br_command", "offer_token"] {
            let output = tool
                .execute(json!({
                    "company_id":Uuid::from_u128(1),
                    "task_id":Uuid::from_u128(2),
                    (forbidden):"must-not-be-accepted",
                }))
                .await;
            assert!(!output.success);
            assert!(output.error.unwrap().contains("unknown parameter"));
        }
    }

    #[test]
    fn response_binding_requires_exact_request_company_work_and_result_type() {
        use chrono::Utc;
        use company_os_api::control_plane::{
            AuthorityVersionVector, ExternalTransitionState, OperatingContext, ReadyWorkFrontier,
            WorkLifecycleState,
        };

        let request_id = Uuid::from_u128(1);
        let company_id = Uuid::from_u128(2);
        let work_id = Uuid::from_u128(3);
        let mut result = QueryResultEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id,
            company_id,
            versions: AuthorityVersionVector {
                authorities: vec![],
                evaluated_at: Utc::now(),
            },
            freshness: vec![],
            omissions: vec![],
            window: None,
            allowed_action_offers: vec![],
            result: ControlQueryResult::OperatingContext(OperatingContext {
                work_id,
                run_id: None,
                objective: "Bound context".into(),
                lifecycle: WorkLifecycleState::Available,
                external_transition: ExternalTransitionState::NotLinked,
                authority_map: vec![],
                context: vec![],
            }),
        };

        assert!(validate_response_binding(&result, request_id, company_id, work_id).is_ok());
        result.request_id = Uuid::from_u128(4);
        assert!(validate_response_binding(&result, request_id, company_id, work_id).is_err());
        result.request_id = request_id;
        result.company_id = Uuid::from_u128(5);
        assert!(validate_response_binding(&result, request_id, company_id, work_id).is_err());
        result.company_id = company_id;
        if let ControlQueryResult::OperatingContext(context) = &mut result.result {
            context.work_id = Uuid::from_u128(6);
        }
        assert!(validate_response_binding(&result, request_id, company_id, work_id).is_err());
        result.result = ControlQueryResult::ReadyWorkFrontier(ReadyWorkFrontier { items: vec![] });
        assert!(validate_response_binding(&result, request_id, company_id, work_id).is_err());
    }
}
