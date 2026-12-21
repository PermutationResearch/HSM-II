use super::value::MAX_JSON_INTEGER;
use super::{ContractError, Digest, ObjectId};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Scope is declarative wire data until compared to an authoritative context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionIdentity {
    pub company_id: ObjectId,
    pub task_id: ObjectId,
    pub run_id: ObjectId,
    pub dispatch_generation: ObjectId,
    pub workspace_id: ObjectId,
    pub execution_id: ObjectId,
}

/// Host-owned assignment. Container IDs use the SHA-256-prefixed wire form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerBinding {
    pub host_id: ObjectId,
    pub container_id: Digest,
    pub client_ipv4: Ipv4Addr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum GrantSchema {
    #[serde(rename = "company_os.workspace_execution_grant.v1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantWire {
    schema: GrantSchema,
    pub identity: ExecutionIdentity,
    pub policy_digest: Digest,
    pub image_digest: Digest,
    pub tool_call_digest: Digest,
    pub source_snapshot_digest: Digest,
    pub approval_receipt_id: ObjectId,
    pub binding: ContainerBinding,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// An inert execution request with no raw secret and no self-authorizing flags.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "GrantWire")]
pub struct ExecutionGrant(pub(super) GrantWire);

impl TryFrom<GrantWire> for ExecutionGrant {
    type Error = ContractError;

    fn try_from(wire: GrantWire) -> Result<Self, Self::Error> {
        let lifetime = wire.expires_at_ms.checked_sub(wire.issued_at_ms);
        if wire.expires_at_ms > MAX_JSON_INTEGER || !matches!(lifetime, Some(1..=120_000)) {
            return Err(ContractError(
                "grant requires a positive lifetime within 120 seconds",
            ));
        }
        Ok(Self(wire))
    }
}
