//! Properties at the public signature, lifetime, and delegation boundaries.

use company_os_run_capability::{
    desktop::{issue_with_desktop_control, DESKTOP_MCP_TOOLS},
    host_proof, issue, issue_child, verify_signed, verifying_key_from_signing_key,
    ChildGrantRequest, GrantRequest, VerificationTime, MAX_LIFETIME_SECONDS,
};
use proptest::prelude::*;
use uuid::Uuid;

const KEY: [u8; 32] = [17; 32];
const NOW: i64 = 1_800_000_100;

fn request() -> GrantRequest {
    GrantRequest {
        company_id: Uuid::from_u128(1),
        run_id: Uuid::from_u128(2),
        task_id: Some(Uuid::from_u128(3)),
        principal: "owner".into(),
        role: "owner".into(),
        provider: "test".into(),
        model: "test-model".into(),
        workspace_roots: vec!["/workspace/project".into()],
        policy_version: None,
        guardrail_contract_digest: None,
        allow_subagents: true,
        budget_monthly_cents: Some(2500),
        issued_at_unix: NOW,
        expires_at_unix: NOW + 600,
    }
}

proptest! {
    #[test]
    fn issuing_enforces_the_lifetime_over_all_i64_timestamps(
        (issued, expires) in prop_oneof![
            (any::<i64>(), any::<i64>()),
            Just((i64::MIN, i64::MAX)),
            (any::<i64>(), 1_i64..=MAX_LIFETIME_SECONDS)
                .prop_map(|(issued, duration)| (issued, issued.saturating_add(duration))),
        ],
    ) {
        let mut req = request();
        req.issued_at_unix = issued;
        req.expires_at_unix = expires;
        let result = issue(&KEY, req);
        let duration = i128::from(expires) - i128::from(issued);
        prop_assert_eq!(result.is_ok(), (1..=i128::from(MAX_LIFETIME_SECONDS)).contains(&duration),
            "issued={}, expires={}", issued, expires);
    }

    #[test]
    fn verification_rejects_untrusted_invalid_lifetimes_without_panicking(
        issued in any::<i64>(), expires in any::<i64>(),
    ) {
        let duration = i128::from(expires) - i128::from(issued);
        prop_assume!(!(1..=i128::from(MAX_LIFETIME_SECONDS)).contains(&duration));
        let mut grant = issue(&KEY, request()).expect("valid fixture grant");
        grant.claims.issued_at_unix = issued;
        grant.claims.expires_at_unix = expires;
        let key = verifying_key_from_signing_key(&KEY).expect("valid fixture key");
        prop_assert!(verify_signed(&key, &grant, VerificationTime::SignatureOnly).is_err());
    }

    #[test]
    fn active_verification_handles_clock_extremes(
        now in prop_oneof![Just(i64::MIN), Just(i64::MAX), (NOW - 40)..(NOW + 650), any::<i64>()],
    ) {
        let grant = issue(&KEY, request()).expect("valid fixture grant");
        let key = verifying_key_from_signing_key(&KEY).expect("valid fixture key");
        let result = verify_signed(&key, &grant, VerificationTime::ActiveAt(now));
        let active = i128::from(NOW) <= i128::from(now) + 30 && now < NOW + 600;
        prop_assert_eq!(result.is_ok(), active, "now={}", now);
    }

    #[test]
    fn host_proof_binds_the_client_nonce(
        nonce in any::<[u8; 32]>(), index in 0_usize..32,
    ) {
        let encoded = host_proof::encode_nonce(&nonce);
        prop_assert_eq!(host_proof::decode_nonce(&encoded).expect("encoded nonce"), nonce);
        let proof = host_proof::sign(&KEY, &encoded, NOW).expect("valid host proof");
        let key = verifying_key_from_signing_key(&KEY).expect("valid fixture key");
        prop_assert!(host_proof::verify(&key, &nonce, &proof, NOW).is_ok());
        let mut different = nonce;
        different[index] ^= 1;
        prop_assert!(host_proof::verify(&key, &different, &proof, NOW).is_err());
    }

    #[test]
    fn host_proof_freshness_handles_the_full_clock_domain(
        (signed_at, now) in prop_oneof![
            (any::<i64>(), any::<i64>()),
            (any::<i64>(), -301_i64..=301)
                .prop_map(|(signed_at, offset)| (signed_at, signed_at.saturating_add(offset))),
        ],
    ) {
        let nonce = [7; 32];
        let proof = host_proof::sign(&KEY, &host_proof::encode_nonce(&nonce), signed_at)
            .expect("valid host proof");
        let key = verifying_key_from_signing_key(&KEY).expect("valid fixture key");
        let fresh = (i128::from(signed_at) - i128::from(now)).abs()
            <= i128::from(host_proof::MAX_SKEW_SECONDS);
        prop_assert_eq!(host_proof::verify(&key, &nonce, &proof, now).is_ok(), fresh);
    }

    #[test]
    fn child_grants_cannot_expand_parent_authority(
        budget in 1_i32..10_000, requested in 1_i32..20_000,
        lifetime in 1_i64..=600,
        role in prop::sample::select(vec!["worker", "scout", "researcher", "reviewer", "oracle"]),
    ) {
        let mut req = request();
        req.budget_monthly_cents = Some(budget);
        let parent = issue_with_desktop_control(&KEY, req, true).expect("valid parent grant");
        let child = issue_child(&KEY, &parent.claims, ChildGrantRequest {
            run_id: Uuid::from_u128(4),
            task_id: Uuid::from_u128(3),
            spawn_id: Uuid::from_u128(5),
            root_run_id: parent.claims.run_id,
            subagent_role: role.into(),
            provider: parent.claims.provider.clone(),
            model: parent.claims.model.clone(),
            workspace_root: "/workspace/child".into(),
            budget_monthly_cents: requested,
            issued_at_unix: NOW,
            expires_at_unix: NOW + lifetime,
        });
        if requested > budget {
            prop_assert!(child.is_err(), "child budget exceeds parent: {requested} > {budget}");
        } else {
            let child = child.expect("child within parent ceilings");
            let key = verifying_key_from_signing_key(&KEY).expect("valid fixture key");
            let claims = verify_signed(&key, &child, VerificationTime::ActiveAt(NOW))
                .expect("valid signed child");
            prop_assert!(!claims.allow_subagents && !claims.delegable);
            prop_assert_eq!(claims.budget_monthly_cents, Some(requested));
            prop_assert_eq!(&claims.workspace_roots, &["/workspace/child".to_owned()]);
            prop_assert!(claims.mcp_tools.iter().all(|tool| parent.claims.mcp_tools.contains(tool)));
            prop_assert!(claims.native_tools.iter().all(|tool| parent.claims.native_tools.contains(tool)));
            prop_assert!(!claims.mcp_tools.iter().any(|tool|
                DESKTOP_MCP_TOOLS.contains(&tool.as_str()) || tool == "company_os_delegate_subagent"));
            prop_assert!(!claims.native_tools.iter().any(|tool| tool == "desktop_control"));
        }
    }
}
