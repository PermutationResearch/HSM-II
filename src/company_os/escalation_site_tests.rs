//! One test per escalation-emitting site (bead
//! hsm-doctrine-escalation-envelope-66ki).
//!
//! Each test calls the SAME named seam the production path calls, so it
//! proves the shipped construction rather than a copy of it: the documented
//! source, reason code, evidence pointer, and requested authority for that
//! site, plus the registered schema on the serialized payload.

use company_os_core::escalation::ESCALATION_SCHEMA;
use uuid::Uuid;

/// Every site's payload must carry the registered schema string, or the
/// event-schema registry lint is the next thing to fail.
fn assert_registered_schema(payload: &serde_json::Value) {
    assert_eq!(payload["schema"], ESCALATION_SCHEMA);
    assert!(
        super::event_schema_registry::is_registered(ESCALATION_SCHEMA),
        "escalation schema must be in the registry"
    );
}

#[test]
fn agent_tool_receipts_site_emits_the_documented_envelope() {
    let company_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();

    // Below the threshold there is no envelope at all.
    assert!(
        super::agent_hooks::tool_failure_escalation(
            company_id,
            receipt_id,
            super::agent_hooks::TOOL_FAILURE_ESCALATION_THRESHOLD - 1
        )
        .is_none()
    );

    let envelope = super::agent_hooks::tool_failure_escalation(
        company_id,
        receipt_id,
        super::agent_hooks::TOOL_FAILURE_ESCALATION_THRESHOLD,
    )
    .expect("threshold streak escalates");
    let payload = envelope.to_json();
    assert_registered_schema(&payload);
    assert_eq!(payload["source"], "agent_tool_receipts");
    assert_eq!(payload["scope"], "company");
    assert_eq!(payload["scope_id"], company_id.to_string());
    assert_eq!(payload["reason"], "consecutive_failure_streak");
    assert_eq!(
        payload["streak"],
        serde_json::json!(super::agent_hooks::TOOL_FAILURE_ESCALATION_THRESHOLD)
    );
    assert_eq!(
        payload["threshold"],
        serde_json::json!(super::agent_hooks::TOOL_FAILURE_ESCALATION_THRESHOLD)
    );
    assert_eq!(payload["requested_authority"], "advise");
    assert_eq!(
        payload["evidence"],
        format!("governance_event:{receipt_id}")
    );
}

#[test]
fn beads_projection_site_emits_the_documented_envelope() {
    let company_id = Uuid::new_v4();
    let event_id = Uuid::new_v4();

    assert!(
        super::flywheel_selector::projection_failure_escalation(
            company_id,
            event_id,
            super::flywheel_selector::PROJECTION_CONSECUTIVE_FAILURE_ALARM - 1,
        )
        .is_none()
    );

    let envelope = super::flywheel_selector::projection_failure_escalation(
        company_id,
        event_id,
        super::flywheel_selector::PROJECTION_CONSECUTIVE_FAILURE_ALARM,
    )
    .expect("threshold streak escalates");
    let payload = envelope.to_json();
    assert_registered_schema(&payload);
    assert_eq!(payload["source"], "beads_projection_reconciliation");
    assert_eq!(payload["scope"], "company");
    assert_eq!(payload["scope_id"], company_id.to_string());
    assert_eq!(payload["reason"], "consecutive_failure_streak");
    assert_eq!(payload["streak"], serde_json::json!(5));
    assert_eq!(payload["threshold"], serde_json::json!(5));
    assert_eq!(payload["requested_authority"], "advise");
    assert_eq!(
        payload["evidence"],
        format!("projection_reconciliation_event:{event_id}")
    );
}

#[test]
fn task_sla_site_emits_the_documented_envelope() {
    let task_id = Uuid::new_v4();
    let envelope = super::http_ops::sla_escalation_envelope(task_id).expect("sla envelope builds");
    let payload = envelope.to_json();
    assert_registered_schema(&payload);
    assert_eq!(payload["source"], "task_sla");
    assert_eq!(payload["scope"], "task");
    assert_eq!(payload["scope_id"], task_id.to_string());
    assert_eq!(payload["reason"], "sla_deadline_elapsed");
    assert_eq!(payload["requested_authority"], "pause");
    assert_eq!(payload["evidence"], format!("task:{task_id}"));
    // An elapsed deadline is one fact, not a run of them: the constructor
    // refuses to attach a streak to a non-streak reason.
    assert!(payload.get("streak").is_none());
}

/// The three sites must remain distinguishable in aggregate: an operator
/// dashboard grouping by (source, reason) needs three distinct keys, not one
/// blurred bucket.
#[test]
fn the_three_sites_stay_distinguishable_in_aggregate() {
    let company_id = Uuid::new_v4();
    let payloads = [
        super::agent_hooks::tool_failure_escalation(company_id, Uuid::new_v4(), 4)
            .unwrap()
            .to_json(),
        super::flywheel_selector::projection_failure_escalation(company_id, Uuid::new_v4(), 6)
            .unwrap()
            .to_json(),
        super::http_ops::sla_escalation_envelope(Uuid::new_v4())
            .unwrap()
            .to_json(),
    ];
    let mut keys: Vec<String> = payloads
        .iter()
        .map(|p| format!("{}::{}", p["source"], p["reason"]))
        .collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 3, "each site must aggregate under its own key");
}
