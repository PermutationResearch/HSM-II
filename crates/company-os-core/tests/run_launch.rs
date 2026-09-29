//! The run launch record states admission facts and never a verdict.

use company_os_core::run_launch::{launch_record, LaunchFacts, RUN_LAUNCH_SCHEMA};
use serde_json::{json, Value};

fn facts<'a>(kind: Option<&'a str>, actor: &'a str, governance: &'a Value) -> LaunchFacts<'a> {
    LaunchFacts {
        actor,
        principal_ref_kind: kind,
        bootstrap_owner: actor == "owner",
        platform_authority: false,
        surface: "zeron-desktop",
        governance,
    }
}

#[test]
fn only_a_human_membership_is_recorded_as_a_human_principal() {
    let governance = json!({"identity": {"model_backed": false}});
    let human = launch_record(&facts(
        Some("human_membership"),
        "human-membership:5b0f",
        &governance,
    ));
    assert_eq!(human["schema"], RUN_LAUNCH_SCHEMA);
    assert_eq!(human["human_principal"], true);
    assert_eq!(human["principal_ref_kind"], "human_membership");
}

#[test]
fn the_bootstrap_owner_is_an_agent_row_not_a_human() {
    let governance = json!({"identity": {"model_backed": false}});
    let owner = launch_record(&facts(Some("company_agent"), "owner", &governance));
    assert_eq!(owner["bootstrap_owner"], true);
    assert_eq!(owner["human_principal"], false);
    assert_eq!(owner["model_backed"], false);
    assert!(
        owner.get("attended").is_none() && owner.get("autonomous").is_none(),
        "the record carries facts, not a verdict"
    );
}

#[test]
fn a_model_backed_delegated_agent_is_recorded_as_such() {
    let governance = json!({
        "identity": {"model_backed": true},
        "delegation": {"mode": "delegated"}
    });
    let agent = launch_record(&facts(Some("company_agent"), "cto-agent", &governance));
    assert_eq!(agent["model_backed"], true);
    assert_eq!(agent["delegated"], true);
    assert_eq!(agent["human_principal"], false);
}

#[test]
fn missing_facts_stay_unknown_instead_of_defaulting() {
    let governance = json!({});
    let unknown = launch_record(&facts(None, "someone", &governance));
    assert_eq!(unknown["principal_ref_kind"], "unresolved");
    assert_eq!(unknown["model_backed"], Value::Null);
    let odd = launch_record(&facts(Some("human"), "someone", &governance));
    assert_eq!(
        odd["principal_ref_kind"], "unresolved",
        "an unrecognized kind is never passed through"
    );
    assert_eq!(odd["human_principal"], false);
}
