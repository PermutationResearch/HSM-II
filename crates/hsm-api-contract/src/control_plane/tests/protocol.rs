use super::super::*;
use super::common::*;
use uuid::Uuid;

#[test]
fn every_query_result_has_a_typed_round_trip() {
    for result in query_results() {
        let envelope = QueryResultEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            versions: versions(),
            freshness: vec![ProjectionFreshness {
                source: ProvenanceSource::CompanyLedger,
                observed_at: timestamp(),
                stale: false,
            }],
            omissions: vec![],
            window: Some(ResultWindow {
                completeness: ResultCompleteness::Complete,
                next_cursor: None,
            }),
            allowed_action_offers: vec![action_offer()],
            result,
        };
        let json = serde_json::to_value(&envelope).unwrap();
        let decoded: QueryResultEnvelope = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, envelope);
        assert!(decoded.validate().is_ok());
    }
}

#[test]
fn linked_work_cannot_be_active_before_external_claim_settles() {
    let value = result(
        CommandStatus::Pending,
        WorkLifecycleState::Active,
        ExternalTransitionState::ClaimPending,
    );
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::ActiveBeforeExternalClaimSettled)
    );
}

#[test]
fn linked_work_cannot_complete_before_external_close_settles() {
    let value = result(
        CommandStatus::Pending,
        WorkLifecycleState::Completed,
        ExternalTransitionState::ClosePending,
    );
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::CompletedBeforeExternalCloseSettled)
    );
}

#[test]
fn pending_external_transition_cannot_be_reported_applied() {
    let value = result(
        CommandStatus::Applied,
        WorkLifecycleState::ClaimPending,
        ExternalTransitionState::ClaimPending,
    );
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::AppliedBeforeExternalSettlement)
    );
}

#[test]
fn applied_without_receipt_is_rejected() {
    let mut value = result(
        CommandStatus::Applied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    value.receipt_id = None;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::AppliedWithoutReceipt)
    );
}

#[test]
fn applied_with_pending_effect_is_rejected() {
    let mut value = result(
        CommandStatus::Applied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    value.effect = EffectState::Pending;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::EffectStateMismatch)
    );
}

#[test]
fn pending_without_operation_is_rejected() {
    let mut value = result(
        CommandStatus::Pending,
        WorkLifecycleState::ClaimPending,
        ExternalTransitionState::ClaimPending,
    );
    value.operation_id = None;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::OperationIdRequired)
    );
}

#[test]
fn reconciliation_without_operation_is_rejected() {
    let mut value = result(
        CommandStatus::ReconciliationRequired,
        WorkLifecycleState::ReconciliationRequired,
        ExternalTransitionState::NotLinked,
    );
    value.operation_id = None;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::OperationIdRequired)
    );
}

#[test]
fn reconciliation_with_pending_effect_is_rejected() {
    let mut value = result(
        CommandStatus::ReconciliationRequired,
        WorkLifecycleState::ReconciliationRequired,
        ExternalTransitionState::NotLinked,
    );
    value.effect = EffectState::Pending;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::EffectStateMismatch)
    );
}

#[test]
fn denied_without_reason_is_rejected() {
    let value = result(
        CommandStatus::Denied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    assert_eq!(value.validate(), Err(ControlProtocolError::ReasonRequired));
}

#[test]
fn failed_without_reason_is_rejected() {
    let value = result(
        CommandStatus::Failed,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    assert_eq!(value.validate(), Err(ControlProtocolError::ReasonRequired));
}

#[test]
fn settled_external_transition_allows_active_and_completed_states() {
    assert!(result(
        CommandStatus::Applied,
        WorkLifecycleState::Active,
        ExternalTransitionState::ClaimSettled,
    )
    .validate()
    .is_ok());
    assert!(result(
        CommandStatus::Applied,
        WorkLifecycleState::Completed,
        ExternalTransitionState::Settled,
    )
    .validate()
    .is_ok());
}

#[test]
fn command_wire_shape_is_versioned_and_semantic() {
    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        work_id: Uuid::from_u128(3),
        run_id: None,
        idempotency_key: "claim-3-at-v7".into(),
        offer_token: "offer:opaque:claim-3".into(),
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    let json = serde_json::to_value(&command).unwrap();
    assert_eq!(json["schema"], CONTROL_PROTOCOL_SCHEMA);
    assert_eq!(json["schema"], "company_os.control.v2");
    assert_eq!(json["command"]["operation"], "claim_work");
    assert!(json.get("expected").is_none());
    assert!(json.get("actor_ref").is_none());
    assert!(json.get("on_behalf_of").is_none());
    assert!(json.get("sql").is_none());
    assert!(json.get("beads_command").is_none());
    assert_eq!(
        serde_json::from_value::<CommandEnvelope>(json).unwrap(),
        command
    );
}

#[test]
fn query_wire_shape_excludes_client_asserted_identity() {
    let query = QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        query: ControlQuery::GetOperationStatus {
            operation_id: Uuid::from_u128(5),
        },
    };
    let json = serde_json::to_value(&query).unwrap();
    assert!(json.get("actor_ref").is_none());
    assert!(json.get("on_behalf_of").is_none());
    assert_eq!(
        serde_json::from_value::<QueryEnvelope>(json).unwrap(),
        query
    );

    let injected = serde_json::json!({
        "schema": CONTROL_PROTOCOL_SCHEMA,
        "request_id": Uuid::from_u128(1),
        "company_id": Uuid::from_u128(2),
        "actor_ref": "model-asserted",
        "query": {
            "operation": "get_operation_status",
            "operation_id": Uuid::from_u128(5)
        }
    });
    assert!(serde_json::from_value::<QueryEnvelope>(injected).is_err());
}

#[test]
fn offer_binding_fields_round_trip() {
    let offer = action_offer();
    let json = serde_json::to_value(&offer).unwrap();
    assert_eq!(json["offer_token"], "offer:opaque:claim-3");
    assert_eq!(
        json["binding"]["company_id"],
        Uuid::from_u128(2).to_string()
    );
    assert_eq!(json["binding"]["work_id"], Uuid::from_u128(3).to_string());
    assert_eq!(json["binding"]["run_id"], Uuid::from_u128(4).to_string());
    assert_eq!(
        json["binding"]["operation_id"],
        Uuid::from_u128(5).to_string()
    );
    assert_eq!(json["binding"]["operation"], "claim_work");
    assert_eq!(serde_json::from_value::<ActionOffer>(json).unwrap(), offer);
}

#[test]
fn untrusted_context_cannot_claim_instruction_authority() {
    let mut bad = provenance();
    bad.trust = ContentTrust::Untrusted;
    bad.instruction_authority = InstructionAuthority::CompanyPolicy;
    assert_eq!(
        bad.validate(),
        Err(ControlProtocolError::UntrustedInstructionAuthority)
    );
}

#[test]
fn v1_schema_is_rejected_by_request_validation() {
    let query = QueryEnvelope {
        schema: "company_os.control.v1".into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        query: ControlQuery::GetReadyWork { limit: 1 },
    };
    assert_eq!(query.validate(), Err(ControlProtocolError::SchemaMismatch));
}

#[test]
fn authority_versions_require_company_ledger_nonempty_unique_entries() {
    let missing_company = AuthorityVersionVector {
        authorities: vec![AuthorityVersion {
            role: FieldAuthorityRole::PolicyAuthority,
            version: "policy-v1".into(),
        }],
        evaluated_at: timestamp(),
    };
    assert_eq!(
        missing_company.validate(),
        Err(ControlProtocolError::CompanyLedgerVersionRequired)
    );

    let mut empty = versions();
    empty.authorities[0].version = "  ".into();
    assert_eq!(
        empty.validate(),
        Err(ControlProtocolError::EmptyAuthorityVersion)
    );

    let mut duplicate = versions();
    duplicate.authorities.push(AuthorityVersion {
        role: FieldAuthorityRole::CompanyLedger,
        version: "8".into(),
    });
    assert_eq!(
        duplicate.validate(),
        Err(ControlProtocolError::DuplicateAuthorityRole)
    );
}

#[test]
fn action_offers_reject_empty_tokens_query_operations_and_input_mismatches() {
    let mut offer = action_offer();
    offer.offer_token = "  ".into();
    assert_eq!(offer.validate(), Err(ControlProtocolError::EmptyOfferToken));

    let mut offer = action_offer();
    offer.binding.operation = ControlOperation::GetReadyWork;
    assert_eq!(
        offer.validate(),
        Err(ControlProtocolError::OfferOperationNotCommand)
    );

    let mut offer = action_offer();
    offer.input = ActionInputContract::WorkUpdate;
    assert_eq!(
        offer.validate(),
        Err(ControlProtocolError::OfferInputMismatch)
    );
}

#[test]
fn every_command_operation_has_exactly_typed_offer_input() {
    let capability_input = || ActionInputContract::CapabilityArguments {
        capability_id: "company.notify".into(),
        input: CapabilityInputContract {
            json_schema: serde_json::json!({"type": "object"}),
        },
    };
    let cases = [
        (
            ControlOperation::ProposeWorkGraph,
            ActionInputContract::WorkGraphProposal,
        ),
        (ControlOperation::ClaimWork, ActionInputContract::NoInput),
        (
            ControlOperation::UpdateWork,
            ActionInputContract::WorkUpdate,
        ),
        (ControlOperation::InvokeCapability, capability_input()),
        (
            ControlOperation::CheckpointWork,
            ActionInputContract::Checkpoint,
        ),
        (
            ControlOperation::RecordEvidence,
            ActionInputContract::EvidenceRecord,
        ),
        (
            ControlOperation::Remember,
            ActionInputContract::MemoryRecord,
        ),
        (
            ControlOperation::RequestHuman,
            ActionInputContract::HumanRequest,
        ),
        (
            ControlOperation::RecoverOrReconcile,
            ActionInputContract::Reconciliation,
        ),
        (
            ControlOperation::SettleWork,
            ActionInputContract::Settlement,
        ),
    ];
    for (operation, input) in cases {
        let mut offer = action_offer();
        offer.binding.operation = operation;
        offer.input = input;
        assert!(offer.validate().is_ok());
    }
}

#[test]
fn version_validation_propagates_through_offers_and_results() {
    let invalid = AuthorityVersionVector {
        authorities: vec![AuthorityVersion {
            role: FieldAuthorityRole::PolicyAuthority,
            version: "policy-v1".into(),
        }],
        evaluated_at: timestamp(),
    };

    let mut offer = action_offer();
    offer.expected = invalid.clone();
    assert_eq!(
        offer.validate(),
        Err(ControlProtocolError::CompanyLedgerVersionRequired)
    );

    let mut query_result = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        versions: invalid.clone(),
        freshness: vec![],
        omissions: vec![],
        window: None,
        allowed_action_offers: vec![],
        result: query_results().remove(0),
    };
    assert_eq!(
        query_result.validate(),
        Err(ControlProtocolError::CompanyLedgerVersionRequired)
    );

    let mut command_result = result(
        CommandStatus::Applied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    command_result.versions = invalid;
    assert_eq!(
        command_result.validate(),
        Err(ControlProtocolError::CompanyLedgerVersionRequired)
    );

    query_result.versions = versions();
    assert!(query_result.validate().is_ok());
}

#[test]
fn query_results_reject_offer_snapshot_and_scope_mismatches() {
    let context = query_results().remove(0);
    let mut envelope = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        versions: versions(),
        freshness: vec![],
        omissions: vec![],
        window: None,
        allowed_action_offers: vec![action_offer()],
        result: context,
    };

    envelope.allowed_action_offers[0].binding.company_id = Uuid::from_u128(99);
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferCompanyMismatch)
    );

    envelope.allowed_action_offers[0] = action_offer();
    envelope.allowed_action_offers[0].expected.authorities[0].version = "8".into();
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferVersionMismatch)
    );

    envelope.allowed_action_offers[0] = action_offer();
    envelope.allowed_action_offers[0].binding.work_id = Uuid::from_u128(99);
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferWorkMismatch)
    );

    envelope.allowed_action_offers[0] = action_offer();
    envelope.allowed_action_offers[0].binding.run_id = Some(Uuid::from_u128(99));
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferRunMismatch)
    );
}

#[test]
fn every_query_result_variant_enforces_offer_work_and_run_scope() {
    for result in query_results() {
        let mut envelope = QueryResultEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            versions: versions(),
            freshness: vec![],
            omissions: vec![],
            window: None,
            allowed_action_offers: vec![action_offer()],
            result,
        };
        envelope.allowed_action_offers[0].binding.work_id = Uuid::from_u128(99);
        assert_eq!(
            envelope.validate(),
            Err(ControlProtocolError::OfferWorkMismatch)
        );

        envelope.allowed_action_offers[0] = action_offer();
        envelope.allowed_action_offers[0].binding.run_id = Some(Uuid::from_u128(99));
        assert_eq!(
            envelope.validate(),
            Err(ControlProtocolError::OfferRunMismatch)
        );
    }
}

#[test]
fn frontier_and_operation_status_enforce_variant_specific_offer_bindings() {
    let mut results = query_results();
    let frontier = results.remove(1);
    let mut envelope = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        versions: versions(),
        freshness: vec![],
        omissions: vec![],
        window: None,
        allowed_action_offers: vec![action_offer()],
        result: frontier,
    };
    envelope.allowed_action_offers[0].binding.work_id = Uuid::from_u128(99);
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferWorkMismatch)
    );

    let status = query_results().pop().unwrap();
    envelope.result = status;
    envelope.allowed_action_offers[0] = action_offer();
    envelope.allowed_action_offers[0].binding.operation_id = Some(Uuid::from_u128(99));
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferOperationIdMismatch)
    );
}

#[test]
fn provenance_lattice_blocks_external_model_and_principal_escalation() {
    let cases = [
        ContextProvenance {
            source: ProvenanceSource::ExternalContent,
            trust: ContentTrust::ServerAttested,
            instruction_authority: InstructionAuthority::CompanyPolicy,
            ..provenance()
        },
        ContextProvenance {
            source: ProvenanceSource::ModelGenerated,
            trust: ContentTrust::ServerAttested,
            instruction_authority: InstructionAuthority::AuthenticatedPrincipal,
            ..provenance()
        },
        ContextProvenance {
            source: ProvenanceSource::AdvisoryAnalytics,
            trust: ContentTrust::ServerAttested,
            instruction_authority: InstructionAuthority::CompanyPolicy,
            ..provenance()
        },
        ContextProvenance {
            source: ProvenanceSource::AuthenticatedPrincipal,
            trust: ContentTrust::ServerAttested,
            instruction_authority: InstructionAuthority::AuthenticatedPrincipal,
            ..provenance()
        },
    ];
    for value in cases {
        assert_eq!(
            value.validate(),
            Err(ControlProtocolError::InvalidInstructionAuthority)
        );
    }

    let valid = ContextProvenance {
        source: ProvenanceSource::AuthenticatedPrincipal,
        trust: ContentTrust::AuthenticatedPrincipal,
        instruction_authority: InstructionAuthority::AuthenticatedPrincipal,
        ..provenance()
    };
    assert!(valid.validate().is_ok());
}
#[test]
fn claim_command_round_trips_optional_selection_provenance() {
    let selection = Uuid::new_v4();
    let guided = serde_json::json!({"operation": "claim_work", "selection_decision_id": selection});
    let direct = serde_json::json!({"operation": "claim_work"});
    for wire in [guided, direct] {
        let claim: ControlCommand = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(claim).unwrap(), wire);
    }
}
