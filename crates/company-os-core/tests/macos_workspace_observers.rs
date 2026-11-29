//! Observer public wire contracts and source freshness assessment.
use company_os_core::workspace_security::{
    assess_macos_observer_status, MacosHostEventsV1, MacosObserverEventsV1, MacosObserverState,
    MacosObserverStatus, MacosWorkspaceScope,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}
fn digest() -> String {
    format!("sha256:{}", "a".repeat(64))
}
fn process() -> Value {
    json!({"kind":"owned_process_lifecycle","observer_id":id(5),
        "process_instance_id":id(6),"role":"workspace_leader","phase":"spawned",
        "pid":123,"spawned_executable_sha256":digest(),"exit_code":null})
}
fn proxy() -> Value {
    json!({"kind":"proxy_decision","observer_id":id(5),"proxy_instance_id":id(7),
        "source_event_sha256":digest(),"destination_host":"example.com","destination_port":443,
        "outcome":"connect_completed","http_status":200,"request_bytes":0,"reply_bytes":123})
}
fn status() -> Value {
    json!({"kind":"observer_status","observer_id":id(5),"source":"owned_process_lifecycle",
        "state":"observing","reason":null})
}
fn wire(observation: Value) -> Value {
    json!({"schema":"company_os.macos_workspace_host_observer_events.v1",
        "scope":{"company_id":id(1),"workspace_id":id(2),"host_id":id(3)},
        "events":[{"event_id":id(4),"observed_at_ms":1000,"observation":observation}]})
}
fn accepted(value: Value) -> bool {
    serde_json::from_value::<MacosObserverEventsV1>(value).is_ok()
}

#[test]
fn owned_observer_metadata_roundtrips_without_expanding_legacy_v1() {
    for observation in [process(), proxy(), status()] {
        let value = wire(observation);
        let batch: MacosObserverEventsV1 = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&batch).unwrap(), value);
        let mut old = value;
        old["schema"] = json!("company_os.macos_workspace_host_events.v1");
        assert!(
            serde_json::from_value::<MacosHostEventsV1>(old).is_err(),
            "observer leaked into v1"
        );
    }
}

#[test]
fn observer_contract_refuses_private_payloads_and_missing_nullable_fields() {
    for observation in [process(), proxy(), status()] {
        for key in [
            "command",
            "argv",
            "environment",
            "cwd",
            "path",
            "username",
            "credential",
            "url",
            "headers",
            "body",
        ] {
            let mut item = observation.clone();
            item[key] = json!("must not be accepted");
            assert!(!accepted(wire(item)), "accepted prohibited field {key}");
        }
    }
    for (observation, key) in [
        (process(), "exit_code"),
        (proxy(), "destination_host"),
        (proxy(), "destination_port"),
        (status(), "reason"),
    ] {
        let mut item = observation;
        item.as_object_mut().unwrap().remove(key);
        assert!(
            !accepted(wire(item)),
            "missing nullable field {key} accepted"
        );
    }
}

#[test]
fn observer_contract_rejects_invalid_process_status_and_proxy_metadata() {
    for (original, key, invalid) in [
        (process(), "pid", json!(0)),
        (process(), "pid", json!(2147483648u64)),
        (process(), "exit_code", json!(0)),
        (process(), "phase", json!("forked")),
        (process(), "spawned_executable_sha256", json!("bad")),
        (
            proxy(),
            "destination_host",
            json!("https://example.com/private"),
        ),
        (proxy(), "destination_port", json!(0)),
        (proxy(), "destination_port", Value::Null),
        (proxy(), "http_status", json!(403)),
        (proxy(), "request_bytes", json!(9007199254740992u64)),
        (proxy(), "reply_bytes", json!(-1)),
        (status(), "reason", json!("source_missing")),
        (status(), "state", json!("healthy")),
        (status(), "observer_id", json!(id(0))),
    ] {
        let mut item = original;
        item[key] = invalid;
        assert!(!accepted(wire(item)), "invalid observer {key} accepted");
    }
    let mut item = process();
    item["phase"] = json!("exited");
    assert!(
        !accepted(wire(item.clone())),
        "exit without result accepted"
    );
    item["exit_code"] = json!(-15);
    assert!(accepted(wire(item.clone())));
    item["exit_code"] = json!(-256);
    assert!(!accepted(wire(item)));
    let mut item = status();
    item["state"] = json!("unavailable");
    assert!(!accepted(wire(item.clone())));
    item["reason"] = json!("source_truncated");
    assert!(accepted(wire(item)));
    let mut item = proxy();
    item["destination_host"] = Value::Null;
    item["destination_port"] = Value::Null;
    assert!(
        accepted(wire(item)),
        "redacted unrepresentable target rejected"
    );
}

#[test]
fn observer_batch_is_bounded_and_authenticated_without_future_coverage() {
    let value = wire(status());
    let batch: MacosObserverEventsV1 = serde_json::from_value(value.clone()).unwrap();
    assert!(batch.validate_authenticated(batch.scope(), 1000).is_ok());
    assert!(batch.validate_authenticated(batch.scope(), 0).is_err());
    for key in ["company_id", "workspace_id", "host_id"] {
        let mut scope = value["scope"].clone();
        scope[key] = json!(id(9));
        let scope: MacosWorkspaceScope = serde_json::from_value(scope).unwrap();
        assert!(
            batch.validate_authenticated(&scope, 1000).is_err(),
            "accepted cross-{key}"
        );
    }
    for count in [0, 2, 33] {
        let mut item = value.clone();
        item["events"] = json!(vec![value["events"][0].clone(); count]);
        assert!(!accepted(item), "invalid count/duplicate {count} accepted");
    }
    for timestamp in [0, 9007199254740992u64] {
        let mut item = value.clone();
        item["events"][0]["observed_at_ms"] = json!(timestamp);
        assert!(!accepted(item));
    }
    let mut item = value;
    item["events"][0]["observed_at_ms"] = json!(16000);
    let batch: MacosObserverEventsV1 = serde_json::from_value(item).unwrap();
    assert!(batch.validate_authenticated(batch.scope(), 1000).is_ok());
    assert!(batch.validate_authenticated(batch.scope(), 999).is_err());
}

#[test]
fn observer_coverage_requires_both_clocks_and_an_active_credential() {
    use MacosObserverState::{Observing, Stopped, Unavailable};
    use MacosObserverStatus::{CredentialInactive, Reported, Stale};
    assert_eq!(
        assess_macos_observer_status(Observing, true, 1000, 1000, 16000),
        Reported
    );
    for (observed, received, now) in [
        (999, 1000, 16000),
        (1000, 999, 16000),
        (16001, 1000, 16000),
        (1000, 16001, 16000),
        (0, 1000, 1000),
    ] {
        assert_eq!(
            assess_macos_observer_status(Observing, true, observed, received, now),
            Stale,
            "clocks {observed}/{received}/{now}"
        );
    }
    assert_eq!(
        assess_macos_observer_status(Stopped, true, 1, 1, 16001),
        MacosObserverStatus::Stopped
    );
    assert_eq!(
        assess_macos_observer_status(Unavailable, true, 1, 1, 16001),
        MacosObserverStatus::Unavailable
    );
    for state in [Observing, Stopped, Unavailable] {
        assert_eq!(
            assess_macos_observer_status(state, false, 1000, 1000, 1000),
            CredentialInactive
        );
    }
}
