use super::*;

#[test]
fn a_task_deadline_is_optional_and_cannot_be_a_past_day() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-23T18:00:00Z")
        .expect("fixed time")
        .with_timezone(&chrono::Utc);
    let due = |value: &str| {
        stated_due_at(&json!({ "due_at": value }), now).map(|due| due.map(str::to_owned))
    };

    assert_eq!(stated_due_at(&json!({}), now), Ok(None));
    assert_eq!(due("  "), Ok(None));
    for stated in ["2026-12-23T09:00:00Z", "2027-01-15T17:00:00Z"] {
        assert_eq!(due(stated), Ok(Some(stated.to_string())));
    }
    let refusal = due("2026-05-22T17:00:00Z").expect_err("a past day is refused");
    assert!(refusal.contains("today is 2026-12-23"), "{refusal}");
}

#[test]
fn creating_a_task_does_not_demand_a_deadline() {
    let schema = CompanyCreateTaskTool::new().parameters_schema();
    assert_eq!(schema["required"], json!(["title", "priority"]));
}

#[tokio::test]
async fn a_past_deadline_stops_a_task_update_before_any_write() {
    let output = CompanyUpdateTaskTool::new()
        .execute(json!({
            "task_id": "22222222-2222-2222-2222-222222222222",
            "state": "done",
            "due_at": "2020-01-01T00:00:00Z"
        }))
        .await;
    assert!(!output.success);
    let error = output.error.unwrap_or_default();
    assert!(error.contains("is in the past"), "{error}");
}
