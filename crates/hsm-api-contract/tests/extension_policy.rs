use hsm_api_contract::extension::{ApprovalMode, EffectClass, ExtensionResourceScope};
use hsm_api_contract::extension_policy::{
    authoritative_approval_required, canonical_policy_advice, compose_extension_policy,
    AuthoritativePolicyDecision, EffectivePolicyDecision, ExtensionPolicyAdvice,
    ExtensionPolicyAdviceDecision, ExtensionPolicyError, ExtensionPolicyInput, HumanPolicyDecision,
    EXTENSION_POLICY_ADVICE_SCHEMA, EXTENSION_POLICY_INPUT_SCHEMA,
};
use uuid::Uuid;

fn permitted_input() -> ExtensionPolicyInput {
    ExtensionPolicyInput {
        schema: EXTENSION_POLICY_INPUT_SCHEMA.into(),
        company_id: Uuid::from_u128(1),
        task_id: Some(Uuid::from_u128(2)),
        run_id: Some(Uuid::from_u128(3)),
        invocation_id: Uuid::from_u128(4),
        operation_id: Uuid::from_u128(5),
        extension_id: "acme.salesforce".into(),
        extension_version: "2.1.0".into(),
        capability: "crm.customer.write".into(),
        effect: EffectClass::ExternalMutation,
        resource: ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "customer-1".into(),
        },
        idempotency_key_digest: format!("sha256:{}", "1".repeat(64)),
        effect_input_digest: format!("sha256:{}", "2".repeat(64)),
        prepared_effect_digest: format!("sha256:{}", "3".repeat(64)),
        effect_envelope_digest: format!("sha256:{}", "4".repeat(64)),
        tenant_policy_state_version: 1,
        tenant_policy_digest: format!("sha256:{}", "9".repeat(64)),
        task_authority_digest: Some(format!("sha256:{}", "a".repeat(64))),
        core_decision: AuthoritativePolicyDecision::Allow,
        tenant_decision: AuthoritativePolicyDecision::Allow,
        extension_requirement: AuthoritativePolicyDecision::Allow,
        task_decision: AuthoritativePolicyDecision::Allow,
    }
}

#[test]
fn policy_input_digest_is_bound_to_the_exact_effect_identity() {
    let input = permitted_input();
    let baseline = input.canonical_digest().unwrap();

    let mut changed_operation = input.clone();
    changed_operation.operation_id = Uuid::new_v4();
    assert_ne!(baseline, changed_operation.canonical_digest().unwrap());

    let mut changed_idempotency = input.clone();
    changed_idempotency.idempotency_key_digest = format!("sha256:{}", "5".repeat(64));
    assert_ne!(baseline, changed_idempotency.canonical_digest().unwrap());

    let mut changed_input = input.clone();
    changed_input.effect_input_digest = format!("sha256:{}", "6".repeat(64));
    assert_ne!(baseline, changed_input.canonical_digest().unwrap());

    let mut changed_prepared = input.clone();
    changed_prepared.prepared_effect_digest = format!("sha256:{}", "7".repeat(64));
    assert_ne!(baseline, changed_prepared.canonical_digest().unwrap());

    let mut changed_envelope = input;
    changed_envelope.effect_envelope_digest = format!("sha256:{}", "8".repeat(64));
    assert_ne!(baseline, changed_envelope.canonical_digest().unwrap());
}

fn advice(
    input: &ExtensionPolicyInput,
    id: &str,
    decision: ExtensionPolicyAdviceDecision,
) -> ExtensionPolicyAdvice {
    ExtensionPolicyAdvice {
        schema: EXTENSION_POLICY_ADVICE_SCHEMA.into(),
        policy_extension_id: id.into(),
        policy_extension_version: "1.0.0".into(),
        input_digest: input.canonical_digest().unwrap(),
        decision,
        reason_codes: if decision == ExtensionPolicyAdviceDecision::Abstain {
            Vec::new()
        } else {
            vec!["extension.policy_reviewed".into()]
        },
    }
}

#[test]
fn policy_advice_wire_type_has_no_allow_or_authority_bypass_shape() {
    for invalid in [
        format!(
            r#"{{"schema":"{EXTENSION_POLICY_ADVICE_SCHEMA}","policyExtensionId":"policy.one","policyExtensionVersion":"1.0.0","inputDigest":"sha256:{}","decision":"allow","reasonCodes":[]}}"#,
            "a".repeat(64)
        ),
        format!(
            r#"{{"schema":"{EXTENSION_POLICY_ADVICE_SCHEMA}","policyExtensionId":"policy.one","policyExtensionVersion":"1.0.0","inputDigest":"sha256:{}","decision":"abstain","reasonCodes":[],"skipReceipt":true}}"#,
            "a".repeat(64)
        ),
        format!(
            r#"{{"schema":"{EXTENSION_POLICY_ADVICE_SCHEMA}","policyExtensionId":"policy.one","policyExtensionVersion":"1.0.0","inputDigest":"sha256:{}","decision":"deny","reasonCodes":["risk.blocked"],"resourceAuthority":"tenant:*"}}"#,
            "a".repeat(64)
        ),
    ] {
        assert!(
            serde_json::from_str::<ExtensionPolicyAdvice>(&invalid).is_err(),
            "policy advice unexpectedly decoded: {invalid}"
        );
    }
}

#[test]
fn every_denial_source_dominates_approval_and_allow_signals() {
    for field in ["core", "tenant", "extension", "task", "advice", "human"] {
        let mut input = permitted_input();
        let mut decision = ExtensionPolicyAdviceDecision::Abstain;
        match field {
            "core" => input.core_decision = AuthoritativePolicyDecision::Deny,
            "tenant" => input.tenant_decision = AuthoritativePolicyDecision::Deny,
            "extension" => input.extension_requirement = AuthoritativePolicyDecision::Deny,
            "task" => input.task_decision = AuthoritativePolicyDecision::Deny,
            "advice" => decision = ExtensionPolicyAdviceDecision::Deny,
            "human" => {}
            _ => unreachable!(),
        }
        let advice = advice(&input, "policy.one", decision);
        assert_eq!(
            compose_extension_policy(
                &input,
                if field == "human" {
                    HumanPolicyDecision::Denied
                } else {
                    HumanPolicyDecision::Approved
                },
                &[advice],
            )
            .unwrap()
            .decision,
            EffectivePolicyDecision::Deny,
            "{field}"
        );
    }
}

#[test]
fn missing_required_human_approval_never_collapses_to_allow() {
    for human in [
        HumanPolicyDecision::NotRequired,
        HumanPolicyDecision::Pending,
    ] {
        let mut input = permitted_input();
        input.task_decision = AuthoritativePolicyDecision::RequireHumanApproval;
        assert_eq!(
            compose_extension_policy(&input, human, &[])
                .unwrap()
                .decision,
            EffectivePolicyDecision::RequireHumanApproval
        );
    }

    let mut approved = permitted_input();
    approved.task_decision = AuthoritativePolicyDecision::RequireHumanApproval;
    assert_eq!(
        compose_extension_policy(&approved, HumanPolicyDecision::Approved, &[])
            .unwrap()
            .decision,
        EffectivePolicyDecision::Allow
    );
}

#[test]
fn every_authoritative_approval_source_marks_the_challenge_as_approval_required() {
    for source in ["core", "tenant", "extension", "task"] {
        let mut input = permitted_input();
        match source {
            "core" => input.core_decision = AuthoritativePolicyDecision::RequireHumanApproval,
            "tenant" => input.tenant_decision = AuthoritativePolicyDecision::RequireHumanApproval,
            "extension" => {
                input.extension_requirement = AuthoritativePolicyDecision::RequireHumanApproval
            }
            "task" => input.task_decision = AuthoritativePolicyDecision::RequireHumanApproval,
            _ => unreachable!(),
        }
        assert!(authoritative_approval_required(&input), "{source}");
    }
    assert!(!authoritative_approval_required(&permitted_input()));
}

#[test]
fn manifest_approval_modes_are_monotone_authoritative_requirements() {
    assert_eq!(
        AuthoritativePolicyDecision::from(ApprovalMode::Always),
        AuthoritativePolicyDecision::RequireHumanApproval
    );
    assert_eq!(
        AuthoritativePolicyDecision::from(ApprovalMode::PolicyControlled),
        AuthoritativePolicyDecision::Allow
    );
    assert_eq!(
        AuthoritativePolicyDecision::from(ApprovalMode::Never),
        AuthoritativePolicyDecision::Allow
    );
}

#[test]
fn multiple_advisers_are_order_independent_and_receipt_digest_is_canonical() {
    let input = permitted_input();
    let approval = advice(
        &input,
        "policy.cost",
        ExtensionPolicyAdviceDecision::RequireHumanApproval,
    );
    let denial = advice(
        &input,
        "policy.residency",
        ExtensionPolicyAdviceDecision::Deny,
    );
    let forward = compose_extension_policy(
        &input,
        HumanPolicyDecision::Pending,
        &[approval.clone(), denial.clone()],
    )
    .unwrap();
    let reverse =
        compose_extension_policy(&input, HumanPolicyDecision::Pending, &[denial, approval])
            .unwrap();
    assert_eq!(forward, reverse);
    assert_eq!(forward.decision, EffectivePolicyDecision::Deny);
    assert!(forward.input_digest.starts_with("sha256:"));
    assert!(forward.advice_digest.starts_with("sha256:"));
}

#[test]
fn persisted_policy_advice_is_the_same_canonical_sequence_that_was_digested() {
    let input = permitted_input();
    let later = advice(
        &input,
        "policy.zeta",
        ExtensionPolicyAdviceDecision::RequireHumanApproval,
    );
    let earlier = advice(
        &input,
        "policy.alpha",
        ExtensionPolicyAdviceDecision::Abstain,
    );
    let (canonical, digest) = canonical_policy_advice(&input, &[later, earlier]).unwrap();
    assert_eq!(canonical[0].policy_extension_id, "policy.alpha");
    assert_eq!(canonical[1].policy_extension_id, "policy.zeta");
    assert_eq!(
        digest,
        hsm_api_contract::extension::canonical_input_digest(
            &serde_json::to_value(&canonical).unwrap()
        )
    );
}

#[test]
fn duplicate_identity_or_mismatched_input_digest_fails_closed() {
    let input = permitted_input();
    let one = advice(&input, "policy.one", ExtensionPolicyAdviceDecision::Abstain);
    assert!(matches!(
        compose_extension_policy(
            &input,
            HumanPolicyDecision::NotRequired,
            &[one.clone(), one],
        ),
        Err(ExtensionPolicyError::DuplicatePolicyExtension(_))
    ));

    let mut mismatch = advice(&input, "policy.two", ExtensionPolicyAdviceDecision::Deny);
    mismatch.input_digest = format!("sha256:{}", "f".repeat(64));
    assert!(matches!(
        compose_extension_policy(&input, HumanPolicyDecision::NotRequired, &[mismatch]),
        Err(ExtensionPolicyError::InputDigestMismatch)
    ));
}

#[test]
fn authoritative_projection_fails_closed_when_manifest_requires_unbound_approval() {
    let mut input = permitted_input();
    input.extension_requirement = AuthoritativePolicyDecision::RequireHumanApproval;
    assert_eq!(
        compose_extension_policy(&input, HumanPolicyDecision::Pending, &[])
            .unwrap()
            .decision,
        EffectivePolicyDecision::RequireHumanApproval
    );
}

#[test]
fn policy_advice_digest_is_stable_across_human_approval_transition() {
    let mut input = permitted_input();
    input.extension_requirement = AuthoritativePolicyDecision::RequireHumanApproval;
    let advice = advice(
        &input,
        "policy.residency",
        ExtensionPolicyAdviceDecision::Abstain,
    );

    let pending = compose_extension_policy(
        &input,
        HumanPolicyDecision::Pending,
        std::slice::from_ref(&advice),
    )
    .unwrap();
    let approved =
        compose_extension_policy(&input, HumanPolicyDecision::Approved, &[advice]).unwrap();

    assert_eq!(pending.input_digest, approved.input_digest);
    assert_eq!(pending.advice_digest, approved.advice_digest);
    assert_eq!(
        pending.decision,
        EffectivePolicyDecision::RequireHumanApproval
    );
    assert_eq!(approved.decision, EffectivePolicyDecision::Allow);
    assert_eq!(approved.human_decision, HumanPolicyDecision::Approved);
}
