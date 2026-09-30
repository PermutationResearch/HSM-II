//! Who launched an agent run, recorded as facts the server establishes at
//! admission, never as client claims.
//!
//! The record deliberately carries no "attended" or "autonomous" verdict. A
//! metric that needs one states its own rule over these facts. In particular:
//! only `principal_ref_kind = human_membership` identifies a person (an active
//! membership on an authorized device); the company-creation bootstrap
//! principal `owner` is an agent row, so `bootstrap_owner` is recorded as its
//! own fact and never promoted to "human".
//!
//! The record is written inside the run's creation event or receipt, which is
//! append-only, rather than into the run's `meta`, which later updates rewrite.

use serde_json::{json, Value};

pub const RUN_LAUNCH_SCHEMA: &str = "company_os.run_launch.v1";

/// Inputs gathered by the admitting handler.
#[derive(Debug, Clone, Copy)]
pub struct LaunchFacts<'a> {
    /// The authenticated actor the admission resolved.
    pub actor: &'a str,
    /// `human_membership`, `company_agent`, or `agent_binding` as resolved by
    /// the principal identity lookup; `None` when it resolved to nothing.
    pub principal_ref_kind: Option<&'a str>,
    /// The actor is the company-creation bootstrap principal.
    pub bootstrap_owner: bool,
    /// The request carried platform authority.
    pub platform_authority: bool,
    /// The run's `external_system`, e.g. `zeron-desktop` or `external_adapter`.
    pub surface: &'a str,
    /// The governance projection returned by admission.
    pub governance: &'a Value,
}

pub fn launch_record(facts: &LaunchFacts<'_>) -> Value {
    let principal_ref_kind = match facts.principal_ref_kind {
        Some(kind @ ("human_membership" | "company_agent" | "agent_binding")) => kind,
        Some(_) | None => "unresolved",
    };
    json!({
        "schema": RUN_LAUNCH_SCHEMA,
        "actor": facts.actor,
        "principal_ref_kind": principal_ref_kind,
        "human_principal": principal_ref_kind == "human_membership",
        "bootstrap_owner": facts.bootstrap_owner,
        // Unknown stays null: a projection without the field is not evidence
        // that no adapter drives the actor.
        "model_backed": facts
            .governance
            .pointer("/identity/model_backed")
            .and_then(Value::as_bool),
        "delegated": facts
            .governance
            .pointer("/delegation/mode")
            .and_then(Value::as_str)
            == Some("delegated"),
        "platform_authority": facts.platform_authority,
        "surface": facts.surface,
        "basis": "server_admission",
    })
}
