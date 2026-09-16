use company_os_run_capability::{
    desktop::{issue_with_desktop_control, DESKTOP_MCP_TOOLS},
    issue, issue_child, verify_signed, verifying_key_from_signing_key, ChildGrantRequest, Claims,
    GrantRequest, SignedGrant, VerificationTime,
};
use uuid::Uuid;

const KEY: [u8; 32] = [17; 32];
const NOW: i64 = 1_800_000_100;

fn request() -> GrantRequest {
    GrantRequest {
        company_id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        task_id: None,
        principal: "owner".into(),
        role: "owner".into(),
        provider: "omp".into(),
        model: "test-model".into(),
        workspace_roots: vec!["/workspace/project".into()],
        policy_version: Some("policy-v1".into()),
        guardrail_contract_digest: None,
        allow_subagents: true,
        budget_monthly_cents: Some(2500),
        issued_at_unix: NOW - 100,
        expires_at_unix: NOW + 800,
    }
}

fn verified(grant: &SignedGrant) -> Claims {
    verify_signed(
        &verifying_key_from_signing_key(&KEY).unwrap(),
        grant,
        VerificationTime::ActiveAt(NOW),
    )
    .unwrap()
}

fn assert_no_desktop(claims: &Claims, context: &str) {
    for tool in DESKTOP_MCP_TOOLS {
        assert!(
            !claims.mcp_tools.iter().any(|value| value == tool),
            "{context} unexpectedly grants {tool}"
        );
    }
    assert!(
        !claims
            .native_tools
            .iter()
            .any(|value| value == "desktop_control"),
        "{context} unexpectedly grants native desktop input"
    );
}

#[test]
fn default_and_disabled_grants_have_no_desktop_authority() {
    assert_no_desktop(&verified(&issue(&KEY, request()).unwrap()), "default grant");
    assert_no_desktop(
        &verified(&issue_with_desktop_control(&KEY, request(), false).unwrap()),
        "disabled desktop grant",
    );
}

#[test]
fn explicit_desktop_grant_signs_both_mcp_and_native_ceilings() {
    let claims = verified(&issue_with_desktop_control(&KEY, request(), true).unwrap());
    for tool in DESKTOP_MCP_TOOLS {
        assert!(
            claims.mcp_tools.iter().any(|value| value == tool),
            "enabled signed grant must carry {tool}"
        );
    }
    assert!(claims
        .native_tools
        .iter()
        .any(|value| value == "desktop_control"));
}

#[test]
fn child_roles_never_inherit_attended_desktop_authority() {
    let parent = verified(&issue_with_desktop_control(&KEY, request(), true).unwrap());
    for role in ["worker", "scout", "researcher", "reviewer", "oracle"] {
        let child = issue_child(
            &KEY,
            &parent,
            ChildGrantRequest {
                run_id: Uuid::new_v4(),
                task_id: Uuid::new_v4(),
                spawn_id: Uuid::new_v4(),
                root_run_id: parent.run_id,
                subagent_role: role.into(),
                provider: parent.provider.clone(),
                model: parent.model.clone(),
                workspace_root: "/workspace/child".into(),
                budget_monthly_cents: 1000,
                issued_at_unix: NOW - 50,
                expires_at_unix: NOW + 600,
            },
        )
        .unwrap();
        assert_no_desktop(&verified(&child), role);
    }
}
