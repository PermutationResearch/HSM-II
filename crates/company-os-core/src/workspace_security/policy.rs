use super::{ContractError, Digest, ExactHost, ObjectId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum PolicySchema {
    #[serde(rename = "company_os.workspace_security_policy.v1")]
    V1,
}

/// Exact installed firewall/proxy/observer configuration identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnforcementRevision {
    pub firewall_digest: Digest,
    pub proxy_digest: Digest,
    pub observer_digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PolicyWire {
    schema: PolicySchema,
    pub company_id: ObjectId,
    pub workspace_id: ObjectId,
    policy_id: ObjectId,
    pub allowed_https_hosts: Vec<ExactHost>,
    https_port: u16,
    pub image_digest: Digest,
    pub max_execution_ms: u32,
    max_active_executions: u8,
    pub enforcement: EnforcementRevision,
}

/// Validated, immutable local policy. It does not install any enforcement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PolicyWire")]
pub struct SecurityPolicy(pub(super) PolicyWire);

impl TryFrom<PolicyWire> for SecurityPolicy {
    type Error = ContractError;

    fn try_from(wire: PolicyWire) -> Result<Self, Self::Error> {
        if wire.https_port != 443 || wire.max_active_executions != 1 {
            return Err(ContractError(
                "pilot requires https 443 and one active execution",
            ));
        }
        if wire.max_execution_ms == 0 || wire.max_execution_ms > 120_000 {
            return Err(ContractError("execution limit must be within 120 seconds"));
        }
        if wire.allowed_https_hosts.is_empty() || wire.allowed_https_hosts.len() > 64 {
            return Err(ContractError("policy requires one to 64 exact hosts"));
        }
        let mut unique = wire.allowed_https_hosts.clone();
        unique.sort();
        unique.dedup();
        if unique.len() != wire.allowed_https_hosts.len() {
            return Err(ContractError("duplicate policy host"));
        }
        Ok(Self(wire))
    }
}

impl SecurityPolicy {
    /// Hash the typed wire representation with hosts sorted, fixed struct field
    /// order, and compact serde JSON. This is not a general RFC 8785 encoder.
    ///
    /// # Errors
    /// Returns a contract error if serialization fails.
    pub fn digest(&self) -> Result<Digest, ContractError> {
        let mut wire = self.0.clone();
        wire.allowed_https_hosts.sort();
        let bytes =
            serde_json::to_vec(&wire).map_err(|_| ContractError("policy encoding failed"))?;
        Ok(Digest::of(&bytes))
    }
}
