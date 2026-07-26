//! Versioned, model-facing Company OS command/query protocol.
//!
//! Models interact with this contract, never with SQL, Beads, or module-shaped
//! product internals. The server remains responsible for authentication,
//! admission, authorization, idempotency, and cross-store reconciliation.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const CONTROL_PROTOCOL_SCHEMA: &str = "company_os.control.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthoritySource {
    CompanyOs,
    Beads,
    BvAdvisory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldAuthority {
    pub field: String,
    pub source: AuthoritySource,
}

/// Version vector binding an actionable read to every authority it observed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityVersionVector {
    pub company_os_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beads_digest: Option<String>,
    pub policy_version: String,
    pub evaluated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionFreshness {
    pub source: AuthoritySource,
    pub observed_at: DateTime<Utc>,
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkLifecycleState {
    Available,
    ClaimPending,
    Active,
    NeedsHuman,
    Blocked,
    ClosePending,
    ReconciliationRequired,
    Completed,
    Cancelled,
}

/// Cross-store settlement state for work linked to an external authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalTransitionState {
    NotLinked,
    ClaimPending,
    ClaimSettled,
    ClosePending,
    Settled,
    ReconciliationRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlOperation {
    GetOperatingContext,
    GetReadyWork,
    InspectWork,
    RetrieveContext,
    DiscoverCapabilities,
    ProposeWorkGraph,
    ClaimWork,
    UpdateWork,
    InvokeCapability,
    CheckpointWork,
    RecordEvidence,
    Remember,
    RequestHuman,
    RecoverOrReconcile,
    SettleWork,
}

/// A server-advertised legal action. The opaque capability reference is
/// necessary but never sufficient authorization: execution must re-check the
/// principal, payload, current versions, policy, and expiry server-side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOffer {
    pub operation: ControlOperation,
    pub capability_ref: String,
    pub expected: AuthorityVersionVector,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSummary {
    pub id: String,
    pub kind: String,
    pub l0: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l1: Option<String>,
    pub source: AuthoritySource,
    pub source_version: String,
}

/// Manifest-first entry object. Full artifacts remain behind explicit handles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperatingContext {
    pub schema: String,
    pub company_id: Uuid,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub objective: String,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    pub authority_map: Vec<FieldAuthority>,
    pub versions: AuthorityVersionVector,
    pub freshness: Vec<ProjectionFreshness>,
    pub context: Vec<ContextSummary>,
    #[serde(default)]
    pub omitted_sections: Vec<String>,
    pub allowed_next_actions: Vec<ActionOffer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextDetail {
    L0,
    L1,
    Full,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ControlQuery {
    GetOperatingContext {
        work_id: Uuid,
    },
    GetReadyWork {
        limit: u16,
    },
    InspectWork {
        work_id: Uuid,
        detail: ContextDetail,
    },
    RetrieveContext {
        work_id: Uuid,
        query: String,
        token_budget: u32,
    },
    DiscoverCapabilities {
        work_id: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueryEnvelope {
    pub schema: String,
    pub request_id: Uuid,
    pub company_id: Uuid,
    pub actor_ref: String,
    pub query: ControlQuery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementRequest {
    Complete,
    Release,
    Block,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ControlCommand {
    ProposeWorkGraph {
        proposal_ref: String,
    },
    ClaimWork,
    UpdateWork {
        transition: String,
        justification: String,
    },
    InvokeCapability {
        capability: String,
        arguments: Value,
        payload_digest: String,
    },
    CheckpointWork {
        summary: String,
        unresolved: Vec<String>,
    },
    RecordEvidence {
        evidence_refs: Vec<String>,
        claim: String,
    },
    Remember {
        scope: String,
        content: String,
        confidence_bps: u16,
        source_refs: Vec<String>,
    },
    RequestHuman {
        decision: String,
        options: Vec<String>,
        evidence_refs: Vec<String>,
    },
    RecoverOrReconcile {
        operation_id: Uuid,
    },
    SettleWork {
        requested: SettlementRequest,
        evidence_refs: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub schema: String,
    pub command_id: Uuid,
    pub company_id: Uuid,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub actor_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
    pub idempotency_key: String,
    pub expected: AuthorityVersionVector,
    pub capability_ref: String,
    pub command: ControlCommand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Applied,
    PendingExternal,
    Denied,
    ReconciliationRequired,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub schema: String,
    pub command_id: Uuid,
    pub status: CommandStatus,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<Uuid>,
    pub versions: AuthorityVersionVector,
    pub allowed_next_actions: Vec<ActionOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlProtocolError {
    SchemaMismatch,
    ActiveBeforeExternalClaimSettled,
    CompletedBeforeExternalCloseSettled,
    PendingExternalReportedApplied,
    ReconciliationStateMismatch,
}

impl OperatingContext {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        validate_lifecycle(self.lifecycle, self.external_transition)
    }
}

impl CommandResult {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        validate_lifecycle(self.lifecycle, self.external_transition)?;
        if self.status == CommandStatus::Applied
            && matches!(
                self.external_transition,
                ExternalTransitionState::ClaimPending
                    | ExternalTransitionState::ClosePending
                    | ExternalTransitionState::ReconciliationRequired
            )
        {
            return Err(ControlProtocolError::PendingExternalReportedApplied);
        }
        if self.status == CommandStatus::ReconciliationRequired
            && self.external_transition != ExternalTransitionState::ReconciliationRequired
        {
            return Err(ControlProtocolError::ReconciliationStateMismatch);
        }
        Ok(())
    }
}

fn validate_schema(schema: &str) -> Result<(), ControlProtocolError> {
    if schema == CONTROL_PROTOCOL_SCHEMA {
        Ok(())
    } else {
        Err(ControlProtocolError::SchemaMismatch)
    }
}

fn validate_lifecycle(
    lifecycle: WorkLifecycleState,
    external: ExternalTransitionState,
) -> Result<(), ControlProtocolError> {
    if lifecycle == WorkLifecycleState::Active
        && !matches!(
            external,
            ExternalTransitionState::NotLinked | ExternalTransitionState::ClaimSettled
        )
    {
        return Err(ControlProtocolError::ActiveBeforeExternalClaimSettled);
    }
    if lifecycle == WorkLifecycleState::Completed
        && !matches!(
            external,
            ExternalTransitionState::NotLinked | ExternalTransitionState::Settled
        )
    {
        return Err(ControlProtocolError::CompletedBeforeExternalCloseSettled);
    }
    if lifecycle == WorkLifecycleState::ReconciliationRequired
        && external != ExternalTransitionState::ReconciliationRequired
    {
        return Err(ControlProtocolError::ReconciliationStateMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions() -> AuthorityVersionVector {
        AuthorityVersionVector {
            company_os_version: 7,
            beads_digest: Some("sha256:bead-v3".into()),
            policy_version: "policy-v2".into(),
            evaluated_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        }
    }

    fn result(
        status: CommandStatus,
        lifecycle: WorkLifecycleState,
        external_transition: ExternalTransitionState,
    ) -> CommandResult {
        CommandResult {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            command_id: Uuid::from_u128(1),
            status,
            lifecycle,
            external_transition,
            receipt_id: Some(Uuid::from_u128(2)),
            operation_id: Some(Uuid::from_u128(3)),
            versions: versions(),
            allowed_next_actions: vec![],
            reason_code: None,
        }
    }

    #[test]
    fn linked_work_cannot_be_active_before_external_claim_settles() {
        let value = result(
            CommandStatus::PendingExternal,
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
            CommandStatus::PendingExternal,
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
            Err(ControlProtocolError::PendingExternalReportedApplied)
        );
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
            actor_ref: "agent:architect".into(),
            on_behalf_of: Some("owner:1".into()),
            idempotency_key: "claim-3-at-v7".into(),
            expected: versions(),
            capability_ref: "cap:claim:opaque".into(),
            command: ControlCommand::ClaimWork,
        };
        let json = serde_json::to_value(&command).unwrap();
        assert_eq!(json["schema"], CONTROL_PROTOCOL_SCHEMA);
        assert_eq!(json["command"]["operation"], "claim_work");
        assert!(json.get("sql").is_none());
        assert!(json.get("beads_command").is_none());
        assert_eq!(
            serde_json::from_value::<CommandEnvelope>(json).unwrap(),
            command
        );
    }
}
