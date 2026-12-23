use super::{accepted_recommendation, json, DecisionEvent, Uuid};

fn recommendation(receipt_id: Uuid) -> DecisionEvent {
    serde_json::from_value(json!({
        "kind":"recommendation_recorded",
        "body":{
            "option_key":"blue","rationale":"Memory evidence","confidence":0.9,
            "evidence_refs":[format!("governance:{receipt_id}")],
            "recommended_at":"2026-01-01T00:00:00Z",
            "model_provenance":{
                "provider":"codex","requested_model":"fixture","reported_model":null,
                "checkpoint":null,"provider_thread_id":"fixture-thread",
                "inference_receipt_id":receipt_id,"input_digest":format!("sha256:{}","a".repeat(64)),
                "output_digest":format!("sha256:{}","b".repeat(64))
            }
        }
    }))
    .unwrap()
}

fn confirmation(receipt_id: Uuid) -> DecisionEvent {
    serde_json::from_value(json!({
        "kind":"human_intervention_recorded",
        "body":{
            "kind":"confirm","selected_option_key":"blue","actor_ref":"operator",
            "rationale":"Follow this recommendation","reason_codes":["other"],
            "missing_context":[],"evidence_refs":[format!("governance:{receipt_id}")],
            "intervened_at":"2026-01-01T00:00:01Z"
        }
    }))
    .unwrap()
}

#[test]
fn equal_options_do_not_substitute_for_confirmation_of_the_exact_recommendation() {
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let resolution = serde_json::from_value(json!({
        "kind":"decision_resolved",
        "body":{
            "option_key":"blue","mode":"human","decided_by":"operator",
            "authority_ref":"fixture","decided_at":"2026-01-01T00:00:02Z"
        }
    }))
    .unwrap();
    let mut events = vec![
        recommendation(first),
        recommendation(second),
        confirmation(first),
        resolution,
    ];
    assert!(accepted_recommendation(&events, first).is_none());
    assert!(accepted_recommendation(&events, second).is_none());
    events[2] = confirmation(second);
    let accepted = accepted_recommendation(&events, second).expect("exact confirmation");
    assert_eq!(accepted.recommendation_sequence, 2);
    assert_eq!(accepted.resolution_sequence, 4);
}
