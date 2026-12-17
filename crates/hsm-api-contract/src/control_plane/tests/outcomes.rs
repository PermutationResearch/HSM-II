use super::super::*;
use super::common::*;
use uuid::Uuid;

#[test]
fn non_terminal_effects_reject_outcome_reasons() {
    for status in [
        CommandStatus::Applied,
        CommandStatus::Pending,
        CommandStatus::ReconciliationRequired,
    ] {
        let mut value = result(
            status,
            WorkLifecycleState::Available,
            ExternalTransitionState::NotLinked,
        );
        value.reason = Some(denial_reason());
        assert_eq!(
            value.validate(),
            Err(ControlProtocolError::UnexpectedReason)
        );
    }
}

#[test]
fn denial_and_failure_reasons_are_exclusive_to_matching_effects() {
    let mut denied = result(
        CommandStatus::Denied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    denied.reason = Some(failure_reason());
    assert_eq!(
        denied.validate(),
        Err(ControlProtocolError::ReasonTypeMismatch)
    );

    let mut failed = result(
        CommandStatus::Failed,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    failed.reason = Some(denial_reason());
    assert_eq!(
        failed.validate(),
        Err(ControlProtocolError::ReasonTypeMismatch)
    );
}

#[test]
fn operation_status_enforces_reason_exclusivity() {
    let ControlQueryResult::OperationStatus(mut status) = query_results().pop().unwrap() else {
        panic!("last fixture must be operation status");
    };
    status.reason = Some(denial_reason());
    assert_eq!(
        status.validate(),
        Err(ControlProtocolError::UnexpectedReason)
    );

    status.effect = EffectState::Failed;
    assert_eq!(
        status.validate(),
        Err(ControlProtocolError::ReasonTypeMismatch)
    );
    status.reason = Some(failure_reason());
    assert!(status.validate().is_ok());
}

#[test]
fn pending_status_is_generic_on_the_wire() {
    let value = result(
        CommandStatus::Pending,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    let json = serde_json::to_value(value).unwrap();
    assert_eq!(json["status"], "pending");
}

#[test]
fn query_request_validation_bounds_ready_limit_and_context_budget() {
    let ready = |limit| QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        query: ControlQuery::GetReadyWork { limit },
    };
    assert!(ready(1).validate().is_ok());
    assert_eq!(
        ready(0).validate(),
        Err(ControlProtocolError::ReadyWorkLimitOutOfRange)
    );
    assert_eq!(
        ready(MAX_READY_WORK_LIMIT + 1).validate(),
        Err(ControlProtocolError::ReadyWorkLimitOutOfRange)
    );

    let retrieve = |token_budget| QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        query: ControlQuery::RetrieveContext {
            work_id: Uuid::from_u128(3),
            query: "bounded context".into(),
            token_budget,
        },
    };
    assert!(retrieve(1).validate().is_ok());
    assert_eq!(
        retrieve(0).validate(),
        Err(ControlProtocolError::ContextTokenBudgetOutOfRange)
    );
    assert_eq!(
        retrieve(MAX_CONTEXT_TOKEN_BUDGET + 1).validate(),
        Err(ControlProtocolError::ContextTokenBudgetOutOfRange)
    );
}

#[test]
fn command_request_validation_bounds_nonempty_idempotency_and_offer_tokens() {
    let mut command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        work_id: Uuid::from_u128(3),
        run_id: None,
        idempotency_key: "claim-3".into(),
        offer_token: "offer:opaque:claim-3".into(),
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    assert!(command.validate().is_ok());
    command.idempotency_key = "  ".into();
    assert_eq!(
        command.validate(),
        Err(ControlProtocolError::InvalidIdempotencyKey)
    );
    command.idempotency_key = "claim-3".into();
    command.idempotency_key = "x".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1);
    assert_eq!(
        command.validate(),
        Err(ControlProtocolError::InvalidIdempotencyKey)
    );
    command.idempotency_key = "claim-3".into();
    command.offer_token = " ".into();
    assert_eq!(
        command.validate(),
        Err(ControlProtocolError::EmptyOfferToken)
    );
    command.offer_token = "x".repeat(MAX_OFFER_TOKEN_BYTES + 1);
    assert_eq!(
        command.validate(),
        Err(ControlProtocolError::OfferTokenTooLong)
    );
}

#[test]
fn offer_run_scope_requires_exact_option_equality() {
    let mut envelope = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        versions: versions(),
        freshness: vec![],
        omissions: vec![],
        window: None,
        allowed_action_offers: vec![action_offer()],
        result: query_results().remove(0),
    };

    match &mut envelope.result {
        ControlQueryResult::OperatingContext(context) => context.run_id = None,
        _ => panic!("fixture must be operating context"),
    }
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferRunMismatch)
    );

    match &mut envelope.result {
        ControlQueryResult::OperatingContext(context) => {
            context.run_id = Some(Uuid::from_u128(4));
        }
        _ => panic!("fixture must be operating context"),
    }
    envelope.allowed_action_offers[0].binding.run_id = None;
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::OfferRunMismatch)
    );
}

#[test]
fn polled_applied_effect_rejects_unsettled_external_transition() {
    for external_transition in [
        ExternalTransitionState::LinkedAvailable,
        ExternalTransitionState::ClaimPending,
        ExternalTransitionState::ClosePending,
        ExternalTransitionState::ReconciliationRequired,
    ] {
        let ControlQueryResult::OperationStatus(mut status) = query_results().pop().unwrap() else {
            panic!("fixture must be operation status");
        };
        status.effect = EffectState::Applied;
        status.receipt_id = Some(Uuid::from_u128(6));
        status.external_transition = external_transition;
        assert_eq!(
            status.validate(),
            Err(ControlProtocolError::AppliedBeforeExternalSettlement)
        );
    }
}

#[test]
fn linked_but_unclaimed_work_is_explicit_and_cannot_be_active() {
    let available = result(
        CommandStatus::Pending,
        WorkLifecycleState::Available,
        ExternalTransitionState::LinkedAvailable,
    );
    assert!(available.validate().is_ok());

    let active = result(
        CommandStatus::Pending,
        WorkLifecycleState::Active,
        ExternalTransitionState::LinkedAvailable,
    );
    assert_eq!(
        active.validate(),
        Err(ControlProtocolError::ActiveBeforeExternalClaimSettled)
    );
}

#[test]
fn command_result_rejects_cross_scope_next_action_offers() {
    let mut value = result(
        CommandStatus::Applied,
        WorkLifecycleState::Available,
        ExternalTransitionState::NotLinked,
    );
    value.allowed_next_actions = vec![action_offer()];
    assert!(value.validate().is_ok());

    value.allowed_next_actions[0].binding.company_id = Uuid::from_u128(99);
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::OfferCompanyMismatch)
    );
    value.allowed_next_actions[0] = action_offer();
    value.allowed_next_actions[0].binding.work_id = Uuid::from_u128(99);
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::OfferWorkMismatch)
    );
    value.allowed_next_actions[0] = action_offer();
    value.allowed_next_actions[0].binding.run_id = None;
    assert_eq!(
        value.validate(),
        Err(ControlProtocolError::OfferRunMismatch)
    );
}

#[test]
fn result_authority_maps_require_versions_and_vector_order_is_semantic() {
    let mut envelope = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        versions: versions(),
        freshness: vec![],
        omissions: vec![],
        window: None,
        allowed_action_offers: vec![],
        result: query_results().remove(0),
    };
    let ControlQueryResult::OperatingContext(context) = &mut envelope.result else {
        panic!("fixture must be operating context");
    };
    context.authority_map.push(FieldAuthority {
        field: "policy".into(),
        role: FieldAuthorityRole::PolicyAuthority,
    });
    assert_eq!(
        envelope.validate(),
        Err(ControlProtocolError::MissingAuthorityVersion)
    );

    envelope.versions = multi_versions();
    let mut reordered = multi_versions();
    reordered.authorities.reverse();
    let mut offer = action_offer();
    offer.expected = reordered;
    envelope.allowed_action_offers = vec![offer];
    assert!(envelope.validate().is_ok());
}

#[test]
fn every_query_family_has_bounded_semantic_validation() {
    let valid = [
        ControlQuery::GetOperatingContext {
            work_id: Uuid::from_u128(3),
        },
        ControlQuery::GetReadyWork { limit: 1 },
        ControlQuery::InspectWork {
            work_id: Uuid::from_u128(3),
            detail: ContextDetail::L1,
        },
        ControlQuery::RetrieveContext {
            work_id: Uuid::from_u128(3),
            query: "bounded query".into(),
            token_budget: 64,
        },
        ControlQuery::DiscoverCapabilities {
            work_id: Uuid::from_u128(3),
        },
        ControlQuery::GetOperationStatus {
            operation_id: Uuid::from_u128(5),
        },
    ];
    for query in valid {
        let envelope = QueryEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            query,
        };
        assert!(envelope.validate().is_ok());
    }

    let retrieve = |query: String| QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        query: ControlQuery::RetrieveContext {
            work_id: Uuid::from_u128(3),
            query,
            token_budget: 64,
        },
    };
    assert_eq!(
        retrieve(" ".into()).validate(),
        Err(ControlProtocolError::QueryTextEmpty)
    );
    assert_eq!(
        retrieve("x".repeat(MAX_QUERY_TEXT_BYTES + 1)).validate(),
        Err(ControlProtocolError::QueryTextTooLong)
    );
}

#[test]
fn every_command_family_has_bounded_semantic_validation() {
    for command in valid_commands() {
        assert!(command_envelope(command).validate().is_ok());
    }

    let invalid = [
        (
            ControlCommand::ProposeWorkGraph {
                proposal_ref: " ".into(),
            },
            ControlProtocolError::ReferenceEmpty,
        ),
        (
            ControlCommand::ProposeWorkGraph {
                proposal_ref: "x".repeat(MAX_REFERENCE_BYTES + 1),
            },
            ControlProtocolError::ReferenceTooLong,
        ),
        (
            ControlCommand::UpdateWork {
                transition: " ".into(),
                justification: "ready".into(),
            },
            ControlProtocolError::IdentifierEmpty,
        ),
        (
            ControlCommand::UpdateWork {
                transition: "start".into(),
                justification: "x".repeat(MAX_COMMAND_TEXT_BYTES + 1),
            },
            ControlProtocolError::CommandTextTooLong,
        ),
        (
            ControlCommand::InvokeCapability {
                capability_id: " ".into(),
                arguments: serde_json::json!({}),
                payload_digest: format!("sha256:{}", "a".repeat(64)),
            },
            ControlProtocolError::IdentifierEmpty,
        ),
        (
            ControlCommand::InvokeCapability {
                capability_id: "x".repeat(MAX_IDENTIFIER_BYTES + 1),
                arguments: serde_json::json!({}),
                payload_digest: format!("sha256:{}", "a".repeat(64)),
            },
            ControlProtocolError::IdentifierTooLong,
        ),
        (
            ControlCommand::InvokeCapability {
                capability_id: "company.notify".into(),
                arguments: serde_json::json!({}),
                payload_digest: "SHA256:ABC".into(),
            },
            ControlProtocolError::InvalidPayloadDigest,
        ),
        (
            ControlCommand::CheckpointWork {
                summary: " ".into(),
                unresolved: vec![],
            },
            ControlProtocolError::CommandTextEmpty,
        ),
        (
            ControlCommand::CheckpointWork {
                summary: "checkpoint".into(),
                unresolved: vec!["item".into(); MAX_COMMAND_VECTOR_ITEMS + 1],
            },
            ControlProtocolError::TooManyCommandItems,
        ),
        (
            ControlCommand::RecordEvidence {
                evidence_refs: vec![" ".into()],
                claim: "claim".into(),
            },
            ControlProtocolError::ReferenceEmpty,
        ),
        (
            ControlCommand::RecordEvidence {
                evidence_refs: vec![],
                claim: " ".into(),
            },
            ControlProtocolError::CommandTextEmpty,
        ),
        (
            ControlCommand::RecordEvidence {
                evidence_refs: vec!["evidence:1".into(); MAX_COMMAND_VECTOR_ITEMS + 1],
                claim: "claim".into(),
            },
            ControlProtocolError::TooManyCommandItems,
        ),
        (
            ControlCommand::Remember {
                scope: "company".into(),
                content: "fact".into(),
                confidence_bps: 10_001,
                source_refs: vec![],
            },
            ControlProtocolError::ConfidenceOutOfRange,
        ),
        (
            ControlCommand::Remember {
                scope: "company".into(),
                content: " ".into(),
                confidence_bps: 9_000,
                source_refs: vec![],
            },
            ControlProtocolError::CommandTextEmpty,
        ),
        (
            ControlCommand::Remember {
                scope: "company".into(),
                content: "fact".into(),
                confidence_bps: 9_000,
                source_refs: vec!["source:1".into(); MAX_COMMAND_VECTOR_ITEMS + 1],
            },
            ControlProtocolError::TooManyCommandItems,
        ),
        (
            ControlCommand::RequestHuman {
                decision: " ".into(),
                options: vec!["yes".into()],
                evidence_refs: vec![],
            },
            ControlProtocolError::CommandTextEmpty,
        ),
        (
            ControlCommand::RequestHuman {
                decision: "choose".into(),
                options: vec![],
                evidence_refs: vec![],
            },
            ControlProtocolError::OptionsRequired,
        ),
        (
            ControlCommand::RequestHuman {
                decision: "choose".into(),
                options: vec![" ".into()],
                evidence_refs: vec![],
            },
            ControlProtocolError::CommandTextEmpty,
        ),
        (
            ControlCommand::RequestHuman {
                decision: "choose".into(),
                options: vec!["x".repeat(MAX_COMMAND_TEXT_BYTES + 1)],
                evidence_refs: vec![],
            },
            ControlProtocolError::CommandTextTooLong,
        ),
        (
            ControlCommand::RequestHuman {
                decision: "choose".into(),
                options: vec!["option".into(); MAX_COMMAND_VECTOR_ITEMS + 1],
                evidence_refs: vec![],
            },
            ControlProtocolError::TooManyCommandItems,
        ),
        (
            ControlCommand::SettleWork {
                requested: SettlementRequest::Complete,
                evidence_refs: vec!["x".repeat(MAX_REFERENCE_BYTES + 1)],
            },
            ControlProtocolError::ReferenceTooLong,
        ),
        (
            ControlCommand::SettleWork {
                requested: SettlementRequest::Complete,
                evidence_refs: vec!["evidence:1".into(); MAX_COMMAND_VECTOR_ITEMS + 1],
            },
            ControlProtocolError::TooManyCommandItems,
        ),
    ];
    for (command, error) in invalid {
        assert_eq!(command_envelope(command).validate(), Err(error));
    }
}

#[test]
fn oversized_capability_arguments_from_json_return_an_error_without_panicking() {
    let wire = serde_json::json!({
        "schema": CONTROL_PROTOCOL_SCHEMA,
        "command_id": Uuid::from_u128(1),
        "company_id": Uuid::from_u128(2),
        "work_id": Uuid::from_u128(3),
        "idempotency_key": "invoke-1",
        "offer_token": "offer:invoke-1",
        "command": {
            "operation": "invoke_capability",
            "capability_id": "company.notify",
            "arguments": {"blob": "x".repeat(MAX_CAPABILITY_ARGUMENT_BYTES + 1)},
            "payload_digest": format!("sha256:{}", "a".repeat(64))
        }
    });
    let command: CommandEnvelope = serde_json::from_value(wire).unwrap();
    assert_eq!(
        command.validate(),
        Err(ControlProtocolError::CapabilityArgumentsTooLarge)
    );
}
