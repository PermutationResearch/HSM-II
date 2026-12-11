use super::super::*;
use chrono::{DateTime, Utc};
use uuid::Uuid;

pub(super) fn timestamp() -> DateTime<Utc> {
    DateTime::from_timestamp(1_700_000_000, 0).unwrap()
}

pub(super) fn versions() -> AuthorityVersionVector {
    AuthorityVersionVector {
        authorities: vec![AuthorityVersion {
            role: FieldAuthorityRole::CompanyLedger,
            version: "7".into(),
        }],
        evaluated_at: timestamp(),
    }
}

pub(super) fn multi_versions() -> AuthorityVersionVector {
    AuthorityVersionVector {
        authorities: vec![
            AuthorityVersion {
                role: FieldAuthorityRole::CompanyLedger,
                version: "7".into(),
            },
            AuthorityVersion {
                role: FieldAuthorityRole::PolicyAuthority,
                version: "policy-v2".into(),
            },
        ],
        evaluated_at: timestamp(),
    }
}

pub(super) fn denial_reason() -> OutcomeReason {
    OutcomeReason::Denial {
        code: "policy_denied".into(),
        class: DenialReasonClass::AdmissionPolicy,
        message: "Policy denied the action".into(),
        retry: RetryGuidance {
            retryable: false,
            retry_after_seconds: None,
        },
    }
}

pub(super) fn failure_reason() -> OutcomeReason {
    OutcomeReason::Failure {
        code: "dependency_timeout".into(),
        class: FailureReasonClass::Timeout,
        message: "Dependency timed out".into(),
        retry: RetryGuidance {
            retryable: true,
            retry_after_seconds: Some(30),
        },
    }
}

pub(super) fn provenance() -> ContextProvenance {
    ContextProvenance {
        source: ProvenanceSource::CompanyLedger,
        source_ref: "work:3".into(),
        observed_at: timestamp(),
        trust: ContentTrust::ServerAttested,
        instruction_authority: InstructionAuthority::None,
    }
}

pub(super) fn context_summary() -> ContextSummary {
    ContextSummary {
        id: "summary:3".into(),
        kind: "work_summary".into(),
        l0: "Bounded work summary".into(),
        l1: None,
        provenance: provenance(),
        expansions: vec![ContextExpansion {
            detail: ContextDetail::L1,
            handle: ArtifactHandle {
                artifact_id: "artifact:3".into(),
                media_type: "text/markdown".into(),
                digest: "sha256:artifact-3".into(),
                size_bytes: 64,
            },
            max_tokens: 128,
        }],
    }
}

pub(super) fn action_offer() -> ActionOffer {
    ActionOffer {
        offer_token: "offer:opaque:claim-3".into(),
        binding: OfferBinding {
            company_id: Uuid::from_u128(2),
            work_id: Uuid::from_u128(3),
            run_id: Some(Uuid::from_u128(4)),
            operation_id: Some(Uuid::from_u128(5)),
            operation: ControlOperation::ClaimWork,
        },
        expected: versions(),
        expires_at: timestamp(),
        input: ActionInputContract::NoInput,
    }
}

pub(super) fn result(
    status: CommandStatus,
    lifecycle: WorkLifecycleState,
    external_transition: ExternalTransitionState,
) -> CommandResult {
    let effect = match status {
        CommandStatus::Applied => EffectState::Applied,
        CommandStatus::Pending => EffectState::Pending,
        CommandStatus::Denied => EffectState::NoEffect,
        CommandStatus::ReconciliationRequired => EffectState::ReconciliationRequired,
        CommandStatus::Failed => EffectState::Failed,
    };
    CommandResult {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        work_id: Uuid::from_u128(3),
        run_id: Some(Uuid::from_u128(4)),
        status,
        effect,
        lifecycle,
        external_transition,
        receipt_id: Some(Uuid::from_u128(2)),
        operation_id: Some(Uuid::from_u128(3)),
        versions: versions(),
        allowed_next_actions: vec![],
        reason: None,
    }
}

pub(super) fn command_envelope(command: ControlCommand) -> CommandEnvelope {
    CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        work_id: Uuid::from_u128(3),
        run_id: Some(Uuid::from_u128(4)),
        idempotency_key: "command-1".into(),
        offer_token: "offer:opaque:command-1".into(),
        command,
    }
}

pub(super) fn valid_commands() -> Vec<ControlCommand> {
    vec![
        ControlCommand::ProposeWorkGraph {
            proposal_ref: "proposal:1".into(),
        },
        ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
        ControlCommand::UpdateWork {
            transition: "start".into(),
            justification: "Work is ready".into(),
        },
        ControlCommand::InvokeCapability {
            capability_id: "company.notify".into(),
            arguments: serde_json::json!({"message": "ready"}),
            payload_digest: format!("sha256:{}", "a".repeat(64)),
        },
        ControlCommand::CheckpointWork {
            summary: "Checkpoint".into(),
            unresolved: vec!["One follow-up".into()],
        },
        ControlCommand::RecordEvidence {
            evidence_refs: vec!["evidence:1".into()],
            claim: "The check passed".into(),
        },
        ControlCommand::Remember {
            scope: "company".into(),
            content: "Durable fact".into(),
            confidence_bps: 9_000,
            source_refs: vec!["evidence:1".into()],
        },
        ControlCommand::RequestHuman {
            decision: "Choose a rollout".into(),
            options: vec!["Canary".into(), "Full".into()],
            evidence_refs: vec!["evidence:1".into()],
        },
        ControlCommand::RecoverOrReconcile {
            operation_id: Uuid::from_u128(5),
        },
        ControlCommand::SettleWork {
            requested: SettlementRequest::Complete,
            evidence_refs: vec!["evidence:1".into()],
        },
    ]
}

pub(super) fn query_results() -> Vec<ControlQueryResult> {
    let work_id = Uuid::from_u128(3);
    vec![
        ControlQueryResult::OperatingContext(OperatingContext {
            work_id,
            run_id: Some(Uuid::from_u128(4)),
            objective: "Harden the protocol".into(),
            lifecycle: WorkLifecycleState::Available,
            external_transition: ExternalTransitionState::NotLinked,
            authority_map: vec![FieldAuthority {
                field: "lifecycle".into(),
                role: FieldAuthorityRole::CompanyLedger,
            }],
            context: vec![context_summary()],
        }),
        ControlQueryResult::ReadyWorkFrontier(ReadyWorkFrontier {
            items: vec![ReadyWorkItem {
                work_id,
                run_id: Some(Uuid::from_u128(4)),
                objective: "Harden the protocol".into(),
                lifecycle: WorkLifecycleState::Available,
                external_transition: ExternalTransitionState::NotLinked,
                authority_map: vec![FieldAuthority {
                    field: "lifecycle".into(),
                    role: FieldAuthorityRole::CompanyLedger,
                }],
                summary: context_summary(),
            }],
        }),
        ControlQueryResult::WorkInspection(WorkInspection {
            work_id,
            run_id: Some(Uuid::from_u128(4)),
            objective: "Harden the protocol".into(),
            lifecycle: WorkLifecycleState::Available,
            external_transition: ExternalTransitionState::NotLinked,
            detail: ContextDetail::L1,
            authority_map: vec![],
            context: vec![context_summary()],
        }),
        ControlQueryResult::ContextRetrieval(ContextRetrieval {
            work_id,
            run_id: Some(Uuid::from_u128(4)),
            requested_token_budget: 256,
            used_tokens: 12,
            items: vec![RetrievedContextItem {
                excerpt: "Bounded excerpt".into(),
                token_count: 12,
                provenance: provenance(),
                artifact: Some(ArtifactHandle {
                    artifact_id: "artifact:3".into(),
                    media_type: "text/markdown".into(),
                    digest: "sha256:artifact-3".into(),
                    size_bytes: 64,
                }),
                expansions: vec![],
            }],
        }),
        ControlQueryResult::CapabilityDiscovery(CapabilityDiscovery {
            work_id,
            run_id: Some(Uuid::from_u128(4)),
            capabilities: vec![CapabilityDescriptor {
                capability_id: "company.notify".into(),
                display_name: "Notify".into(),
                description: "Send an attested notification".into(),
                input: CapabilityInputContract {
                    json_schema: serde_json::json!({
                        "type": "object",
                        "properties": {"message": {"type": "string"}}
                    }),
                },
            }],
        }),
        ControlQueryResult::OperationStatus(OperationStatus {
            operation_id: Uuid::from_u128(5),
            command_id: Some(Uuid::from_u128(1)),
            work_id,
            run_id: Some(Uuid::from_u128(4)),
            operation: ControlOperation::ClaimWork,
            effect: EffectState::Pending,
            lifecycle: WorkLifecycleState::ClaimPending,
            external_transition: ExternalTransitionState::ClaimPending,
            receipt_id: None,
            reason: None,
            updated_at: timestamp(),
        }),
    ]
}
