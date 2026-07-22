use hsm_agent_adapters::{
    canonical_input_digest,
    testing::{FakeExecution, FakeGovernance, FakeMemory, FakePersistence},
    AdapterError, AdapterScope, EffectClaim, EffectIntent, EffectLease, EffectReceipt,
    ExecutionAdapter, ExecutionRequest, GovernanceAdapter, GovernanceReceipt, GovernanceRequest,
    MemoryAdapter, MemoryItem, MemoryQuery, PersistenceAdapter,
};

fn scope() -> AdapterScope {
    AdapterScope {
        authority_id: "authority-a".into(),
        session_id: "session-a".into(),
        turn: 1,
    }
}

fn intent(digest: &str) -> EffectIntent {
    EffectIntent {
        scope: scope(),
        effect_id: "write_file".into(),
        action: "write_file".into(),
        input_digest: digest.into(),
    }
}

fn payload() -> serde_json::Value {
    serde_json::json!({"path": "safe.txt", "content": "hello"})
}

fn payload_digest() -> String {
    canonical_input_digest(&payload())
}

fn alternate_digest() -> String {
    canonical_input_digest(&serde_json::json!({"path": "other.txt"}))
}

#[tokio::test]
async fn memory_results_are_bounded_and_report_truncation() {
    let memory = FakeMemory::new(vec![
        MemoryItem {
            id: "a".into(),
            authority_id: "authority-a".into(),
            text: "release evidence one".into(),
            provenance: serde_json::json!({"source": "test"}),
        },
        MemoryItem {
            id: "b".into(),
            authority_id: "authority-a".into(),
            text: "release evidence two".into(),
            provenance: serde_json::json!({"source": "test"}),
        },
    ]);
    let page = memory
        .search(MemoryQuery {
            scope: scope(),
            query: "release".into(),
            limit: 1,
        })
        .await
        .expect("bounded fake memory search");
    assert_eq!(page.items.len(), 1);
    assert!(page.truncated);
}

#[tokio::test]
async fn memory_does_not_cross_authority_boundaries() {
    let memory = FakeMemory::new(vec![
        MemoryItem {
            id: "local".into(),
            authority_id: "authority-a".into(),
            text: "shared phrase".into(),
            provenance: serde_json::json!({}),
        },
        MemoryItem {
            id: "foreign".into(),
            authority_id: "authority-b".into(),
            text: "shared phrase".into(),
            provenance: serde_json::json!({}),
        },
    ]);
    let page = memory
        .search(MemoryQuery {
            scope: scope(),
            query: "shared".into(),
            limit: 10,
        })
        .await
        .expect("scoped memory search");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, "local");
}

#[tokio::test]
async fn persistence_replays_completed_effect_without_a_second_execution_claim() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let governance_receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let EffectClaim::Execute { lease } = persistence
        .claim(intent(&digest))
        .await
        .expect("first claim")
    else {
        panic!("first claim must execute");
    };
    let result = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
            lease: lease.clone(),
            governance: governance_receipt,
        })
        .await
        .expect("execute claimed effect");
    let receipt = EffectReceipt {
        scope: lease.scope.clone(),
        effect_id: lease.effect_id.clone(),
        action: lease.action.clone(),
        input_digest: lease.input_digest.clone(),
        evidence_digest: result.evidence_digest,
        succeeded: result.succeeded,
    };
    persistence
        .complete(lease, receipt.clone())
        .await
        .expect("settle effect");
    assert_eq!(
        persistence.claim(intent(&digest)).await.expect("replay"),
        EffectClaim::Replay { receipt }
    );
}

#[tokio::test]
async fn persistence_fails_closed_for_in_flight_or_conflicting_effects() {
    let persistence = FakePersistence::default();
    let digest = payload_digest();
    assert!(matches!(
        persistence.claim(intent(&digest)).await,
        Ok(EffectClaim::Execute { .. })
    ));
    assert!(matches!(
        persistence.claim(intent(&digest)).await,
        Ok(EffectClaim::ReconciliationRequired { .. })
    ));
    assert!(matches!(
        persistence.claim(intent(&alternate_digest())).await,
        Ok(EffectClaim::ReconciliationRequired { .. })
    ));
    let mut different_action = intent(&digest);
    different_action.action = "delete_file".into();
    assert!(matches!(
        persistence.claim(different_action).await,
        Ok(EffectClaim::ReconciliationRequired { .. })
    ));
}

#[tokio::test]
async fn persistence_isolates_effect_identity_by_authority() {
    let persistence = FakePersistence::default();
    let digest = payload_digest();
    assert!(matches!(
        persistence.claim(intent(&digest)).await,
        Ok(EffectClaim::Execute { .. })
    ));
    let mut foreign = intent(&digest);
    foreign.scope.authority_id = "authority-b".into();
    assert!(matches!(
        persistence.claim(foreign).await,
        Ok(EffectClaim::Execute { .. })
    ));
}

#[tokio::test]
async fn governance_denies_by_default_and_execution_does_not_run() {
    let governance = FakeGovernance::default();
    let execution = FakeExecution::default();
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("deny receipt");
    let error = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
            lease: EffectLease {
                scope: scope(),
                effect_id: "write_file".into(),
                action: "write_file".into(),
                input_digest: digest,
                generation: 1,
            },
            governance: receipt,
        })
        .await
        .expect_err("denied request must not execute");
    assert!(matches!(error, AdapterError::Refused(_)));
    assert_eq!(execution.call_count(), 0);
}

#[tokio::test]
async fn governance_rejects_payload_digest_substitution() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let error = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: payload_digest(),
            input: serde_json::json!({"path": "substituted.txt"}),
        })
        .await
        .expect_err("governance must bind policy arguments to the digest");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
}

#[tokio::test]
async fn execution_requires_matching_governance_and_persistence_evidence() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let EffectClaim::Execute { lease } = persistence
        .claim(intent(&digest))
        .await
        .expect("effect claim")
    else {
        panic!("fresh effect must execute");
    };
    let result = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest,
            input: payload(),
            lease: lease.clone(),
            governance: receipt,
        })
        .await
        .expect("matching evidence executes");
    assert_eq!(execution.call_count(), 1);
    persistence
        .complete(
            lease.clone(),
            EffectReceipt {
                scope: lease.scope,
                effect_id: lease.effect_id,
                action: lease.action,
                input_digest: lease.input_digest,
                evidence_digest: result.evidence_digest,
                succeeded: result.succeeded,
            },
        )
        .await
        .expect("settle matching effect");
}

#[tokio::test]
async fn mismatched_evidence_is_rejected_before_execution() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let execution = FakeExecution::default();
    let allowed_digest = payload_digest();
    let other_digest = alternate_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: allowed_digest,
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let error = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: other_digest.clone(),
            input: serde_json::json!({}),
            lease: EffectLease {
                scope: scope(),
                effect_id: "write_file".into(),
                action: "write_file".into(),
                input_digest: other_digest,
                generation: 1,
            },
            governance: receipt,
        })
        .await
        .expect_err("mismatched digest must fail");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 0);
}

#[tokio::test]
async fn mismatched_authority_is_rejected_before_execution() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let execution = FakeExecution::default();
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let mut foreign_scope = scope();
    foreign_scope.authority_id = "authority-b".into();
    let error = execution
        .execute(ExecutionRequest {
            scope: foreign_scope.clone(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: serde_json::json!({}),
            lease: EffectLease {
                scope: foreign_scope,
                effect_id: "effect-a".into(),
                action: "write_file".into(),
                input_digest: digest,
                generation: 1,
            },
            governance: receipt,
        })
        .await
        .expect_err("cross-authority receipt must fail");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 0);
}

#[tokio::test]
async fn forged_governance_receipt_is_rejected_before_execution() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let EffectClaim::Execute { lease } = persistence
        .claim(intent(&digest))
        .await
        .expect("effect claim")
    else {
        panic!("fresh effect must execute");
    };
    let error = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
            lease,
            governance: GovernanceReceipt {
                receipt_id: "forged".into(),
                scope: scope(),
                action: "write_file".into(),
                input_digest: digest,
                allowed: true,
                reason: "forged".into(),
            },
        })
        .await
        .expect_err("unissued governance evidence must fail");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 0);
}

#[tokio::test]
async fn forged_effect_lease_is_rejected_before_execution() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let error = execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
            lease: EffectLease {
                scope: scope(),
                effect_id: "write_file".into(),
                action: "write_file".into(),
                input_digest: digest,
                generation: 99,
            },
            governance: receipt,
        })
        .await
        .expect_err("unissued lease must fail");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 0);
}

#[tokio::test]
async fn dispatched_lease_cannot_execute_twice() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let EffectClaim::Execute { lease } = persistence
        .claim(intent(&digest))
        .await
        .expect("effect claim")
    else {
        panic!("fresh effect must execute");
    };
    let request = ExecutionRequest {
        scope: scope(),
        action: "write_file".into(),
        input_digest: digest,
        input: payload(),
        lease,
        governance: receipt,
    };
    execution
        .execute(request.clone())
        .await
        .expect("first dispatch");
    let error = execution
        .execute(request)
        .await
        .expect_err("consumed lease must not dispatch again");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 1);
}

#[tokio::test]
async fn payload_substitution_is_rejected_without_consuming_the_lease() {
    let governance = FakeGovernance::default();
    governance.allow("write_file");
    let persistence = FakePersistence::default();
    let execution = FakeExecution::bound(&governance, &persistence);
    let digest = payload_digest();
    let receipt = governance
        .authorize(GovernanceRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest.clone(),
            input: payload(),
        })
        .await
        .expect("allow receipt");
    let EffectClaim::Execute { lease } = persistence
        .claim(intent(&digest))
        .await
        .expect("effect claim")
    else {
        panic!("fresh effect must execute");
    };
    let substituted = ExecutionRequest {
        scope: scope(),
        action: "write_file".into(),
        input_digest: digest.clone(),
        input: serde_json::json!({"path": "unsafe.txt"}),
        lease: lease.clone(),
        governance: receipt.clone(),
    };
    let error = execution
        .execute(substituted)
        .await
        .expect_err("substituted payload must fail");
    assert!(matches!(error, AdapterError::EvidenceMismatch(_)));
    assert_eq!(execution.call_count(), 0);
    execution
        .execute(ExecutionRequest {
            scope: scope(),
            action: "write_file".into(),
            input_digest: digest,
            input: payload(),
            lease,
            governance: receipt,
        })
        .await
        .expect("valid payload still uses unconsumed lease");
    assert_eq!(execution.call_count(), 1);
}
