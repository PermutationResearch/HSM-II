#[test]
fn memory_append_reports_quarantine_as_not_stored() {
    let (message, state) = memory_append_success_summary(
        202,
        r#"{"candidate_id":"7c1f5a52-0000-4000-8000-000000000001","memory_id":null,"evidence_state":"candidate"}"#,
    );
    assert_eq!(state, "candidate", "a 202 reply is a held candidate");
    assert!(
        message.starts_with("memory NOT stored"),
        "the model must not read a quarantined write as created: {message}"
    );
    assert!(
        message.contains("7c1f5a52-0000-4000-8000-000000000001"),
        "the candidate id lets a reviewer find the held write: {message}"
    );
    assert!(!message.contains("created"), "{message}");
}

#[test]
fn memory_append_reports_stored_entry_id() {
    let (message, state) = memory_append_success_summary(
        201,
        r#"{"entry":{"id":"0f3c2a10-0000-4000-8000-000000000002","title":"t"}}"#,
    );
    assert_eq!(state, "asserted");
    assert_eq!(
        message,
        "memory entry stored as 0f3c2a10-0000-4000-8000-000000000002 (201)"
    );
}

/// `company_memory_consolidate` validates its inputs before any request, so a
/// malformed call never reaches the API (and needs no network here).
#[tokio::test]
async fn memory_consolidate_rejects_malformed_calls_before_any_request() {
    let tool = CompanyMemoryConsolidateTool::new();
    assert_eq!(tool.name(), "company_memory_consolidate");
    let company_id = "00000000-0000-0000-0000-000000000001";
    let cases = [
        (
            json!({ "company_id": company_id, "title": "t", "body": "b" }),
            "candidate_id required",
        ),
        (
            json!({ "company_id": company_id, "candidate_id": "not-a-uuid", "title": "t", "body": "b" }),
            "must be a UUID",
        ),
        (
            json!({ "company_id": company_id, "candidate_id": company_id, "title": " ", "body": "b" }),
            "title and body required",
        ),
    ];
    for (params, expected) in cases {
        let out = tool.execute(params.clone()).await;
        assert!(!out.success, "accepted {params}");
        let message = out.error.unwrap_or_default();
        assert!(
            message.contains(expected),
            "{params}: expected `{expected}` in `{message}`"
        );
    }
    let schema = tool.parameters_schema();
    assert_eq!(schema["required"], json!(["candidate_id", "title", "body"]));
}
