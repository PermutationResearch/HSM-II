use super::{json, ToolOutput, Value};

/// Only Company OS receipt fields belong on the operator stream. The raw successful
/// response stays in tool metadata for existing consumers.
pub(super) fn output(
    company_id: &str,
    tool_key: &str,
    http_status: u16,
    text: String,
) -> ToolOutput {
    let Ok(body) = serde_json::from_str::<Value>(&text) else {
        return ToolOutput::error(format!(
            "company_tool_call HTTP {http_status}: invalid response, outcome unknown"
        ));
    };
    let execution = &body["execution"];
    let executor = &body["executor_response"];
    let evidence = &executor["evidence"];
    let settlement = evidence["settlement_state"]
        .as_str()
        .or_else(|| execution["flow"]["governed_effect"]["state"].as_str());
    let is_success = (200..300).contains(&http_status);
    let approval = body["executed"] == false && body["approval_request_id"].is_string();
    let mut fields = json!({"tool_key":tool_key,"http_status":http_status});
    let (state, label, message, disposition) = if approval && matches!(http_status, 428 | 403) {
        fields["executed"] = json!(false);
        fields["code"] = body["code"].clone();
        fields["status"] = body["status"].clone();
        fields["approval_request_id"] = body["approval_request_id"].clone();
        if http_status == 428 && body["code"] == "external_effect_approval_required" {
            fields["approval_key"] = body["approval_key"].clone();
            (
                "approval_required",
                "Approval required",
                "A human must review the exact proposal. Nothing ran.",
                "approval_required",
            )
        } else {
            (
                "refused",
                "Approval refused",
                "The action was refused. Nothing ran.",
                "refused",
            )
        }
    } else if execution["id"].is_string() {
        fields["execution_id"] = execution["id"].clone();
        fields["settlement_state"] = json!(settlement);
        fields["provider_disposition"] = evidence["provider_disposition"].clone();
        fields["lineage"] = evidence["lineage"].clone();
        if http_status == 202 || settlement == Some("reconcile_required") {
            (
                "partial",
                "Confirmation pending",
                "Verify the provider outcome before retrying. Completion is unconfirmed.",
                "governed",
            )
        } else if is_success && execution["status"] == "success" && settlement == Some("committed")
        {
            (
                "succeeded",
                "Committed",
                "The execution receipt confirms the action.",
                "governed",
            )
        } else if is_success
            && execution["status"] == "cancelled"
            && execution["result"]["dry_run"] == true
        {
            (
                "succeeded",
                "Dry run",
                "Dry run recorded. Nothing ran.",
                "preview_only",
            )
        } else {
            (
                "failed",
                "Execution incomplete",
                "The tool did not confirm completion.",
                "governed",
            )
        }
    } else {
        return ToolOutput::error(format!(
            "company_tool_call failed HTTP {http_status}: {}",
            text.chars().take(600).collect::<String>()
        ));
    };

    let subject = if approval {
        "tool_call_approval"
    } else {
        "tool_execution"
    };
    let id = if approval {
        &fields["approval_request_id"]
    } else {
        &fields["execution_id"]
    };
    let envelope = json!({
        "schema":"hsm.company_os.result.v1", "kind":"tool_call",
        "outcome":{"state":state,"code":body["code"],"message":message},
        "presentation":{"title":tool_key,"status_label":label,"summary":message},
        "subject":{"company_id":company_id,"type":subject,"id":id,
            "task_id":executor["request"]["task_id"],"run_id":executor["request"]["run_id"]},
        "authority":{"source":"company_os","evidence_refs":[{"kind":subject,"id":id}]},
        "governance":{"disposition":disposition,"result_withheld":true},
        "data":fields
    });
    let summary = format!(
        "{label} for {tool_key} ({subject} {}). {message}",
        id.as_str().unwrap_or_default()
    );
    let output = if state == "succeeded" {
        ToolOutput::success(summary)
    } else {
        ToolOutput::error(summary)
    };
    if is_success {
        fields["body"] = Value::String(text);
    }
    fields["outcome"] = json!(state);
    output.with_data(envelope).with_metadata(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(status: u16, response: Value) -> ToolOutput {
        output("company", "dispatch", status, response.to_string())
    }

    #[test]
    fn catalog_proposal_survives_long_messages_without_an_execution_id() {
        let pending = receive(
            428,
            json!({
                "error":"x".repeat(800), "code":"external_effect_approval_required",
                "status":"approval_required", "approval_request_id":"proposal", "approval_key":"approval:v1:abc",
                "tool_key":"dispatch", "executed":false
            }),
        );
        assert!(!pending.success);
        let envelope = pending.data.unwrap();
        assert_eq!(envelope["schema"], "hsm.company_os.result.v1");
        assert_eq!(envelope["outcome"]["state"], "approval_required");
        assert_eq!(envelope["data"]["approval_request_id"], "proposal");
        assert_eq!(envelope["data"]["approval_key"], "approval:v1:abc");
        assert_eq!(envelope["data"]["executed"], false);
        assert!(envelope["data"]["execution_id"].is_null());
    }

    #[test]
    fn catalog_acceptance_requires_reconciliation_even_on_http_success() {
        let pending = receive(
            202,
            json!({
                "execution":{"id":"job","status":"error"},
                "executor_response":{"execution_id":"job","evidence":{
                    "settlement_state":"reconcile_required", "provider_disposition":"accepted"
                }}
            }),
        );
        assert!(!pending.success);
        assert_eq!(pending.metadata.unwrap()["execution_id"], "job");
        let envelope = pending.data.unwrap();
        assert_eq!(envelope["outcome"]["state"], "partial");
        assert_eq!(envelope["data"]["provider_disposition"], "accepted");
    }

    #[test]
    fn catalog_receipt_preserves_lineage_without_broadcasting_the_provider_payload() {
        let response = json!({
            "result":{"private":"private-provider-result"},
            "execution":{"id":"job","status":"success"},
            "executor_response":{"execution_id":"job","status":"success","evidence":{
                "settlement_state":"committed", "provider_disposition":"confirmed",
                "lineage":{"approval":{"approval_request_id":"proposal"},"evidence_digest":"digest"}
            }}
        });
        let committed = receive(201, response.clone());
        assert!(committed.success);
        assert_eq!(committed.metadata.unwrap()["body"], response.to_string());
        let envelope = committed.data.unwrap();
        assert_eq!(
            envelope["data"]["lineage"]["approval"]["approval_request_id"],
            "proposal"
        );
        assert_eq!(envelope["data"]["settlement_state"], "committed");
        assert!(!envelope.to_string().contains("private-provider-result"));
    }

    #[test]
    fn catalog_denied_proposal_records_a_refusal_without_a_dispatch() {
        let denied = receive(
            403,
            json!({
                "code":"external_effect_approval_rejected","status":"approval_rejected",
                "tool_key":"dispatch", "approval_request_id":"proposal", "executed":false
            }),
        );
        assert!(!denied.success);
        let envelope = denied.data.unwrap();
        assert_eq!(envelope["outcome"]["state"], "refused");
        assert_eq!(envelope["data"]["executed"], false);
        assert_eq!(envelope["data"]["status"], "approval_rejected");
    }

    #[test]
    fn catalog_rejected_provider_keeps_its_execution_receipt() {
        let rejected = receive(
            502,
            json!({
                "execution":{"id":"job","status":"error"},
                "executor_response":{"execution_id":"job","evidence":{
                    "settlement_state":"failed", "provider_disposition":"rejected"
                }}
            }),
        );
        assert!(!rejected.success);
        let envelope = rejected.data.unwrap();
        assert_eq!(envelope["outcome"]["state"], "failed");
        assert_eq!(envelope["data"]["execution_id"], "job");
    }
}
