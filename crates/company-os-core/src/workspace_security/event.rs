use super::value::MAX_JSON_INTEGER;
use super::{ContractError, Digest, ExactHost, ExecutionIdentity, ObjectId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum EventSchema {
    #[serde(rename = "company_os.workspace_security_event.v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Tetragon,
    Firewall,
    Proxy,
    Collector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Observed,
    Allowed,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Observed,
    PolicyAllowed,
    DestinationDenied,
    IdentityDenied,
    GrantExpired,
    GrantRevoked,
    EvidenceGap,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    host: ExactHost,
    port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    process_id: Option<u32>,
    destination: Option<Destination>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EventWire {
    schema: EventSchema,
    event_id: ObjectId,
    source: Source,
    source_event_digest: Digest,
    observed_at_ms: u64,
    host_id: ObjectId,
    container_id: Digest,
    identity: Option<ExecutionIdentity>,
    policy_digest: Option<Digest>,
    decision: Decision,
    reason: Reason,
    metadata: Metadata,
}

/// Closed, bounded event envelope. No headers, bodies, argv, env, arbitrary
/// metadata, or credentials are representable. Parsing does not attest origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "EventWire")]
pub struct SecurityEvent(EventWire);

impl TryFrom<EventWire> for SecurityEvent {
    type Error = ContractError;

    fn try_from(wire: EventWire) -> Result<Self, Self::Error> {
        if wire.observed_at_ms > MAX_JSON_INTEGER
            || wire.identity.is_some() != wire.policy_digest.is_some()
            || wire.metadata.process_id == Some(0)
            || wire
                .metadata
                .destination
                .as_ref()
                .is_some_and(|d| d.port == 0)
        {
            return Err(ContractError(
                "invalid event time, attribution, or metadata",
            ));
        }
        Ok(Self(wire))
    }
}
