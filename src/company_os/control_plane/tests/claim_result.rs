use super::*;
use crate::company_os::bead_outbox::OutboxOperation;
use company_os_api::control_plane::{AuthorityVersion, AuthorityVersionVector};

#[test]
fn refused_exact_claim_is_denied_not_reported_pending() {
    let company_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id,
        work_id,
        run_id: None,
        idempotency_key: "refused-claim".into(),
        offer_token: "opaque-refused-offer".into(),
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    let projection = Projection {
        versions: AuthorityVersionVector {
            authorities: vec![AuthorityVersion {
                role: FieldAuthorityRole::CompanyLedger,
                version: "sha256:company".into(),
            }],
            evaluated_at: Utc::now(),
        },
        freshness: Vec::new(),
        linked_beads: vec!["refused-bead".into()],
        run_id: None,
        lifecycle: WorkLifecycleState::Available,
        external_transition: ExternalTransitionState::LinkedAvailable,
    };
    let outcome = ClaimPreparationOutcome {
        operation: OutboxOperation {
            id: Uuid::new_v4(),
            company_id,
            bead_id: "refused-bead".into(),
            task_id: work_id,
            run_id: None,
            operation: "claim".into(),
            idempotency_key: "refused-claim".into(),
            request_hash: "a".repeat(64),
            status: "refused".into(),
            receipt_id: Uuid::new_v4(),
            created_by: "worker".into(),
            external_observation: Some(SqlxJson(json!({"classification":"refused"}))),
            resolution_hash: Some("b".repeat(64)),
        },
        created: false,
    };
    let result = claim_result(&command, &projection, &outcome).unwrap();
    result.validate().unwrap();
    assert_eq!(result.status, CommandStatus::Denied);
    assert_eq!(result.effect, EffectState::NoEffect);
}
