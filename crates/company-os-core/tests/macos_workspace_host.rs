//! Host contracts through public wire parsing and authenticated-scope validation.
use company_os_core::workspace_security::{MacosHostEventsV1, MacosWorkspaceScope};
use serde_json::{json, Value};
use uuid::Uuid;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn wire() -> Value {
    json!({"schema":"company_os.macos_workspace_host_events.v1",
        "scope":{"company_id":id(1),"workspace_id":id(2),"host_id":id(3)},
        "events":[{"event_id":id(4),"observed_at_ms":1000,
        "observation":{"kind":"collector_heartbeat"}}]})
}

#[test]
fn host_reports_are_bound_to_independently_authenticated_scope() {
    let batch: MacosHostEventsV1 = serde_json::from_value(wire()).unwrap();
    assert!(batch.validate_authenticated(batch.scope(), 1000).is_ok());
    for key in ["company_id", "workspace_id", "host_id"] {
        let mut other = wire()["scope"].clone();
        other[key] = json!(id(9));
        let scope: MacosWorkspaceScope = serde_json::from_value(other).unwrap();
        assert!(
            batch.validate_authenticated(&scope, 1000).is_err(),
            "cross-{key} report accepted"
        );
    }
}

#[test]
fn host_reports_reject_future_observation_time() {
    let batch: MacosHostEventsV1 = serde_json::from_value(wire()).unwrap();
    assert!(
        batch.validate_authenticated(batch.scope(), 999).is_err(),
        "future report accepted"
    );
    assert!(
        batch.validate_authenticated(batch.scope(), 0).is_err(),
        "zero receipt time accepted"
    );
}

#[test]
fn host_report_parser_bounds_events_and_rejects_duplicate_ids() {
    let event = wire()["events"][0].clone();
    for count in [0, 2, 33] {
        let mut value = wire();
        value["events"] = json!(vec![event.clone(); count]);
        assert!(
            serde_json::from_value::<MacosHostEventsV1>(value).is_err(),
            "invalid count or duplicate identity accepted: {count}"
        );
    }
    let mut value = wire();
    value["events"] = Value::Array(
        (1..=32)
            .map(|n| {
                let mut item = event.clone();
                item["event_id"] = json!(id(100 + n));
                item
            })
            .collect(),
    );
    assert!(serde_json::from_value::<MacosHostEventsV1>(value).is_ok());
}

#[test]
fn host_reports_cannot_claim_server_receipts_or_include_freeform_data() {
    for observation in [
        json!({"kind":"server_diagnostic","receipt":{}}),
        json!({"kind":"collector_heartbeat","command":"secret"}),
        json!({"kind":"observation_gap","reason":"arbitrary diagnostic text"}),
        json!({"kind":"policy_cached","revision_id":id(5),"policy_sha256":"bad"}),
    ] {
        let mut value = wire();
        value["events"][0]["observation"] = observation;
        assert!(
            serde_json::from_value::<MacosHostEventsV1>(value).is_err(),
            "unsupported host observation accepted"
        );
    }
    let mut value = wire();
    value["events"][0]["observed_at_ms"] = json!(0);
    assert!(serde_json::from_value::<MacosHostEventsV1>(value).is_err());
}
