//! Public contract/admission behavior only. No database, network, runtime or clock I/O.
use company_os_core::workspace_security::{
    validate_admission, AppliedState, ApprovedTool, ExecutionGrant, SecurityEvent, SecurityPolicy,
    TrustedContext,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/workspace-security/contracts.json"
    ))
    .expect("shared workspace fixtures are valid JSON")
}

fn decode<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone())
        .expect("baseline fixture field is a valid public contract")
}

fn patched(mut value: Value, patches: &Value) -> Value {
    for patch in patches.as_array().expect("fixture patches are an array") {
        let pointer = patch["pointer"]
            .as_str()
            .expect("fixture pointer is a string");
        // Permit adding an unknown property so deny_unknown_fields is exercised.
        let (parent, key) = pointer
            .rsplit_once('/')
            .expect("fixture pointer names a field");
        value
            .pointer_mut(parent)
            .expect("fixture parent exists")
            .as_object_mut()
            .expect("fixture parent is an object")
            .insert(key.to_owned(), patch["value"].clone());
    }
    value
}

fn trusted(value: &Value) -> TrustedContext {
    let approval = (!value["approval"].is_null()).then(|| {
        let row = &value["approval"];
        ApprovedTool {
            receipt_id: decode(&row["receipt_id"]),
            identity: decode(&row["identity"]),
            tool_call_digest: decode(&row["tool_call_digest"]),
            source_snapshot_digest: decode(&row["source_snapshot_digest"]),
            valid_until_ms: row["valid_until_ms"].as_u64().expect("approval time"),
        }
    });
    let applied = (!value["applied"].is_null()).then(|| {
        let row = &value["applied"];
        AppliedState {
            company_id: decode(&row["company_id"]),
            workspace_id: decode(&row["workspace_id"]),
            host_id: decode(&row["host_id"]),
            policy_digest: decode(&row["policy_digest"]),
            enforcement: decode(&row["enforcement"]),
            reported_at_ms: row["reported_at_ms"].as_u64().expect("report time"),
            firewall_ready: row["firewall_ready"].as_bool().expect("firewall status"),
            proxy_ready: row["proxy_ready"].as_bool().expect("proxy status"),
            observer_ready: row["observer_ready"].as_bool().expect("observer status"),
            collector_ready: row["collector_ready"].as_bool().expect("collector status"),
        }
    });
    // This explicit adapter is TEST FIXTURE input, not a production deserializer
    // for trusted facts. The production type deliberately implements no Deserialize.
    TrustedContext {
        identity: decode(&value["identity"]),
        policy_digest: decode(&value["policy_digest"]),
        image_digest: decode(&value["image_digest"]),
        tool_call_digest: decode(&value["tool_call_digest"]),
        source_snapshot_digest: decode(&value["source_snapshot_digest"]),
        binding: decode(&value["binding"]),
        approval,
        applied,
        workspace_enabled: value["workspace_enabled"]
            .as_bool()
            .expect("workspace status"),
        revoked: value["revoked"].as_bool().expect("revocation status"),
        active_execution: decode(&value["active_execution"]),
    }
}

#[test]
fn workspace_contracts_match_shared_fixtures() {
    let fixtures = fixtures();
    let cases = fixtures["contracts"].as_array().expect("contract fixtures");
    assert!(!cases.is_empty(), "contract coverage must not be empty");
    for case in cases {
        let kind = case["kind"].as_str().expect("contract kind");
        let value = patched(fixtures["base"][kind].clone(), &case["patches"]);
        let valid = match kind {
            "policy" => serde_json::from_value::<SecurityPolicy>(value).is_ok(),
            "grant" => serde_json::from_value::<ExecutionGrant>(value).is_ok(),
            "event" => serde_json::from_value::<SecurityEvent>(value).is_ok(),
            _ => panic!("unexpected contract fixture kind: {kind}"),
        };
        assert_eq!(
            valid,
            case["contract_valid"].as_bool().expect("expected validity"),
            "case {}",
            case["name"]
        );
    }
}

#[test]
fn workspace_admission_matches_shared_fixtures() {
    let fixtures = fixtures();
    let cases = fixtures["admission"]
        .as_array()
        .expect("admission fixtures");
    assert!(!cases.is_empty(), "admission coverage must not be empty");
    for case in cases {
        let mut value = patched(fixtures["base"].clone(), &case["patches"]);
        let policy: SecurityPolicy = decode(&value["policy"]);
        if case["rebind_policy"].as_bool() == Some(true) {
            let digest =
                serde_json::to_value(policy.digest().expect("policy digest")).expect("digest JSON");
            value["grant"]["policy_digest"] = digest.clone();
            value["trusted"]["policy_digest"] = digest.clone();
            value["trusted"]["applied"]["policy_digest"] = digest;
        }
        let grant: ExecutionGrant = decode(&value["grant"]);
        let context = trusted(&value["trusted"]);
        let result = validate_admission(
            &policy,
            &grant,
            &context,
            value["now_ms"].as_u64().expect("fixture clock"),
        );
        let code = match &result {
            Ok(_) => "allowed",
            Err(reason) => reason.code(),
        };
        assert_eq!(
            code,
            case["expected"].as_str().expect("expected reason"),
            "case {}",
            case["name"]
        );
        if let Ok(decision) = result {
            assert_eq!(decision.identity(), &context.identity);
            assert_eq!(decision.policy_digest(), &context.policy_digest);
            assert_eq!(
                decision.expires_at_ms(),
                value["grant"]["expires_at_ms"].as_u64().expect("expiry")
            );
        }
    }
}

#[test]
fn workspace_policy_digest_is_stable_across_wire_ordering() {
    let fixtures = fixtures();
    let original: SecurityPolicy = decode(&fixtures["base"]["policy"]);
    let mut reordered = fixtures["base"]["policy"].clone();
    reordered["allowed_https_hosts"]
        .as_array_mut()
        .expect("hosts")
        .reverse();
    let reordered: SecurityPolicy = decode(&reordered);
    let digest = original.digest().expect("policy digest");
    assert_eq!(digest, reordered.digest().expect("reordered digest"));
    assert_eq!(
        serde_json::to_value(digest).expect("digest JSON"),
        fixtures["expected_policy_digest"]
    );
}
